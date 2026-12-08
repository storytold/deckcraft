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
use crate::ops::{ChangeSet, Op};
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
    /// people typing in one body both keep their text (RFC §4.4). A whole-body replacement makes
    /// every older offset meaningless; such a step is refused as `Stale` and the author resyncs
    /// instead of writing in the wrong place.
    fn rebase_text(&self, set: &mut ChangeSet) -> Result<(), Reject> {
        if set.version >= self.version || !set.ops.iter().any(|op| matches!(op, Op::TextInsert { .. } | Op::TextDelete { .. })) {
            return Ok(());
        }
        for (earlier, accepted) in self.journal.iter().zip(&self.accepted) {
            if *accepted <= set.version {
                continue;
            }
            for index in 0..set.ops.len() {
                let shape = match &set.ops[index] {
                    Op::TextInsert { shape, .. } | Op::TextDelete { shape, .. } => *shape,
                    _ => continue,
                };
                // Earlier same-body operations in this very set already stand between the
                // author's base and this offset. The concurrent step below is in base
                // coordinates, so move it through that prefix first; otherwise a later batch
                // offset is compared against an insert that has not been shifted yet.
                let prefix: Vec<Op> = set.ops[..index]
                    .iter()
                    .filter(|op| {
                        matches!(
                            op,
                            Op::TextInsert { shape: target, .. } | Op::TextDelete { shape: target, .. } if *target == shape
                        )
                    })
                    .cloned()
                    .collect();
                for prior in &earlier.ops {
                    match prior {
                        Op::TextSet { shape: target, .. } if *target == shape => {
                            // A removed target is a tombstone, not a stale base: leave the step
                            // for `run`, which refuses it as `Dead` and hands the typed text
                            // back (guarantee 1). Only a live body is a `Stale` base.
                            if self.shape(shape).is_ok() {
                                return Err(Reject::stale("the text body was replaced after this edit began; resync first", self.version));
                            }
                        }
                        Op::TextInsert { shape: target, .. } | Op::TextDelete { shape: target, .. } if *target == shape => {
                            let Some(effective) = crate::texts::rebase_prior(prior, &prefix) else { continue };
                            match &mut set.ops[index] {
                                Op::TextInsert { at, .. } => crate::texts::shift(at, &effective),
                                Op::TextDelete { from, to, .. } => {
                                    crate::texts::shift(from, &effective);
                                    crate::texts::shift(to, &effective);
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        for op in &set.ops {
            // A range collapsed by the rebase is `Invalid` on a live body, but a target that was
            // deleted is a tombstone: leave it for `run`, which refuses it as `Dead`.
            if let Op::TextDelete { shape, from, to } = op
                && to <= from
                && self.shape(*shape).is_ok()
            {
                return Err(Reject::invalid("the deleted text was already changed"));
            }
        }
        Ok(())
    }

    /// Clamp a text operation to the body as it stands now — after the set's earlier operations —
    /// and write the effective offset back. The engine clamps a past-the-end offset when the step
    /// runs; keeping the authored value would compare a later caret against a position that
    /// nothing ever occupied, and a whole-set prepass would clamp a later batch offset against the
    /// body before the earlier insert landed.
    fn clamp_text_op(&self, op: &mut Op) {
        match op {
            Op::TextInsert { shape, at, .. } => {
                let Ok((index, id)) = self.shape(*shape) else { return };
                let Ok(body) = self.text_body(index, id) else { return };
                let len = u32::try_from(body.char_len()).unwrap_or(u32::MAX);
                *at = (*at).min(len);
            }
            Op::TextDelete { shape, from, to } => {
                let Ok((index, id)) = self.shape(*shape) else { return };
                let Ok(body) = self.text_body(index, id) else { return };
                let len = u32::try_from(body.char_len()).unwrap_or(u32::MAX);
                *from = (*from).min(len);
                *to = (*to).min(len);
            }
            _ => {}
        }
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
            Op::TextInsert { shape, at, text } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                let body = self.text_body(index, id)?;
                let (p, c) = crate::texts::offset_position(&body, *at);
                self.call("text.edit", json!({"id": id.0, "at": [p, c]}))?;
                self.call("text.insert", json!({"text": text}))
            }
            Op::TextDelete { shape, from, to } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                let body = self.text_body(index, id)?;
                let len = u32::try_from(body.char_len()).unwrap_or(u32::MAX);
                let (from, to) = ((*from).min(len), (*to).min(len));
                if to <= from {
                    return Err(Reject::invalid("the deleted text was already changed"));
                }
                let (p0, c0) = crate::texts::offset_position(&body, from);
                let (p1, c1) = crate::texts::offset_position(&body, to);
                self.call("text.edit", json!({"id": id.0, "at": [p0, c0]}))?;
                self.call("text.select", json!({"anchor": [p0, c0], "caret": [p1, c1]}))?;
                self.call("text.delete", json!({}))
            }
        }
    }

    /// The addressed shape's own text body, cloned before the engine call. A table, a picture or
    /// a group has no body here: a text operation that names one is invalid, not dead.
    fn text_body(&self, index: usize, id: ShapeId) -> Result<TextBody, Reject> {
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slide = document.slides.get(index).ok_or_else(|| Reject::dead(format!("slide at {index} is gone")))?;
        let shape = find_shape(&slide.shapes, id).ok_or_else(|| Reject::dead(format!("shape {} is gone", id.0)))?;
        match &shape.kind {
            ShapeKind::Shape | ShapeKind::Connector { .. } => Ok(shape.text.clone().unwrap_or_default()),
            _ => Err(Reject::invalid("the shape does not hold text")),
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
/// returns exactly what the author typed, so it can be pasted elsewhere.
fn recoverable_text(op: &Op) -> Option<RecoveredText> {
    match op {
        Op::TextInsert { shape, text, .. } | Op::TextSet { shape, text } => Some(RecoveredText { shape: *shape, text: text.clone() }),
        _ => None,
    }
}
