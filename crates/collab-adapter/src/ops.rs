//! Ordered change sets: the unit of collaboration.
//!
//! A set names the version its author wrote against. The server refuses a structural set whose
//! base is not the head (the slide list moved under it); a command may still apply, because it
//! addresses one object by key. Every operation maps to a `deckcraft-engine` command in
//! [`crate::Session::run_op`] — the adapter never edits the model itself.

use serde::{Deserialize, Serialize};

use crate::contract::{Class, Scope};
use crate::keys::{ShapeKey, SlideKey};

/// Why a set exists. An undo or redo is itself an ordered set, so the room applies it like any
/// other; the engine's own history is not shared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    #[default]
    Edit,
    Undo,
    Redo,
}

/// One ordered set of operations, authored against `version`.
///
/// `id` is the client's idempotency key: a resend after a lost answer is recognised and replayed
/// without touching the document twice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub id: String,
    pub version: u64,
    pub actor: String,
    #[serde(default)]
    pub origin: Origin,
    pub ops: Vec<Op>,
}

impl ChangeSet {
    pub fn new(id: impl Into<String>, version: u64, actor: impl Into<String>, ops: Vec<Op>) -> Self {
        ChangeSet { id: id.into(), version, actor: actor.into(), origin: Origin::Edit, ops }
    }

    /// A set with any structural step needs the head its author wrote against.
    pub fn is_structural(&self) -> bool {
        self.ops.iter().any(|op| op.class().is_structural())
    }
}

/// One operation. The payload is the final model value, not a derived one: group frames, routes
/// and autofit stay with the engine on each replica.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    /// Insert a slide at `at`, from a layout name or kind.
    SlideInsert {
        layout: String,
        at: usize,
    },
    SlideDelete {
        slide: SlideKey,
    },
    /// Move one slide so it starts at index `to` (counted without the moved slide).
    SlideMove {
        slide: SlideKey,
        to: usize,
    },
    /// Insert a preset shape on `slide` at `rect` (points) with optional text.
    ShapeInsert {
        slide: SlideKey,
        preset: String,
        rect: [f64; 4],
        #[serde(default)]
        text: Option<String>,
    },
    ShapeDelete {
        shape: ShapeKey,
    },
    /// Replace a shape's whole text, keeping the first run's formatting (the engine's `text.set`).
    TextSet {
        shape: ShapeKey,
        text: String,
    },
    /// Insert `text` at a whole-body character offset (a paragraph break counts as one
    /// character). Offsets are rebased against the journal tail, so two authors typing in one
    /// body both keep their text and no lock is needed.
    TextInsert {
        shape: ShapeKey,
        at: u32,
        text: String,
    },
    /// Remove the characters in `[from, to)` of a shape's whole-body text. A range emptied by a
    /// concurrent edit is refused, never widened or moved to another object.
    TextDelete {
        shape: ShapeKey,
        from: u32,
        to: u32,
    },
}

impl Op {
    pub fn class(&self) -> Class {
        match self {
            Op::TextSet { .. } | Op::TextInsert { .. } | Op::TextDelete { .. } => Class::Command,
            _ => Class::Structural,
        }
    }

    /// The object the session's lock table keys on.
    pub fn scope(&self) -> Scope {
        match self {
            Op::SlideInsert { .. } => Scope::presentation(),
            Op::SlideDelete { slide, .. } | Op::SlideMove { slide, .. } | Op::ShapeInsert { slide, .. } => Scope::slide(*slide),
            Op::ShapeDelete { shape } | Op::TextSet { shape, .. } | Op::TextInsert { shape, .. } | Op::TextDelete { shape, .. } => {
                Scope::shape(*shape)
            }
        }
    }
}
