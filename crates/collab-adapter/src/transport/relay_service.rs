//! The relay's half of the envelope, on the shared `craft-live-relay` backend.
//!
//! The room's half ([`RelayHost`](super::RelayHost)) dials a relay and registers; this is that
//! relay, for one application and one document. It is the piece the deployment runs: it holds the
//! virtual sockets, routes every answer by audience, and — the part the room cannot do itself —
//! keeps the durable journal. An accepted change set reaches the relay as [`HostMsg::Commit`], is
//! appended by the shared [`craft_live_relay::Relay`] before anything is acknowledged, and only
//! then is the room told its [`Sequence`](craft_live::Sequence). The sequence survives a restart
//! from the same journal, so the cabinet has a durable point independent of the room process.
//!
//! The relay stays opaque. A client frame travels as the JSON text inside [`RelayMsg::Peer`] and a
//! room answer as the text inside [`HostMsg::Out`]; this type never decodes a
//! [`HostFrame`](crate::host::HostFrame). What it does decode is its own envelope and the room's
//! cabinet ticket, which the relay verifies exactly as the room verifies a client's: the ticket
//! names the application, the document and a writing role, and another application's room never
//! registers.
//!
//! Presence is not journaled. It arrives as a routed answer like any other, so a joining peer gets
//! its latest value from the room's welcome and every later batch from the fan-out; the journal
//! keeps accepted sets only.
//!
//! The host owns the socket loop, so this type owns none: `receive_room` and `receive_peer` take
//! bytes, `take_room` and `take_peer` hand the answers back. A deployment with a `Link` per socket
//! is a loop of those four calls; the conformance suite drives the same calls over byte queues.

use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::sync::Arc;

use craft_live::{Body, DocumentId, Frame, Join, JoinRequest, Role as LiveRole, Session as LiveSession, SessionId};
use craft_live_relay::{Journal, Relay, RelayError};

use super::relay::{HostMsg, RelayMsg, Route};
use super::wire::{Authenticator, Token, WireError};

/// One document's relay: the room's registration, its virtual sockets and the shared journal.
pub struct RelayService<A: Authenticator> {
    app: String,
    doc: String,
    document: DocumentId,
    verifier: A,
    relay: Relay,
    room: Option<RoomLink>,
    /// Every virtual socket and what the relay still has to write to it. A socket the room asked
    /// to close keeps its queue: the close frame the room wrote before the request is delivered,
    /// and nothing new is routed into it.
    peers: BTreeMap<String, Socket>,
    to_room: Vec<Vec<u8>>,
}

#[derive(Default)]
struct Socket {
    inbox: VecDeque<Vec<u8>>,
    closed: bool,
}

/// The registered room: who it is and the shared session the journal is keyed on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RoomLink {
    host_id: String,
    session: SessionId,
    /// The relay's durable counter as last told to the room.
    sequence: u64,
}

impl<A: Authenticator> RelayService<A> {
    /// A relay over a fresh in-memory journal.
    pub fn new(app: impl Into<String>, doc: impl Into<String>, verifier: A) -> Self {
        let app = app.into();
        let doc = doc.into();
        let document = document(&app, &doc);
        Self::with_relay(app, doc, document.clone(), verifier, Relay::new(document))
    }

    /// A relay that replays `journal` before accepting anything new. The same journal passed to a
    /// second service is a relay restart: the counter and the accepted sets come back.
    pub fn with_journal(app: impl Into<String>, doc: impl Into<String>, verifier: A, journal: Arc<dyn Journal>) -> Result<Self, RelayError> {
        let app = app.into();
        let doc = doc.into();
        let document = document(&app, &doc);
        let relay = Relay::with_journal(document.clone(), journal)?;
        Ok(Self::with_relay(app, doc, document, verifier, relay))
    }

    fn with_relay(app: String, doc: String, document: DocumentId, verifier: A, relay: Relay) -> Self {
        RelayService { app, doc, document, verifier, relay, room: None, peers: BTreeMap::new(), to_room: Vec::new() }
    }

    /// The slow half: the journal the deployment keeps, for a restart or an external store.
    pub fn journal(&self) -> Arc<dyn Journal> {
        self.relay.journal()
    }

    /// The durable counter: the sequence of the last accepted change set in the journal.
    pub fn sequence(&self) -> u64 {
        self.relay.sequence().0
    }

    /// Every journaled envelope, oldest first, encoded for a store that keeps bytes.
    pub fn history(&self) -> Vec<Vec<u8>> {
        self.relay.history().into_iter().filter_map(|envelope| envelope.encode().ok()).collect()
    }

    /// Whether a room is registered and its sockets are routed.
    pub fn is_registered(&self) -> bool {
        self.room.is_some()
    }

    /// The virtual sockets the relay still routes into.
    pub fn peers(&self) -> impl Iterator<Item = &str> {
        self.peers.iter().filter(|(_, socket)| !socket.closed).map(|(id, _)| id.as_str())
    }

    /// Whether the socket is open. A socket the room asked to close stays until the host drains
    /// its last frames and reports the close back with [`RelayService::peer_closed`].
    pub fn is_open(&self, client_id: &str) -> bool {
        self.peers.get(client_id).is_some_and(|socket| !socket.closed)
    }

    /// One frame from the registered room. `now` is the ticket clock, in seconds.
    pub fn receive_room(&mut self, bytes: &[u8], now: u64) -> Result<(), WireError> {
        match HostMsg::decode(bytes)? {
            HostMsg::Register { token, app, doc, host_id, now: clock } => {
                // The register frame carries the host's ticket clock, so the relay and the room
                // agree on the expiry the way a room and a client do. A loop with its own tick
                // supplies one for a frame that carries none.
                let clock = if clock == 0 { now } else { clock };
                self.register(&token, &app, &doc, host_id, clock);
                Ok(())
            }
            HostMsg::Out { to, message } => {
                self.route(to, message);
                Ok(())
            }
            HostMsg::Commit { body } => {
                self.commit(&body);
                Ok(())
            }
            HostMsg::ClosePeer { client_id, .. } => {
                self.close(&client_id);
                Ok(())
            }
            HostMsg::Ping { ts } => self.answer(RelayMsg::Pong { ts }),
            HostMsg::Leave => {
                self.leave();
                Ok(())
            }
        }
    }

    /// A virtual socket opened. The room is told once it is registered; before that the socket
    /// waits, so a relay restart does not drop a peer that arrived first.
    pub fn peer_open(&mut self, client_id: impl Into<String>) {
        let client_id = client_id.into();
        self.peers.entry(client_id.clone()).or_default();
        if self.room.is_some() && self.is_open(&client_id) {
            self.announce(&client_id);
        }
    }

    /// One frame from a client socket. The relay does not decode it; the payload has to be JSON
    /// text because that is what the room's envelope carries.
    pub fn receive_peer(&mut self, client_id: &str, bytes: &[u8]) -> Result<(), WireError> {
        if !self.is_open(client_id) || self.room.is_none() {
            return Ok(());
        }
        let message = String::from_utf8(bytes.to_vec()).map_err(|_| WireError::Protocol("a client frame is not JSON text".into()))?;
        let frame = RelayMsg::Peer { client_id: client_id.to_string(), message };
        self.answer(frame)
    }

    /// The client's socket ended. A socket close is a disconnect, not a session end.
    pub fn peer_closed(&mut self, client_id: &str) {
        if self.peers.remove(client_id).is_none() {
            return;
        }
        if self.room.is_some() {
            let _ = self.answer(RelayMsg::PeerClosed { client_id: client_id.to_string() });
        }
    }

    /// Everything the relay has to write to the room.
    pub fn take_room(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.to_room)
    }

    /// Everything the relay has to write to one client socket.
    pub fn take_peer(&mut self, client_id: &str) -> Vec<Vec<u8>> {
        self.peers.get_mut(client_id).map(|socket| socket.inbox.drain(..).collect()).unwrap_or_default()
    }

    fn register(&mut self, token: &Token, app: &str, doc: &str, host_id: String, now: u64) {
        let claims = match self.verifier.identify(token, now) {
            Ok(claims) => claims,
            Err(error) => return self.refuse(error.code, error.message, error.retryable),
        };
        if app != self.app || doc != self.doc {
            return self.refuse("wrong_app", "the room registered another application or document", false);
        }
        if claims.app != self.app || claims.doc != self.doc {
            return self.refuse("wrong_doc", "the host ticket is for another application or document", false);
        }
        if !claims.role.may_write() {
            return self.refuse("forbidden", "a viewer cannot host a room", false);
        }
        // A second registration replaces the first: the room reconnected and its old sockets died
        // with the link. The journal is the room's, not the socket's, so the counter stays.
        self.room = None;
        let host_id = if host_id.is_empty() { claims.sub } else { host_id };
        let request = JoinRequest { display: host_id.clone(), role: LiveRole::Edit, resume: Join::New };
        let joined = match self.relay.join(&self.document, &request) {
            Ok(joined) => joined,
            Err(error) => return self.refuse("refused", &error.to_string(), false),
        };
        let sequence = joined.sequence.0;
        self.room = Some(RoomLink { host_id: host_id.clone(), session: joined.session, sequence });
        let registered = RelayMsg::Registered { host_id, app: self.app.clone(), doc: self.doc.clone(), sequence };
        let _ = self.answer(registered);
        let open: Vec<String> = self.peers().map(str::to_owned).collect();
        for client_id in open {
            self.announce(&client_id);
        }
    }

    fn refuse(&mut self, code: &str, message: &str, retryable: bool) {
        let _ = self.answer(RelayMsg::Error { code: code.to_string(), message: message.to_string(), retryable });
        let _ = self.answer(RelayMsg::Close { reason: message.to_string(), retryable });
    }

    fn announce(&mut self, client_id: &str) {
        let _ = self.answer(RelayMsg::PeerOpen { client_id: client_id.to_string() });
    }

    fn commit(&mut self, body: &str) {
        let Some(room) = &self.room else {
            return self.refuse("not_registered", "no room is registered at this relay", true);
        };
        let session = room.session.clone();
        match self.relay.submit(&self.document, &session, Body::Frame(Frame::new(body.as_bytes().to_vec()))) {
            Ok(sequence) => {
                if let Some(room) = &mut self.room {
                    room.sequence = sequence.0;
                }
                let _ = self.answer(RelayMsg::Committed { sequence: sequence.0 });
            }
            Err(error) => {
                let sequence = self.sequence();
                let _ = self.answer(RelayMsg::CommitFailed { sequence, message: error.to_string(), retryable: true });
            }
        }
    }

    fn route(&mut self, to: Route, message: String) {
        let bytes = message.into_bytes();
        match to {
            Route::One { client_id } => {
                if let Some(socket) = self.peers.get_mut(&client_id)
                    && !socket.closed
                {
                    socket.inbox.push_back(bytes);
                }
            }
            Route::AllExcept { client_id } => {
                for (id, socket) in &mut self.peers {
                    if id != &client_id && !socket.closed {
                        socket.inbox.push_back(bytes.clone());
                    }
                }
            }
            Route::All => {
                for socket in self.peers.values_mut() {
                    if !socket.closed {
                        socket.inbox.push_back(bytes.clone());
                    }
                }
            }
        }
    }

    fn close(&mut self, client_id: &str) {
        if let Some(socket) = self.peers.get_mut(client_id) {
            socket.closed = true;
        }
    }

    fn leave(&mut self) {
        self.room = None;
        self.peers.clear();
    }

    fn answer(&mut self, message: RelayMsg) -> Result<(), WireError> {
        self.to_room.push(message.encode()?);
        Ok(())
    }
}

/// The shared relay's document key: one relay serves one document of one application.
fn document(app: &str, doc: &str) -> DocumentId {
    DocumentId::new(format!("{app}:{doc}"))
}

impl<A: Authenticator> std::fmt::Debug for RelayService<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayService")
            .field("app", &self.app)
            .field("doc", &self.doc)
            .field("document", &self.document)
            .field("sequence", &self.sequence())
            .field("registered", &self.room)
            .field("peers", &self.peers.len())
            .finish_non_exhaustive()
    }
}
