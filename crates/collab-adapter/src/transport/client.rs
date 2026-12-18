//! The client half of the transport: auth, frames, reconnect and the pending queue. The state
//! machine is driven by bytes and logical milliseconds. A disconnect keeps the sets the room did
//! not confirm and resends them after the next `Welcome`; the room's id dedup makes it safe.

use std::collections::{BTreeSet, VecDeque};
use std::fmt;

use crate::contract::{Reject, Role, Scope};
use crate::host::HostFrame;
use crate::ops::ChangeSet;
use crate::presence::{Presence, PresenceFrame};

use super::wire::{APP, ClientMsg, ServerMsg, Token, WireError};

/// The first reconnect waits this long; the exponential backoff is capped at [`RETRY_CAP_MS`].
pub const RETRY_BASE_MS: u64 = 500;
pub const RETRY_CAP_MS: u64 = 30_000;

/// Where the client connects and who it claims to be. The token is redacted in `Debug`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub url: String,
    pub token: Token,
    pub client_id: String,
    pub app: String,
    pub doc: String,
}

impl Endpoint {
    pub fn new(url: impl Into<String>, token: Token, client_id: impl Into<String>, doc: impl Into<String>) -> Self {
        Endpoint { url: url.into(), token, client_id: client_id.into(), app: APP.to_string(), doc: doc.into() }
    }
}

/// What the panel and the status bar show; the application maps it to its `LinkState`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Synced,
    Syncing,
    Offline { reason: String, retry_at: u64, attempt: u32 },
    Error { message: String, retryable: bool },
    Closed,
}

impl Status {
    pub fn is_live(&self) -> bool {
        matches!(self, Status::Synced | Status::Syncing)
    }
}

/// One thing the room told the client. The application applies `Apply`/`Welcome` snapshots to its
/// replica, merges `Presence` and shows the rest in the status bar.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientEvent {
    Ready {
        actor: String,
        session_id: String,
        role: Role,
        version: u64,
        expires_at: u64,
    },
    Welcome {
        version: u64,
        snapshot: crate::snapshot::Snapshot,
    },
    Applied {
        version: u64,
        replayed: bool,
    },
    Rejected {
        reject: Reject,
    },
    /// The room refused a history move: a viewer, a spent stack, or a step a later change
    /// crossed. Nothing moved; the document stays where the room has it.
    HistoryRefused {
        reject: Reject,
    },
    Apply {
        version: u64,
        set: ChangeSet,
    },
    Presence {
        frame: PresenceFrame,
    },
    /// A lock answer: `holder` is the live session that kept the scope, `None` means granted.
    Locked {
        scope: Scope,
        holder: Option<String>,
        expires_at: u64,
    },
    Unlocked {
        released: bool,
    },
    Left {
        client_id: String,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
    Closed {
        reason: String,
        retryable: bool,
    },
}

/// One request the room answers in the order it received it: a set it accepts or refuses, or a
/// scope lock it grants or names a holder for. The queue survives a reconnect, so an unconfirmed
/// set is resent and a lock the peer held is refreshed under the same session.
#[derive(Clone, Debug, PartialEq)]
enum Request {
    Set(ChangeSet),
    Lock(Scope),
}

/// The client transport. Bytes go in and out through the caller's [`Link`](super::Link).
pub struct Client {
    endpoint: Endpoint,
    status: Status,
    role: Option<Role>,
    version: u64,
    presence: Presence,
    /// Requests the room has not answered, oldest first. The room answers in order.
    pending: VecDeque<Request>,
    /// The scope locks this side believes it holds; a reconnect refreshes them and a refusal
    /// drops the scope back out.
    held: BTreeSet<Scope>,
    events: Vec<ClientEvent>,
    attempt: u32,
    /// A history move this side asked for and the room has not answered yet. It is not replayed
    /// after a reconnect: the answer already moved the room, so a resend would move it twice.
    history: bool,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.endpoint)
            .field("status", &self.status)
            .field("role", &self.role)
            .field("version", &self.version)
            .field("pending", &self.pending.len())
            .finish()
    }
}

impl Client {
    pub fn new(endpoint: Endpoint) -> Self {
        Client {
            endpoint,
            status: Status::Closed,
            role: None,
            version: 0,
            presence: Presence::default(),
            pending: VecDeque::new(),
            held: BTreeSet::new(),
            events: Vec::new(),
            attempt: 0,
            history: false,
        }
    }

    /// Start (or restart) the connection: returns the auth frame to send. A no-op while live.
    pub fn begin(&mut self) -> Result<Option<Vec<u8>>, WireError> {
        if self.status.is_live() || self.status == Status::Connecting {
            return Ok(None);
        }
        self.status = Status::Connecting;
        Ok(Some(self.auth()?))
    }

    fn auth(&self) -> Result<Vec<u8>, WireError> {
        let last_version = (self.version > 0).then_some(self.version);
        Ok(ClientMsg::Auth {
            token: self.endpoint.token.clone(),
            client_id: self.endpoint.client_id.clone(),
            app: self.endpoint.app.clone(),
            doc: self.endpoint.doc.clone(),
            last_version,
        }
        .encode()?)
    }

    /// A frame from the room. Returns the frames this side answers with (a `Pong`, or the pending
    /// sets resent after `Welcome`).
    pub fn receive(&mut self, bytes: &[u8], now: u64) -> Result<Vec<Vec<u8>>, WireError> {
        let message = ServerMsg::decode(bytes)?;
        let mut replies = Vec::new();
        match message {
            ServerMsg::Welcome { actor, session_id, role, app: _, version, expires_at } => {
                self.role = Some(role);
                self.version = self.version.max(version);
                self.attempt = 0;
                self.status = Status::Synced;
                self.events.push(ClientEvent::Ready { actor, session_id, role, version: self.version, expires_at });
                // A lock is keyed on the session, so the reconnect refreshes the scopes this side
                // held before the socket dropped, then resends the unmet requests in order.
                for scope in &self.held {
                    replies.push(ClientMsg::Frame { frame: HostFrame::Lock { scope: scope.clone() } }.encode()?);
                }
                for request in &self.pending {
                    replies.push(clientside(request)?);
                }
            }
            ServerMsg::Frame { frame } => self.frame(frame)?,
            ServerMsg::Pong { .. } => {}
            ServerMsg::Left { client_id } => {
                self.presence.remove_actor(&client_id);
                self.events.push(ClientEvent::Left { client_id });
            }
            ServerMsg::Error { code, message, retryable } => {
                if retryable {
                    self.schedule_retry(message.clone(), self.attempt, now);
                } else {
                    self.status = Status::Error { message: message.clone(), retryable };
                }
                self.events.push(ClientEvent::Error { code, message, retryable });
            }
            ServerMsg::Close { reason, retryable } => {
                if retryable {
                    self.schedule_retry(reason.clone(), self.attempt.saturating_add(1), now);
                } else {
                    self.status = Status::Error { message: reason.clone(), retryable: false };
                }
                self.events.push(ClientEvent::Closed { reason, retryable });
            }
        }
        Ok(replies)
    }

    fn frame(&mut self, frame: HostFrame) -> Result<(), WireError> {
        match frame {
            HostFrame::Welcome { version, presence, snapshot } => {
                self.version = self.version.max(version);
                self.presence.merge(presence);
                self.events.push(ClientEvent::Welcome { version: self.version, snapshot });
            }
            HostFrame::Accepted { version, replayed } => {
                self.version = version;
                // A history request is answered with the verdict too, and it names no set: there
                // is nothing to pop, and its rollback arrives as the next `Apply`.
                if !std::mem::take(&mut self.history) {
                    self.pending.pop_front();
                }
                self.status = Status::Synced;
                self.events.push(ClientEvent::Applied { version, replayed });
            }
            HostFrame::Apply { version, set } => {
                self.version = version;
                self.events.push(ClientEvent::Apply { version, set });
            }
            HostFrame::Rejected { reject } => {
                if std::mem::take(&mut self.history) {
                    self.status = Status::Synced;
                    self.events.push(ClientEvent::HistoryRefused { reject });
                } else {
                    // The room answers in order, so the refusal belongs to the oldest request: a
                    // set (Stale/Invalid/…) or, for a viewer, the lock it was never allowed to take.
                    self.pending.pop_front();
                    self.status = Status::Synced;
                    self.events.push(ClientEvent::Rejected { reject });
                }
            }
            HostFrame::Locked { scope, holder, expires_at } => {
                self.pending.retain(|request| !matches!(request, Request::Lock(held) if held == &scope));
                if holder.is_none() {
                    self.held.insert(scope.clone());
                } else {
                    self.held.remove(&scope);
                }
                self.events.push(ClientEvent::Locked { scope, holder, expires_at });
            }
            HostFrame::Unlocked { released } => self.events.push(ClientEvent::Unlocked { released }),
            HostFrame::Presence { frame } => {
                self.presence.merge(frame.clone());
                self.events.push(ClientEvent::Presence { frame });
            }
            HostFrame::Join
            | HostFrame::Submit { .. }
            | HostFrame::Leave
            | HostFrame::Lock { .. }
            | HostFrame::Unlock { .. }
            | HostFrame::History { .. } => {}
        }
        Ok(())
    }

    /// Ask the room to move this peer's history. A history move belongs to the room: the caller
    /// never hands in a set or a stack, so the request only asks the host to move the stack it
    /// holds for this identity. It is not queued for a reconnect — a replay after an answer was
    /// lost would move the same stack twice — and it travels only when the socket is live and
    /// nothing else of this side waits for an answer, so the room's answers stay in order.
    pub fn history(&mut self, undo: bool) -> Result<Option<Vec<u8>>, WireError> {
        if self.history {
            return Err(WireError::State("a history move is already in flight"));
        }
        if !self.status.is_live() {
            return Err(WireError::State("the room is not reachable"));
        }
        if !self.pending.is_empty() {
            return Err(WireError::State("a request is still in flight"));
        }
        self.history = true;
        Ok(Some(ClientMsg::Frame { frame: HostFrame::History { undo } }.encode()?))
    }

    /// Whether this side waits for the room's answer to a history move.
    pub fn awaiting_history(&self) -> bool {
        self.history
    }

    pub fn submit(&mut self, set: ChangeSet) -> Result<Option<Vec<u8>>, WireError> {
        if self.status == Status::Closed || matches!(self.status, Status::Error { retryable: false, .. }) {
            return Err(WireError::State("the session is closed"));
        }
        let frame = ClientMsg::Frame { frame: HostFrame::Submit { set: set.clone() } }.encode()?;
        self.pending.push_back(Request::Set(set));
        Ok(self.queued(frame))
    }

    /// Ask the room for a scope lock, the structured-command path. A sync answer arrives as
    /// [`ClientEvent::Locked`]; a viewer's request comes back [`ClientEvent::Rejected`]. While
    /// offline the request is queued and travels with the reconnect.
    pub fn lock(&mut self, scope: Scope) -> Result<Option<Vec<u8>>, WireError> {
        if self.status == Status::Closed || matches!(self.status, Status::Error { retryable: false, .. }) {
            return Err(WireError::State("the session is closed"));
        }
        let frame = ClientMsg::Frame { frame: HostFrame::Lock { scope: scope.clone() } }.encode()?;
        if !self.pending.contains(&Request::Lock(scope.clone())) {
            self.pending.push_back(Request::Lock(scope));
        }
        Ok(self.queued(frame))
    }

    /// Drop a lock this side holds. Unlike a request, this is sent immediately: an unlock for a
    /// scope the room no longer holds releases nothing and is safe to lose with a socket.
    pub fn unlock(&mut self, scope: Scope) -> Result<Vec<u8>, WireError> {
        self.held.remove(&scope);
        self.pending.retain(|request| !matches!(request, Request::Lock(held) if held == &scope));
        Ok(ClientMsg::Frame { frame: HostFrame::Unlock { scope } }.encode()?)
    }

    fn queued(&mut self, frame: Vec<u8>) -> Option<Vec<u8>> {
        if self.status.is_live() {
            self.status = Status::Syncing;
            Some(frame)
        } else {
            None
        }
    }

    pub fn publish(&mut self, frame: PresenceFrame) -> Result<Option<Vec<u8>>, WireError> {
        if !self.status.is_live() {
            return Ok(None);
        }
        Ok(Some(ClientMsg::Frame { frame: HostFrame::Presence { frame } }.encode()?))
    }

    pub fn leave(&mut self) -> Result<Vec<u8>, WireError> {
        self.pending.clear();
        self.held.clear();
        self.status = Status::Closed;
        Ok(ClientMsg::Leave.encode()?)
    }

    pub fn disconnect(&mut self, reason: impl Into<String>, now: u64) {
        if self.status == Status::Closed {
            return;
        }
        // An answer the closed socket carried is gone; the request is not replayed, because the
        // room may already have moved the stack it named.
        self.history = false;
        let attempt = self.attempt.saturating_add(1);
        self.schedule_retry(reason.into(), attempt, now);
    }

    fn schedule_retry(&mut self, reason: String, attempt: u32, now: u64) {
        let attempt = attempt.max(1);
        self.attempt = attempt;
        let retry_at = now.saturating_add(retry_delay(attempt));
        self.status = Status::Offline { reason, retry_at, attempt };
    }

    /// The room's logical clock. When the backoff has elapsed, returns the auth frame to send.
    pub fn tick(&mut self, now: u64) -> Result<Option<Vec<u8>>, WireError> {
        let Status::Offline { retry_at, .. } = self.status.clone() else { return Ok(None) };
        if now < retry_at {
            return Ok(None);
        }
        self.status = Status::Connecting;
        Ok(Some(self.auth()?))
    }

    pub fn take_events(&mut self) -> Vec<ClientEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn presence(&self) -> &Presence {
        &self.presence
    }

    pub fn pending_len(&self) -> usize {
        self.pending.iter().filter(|request| matches!(request, Request::Set(_))).count()
    }

    /// The scopes this side believes it holds; a reconnect refreshes them.
    pub fn held(&self) -> &BTreeSet<Scope> {
        &self.held
    }
}

/// The bytes one queued request would send. A resent set keeps its id, so the room dedups it.
fn clientside(request: &Request) -> Result<Vec<u8>, WireError> {
    let frame = match request {
        Request::Set(set) => HostFrame::Submit { set: set.clone() },
        Request::Lock(scope) => HostFrame::Lock { scope: scope.clone() },
    };
    Ok(ClientMsg::Frame { frame }.encode()?)
}

/// The deterministic backoff: `500 ms, 1 s, 2 s, …` capped at 30 s. No jitter, so tests and the
/// room's metrics agree on the schedule.
pub fn retry_delay(attempt: u32) -> u64 {
    let shift = attempt.saturating_sub(1).min(6);
    (RETRY_BASE_MS << shift).min(RETRY_CAP_MS)
}
