//! The ordered session and the replica path.
//!
//! [`Session`] owns one `deckcraft-engine` document, a head version and the journal of accepted
//! change sets. The same type is used on the authoritative side ([`Session::submit`], through a
//! [`RoleGate`]) and on a replica ([`Session::apply_remote`]); both run [`Session::apply`], so the
//! convergence of two replicas is a property of the code, not of the transport.

use std::collections::HashSet;
use std::sync::Arc;

use deckcraft_engine::{Session as Engine, Target};
use deckcraft_model::{Presentation, ShapeId, ShapeKind, SlideId, TextBody, find_shape};
use serde_json::{Value, json};

use crate::contract::{Commit, CommitError, Committed, RecoveredText, Reject, RejectCode, RoleGate};
use crate::keys::{ShapeKey, SlideKey};
use crate::ops::{CellKey, ChangeSet, Op, RunFormat};
use crate::presence::Presence;

/// What the caller learns after a set was accepted. `replayed` means the `id` was already in the
/// journal and the document was not touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    pub version: u64,
    pub replayed: bool,
}

/// One ordered room, or one replica of it.
pub struct Session {
    engine: Engine,
    version: u64,
    applied: HashSet<String>,
    journal: Vec<ChangeSet>,
    /// The version each journal entry was accepted at, parallel to `journal`. The head alone is
    /// not enough to rebase a text offset: the transform needs the operations that arrived after
    /// the author's base, in room order.
    accepted: Vec<u64>,
    presence: Presence,
    commit: Commit,
}

impl Session {
    pub fn new(mut engine: Engine) -> Result<Self, Reject> {
        if engine.doc().is_err() {
            return Err(Reject::invalid("the session needs an open presentation"));
        }
        // `shape.insert` paints a new shape with the engine's local "set as default" look.
        // That look is not part of a change set and differs per replica, so leaving it set
        // would make the same `ShapeInsert` produce different shapes on the authority and on
        // a replica. A collaborative session therefore inserts with no default look; a look
        // that has to travel is a formatting operation, which this increment does not model.
        engine.default_look = None;
        // AutoCorrect and smart quotes read local preferences, so the same typed characters could
        // become different text on two replicas. A collaborative session types exactly what the
        // operation carries; a replacement that has to travel is an operation of its own.
        engine.prefs.autocorrect = false;
        engine.prefs.smart_quotes = false;
        engine.prefs.ac_lists = false;
        Ok(Self {
            engine,
            version: 0,
            applied: HashSet::new(),
            journal: Vec::new(),
            accepted: Vec::new(),
            presence: Presence::default(),
            commit: Commit::default(),
        })
    }

    /// A room opened from a file store that reported its current etag.
    pub fn with_etag(engine: Engine, etag: Option<String>) -> Result<Self, Reject> {
        let mut session = Self::new(engine)?;
        session.commit = Commit::new(etag);
        Ok(session)
    }

    pub fn document(&self) -> Option<&Presentation> {
        self.engine.doc().ok().map(|state| state.doc.as_ref())
    }

    pub fn document_arc(&self) -> Option<Arc<Presentation>> {
        self.engine.doc().ok().map(|state| state.doc.clone())
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The version a joining participant starts from.
    pub fn join(&self) -> u64 {
        self.version
    }

    pub fn journal(&self) -> &[ChangeSet] {
        &self.journal
    }

    pub fn already_applied(&self, id: &str) -> bool {
        self.applied.contains(id)
    }

    pub fn presence(&self) -> &Presence {
        &self.presence
    }

    pub fn presence_mut(&mut self) -> &mut Presence {
        &mut self.presence
    }

    pub fn commit_etag(&self) -> Option<&str> {
        self.commit.etag()
    }

    /// The authoritative path: the hub has already resolved the JWT to a role and passes it here,
    /// so the backend — not the UI — is the gate.
    pub fn submit(&mut self, gate: RoleGate, set: ChangeSet) -> Result<Applied, Reject> {
        gate.check_write()?;
        self.apply(set)
    }

    /// The replica path. No role gate: the backend refused a viewer's set before it entered the
    /// journal, and a replica applies what the authoritative room accepted.
    pub fn apply_remote(&mut self, set: ChangeSet) -> Result<Applied, Reject> {
        self.apply(set)
    }

    fn apply(&mut self, set: ChangeSet) -> Result<Applied, Reject> {
        if self.applied.contains(&set.id) {
            return Ok(Applied { version: self.version, replayed: true });
        }
        if set.is_structural() && set.version != self.version {
            return Err(Reject::stale(
                format!("the step was authored against version {} but the head is {}", set.version, self.version),
                self.version,
            ));
        }
        let mut set = set;
        self.rebase_text(&mut set)?;
        // The journal stores the set as it was applied, not as it was authored: a rebased
        // offset now sits on the head, so replaying the journal cannot move it a second time.
        set.version = self.version;
        // `run` clamps each text offset against the body as it stands after the earlier
        // operations of the same set and writes the effective offset back into the set, so the
        // journal records the position the text really landed at.
        self.run(&mut set)?;
        let accepted = self.version.saturating_add(1);
        self.version = accepted;
        self.applied.insert(set.id.clone());
        self.journal.push(set);
        self.accepted.push(accepted);
        Ok(Applied { version: self.version, replayed: false })
    }

    /// Move offset-addressed text operations past everything that arrived after their base.
    ///
    /// Only the journal tail matters: an entry accepted at or before the author's base is already
    /// part of that base. Insertions at or before an offset push it right, a deletion before it
    /// pulls it left, and a point inside a removed range collapses to the range's start, so two
    /// people typing in one body both keep their text (RFC §4.4). A formatting span moves with
    /// the characters it names, and a formatting step moves no offsets of its own. A whole-body
    /// replacement makes every older offset meaningless; such a step is refused as `Stale` and the
    /// author resyncs instead of writing in the wrong place.
    fn rebase_text(&self, set: &mut ChangeSet) -> Result<(), Reject> {
        if set.version >= self.version || !has_offset_ops(set) {
            return Ok(());
        }
        for (earlier, accepted) in self.journal.iter().zip(&self.accepted) {
            if *accepted <= set.version {
                continue;
            }
            self.rebase_against(set, earlier)?;
        }
        Ok(())
    }

    /// Rebase `set`'s offset operations past one accepted entry.
    fn rebase_against(&self, set: &mut ChangeSet, earlier: &ChangeSet) -> Result<(), Reject> {
        for index in 0..set.ops.len() {
            let Some((shape, cell)) = set.ops[index].text_body_key() else { continue };
            // Earlier same-body operations in this very set already stand between the author's
            // base and this offset. The concurrent step below is in base coordinates, so move it
            // through that prefix first; otherwise a later batch offset is compared against an
            // insert that has not been shifted yet.
            let prefix = same_body_prefix(&set.ops, index, shape, cell);
            let Some((mut from, mut to)) = set.ops[index].offsets() else { continue };
            for prior in &earlier.ops {
                if prior.text_body_key() != Some((shape, cell)) {
                    continue;
                }
                if matches!(prior, Op::TextSet { .. } | Op::CellSet { .. }) {
                    // A removed target is a tombstone, not a stale base: leave the step for
                    // `run`, which refuses it as `Dead` and hands the typed text back
                    // (guarantee 1). Only a live body is a `Stale` base.
                    if self.body_reachable(shape, cell) {
                        return Err(Reject::stale("the text body was replaced after this edit began; resync first", self.version));
                    }
                    continue;
                }
                let Some(effective) = crate::texts::rebase_prior(prior, &prefix) else { continue };
                crate::texts::shift(&mut from, &effective);
                crate::texts::shift(&mut to, &effective);
            }
            set.ops[index].set_offsets(from, to);
            // A span collapsed by the rebase is `Invalid` on a live body, but a target that was
            // deleted is a tombstone: leave it for `run`, which refuses it as `Dead`.
            if set.ops[index].is_span() && to <= from && self.body_reachable(shape, cell) {
                return Err(Reject::invalid("the addressed text was already changed"));
            }
        }
        Ok(())
    }

    /// Clamp a text operation to the body as it stands now — after the set's earlier operations —
    /// and write the effective span back. The engine clamps a past-the-end offset when the step
    /// runs; keeping the authored value would compare a later caret against a position that
    /// nothing ever occupied, and a whole-set prepass would clamp a later batch offset against the
    /// body before the earlier insert landed.
    fn clamp_text_op(&self, op: &mut Op) {
        let Some((shape, cell)) = op.text_body_key() else { return };
        let Some((from, to)) = op.offsets() else { return };
        let Ok((index, id)) = self.shape(shape) else { return };
        let Ok(body) = self.body(index, id, cell) else { return };
        let len = u32::try_from(body.char_len()).unwrap_or(u32::MAX);
        op.set_offsets(from.min(len), to.min(len));
    }

    /// All operations or none: the document is restored if a later operation fails, so a refused
    /// set cannot leave half a slide insert behind.
    fn run(&mut self, set: &mut ChangeSet) -> Result<(), Reject> {
        let before = self.engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
        for op in set.ops.iter_mut() {
            // Clamp against the sequential body and journal the effective offset: the offset of a
            // later operation is expressed after the earlier ones have landed.
            self.clamp_text_op(op);
            if let Err(mut reject) = self.run_op(op) {
                // Guarantee 1: when the target was removed, the typed text comes back to its
                // author as a copy instead of being dropped with the refused step. Nothing is
                // written: the document is restored below and the set never enters the journal.
                if reject.code == RejectCode::Dead
                    && let Some(copy) = recoverable_text(op)
                {
                    reject = reject.with_recovered(copy);
                }
                if let Ok(state) = self.engine.doc_mut() {
                    state.doc = before;
                }
                return Err(reject);
            }
        }
        Ok(())
    }

    fn run_op(&mut self, op: &Op) -> Result<(), Reject> {
        match op {
            Op::SlideInsert { layout, at } => {
                // `slide.new` takes the master from the current selection. The selection is
                // local, so leaving it alone would let two replicas resolve the same layout
                // name against different masters. Anchor it on a slide derived from the
                // document and `at`: both replicas hold the same document, so they pick the
                // same master.
                if let Some(index) = self.insert_anchor(*at)? {
                    self.select_slide(index)?;
                }
                self.call("slide.new", json!({"layout": layout, "at": at}))
            }
            Op::SlideDelete { slide } => {
                let id = self.slide_id(*slide)?;
                self.call("slide.delete", json!({"ids": [id.0]}))
            }
            Op::SlideMove { slide, to } => {
                let id = self.slide_id(*slide)?;
                self.call("slide.move", json!({"ids": [id.0], "to": to}))
            }
            Op::ShapeInsert { slide, preset, rect, text } => {
                let index = self.slide_index(*slide)?;
                self.select_slide(index)?;
                let mut args = json!({"preset": preset, "rect": rect});
                if let Some(text) = text {
                    args["text"] = json!(text);
                }
                self.call("shape.insert", args)
            }
            Op::ShapeDelete { shape } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                self.call("edit.delete", json!({"ids": [id.0]}))
            }
            Op::TextSet { shape, text } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                self.call("text.set", json!({"id": id.0, "text": text}))
            }
            Op::TextInsert { shape, at, text } => self.insert_text(*shape, None, *at, text),
            Op::TextDelete { shape, from, to } => self.delete_text(*shape, None, *from, *to),
            Op::TextFormat { shape, from, to, format } => self.format_text(*shape, None, *from, *to, format),
            Op::CellSet { shape, cell, text } => {
                let (index, id) = self.shape(*shape)?;
                // A cell the table no longer has is a tombstone: refuse it before the engine call
                // so guarantee 1 can hand the whole cell's text back.
                self.body(index, id, Some(*cell))?;
                self.select_slide(index)?;
                self.call("text.set", json!({"id": id.0, "cell": [cell.row, cell.col], "text": text}))
            }
            Op::CellInsert { shape, cell, at, text } => self.insert_text(*shape, Some(*cell), *at, text),
            Op::CellDelete { shape, cell, from, to } => self.delete_text(*shape, Some(*cell), *from, *to),
            Op::CellFormat { shape, cell, from, to, format } => self.format_text(*shape, Some(*cell), *from, *to, format),
        }
    }

    /// Put the engine's text selection on `[from, to)` of the addressed body, so a command acts on
    /// exactly those characters. The body is cloned first: `text.edit` also materialises an
    /// inherited placeholder box, and the offsets must come from the body as it stands before the
    /// step. A table cell is addressed with `cell`, and every later text command edits that cell.
    fn select_range(&mut self, shape: ShapeKey, cell: Option<CellKey>, from: u32, to: u32) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        let body = self.body(index, id, cell)?;
        let (p0, c0) = crate::texts::offset_position(&body, from);
        let (p1, c1) = crate::texts::offset_position(&body, to);
        let mut args = json!({"id": id.0, "at": [p0, c0]});
        if let Some(cell) = cell {
            args["cell"] = json!([cell.row, cell.col]);
        }
        self.call("text.edit", args)?;
        if (p0, c0) != (p1, c1) {
            self.call("text.select", json!({"anchor": [p0, c0], "caret": [p1, c1]}))?;
        }
        Ok(())
    }

    fn insert_text(&mut self, shape: ShapeKey, cell: Option<CellKey>, at: u32, text: &str) -> Result<(), Reject> {
        self.select_range(shape, cell, at, at)?;
        self.call("text.insert", json!({"text": text}))
    }

    fn delete_text(&mut self, shape: ShapeKey, cell: Option<CellKey>, from: u32, to: u32) -> Result<(), Reject> {
        // Resolve the target before judging the span: a shape or cell that is gone is a tombstone
        // (`Dead`), not an empty span, even when a concurrent edit also collapsed the range.
        let (index, id) = self.shape(shape)?;
        self.body(index, id, cell)?;
        if to <= from {
            return Err(Reject::invalid("the deleted text was already changed"));
        }
        self.select_range(shape, cell, from, to)?;
        self.call("text.delete", json!({}))
    }

    fn format_text(&mut self, shape: ShapeKey, cell: Option<CellKey>, from: u32, to: u32, format: &RunFormat) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.body(index, id, cell)?;
        if to <= from {
            return Err(Reject::invalid("the formatted text was already changed"));
        }
        if format.is_empty() {
            return Err(Reject::invalid("the formatting step names no property"));
        }
        self.select_range(shape, cell, from, to)?;
        self.apply_format(format)
    }

    /// Map the step's final values to the engine's own `format.*` commands. Called only on an
    /// explicit non-empty range, so the commands never fall back to the word at a caret.
    fn apply_format(&mut self, format: &RunFormat) -> Result<(), Reject> {
        if let Some(bold) = format.bold {
            self.call("format.bold", json!({"on": bold}))?;
        }
        if let Some(italic) = format.italic {
            self.call("format.italic", json!({"on": italic}))?;
        }
        if let Some(underline) = &format.underline {
            if underline.as_str() == "none" {
                self.call("format.underline", json!({"on": false}))?;
            } else {
                self.call("format.underline", json!({"on": true, "style": underline}))?;
            }
        }
        if let Some(strike) = &format.strike {
            if strike.as_str() == "none" {
                self.call("format.strikethrough", json!({"on": false}))?;
            } else {
                self.call("format.strikethrough", json!({"on": true, "double": strike.as_str() == "dbl"}))?;
            }
        }
        if let Some(font) = &format.font {
            self.call("format.font", json!({"family": font}))?;
        }
        if let Some(size) = format.size {
            self.call("format.size", json!({"size": size}))?;
        }
        if let Some(color) = &format.color {
            self.call("format.color", json!({"color": color}))?;
        }
        if let Some(highlight) = &format.highlight {
            if highlight == "none" {
                self.call("format.highlight", json!({}))?;
            } else {
                self.call("format.highlight", json!({"color": highlight}))?;
            }
        }
        if let Some(caps) = &format.caps {
            self.call("format.caps", json!({"caps": caps}))?;
        }
        Ok(())
    }

    /// The addressed body's text, cloned before the engine call: a shape's own body, or one table
    /// cell's. A cell of a live table is addressed with `cell`; the shape must be a table then.
    /// A cell index the table no longer has is a tombstone (`Dead`) — a structural row/column
    /// step can remove it while the shape stays alive — and a shape without a text body is
    /// `Invalid`, not dead.
    fn body(&self, index: usize, id: ShapeId, cell: Option<CellKey>) -> Result<TextBody, Reject> {
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slide = document.slides.get(index).ok_or_else(|| Reject::dead(format!("slide at {index} is gone")))?;
        let shape = find_shape(&slide.shapes, id).ok_or_else(|| Reject::dead(format!("shape {} is gone", id.0)))?;
        match (cell, &shape.kind) {
            (Some(cell), ShapeKind::Table(table)) => table
                .cell(cell.row as usize, cell.col as usize)
                .map(|cell| cell.text.clone())
                .ok_or_else(|| Reject::dead(format!("cell ({}, {}) is gone", cell.row, cell.col))),
            (Some(_), _) => Err(Reject::invalid("the shape is not a table")),
            (None, ShapeKind::Shape | ShapeKind::Connector { .. }) => Ok(shape.text.clone().unwrap_or_default()),
            (None, _) => Err(Reject::invalid("the shape does not hold text")),
        }
    }

    /// Whether the addressed body still exists. A removed shape or cell is a tombstone for a late
    /// text step; a whole-body replace only makes an older offset stale.
    fn body_reachable(&self, shape: ShapeKey, cell: Option<CellKey>) -> bool {
        let Ok((index, id)) = self.shape(shape) else { return false };
        self.body(index, id, cell).is_ok()
    }

    /// Commit the `.pptx` to the cabinet. An expected etag that does not match the accepted one is
    /// a `409` and changes nothing: neither the etag nor the bytes leave the session.
    pub fn commit(&mut self, expected: Option<&str>, next_etag: &str) -> Result<Committed, CommitError> {
        self.commit.check(expected)?;
        let document = self.document().ok_or_else(|| CommitError::Build("no presentation is open".into()))?;
        let bytes = deckcraft_pptx::export(document).map_err(|e| CommitError::Build(e.to_string()))?;
        if bytes.is_empty() {
            return Err(CommitError::Build("the exporter returned no bytes".into()));
        }
        self.commit.accept(next_etag);
        Ok(Committed { bytes, version: self.version, etag: next_etag.to_string() })
    }

    fn slide_index(&self, key: SlideKey) -> Result<usize, Reject> {
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        document.slides.iter().position(|slide| slide.id.0 == key.0).ok_or_else(|| Reject::dead(format!("slide {} is gone", key.0)))
    }

    /// The slide whose master `slide.new` should resolve a layout against: the one before the
    /// insertion point, clamped to the document. `None` for an empty presentation, where the
    /// engine falls back to the first master. Both replicas derive the same index from the
    /// same document and `at`, so the master lookup does not depend on local selection.
    fn insert_anchor(&self, at: usize) -> Result<Option<usize>, Reject> {
        let len = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?.slides.len();
        Ok(if len == 0 { None } else { Some(at.saturating_sub(1).min(len - 1)) })
    }

    fn slide_id(&self, key: SlideKey) -> Result<SlideId, Reject> {
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        document.slides.iter().find(|slide| slide.id.0 == key.0).map(|slide| slide.id).ok_or_else(|| Reject::dead(format!("slide {} is gone", key.0)))
    }

    fn shape(&self, key: ShapeKey) -> Result<(usize, ShapeId), Reject> {
        let index = self.slide_index(key.slide_id().into())?;
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slide = &document.slides[index];
        let id = find_shape(&slide.shapes, key.shape_id())
            .map(|shape| shape.id)
            .ok_or_else(|| Reject::dead(format!("shape {}.{} is gone", key.slide, key.shape)))?;
        Ok((index, id))
    }

    /// The engine's commands act on the selection unless they name an id; putting the selection on
    /// the addressed slide is what makes an operation on slide 5 apply identically on a replica
    /// whose own active slide is 0.
    fn select_slide(&mut self, index: usize) -> Result<(), Reject> {
        let state = self.engine.doc_mut().map_err(|e| Reject::invalid(e.to_string()))?;
        state.selection.target = Target::Slides;
        state.selection.slide = index;
        state.selection.slides.clear();
        state.selection.shapes.clear();
        state.selection.cells = None;
        state.selection.text = None;
        Ok(())
    }

    fn call(&mut self, command: &str, args: Value) -> Result<(), Reject> {
        self.engine.execute(command, &args).map(|_| ()).map_err(|e| Reject::invalid(format!("{command}: {e}")))
    }
}

/// The text a refused step was carrying when its target was gone. A deletion carries nothing
/// new (the characters it wanted to remove are already gone); a whole-body set or an insertion
/// returns exactly what the author typed, so it can be pasted elsewhere — in the same cell when
/// the step addressed one.
fn recoverable_text(op: &Op) -> Option<RecoveredText> {
    match op {
        Op::TextInsert { shape, text, .. } | Op::TextSet { shape, text } => Some(RecoveredText { shape: *shape, cell: None, text: text.clone() }),
        Op::CellInsert { shape, cell, text, .. } | Op::CellSet { shape, cell, text } => {
            Some(RecoveredText { shape: *shape, cell: Some(*cell), text: text.clone() })
        }
        _ => None,
    }
}

/// Whether the set carries an operation addressed by a character offset, which is what the
/// journal-tail rebase exists for.
fn has_offset_ops(set: &ChangeSet) -> bool {
    set.ops.iter().any(|op| op.offsets().is_some())
}

/// This set's own operations on the same body before `index`, in authored coordinates.
fn same_body_prefix(ops: &[Op], index: usize, shape: ShapeKey, cell: Option<CellKey>) -> Vec<Op> {
    ops[..index].iter().filter(|op| op.text_body_key() == Some((shape, cell))).cloned().collect()
}
