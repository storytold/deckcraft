//! The ordered session and the replica path.
//!
//! [`Session`] owns one `deckcraft-engine` document, a head version and the journal of accepted
//! change sets. The same type is used on the authoritative side ([`Session::submit`], through a
//! [`RoleGate`]) and on a replica ([`Session::apply_remote`]); both run [`Session::apply`], so the
//! convergence of two replicas is a property of the code, not of the transport.

use std::collections::HashSet;
use std::sync::Arc;

use deckcraft_engine::{Session as Engine, Target};
use deckcraft_model::{Presentation, ShapeId, SlideId, find_shape};
use serde_json::{Value, json};

use crate::contract::{Commit, CommitError, Committed, Reject, RoleGate};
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
        Ok(Self { engine, version: 0, applied: HashSet::new(), journal: Vec::new(), presence: Presence::default(), commit: Commit::default() })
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
        self.run(&set)?;
        self.version = self.version.saturating_add(1);
        self.applied.insert(set.id.clone());
        self.journal.push(set);
        Ok(Applied { version: self.version, replayed: false })
    }

    /// All operations or none: the document is restored if a later operation fails, so a refused
    /// set cannot leave half a slide insert behind.
    fn run(&mut self, set: &ChangeSet) -> Result<(), Reject> {
        let before = self.engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
        for op in &set.ops {
            if let Err(reject) = self.run_op(op) {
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
