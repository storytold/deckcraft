//! Ephemeral presence: latest-wins per (actor, kind), and the transport frame around it.
//!
//! Presence is never part of the version, the journal or a snapshot: publishing it moves a clock,
//! not the document. The host renders it through `craft_ui::presence::PresenceBar`; this type is
//! the projection the adapter hands over. The socket and the relay live outside this crate — what
//! is here is the data half of the transport: a [`PresenceFrame`] a peer encodes, a relay passes
//! through opaque, and a joining or reconnecting peer merges with latest-wins semantics.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What a participant is doing. The values are the app's own projection (slide, selection, cursor,
/// viewport), not the host contract's message shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresenceKind {
    Slide,
    Shapes,
    Cursor,
    Viewport,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresenceEntry {
    pub actor: String,
    pub kind: PresenceKind,
    pub value: serde_json::Value,
    /// The logical tick the value was published at; latest wins, so only the max survives.
    pub at: u64,
}

/// An actor the host removed at a logical tick. A replica merges it as a tombstone: a delayed
/// presence frame with an older or equal tick cannot restore the departed participant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceRemoval {
    pub actor: String,
    pub at: u64,
}

/// One batch of presence, the unit a peer hands to the relay and the relay fans out. It is opaque
/// to the relay (RFC-0020 constraint 4) and carries both a publish and a join handoff.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PresenceFrame {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<PresenceEntry>,
    /// Actors a host removed at `at`, so an explicit session end reaches existing replicas; a
    /// handoff carries the current tombstones too. Only the host may send a removal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<PresenceRemoval>,
}

impl PresenceFrame {
    /// The wire form: a peer's publish and the relay's fan-out carry the same bytes unchanged.
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Entries this frame carries; a removal-only frame has `len() == 0` but is not empty.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.removed.is_empty()
    }
}

/// Latest value per participant and kind. A participant that disconnects is removed; it never
/// lingers as a stale editor.
#[derive(Debug, Default)]
pub struct Presence {
    entries: BTreeMap<(String, PresenceKind), PresenceEntry>,
    /// The highest tick an actor was explicitly removed at: entries at or below it are ignored, so
    /// a delayed frame cannot bring a departed participant back.
    removed: BTreeMap<String, u64>,
    clock: u64,
}

impl Presence {
    pub fn publish(&mut self, actor: impl Into<String>, kind: PresenceKind, value: serde_json::Value) -> u64 {
        let actor = actor.into();
        // The local clock advances only on a local publish; a remote `at` never moves it. When a
        // reconnect merged this actor's own handoff first, the new tick must still be above the
        // held value, or latest-wins would discard the publish as a duplicate. A removal tombstone
        // also raises the floor: the returning actor publishes above the tick replicas suppressed.
        let floor = self
            .entries
            .iter()
            .filter(|((held, _), _)| *held == actor)
            .map(|(_, entry)| entry.at)
            .chain(self.removed.get(&actor).copied())
            .max()
            .unwrap_or(0);
        self.clock = self.clock.saturating_add(1).max(floor.saturating_add(1));
        // The actor's tombstone stays: the new tick is already above it, so a delayed value from
        // the ended session still cannot pass the cutoff, while the live entry survives.
        let entry = PresenceEntry { actor, kind, value, at: self.clock };
        self.entries.insert((entry.actor.clone(), entry.kind), entry);
        self.clock
    }

    pub fn latest(&self) -> impl Iterator<Item = &PresenceEntry> + '_ {
        self.entries.values()
    }

    pub fn get(&self, actor: &str, kind: PresenceKind) -> Option<&PresenceEntry> {
        self.entries.get(&(actor.to_string(), kind))
    }

    /// The batch a joining peer is handed: every current value plus the current tombstones,
    /// never a version. The relay sends this on join so a newcomer sees who is on which slide and
    /// does not resurrect an actor the room already removed.
    pub fn handoff(&self) -> PresenceFrame {
        PresenceFrame {
            entries: self.entries.values().cloned().collect(),
            removed: self.removed.iter().map(|(actor, at)| PresenceRemoval { actor: actor.clone(), at: *at }).collect(),
        }
    }

    /// Merge a peer's frame with latest-wins per `(actor, kind)`, then apply its removals. An older
    /// or equal `at` is ignored, so a duplicated or reordered frame is idempotent and cannot move a
    /// value backwards. Returns how many entries were replaced, added or removed, so the host can
    /// skip a redraw when nothing changed.
    pub fn merge(&mut self, frame: PresenceFrame) -> usize {
        let mut changed = 0;
        for removal in frame.removed {
            let newer = self.removed.get(&removal.actor).is_none_or(|held| removal.at > *held);
            if !newer {
                continue;
            }
            self.removed.insert(removal.actor.clone(), removal.at);
            let before = self.entries.len();
            self.entries.retain(|(actor, _), entry| !(*actor == removal.actor && entry.at <= removal.at));
            changed += before - self.entries.len();
        }
        for entry in frame.entries {
            // A frame that was in flight before an actor's session ended must not bring it back.
            if self.removed.get(&entry.actor).is_some_and(|removed| entry.at <= *removed) {
                continue;
            }
            // Do not advance the local clock from a peer's value: one peer publishing `at =
            // u64::MAX` would otherwise saturate every later publish, and its own changed values
            // would be discarded as equal-tick duplicates.
            let key = (entry.actor.clone(), entry.kind);
            let newer = self.entries.get(&key).is_none_or(|held| entry.at > held.at);
            if newer {
                self.entries.insert(key, entry);
                changed += 1;
            }
        }
        changed
    }

    /// The frame an outgoing publish is spread as. It carries only this peer's own entries.
    pub fn publish_frame(&self, actor: &str) -> PresenceFrame {
        PresenceFrame { entries: self.entries.values().filter(|entry| entry.actor == actor).cloned().collect(), ..PresenceFrame::default() }
    }

    pub fn remove_actor(&mut self, actor: &str) {
        self.entries.retain(|(known, _), _| known != actor);
    }

    /// Remove an actor and record the tick, for a host that must tell existing replicas. The
    /// returned removal is fanned out; a later publish by the same actor starts above the
    /// tombstone, so it is not suppressed as stale.
    pub fn remove_actor_versioned(&mut self, actor: &str) -> PresenceRemoval {
        let floor = self
            .entries
            .iter()
            .filter(|((held, _), _)| held == actor)
            .map(|(_, entry)| entry.at)
            .chain(self.removed.get(actor).copied())
            .max()
            .unwrap_or(0);
        self.entries.retain(|(known, _), _| known != actor);
        self.clock = self.clock.max(floor).saturating_add(1);
        let at = self.clock;
        self.removed.insert(actor.to_string(), at);
        PresenceRemoval { actor: actor.to_string(), at }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The logical clock, so a caller can order two publishes without a wall clock.
    pub fn clock(&self) -> u64 {
        self.clock
    }
}
