//! The web host bridge: the transport seam on the authoritative side.
//!
//! The socket, the relay and the JWT exchange stay outside this crate. What a host needs from the
//! adapter is a small, testable seam: turn a peer's inbound frame into a [`Session`] call, turn
//! the result back into a frame, and hand a newcomer the state it needs. [`Host`] is that seam — it
//! owns the authoritative room (a `Session` and the room's [`LockTable`]) and dispatches frames;
//! it never reads a socket and never encodes a transport message of its own.
//!
//! A frame is the data half of one transport message. [`HostFrame`] carries a join, a change set, a
//! presence batch or a leave inbound, and a welcome, an accept, an apply, a reject or a presence
//! fan-out outbound. Both halves encode to the same JSON bytes, so the host can pass them through a
//! relay untouched (RFC-0020 constraint 4) and a peer can decode exactly what another encoded.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contract::{Reject, Role, RoleGate, Scope};
use crate::locks::{HeldLock, LockTable};
use crate::ops::ChangeSet;
use crate::presence::PresenceFrame;
use crate::session::Session;
use crate::snapshot::Snapshot;

/// Who a connection is: the actor id and the role the host resolved from the JWT. The socket is
/// not here; the same [`Peer`] survives a reconnect so locks stay keyed on the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub actor: String,
    pub role: Role,
}

impl Peer {
    pub fn new(actor: impl Into<String>, role: Role) -> Self {
        Peer { actor: actor.into(), role }
    }
}

/// One transport message, inbound or outbound. The variants share one JSON shape so a relay can
/// pass a frame through opaque; [`Host::receive`] accepts the inbound ones and answers with the
/// outbound ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostFrame {
    /// A peer asks to take part. Answered with [`HostFrame::Welcome`].
    Join,
    /// The state a joining peer starts from: the current version, the current presence and a
    /// [`Snapshot`] image it can replay into a replica of its own.
    Welcome { version: u64, presence: PresenceFrame, snapshot: Snapshot },
    /// A peer's ordered change set. The room checks its lock through [`Host::receive`].
    Submit { set: ChangeSet },
    /// The set was accepted; `version` is the new head.
    Accepted { version: u64, replayed: bool },
    /// The accepted set, for the other replicas. The author already applied it optimistically
    /// and gets [`HostFrame::Accepted`] instead; a relay fans this out to every other peer, which
    /// applies it through `Session::apply_remote`. It is outbound-only on the host.
    Apply { version: u64, set: ChangeSet },
    /// The set was refused; nothing moved.
    Rejected { reject: Reject },
    /// Take the room's scope lock, the structured-command path. Answered with [`HostFrame::Locked`],
    /// or with a [`HostFrame::Rejected`] when the role forbids writing at all.
    Lock { scope: Scope },
    /// Drop a live lock this peer holds. Answered with [`HostFrame::Unlocked`]; a scope it does not
    /// hold is not an error and releases nothing.
    Unlock { scope: Scope },
    /// The answer to a [`HostFrame::Lock`]. `holder` is the live session that kept the scope (the
    /// peer asks again after `expires_at`); when `holder` is `None` the lock is granted until
    /// `expires_at`. Locks are keyed on the session, so a reconnect re-takes its own.
    Locked { scope: Scope, holder: Option<String>, expires_at: u64 },
    /// Whether a live lock of this peer was released.
    Unlocked { released: bool },
    /// A presence batch. Inbound it is merged; outbound it is the room's current state to fan out.
    Presence { frame: PresenceFrame },
    /// A peer asks the room to move its own history: `undo` takes back its latest step, `redo`
    /// replays the step an undo took back. Inbound only. The room answers with the journaled
    /// rollback as an [`HostFrame::Apply`] for every replica, the actor's included — it is not a
    /// client-submitted history set, so the peer never hands in images or proves a stack of its
    /// own; the stack the room keeps for the actor is the one that moves.
    History { undo: bool },
    /// The peer's session ends: its locks are released and its presence removed.
    Leave,
}

impl HostFrame {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }
}

/// The authoritative room behind the host: one [`Session`], the room's scope locks and the role
/// roster. The host owns it, dispatches decoded frames into it and reads frames back out.
pub struct Host {
    session: Session,
    locks: LockTable,
    /// The room's own record of who may do what. A role is recorded when an actor first joins and
    /// is then the room's to change (`grant`), so a live participant's next frame is gated with
    /// the new role instead of the one its socket authenticated with.
    roles: BTreeMap<String, Role>,
}

impl Host {
    pub fn new(session: Session, locks: LockTable) -> Self {
        Host { session, locks, roles: BTreeMap::new() }
    }

    /// A room opened from a stored image. The journal is replayed here, so the peer sees the head
    /// and a rebuilt `Texts`/history, not a trusted document.
    pub fn from_snapshot(snapshot: Snapshot, locks: LockTable) -> Result<Self, Reject> {
        Ok(Host { session: Session::restore(snapshot)?, locks, roles: BTreeMap::new() })
    }

    /// The role the room holds for `actor`, once it joined or was granted one.
    pub fn role_of(&self, actor: &str) -> Option<Role> {
        self.roles.get(actor).copied()
    }

    /// The role a frame from `peer` is gated with: the room's own record when it has one, else the
    /// role the peer joined with.
    fn gate_of(&self, peer: &Peer) -> RoleGate {
        RoleGate::new(self.roles.get(&peer.actor).copied().unwrap_or(peer.role))
    }

    /// Grant or change a participant's role on the live room. It applies to that participant's
    /// next frame, not only to its next connection; a demotion to a viewer releases the scope
    /// locks a viewer may not hold, so the room is not blocked by a grant that no longer writes.
    /// The previous role is returned when the room had one.
    pub fn grant(&mut self, actor: impl Into<String>, role: Role) -> Option<Role> {
        let actor = actor.into();
        let previous = self.roles.insert(actor.clone(), role);
        if previous.is_some_and(Role::may_write) && !role.may_write() {
            self.locks.release_actor(&actor);
        }
        previous
    }

    /// End a participant's access: the room's role record, its locks and its presence go, and the
    /// answer is the presence removal to fan out. A ticket that was not already closed is refused
    /// by the transport, which remembers the revoked grant (`RoomServer::revoke`).
    pub fn revoke(&mut self, actor: &str) -> HostFrame {
        self.roles.remove(actor);
        self.leave(&Peer::new(actor, Role::Viewer))
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    pub fn locks(&self) -> &LockTable {
        &self.locks
    }

    pub fn locks_mut(&mut self) -> &mut LockTable {
        &mut self.locks
    }

    /// The current image of the room, for a host that checkpoints or hands it to a newcomer.
    pub fn snapshot(&self) -> Snapshot {
        self.session.snapshot()
    }

    /// The answer to a [`HostFrame::Join`]. It carries the current version, the presence handoff
    /// (no journal replay, no version move) and the snapshot the peer replays into a replica.
    pub fn welcome(&self) -> HostFrame {
        HostFrame::Welcome { version: self.session.join(), presence: self.session.presence().handoff(), snapshot: self.session.snapshot() }
    }

    /// Whether `actor` has a step this room can take back, for the pane's history rows. The
    /// per-actor history belongs to the room; a replica has no stack of its own to ask.
    pub fn can_undo(&self, actor: &str) -> bool {
        self.session.can_undo(actor)
    }

    /// Whether `actor` has a step to replay after an undo.
    pub fn can_redo(&self, actor: &str) -> bool {
        self.session.can_redo(actor)
    }

    /// Take back `peer`'s latest edit on the authoritative room.
    ///
    /// A history move is never a client-submitted set — the wire refuses one by design, because a
    /// restore is written from images the room captured, not from a stack the caller proved — so
    /// this is the host's own entry point, reached by the cabinet's call or by a peer's
    /// [`HostFrame::History`] request. The room moves the stack it holds for the actor and
    /// answers with the journaled set as a [`HostFrame::Apply`] for every replica, the actor's
    /// included, so a window that never sent the set still shows the same rollback. A viewer, or
    /// a step a later change crossed, answers [`HostFrame::Rejected`] and moves nothing.
    pub fn undo(&mut self, peer: &Peer) -> Vec<HostFrame> {
        self.history_move(peer, true)
    }

    /// Replay the step `peer`'s latest undo took back, as an [`HostFrame::Apply`].
    pub fn redo(&mut self, peer: &Peer) -> Vec<HostFrame> {
        self.history_move(peer, false)
    }

    fn history_move(&mut self, peer: &Peer, undo: bool) -> Vec<HostFrame> {
        let gate = self.gate_of(peer);
        let applied = if undo { self.session.undo(gate, &peer.actor) } else { self.session.redo(gate, &peer.actor) };
        match applied {
            Ok(applied) => match self.session.journal().last() {
                Some(set) => vec![HostFrame::Apply { version: applied.version, set: set.clone() }],
                None => vec![HostFrame::Rejected { reject: Reject::invalid("the history move was not journaled") }],
            },
            Err(reject) => vec![HostFrame::Rejected { reject }],
        }
    }

    /// Dispatch one decoded inbound frame. A business refusal is a [`HostFrame::Rejected`] answer,
    /// not a Rust error: the host relays it to the peer. An outbound-only frame is ignored, so a
    /// caller that echoes a frame back cannot loop. `now` is the transport's logical tick, shared
    /// with the lock table.
    /// A peer publishes presence. The entries are its own: a frame that names another actor, or
    /// that carries a removal (only a host may remove), is refused, not merged. The answer is the
    /// room's current state to fan out.
    pub fn receive(&mut self, peer: &Peer, frame: HostFrame, now: u64) -> Vec<HostFrame> {
        match frame {
            // A join records the role the host resolved, unless the room already holds one: a
            // later grant is the room's decision and a rejoin does not quietly undo it.
            HostFrame::Join => {
                self.roles.entry(peer.actor.clone()).or_insert(peer.role);
                vec![self.welcome()]
            }
            HostFrame::Submit { set } => {
                // A set is authored by the peer that authenticated, never by a name it typed in.
                // Without this a peer could borrow another's presentation lock and history.
                if set.actor != peer.actor {
                    return vec![HostFrame::Rejected { reject: Reject::forbidden("a change set must be authored by the authenticated peer") }];
                }
                // `submit_locked` checks the role and the room's lock table; a refused set moves
                // nothing. The two fields are borrowed disjointly, so the session can read the
                // table it is gated by. The same set goes back out as an `Apply` for the other
                // replicas; a relay delivers it to every peer but the author.
                let echo = set.clone();
                match self.session.submit_locked(self.gate_of(peer), &self.locks, set, now) {
                    Ok(accepted) => vec![
                        HostFrame::Accepted { version: accepted.version, replayed: accepted.replayed },
                        HostFrame::Apply { version: accepted.version, set: echo },
                    ],
                    Err(reject) => vec![HostFrame::Rejected { reject }],
                }
            }
            HostFrame::Presence { frame } => {
                if !frame.removed.is_empty() {
                    return vec![HostFrame::Rejected { reject: Reject::forbidden("only the host removes a participant") }];
                }
                if frame.entries.iter().any(|entry| entry.actor != peer.actor) {
                    return vec![HostFrame::Rejected {
                        reject: Reject::forbidden("a presence frame must carry only the authenticated peer's entries"),
                    }];
                }
                // The accepted delta is what other replicas need; a room-wide handoff would clone
                // every historical tombstone on each routine update. A joining peer still gets
                // the full handoff in `welcome`.
                let accepted = frame.clone();
                self.session.presence_mut().merge(frame);
                vec![HostFrame::Presence { frame: accepted }]
            }
            // The scope lock over the wire: the structured path a remote peer needs before it can
            // submit. A viewer is refused at the seam; a live foreign lock answers its holder so
            // the peer can retry after the expiry instead of guessing.
            HostFrame::Lock { scope } => {
                if let Err(reject) = self.gate_of(peer).check_write() {
                    return vec![HostFrame::Rejected { reject }];
                }
                match self.locks.acquire(scope.clone(), &peer.actor, now) {
                    Ok(lock) => vec![HostFrame::Locked { scope, holder: None, expires_at: lock.expires_at }],
                    Err(error) => vec![HostFrame::Locked { scope, holder: Some(error.holder), expires_at: error.expires_at }],
                }
            }
            HostFrame::Unlock { scope } => vec![HostFrame::Unlocked { released: self.locks.release(&scope, &peer.actor) }],
            // The peer's own history move. The room holds the per-actor stack, so the request is
            // answered exactly as the cabinet's host call is: the journaled rollback as an apply
            // for every replica, the actor's included. Nothing the peer sent is taken as a set.
            HostFrame::History { undo } => self.history_move(peer, undo),
            // A session end, not a socket close: `leave` drops every lock of the actor and its
            // presence, and answers with the removal existing replicas apply. A reconnect under
            // the same identity keeps nothing stale.
            HostFrame::Leave => vec![self.leave(peer)],
            // Outbound-only frames are not inputs.
            HostFrame::Welcome { .. }
            | HostFrame::Accepted { .. }
            | HostFrame::Apply { .. }
            | HostFrame::Rejected { .. }
            | HostFrame::Locked { .. }
            | HostFrame::Unlocked { .. } => Vec::new(),
        }
    }

    /// Take a scope lock for `peer`, refusing a viewer. A reconnect under the same actor refreshes.
    pub fn acquire(&mut self, peer: &Peer, scope: Scope, now: u64) -> Result<HeldLock, Reject> {
        self.session.acquire_lock(self.gate_of(peer), &mut self.locks, scope, &peer.actor, now)
    }

    /// Drop one scope lock the peer holds. Returns whether it did.
    pub fn release(&mut self, peer: &Peer, scope: &Scope) -> bool {
        self.locks.release(scope, &peer.actor)
    }

    /// End the peer's session: release all its locks and remove its presence. The answer is the
    /// removal frame existing replicas apply, so a departed participant does not linger on their
    /// screens; a socket close is a disconnect a reconnecting peer recovers from, `leave` is the
    /// explicit end.
    pub fn leave(&mut self, peer: &Peer) -> HostFrame {
        self.locks.release_actor(&peer.actor);
        let removal = self.session.presence_mut().remove_actor_versioned(&peer.actor);
        HostFrame::Presence { frame: PresenceFrame { entries: Vec::new(), removed: vec![removal] } }
    }
}
