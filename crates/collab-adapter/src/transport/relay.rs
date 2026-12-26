//! The relay link: the room's outbound half of the shared envelope.
//!
//! In the cabinet the authoritative room does not listen. It dials the shared relay, registers
//! under the application's name ([`APP`]) and one document, and the relay then hands it one
//! virtual socket per client: a `PeerOpen` when a client socket appears, a `Peer` for every frame
//! that client sends, a `PeerClosed` when its socket ends. The room answers with an [`HostMsg::Out`]
//! and a routing audience, so the relay never decodes a [`HostFrame`](crate::host::HostFrame) and
//! one relay serves every Craft editor. `app` is the claim, not a second protocol.
//!
//! `wss://` is TLS termination. The browser's `WebSocket` dials it natively, so wasm needs no link
//! here; a native host supplies a [`Dial`] for its TLS stack, because this crate carries no TLS
//! dependency. `ws://` dials through the crate's own [`WsLink`](super::WsLink).
//!
//! The host's own cabinet token is the relay's to expire: a retryable `Close` says so, the cabinet
//! issues a fresh token, [`RelayHost::refresh`] stores it and the next [`RelayHost::tick`]
//! registers again under the same host id. A client's token is verified by the room
//! ([`RoomServer`]), not by the relay, so an identity refused by [`Authenticator`] never becomes a
//! socket: the peer is told why and the relay is asked to close it.
//!
//! A durable answer is [`HostMsg::Commit`]: the accepted set a replica rebuilds from, journaled by
//! the relay before it reaches anyone, answered with [`RelayMsg::Committed`] and kept behind the
//! relay's [`sequence`](RelayMsg::Registered). The shared backend for that half is
//! [`craft_live_relay`](https://github.com/storytold/craft-libs): [`RelayService`](super::RelayService)
//! is the relay this link registers at, so presence and commits cross the wire on the
//! versioned journal the contract names. The relay itself stays opaque: it never decodes a
//! [`HostFrame`](crate::host::HostFrame).

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::link::{Link, LinkError, LinkEvent};
use super::retry_delay;
use super::server::{Audience, Delivery, RoomServer};
use super::wire::{AuthError, Authenticator, ServerMsg, Token, WireError};

/// Where the room registers: the relay url, the cabinet's token for this host and the room's id.
/// `Debug` is redacted for the token because [`Token`] redacts itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayEndpoint {
    url: RelayUrl,
    token: Token,
    host_id: String,
}

impl RelayEndpoint {
    /// `url` is `ws://` or `wss://`; an empty host id or another scheme is refused before a socket
    /// is dialed.
    pub fn new(url: impl Into<String>, token: Token, host_id: impl Into<String>) -> Result<Self, LinkError> {
        let url = RelayUrl::parse(url)?;
        let host_id = host_id.into();
        if host_id.is_empty() {
            return Err(LinkError::Url("a relay host id is required".into()));
        }
        Ok(RelayEndpoint { url, token, host_id })
    }

    pub fn url(&self) -> &RelayUrl {
        &self.url
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }
}

/// A relay address. Both `ws://` and `wss://` are accepted; the scheme picks the link, and only a
/// `wss://` url is TLS-terminated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayUrl(String);

impl RelayUrl {
    pub fn parse(url: impl Into<String>) -> Result<Self, LinkError> {
        let url = url.into();
        let rest = url
            .strip_prefix("ws://")
            .or_else(|| url.strip_prefix("wss://"))
            .ok_or_else(|| LinkError::Url("a relay url is ws:// or wss://".into()))?;
        if rest.is_empty() || rest.starts_with('/') {
            return Err(LinkError::Url("the relay url has no host".into()));
        }
        Ok(RelayUrl(url))
    }

    pub fn is_secure(&self) -> bool {
        self.0.starts_with("wss://")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How the room reaches its relay. The crate dials `ws://` itself ([`NativeDial`]); `wss://` is
/// TLS termination and the host supplies the link — the browser dials it natively, a desktop host
/// plugs its TLS stack in here.
pub trait Dial {
    fn dial(&self, url: &RelayUrl) -> Result<Box<dyn Link>, LinkError>;
}

/// The native dialer: `ws://` through [`WsLink`](super::WsLink), `wss://` refused with the reason,
/// because a plain socket cannot terminate TLS and silently downgrading is worse than refusing.
#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
pub struct NativeDial;

#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
impl Dial for NativeDial {
    fn dial(&self, url: &RelayUrl) -> Result<Box<dyn Link>, LinkError> {
        if url.is_secure() {
            return Err(LinkError::Url("wss:// is TLS termination and needs the host's Dial".into()));
        }
        Ok(Box::new(super::WsLink::connect(url.as_str())?))
    }
}

/// What the room sends to the relay. The first frame is always `Register`; `Leave` is the explicit
/// end of the room, a socket close a disconnect the host recovers from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostMsg {
    /// The cabinet's token for this host, the application, the document and the host id. `now` is
    /// the host's token clock, so the relay and the room agree on the expiry.
    Register {
        token: Token,
        app: String,
        doc: String,
        host_id: String,
        now: u64,
    },
    /// One answer for the relay to route. `message` is a [`ServerMsg`] and the relay does not
    /// decode it.
    Out {
        to: Route,
        message: String,
    },
    /// The room's durable half: `body` is an accepted change set (the frame another replica
    /// rebuilds from) and the relay appends it to the room's journal before answering
    /// [`RelayMsg::Committed`] with the new sequence. The relay never decodes the body.
    Commit {
        body: String,
    },
    /// The identity of this client was refused: the relay must drop its socket, not keep it open.
    ClosePeer {
        client_id: String,
        reason: String,
    },
    Ping {
        ts: u64,
    },
    Leave,
}

/// Who one answer is for, in the relay's routing terms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "camelCase")]
pub enum Route {
    One { client_id: String },
    AllExcept { client_id: String },
    All,
}

/// What the relay sends to the room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RelayMsg {
    /// The room is registered; every client socket for the document will be opened here.
    /// `sequence` is the relay's durable counter: the position of the last change set it
    /// journaled, so a room that re-registers learns where the journal stands.
    Registered {
        host_id: String,
        app: String,
        doc: String,
        sequence: u64,
    },
    /// A client socket for this document opened. Its first [`RelayMsg::Peer`] carries the auth
    /// frame; the room refuses it the way a socket would.
    PeerOpen {
        client_id: String,
    },
    /// One client message, opaque to the relay: the room decodes it as a [`ClientMsg`].
    Peer {
        client_id: String,
        message: String,
    },
    /// The client's socket ended. A socket close is a disconnect, not a session end.
    PeerClosed {
        client_id: String,
    },
    Pong {
        ts: u64,
    },
    /// The committed change set is in the journal at `sequence`, so the cabinet can record a
    /// durable position. The sequence only moves on an append: a commit that was never answered
    /// may be sent again, and the counter says whether it landed.
    Committed {
        sequence: u64,
    },
    /// The relay could not journal a commit. `sequence` is the durable position it still holds;
    /// `retryable` is whether the same body may be committed again.
    CommitFailed {
        sequence: u64,
        message: String,
        retryable: bool,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
    /// The relay retires the room; a reconnect is allowed when `retryable`.
    Close {
        reason: String,
        retryable: bool,
    },
}

impl HostMsg {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }
}

impl RelayMsg {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }
}

/// Where the room stands with its relay. The application maps it to its link icon the same way it
/// maps [`Status`](super::Status) for a client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayStatus {
    /// Not dialed, or redialing: the next [`RelayHost::tick`] at `retry_at` dials again.
    Offline {
        reason: String,
        retry_at: u64,
        attempt: u32,
    },
    Registering,
    Live {
        peers: usize,
    },
    Closed,
}

impl RelayStatus {
    pub fn is_live(&self) -> bool {
        matches!(self, RelayStatus::Live { .. })
    }
}

/// What the relay told the room, for the host's log and its panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayEvent {
    Registered {
        host_id: String,
        /// The relay's durable counter at registration.
        sequence: u64,
    },
    PeerOpened {
        client_id: String,
    },
    PeerLeft {
        client_id: String,
    },
    /// The identity was refused (another application, an expired token, another account's id);
    /// the socket is closed, the room moved nothing.
    PeerRefused {
        client_id: String,
        code: String,
    },
    /// An accepted change set is journaled at `sequence`.
    Committed {
        sequence: u64,
    },
    /// The relay could not journal an accepted change set; `sequence` is the last durable one.
    CommitFailed {
        sequence: u64,
        message: String,
        retryable: bool,
    },
    /// The room was retired. A retryable close re-registers after the backoff with a fresh token.
    Retired {
        reason: String,
        retryable: bool,
    },
}

/// The room's outbound half: one [`RoomServer`] behind one link to the relay.
///
/// Bytes go in through [`RelayHost::receive`] (a link loop calls it) or through
/// [`RelayHost::pump`] when this type owns the link; answers come back as encoded [`HostMsg`]s.
/// The socket loop is the host's: the adapter never opens a listener and never reads a clock.
pub struct RelayHost<A: Authenticator> {
    room: RoomServer<A>,
    endpoint: RelayEndpoint,
    link: Option<Box<dyn Link>>,
    status: RelayStatus,
    attempt: u32,
    open: BTreeSet<String>,
    events: Vec<RelayEvent>,
    /// The relay's durable counter: the position of the last journaled change set it acknowledged,
    /// or the position it reported at registration.
    committed: u64,
}

impl<A: Authenticator> fmt::Debug for RelayHost<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayHost").field("endpoint", &self.endpoint).field("status", &self.status).field("open", &self.open).finish_non_exhaustive()
    }
}

impl<A: Authenticator> RelayHost<A> {
    /// A room that will register at `endpoint`. Nothing is dialed until [`RelayHost::connect`] or
    /// [`RelayHost::begin`].
    pub fn new(room: RoomServer<A>, endpoint: RelayEndpoint) -> Self {
        RelayHost { room, endpoint, link: None, status: RelayStatus::Closed, attempt: 0, open: BTreeSet::new(), events: Vec::new(), committed: 0 }
    }

    /// Dial the relay through `dialer` and keep the link. An `Open` event makes [`RelayHost::pump`]
    /// write the register frame; a refused dial is an [`RelayStatus::Offline`] with the shared
    /// backoff, so the loop is `tick` either way.
    pub fn connect(&mut self, dialer: &dyn Dial, now: u64) -> Result<(), LinkError> {
        if let Some(mut link) = self.link.take() {
            link.close();
        }
        match dialer.dial(&self.endpoint.url) {
            Ok(link) => {
                self.link = Some(link);
                self.status = RelayStatus::Registering;
                Ok(())
            }
            Err(error) => {
                self.schedule_retry(error.to_string(), now);
                Err(error)
            }
        }
    }

    /// The register frame, for a host that owns the socket itself. A no-op while the room is
    /// already registering or live, so a loop can call it on every tick.
    pub fn begin(&mut self, now: u64) -> Result<Option<Vec<u8>>, WireError> {
        if matches!(self.status, RelayStatus::Registering | RelayStatus::Live { .. }) {
            return Ok(None);
        }
        self.status = RelayStatus::Registering;
        Ok(Some(self.register(now)?))
    }

    fn register(&self, now: u64) -> Result<Vec<u8>, WireError> {
        Ok(HostMsg::Register {
            token: self.endpoint.token.clone(),
            app: self.room.app().to_string(),
            doc: self.room.doc().to_string(),
            host_id: self.endpoint.host_id.clone(),
            now,
        }
        .encode()?)
    }

    /// One turn of the socket loop: poll the link, dispatch what arrived, write the answers. A
    /// broken link retires the room's peers and schedules the redial; it is never a panic.
    pub fn pump(&mut self, now: u64) {
        let Some(mut link) = self.link.take() else { return };
        let mut failure: Option<String> = None;
        while let Some(event) = link.poll() {
            match event {
                LinkEvent::Open => {
                    self.status = RelayStatus::Registering;
                    match self.register(now) {
                        Ok(frame) => {
                            if let Err(error) = link.send(frame) {
                                failure = Some(error.to_string());
                                break;
                            }
                        }
                        Err(error) => {
                            failure = Some(error.to_string());
                            break;
                        }
                    }
                }
                LinkEvent::Bytes(bytes) => match self.receive(&bytes, now) {
                    Ok(outbound) => {
                        let mut broken = None;
                        for message in outbound {
                            if let Err(error) = link.send(message) {
                                broken = Some(error.to_string());
                                break;
                            }
                        }
                        if let Some(reason) = broken {
                            failure = Some(reason);
                            break;
                        }
                    }
                    Err(error) => {
                        failure = Some(error.to_string());
                        break;
                    }
                },
                LinkEvent::Closed { reason } => {
                    failure = Some(reason);
                    break;
                }
            }
        }
        match failure {
            Some(reason) => {
                link.close();
                self.dropped(reason, now);
            }
            None => self.link = Some(link),
        }
    }

    /// Dispatch one relay frame. Answers are encoded [`HostMsg`]s for the caller's link.
    ///
    /// Every client message is bound to the virtual socket it arrived on, so one relay cannot
    /// speak for another peer; the room verifies the client's own token at its first frame.
    pub fn receive(&mut self, bytes: &[u8], now: u64) -> Result<Vec<Vec<u8>>, WireError> {
        match RelayMsg::decode(bytes)? {
            RelayMsg::Registered { host_id, app, doc, sequence } => {
                if app != self.room.app() || doc != self.room.doc() {
                    return Err(WireError::Protocol("the relay registered another application or document".into()));
                }
                self.status = RelayStatus::Live { peers: self.open.len() };
                self.attempt = 0;
                self.committed = sequence;
                self.events.push(RelayEvent::Registered { host_id, sequence });
                Ok(Vec::new())
            }
            RelayMsg::PeerOpen { client_id } => {
                self.open.insert(client_id.clone());
                if self.status.is_live() {
                    self.status = RelayStatus::Live { peers: self.open.len() };
                }
                self.events.push(RelayEvent::PeerOpened { client_id });
                Ok(Vec::new())
            }
            RelayMsg::Peer { client_id, message } => self.peer(&client_id, &message, now),
            RelayMsg::PeerClosed { client_id } => {
                self.open.remove(&client_id);
                if self.status.is_live() {
                    self.status = RelayStatus::Live { peers: self.open.len() };
                }
                let deliveries = self.room.disconnect(&client_id)?;
                self.events.push(RelayEvent::PeerLeft { client_id });
                self.routes(deliveries)
            }
            RelayMsg::Pong { .. } => Ok(Vec::new()),
            RelayMsg::Committed { sequence } => {
                self.committed = sequence;
                self.events.push(RelayEvent::Committed { sequence });
                Ok(Vec::new())
            }
            RelayMsg::CommitFailed { sequence, message, retryable } => {
                self.committed = self.committed.max(sequence);
                self.events.push(RelayEvent::CommitFailed { sequence, message, retryable });
                Ok(Vec::new())
            }
            RelayMsg::Error { code, message, retryable } => {
                if retryable {
                    self.retire();
                    self.schedule_retry(format!("{code}: {message}"), now);
                } else {
                    self.retire();
                    self.status = RelayStatus::Closed;
                }
                self.events.push(RelayEvent::Retired { reason: message, retryable });
                Ok(Vec::new())
            }
            RelayMsg::Close { reason, retryable } => {
                self.retire();
                if retryable {
                    self.schedule_retry(reason.clone(), now);
                } else {
                    self.status = RelayStatus::Closed;
                }
                self.events.push(RelayEvent::Retired { reason, retryable });
                Ok(Vec::new())
            }
        }
    }

    /// One client message, dispatched into the room. The first frame for a virtual socket is its
    /// auth; a refused identity answers the peer and asks the relay to close the socket, while a
    /// protocol error on one socket is that socket's problem, not the room's.
    fn peer(&mut self, client_id: &str, message: &str, now: u64) -> Result<Vec<Vec<u8>>, WireError> {
        if !self.open.contains(client_id) {
            self.open.insert(client_id.to_string());
        }
        let bytes = message.as_bytes();
        let deliveries = if self.room.has_peer(client_id) {
            match self.room.receive(client_id, bytes, now) {
                Ok(deliveries) => deliveries,
                Err(WireError::Protocol(reason)) => return self.close_peer(client_id, &reason),
                Err(error) => return Err(error),
            }
        } else {
            match self.room.accept(bytes, now) {
                Ok(deliveries) => deliveries,
                Err(WireError::Auth(error)) => return self.refuse(client_id, &error),
                Err(WireError::Protocol(reason)) => return self.close_peer(client_id, &reason),
                Err(error) => return Err(error),
            }
        };
        self.routes(deliveries)
    }

    /// A refused identity: the peer is told with the same `Error`/`Close` pair a socket sends, and
    /// the relay drops the socket so it does not sit there unauthenticated.
    fn refuse(&mut self, client_id: &str, error: &AuthError) -> Result<Vec<Vec<u8>>, WireError> {
        self.open.remove(client_id);
        self.events.push(RelayEvent::PeerRefused { client_id: client_id.to_string(), code: error.code.to_string() });
        let mut out = Vec::with_capacity(3);
        for message in [
            ServerMsg::Error { code: error.code.into(), message: error.message.into(), retryable: error.retryable },
            ServerMsg::Close { reason: error.message.into(), retryable: error.retryable },
        ] {
            out.push(self.out(Route::One { client_id: client_id.to_string() }, &message)?);
        }
        out.push(HostMsg::ClosePeer { client_id: client_id.to_string(), reason: error.message.into() }.encode()?);
        Ok(out)
    }

    /// A socket that broke its own protocol: close it, keep the room.
    fn close_peer(&mut self, client_id: &str, reason: &str) -> Result<Vec<Vec<u8>>, WireError> {
        self.open.remove(client_id);
        self.events.push(RelayEvent::PeerRefused { client_id: client_id.to_string(), code: "protocol".into() });
        let close = ServerMsg::Close { reason: reason.to_string(), retryable: false };
        Ok(vec![
            self.out(Route::One { client_id: client_id.to_string() }, &close)?,
            HostMsg::ClosePeer { client_id: client_id.to_string(), reason: reason.to_string() }.encode()?,
        ])
    }

    fn routes(&mut self, deliveries: Vec<Delivery>) -> Result<Vec<Vec<u8>>, WireError> {
        let mut out = Vec::with_capacity(deliveries.len());
        for delivery in deliveries {
            let to = match delivery.to {
                Audience::One(client_id) => Route::One { client_id },
                Audience::AllExcept(client_id) => Route::AllExcept { client_id },
                Audience::All => Route::All,
            };
            let message =
                String::from_utf8(delivery.bytes).map_err(|_| WireError::Protocol("the room answered bytes that are not JSON text".into()))?;
            // A durable answer is committed even when its audience is empty: the journal keeps the
            // accepted set for the room's rebuild, not only for the peers that happen to be online.
            if delivery.durable {
                out.push(HostMsg::Commit { body: message.clone() }.encode()?);
            }
            out.push(HostMsg::Out { to, message }.encode()?);
        }
        Ok(out)
    }

    fn out(&mut self, to: Route, message: &ServerMsg) -> Result<Vec<u8>, WireError> {
        let message =
            String::from_utf8(message.encode()?).map_err(|_| WireError::Protocol("the room answered bytes that are not JSON text".into()))?;
        Ok(HostMsg::Out { to, message }.encode()?)
    }

    /// The host's cabinet token expired or is about to: store the fresh one and allow an immediate
    /// register on the next tick. A live room keeps its session; the relay closes it on expiry.
    /// A relay that refused the old ticket as non-retryable left the room `Closed`, and the fresh
    /// token is exactly what reopens it, so `refresh` is the transition back to `Offline`.
    pub fn refresh(&mut self, token: Token, now: u64) {
        self.endpoint.token = token;
        self.status = match self.status.clone() {
            RelayStatus::Offline { retry_at, attempt, .. } => {
                RelayStatus::Offline { reason: "the cabinet issued a fresh token".into(), retry_at: now.min(retry_at), attempt }
            }
            RelayStatus::Closed => RelayStatus::Offline { reason: "the cabinet issued a fresh token".into(), retry_at: now, attempt: self.attempt },
            link => link,
        };
    }

    /// The logical clock. When the backoff has elapsed the room dials again; a room that is
    /// already live is left alone.
    pub fn tick(&mut self, dialer: &dyn Dial, now: u64) -> Result<(), LinkError> {
        let RelayStatus::Offline { retry_at, .. } = self.status else { return Ok(()) };
        if now < retry_at {
            return Ok(());
        }
        self.connect(dialer, now)
    }

    /// A link that broke without a frame: every peer socket is gone with it. The room keeps its
    /// locks (keyed on the session), drops the peers' presence and schedules the redial.
    pub fn disconnect(&mut self, reason: impl Into<String>, now: u64) {
        self.link = None;
        self.retire();
        self.schedule_retry(reason.into(), now);
    }

    fn dropped(&mut self, reason: String, now: u64) {
        self.link = None;
        self.retire();
        self.schedule_retry(reason, now);
    }

    fn retire(&mut self) {
        self.open.clear();
        self.room.retire_all();
    }

    fn schedule_retry(&mut self, reason: String, now: u64) {
        let attempt = self.attempt.saturating_add(1);
        self.attempt = attempt;
        self.status = RelayStatus::Offline { reason, retry_at: now.saturating_add(retry_delay(attempt)), attempt };
    }

    pub fn take_events(&mut self) -> Vec<RelayEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn status(&self) -> &RelayStatus {
        &self.status
    }

    /// The relay's durable counter: the position of the last journaled change set it acknowledged,
    /// or the position it reported at registration. The cabinet records it as the durable point.
    pub fn committed(&self) -> u64 {
        self.committed
    }

    pub fn endpoint(&self) -> &RelayEndpoint {
        &self.endpoint
    }

    /// The room this host serves; the conformance cases read its version and document.
    pub fn room(&self) -> &RoomServer<A> {
        &self.room
    }

    pub fn room_mut(&mut self) -> &mut RoomServer<A> {
        &mut self.room
    }

    /// The peers the relay has opened and not closed.
    pub fn open(&self) -> &BTreeSet<String> {
        &self.open
    }
}
