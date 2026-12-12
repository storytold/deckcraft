//! Ordered change sets: the unit of collaboration.
//!
//! A set names the version its author wrote against. The server refuses a structural set whose
//! base is not the head (the slide list moved under it); a command may still apply, because it
//! addresses one object by key. Every operation maps to a `deckcraft-engine` command in
//! [`crate::Session::run_op`] — the adapter never edits the model itself.

use deckcraft_model::{Shape, Slide, TextBody};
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

/// Which way one actor's history moves, carried by an undo or a redo change set. The target is
/// the journal id of the edit being taken back or replayed; a replica that never saw that edit
/// still applies the restore operations, while the room uses the id to move its own stack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMove {
    /// `true` for an undo, `false` for a redo.
    pub undo: bool,
    pub step: String,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryMove>,
    pub ops: Vec<Op>,
    /// The author's base, kept only on a journaled set. `version` is rewritten to the head the set
    /// was accepted at so a structural step passes staleness on replay; the offset resolver still
    /// needs the base its author actually wrote against, or a tombstone created between the two
    /// makes a same-caret insert replay at a different place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<u64>,
}

impl ChangeSet {
    pub fn new(id: impl Into<String>, version: u64, actor: impl Into<String>, ops: Vec<Op>) -> Self {
        ChangeSet { id: id.into(), version, actor: actor.into(), origin: Origin::Edit, history: None, ops, authored: None }
    }

    /// A set with any structural step needs the head its author wrote against.
    pub fn is_structural(&self) -> bool {
        self.ops.iter().any(|op| op.class().is_structural())
    }
}

/// One cell of a table shape, addressed by row and column. A cell body has its own character
/// offsets (§`CellInsert`), and the cell can be removed by a structural row/column step while the
/// table shape itself stays alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellKey {
    pub row: u32,
    pub col: u32,
}

impl CellKey {
    pub fn new(row: u32, col: u32) -> Self {
        CellKey { row, col }
    }
}

/// Final run properties a formatting step writes, one `Option` per property it names. Values are
/// absolute, never relative: a replica that applies the step twice or applies it after a
/// concurrent one still reaches the same runs. `underline`/`strike`/`caps` carry the engine's own
/// names (`none`, `sng`, `dbl`, `small`, `all`); `highlight: "none"` clears a highlight.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunFormat {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caps: Option<String>,
}

impl RunFormat {
    /// A step that names no property would apply nothing; the session refuses it as `Invalid`
    /// instead of acknowledging an empty change.
    pub fn is_empty(&self) -> bool {
        self.font.is_none()
            && self.size.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underline.is_none()
            && self.strike.is_none()
            && self.color.is_none()
            && self.highlight.is_none()
            && self.caps.is_none()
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
    /// Apply `format` to the characters in `[from, to)` of a shape's whole-body text. Like a
    /// delete, the span is rebased past the journal tail, so a concurrent insert before it does
    /// not move the formatting to other characters; an empty span is refused.
    TextFormat {
        shape: ShapeKey,
        from: u32,
        to: u32,
        format: RunFormat,
    },
    /// Replace one table cell's whole text.
    CellSet {
        shape: ShapeKey,
        cell: CellKey,
        text: String,
    },
    /// Insert `text` at a character offset of a table cell's own body (a paragraph break counts
    /// as one character, the same coordinates `TextInsert` uses).
    CellInsert {
        shape: ShapeKey,
        cell: CellKey,
        at: u32,
        text: String,
    },
    /// Remove the characters in `[from, to)` of a table cell's body.
    CellDelete {
        shape: ShapeKey,
        cell: CellKey,
        from: u32,
        to: u32,
    },
    /// Apply run formatting to `[from, to)` of a table cell's body.
    CellFormat {
        shape: ShapeKey,
        cell: CellKey,
        from: u32,
        to: u32,
        format: RunFormat,
    },
    /// Undo/redo only: put a slide back at `index`, or remove it when `value` is `None`. The
    /// payload is the whole model slide, so a delete of any content is exactly reversible; it is
    /// never accepted with [`Origin::Edit`], only in a history move.
    SlideRestore {
        id: u32,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Box<Slide>>,
        /// The sections and custom shows the slide was in, as
        /// `(container index, container name, position)`. The index names one container even when
        /// two share a name; the name guards against the list having shifted. Every occurrence of
        /// the slide in a show is a separate entry, so a repeated reference is restored in full.
        /// The engine drops those references on delete; the restore puts them back. Empty on a
        /// step that did not touch them, so a deck without sections restores exactly as before.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<(usize, String, usize)>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        custom_shows: Vec<(usize, String, usize)>,
    },
    /// Undo/redo only: put one top-level shape back at `index` on `slide` (with its group, text
    /// and formatting), or remove it when `value` is `None`.
    ShapeRestore {
        slide: SlideKey,
        shape: u32,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Box<Shape>>,
        /// The top-level neighbours the shape had on each side when it was captured. A peer may
        /// delete or reorder other shapes before the restore lands, so the slot is resolved from
        /// a surviving neighbour instead of the saved index alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u32>,
    },
    /// Undo/redo only: put a whole text body back. `None` restores a shape whose text body did
    /// not exist yet; a table cell always has one.
    BodyRestore {
        shape: ShapeKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<CellKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<Box<TextBody>>,
    },
}

impl Op {
    pub fn class(&self) -> Class {
        match self {
            Op::TextSet { .. }
            | Op::TextInsert { .. }
            | Op::TextDelete { .. }
            | Op::TextFormat { .. }
            | Op::CellSet { .. }
            | Op::CellInsert { .. }
            | Op::CellDelete { .. }
            | Op::CellFormat { .. }
            | Op::SlideRestore { .. }
            | Op::ShapeRestore { .. }
            | Op::BodyRestore { .. } => Class::Command,
            _ => Class::Structural,
        }
    }

    /// A restore is the payload of an undo or redo, never a user edit: it carries an exact model
    /// value, so it would let an edit bypass every command's validation.
    pub fn is_restore(&self) -> bool {
        matches!(self, Op::SlideRestore { .. } | Op::ShapeRestore { .. } | Op::BodyRestore { .. })
    }

    /// The object the session's lock table keys on.
    pub fn scope(&self) -> Scope {
        match self {
            Op::SlideInsert { .. } => Scope::presentation(),
            Op::SlideDelete { slide, .. } | Op::SlideMove { slide, .. } | Op::ShapeInsert { slide, .. } => Scope::slide(*slide),
            Op::ShapeDelete { shape }
            | Op::TextSet { shape, .. }
            | Op::TextInsert { shape, .. }
            | Op::TextDelete { shape, .. }
            | Op::TextFormat { shape, .. }
            | Op::CellSet { shape, .. }
            | Op::CellInsert { shape, .. }
            | Op::CellDelete { shape, .. }
            | Op::CellFormat { shape, .. } => Scope::shape(*shape),
            Op::SlideRestore { .. } => Scope::presentation(),
            Op::ShapeRestore { slide, .. } => Scope::slide(*slide),
            Op::BodyRestore { shape, .. } => Scope::shape(*shape),
        }
    }

    /// The text body this operation writes: a shape's own body, or one table cell's body. Two
    /// operations edit the same body only when both this key and the cell match. A restore is a
    /// whole-object image, not an offset edit, so it names no body here.
    pub fn text_body_key(&self) -> Option<(ShapeKey, Option<CellKey>)> {
        match self {
            Op::TextSet { shape, .. } | Op::TextInsert { shape, .. } | Op::TextDelete { shape, .. } | Op::TextFormat { shape, .. } => {
                Some((*shape, None))
            }
            Op::CellSet { shape, cell, .. }
            | Op::CellInsert { shape, cell, .. }
            | Op::CellDelete { shape, cell, .. }
            | Op::CellFormat { shape, cell, .. } => Some((*shape, Some(*cell))),
            _ => None,
        }
    }

    /// The character span this operation addresses, in its body's offsets. An insertion is a
    /// point (`from == to`); a whole-body replacement has no span.
    pub fn offsets(&self) -> Option<(u32, u32)> {
        match self {
            Op::TextInsert { at, .. } | Op::CellInsert { at, .. } => Some((*at, *at)),
            Op::TextDelete { from, to, .. } | Op::TextFormat { from, to, .. } | Op::CellDelete { from, to, .. } | Op::CellFormat { from, to, .. } => {
                Some((*from, *to))
            }
            _ => None,
        }
    }

    /// Write a rebased span back. A point keeps `from`; a range keeps both ends.
    pub fn set_offsets(&mut self, from: u32, to: u32) {
        match self {
            Op::TextInsert { at, .. } | Op::CellInsert { at, .. } => *at = from,
            Op::TextDelete { from: f, to: t, .. }
            | Op::TextFormat { from: f, to: t, .. }
            | Op::CellDelete { from: f, to: t, .. }
            | Op::CellFormat { from: f, to: t, .. } => {
                *f = from;
                *t = to;
            }
            _ => {}
        }
    }

    /// A span operation, as opposed to an insertion point or a whole-body replacement.
    pub fn is_span(&self) -> bool {
        matches!(self, Op::TextDelete { .. } | Op::TextFormat { .. } | Op::CellDelete { .. } | Op::CellFormat { .. })
    }
}
