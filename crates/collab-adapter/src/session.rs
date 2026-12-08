//! The ordered session and the replica path.
//!
//! [`Session`] owns one `deckcraft-engine` document, a head version and the journal of accepted
//! change sets. The same type is used on the authoritative side ([`Session::submit`], through a
//! [`RoleGate`]) and on a replica ([`Session::apply_remote`]); both run [`Session::apply`], so the
//! convergence of two replicas is a property of the code, not of the transport.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_engine::{EngineError, Session as Engine, Target};
use deckcraft_model::style::{Compound, Dash, Gradient, GradientShape, Line, LineCap, LineJoin};
use deckcraft_model::{ColorBase, ColorRef, Fill, Presentation, Rgba, ShapeId, ShapeKind, SlideId, TextBody, find_shape, find_shape_mut};
use serde_json::{Value, json};

use crate::contract::{Commit, CommitError, Committed, RecoveredText, Reject, RejectCode, RoleGate, Scope};
use crate::history::{Histories, Image, ObjectKey, Step, check_restore, crossing_edit};
use crate::keys::{ShapeKey, SlideKey};
use crate::locks::{HeldLock, LockError, LockTable};
use crate::ops::{CellKey, ChangeSet, EffectChange, EffectsValue, FillValue, HistoryMove, Op, Origin, RunFormat};
use crate::presence::Presence;
use crate::snapshot::Snapshot;
use crate::texts::{BodyKey, Draft, Texts, bodies_of, seed_document};

/// What the caller learns after a set was accepted. `replayed` means the `id` was already in the
/// journal and the document was not touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    pub version: u64,
    pub replayed: bool,
}

/// A lock rejection in words: the holder (or "another session" for a free scope) and the tick its
/// lock stops being valid at. Shared by the two room-side entry points so the message stays one.
fn locked_message(busy: &LockError, suffix: &str) -> String {
    let holder = if busy.holder.is_empty() { "another session" } else { busy.holder.as_str() };
    format!("the scope {} is held by {holder} until tick {}{suffix}", busy.scope.as_str(), busy.expires_at)
}

/// One ordered room, or one replica of it.
pub struct Session {
    engine: Engine,
    version: u64,
    /// The document the journal starts from: the opened file, or the most recent compaction point.
    /// A snapshot stores it so a restart replays the journal onto the base it was authored against
    /// instead of re-applying it to the head.
    base: Arc<Presentation>,
    /// The version `base` sits at. Zero for a freshly opened file; the head at `compact`.
    base_version: u64,
    applied: HashSet<String>,
    journal: Vec<ChangeSet>,
    /// The version each journal entry was accepted at, parallel to `journal`. The head alone is
    /// not enough to rebase a text offset: the transform needs the operations that arrived after
    /// the author's base, in room order.
    accepted: Vec<u64>,
    /// The replicated character sequence behind every offset-addressed text step. Seeded from the
    /// opened document at version 0 and advanced in the same order as the journal.
    texts: HashMap<BodyKey, Texts>,
    /// Each actor's own undo and redo stacks, built from the images of the objects its steps
    /// touched. Session-local: a restarted room replays the journal but starts with empty stacks.
    history: Histories,
    /// The suffix that makes each undo and redo set's id unique in this session.
    history_seq: u64,
    presence: Presence,
    commit: Commit,
}

impl Session {
    pub fn new(engine: Engine) -> Result<Self, Reject> {
        Self::open(engine, 0, None)
    }

    /// The one constructor: a document at `base_version`, no journal yet, and the cabinet etag it
    /// was opened with. `new`/`with_etag` are the version-zero cases; [`restore`](Self::restore)
    /// opens a compaction base and replays the rest.
    fn open(mut engine: Engine, base_version: u64, etag: Option<String>) -> Result<Self, Reject> {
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
        // The body sequence is seeded from the base document, so an offset in the first set
        // resolves against exactly the characters its author saw.
        let base = engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
        let texts = seed_document(&base);
        Ok(Self {
            engine,
            version: base_version,
            base,
            base_version,
            applied: HashSet::new(),
            journal: Vec::new(),
            accepted: Vec::new(),
            texts,
            history: Histories::default(),
            history_seq: 0,
            presence: Presence::default(),
            commit: Commit::new(etag),
        })
    }

    /// A room opened from a file store that reported its current etag.
    pub fn with_etag(engine: Engine, etag: Option<String>) -> Result<Self, Reject> {
        Self::open(engine, 0, etag)
    }

    /// The serialisable image of this room: the base document, the journal after it, the version it
    /// reaches and the cabinet etag. Presence is not included, because it is never snapshotted.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            base: self.base.clone(),
            base_version: self.base_version,
            version: self.version,
            journal: self.journal.clone(),
            etag: self.commit.etag().map(str::to_string),
        }
    }

    /// Rebuild the room an image was taken from. The journal is replayed onto the stored base, so
    /// the derived state — the replicated `Texts` sequence and the per-actor undo stacks — is
    /// rebuilt by the same path a live room follows, not trusted from bytes. The restored head must
    /// match the image's, or the image is refused rather than silently mis-based.
    pub fn restore(snapshot: Snapshot) -> Result<Self, Reject> {
        let mut session = Self::open(engine_from(&snapshot.base), snapshot.base_version, snapshot.etag)?;
        for set in snapshot.journal {
            session.apply_remote(set)?;
        }
        if session.version != snapshot.version {
            return Err(Reject::invalid(format!("the snapshot reaches version {} but the image says {}", session.version, snapshot.version)));
        }
        Ok(session)
    }

    /// Fold the journal into the base: the current document becomes the new base at the current
    /// version, the journal and the per-actor history are dropped, and the `Texts` sequence is
    /// re-seeded from the head. Applied set ids are kept, so an in-flight resend stays idempotent.
    /// A compacted room hands newcomers the snapshot instead of the journal.
    pub fn compact(&mut self) -> Result<(), Reject> {
        let document = self.document_arc().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        self.base = document;
        self.base_version = self.version;
        self.journal.clear();
        self.accepted.clear();
        self.history = Histories::default();
        self.texts = seed_document(&self.base);
        Ok(())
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

    /// The room's structured-command path (RFC-0020, the two-model session). A structural set must
    /// be covered by a live scope lock the authoring session already holds; a command-class set —
    /// text, run formatting, a table-cell offset, or an undo/redo restore — passes freely, because
    /// it takes the lock-free path and rebases instead of blocking. The lock table lives on the
    /// room, not the replica: [`apply_remote`](Self::apply_remote) never re-checks it.
    pub fn submit_locked(&mut self, gate: RoleGate, locks: &LockTable, set: ChangeSet, now: u64) -> Result<Applied, Reject> {
        gate.check_write()?;
        if let Err(busy) = locks.check(&set, now) {
            return Err(Reject::locked(locked_message(&busy, "; take the lock before a structural step")));
        }
        self.apply(set)
    }

    /// Take a scope lock for an editing session. A viewer may not hold a write lock, so the role is
    /// checked here as well as on [`submit_locked`](Self::submit_locked).
    pub fn acquire_lock(&self, gate: RoleGate, locks: &mut LockTable, scope: Scope, actor: &str, now: u64) -> Result<HeldLock, Reject> {
        gate.check_write()?;
        locks.acquire(scope, actor, now).map_err(|busy| Reject::locked(locked_message(&busy, "")))
    }

    fn apply(&mut self, set: ChangeSet) -> Result<Applied, Reject> {
        if self.applied.contains(&set.id) {
            return Ok(Applied { version: self.version, replayed: true });
        }
        // A restore carries an exact model value, so an edit may never submit one; an undo or a
        // redo carries only restores.
        match set.origin {
            Origin::Edit => {
                if set.history.is_some() {
                    return Err(Reject::invalid("an edit does not move a history"));
                }
                if set.ops.iter().any(Op::is_restore) {
                    return Err(Reject::invalid("a restore step is only valid as an undo or a redo"));
                }
            }
            Origin::Undo | Origin::Redo => {
                if set.ops.iter().any(|op| !op.is_restore()) {
                    return Err(Reject::invalid("a history move carries only restores"));
                }
            }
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
        let before = self.engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
        let mut set = set;
        // `run` resolves every offset against the author's base while the engine and the `Texts`
        // sequence advance at the head. It writes the effective, head-relative offsets back into
        // the operations, so the journal replays a set that already sits on its accepted head.
        let touched = self.run(&mut set, base, accepted, &before)?;
        // The stored base is the head the set was applied on, so a structural step passes the
        // staleness check when the journal is replayed in order.
        set.version = journal_version;
        self.version = accepted;
        self.applied.insert(set.id.clone());
        // Only a user edit enters the actor's history; an undo or a redo moves it. A replica that
        // never saw the edit the move names applies the restores but has no stack to move.
        let step = if set.origin == Origin::Edit { Some(capture_step(&set.id, &set.actor, &touched, &before, self.document())) } else { None };
        let origin = set.origin;
        let actor = set.actor.clone();
        let history = set.history.clone();
        self.journal.push(set);
        self.accepted.push(accepted);
        // A history move advances the sequence in both the room that made it and a room that
        // replays it, so a later undo gets an id no replayed set already used.
        if history.is_some() {
            self.history_seq = self.history_seq.saturating_add(1);
        }
        if let Some(step) = step {
            self.history.record(step);
        } else if let Some(history) = history {
            let undo = origin == Origin::Undo;
            if history.undo == undo
                && let Ok(top) = if undo { self.history.peek_undo(&actor) } else { self.history.peek_redo(&actor) }
                && top.id == history.step
            {
                if undo {
                    self.history.commit_undo(&actor);
                } else {
                    self.history.commit_redo(&actor);
                }
            }
        }
        Ok(Applied { version: self.version, replayed: false })
    }

    /// All operations or none: the document and the replicated sequence are restored if a later
    /// operation fails, so a refused set cannot leave half a slide insert or a tombstone behind.
    ///
    /// An offset operation is resolved against the ids visible at `base`, i.e. the characters its
    /// author saw, while the engine writes at the head. The effective head-relative offset is
    /// written back into the step, so the stored journal replays against the head it was accepted
    /// on without a second transform. The objects the set touched are returned so the caller can
    /// record their before and after images for per-user undo.
    fn run(&mut self, set: &mut ChangeSet, base: u64, accepted: u64, before: &Arc<Presentation>) -> Result<Vec<Touch>, Reject> {
        let before_texts = self.texts.clone();
        let authored = set.ops.clone();
        let mut journaled: Vec<Op> = Vec::with_capacity(authored.len());
        let mut touched: Vec<Touch> = Vec::new();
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
                                Some(draft) => self.apply_text(op, draft, accepted).map(|ops| {
                                    journaled.extend(ops);
                                    touched.push(Touch::Body { shape, cell });
                                }),
                                None => Err(Reject::invalid("the text body is unknown")),
                            }
                        }
                        Err(reject) => Err(reject),
                    }
                }
                None => {
                    let result = self.run_op(op, accepted);
                    if result.is_ok() {
                        // A body a structural step just created is born at this version; a later
                        // text step in the same set must see it, so its draft starts from it.
                        for key in self.register_new_bodies(accepted) {
                            created.insert(key);
                            drafts.remove(&key);
                        }
                        journaled.push(op.clone());
                        self.touch_structural(op, before, &mut touched);
                    }
                    result
                }
            };
            if let Err(reject) = outcome {
                return self.fail(reject, op, before, before_texts);
            }
        }
        set.ops = journaled;
        Ok(touched)
    }

    /// Restore both the document and the sequence, then apply guarantee 1 to the refused step.
    fn fail(&mut self, mut reject: Reject, op: &Op, before: &Arc<Presentation>, before_texts: HashMap<BodyKey, Texts>) -> Result<Vec<Touch>, Reject> {
        if reject.code == RejectCode::Dead
            && let Some(copy) = recoverable_text(op)
        {
            reject = reject.with_recovered(copy);
        }
        if let Ok(state) = self.engine.doc_mut() {
            state.doc = before.clone();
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
        self.journal.iter().zip(&self.accepted).any(|(set, accepted)| *accepted > base && set.ops.iter().any(|op| body_replacement(op) == Some(key)))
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

    fn run_op(&mut self, op: &Op, accepted: u64) -> Result<(), Reject> {
        if op.is_restore() {
            check_restore(op)?;
        }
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
            // A move or a resize is one absolute box: the engine's own `shape.setBounds` clamps
            // and keeps the rotation-centre rule, so both replicas derive the same value.
            Op::ShapeGeometry { shape, rect } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                self.call("shape.setBounds", json!({"ids": [id.0], "x": rect[0], "y": rect[1], "w": rect[2], "h": rect[3]}))
            }
            Op::ShapeFill { shape, fill } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                let args = match fill {
                    FillValue::Solid { color } => json!({"ids": [id.0], "color": color}),
                    FillValue::Gradient(gradient) => json!({"ids": [id.0], "gradient": gradient_args(gradient)?}),
                    FillValue::Pattern(pattern) => json!({
                        "ids": [id.0],
                        "pattern": {"preset": pattern.preset, "fg": color_args(&pattern.fg)?, "bg": color_args(&pattern.bg)?},
                    }),
                    FillValue::None => json!({"ids": [id.0], "none": true}),
                    FillValue::Clear => json!({"ids": [id.0], "reset": true}),
                };
                self.call("shape.fill", args)
            }
            // A flip also mirrors the rotation (`rot` becomes `360 - rot`), so a changed axis is
            // flipped first and the absolute angle is written last. The bits the call reads are the
            // replica's own; a replica with the same document has the same starting point.
            Op::ShapeRotation { shape, rot, flip_h, flip_v } => self.apply_rotation(*shape, *rot, *flip_h, *flip_v),
            Op::ShapeOutline { shape, outline } => self.apply_outline(*shape, outline.as_deref()),
            Op::ShapeEffects { shape, effects } => {
                if effects.is_empty() {
                    return Err(Reject::invalid("the effect step names no property"));
                }
                self.apply_effects(*shape, effects)
            }
            Op::SlideSize { width, height } => {
                // The same command, with the same `scale: none`, stretches the masters and layouts
                // on both sides; the slides' content is left alone, so a canvas resize converges.
                self.call("design.slideSize", json!({"w": width, "h": height, "scale": "none"}))
            }
            Op::Notes { slide, text } => {
                let index = self.slide_index(*slide)?;
                self.select_slide(index)?;
                self.call("slide.notes", json!({"index": index, "text": text}))
            }
            // A restore is the exact value an undo or redo puts back; it is applied to the model
            // through the engine's own edit path so group refit and connector routing still run,
            // and the whole set is rolled back if a later operation fails.
            Op::SlideRestore { id, index, value } => {
                self.restore_slide(*id, *index, value.as_deref())?;
                match value {
                    Some(slide) => seed_shape_texts(&mut self.texts, *id, &slide.shapes, accepted),
                    None => self.drop_slide_texts(*id, accepted),
                }
                Ok(())
            }
            Op::ShapeRestore { slide, shape, index, value } => {
                self.restore_shape(*slide, *shape, *index, value.as_deref())?;
                match value {
                    Some(shape) => seed_shape_texts(&mut self.texts, slide.0, std::slice::from_ref(shape.as_ref()), accepted),
                    None => self.drop_shape_texts(slide.0, *shape, accepted),
                }
                Ok(())
            }
            Op::BodyRestore { shape, cell, body } => {
                self.restore_body(*shape, *cell, body.as_deref())?;
                let key = (*shape, *cell);
                match body.as_deref() {
                    Some(body) => seed_body_text(&mut self.texts, key, &body.text(), accepted),
                    None => {
                        if let Some(texts) = self.texts.get_mut(&key) {
                            texts.replace(&[], accepted);
                        }
                    }
                }
                Ok(())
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

    /// Take back this actor's latest edit as a new ordered set (RFC-0020 per-user undo). Every
    /// object the step touched must still hold the step's after image; a later change by another
    /// participant answers [`RejectCode::UndoConflict`] and moves neither the document nor the
    /// stack, so their edit is never overwritten.
    pub fn undo(&mut self, gate: RoleGate, actor: &str) -> Result<Applied, Reject> {
        gate.check_write()?;
        self.history_move(actor, true)
    }

    /// Re-apply the step this actor's latest undo took back. The before image is the expectation:
    /// a peer's later change answers [`RejectCode::UndoConflict`].
    pub fn redo(&mut self, gate: RoleGate, actor: &str) -> Result<Applied, Reject> {
        gate.check_write()?;
        self.history_move(actor, false)
    }

    fn history_move(&mut self, actor: &str, undo: bool) -> Result<Applied, Reject> {
        let step = if undo { self.history.peek_undo(actor)? } else { self.history.peek_redo(actor)? };
        if !step.reversible() {
            return Err(Reject::invalid("the latest edit touches an object this adapter cannot restore exactly"));
        }
        let before = step.before.as_deref().ok_or_else(|| Reject::invalid("the history step has no image"))?;
        let after = step.after.as_deref().ok_or_else(|| Reject::invalid("the history step has no image"))?;
        // Undo puts the before image back and expects the after image; redo is the other way.
        let (expectation, restore) = if undo { (after, before) } else { (before, after) };
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        if !expectation.iter().all(|image| image.matches(document)) {
            return Err(crossing_edit());
        }
        let ops = restore.iter().map(Image::to_op).collect();
        let sequence = self.history_seq;
        let (direction, origin) = if undo { ("undo", Origin::Undo) } else { ("redo", Origin::Redo) };
        let set = ChangeSet {
            id: format!("history:{sequence}:{direction}:{}", step.id),
            version: self.version,
            actor: actor.to_string(),
            origin,
            history: Some(HistoryMove { undo, step: step.id.clone() }),
            ops,
        };
        self.apply(set)
    }

    /// Put a slide back at `index`, or remove it when `value` is `None`. A restore is the exact
    /// model value, so a deleted slide's shapes, notes and layout come back unchanged.
    fn restore_slide(&mut self, id: u32, index: usize, value: Option<&deckcraft_model::Slide>) -> Result<(), Reject> {
        self.engine
            .edit(|document, _| {
                document.slides.retain(|slide| slide.id.0 != id);
                if let Some(value) = value {
                    let at = index.min(document.slides.len());
                    document.slides.insert(at, Arc::new((*value).clone()));
                }
                Ok(())
            })
            .map_err(|error| Reject::invalid(format!("slide restore: {error}")))
    }

    /// Put one top-level shape back at `index`, or remove it. A shape nested in a group cannot be
    /// addressed by a top-level insert; the history records such a step as a barrier instead.
    fn restore_shape(&mut self, slide: SlideKey, shape: u32, index: usize, value: Option<&deckcraft_model::Shape>) -> Result<(), Reject> {
        self.engine
            .edit(|document, _| {
                let page = document
                    .slides
                    .iter_mut()
                    .find(|candidate| candidate.id.0 == slide.0)
                    .ok_or_else(|| EngineError::Other("the slide is gone".into()))?;
                let page = Arc::make_mut(page);
                if value.is_some()
                    && !page.shapes.iter().any(|candidate| candidate.id.0 == shape)
                    && find_shape(&page.shapes, ShapeId(shape)).is_some()
                {
                    return Err(EngineError::Other("the shape is nested in a group".into()));
                }
                page.shapes.retain(|candidate| candidate.id.0 != shape);
                if let Some(value) = value {
                    let at = index.min(page.shapes.len());
                    page.shapes.insert(at, (*value).clone());
                }
                Ok(())
            })
            .map_err(|error| Reject::invalid(format!("shape restore: {error}")))
    }

    /// Put a whole text body back, with every run, its formatting and the paragraph properties.
    /// `None` restores a shape whose text body did not exist; a table cell always has one.
    fn restore_body(&mut self, shape: ShapeKey, cell: Option<CellKey>, body: Option<&TextBody>) -> Result<(), Reject> {
        self.engine
            .edit(|document, _| {
                let page = document
                    .slides
                    .iter_mut()
                    .find(|candidate| candidate.id.0 == shape.slide)
                    .ok_or_else(|| EngineError::Other("the slide is gone".into()))?;
                let page = Arc::make_mut(page);
                let target = find_shape_mut(&mut page.shapes, ShapeId(shape.shape)).ok_or_else(|| EngineError::Other("the shape is gone".into()))?;
                match cell {
                    Some(cell) => {
                        let ShapeKind::Table(table) = &mut target.kind else {
                            return Err(EngineError::Other("the shape is not a table".into()));
                        };
                        let target =
                            table.cell_mut(cell.row as usize, cell.col as usize).ok_or_else(|| EngineError::Other("the cell is gone".into()))?;
                        target.text = body.cloned().unwrap_or_default();
                    }
                    None => target.text = body.cloned(),
                }
                Ok(())
            })
            .map_err(|error| Reject::invalid(format!("body restore: {error}")))
    }

    /// Tombstone the text sequence of every body on a slide a restore removed. The characters stay
    /// visible to a base version that predates the restore, so a concurrent offset step is judged
    /// against what its author saw instead of silently landing on a new sequence.
    fn drop_slide_texts(&mut self, slide: u32, accepted: u64) {
        let keys: Vec<BodyKey> = self.texts.keys().filter(|key| key.0.slide == slide).copied().collect();
        for key in keys {
            if let Some(texts) = self.texts.get_mut(&key) {
                texts.replace(&[], accepted);
            }
        }
    }

    fn drop_shape_texts(&mut self, slide: u32, shape: u32, accepted: u64) {
        let keys: Vec<BodyKey> = self.texts.keys().filter(|key| key.0.slide == slide && key.0.shape == shape).copied().collect();
        for key in keys {
            if let Some(texts) = self.texts.get_mut(&key) {
                texts.replace(&[], accepted);
            }
        }
    }

    /// Record the object a structural step just changed, so its before and after images can be
    /// taken once the whole set has landed. A text step records its body in `run` itself.
    fn touch_structural(&self, op: &Op, before: &Presentation, touched: &mut Vec<Touch>) {
        let Some(after) = self.document() else { return };
        match op {
            Op::SlideInsert { at, .. } => {
                let known: HashSet<u32> = before.slides.iter().map(|slide| slide.id.0).collect();
                let fresh = after.slides.iter().find(|slide| !known.contains(&slide.id.0) && !touched.contains(&Touch::Slide(slide.id.0)));
                match fresh {
                    Some(slide) => touched.push(Touch::Slide(slide.id.0)),
                    None => {
                        if let Some(slide) = after.slides.get(*at)
                            && !touched.contains(&Touch::Slide(slide.id.0))
                        {
                            touched.push(Touch::Slide(slide.id.0));
                        }
                    }
                }
            }
            Op::SlideDelete { slide } | Op::SlideMove { slide, .. } => touched.push(Touch::Slide(slide.0)),
            Op::ShapeInsert { slide, .. } => {
                let known: HashSet<u32> = before
                    .slides
                    .iter()
                    .find(|page| page.id.0 == slide.0)
                    .map(|page| page.shapes.iter().map(|shape| shape.id.0).collect())
                    .unwrap_or_default();
                if let Some(page) = after.slides.iter().find(|page| page.id.0 == slide.0)
                    && let Some(shape) = page
                        .shapes
                        .iter()
                        .find(|shape| !known.contains(&shape.id.0) && !touched.contains(&Touch::Shape { slide: slide.0, shape: shape.id.0 }))
                {
                    touched.push(Touch::Shape { slide: slide.0, shape: shape.id.0 });
                }
            }
            Op::ShapeDelete { shape } => touched.push(Touch::Shape { slide: shape.slide, shape: shape.shape }),
            Op::ShapeGeometry { shape, .. }
            | Op::ShapeFill { shape, .. }
            | Op::ShapeRotation { shape, .. }
            | Op::ShapeOutline { shape, .. }
            | Op::ShapeEffects { shape, .. } => {
                touched.push(Touch::Shape { slide: shape.slide, shape: shape.shape });
            }
            Op::SlideSize { .. } => touched.push(Touch::Size),
            Op::Notes { slide, .. } => touched.push(Touch::Slide(slide.0)),
            _ => {}
        }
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

    /// The placed box of one shape: its rotation and flips read from the replica's own document. A
    /// shape that inherits its box (a placeholder with no `xfrm`) has no rotation of its own, so a
    /// rotation step on it is `Invalid` rather than a guess.
    fn xfrm_of(&self, key: ShapeKey) -> Result<deckcraft_model::Xfrm, Reject> {
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slide =
            document.slides.iter().find(|slide| slide.id.0 == key.slide).ok_or_else(|| Reject::dead(format!("slide {} is gone", key.slide)))?;
        let shape = find_shape(&slide.shapes, key.shape_id()).ok_or_else(|| Reject::dead(format!("shape {}.{} is gone", key.slide, key.shape)))?;
        shape.xfrm.ok_or_else(|| Reject::invalid("the shape inherits its box, so it has no rotation of its own"))
    }

    /// Set a shape's rotation and both flips: flip the axes whose bit differs, then write the
    /// absolute angle. The engine's flip mirrors the rotation, so the angle is always written last.
    fn apply_rotation(&mut self, shape: ShapeKey, rot: f64, flip_h: bool, flip_v: bool) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        let current = self.xfrm_of(shape)?;
        let mut flipped = false;
        if current.flip_h != flip_h {
            self.call("shape.flip", json!({"ids": [id.0], "axis": "horizontal"}))?;
            flipped = true;
        }
        if current.flip_v != flip_v {
            self.call("shape.flip", json!({"ids": [id.0], "axis": "vertical"}))?;
            flipped = true;
        }
        if flipped || current.rot != rot {
            self.call("shape.rotate", json!({"ids": [id.0], "deg": rot}))?;
        }
        Ok(())
    }

    /// Set a shape's outline from its model `Line`, or clear it.
    fn apply_outline(&mut self, shape: ShapeKey, outline: Option<&Line>) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        let args = match outline {
            None => json!({"ids": [id.0], "reset": true}),
            Some(line) => line_args(id, line)?,
        };
        self.call("shape.line", args)
    }

    /// Apply a field-by-field effects step to one shape.
    fn apply_effects(&mut self, shape: ShapeKey, effects: &EffectsValue) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        self.call("shape.effects", effects_args(id, effects)?)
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

/// The engine's `gradient` parameter for a model gradient. The command reconstructs the value, so a
/// field it cannot set exactly is refused instead of sent wrong: a scaled linear gradient, a
/// non-zero tile rectangle or an unknown path name has no form here.
fn gradient_args(gradient: &Gradient) -> Result<Value, Reject> {
    if gradient.tile != [0.0; 4] {
        return Err(Reject::invalid("a gradient tile rectangle is not expressible"));
    }
    let stops = gradient.stops.iter().map(|stop| Ok(json!([stop.pos, color_args(&stop.color)?]))).collect::<Result<Vec<Value>, Reject>>()?;
    if stops.len() < 2 {
        return Err(Reject::invalid("a gradient needs at least two stops"));
    }
    let mut args = serde_json::Map::new();
    args.insert("stops".into(), Value::Array(stops));
    match &gradient.shape {
        GradientShape::Linear { angle, scaled } => {
            if *scaled {
                return Err(Reject::invalid("a scaled linear gradient is not expressible"));
            }
            args.insert("angle".into(), json!(angle));
        }
        GradientShape::Path { path, focus } => {
            let kind = match path.as_str() {
                "circle" => "radial",
                "rect" => "rectangular",
                "shape" => "path",
                _ => return Err(Reject::invalid(format!("the gradient path `{path}` is not expressible"))),
            };
            args.insert("kind".into(), kind.into());
            args.insert("focus".into(), json!(focus));
        }
    }
    args.insert("rotateWithShape".into(), json!(gradient.rotate_with_shape));
    if let Some(flip) = gradient.flip {
        args.insert("flip".into(), flip.xml().into());
    }
    Ok(Value::Object(args))
}

/// A model colour as the engine's `color_value` reads it: a base (RGB with its alpha, a theme slot,
/// a preset or a system colour) plus one key per transform. A transform that carries no value is
/// written with `0`, which the parser turns back into the same variant.
fn color_args(color: &ColorRef) -> Result<Value, Reject> {
    let mut args = serde_json::Map::new();
    let hex = |rgb: &Rgba| {
        if rgb.a == 255 { format!("#{}", rgb.hex()) } else { format!("#{:02X}{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b, rgb.a) }
    };
    match &color.base {
        ColorBase::Rgb { rgb } => {
            args.insert("rgb".into(), hex(rgb).into());
        }
        ColorBase::Scheme { slot } => {
            args.insert("scheme".into(), slot.xml_name().into());
        }
        ColorBase::Preset { name } => {
            args.insert("preset".into(), name.clone().into());
        }
        ColorBase::System { name, last } => {
            args.insert("system".into(), name.clone().into());
            args.insert("last".into(), hex(last).into());
        }
    }
    for transform in &color.mods {
        args.insert(transform.xml_name().into(), transform.value().map_or_else(|| json!(0), |value| json!(value)));
    }
    Ok(Value::Object(args))
}

/// The engine's `shape.line` parameter for a model outline. Every field the command can name is
/// written; a field it cannot (a custom dash, a non-solid outline fill, an arrowhead whose width
/// and length differ) is refused. The fields it does not touch (`align`, `miter_limit`) stay as the
/// document has them, and the capture's proof is what catches a change it could not carry.
fn line_args(id: ShapeId, line: &Line) -> Result<Value, Reject> {
    let mut args = serde_json::Map::new();
    args.insert("ids".into(), json!([id.0]));
    match &line.fill {
        Some(Fill::Solid { color }) => {
            args.insert("color".into(), color_args(color)?);
        }
        Some(Fill::None) => {
            args.insert("none".into(), json!(true));
        }
        Some(_) => return Err(Reject::invalid("an outline fill that is not a solid colour is not expressible")),
        None => {}
    }
    if let Some(width) = line.width {
        args.insert("width".into(), json!(width));
    }
    if let Some(dash) = &line.dash {
        match dash {
            Dash::Preset { name } => {
                args.insert("dash".into(), name.clone().into());
            }
            Dash::Custom { .. } => return Err(Reject::invalid("a custom dash pattern is not expressible")),
        }
    }
    if let Some(cap) = line.cap {
        args.insert("cap".into(), cap_name(cap).into());
    }
    if let Some(join) = line.join {
        args.insert("join".into(), join_name(join).into());
    }
    if let Some(compound) = line.compound {
        args.insert("compound".into(), compound_name(compound).into());
    }
    for (key, end) in [("head", &line.head), ("tail", &line.tail)] {
        match end {
            Some(end) => {
                if end.w != end.len || !matches!(end.w.as_str(), "sm" | "med" | "lg") {
                    return Err(Reject::invalid(format!("the {key} arrowhead size is not expressible")));
                }
                args.insert(key.into(), end.kind.clone().into());
                args.insert(format!("{key}Size"), end.w.clone().into());
            }
            None => {
                args.insert(key.into(), "none".into());
            }
        }
    }
    Ok(Value::Object(args))
}

/// The engine's `shape.effects` parameter for a field-by-field effect step. The command merges into
/// the shape's current effects, so a cleared field is written as the command's own clear (`"none"`,
/// a zero soft edge) and a reset as `reset: true`. A shadow with a transform the command does not
/// name is refused.
fn effects_args(id: ShapeId, effects: &EffectsValue) -> Result<Value, Reject> {
    let mut args = serde_json::Map::new();
    args.insert("ids".into(), json!([id.0]));
    if effects.reset {
        args.insert("reset".into(), json!(true));
        return Ok(Value::Object(args));
    }
    if let Some(shadow) = &effects.shadow {
        match shadow {
            EffectChange::Clear => {
                args.insert("shadow".into(), "none".into());
            }
            EffectChange::Set(shadow) => {
                if shadow.rotate_with_shape || shadow.sx != 1.0 || shadow.sy != 1.0 || shadow.kx != 0.0 || shadow.ky != 0.0 || shadow.align != "tl" {
                    return Err(Reject::invalid("a shadow with a transform the command does not name is not expressible"));
                }
                args.insert(
                    "shadow".into(),
                    json!({
                        "color": color_args(&shadow.color)?,
                        "blur": shadow.blur,
                        "dist": shadow.dist,
                        "dir": shadow.dir,
                        "inner": shadow.inner,
                    }),
                );
            }
        }
    }
    if let Some(glow) = &effects.glow {
        match glow {
            EffectChange::Clear => {
                args.insert("glow".into(), "none".into());
            }
            EffectChange::Set(glow) => {
                args.insert("glow".into(), json!({"color": color_args(&glow.color)?, "radius": glow.radius}));
            }
        }
    }
    if let Some(edge) = &effects.soft_edge {
        match edge {
            EffectChange::Clear => {
                args.insert("softEdges".into(), json!(0.0));
            }
            EffectChange::Set(radius) => {
                if *radius <= 0.0 {
                    return Err(Reject::invalid("a non-positive soft edge is not expressible"));
                }
                args.insert("softEdges".into(), json!(radius));
            }
        }
    }
    if let Some(bevel) = &effects.bevel {
        match bevel {
            EffectChange::Clear => {
                args.insert("bevel".into(), "none".into());
            }
            EffectChange::Set(name) => {
                args.insert("bevel".into(), name.clone().into());
            }
        }
    }
    if args.len() == 1 {
        return Err(Reject::invalid("the effect step names no property"));
    }
    Ok(Value::Object(args))
}

fn cap_name(cap: LineCap) -> &'static str {
    match cap {
        LineCap::Flat => "flat",
        LineCap::Round => "round",
        LineCap::Square => "square",
    }
}

fn join_name(join: LineJoin) -> &'static str {
    match join {
        LineJoin::Round => "round",
        LineJoin::Bevel => "bevel",
        LineJoin::Miter => "miter",
    }
}

fn compound_name(compound: Compound) -> &'static str {
    match compound {
        Compound::Single => "single",
        Compound::Double => "double",
        Compound::ThickThin => "thickThin",
        Compound::ThinThick => "thinThick",
        Compound::Triple => "triple",
    }
}

/// A fresh engine holding exactly `presentation`: the snapshot's base document, with an empty
/// engine history and a neutral selection so a replayed command cannot read local state.
fn engine_from(presentation: &Presentation) -> Engine {
    let mut engine = Engine::with_new();
    if let Ok(state) = engine.doc_mut() {
        state.doc = Arc::new(presentation.clone());
        state.history = Default::default();
        state.selection.target = Target::Slides;
        state.selection.slide = 0;
        state.selection.slides.clear();
        state.selection.shapes.clear();
        state.selection.cells = None;
        state.selection.text = None;
    }
    engine
}

/// One object a change set touched, while its before and after images are still to be taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Touch {
    Slide(u32),
    Shape { slide: u32, shape: u32 },
    Body { shape: ShapeKey, cell: Option<CellKey> },
    Size,
}

impl Touch {
    fn key(self) -> ObjectKey {
        match self {
            Touch::Slide(id) => ObjectKey::Slide(id),
            Touch::Shape { slide, shape } => ObjectKey::Shape { slide, shape },
            Touch::Body { shape, cell } => ObjectKey::Body { shape, cell },
            Touch::Size => ObjectKey::Size,
        }
    }
}

/// Take the exact before and after image of every object a set touched. An object the adapter
/// cannot image (a structural step on a shape nested in a group) turns the whole step into a
/// barrier: it keeps its place in the history but cannot be undone.
fn capture_step(id: &str, actor: &str, touched: &[Touch], before: &Presentation, after: Option<&Presentation>) -> Step {
    let keys = || touched.iter().map(|touch| touch.key()).collect::<Vec<ObjectKey>>();
    let Some(after) = after else { return Step::barrier(id.to_string(), actor.to_string(), keys()) };
    // The canvas size has no exact image here (the command also stretches every master and layout),
    // so a step that resizes it is a barrier: it keeps its place and an undo is refused instead of
    // restoring a size the document never had.
    if touched.contains(&Touch::Size) {
        return Step::barrier(id.to_string(), actor.to_string(), keys());
    }
    // A whole slide image already carries every shape and body on it; a whole shape image carries
    // its own body. Drop the narrower images so a restore never writes one object twice.
    let slides: HashSet<u32> = touched
        .iter()
        .filter_map(|touch| match touch {
            Touch::Slide(id) => Some(*id),
            _ => None,
        })
        .collect();
    let shapes: HashSet<(u32, u32)> = touched
        .iter()
        .filter_map(|touch| match touch {
            Touch::Shape { slide, shape } => Some((*slide, *shape)),
            _ => None,
        })
        .collect();
    let mut unique: Vec<Touch> = Vec::new();
    for touch in touched {
        let covered = match touch {
            Touch::Slide(_) | Touch::Size => false,
            Touch::Shape { slide, .. } => slides.contains(slide),
            Touch::Body { shape, .. } => slides.contains(&shape.slide) || shapes.contains(&(shape.slide, shape.shape)),
        };
        if !covered && !unique.contains(touch) {
            unique.push(*touch);
        }
    }
    let mut before_images = Vec::with_capacity(unique.len());
    let mut after_images = Vec::with_capacity(unique.len());
    for touch in &unique {
        let pair = match touch {
            Touch::Slide(id) => Image::slide(before, *id).zip(Image::slide(after, *id)),
            Touch::Shape { slide, shape } => Image::shape(before, SlideKey(*slide), *shape).zip(Image::shape(after, SlideKey(*slide), *shape)),
            Touch::Body { shape, cell } => Image::body(before, *shape, *cell).zip(Image::body(after, *shape, *cell)),
            // Unreachable: a `Size` touch is turned into a barrier above, before images are taken.
            Touch::Size => None,
        };
        match pair {
            Some((before, after)) => {
                before_images.push(before);
                after_images.push(after);
            }
            None => return Step::barrier(id.to_string(), actor.to_string(), keys()),
        }
    }
    Step {
        id: id.to_string(),
        actor: actor.to_string(),
        keys: unique.iter().map(|touch| touch.key()).collect(),
        before: Some(before_images),
        after: Some(after_images),
    }
}

/// Advance one body's replicated sequence to `text` as a whole-body replacement: everything live
/// is tombstoned at `accepted` and the new characters are born there, so the characters an older
/// base saw stay visible to that base instead of disappearing from its coordinate space.
fn seed_body_text(texts: &mut HashMap<BodyKey, Texts>, key: BodyKey, text: &str, accepted: u64) {
    let count = crate::texts::normalize(text).chars().count();
    let texts = texts.entry(key).or_default();
    let ids = texts.alloc(count);
    texts.replace(&ids, accepted);
}

/// Re-seed every body a restored shape subtree carries: its own body, each table cell and a
/// group's children. A structural restore is a whole-object replacement for the sequence too.
fn seed_shape_texts(texts: &mut HashMap<BodyKey, Texts>, slide: u32, shapes: &[deckcraft_model::Shape], accepted: u64) {
    for shape in shapes {
        let key = ShapeKey { slide, shape: shape.id.0 };
        match &shape.kind {
            ShapeKind::Shape | ShapeKind::Connector { .. } => {
                let text = shape.text.as_ref().map(TextBody::text).unwrap_or_default();
                seed_body_text(texts, (key, None), &text, accepted);
            }
            ShapeKind::Table(table) => {
                for (row, line) in table.rows.iter().enumerate() {
                    for (col, cell) in line.cells.iter().enumerate() {
                        let (Ok(row), Ok(col)) = (u32::try_from(row), u32::try_from(col)) else { continue };
                        seed_body_text(texts, (key, Some(CellKey { row, col })), &cell.text.text(), accepted);
                    }
                }
            }
            ShapeKind::Group { children, .. } => seed_shape_texts(texts, slide, children, accepted),
            _ => {}
        }
    }
}

/// A step that replaces a whole body, so every offset authored before it is meaningless. A
/// restore is a whole-body replacement too: an undo of a text edit resets the sequence.
fn body_replacement(op: &Op) -> Option<BodyKey> {
    match op {
        Op::TextSet { shape, .. } => Some((*shape, None)),
        Op::CellSet { shape, cell, .. } => Some((*shape, Some(*cell))),
        Op::BodyRestore { shape, cell, .. } => Some((*shape, *cell)),
        _ => None,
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
