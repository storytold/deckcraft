//! Ephemeral presence: latest-wins per (actor, kind).
//!
//! Presence is never part of the version, the journal or a snapshot: publishing it moves a clock,
//! not the document. The host renders it through `craft_ui::presence::PresenceBar`; this type is
//! the projection the adapter hands over.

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

/// Latest value per participant and kind. A participant that disconnects is removed; it never
/// lingers as a stale editor.
#[derive(Debug, Default)]
pub struct Presence {
    entries: BTreeMap<(String, PresenceKind), PresenceEntry>,
    clock: u64,
}

impl Presence {
    pub fn publish(&mut self, actor: impl Into<String>, kind: PresenceKind, value: serde_json::Value) -> u64 {
        self.clock = self.clock.saturating_add(1);
        let entry = PresenceEntry { actor: actor.into(), kind, value, at: self.clock };
        self.entries.insert((entry.actor.clone(), entry.kind), entry);
        self.clock
    }

    pub fn latest(&self) -> impl Iterator<Item = &PresenceEntry> + '_ {
        self.entries.values()
    }

    pub fn get(&self, actor: &str, kind: PresenceKind) -> Option<&PresenceEntry> {
        self.entries.get(&(actor.to_string(), kind))
    }

    pub fn remove_actor(&mut self, actor: &str) {
        self.entries.retain(|(known, _), _| known != actor);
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
