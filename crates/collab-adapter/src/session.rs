//! The ordered session and the replica path.
//!
//! [`Session`] owns one `deckcraft-engine` document, a head version and the journal of accepted
//! change sets. The same type is used on the authoritative side ([`Session::submit`], through a
//! [`RoleGate`]) and on a replica ([`Session::apply_remote`]); both run [`Session::apply`], so the
//! convergence of two replicas is a property of the code, not of the transport.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_engine::{Session as Engine, Target};
use deckcraft_model::{Presentation, ShapeId, ShapeKind, SlideId, TextBody, find_shape};
use serde_json::{Value, json};

use crate::contract::{Commit, CommitError, Committed, RecoveredText, Reject, RejectCode, RoleGate};
use crate::keys::{ShapeKey, SlideKey};
use crate::ops::{CellKey, ChangeSet, Op, RunFormat};
use crate::presence::Presence;
use crate::texts::{BodyKey, Draft, Texts, bodies_of, seed_document};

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
    /// The replicated character sequence behind every offset-addressed text step. Seeded from the
    /// opened document at version 0 and advanced in the same order as the journal.
    texts: HashMap<BodyKey, Texts>,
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
        // Every body is born at version 0: the document the caller opens is the base the first
        // change set is authored against, so an offset resolves against exactly these characters.
        let texts = {
            let document = engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
            seed_document(&document)
        };
        Ok(Self {
            engine,
            version: 0,
            applied: HashSet::new(),
            journal: Vec::new(),
            accepted: Vec::new(),
            texts,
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
        let base = set.version;
        let accepted = self.version.saturating_add(1);
        let journal_version = self.version;
        let mut set = set;
        // `run` resolves every offset against the author's base while the engine and the `Texts`
        // sequence advance at the head. It writes the effective, head-relative offsets back into
        // the operations, so the journal replays a set that already sits on its accepted head.
        self.run(&mut set, base, accepted)?;
        // The stored base is the head the set was applied on, so a structural step passes the
        // staleness check when the journal is replayed in order.
        set.version = journal_version;
        self.version = accepted;
        self.applied.insert(set.id.clone());
        self.journal.push(set);
        self.accepted.push(accepted);
        Ok(Applied { version: self.version, replayed: false })
    }

    /// All operations or none: the document and the replicated sequence are restored if a later
    /// operation fails, so a refused set cannot leave half a slide insert or a tombstone behind.
    ///
    /// An offset operation is resolved against the ids visible at `base`, i.e. the characters its
    /// author saw, while the engine writes at the head. The effective head-relative offset is
    /// written back into the step, so the stored journal replays against the head it was accepted
    /// on without a second transform.
    fn run(&mut self, set: &mut ChangeSet, base: u64, accepted: u64) -> Result<(), Reject> {
        let before = self.engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
        let before_texts = self.texts.clone();
        let authored = set.ops.clone();
        let mut journaled: Vec<Op> = Vec::with_capacity(authored.len());
        let mut drafts: HashMap<BodyKey, Draft> = HashMap::new();
        let mut created: HashSet<BodyKey> = HashSet::new();
        for op in &authored {
            let outcome = match op.text_body_key() {
                Some((shape, cell)) => {
                    let key = (shape, cell);
                    match self.ensure_text_target(shape, cell, op.offsets().is_some(), key, base) {
                        Ok(()) => {
                            if let std::collections::hash_map::Entry::Vacant(entry) = drafts.entry(key) {
                                let visible = if created.contains(&key) {
                                    self.texts.get(&key).map(|texts| texts.visible_at(accepted)).unwrap_or_default()
                                } else {
                                    self.texts.get(&key).map(|texts| texts.visible_at(base)).unwrap_or_default()
                                };
                                entry.insert(Draft::from_visible(visible));
                            }
                            match drafts.get_mut(&key) {
                                Some(draft) => self.apply_text(op, draft, accepted).map(|ops| journaled.extend(ops)),
                                None => Err(Reject::invalid("the text body is unknown")),
                            }
                        }
                        Err(reject) => Err(reject),
                    }
                }
                None => {
                    let result = self.run_op(op);
                    if result.is_ok() {
                        // A body a structural step just created is born at this version; a later
                        // text step in the same set must see it, so its draft starts from it.
                        for key in self.register_new_bodies(accepted) {
                            created.insert(key);
                            drafts.remove(&key);
                        }
                        journaled.push(op.clone());
                    }
                    result
                }
            };
            if let Err(reject) = outcome {
                return self.fail(reject, op, before, before_texts);
            }
        }
        set.ops = journaled;
        Ok(())
    }

    /// Restore both the document and the sequence, then apply guarantee 1 to the refused step.
    fn fail(&mut self, mut reject: Reject, op: &Op, before: Arc<Presentation>, before_texts: HashMap<BodyKey, Texts>) -> Result<(), Reject> {
        if reject.code == RejectCode::Dead
            && let Some(copy) = recoverable_text(op)
        {
            reject = reject.with_recovered(copy);
        }
        if let Ok(state) = self.engine.doc_mut() {
            state.doc = before;
        }
        self.texts = before_texts;
        Err(reject)
    }

    /// The target must still exist. An offset authored before a whole-body replace is `Stale`; a
    /// removed target is left for `fail` (`Dead` with the typed copy).
    fn ensure_text_target(&self, shape: ShapeKey, cell: Option<CellKey>, offset_addressed: bool, key: BodyKey, base: u64) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.body(index, id, cell)?;
        if offset_addressed && self.replaced_after(key, base) {
            return Err(Reject::stale("the text body was replaced after this edit began; resync first", self.version));
        }
        Ok(())
    }

    /// Whether a whole-body replacement of `key` reached the journal after the author's `base`.
    /// Such a replace makes every older offset meaningless; the author resyncs instead.
    fn replaced_after(&self, key: BodyKey, base: u64) -> bool {
        self.journal.iter().zip(&self.accepted).any(|(set, accepted)| {
            *accepted > base && set.ops.iter().any(|op| op.text_body_key() == Some(key) && matches!(op, Op::TextSet { .. } | Op::CellSet { .. }))
        })
    }

    /// Seed a sequence for every body a structural step just created, so an offset step in the
    /// same set can address it.
    fn register_new_bodies(&mut self, accepted: u64) -> Vec<BodyKey> {
        let found = match self.document() {
            Some(document) => bodies_of(document),
            None => return Vec::new(),
        };
        let mut created = Vec::new();
        for (key, text) in found {
            if let std::collections::hash_map::Entry::Vacant(entry) = self.texts.entry(key) {
                entry.insert(Texts::seed(&text, accepted));
                created.push(key);
            }
        }
        created
    }

    fn apply_text(&mut self, op: &Op, draft: &mut Draft, accepted: u64) -> Result<Vec<Op>, Reject> {
        match op {
            Op::TextInsert { shape, at, text } => {
                let offset = self.insert_characters(*shape, None, *at, text, draft, accepted)?;
                Ok(vec![Op::TextInsert { shape: *shape, at: offset, text: text.clone() }])
            }
            Op::CellInsert { shape, cell, at, text } => {
                let offset = self.insert_characters(*shape, Some(*cell), *at, text, draft, accepted)?;
                Ok(vec![Op::CellInsert { shape: *shape, cell: *cell, at: offset, text: text.clone() }])
            }
            Op::TextDelete { shape, from, to } => self.delete_characters(*shape, None, *from, *to, draft, accepted),
            Op::CellDelete { shape, cell, from, to } => self.delete_characters(*shape, Some(*cell), *from, *to, draft, accepted),
            Op::TextFormat { shape, from, to, format } => self.format_characters(*shape, None, *from, *to, format, draft),
            Op::CellFormat { shape, cell, from, to, format } => self.format_characters(*shape, Some(*cell), *from, *to, format, draft),
            Op::TextSet { shape, text } => self.replace_characters(*shape, None, text, draft, accepted),
            Op::CellSet { shape, cell, text } => self.replace_characters(*shape, Some(*cell), text, draft, accepted),
            _ => Err(Reject::invalid("the step does not address text")),
        }
    }

    /// Insert at the author's offset, placing the new characters before the base-visible
    /// successor. The engine receives the resulting head offset; the sequence records the ids in
    /// the same place, so a later step in this set and every replica agree.
    fn insert_characters(
        &mut self,
        shape: ShapeKey,
        cell: Option<CellKey>,
        at: u32,
        text: &str,
        draft: &mut Draft,
        accepted: u64,
    ) -> Result<u32, Reject> {
        let key = (shape, cell);
        let count = crate::texts::normalize(text).chars().count();
        let ids = match self.texts.get_mut(&key) {
            Some(texts) => texts.alloc(count),
            None => return Err(Reject::invalid("the text body is unknown")),
        };
        let right = draft.insert(at, &ids);
        let offset = match self.texts.get(&key) {
            Some(texts) => texts.visible_offset_before(right),
            None => return Err(Reject::invalid("the text body is unknown")),
        };
        self.select_range(shape, cell, offset, offset)?;
        self.call("text.insert", json!({"text": text}))?;
        if let Some(texts) = self.texts.get_mut(&key) {
            texts.insert_before(right, &ids, accepted);
        }
        Ok(offset)
    }

    /// Tombstone exactly the characters the authored span named. A concurrent insertion inside it
    /// is not named, so it survives as its own visible run between the deleted ones.
    fn delete_characters(
        &mut self,
        shape: ShapeKey,
        cell: Option<CellKey>,
        from: u32,
        to: u32,
        draft: &mut Draft,
        accepted: u64,
    ) -> Result<Vec<Op>, Reject> {
        if to <= from {
            return Err(Reject::invalid("the deleted text was already changed"));
        }
        let key = (shape, cell);
        let ids = draft.span(from, to);
        let runs = match self.texts.get(&key) {
            Some(texts) => texts.visible_runs(&ids),
            None => return Err(Reject::invalid("the text body is unknown")),
        };
        if runs.is_empty() {
            return Err(Reject::invalid("the deleted text was already changed"));
        }
        let mut effective = Vec::with_capacity(runs.len());
        for (start, end) in runs.iter().rev() {
            self.select_range(shape, cell, *start, *end)?;
            self.call("text.delete", json!({}))?;
            effective.push(match cell {
                Some(cell) => Op::CellDelete { shape, cell, from: *start, to: *end },
                None => Op::TextDelete { shape, from: *start, to: *end },
            });
        }
        if let Some(texts) = self.texts.get_mut(&key) {
            texts.tombstone(&ids, accepted);
        }
        draft.delete(from, to);
        Ok(effective)
    }

    /// Format exactly the characters the authored span named; a concurrent insertion inside the
    /// span is not touched. The runs are consecutive because a length-preserving step moves none.
    fn format_characters(
        &mut self,
        shape: ShapeKey,
        cell: Option<CellKey>,
        from: u32,
        to: u32,
        format: &RunFormat,
        draft: &Draft,
    ) -> Result<Vec<Op>, Reject> {
        if to <= from {
            return Err(Reject::invalid("the formatted text was already changed"));
        }
        if format.is_empty() {
            return Err(Reject::invalid("the formatting step names no property"));
        }
        let key = (shape, cell);
        let ids = draft.span(from, to);
        let runs = match self.texts.get(&key) {
            Some(texts) => texts.visible_runs(&ids),
            None => return Err(Reject::invalid("the text body is unknown")),
        };
        if runs.is_empty() {
            return Err(Reject::invalid("the formatted text was already changed"));
        }
        let mut effective = Vec::with_capacity(runs.len());
        for (start, end) in &runs {
            self.select_range(shape, cell, *start, *end)?;
            self.apply_format(format)?;
            effective.push(match cell {
                Some(cell) => Op::CellFormat { shape, cell, from: *start, to: *end, format: format.clone() },
                None => Op::TextFormat { shape, from: *start, to: *end, format: format.clone() },
            });
        }
        Ok(effective)
    }

    /// Replace the whole body: the engine's `text.set` writes the text, and the sequence
    /// tombstones everything it held before the new characters are born.
    fn replace_characters(
        &mut self,
        shape: ShapeKey,
        cell: Option<CellKey>,
        text: &str,
        draft: &mut Draft,
        accepted: u64,
    ) -> Result<Vec<Op>, Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        match cell {
            Some(cell) => self.call("text.set", json!({"id": id.0, "cell": [cell.row, cell.col], "text": text}))?,
            None => self.call("text.set", json!({"id": id.0, "text": text}))?,
        }
        // Read what the engine actually stored: `text.set` normalizes line endings and strips
        // leading tabs into an outline level, so the sequence must follow the body, not the bytes.
        let key = (shape, cell);
        let count = self.body(index, id, cell)?.text().chars().count();
        let texts = self.texts.get_mut(&key).ok_or_else(|| Reject::invalid("the text body is unknown"))?;
        let ids = texts.alloc(count);
        texts.replace(&ids, accepted);
        draft.replace(&ids);
        Ok(vec![match cell {
            Some(cell) => Op::CellSet { shape, cell, text: text.to_string() },
            None => Op::TextSet { shape, text: text.to_string() },
        }])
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
            // Text steps never reach `run_op`: `run` resolves them through the `Texts` sequence
            // and calls the engine itself. Keeping the arm exhaustive documents the seam.
            Op::TextSet { .. }
            | Op::TextInsert { .. }
            | Op::TextDelete { .. }
            | Op::TextFormat { .. }
            | Op::CellSet { .. }
            | Op::CellInsert { .. }
            | Op::CellDelete { .. }
            | Op::CellFormat { .. } => Err(Reject::invalid("a text step is applied through the Texts contract")),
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
