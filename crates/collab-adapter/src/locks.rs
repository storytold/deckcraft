//! The room's scope-lock table: TTL'd, refreshable, keyed on a session identity.
//!
//! RFC-0020 splits the two models. A structural command does not commute — its place in the slide
//! list, or the object it inserts, is part of it — so the relay holds an opaque lock on its
//! [`Scope`] for the session that is about to submit, and refuses a second writer. Text takes the
//! lock-free path and is never gated here: an offset step rebases past the journal tail instead.
//!
//! A lock is keyed on the **session**, never on the socket. A reconnecting peer reacquires
//! (refreshes) its own lock, and an old socket's close cannot hand it away; only an explicit end of
//! the session drops it. The table holds no timer: `now` is a caller-supplied logical tick (the
//! transport's clock), so the behaviour is deterministic in a test and the room chooses whether
//! its tick is wall time or a counter.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contract::Scope;
use crate::ops::ChangeSet;

/// One held lock. A lock is valid while `now < expires_at`; once the tick reaches it, the lock is
/// free for the next session even before a sweep removes the record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldLock {
    pub scope: Scope,
    pub actor: String,
    pub expires_at: u64,
}

/// Why a lock could not be taken (or a refresh did not apply). `holder` is empty and `expires_at`
/// zero when the scope is free, so a refresh of a free lock is not mistaken for a conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockError {
    pub scope: Scope,
    pub holder: String,
    pub expires_at: u64,
}

impl LockError {
    fn free(scope: Scope) -> Self {
        LockError { scope, holder: String::new(), expires_at: 0 }
    }
}

/// The locks an authoritative room holds, one per [`Scope`] at most.
#[derive(Clone, Debug)]
pub struct LockTable {
    ttl: u64,
    locks: BTreeMap<Scope, HeldLock>,
}

impl LockTable {
    /// `ttl` is in the same ticks as `now`: the room passes seconds or a logical step, consistently.
    pub fn new(ttl: u64) -> Self {
        LockTable { ttl, locks: BTreeMap::new() }
    }

    pub fn ttl(&self) -> u64 {
        self.ttl
    }

    /// Take the lock, or extend it when this session already holds it. An expired lock is free.
    /// A live lock held by another session answers [`LockError`] and is left untouched.
    pub fn acquire(&mut self, scope: Scope, actor: &str, now: u64) -> Result<HeldLock, LockError> {
        self.acquire_with_ttl(scope, actor, now, self.ttl)
    }

    /// Take a lock with a caller-chosen TTL, for the shared `craft-live` contract whose `acquire`
    /// carries one per call. The room's own path keeps the table TTL through [`acquire`](Self::acquire).
    pub fn acquire_with_ttl(&mut self, scope: Scope, actor: &str, now: u64, ttl: u64) -> Result<HeldLock, LockError> {
        let conflict = self.live(&scope, now).filter(|held| held.actor != actor).map(|held| (held.actor.clone(), held.expires_at));
        if let Some((holder, expires_at)) = conflict {
            return Err(LockError { scope, holder, expires_at });
        }
        let lock = HeldLock { scope: scope.clone(), actor: actor.to_string(), expires_at: now.saturating_add(ttl) };
        self.locks.insert(scope, lock.clone());
        Ok(lock)
    }

    /// Extend a lock this session already holds. A free or foreign scope is an error: a refresh is
    /// not an acquire, so a peer that lost its lock learns it instead of silently taking over.
    pub fn refresh(&mut self, scope: &Scope, actor: &str, now: u64) -> Result<HeldLock, LockError> {
        self.refresh_with_ttl(scope, actor, now, self.ttl)
    }

    /// Extend a held lock to a caller-chosen TTL, the shared contract's `refresh` form.
    pub fn refresh_with_ttl(&mut self, scope: &Scope, actor: &str, now: u64, ttl: u64) -> Result<HeldLock, LockError> {
        let (holder, expires_at) = match self.live(scope, now) {
            Some(held) => (held.actor.clone(), held.expires_at),
            None => return Err(LockError::free(scope.clone())),
        };
        if holder != actor {
            return Err(LockError { scope: scope.clone(), holder, expires_at });
        }
        let lock = HeldLock { scope: scope.clone(), actor: holder, expires_at: now.saturating_add(ttl) };
        self.locks.insert(scope.clone(), lock.clone());
        Ok(lock)
    }

    /// Drop the lock when this session holds a live one. Returns whether a lock was released.
    pub fn release(&mut self, scope: &Scope, actor: &str) -> bool {
        match self.locks.get(scope) {
            Some(held) if held.actor == actor => {
                self.locks.remove(scope);
                true
            }
            _ => false,
        }
    }

    /// Drop every lock held under this session. Called when a session ends, never when a socket
    /// closes: a reconnect keeps the session and its locks.
    pub fn release_actor(&mut self, actor: &str) -> usize {
        let before = self.locks.len();
        self.locks.retain(|_, held| held.actor != actor);
        before - self.locks.len()
    }

    /// The session holding a live lock on `scope` at `now`, if any.
    pub fn holder(&self, scope: &Scope, now: u64) -> Option<&str> {
        self.live(scope, now).map(|held| held.actor.as_str())
    }

    /// Whether this session currently holds a live lock on `scope`.
    pub fn is_held_by(&self, scope: &Scope, actor: &str, now: u64) -> bool {
        self.live(scope, now).is_some_and(|held| held.actor == actor)
    }

    /// Every live lock, for a room that reconnects a peer or reports its own grant.
    pub fn held(&self, now: u64) -> impl Iterator<Item = &HeldLock> + '_ {
        self.locks.values().filter(move |held| held.expires_at > now)
    }

    /// Remove expired records. A lock is already ignored once expired; a sweep only frees memory.
    pub fn sweep(&mut self, now: u64) -> usize {
        let before = self.locks.len();
        self.locks.retain(|_, held| held.expires_at > now);
        before - self.locks.len()
    }

    pub fn len(&self) -> usize {
        self.locks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.locks.is_empty()
    }

    /// The room's precondition for a structured submission: every structural operation in the set
    /// must be covered by a live lock the authoring session holds. A command-class set (text,
    /// formatting, a cell offset, or an undo/redo restore) passes freely — that is the lock-free
    /// path, and a structural step that arrives without its lock is refused here rather than at
    /// apply time.
    pub fn check(&self, set: &ChangeSet, now: u64) -> Result<(), LockError> {
        for op in &set.ops {
            if !op.class().is_structural() {
                continue;
            }
            let scope = op.scope();
            if !self.is_held_by(&scope, &set.actor, now) {
                return Err(match self.live(&scope, now) {
                    Some(held) => LockError { scope, holder: held.actor.clone(), expires_at: held.expires_at },
                    None => LockError::free(scope),
                });
            }
        }
        Ok(())
    }

    /// The live record for a scope, ignoring an expired one.
    fn live(&self, scope: &Scope, now: u64) -> Option<&HeldLock> {
        self.locks.get(scope).filter(|held| held.expires_at > now)
    }
}
