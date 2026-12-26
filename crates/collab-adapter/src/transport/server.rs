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

use std::collections::{BTreeMap, BTreeSet};

use crate::contract::{Reject, Role};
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
///
/// `durable` marks the deliveries a relay has to keep: an accepted change set is the state another
/// replica rebuilds from, so it is journaled before it reaches a peer. A verdict, a presence
/// batch and a close are answers, not state, and stay out of the journal.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    pub to: Audience,
    pub bytes: Vec<u8>,
    pub durable: bool,
}

impl Delivery {
    fn one(client_id: impl Into<String>, message: &ServerMsg) -> Result<Self, WireError> {
        Ok(Delivery { to: Audience::One(client_id.into()), bytes: message.encode()?, durable: false })
    }

    fn except(client_id: impl Into<String>, message: &ServerMsg) -> Result<Self, WireError> {
        Ok(Delivery { to: Audience::AllExcept(client_id.into()), bytes: message.encode()?, durable: false })
    }

    fn all(message: &ServerMsg) -> Result<Self, WireError> {
        Ok(Delivery { to: Audience::All, bytes: message.encode()?, durable: false })
    }
}

/// One authenticated socket: the identity, the cabinet session its ticket was issued for, and
/// when the ticket expires.
#[derive(Clone, Debug)]
struct Connected {
    peer: Peer,
    sid: String,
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
    /// Grants (`actor`, cabinet `sid`) whose access was revoked: the same ticket cannot rejoin.
    /// A ticket the cabinet issues afterwards is a new `sid` and is admitted again.
    revoked: BTreeSet<(String, String)>,
    /// The owner ended the session; no new socket is admitted.
    closed: bool,
}

impl<A: Authenticator> RoomServer<A> {
    pub fn new(host: Host, auth: A, app: impl Into<String>, doc: impl Into<String>) -> Self {
        RoomServer { host, auth, app: app.into(), doc: doc.into(), peers: BTreeMap::new(), revoked: BTreeSet::new(), closed: false }
    }

    /// The first frame on a socket. Answers the identity and the join state; refuses a token for
    /// another application, another document or another account's client id. `now` is the token
    /// clock (seconds), the same tick the socket loop passes to [`RoomServer::receive`].
    pub fn accept(&mut self, bytes: &[u8], now: u64) -> Result<Vec<Delivery>, WireError> {
        if self.closed {
            return Err(WireError::Auth(AuthError::closed()));
        }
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
        // Identity, a revoked grant and a closed room are the same checks the media route reaches
        // without a socket, so both go through [`identify`](Self::identify).
        let claims = self.identify(&token, now)?;
        if let Some(existing) = self.peers.get(&client_id) {
            // A client id belongs to the account that registered it (ADR WC-0005). The same
            // identity reconnecting retires the old connection; another account is refused.
            if existing.peer.actor != claims.sub {
                return Err(WireError::Auth(AuthError::invalid("client id belongs to another account")));
            }
        }
        // The room's roster wins over the ticket once it holds a role: a grant or a demotion is
        // the room's decision, and a still-valid old ticket must not undo it on reconnect.
        let role = self.host.role_of(&claims.sub).unwrap_or(claims.role);
        let peer = Peer::new(claims.sub.clone(), role);
        let welcome = self.host.receive(&peer, HostFrame::Join, now).into_iter().next().unwrap_or_else(|| self.host.welcome());
        let version = self.host.session().version();
        self.peers.insert(client_id.clone(), Connected { peer, sid: claims.sid.clone(), expires_at: claims.exp });
        Ok(vec![
            Delivery::one(
                client_id.clone(),
                &ServerMsg::Welcome { actor: claims.sub, session_id: claims.sid, role, app: self.app.clone(), version, expires_at: claims.exp },
            )?,
            Delivery::one(client_id, &ServerMsg::Frame { frame: welcome })?,
        ])
    }

    /// Resolve a ticket outside a socket. The media route has no auth frame, so it hands the
    /// bearer value to the same [`Authenticator::identify`] the first socket frame uses; the
    /// wire and the contract types are unchanged, only the host's own verifier is reached. A
    /// revoked grant and a closed room are refused here exactly as a join is.
    pub fn identify(&self, token: &Token, now: u64) -> Result<Claims, AuthError> {
        if self.closed {
            return Err(AuthError::closed());
        }
        let claims = self.auth.identify(token, now)?;
        if self.revoked.contains(&(claims.sub.clone(), claims.sid.clone())) {
            return Err(AuthError::revoked());
        }
        Ok(claims)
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
                    // The peer asks the room to move its own stack. The room answers the verdict
                    // to the author and the durable rollback to every replica, the author's
                    // included, exactly like the cabinet's host call.
                    HostFrame::History { undo } => return self.history_move(from, undo, true),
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
                            out.push(Delivery {
                                durable: true,
                                ..Delivery::except(submitted.clone().unwrap_or_else(|| from.to_string()), &message)?
                            });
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

    /// Change a participant's role on the room's own record. It applies to that participant's
    /// next frame — an editor demoted to a viewer is refused at once, without a reconnect — and a
    /// demotion releases the scope locks a viewer may not hold. The previous role is returned when
    /// the room had one.
    pub fn grant(&mut self, actor: &str, role: Role) -> Option<Role> {
        self.host.grant(actor, role)
    }

    /// Move one participant's history on the authoritative room. A history move is not a
    /// client-submitted set — the wire refuses one by design — so the cabinet's host calls this
    /// for the actor its socket authenticated; a peer asks the same seam with
    /// [`HostFrame::History`]. The journaled set fans out to every replica, the actor's too: a
    /// host-side undo is an [`Audience::All`] apply, so both windows adopt the same rollback and a
    /// peer's later edit stands.
    pub fn undo(&mut self, client_id: &str) -> Result<Vec<Delivery>, WireError> {
        self.history_move(client_id, true, false)
    }

    /// Replay the step that participant's latest undo took back.
    pub fn redo(&mut self, client_id: &str) -> Result<Vec<Delivery>, WireError> {
        self.history_move(client_id, false, false)
    }

    /// `ack` names the requester: the answer starts with the verdict, so a client that asked with
    /// a frame clears its pending request before the rollback it also adopts arrives.
    fn history_move(&mut self, client_id: &str, undo: bool, ack: bool) -> Result<Vec<Delivery>, WireError> {
        let Some(connection) = self.peers.get(client_id).cloned() else {
            return Err(WireError::Protocol("the socket is not authenticated".into()));
        };
        let answers = if undo { self.host.undo(&connection.peer) } else { self.host.redo(&connection.peer) };
        let mut out = Vec::with_capacity(answers.len());
        for answer in answers {
            if ack && let HostFrame::Apply { version, .. } = &answer {
                out.push(Delivery::one(client_id, &ServerMsg::Frame { frame: HostFrame::Accepted { version: *version, replayed: false } })?);
            }
            let message = ServerMsg::Frame { frame: answer };
            match &message {
                // The apply is state every replica rebuilds from, so a relay must keep it, and it
                // goes to the author as well: the author did not send the set.
                ServerMsg::Frame { frame: HostFrame::Apply { .. } } => out.push(Delivery { durable: true, ..Delivery::all(&message)? }),
                _ => out.push(Delivery::one(client_id, &message)?),
            }
        }
        Ok(out)
    }

    /// Revoke a participant's access. Every socket of `actor` is closed with a non-retryable
    /// reason, its locks go, the remaining peers are told its presence left, and the ticket
    /// (`actor`, cabinet `sid`) is remembered so the same ticket cannot rejoin. A ticket the
    /// cabinet issues after the revocation carries a new `sid` and is admitted again.
    pub fn revoke(&mut self, actor: &str, reason: impl Into<String>) -> Result<Vec<Delivery>, WireError> {
        let reason = reason.into();
        let gone: Vec<(String, String)> = self
            .peers
            .iter()
            .filter(|(_, connection)| connection.peer.actor == actor)
            .map(|(id, connection)| (id.clone(), connection.sid.clone()))
            .collect();
        if gone.is_empty() {
            return Ok(Vec::new());
        }
        // The host drops the role, every lock of the actor and its presence, answering with the
        // removal frame the remaining replicas apply.
        let removal = self.host.revoke(actor);
        let mut out = Vec::with_capacity(gone.len() * 2 + 1);
        for (client_id, sid) in gone {
            self.revoked.insert((actor.to_string(), sid));
            self.peers.remove(&client_id);
            out.push(Delivery::one(client_id.clone(), &ServerMsg::Close { reason: reason.clone(), retryable: false })?);
            out.push(Delivery::all(&ServerMsg::Left { client_id })?);
        }
        out.push(Delivery::all(&ServerMsg::Frame { frame: removal })?);
        Ok(out)
    }

    /// The owner ends the collaboration session (`Role::may_close`). Every socket is closed with
    /// a non-retryable reason, the room refuses a new join, and a non-owner's request changes
    /// nothing: it is answered with a `Forbidden` error on its own socket.
    pub fn close(&mut self, by: &str, reason: impl Into<String>) -> Result<Vec<Delivery>, WireError> {
        let Some(connection) = self.peers.get(by) else {
            return Err(WireError::Protocol("the socket is not authenticated".into()));
        };
        let role = self.host.role_of(&connection.peer.actor).unwrap_or(connection.peer.role);
        if !role.may_close() {
            return Ok(vec![Delivery::one(
                by,
                &ServerMsg::Error { code: "forbidden".into(), message: "only the owner may close the room".into(), retryable: false },
            )?]);
        }
        let reason = reason.into();
        let gone: Vec<String> = self.peers.keys().cloned().collect();
        let mut out = Vec::with_capacity(gone.len() * 2);
        for client_id in gone {
            if let Some(connection) = self.peers.remove(&client_id) {
                self.host.leave(&connection.peer);
            }
            out.push(Delivery::one(client_id.clone(), &ServerMsg::Close { reason: reason.clone(), retryable: false })?);
            out.push(Delivery::all(&ServerMsg::Left { client_id })?);
        }
        self.closed = true;
        Ok(out)
    }

    /// Whether the owner ended the session; a closed room admits nobody.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn version(&self) -> u64 {
        self.host.session().version()
    }

    pub fn session(&self) -> &crate::session::Session {
        self.host.session()
    }

    /// Install a media payload into the live document when it names the id. A payload travels
    /// outside the journal, so the room writes it into its own document directly; returns whether
    /// the document named it.
    pub fn install_media(&mut self, id: u32, bytes: Vec<u8>) -> bool {
        self.host.session_mut().install_media(id, bytes)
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
