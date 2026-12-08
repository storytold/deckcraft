//! The client half of the transport: auth, frames, reconnect and the pending queue. The state
//! machine is driven by bytes and logical milliseconds. A disconnect keeps the sets the room did
//! not confirm and resends them after the next `Welcome`; the room's id dedup makes it safe.

use std::collections::VecDeque;
use std::fmt;

use crate::contract::{Reject, Role};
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
    Ready { actor: String, session_id: String, role: Role, version: u64, expires_at: u64 },
    Welcome { version: u64, snapshot: crate::snapshot::Snapshot },
    Applied { version: u64, replayed: bool },
    Rejected { reject: Reject },
    Apply { version: u64, set: ChangeSet },
    Presence { frame: PresenceFrame },
    Left { client_id: String },
    Error { code: String, message: String, retryable: bool },
    Closed { reason: String, retryable: bool },
}

/// The client transport. Bytes go in and out through the caller's [`Link`](super::Link).
pub struct Client {
    endpoint: Endpoint,
    status: Status,
    role: Option<Role>,
    version: u64,
    presence: Presence,
    /// Sets the room has not confirmed, oldest first. The room answers submits in order.
    pending: VecDeque<ChangeSet>,
    events: Vec<ClientEvent>,
    attempt: u32,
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
            events: Vec::new(),
            attempt: 0,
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
                for set in &self.pending {
                    replies.push(ClientMsg::Frame { frame: HostFrame::Submit { set: set.clone() } }.encode()?);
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
                self.pending.pop_front();
                self.status = Status::Synced;
                self.events.push(ClientEvent::Applied { version, replayed });
            }
            HostFrame::Apply { version, set } => {
                self.version = version;
                self.events.push(ClientEvent::Apply { version, set });
            }
            HostFrame::Rejected { reject } => {
                self.pending.pop_front();
                self.status = Status::Synced;
                self.events.push(ClientEvent::Rejected { reject });
            }
            HostFrame::Presence { frame } => {
                self.presence.merge(frame.clone());
                self.events.push(ClientEvent::Presence { frame });
            }
            HostFrame::Join | HostFrame::Submit { .. } | HostFrame::Leave => {}
        }
        Ok(())
    }

    pub fn submit(&mut self, set: ChangeSet) -> Result<Option<Vec<u8>>, WireError> {
        if self.status == Status::Closed || matches!(self.status, Status::Error { retryable: false, .. }) {
            return Err(WireError::State("the session is closed"));
        }
        let frame = ClientMsg::Frame { frame: HostFrame::Submit { set: set.clone() } }.encode()?;
        self.pending.push_back(set);
        if self.status.is_live() {
            self.status = Status::Syncing;
            Ok(Some(frame))
        } else {
            Ok(None)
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
        self.status = Status::Closed;
        Ok(ClientMsg::Leave.encode()?)
    }

    pub fn disconnect(&mut self, reason: impl Into<String>, now: u64) {
        if self.status == Status::Closed {
            return;
        }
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
        self.pending.len()
    }
}

/// The deterministic backoff: `500 ms, 1 s, 2 s, …` capped at 30 s. No jitter, so tests and the
/// room's metrics agree on the schedule.
pub fn retry_delay(attempt: u32) -> u64 {
    let shift = attempt.saturating_sub(1).min(6);
    (RETRY_BASE_MS << shift).min(RETRY_CAP_MS)
}
