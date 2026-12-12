//! The room half of the transport: one authoritative [`Host`] behind the wire.
//!
//! It owns no socket either. `accept` turns an auth frame into the identity the host resolved and
//! the join state; `receive` dispatches one framed [`HostFrame`] and says which clients the
//! answers go to. A relay loop is then "decode, call, encode, write" over the same bytes a
//! browser and a desktop both speak.
//!
//! The identity the authenticator resolved is binding. A change set must carry the peer's own
//! actor, and a presence publish is filtered to it, so a token for one account cannot speak for
//! another. A connection whose token expires is retired with a retryable `Close`: the cabinet
//! issues a new token and the client reconnects under the same actor.

use std::collections::BTreeMap;

use crate::contract::Reject;
use crate::host::{Host, HostFrame, Peer};

use super::wire::{AuthError, Authenticator, Claims, ClientMsg, ServerMsg, Token, WireError};

/// Who an outbound message is for. `AllExcept` is the author of the frame being answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    One(String),
    AllExcept(String),
    All,
}

/// One outbound message and its audience.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    pub to: Audience,
    pub bytes: Vec<u8>,
}

impl Delivery {
    fn one(client_id: impl Into<String>, message: &ServerMsg) -> Result<Self, WireError> {
        Ok(Delivery { to: Audience::One(client_id.into()), bytes: message.encode()? })
    }

    fn except(client_id: impl Into<String>, message: &ServerMsg) -> Result<Self, WireError> {
        Ok(Delivery { to: Audience::AllExcept(client_id.into()), bytes: message.encode()? })
    }

    fn all(message: &ServerMsg) -> Result<Self, WireError> {
        Ok(Delivery { to: Audience::All, bytes: message.encode()? })
    }
}

/// One authenticated socket: the identity and when its token expires.
#[derive(Clone, Debug)]
struct Connected {
    peer: Peer,
    expires_at: u64,
}

/// The authoritative room behind the wire. The socket loops live with the host; this type makes
/// the dispatch testable without one.
pub struct RoomServer<A: Authenticator> {
    host: Host,
    auth: A,
    app: String,
    doc: String,
    peers: BTreeMap<String, Connected>,
}

impl<A: Authenticator> RoomServer<A> {
    pub fn new(host: Host, auth: A, app: impl Into<String>, doc: impl Into<String>) -> Self {
        RoomServer { host, auth, app: app.into(), doc: doc.into(), peers: BTreeMap::new() }
    }

    /// The first frame on a socket. Answers the identity and the join state; refuses a token for
    /// another application, another document or another account's client id. `now` is the token
    /// clock (seconds), the same tick the socket loop passes to [`RoomServer::receive`].
    pub fn accept(&mut self, bytes: &[u8], now: u64) -> Result<Vec<Delivery>, WireError> {
        let ClientMsg::Auth { token, client_id, app, doc, .. } = ClientMsg::decode(bytes)? else {
            return Err(WireError::Protocol("the first frame must be auth".into()));
        };
        if client_id.is_empty() {
            return Err(WireError::Auth(AuthError::invalid("a client id is required")));
        }
        if app != self.app {
            return Err(WireError::Auth(AuthError::wrong_app()));
        }
        if doc != self.doc {
            return Err(WireError::Auth(AuthError::wrong_doc()));
        }
        let claims = self.authenticate(&token, now)?;
        if let Some(existing) = self.peers.get(&client_id) {
            // A client id belongs to the account that registered it (ADR WC-0005). The same
            // identity reconnecting retires the old connection; another account is refused.
            if existing.peer.actor != claims.sub {
                return Err(WireError::Auth(AuthError::invalid("client id belongs to another account")));
            }
        }
        let peer = Peer::new(claims.sub.clone(), claims.role);
        let welcome = self.host.receive(&peer, HostFrame::Join, now).into_iter().next().unwrap_or_else(|| self.host.welcome());
        let version = self.host.session().version();
        self.peers.insert(client_id.clone(), Connected { peer, expires_at: claims.exp });
        Ok(vec![
            Delivery::one(
                client_id.clone(),
                &ServerMsg::Welcome {
                    actor: claims.sub,
                    session_id: claims.sid,
                    role: claims.role,
                    app: self.app.clone(),
                    version,
                    expires_at: claims.exp,
                },
            )?,
            Delivery::one(client_id, &ServerMsg::Frame { frame: welcome })?,
        ])
    }

    fn authenticate(&self, token: &Token, now: u64) -> Result<Claims, WireError> {
        self.auth.identify(token, now).map_err(WireError::Auth)
    }

    pub fn receive(&mut self, from: &str, bytes: &[u8], now: u64) -> Result<Vec<Delivery>, WireError> {
        let Some(connection) = self.peers.get(from).cloned() else {
            return Err(WireError::Protocol("the socket is not authenticated".into()));
        };
        if now >= connection.expires_at {
            // The socket outlived its token. Retire it the way a leave does; the client may
            // reconnect with a refreshed token under the same subject.
            self.host.leave(&connection.peer);
            self.peers.remove(from);
            return Ok(vec![
                Delivery::one(from, &ServerMsg::Close { reason: "the session token has expired".into(), retryable: true })?,
                Delivery::all(&ServerMsg::Left { client_id: from.to_string() })?,
            ]);
        }
        let peer = connection.peer;
        match ClientMsg::decode(bytes)? {
            ClientMsg::Frame { frame } => {
                // The token's subject is the only actor the room accepts from this socket. A set
                // under another name is refused before it can reach the session or a lock.
                let frame = match frame {
                    HostFrame::Submit { set } if set.actor != peer.actor => {
                        let reject = Reject::forbidden("a change set must be authored by the authenticated peer");
                        return Ok(vec![Delivery::one(from, &ServerMsg::Frame { frame: HostFrame::Rejected { reject } })?]);
                    }
                    HostFrame::Presence { mut frame } => {
                        // Presence is ephemeral UI state, not a journal entry; a spoofed actor is
                        // dropped rather than refused so one bad entry does not close a socket.
                        frame.entries.retain(|entry| entry.actor == peer.actor);
                        if frame.entries.is_empty() {
                            return Ok(Vec::new());
                        }
                        HostFrame::Presence { frame }
                    }
                    other => other,
                };
                // A submit's answers are the author's verdict and the other replicas' copy.
                let submitted = match &frame {
                    HostFrame::Submit { set } => Some(set.actor.clone()),
                    _ => None,
                };
                let answers = self.host.receive(&peer, frame, now);
                let mut out = Vec::with_capacity(answers.len());
                for answer in answers {
                    let message = ServerMsg::Frame { frame: answer };
                    match &message {
                        ServerMsg::Frame { frame: HostFrame::Apply { .. } } => {
                            out.push(Delivery::except(submitted.clone().unwrap_or_else(|| from.to_string()), &message)?);
                        }
                        ServerMsg::Frame { frame: HostFrame::Presence { .. } } => out.push(Delivery::except(from, &message)?),
                        _ => out.push(Delivery::one(from, &message)?),
                    }
                }
                Ok(out)
            }
            ClientMsg::Ping { ts } => Ok(vec![Delivery::one(from, &ServerMsg::Pong { ts })?]),
            ClientMsg::Leave => {
                self.host.leave(&peer);
                self.peers.remove(from);
                Ok(vec![
                    Delivery::one(from, &ServerMsg::Close { reason: "the session ended".into(), retryable: false })?,
                    Delivery::all(&ServerMsg::Left { client_id: from.to_string() })?,
                ])
            }
            ClientMsg::Auth { .. } => Err(WireError::Protocol("the socket is already authenticated".into())),
        }
    }

    pub fn disconnect(&mut self, client_id: &str) -> Result<Vec<Delivery>, WireError> {
        let Some(connection) = self.peers.remove(client_id) else { return Ok(Vec::new()) };
        self.host.session_mut().presence_mut().remove_actor(&connection.peer.actor);
        Ok(vec![Delivery::all(&ServerMsg::Left { client_id: client_id.to_string() })?])
    }

    pub fn version(&self) -> u64 {
        self.host.session().version()
    }

    pub fn session(&self) -> &crate::session::Session {
        self.host.session()
    }

    pub fn has_peer(&self, client_id: &str) -> bool {
        self.peers.contains_key(client_id)
    }

    /// The application and the document every socket of this room is bound to. A relay registers
    /// the room under them and refuses a peer that claims another pair.
    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn doc(&self) -> &str {
        &self.doc
    }

    /// How many sockets are authenticated right now.
    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    /// Every socket is gone — a relay reconnect, not a leave. Presence is dropped as on a
    /// disconnect; the locks stay keyed on the session, so a peer that reconnects under the same
    /// identity takes its own back.
    pub fn retire_all(&mut self) {
        let gone: Vec<String> = self.peers.keys().cloned().collect();
        for client_id in gone {
            let _ = self.disconnect(&client_id);
        }
    }
}
