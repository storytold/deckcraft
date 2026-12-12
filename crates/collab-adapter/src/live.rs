//! The shared `craft-live` session contract over the room.
//!
//! RFC-0020 puts the live-session contract in the shared layer. That crate now exists — `craft-live`
//! — and DeckCraft pins it by the ADR-0016 §3 fork rule until storytold/craft-libs#8139 lands.
//! This module is the adoption: a thin `craft_live::Session` (and `craft_live::Presence`) over the
//! adapter's own seam, so a submission can cross the contract and reach exactly the room the
//! internal [`Session`] already owns. The seam stays the compatibility layer below it: the document,
//! its keys, the journal, the lock table and every inverse are untouched.
//!
//! The two vocabularies do not line up one for one, so a few decisions are explicit here:
//!
//! - The contract's `Body` carries opaque bytes. DeckCraft's [`ChangeSet`] already round-trips
//!   through JSON, so the body is the serialised set: no side queue, and a relay that passes the
//!   body through unread can hand it to another replica unchanged.
//! - `Body::Command` is the structured-command path: the named scope must be held by this session
//!   and `submit_locked` still checks every structural operation against its own scope.
//!   `Body::Crdt` is DeckCraft's lock-free path (offset text, formatting, a cell edit): the set
//!   must contain no structural operation.
//! - The contract's `SessionId` is the adapter's actor string. A [`ContractSession`] is created
//!   around a room and the peer the host authenticated, like the WordCraft wrapper: `join` reports
//!   the version the room already has and an empty tail, because the replica has applied what it
//!   was handed.
//! - Roles map in both directions. `Owner` and `Editor` share `Edit` (the owner-only cabinet
//!   commit stays in the adapter); the contract's `Comment` is a DeckCraft `Viewer`, because a
//!   commenter has no write primitive here.
//! - Presence is the contract's opaque `(kind, payload)` pair stored in the adapter's latest-wins
//!   table. The bytes and the original kind are kept in the value so a round-trip is exact; an
//!   entry published through the adapter's own API is reported as its kind and its JSON bytes.

use std::cell::{Cell, RefCell};

use craft_live::{
    Body, DocumentId, Join, JoinRequest, Joined, Lock, Peer as ContractPeer, PeerId, PeerPresence, Presence as ContractPresence, PresenceError,
    RelayId, ReplicaId, Role as ContractRole, Scope as ContractScope, Sequence, Session as LiveSession, SessionError, SessionId,
};
use serde_json::{Value, json};

use crate::contract::{Reject, RejectCode, Role, RoleGate, Scope};
use crate::host::Peer;
use crate::locks::{HeldLock, LockError, LockTable};
use crate::presence::PresenceKind;
use crate::session::Session;

/// The value key that keeps a contract payload's bytes exact inside the adapter's JSON presence.
const BYTES_KEY: &str = "craftLiveBytes";
/// The value key that keeps the contract's own `kind` string (the adapter's enum is narrower).
const KIND_KEY: &str = "craftLiveKind";
/// The value key that keeps the publishing peer's contract role for a presence snapshot.
const ROLE_KEY: &str = "craftLiveRole";

/// The contract role for an adapter role. `Owner` and `Editor` both write; the cabinet commit
/// gate stays in the adapter.
pub fn live_role(role: Role) -> ContractRole {
    match role {
        Role::Viewer => ContractRole::View,
        Role::Editor | Role::Owner => ContractRole::Edit,
    }
}

/// The adapter role for a contract role. DeckCraft has no comment permission, so a commenter is a
/// viewer, never an editor (`adapters.md`, surface 2).
pub fn adapter_role(role: ContractRole) -> Role {
    match role {
        ContractRole::View | ContractRole::Comment => Role::Viewer,
        ContractRole::Edit => Role::Editor,
    }
}

/// The contract's `kind` string for one adapter presence kind.
pub fn presence_kind(kind: PresenceKind) -> &'static str {
    match kind {
        PresenceKind::Slide => "slide",
        PresenceKind::Shapes => "shapes",
        PresenceKind::Cursor => "cursor",
        PresenceKind::Viewport => "viewport",
    }
}

fn presence_kind_from(kind: &str) -> Option<PresenceKind> {
    match kind {
        "slide" => Some(PresenceKind::Slide),
        "shapes" => Some(PresenceKind::Shapes),
        "cursor" => Some(PresenceKind::Cursor),
        "viewport" => Some(PresenceKind::Viewport),
        _ => None,
    }
}

fn role_key(role: ContractRole) -> &'static str {
    match role {
        ContractRole::View => "view",
        ContractRole::Comment => "comment",
        ContractRole::Edit => "edit",
    }
}

fn role_from_key(key: &str) -> ContractRole {
    match key {
        "view" => ContractRole::View,
        "comment" => ContractRole::Comment,
        _ => ContractRole::Edit,
    }
}

fn contract_value(kind: &str, role: ContractRole, payload: &[u8]) -> Value {
    json!({ KIND_KEY: kind, ROLE_KEY: role_key(role), BYTES_KEY: payload })
}

/// The original `(kind, role, bytes)` of a value published through the contract. `None` for a
/// value the application published through the adapter's own JSON API.
fn contract_parts(value: &Value) -> Option<(String, ContractRole, Vec<u8>)> {
    let kind = value.get(KIND_KEY)?.as_str()?.to_owned();
    let role = role_from_key(value.get(ROLE_KEY).and_then(Value::as_str).unwrap_or("edit"));
    let bytes = value.get(BYTES_KEY)?.as_array()?.iter().map(Value::as_u64).collect::<Option<Vec<u64>>>()?;
    Some((kind, role, bytes.into_iter().map(|byte| byte as u8).collect()))
}

/// A room and the peer it was authenticated as, presented as the shared `craft_live::Session`.
///
/// Every call delegates to the room, the room's lock table or the room's presence; the document,
/// its ids and the edits' inverses are untouched. The `RefCell`s let the contract's `&self`
/// methods reach the room's `&mut` calls, exactly as the contract's backend does.
pub struct ContractSession {
    document: DocumentId,
    session: RefCell<Session>,
    locks: RefCell<LockTable>,
    peer: Peer,
    clock_ms: Cell<u64>,
}

impl ContractSession {
    /// Put an opened room, its lock table and the authenticated peer behind the contract.
    pub fn new(session: Session, locks: LockTable, peer: Peer, document: impl Into<DocumentId>) -> ContractSession {
        ContractSession { document: document.into(), session: RefCell::new(session), locks: RefCell::new(locks), peer, clock_ms: Cell::new(0) }
    }

    /// The document this handle is bound to.
    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    /// The contract session id: the actor the host authenticated.
    pub fn session_id(&self) -> SessionId {
        SessionId::new(self.peer.actor.clone())
    }

    /// Borrow the room, for a sync or a read the contract does not express.
    pub fn with_session<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        f(&mut self.session.borrow_mut())
    }

    /// Give the room back to a caller that no longer needs the contract.
    pub fn into_parts(self) -> (Session, LockTable, Peer) {
        (self.session.into_inner(), self.locks.into_inner(), self.peer)
    }

    /// Move the wrapper's logical clock, so a test can let a lock expire.
    pub fn advance_ms(&self, ms: u64) {
        self.clock_ms.set(self.clock_ms.get().saturating_add(ms));
    }

    fn now(&self) -> u64 {
        self.clock_ms.get()
    }

    fn check_document(&self, document: &DocumentId) -> Result<(), SessionError> {
        if document != &self.document {
            return Err(SessionError::Invalid("this handle is bound to another document".to_owned()));
        }
        Ok(())
    }

    fn check_session(&self, document: &DocumentId, session: &SessionId) -> Result<(), SessionError> {
        self.check_document(document)?;
        if session != &self.session_id() {
            return Err(SessionError::UnknownSession);
        }
        Ok(())
    }

    fn held_locks(&self) -> Vec<Lock> {
        let now = self.now();
        let mut locks = self.locks.borrow_mut();
        locks.sweep(now);
        let mut held: Vec<Lock> = locks
            .held(now)
            .filter(|lock| lock.actor == self.peer.actor)
            .map(|lock| Lock {
                scope: ContractScope::new(lock.scope.as_str()),
                session: self.session_id(),
                expires_in_ms: lock.expires_at.saturating_sub(now),
            })
            .collect();
        held.sort_by(|left, right| left.scope.cmp(&right.scope));
        held
    }

    fn check_author(&self, set: &crate::ops::ChangeSet) -> Result<(), SessionError> {
        if set.actor != self.peer.actor {
            return Err(SessionError::Invalid("a change set must be authored by the authenticated session".to_owned()));
        }
        Ok(())
    }
}

fn contract_lock(lock: &HeldLock, session: &SessionId, now: u64) -> Lock {
    Lock { scope: ContractScope::new(lock.scope.as_str()), session: session.clone(), expires_in_ms: lock.expires_at.saturating_sub(now) }
}

fn lock_error(error: LockError) -> SessionError {
    let scope = ContractScope::new(error.scope.as_str());
    if error.holder.is_empty() { SessionError::LockRequired(scope) } else { SessionError::Locked { scope, holder: PeerId::new(error.holder) } }
}

fn map_reject(reject: Reject) -> SessionError {
    match reject.code {
        RejectCode::Forbidden => SessionError::ReadOnly,
        RejectCode::Stale => SessionError::Invalid(format!("stale: {}", reject.message)),
        RejectCode::Invalid => SessionError::Invalid(reject.message),
        RejectCode::Dead => SessionError::Invalid(format!("dead: {}", reject.message)),
        RejectCode::UndoConflict => SessionError::Invalid(format!("undo conflict: {}", reject.message)),
        RejectCode::Locked => SessionError::Invalid(format!("locked: {}", reject.message)),
    }
}

fn decode(payload: &[u8]) -> Result<crate::ops::ChangeSet, SessionError> {
    serde_json::from_slice(payload).map_err(|error| SessionError::Invalid(format!("the body does not carry a DeckCraft change set: {error}")))
}

impl LiveSession for ContractSession {
    fn join(&self, document: &DocumentId, request: &JoinRequest) -> Result<Joined, SessionError> {
        self.check_document(document)?;
        let requested = adapter_role(request.role);
        if requested != self.peer.role {
            return Err(SessionError::Invalid(format!("the room joined as {:?}; the contract asked for {requested:?}", self.peer.role)));
        }
        let version = self.session.borrow().join();
        let display = if request.display.is_empty() { self.peer.actor.clone() } else { request.display.clone() };
        Ok(Joined {
            session: self.session_id(),
            peer: ContractPeer { id: PeerId::new(self.peer.actor.clone()), display, role: live_role(self.peer.role), at: None },
            relay: RelayId::new(format!("relay:{document}")),
            sequence: Sequence(version),
            // One room serves one document; the contract asks for a granted replica identity and
            // the adapter's room has none to hand out, so the single room is replica zero.
            replica: ReplicaId(0),
            resumed: matches!(request.resume, Join::After(_) | Join::Session(_)),
            tail: Vec::new(),
            locks: self.held_locks(),
        })
    }

    fn acquire(&self, document: &DocumentId, session: &SessionId, scope: &ContractScope, ttl_ms: u64) -> Result<Lock, SessionError> {
        self.check_session(document, session)?;
        let now = self.now();
        let held = self.locks.borrow_mut().acquire_with_ttl(Scope::named(scope.as_str()), &self.peer.actor, now, ttl_ms).map_err(lock_error)?;
        Ok(contract_lock(&held, session, now))
    }

    fn refresh(&self, document: &DocumentId, session: &SessionId, scope: &ContractScope, ttl_ms: u64) -> Result<Lock, SessionError> {
        self.check_session(document, session)?;
        let now = self.now();
        let held = self.locks.borrow_mut().refresh_with_ttl(&Scope::named(scope.as_str()), &self.peer.actor, now, ttl_ms).map_err(lock_error)?;
        Ok(contract_lock(&held, session, now))
    }

    fn release(&self, document: &DocumentId, session: &SessionId, scope: &ContractScope) -> Result<(), SessionError> {
        self.check_session(document, session)?;
        let now = self.now();
        let adapter_scope = Scope::named(scope.as_str());
        let mut locks = self.locks.borrow_mut();
        if let Some(holder) = locks.holder(&adapter_scope, now).map(str::to_owned)
            && holder != self.peer.actor
        {
            return Err(SessionError::Locked { scope: scope.clone(), holder: PeerId::new(holder) });
        }
        locks.release(&adapter_scope, &self.peer.actor);
        Ok(())
    }

    fn submit(&self, document: &DocumentId, session: &SessionId, body: Body) -> Result<Sequence, SessionError> {
        self.check_session(document, session)?;
        let gate = RoleGate::new(self.peer.role);
        if !self.peer.role.may_write() {
            return Err(SessionError::ReadOnly);
        }
        match body {
            Body::Command { scope, payload } => {
                let set = decode(&payload)?;
                self.check_author(&set)?;
                let now = self.now();
                let adapter_scope = Scope::named(scope.as_str());
                {
                    let locks = self.locks.borrow();
                    if !locks.is_held_by(&adapter_scope, &self.peer.actor, now) {
                        return Err(match locks.holder(&adapter_scope, now) {
                            Some(holder) => SessionError::Locked { scope, holder: PeerId::new(holder) },
                            None => SessionError::LockRequired(scope),
                        });
                    }
                }
                let locks = self.locks.borrow();
                let applied = self.session.borrow_mut().submit_locked(gate, &locks, set, now).map_err(map_reject)?;
                Ok(Sequence(applied.version))
            }
            Body::Crdt { payload, .. } => {
                let set = decode(&payload)?;
                self.check_author(&set)?;
                if set.ops.iter().any(|op| op.class().is_structural()) {
                    return Err(SessionError::Invalid("a structural operation travels as Body::Command under its scope lock".to_owned()));
                }
                let applied = self.session.borrow_mut().submit(gate, set).map_err(map_reject)?;
                Ok(Sequence(applied.version))
            }
            Body::Frame(_) => Err(SessionError::Invalid("the adapter carries no opaque frames".to_owned())),
        }
    }

    fn leave(&self, document: &DocumentId, session: &SessionId) -> Result<(), SessionError> {
        self.check_session(document, session)?;
        self.locks.borrow_mut().release_actor(&self.peer.actor);
        self.session.borrow_mut().presence_mut().remove_actor(&self.peer.actor);
        Ok(())
    }
}

impl ContractPresence for ContractSession {
    fn publish(&self, document: &DocumentId, session: &SessionId, kind: &str, payload: Vec<u8>) -> Result<(), PresenceError> {
        if document != &self.document || session != &self.session_id() {
            return Err(PresenceError::UnknownSession);
        }
        let storage = presence_kind_from(kind).unwrap_or(PresenceKind::Viewport);
        let value = contract_value(kind, live_role(self.peer.role), &payload);
        self.session.borrow_mut().presence_mut().publish(self.peer.actor.clone(), storage, value);
        Ok(())
    }

    fn snapshot(&self, document: &DocumentId) -> Result<Vec<PeerPresence>, PresenceError> {
        if document != &self.document {
            return Err(PresenceError::UnknownSession);
        }
        let session = self.session.borrow();
        Ok(session
            .presence()
            .latest()
            .map(|entry| {
                let (kind, role, payload) = match contract_parts(&entry.value) {
                    Some((kind, role, payload)) => (kind, role, payload),
                    None => (presence_kind(entry.kind).to_owned(), ContractRole::Edit, serde_json::to_vec(&entry.value).unwrap_or_default()),
                };
                PeerPresence {
                    peer: ContractPeer { id: PeerId::new(entry.actor.clone()), display: entry.actor.clone(), role, at: None },
                    kind,
                    payload,
                }
            })
            .collect())
    }

    fn leave(&self, document: &DocumentId, session: &SessionId) -> Result<(), PresenceError> {
        if document != &self.document || session != &self.session_id() {
            return Err(PresenceError::UnknownSession);
        }
        self.session.borrow_mut().presence_mut().remove_actor(&self.peer.actor);
        Ok(())
    }
}
