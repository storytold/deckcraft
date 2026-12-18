//! The ordered session and the replica path.
//!
//! [`Session`] owns one `deckcraft-engine` document, a head version and the journal of accepted
//! change sets. The same type is used on the authoritative side ([`Session::submit`], through a
//! [`RoleGate`]) and on a replica ([`Session::apply_remote`]); both run [`Session::apply`], so the
//! convergence of two replicas is a property of the code, not of the transport.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_structure::{
    ChangeSet as StructureChangeSet, GroupId, Node, ObjectId, Place as StructurePlace, StructureOp, Tree, ZOrder as StructureZOrder,
};
use deckcraft_engine::{EngineError, Session as Engine, Target};
use deckcraft_model::style::{Compound, Dash, Gradient, GradientShape, Line, LineCap, LineJoin};
use deckcraft_model::{ColorBase, ColorRef, Fill, Presentation, Rgba, ShapeId, ShapeKind, SlideId, TextBody, find_shape, find_shape_mut};
use serde_json::{Value, json};

use crate::contract::{Commit, CommitError, Committed, RecoveredText, Reject, RejectCode, RoleGate, Scope};
use crate::history::{Histories, Image, ObjectKey, Step, check_restore, crossing_edit};
use crate::keys::{ShapeKey, SlideKey};
use crate::locks::{HeldLock, LockError, LockTable};
use crate::ops::{
    AnimationEdit, Arrange, CellKey, ChangeSet, ChartDataValue, ChartOptionsValue, ChartType, EffectChange, EffectsValue, FillValue, HistoryMove, Op,
    Origin, Place, RunFormat, SlideTransition, SmartArtChange, TableProperty, TableStructure, ZOrder,
};
use crate::presence::Presence;
use crate::snapshot::Snapshot;
use crate::texts::{BodyKey, Owner, TextDraft, TextStore, bodies_of, body_text_id, normalize, notes_text_id, offset_position};

/// What the caller learns after a set was accepted. `replayed` means the `id` was already in the
/// journal and the document was not touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    pub version: u64,
    pub replayed: bool,
}

/// Why a change-set id is retained: the actor that authored it and a digest of the original
/// request. An exact resend is acknowledged after a lock expired or a snapshot restored; a
/// different write reusing the id is refused instead of being reported as already applied.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedRecord {
    pub id: String,
    pub actor: String,
    pub request: u64,
}

/// A deterministic digest of the request a change set carries. The authoring base is part of the
/// identity: an insert at the same offset against a different version can name a different caret,
/// so the same id and actor at another base is a different write, not a resend. A journaled set
/// carries `authored`; a resend still carries the version its author wrote against, so both agree.
///
/// A restore's order is not part of the identity. An undo or redo is applied as a group, and the
/// room journals the restores in its own order; digesting them canonically keeps an exact resend
/// a resend after the first `run` has reordered the operations.
fn request_digest(set: &ChangeSet) -> u64 {
    let base = set.authored.unwrap_or(set.version);
    let ops: Vec<Vec<u8>> = if !set.ops.is_empty() && set.ops.iter().all(|op| op.is_restore()) {
        let mut ops: Vec<Vec<u8>> = set.ops.iter().map(|op| serde_json::to_vec(op).unwrap_or_default()).collect();
        ops.sort();
        ops
    } else {
        set.ops.iter().map(|op| serde_json::to_vec(op).unwrap_or_default()).collect()
    };
    let bytes = serde_json::to_vec(&(&set.origin, &set.history, base, &ops)).unwrap_or_default();
    // FNV-1a: stable across processes and restarts, unlike `DefaultHasher`.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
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
    applied: HashMap<String, AppliedRecord>,
    journal: Vec<ChangeSet>,
    /// The version each journal entry was accepted at, parallel to `journal`. The head alone is
    /// not enough to rebase a text offset: the transform needs the operations that arrived after
    /// the author's base, in room order.
    accepted: Vec<u64>,
    /// The replicated character sequence behind every offset-addressed text step, and one text per
    /// addressable body (a shape's own body, a table cell, a slide's notes). Seeded from the
    /// opened document at version 0 and advanced in the same order as the journal. The engine is
    /// the shared `craft_crdt::CrdtText`; this session only resolves the offset address.
    texts: TextStore,
    /// Each actor's own undo and redo stacks, built from the images of the objects its steps
    /// touched. Session-local: a restarted room replays the journal but starts with empty stacks.
    history: Histories,
    /// The suffix that makes each undo and redo set's id unique in this session.
    history_seq: u64,
    /// Group ids this room has dissolved. The document drops a dissolved group's node, so the id
    /// is not in the model any more; the tombstones are what let a joining replica refuse a stale
    /// placement naming it instead of guessing, the contract's `Tree::with_retired` rule
    /// (`craft-structure` `c87184c6`). The image carries them, because a compacted base has no
    /// `Ungroup` left in the journal to rebuild them from.
    retired: BTreeSet<GroupId>,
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
        // A chart part is a payload the room names by its own media id; a document built by a
        // path that did not assign one gets its ids here, from the document's own counter, so a
        // snapshot names the part instead of carrying its bytes. Doing it on both sides before
        // cloning the base keeps the room and its replicas on the same ids.
        if let Ok(state) = engine.doc_mut() {
            let document = Arc::make_mut(&mut state.doc);
            document.ensure_chart_part_media_ids();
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
        let texts = TextStore::seed_document(&base);
        Ok(Self {
            engine,
            version: base_version,
            base,
            base_version,
            applied: HashMap::new(),
            journal: Vec::new(),
            accepted: Vec::new(),
            texts,
            history: Histories::default(),
            history_seq: 0,
            retired: BTreeSet::new(),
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
        // Sorted so the image is deterministic; the map is only membership, not order.
        let mut applied: Vec<AppliedRecord> = self.applied.values().cloned().collect();
        applied.sort_by(|left, right| left.id.cmp(&right.id));
        // The ids of the payloads live in the live document; `base` may be a decoded Arc whose
        // media bytes were restored into the engine after `open`. The image names both the media
        // items and the kept chart parts the document addresses by id, sorted so it is
        // deterministic; the bytes stay in the room's store.
        let media: Vec<u32> = self.document().map(deckcraft_model::Presentation::embedded_payload_ids).unwrap_or_default();
        Snapshot {
            base: self.base.clone(),
            base_version: self.base_version,
            version: self.version,
            journal: self.journal.clone(),
            etag: self.commit.etag().map(str::to_string),
            applied,
            media,
            retired: self.retired.iter().map(|group| group.as_str().to_string()).collect(),
        }
    }

    /// Rebuild the room an image was taken from, without its media payloads. The journal is
    /// replayed onto the stored base, so the derived state — the replicated `Texts` sequence and
    /// the per-actor undo stacks — is rebuilt by the same path a live room follows, not trusted
    /// from bytes. The restored head must match the image's, or the image is refused rather than
    /// silently mis-based.
    pub fn restore(snapshot: Snapshot) -> Result<Self, Reject> {
        Self::restore_with_media(snapshot, Vec::new())
    }

    /// The same restore with the payloads a media store holds for the ids the image names. A
    /// payload is written into the model before the journal replays, because `MediaItem.data` is
    /// not in the model's JSON; an id the base document does not name yet (a journal step creates
    /// its media entry) is kept until the replay finishes and installed then. An id the store does
    /// not hold stays a placeholder and [`install_media`](Self::install_media) can fill it when the
    /// upload lands.
    pub fn restore_with_media(snapshot: Snapshot, media: impl IntoIterator<Item = (u32, Vec<u8>)>) -> Result<Self, Reject> {
        let applied = snapshot.applied.clone();
        let retired = snapshot.retired.clone();
        let mut session = Self::open(engine_from(&snapshot.base), snapshot.base_version, snapshot.etag)?;
        // A dissolved group's id is not in the base document: the image is the only carrier of the
        // tombstones, since the `Ungroup` that made them may have been folded into `base`. The
        // replay below re-adds any the journal still names, which is the same set.
        session.retired = retired.into_iter().map(GroupId::new).collect();
        let mut pending = Vec::new();
        for (id, bytes) in media {
            // Only an id the base document already names is filled before the replay; a picture
            // step in the journal creates its media entry as it lands, so its payload waits.
            if !session.install_media(id, bytes.clone()) {
                pending.push((id, bytes));
            }
        }
        for set in snapshot.journal {
            session.apply_remote(set)?;
        }
        for (id, bytes) in pending {
            session.install_media(id, bytes);
        }
        if session.version != snapshot.version {
            return Err(Reject::invalid(format!("the snapshot reaches version {} but the image says {}", session.version, snapshot.version)));
        }
        // A compacted set is no longer in the journal, so its record is restored from the image;
        // journal ids were re-added by the replay with the same record. The union keeps every
        // exact resend a replay and every different reuse of an id a refusal.
        for record in applied {
            session.applied.insert(record.id.clone(), record);
        }
        Ok(session)
    }

    /// Write one embedded payload into the model when the document names its id. The payload is
    /// not in the document's JSON, so a store fills it by id — at a restore, or when an upload
    /// lands after a restart. Returns whether the document named the id; an id it does not name is
    /// ignored, because an upload may arrive ahead of the change set that references it.
    pub fn install_media(&mut self, id: u32, bytes: Vec<u8>) -> bool {
        let Ok(state) = self.engine.doc_mut() else { return false };
        let document = Arc::make_mut(&mut state.doc);
        document.install_payload(id, bytes)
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
        self.texts = TextStore::seed_document(&self.base);
        Ok(())
    }

    /// Record the arrangement tombstones an accepted set leaves behind, and drop a tombstone the
    /// document has brought back. An `Ungroup` removes the group node from the model, so the id
    /// has to survive beside the document; an undo restores the whole slide image, group node
    /// included, so the id is live again and can be dissolved a second time later.
    fn note_arrangement(&mut self, set: &ChangeSet) {
        for op in &set.ops {
            if let Op::Arrange { change: Arrange::Ungroup { group } } = op {
                self.retired.insert(GroupId::new(group.shape.to_string()));
            }
        }
        // Only a restore can put a group node back: an edit cannot name a dissolved id, and the
        // group and ungroup commands mint from the document's own counter.
        if self.retired.is_empty() || !set.ops.iter().any(Op::is_restore) {
            return;
        }
        let Some(document) = self.document() else { return };
        let live: BTreeSet<GroupId> =
            self.retired.iter().filter(|group| !document.slides.iter().any(|slide| declares_group(&slide.shapes, group))).cloned().collect();
        self.retired = live;
    }

    /// The group ids this room has dissolved, sorted. A joining replica carries the same set
    /// through the snapshot; see [`Snapshot::retired`](crate::snapshot::Snapshot::retired).
    pub fn retired(&self) -> impl Iterator<Item = &GroupId> {
        self.retired.iter()
    }

    pub fn document(&self) -> Option<&Presentation> {
        self.engine.doc().ok().map(|state| state.doc.as_ref())
    }

    pub fn document_arc(&self) -> Option<Arc<Presentation>> {
        self.engine.doc().ok().map(|state| state.doc.clone())
    }

    /// Check the replicated store against the model: every shape body, table cell and notes text
    /// must materialise to exactly the characters the engine holds. This is the parity assertion
    /// the conformance tests use after concurrent edits and history moves.
    pub fn verify_texts(&self) -> Result<(), String> {
        let Some(document) = self.document() else { return Err("no presentation is open".to_string()) };
        for (key, text) in bodies_of(document) {
            let id = body_text_id(key);
            match self.texts.text(&id) {
                Some(stored) if stored == text => {}
                Some(stored) => return Err(format!("{id}: store {stored:?} != engine {text:?}")),
                None => return Err(format!("{id}: the store has no text")),
            }
        }
        for slide in &document.slides {
            let id = notes_text_id(slide.id.0);
            let text = slide.notes.text();
            match self.texts.text(&id) {
                Some(stored) if stored == text => {}
                Some(stored) => return Err(format!("{id}: store {stored:?} != engine {text:?}")),
                None => return Err(format!("{id}: the store has no notes")),
            }
        }
        Ok(())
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

    /// Whether `actor` has an edit this room can take back. The history is the room's, so a
    /// window in a room asks here instead of its own engine's stack, which the room's document
    /// replaces on every adopted set.
    pub fn can_undo(&self, actor: &str) -> bool {
        self.history.peek_undo(actor).is_ok()
    }

    /// Whether `actor` has a step this room can replay after an undo.
    pub fn can_redo(&self, actor: &str) -> bool {
        self.history.peek_redo(actor).is_ok()
    }

    pub fn already_applied(&self, id: &str) -> bool {
        self.applied.contains_key(id)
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
    pub fn submit(&mut self, gate: RoleGate, mut set: ChangeSet) -> Result<Applied, Reject> {
        gate.check_write()?;
        Self::reject_client_history(&set)?;
        // A client cannot claim another authoring base; the room knows the base it received.
        set.authored = None;
        self.apply(set)
    }

    /// A history move is generated locally by [`undo`](Self::undo)/[`redo`](Self::redo) from the
    /// before/after images the room captured; it is never a set a client may hand in. Accepting
    /// one would write restore images before checking a stack the caller never proved.
    fn reject_client_history(set: &ChangeSet) -> Result<(), Reject> {
        if set.origin != Origin::Edit || set.history.is_some() {
            return Err(Reject::forbidden("an undo or redo is a local history move, not a client submission"));
        }
        Ok(())
    }

    /// The replica path. No role gate: the backend refused a viewer's set before it entered the
    /// journal, and a replica applies what the authoritative room accepted.
    pub fn apply_remote(&mut self, set: ChangeSet) -> Result<Applied, Reject> {
        self.apply(set)
    }

    /// Whether `set.id` was already accepted, and whether this is the write it names. A different
    /// actor or a different request reusing an accepted id is refused: the id alone must not turn
    /// a write that never landed into `Accepted { replayed: true }`.
    fn check_replay(&self, set: &ChangeSet) -> Result<bool, Reject> {
        let Some(record) = self.applied.get(&set.id) else { return Ok(false) };
        if record.actor != set.actor || record.request != request_digest(set) {
            return Err(Reject::invalid("a change set id is already used for a different write"));
        }
        Ok(true)
    }

    /// The room's structured-command path (RFC-0020, the two-model session). A structural set must
    /// be covered by a live scope lock the authoring session already holds; a command-class set —
    /// text, run formatting, a table-cell offset, or an undo/redo restore — passes freely, because
    /// it takes the lock-free path and rebases instead of blocking. The lock table lives on the
    /// room, not the replica: [`apply_remote`](Self::apply_remote) never re-checks it.
    pub fn submit_locked(&mut self, gate: RoleGate, locks: &LockTable, mut set: ChangeSet, now: u64) -> Result<Applied, Reject> {
        gate.check_write()?;
        Self::reject_client_history(&set)?;
        // A resend of a set the room already accepted is acknowledged before the lock is checked:
        // the lock may have expired or the room restarted, but the edit did land and reapplying it
        // is a no-op. A new write still needs its lock.
        if self.check_replay(&set)? {
            return self.apply(set);
        }
        set.authored = None;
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
        if self.check_replay(&set)? {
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
        // The offset resolver runs against the base its author wrote at; a journaled set carries
        // that base separately because its `version` is rewritten to the accepting head below.
        let base = set.authored.unwrap_or(set.version);
        let accepted = self.version.saturating_add(1);
        let journal_version = self.version;
        let before = self.engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.clone();
        let mut set = set;
        // `run` resolves every offset against the author's base while the engine and the `Texts`
        // sequence advance at the head. It journals the authored operations, so replay resolves
        // them against the same base and reaches the same place around a tombstone.
        let touched = self.run(&mut set, base, accepted, &before)?;
        // The authored base travels with the set; `version` becomes the head it was accepted at so
        // a structural step passes the staleness check when the journal is replayed in order.
        set.authored = Some(base);
        set.version = journal_version;
        self.version = accepted;
        self.applied.insert(set.id.clone(), AppliedRecord { id: set.id.clone(), actor: set.actor.clone(), request: request_digest(&set) });
        // Tombstones are noted once the whole set has succeeded, so a refused set cannot leave a
        // dissolution behind. A restore may bring a group back (undo of an ungroup replays the
        // slide image), and then the id is live again and its tombstone is dropped.
        self.note_arrangement(&set);
        // Only a user edit enters the actor's history; an undo or a redo moves it. A replica that
        // never saw the edit the move names applies the restores but has no stack to move.
        let step = if set.origin == Origin::Edit { Some(capture_step(&set.id, &set.actor, &touched, &before, self.document())) } else { None };
        let origin = set.origin;
        let actor = set.actor.clone();
        let history = set.history.clone();
        // The redo invalidation below runs against the document the accepted set produced: a
        // redo whose prerequisite is still present is kept even when a discarded branch also
        // supplied it.
        let document = self.engine.doc().map_err(|e| Reject::invalid(e.to_string()))?.doc.as_ref();
        self.journal.push(set);
        self.accepted.push(accepted);
        // A history move advances the sequence in both the room that made it and a room that
        // replays it, so a later undo gets an id no replayed set already used.
        if history.is_some() {
            self.history_seq = self.history_seq.saturating_add(1);
        }
        if let Some(step) = step {
            self.history.record(step, document);
        } else if let Some(history) = history {
            let undo = origin == Origin::Undo;
            if history.undo == undo
                && let Ok(top) = if undo { self.history.peek_undo(&actor) } else { self.history.peek_redo(&actor) }
                && top.id == history.step
            {
                if undo {
                    self.history.commit_undo(&actor, document);
                } else {
                    self.history.commit_redo(&actor, document);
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
        let authored = order_restores(set.ops.clone());
        let mut journaled: Vec<Op> = Vec::with_capacity(authored.len());
        let mut touched: Vec<Touch> = Vec::new();
        let mut drafts: HashMap<BodyKey, TextDraft> = HashMap::new();
        let mut created: HashSet<BodyKey> = HashSet::new();
        // Bodies this set replaced itself. A later offset in the same set addresses that new body,
        // not the peer body `replaced_after` would reject it against.
        let mut replaced: HashSet<BodyKey> = HashSet::new();
        // Slide and shape restores from one step go back as groups: every affected entry is
        // detached first, then inserted in ascending index order. Restoring one at a time shifts
        // the indices the next entry names, and a custom show's positions need their own order
        // that the deck index cannot express.
        let mut slides: Vec<Op> = Vec::new();
        let mut shapes: Vec<Op> = Vec::new();
        let mut tail: Vec<Op> = Vec::new();
        for op in authored {
            match op {
                Op::SlideRestore { .. } => slides.push(op),
                Op::ShapeRestore { .. } => shapes.push(op),
                other => tail.push(other),
            }
        }
        let mut group = slides.clone();
        group.extend(shapes.iter().cloned());
        if !group.is_empty() {
            // The per-operation path validates each restore in `run_op`; the grouped path must
            // apply the same bound before a hostile snapshot can write an oversized value.
            for op in &group {
                check_restore(op)?;
            }
            if let Err(reject) = self.run_restores(&slides, &shapes) {
                return self.fail(reject, &group[0], before, before_texts);
            }
            for op in &group {
                self.seed_restored_texts(op, accepted);
                for key in self.register_new_bodies(accepted) {
                    created.insert(key);
                    drafts.remove(&key);
                }
                journaled.push(op.clone());
                self.touch_structural(op, before, &mut touched);
            }
        }
        for op in &tail {
            let outcome = match op.text_body_key() {
                Some((shape, cell)) => {
                    let key = (shape, cell);
                    let text_id = body_text_id(key);
                    match self.ensure_text_target(shape, cell, op.offsets().is_some(), key, base, replaced.contains(&key)) {
                        Ok(()) => {
                            if let std::collections::hash_map::Entry::Vacant(entry) = drafts.entry(key) {
                                let visible = if created.contains(&key) {
                                    self.texts.visible_at(&text_id, accepted)
                                } else {
                                    self.texts.visible_at(&text_id, base)
                                };
                                entry.insert(TextDraft::from_visible(visible));
                            }
                            match drafts.get_mut(&key) {
                                Some(draft) => self.apply_text(op, draft, accepted).map(|_effective| {
                                    if op_replaces_body(op, key) {
                                        replaced.insert(key);
                                    }
                                    // Journal the authored operation, not the head-relative spread:
                                    // replay resolves it against the authored base and reaches the
                                    // same characters around a tombstone.
                                    journaled.push(op.clone());
                                    touched.push(Touch::Body { shape, cell });
                                }),
                                None => Err(Reject::invalid("the text body is unknown")),
                            }
                        }
                        Err(reject) => Err(reject),
                    }
                }
                None => {
                    // A SmartArt step regenerates the diagram's child bodies: capture the bodies
                    // they replace before the engine writes so the sequences can be re-seeded at
                    // the accepting version (a reused deterministic child id gets new content).
                    let pre_smart_bodies =
                        if matches!(op, Op::SmartArt { .. }) { self.document().map(bodies_of).unwrap_or_default() } else { Vec::new() };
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
                        // A structural table step re-seeds the cell sequences at the accepted
                        // version. A text step later in the same set addresses the new grid, so
                        // its draft starts from the re-seeded visible sequence rather than the
                        // pre-step one.
                        if let Op::TableStructure { shape, .. } = op {
                            for key in self.table_cell_keys(*shape) {
                                created.insert(key);
                                replaced.insert(key);
                                drafts.remove(&key);
                            }
                        }
                        // A SmartArt step replaces its regenerated children's bodies: a body that
                        // changed is re-seeded and becomes a replacement for later offsets in the
                        // same set; a body that vanished is tombstoned.
                        if let Op::SmartArt { .. } = op {
                            for key in self.reseed_smartart_texts(&pre_smart_bodies, accepted) {
                                created.insert(key);
                                replaced.insert(key);
                                drafts.remove(&key);
                            }
                        }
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
    fn fail(&mut self, mut reject: Reject, op: &Op, before: &Arc<Presentation>, before_texts: TextStore) -> Result<Vec<Touch>, Reject> {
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

    /// The target must still exist. An offset authored before a whole-body replace or a structural
    /// restore is `Stale`; a removed target is left for `fail` (`Dead` with the typed copy), so a
    /// deleted shape still returns the text its author typed even after a compaction.
    fn ensure_text_target(
        &self,
        shape: ShapeKey,
        cell: Option<CellKey>,
        offset_addressed: bool,
        key: BodyKey,
        base: u64,
        replaced_in_set: bool,
    ) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.body(index, id, cell)?;
        // An offset authored against a version the room has not reached cannot be resolved: the
        // head is the newest coordinate space that exists.
        if offset_addressed && !replaced_in_set && base > self.version {
            return Err(Reject::stale(format!("the step was authored at version {base} but the head is {}", self.version), self.version));
        }
        // Compaction drops the journal an offset's base needs. A set still in flight from before
        // the compaction point would be resolved against the reseeded body instead of the text its
        // author saw, so it is refused with the current head and the author resyncs.
        if offset_addressed && !replaced_in_set && base < self.base_version {
            return Err(Reject::stale(
                format!("the offset step was authored at version {base} but the room compacted at {}", self.base_version),
                self.version,
            ));
        }
        // An offset authored before a peer's replacement is stale, unless this same set replaced
        // the body first — then the offset addresses the set's own new text.
        if offset_addressed && !replaced_in_set && self.replaced_after(key, base) {
            return Err(Reject::stale("the text body was replaced after this edit began; resync first", self.version));
        }
        Ok(())
    }

    /// Whether a whole-body replacement or a structural restore of `key` reached the journal after
    /// the author's `base`. A restored shape or slide re-seeds its bodies with new ids, so every
    /// older offset is meaningless; the author resyncs instead of anchoring to the stale sequence.
    fn replaced_after(&self, key: BodyKey, base: u64) -> bool {
        let document = self.document();
        self.journal.iter().zip(&self.accepted).any(|(set, accepted)| {
            *accepted > base
                && set.ops.iter().any(|op| match op {
                    // A SmartArt step regenerates the diagram's children: any child body of that
                    // diagram (or the group itself, or a converted source shape) is replaced.
                    Op::SmartArt { shape, .. } if key.0.slide == shape.slide => {
                        key.0.shape == shape.shape || document.is_some_and(|doc| diagram_holds(doc, shape.slide, shape.shape, key.0.shape))
                    }
                    other => op_replaces_body(other, key),
                })
        })
    }

    /// Seed a text for every body, cell and notes page a structural step just created, so an
    /// offset step in the same set can address it.
    fn register_new_bodies(&mut self, accepted: u64) -> Vec<BodyKey> {
        let (found, notes) = match self.document() {
            Some(document) => (bodies_of(document), document.slides.iter().map(|slide| (slide.id.0, slide.notes.text())).collect::<Vec<_>>()),
            None => return Vec::new(),
        };
        let mut created = Vec::new();
        for (key, text) in found {
            let id = body_text_id(key);
            if !self.texts.contains(&id) {
                let shape = key.0;
                self.texts.seed_body(id, &text, accepted, Owner::Shape { slide: shape.slide, shape: shape.shape });
                created.push(key);
            }
        }
        for (slide, text) in notes {
            let id = notes_text_id(slide);
            if !self.texts.contains(&id) {
                self.texts.seed_body(id, &text, accepted, Owner::Notes { slide });
            }
        }
        created
    }

    fn apply_text(&mut self, op: &Op, draft: &mut TextDraft, accepted: u64) -> Result<Vec<Op>, Reject> {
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
        draft: &mut TextDraft,
        accepted: u64,
    ) -> Result<u32, Reject> {
        let key = (shape, cell);
        let text_id = body_text_id(key);
        if !self.texts.contains(&text_id) {
            return Err(Reject::invalid("the text body is unknown"));
        }
        let count = normalize(text).chars().count();
        let ids = self.texts.alloc(count);
        let right = draft.insert(at, &ids);
        let offset = self.texts.visible_offset_before(&text_id, right);
        self.select_range(shape, cell, offset, offset)?;
        self.call("text.insert", json!({"text": text}))?;
        self.texts.insert_before(&text_id, right, &ids, text, accepted);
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
        draft: &mut TextDraft,
        accepted: u64,
    ) -> Result<Vec<Op>, Reject> {
        if to <= from {
            return Err(Reject::invalid("the deleted text was already changed"));
        }
        let key = (shape, cell);
        let text_id = body_text_id(key);
        let ids = draft.span(from, to);
        let runs = self.texts.visible_runs(&text_id, &ids);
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
        self.texts.tombstone(&text_id, &ids, accepted);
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
        draft: &TextDraft,
    ) -> Result<Vec<Op>, Reject> {
        if to <= from {
            return Err(Reject::invalid("the formatted text was already changed"));
        }
        if format.is_empty() {
            return Err(Reject::invalid("the formatting step names no property"));
        }
        let key = (shape, cell);
        let text_id = body_text_id(key);
        let ids = draft.span(from, to);
        let runs = self.texts.visible_runs(&text_id, &ids);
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
        draft: &mut TextDraft,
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
        let stored = self.body(index, id, cell)?.text();
        let text_id = body_text_id((shape, cell));
        let owner = Owner::Shape { slide: shape.slide, shape: shape.shape };
        let ids = self.texts.replace(&text_id, &stored, accepted, owner);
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
            Op::PictureInsert { slide, media, name, content_type, descr, rect, crop } => {
                let index = self.slide_index(*slide)?;
                self.select_slide(index)?;
                let descr = if descr.is_empty() { name.as_str() } else { descr.as_str() };
                self.call(
                    "insert.pictureExact",
                    json!({
                        "media": media.0,
                        "name": name,
                        "contentType": content_type,
                        "descr": descr,
                        "rect": rect,
                        "crop": crop,
                    }),
                )
            }
            Op::ShapeDelete { shape } => {
                let (index, id) = self.shape(*shape)?;
                self.select_slide(index)?;
                self.call("edit.delete", json!({"ids": [id.0]}))
            }
            // Grouping and z-order run the engine's own `arrange.*` commands, so the group frame,
            // the topmost-member slot, refit and the child coordinate space are derived on each
            // replica from the same document. The selection is set to the addressed shapes because
            // `arrange.group`/`arrange.ungroup` read their members from it.
            Op::Arrange { change } => self.apply_arrange(change),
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
                self.call("slide.notes", json!({"index": index, "text": text}))?;
                // Read back what the engine kept: `slide.notes` preserves untouched formatting, so
                // the replicated notes text follows the body, not the typed bytes.
                let stored = self.document().and_then(|document| document.slides.get(index)).map(|slide| slide.notes.text()).unwrap_or_default();
                self.texts.replace(&notes_text_id(slide.0), &stored, accepted, Owner::Notes { slide: slide.0 });
                Ok(())
            }
            // A playback step replaces the whole field with the exact model value. The engine's
            // `slide.playback` writes it as it stands (unlike `transition.*`/`animation.set`, which
            // rebuild the value and drop raw XML, preset ids, triggers, text build and sound) and
            // refuses an unknown sound/shape/trigger or an oversized list before touching the model.
            Op::Transition { slide, transition } => {
                let index = self.slide_index(*slide)?;
                self.select_slide(index)?;
                let value = serde_json::to_value(transition).map_err(|e| Reject::invalid(format!("transition: {e}")))?;
                self.call("slide.playback", json!({"index": index, "transition": value}))
            }
            Op::Animations { slide, animations } => {
                let index = self.slide_index(*slide)?;
                self.select_slide(index)?;
                let value = serde_json::to_value(animations).map_err(|e| Reject::invalid(format!("animations: {e}")))?;
                self.call("slide.playback", json!({"index": index, "animations": value}))
            }
            // A per-index animation edit shifts the list, so it is a structural step under the
            // slide's own lock; the engine's exact command validates shape/trigger/sound, the
            // index and the cap before touching the model.
            Op::AnimationEdit { slide, edit } => self.apply_animation_edit(*slide, edit),
            // Transitions › Apply To All is one presentation-scoped command-class set of final
            // per-slide transitions; each slide writes through the exact playback setter, so raw
            // XML, sound and advance flags survive and a deleted slide is `Dead`.
            Op::TransitionApply { slides } => self.apply_transition_apply(slides),
            // A structural table step runs the engine's table command under the table lock, so
            // merge normalisation, column templates and draw/erase geometry stay in the engine on
            // every replica, then re-seeds the cell text sequences at the new grid.
            Op::TableStructure { shape, change } => self.apply_table_structure(*shape, change, accepted),
            // A property step carries exact final values and writes them through the engine's own
            // table commands; it is a command-class step on the table's shape scope, so no lock.
            Op::TableProperty { shape, change } => self.apply_table_property(*shape, change),
            // Chart data and options are exact whole values through the engine's shared write:
            // series formatting stays by position, `raw` is cleared, and kept package parts are
            // never part of the payload (they live in the room's media-by-id store).
            Op::ChartData { shape, data } => self.apply_chart_data(*shape, data),
            Op::ChartOptions { shape, options } => self.apply_chart_options(*shape, options),
            // A chart type change is a structural step under the chart's shape lock: the engine's
            // exact setter resets the options the new type cannot carry and clears `raw`, so both
            // replicas derive the same chart.
            Op::ChartType { shape, kind } => self.apply_chart_type(*shape, *kind),
            // A SmartArt change is structural under the diagram group's shape lock: the engine's
            // exact command validates and writes it in one edit, regenerating child shapes with
            // deterministically minted ids and converting shapes with ids derived from the source.
            Op::SmartArt { shape, change } => self.apply_smartart(*shape, change),
            // A restore is the exact value an undo or redo puts back; it is applied to the model
            // through the engine's own edit path so group refit and connector routing still run,
            // and the whole set is rolled back if a later operation fails.
            // A slide or shape restore is applied as a group in `run` (all removals, then all
            // inserts in ascending index order); only a body restore reaches this per-op path.
            Op::SlideRestore { .. } | Op::ShapeRestore { .. } => Err(Reject::invalid("a slide or shape restore is applied as a group")),
            Op::BodyRestore { shape, cell, body } => {
                self.restore_body(*shape, *cell, body.as_deref())?;
                let text_id = body_text_id((*shape, *cell));
                let owner = Owner::Shape { slide: shape.slide, shape: shape.shape };
                match body.as_deref() {
                    Some(body) => {
                        self.texts.seed_body(text_id, &body.text(), accepted, owner);
                    }
                    None => self.texts.clear(&text_id, accepted),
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
        let (p0, c0) = offset_position(&body, from);
        let (p1, c1) = offset_position(&body, to);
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
            authored: None,
        };
        self.apply(set)
    }

    /// Apply one step's slide and shape restores as groups. Every affected entry is detached
    /// first; present values are then inserted in ascending index order, and each container's
    /// memberships are rebuilt in position order. A one-at-a-time restore shifts the indices the
    /// next entry names; a custom show's positions are independent of the deck order.
    fn run_restores(&mut self, slides: &[Op], shapes: &[Op]) -> Result<(), Reject> {
        if !slides.is_empty() {
            self.restore_slide_group(slides)?;
        }
        if !shapes.is_empty() {
            self.restore_shape_group(shapes)?;
        }
        Ok(())
    }

    /// Put a slide back at `index`, or remove it when `value` is `None`, as one ordered group.
    fn restore_slide_group(&mut self, ops: &[Op]) -> Result<(), Reject> {
        struct Restore<'a> {
            id: u32,
            index: usize,
            value: Option<&'a deckcraft_model::Slide>,
            sections: &'a [(usize, String, usize)],
            custom_shows: &'a [(usize, String, usize)],
        }
        let mut restores = Vec::new();
        for op in ops {
            if let Op::SlideRestore { id, index, value, sections, custom_shows } = op {
                restores.push(Restore { id: *id, index: *index, value: value.as_deref(), sections, custom_shows });
            }
        }
        // A reference captured with the slide is only restorable while its container still exists
        // at the same index and under the same name. A removed or shifted container is a crossing
        // edit: refuse instead of silently returning the slide somewhere else.
        if restores.iter().any(|restore| restore.value.is_some()) {
            let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
            for restore in &restores {
                if restore.value.is_none() {
                    continue;
                }
                for (container, name, _) in restore.sections {
                    match document.sections.get(*container) {
                        Some(section) if section.name == *name => {}
                        _ => {
                            return Err(Reject::undo_conflict(format!(
                                "the section {name:?} was removed after this step; the slide cannot return to it"
                            )));
                        }
                    }
                }
                for (container, name, _) in restore.custom_shows {
                    match document.custom_shows.get(*container) {
                        Some(show) if show.name == *name => {}
                        _ => {
                            return Err(Reject::undo_conflict(format!(
                                "the custom show {name:?} was removed after this step; the slide cannot return to it"
                            )));
                        }
                    }
                }
            }
        }
        let selected = restores.iter().filter(|restore| restore.value.is_some()).map(|restore| restore.index).max();
        let removed_at = restores.first().map(|restore| restore.index).unwrap_or(0);
        self.engine
            .edit(|document, selection| {
                let ids: HashSet<u32> = restores.iter().map(|restore| restore.id).collect();
                document.slides.retain(|slide| !ids.contains(&slide.id.0));
                for section in &mut document.sections {
                    section.slides.retain(|held| !ids.contains(&held.0));
                }
                for show in &mut document.custom_shows {
                    show.slides.retain(|held| !ids.contains(&held.0));
                }
                let mut inserts: Vec<&Restore> = restores.iter().filter(|restore| restore.value.is_some()).collect();
                inserts.sort_by_key(|restore| restore.index);
                for restore in &inserts {
                    if let Some(value) = restore.value {
                        let at = restore.index.min(document.slides.len());
                        document.slides.insert(at, Arc::new(value.clone()));
                    }
                }
                // Put every captured membership back in position order. Removing all affected ids
                // first means a repeated reference in a show is restored, not just the first.
                let mut sections: std::collections::BTreeMap<usize, Vec<(usize, u32)>> = std::collections::BTreeMap::new();
                let mut shows: std::collections::BTreeMap<usize, Vec<(usize, u32)>> = std::collections::BTreeMap::new();
                for restore in &inserts {
                    for (container, _, position) in restore.sections {
                        sections.entry(*container).or_default().push((*position, restore.id));
                    }
                    for (container, _, position) in restore.custom_shows {
                        shows.entry(*container).or_default().push((*position, restore.id));
                    }
                }
                for (container, mut entries) in sections {
                    if let Some(section) = document.sections.get_mut(container) {
                        entries.sort_by_key(|(position, _)| *position);
                        for (position, id) in entries {
                            let at = position.min(section.slides.len());
                            section.slides.insert(at, SlideId(id));
                        }
                    }
                }
                for (container, mut entries) in shows {
                    if let Some(show) = document.custom_shows.get_mut(container) {
                        entries.sort_by_key(|(position, _)| *position);
                        for (position, id) in entries {
                            let at = position.min(show.slides.len());
                            show.slides.insert(at, SlideId(id));
                        }
                    }
                }
                let at = selected
                    .map(|index| index.min(document.slides.len().saturating_sub(1)))
                    .unwrap_or_else(|| removed_at.min(document.slides.len().saturating_sub(1)));
                selection.target = Target::Slides;
                selection.slide = at;
                selection.slides = document.slides.get(at).map(|slide| vec![slide.id]).unwrap_or_default();
                selection.shapes.clear();
                selection.cells = None;
                selection.text = None;
                Ok(())
            })
            .map_err(|error| Reject::invalid(format!("slide restore: {error}")))?;
        // Route connectors once per restored slide: the group edit leaves one selection.
        let ids: Vec<u32> = restores.iter().filter(|restore| restore.value.is_some()).map(|restore| restore.id).collect();
        for id in ids {
            self.route_slide(id)?;
        }
        Ok(())
    }

    /// Put one top-level shape back, or remove it, as one ordered group per slide.
    ///
    /// A saved index is only a slot between two neighbours, and a peer may have deleted or moved
    /// them before the undo lands. Present values are therefore inserted in ascending index order,
    /// anchored on a surviving successor (or, failing that, a predecessor already in place). A
    /// hint that names another shape of this same group is already satisfied at that point, so the
    /// whole returning run lands in its original order; an entry whose hints are both omitted
    /// falls back to its saved index, which the ascending pass has kept meaningful. When both
    /// captured neighbours are gone and neither is restored by this same group, the slot no longer
    /// identifies itself and the undo is refused instead of placing the shape beside the wrong one.
    fn restore_shape_group(&mut self, ops: &[Op]) -> Result<(), Reject> {
        struct Restore<'a> {
            shape: u32,
            index: usize,
            value: Option<&'a deckcraft_model::Shape>,
            before: Option<u32>,
            after: Option<u32>,
        }
        let mut by_slide: std::collections::BTreeMap<u32, Vec<Restore<'_>>> = std::collections::BTreeMap::new();
        for op in ops {
            if let Op::ShapeRestore { slide, shape, index, value, before, after } = op {
                by_slide.entry(slide.0).or_default().push(Restore {
                    shape: *shape,
                    index: *index,
                    value: value.as_deref(),
                    before: *before,
                    after: *after,
                });
            }
        }
        for (slide, mut restores) in by_slide {
            restores.sort_by_key(|restore| restore.index);
            let ids: HashSet<u32> = restores.iter().map(|restore| restore.shape).collect();
            let returning: HashSet<u32> = restores.iter().filter(|restore| restore.value.is_some()).map(|restore| restore.shape).collect();
            let removed: HashSet<u32> = restores.iter().filter(|restore| restore.value.is_none()).map(|restore| restore.shape).collect();
            let ambiguous = self.document().is_some_and(|document| {
                let present: HashSet<u32> = document
                    .slides
                    .iter()
                    .find(|page| page.id.0 == slide)
                    .map(|page| page.shapes.iter().map(|shape| shape.id.0).filter(|id| !removed.contains(id)).collect())
                    .unwrap_or_default();
                let survives = |id: u32| present.contains(&id) || returning.contains(&id);
                restores.iter().any(|restore| {
                    if restore.value.is_none() {
                        return false;
                    }
                    let (Some(before), Some(after)) = (restore.before, restore.after) else { return false };
                    !survives(before) && !survives(after)
                })
            });
            if ambiguous {
                return Err(Reject::undo_conflict("the saved position no longer identifies the same slot"));
            }
            self.engine
                .edit(|document, selection| {
                    let slide_index = document
                        .slides
                        .iter()
                        .position(|candidate| candidate.id.0 == slide)
                        .ok_or_else(|| EngineError::Other("the slide is gone".into()))?;
                    let slide_id = document.slides[slide_index].id;
                    {
                        let page = Arc::make_mut(&mut document.slides[slide_index]);
                        page.shapes.retain(|candidate| !ids.contains(&candidate.id.0));
                    }
                    // Ascending order restores an earlier slot before a later one, so a hint that
                    // names a predecessor from this same group is already in place; an entry with
                    // no hint keeps the saved index meaningful as the earlier shapes return.
                    for restore in &restores {
                        let Some(value) = restore.value else { continue };
                        let page = Arc::make_mut(&mut document.slides[slide_index]);
                        if !page.shapes.iter().any(|candidate| candidate.id.0 == restore.shape)
                            && find_shape(&page.shapes, ShapeId(restore.shape)).is_some()
                        {
                            return Err(EngineError::Other("the shape is nested in a group".into()));
                        }
                        let after = restore.after.and_then(|id| page.shapes.iter().position(|shape| shape.id.0 == id));
                        let before = restore.before.and_then(|id| page.shapes.iter().position(|shape| shape.id.0 == id)).map(|index| index + 1);
                        let at = after.or(before).unwrap_or(restore.index).min(page.shapes.len());
                        page.shapes.insert(at, value.clone());
                    }
                    selection.target = Target::Slides;
                    selection.slide = slide_index;
                    selection.slides = vec![slide_id];
                    selection.shapes.clear();
                    selection.cells = None;
                    selection.text = None;
                    Ok(())
                })
                .map_err(|error| Reject::invalid(format!("shape restore: {error}")))?;
            self.route_slide(slide)?;
        }
        Ok(())
    }

    /// Put a restored slide's selection back so the engine routes its connectors, deterministically
    /// on every replica.
    fn route_slide(&mut self, slide: u32) -> Result<(), Reject> {
        self.engine
            .edit(|document, selection| {
                let index = document.slides.iter().position(|candidate| candidate.id.0 == slide).unwrap_or(0);
                selection.target = Target::Slides;
                selection.slide = index;
                selection.slides = document.slides.get(index).map(|slide| vec![slide.id]).unwrap_or_default();
                selection.shapes.clear();
                selection.cells = None;
                selection.text = None;
                Ok(())
            })
            .map_err(|error| Reject::invalid(format!("restore route: {error}")))
    }

    /// Seed the text sequence of every body a slide or shape restore put back, or tombstone the
    /// bodies of a removed one, at the version the restore was accepted at.
    fn seed_restored_texts(&mut self, op: &Op, accepted: u64) {
        match op {
            Op::SlideRestore { id, value, .. } => match value {
                Some(slide) => {
                    seed_shape_texts(&mut self.texts, *id, &slide.shapes, accepted);
                    self.texts.seed_body(notes_text_id(*id), &slide.notes.text(), accepted, Owner::Notes { slide: *id });
                }
                None => self.drop_slide_texts(*id, accepted),
            },
            Op::ShapeRestore { slide, shape, value, .. } => match value {
                Some(shape) => seed_shape_texts(&mut self.texts, slide.0, std::slice::from_ref(shape.as_ref()), accepted),
                None => self.drop_shape_texts(slide.0, *shape, accepted),
            },
            _ => {}
        }
    }

    /// Put a whole text body back, with every run, its formatting and the paragraph properties.
    /// `None` restores a shape whose text body did not exist; a table cell always has one.
    fn restore_body(&mut self, shape: ShapeKey, cell: Option<CellKey>, body: Option<&TextBody>) -> Result<(), Reject> {
        self.engine
            .edit(|document, selection| {
                let slide_index = document
                    .slides
                    .iter()
                    .position(|candidate| candidate.id.0 == shape.slide)
                    .ok_or_else(|| EngineError::Other("the slide is gone".into()))?;
                let slide_id = document.slides[slide_index].id;
                {
                    let page = Arc::make_mut(&mut document.slides[slide_index]);
                    let target =
                        find_shape_mut(&mut page.shapes, ShapeId(shape.shape)).ok_or_else(|| EngineError::Other("the shape is gone".into()))?;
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
                }
                // Route connectors against the restored body's own slide, not the replica's
                // current selection, so every replica reroutes the same tree.
                selection.target = Target::Slides;
                selection.slide = slide_index;
                selection.slides = vec![slide_id];
                selection.shapes.clear();
                selection.cells = None;
                selection.text = None;
                Ok(())
            })
            .map_err(|error| Reject::invalid(format!("body restore: {error}")))
    }

    /// Tombstone the text sequence of every body on a slide a restore removed. The characters stay
    /// visible to a base version that predates the restore, so a concurrent offset step is judged
    /// against what its author saw instead of silently landing on a new sequence.
    fn drop_slide_texts(&mut self, slide: u32, accepted: u64) {
        for id in self.texts.ids_on_slide(slide) {
            self.texts.clear(&id, accepted);
        }
    }

    fn drop_shape_texts(&mut self, slide: u32, shape: u32, accepted: u64) {
        for id in self.texts.ids_on_shape(slide, shape) {
            self.texts.clear(&id, accepted);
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
            Op::ShapeInsert { slide, .. } | Op::PictureInsert { slide, .. } => {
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
            // A group, an ungroup and a reorder rewrite the slide's shape tree (the group itself,
            // its children and their paint order), so the whole slide is the imaged object. An
            // undo of such a step is a slide restore; a peer edit on the same slide afterwards
            // makes it a crossing edit instead of being overwritten.
            Op::Arrange { change } => {
                if let Some(slide) = change.slide() {
                    touched.push(Touch::Slide(slide.0));
                }
            }
            Op::ShapeGeometry { shape, .. }
            | Op::ShapeFill { shape, .. }
            | Op::ShapeRotation { shape, .. }
            | Op::ShapeOutline { shape, .. }
            | Op::ShapeEffects { shape, .. }
            | Op::TableStructure { shape, .. }
            | Op::TableProperty { shape, .. }
            | Op::ChartData { shape, .. }
            | Op::ChartOptions { shape, .. }
            | Op::ChartType { shape, .. } => {
                touched.push(Touch::Shape { slide: shape.slide, shape: shape.shape });
            }
            // A SmartArt edit touches the diagram group; a conversion replaces it in place with a
            // shape of a new deterministic id, so both the old and the new shape are imaged and an
            // undo puts one back while taking the other away.
            Op::SmartArt { shape, change } => {
                touched.push(Touch::Shape { slide: shape.slide, shape: shape.shape });
                if matches!(change, SmartArtChange::FromText { .. } | SmartArtChange::ToText) {
                    let old_at = before
                        .slides
                        .iter()
                        .find(|page| page.id.0 == shape.slide)
                        .and_then(|page| page.shapes.iter().position(|candidate| candidate.id.0 == shape.shape));
                    if let (Some(at), Some(page)) = (old_at, after.slides.iter().find(|page| page.id.0 == shape.slide))
                        && let Some(replacement) = page.shapes.get(at)
                        && replacement.id.0 != shape.shape
                    {
                        touched.push(Touch::Shape { slide: shape.slide, shape: replacement.id.0 });
                    }
                }
            }
            Op::SlideSize { .. } => touched.push(Touch::Size),
            Op::Notes { slide, .. } | Op::Transition { slide, .. } | Op::Animations { slide, .. } | Op::AnimationEdit { slide, .. } => {
                touched.push(Touch::Slide(slide.0));
            }
            Op::TransitionApply { slides } => {
                for slot in slides {
                    touched.push(Touch::Slide(slot.slide.0));
                }
            }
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

    /// Apply one structural table edit through the engine's own `table.*` commands and re-seed
    /// the table's cell text sequences at the accepting version. The caller holds the table lock
    /// (`shape:<slide>.<shape>`); validation keeps out-of-range indices, an impossible column
    /// neighbour, a bad merge/split or a non-finite line out before the model moves.
    fn apply_animation_edit(&mut self, slide: SlideKey, edit: &AnimationEdit) -> Result<(), Reject> {
        let index = self.slide_index(slide)?;
        self.select_slide(index)?;
        let value = serde_json::to_value(edit).map_err(|e| Reject::invalid(format!("animation edit: {e}")))?;
        self.call("animation.exact", json!({"index": index, "edit": value}))
    }

    fn apply_transition_apply(&mut self, slides: &[SlideTransition]) -> Result<(), Reject> {
        if slides.is_empty() {
            return Err(Reject::invalid("the apply-all step names no slide"));
        }
        for slot in slides {
            let index = self.slide_index(slot.slide)?;
            self.select_slide(index)?;
            let value = serde_json::to_value(&slot.transition).map_err(|e| Reject::invalid(format!("transition: {e}")))?;
            self.call("slide.playback", json!({"index": index, "transition": value}))?;
        }
        Ok(())
    }

    fn apply_table_structure(&mut self, shape: ShapeKey, change: &TableStructure, accepted: u64) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        let (rows, cols) = self.table_dims(shape)?;
        self.select_slide(index)?;
        match change {
            TableStructure::InsertRow { at } => {
                if *at as usize > rows {
                    return Err(Reject::invalid(format!("row {at} is past the table's {rows} rows")));
                }
                self.call("table.insertRowAbove", json!({"id": id.0, "row": at}))?;
            }
            TableStructure::DeleteRow { at } => {
                self.call("table.deleteRow", json!({"id": id.0, "row": at}))?;
            }
            TableStructure::InsertColumn { at, from_right, keep_width } => {
                if *at as usize > cols {
                    return Err(Reject::invalid(format!("column {at} is past the table's {cols} columns")));
                }
                if *from_right {
                    if *at as usize >= cols {
                        return Err(Reject::invalid("there is no column on the right to copy for that insertion"));
                    }
                    self.call("table.insertColumnLeft", json!({"id": id.0, "col": at, "keepWidth": *keep_width}))?;
                } else {
                    if *at == 0 {
                        return Err(Reject::invalid("there is no column on the left to copy for that insertion"));
                    }
                    self.call("table.insertColumnRight", json!({"id": id.0, "col": *at - 1, "keepWidth": *keep_width}))?;
                }
            }
            TableStructure::DeleteColumn { at } => {
                self.call("table.deleteColumn", json!({"id": id.0, "col": at}))?;
            }
            TableStructure::Merge { from, to } => {
                self.call("table.merge", json!({"id": id.0, "from": [from.row, from.col], "to": [to.row, to.col]}))?;
            }
            TableStructure::Split { cell } => {
                self.call("table.split", json!({"id": id.0, "cell": [cell.row, cell.col]}))?;
            }
            TableStructure::DrawLine { from, to } => {
                if ![from[0], from[1], to[0], to[1]].iter().all(|v| v.is_finite()) {
                    return Err(Reject::invalid("the table draw line must be finite"));
                }
                let (x, y) = self.table_origin(shape)?;
                self.call("table.drawLine", json!({"id": id.0, "from": [x + from[0], y + from[1]], "to": [x + to[0], y + to[1]]}))?;
            }
            TableStructure::EraseLine { at, tol } => {
                if !at[0].is_finite() || !at[1].is_finite() || !tol.is_finite() {
                    return Err(Reject::invalid("the table erase line must be finite"));
                }
                let (x, y) = self.table_origin(shape)?;
                let tol = tol.clamp(0.5, 50.0);
                self.call("table.eraseLine", json!({"id": id.0, "at": [x + at[0], y + at[1]], "tol": tol}))?;
            }
        }
        self.reseed_table_texts(shape, accepted)
    }

    /// Apply one exact table property step. Payload values are final model values; validation
    /// keeps a non-finite size, an empty target list or a cell without a named field out before
    /// the engine runs, and the engine command refuses a cell outside the table without moving
    /// the version.
    fn apply_table_property(&mut self, shape: ShapeKey, change: &TableProperty) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.table_dims(shape)?;
        self.select_slide(index)?;
        match change {
            TableProperty::Style { style } => self.call("table.style", json!({"id": id.0, "style": style})),
            TableProperty::Options { options } => self.call(
                "table.options",
                json!({
                    "id": id.0,
                    "headerRow": options.first_row,
                    "totalRow": options.last_row,
                    "bandedRows": options.band_row,
                    "firstColumn": options.first_col,
                    "lastColumn": options.last_col,
                    "bandedColumns": options.band_col,
                }),
            ),
            TableProperty::CellFill { cells } => {
                if cells.is_empty() {
                    return Err(Reject::invalid("the cell fill step names no cell"));
                }
                let mut entries = Vec::with_capacity(cells.len());
                for value in cells {
                    let fill = encode_value(&value.fill)?;
                    entries.push(json!({"cell": [value.cell.row, value.cell.col], "fill": fill}));
                }
                self.call("table.cellFormat", json!({"id": id.0, "cells": entries}))
            }
            TableProperty::Borders { cells } => {
                if cells.is_empty() {
                    return Err(Reject::invalid("the border step names no cell"));
                }
                let mut entries = Vec::with_capacity(cells.len());
                for value in cells {
                    entries.push(json!({
                        "cell": [value.cell.row, value.cell.col],
                        "borders": encode_value(&value.borders)?,
                        "diagDown": encode_value(&value.diag_down)?,
                        "diagUp": encode_value(&value.diag_up)?,
                    }));
                }
                self.call("table.cellFormat", json!({"id": id.0, "cells": entries}))
            }
            TableProperty::CellMargins { cells } => {
                if cells.is_empty() {
                    return Err(Reject::invalid("the cell margins step names no cell"));
                }
                let mut entries = Vec::with_capacity(cells.len());
                for value in cells {
                    if let Some(margins) = value.margins
                        && !margins.iter().all(|v| v.is_finite())
                    {
                        return Err(Reject::invalid("cell margins must be finite"));
                    }
                    entries.push(json!({
                        "cell": [value.cell.row, value.cell.col],
                        "margins": encode_value(&value.margins)?,
                    }));
                }
                self.call("table.cellFormat", json!({"id": id.0, "cells": entries}))
            }
            TableProperty::CellAlign { cells } => {
                if cells.is_empty() {
                    return Err(Reject::invalid("the cell alignment step names no cell"));
                }
                let mut entries = Vec::with_capacity(cells.len());
                for value in cells {
                    let mut entry = serde_json::Map::new();
                    entry.insert("cell".into(), json!([value.cell.row, value.cell.col]));
                    if let Some(anchor) = &value.anchor {
                        entry.insert("anchor".into(), alignment_value(anchor)?);
                    }
                    if let Some(align) = &value.align {
                        entry.insert("paragraphAlign".into(), alignment_value(align)?);
                    }
                    if entry.len() == 1 {
                        return Err(Reject::invalid("a cell alignment entry names no field"));
                    }
                    entries.push(Value::Object(entry));
                }
                self.call("table.cellFormat", json!({"id": id.0, "cells": entries}))
            }
            TableProperty::ColumnWidth { col, width } => {
                if !width.is_finite() {
                    return Err(Reject::invalid("the column width must be finite"));
                }
                self.call("table.columnWidth", json!({"id": id.0, "col": col, "width": width, "keepTotal": false}))
            }
            TableProperty::RowHeight { row, height } => {
                if !height.is_finite() {
                    return Err(Reject::invalid("the row height must be finite"));
                }
                self.call("table.rowHeight", json!({"id": id.0, "row": row, "height": height}))
            }
            TableProperty::DistributeRows => self.call("table.distributeRows", json!({"id": id.0})),
            TableProperty::DistributeColumns => self.call("table.distributeColumns", json!({"id": id.0})),
        }
    }

    /// Write a chart's whole data grid through the engine's exact command. The addressed object
    /// must still be a chart and alive; the payload is bounded by the engine's point/level caps,
    /// and a refusal leaves the document, version and history untouched.
    fn apply_chart_data(&mut self, shape: ShapeKey, data: &ChartDataValue) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        let value = serde_json::to_value(data).map_err(|e| Reject::invalid(format!("chart data: {e}")))?;
        self.call("chart.exact", json!({"id": id.0, "data": value}))
    }

    /// Write a chart's exact option set through the same command; lock-free on its shape scope.
    fn apply_chart_options(&mut self, shape: ShapeKey, options: &ChartOptionsValue) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        let value = serde_json::to_value(options).map_err(|e| Reject::invalid(format!("chart options: {e}")))?;
        self.call("chart.exact", json!({"id": id.0, "options": value}))
    }

    /// Write a chart's type change through the exact setter, which resets the options the new
    /// type cannot carry and clears `raw`; a non-chart shape or a dead slide is refused.
    fn apply_chart_type(&mut self, shape: ShapeKey, kind: ChartType) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        self.call("chart.exact", json!({"id": id.0, "type": kind}))
    }

    /// Write one exact SmartArt change through the engine's single command; validation of layout,
    /// style, colours, node indices, media presence and the node cap happens there, and a refusal
    /// leaves the document, version and history untouched.
    fn apply_smartart(&mut self, shape: ShapeKey, change: &SmartArtChange) -> Result<(), Reject> {
        let (index, id) = self.shape(shape)?;
        self.select_slide(index)?;
        let value = serde_json::to_value(change).map_err(|e| Reject::invalid(format!("smartart change: {e}")))?;
        self.call("smartArt.exact", json!({"id": id.0, "change": value}))
    }

    /// Re-seed the text bodies a SmartArt step changed or removed at the accepting version. A
    /// deterministic child id survives a regeneration, so its body may hold different text; a
    /// removed body is tombstoned. New bodies are seeded by [`Self::register_new_bodies`].
    fn reseed_smartart_texts(&mut self, before_bodies: &[(BodyKey, String)], accepted: u64) -> Vec<BodyKey> {
        let after = match self.document() {
            Some(document) => bodies_of(document),
            None => return Vec::new(),
        };
        let mut changed = Vec::new();
        for (key, old_text) in before_bodies {
            match after.iter().find(|(candidate, _)| candidate == key) {
                Some((_, new_text)) if new_text != old_text => {
                    let owner = Owner::Shape { slide: key.0.slide, shape: key.0.shape };
                    self.texts.seed_body(body_text_id(*key), new_text, accepted, owner);
                    changed.push(*key);
                }
                None => self.texts.clear(&body_text_id(*key), accepted),
                _ => {}
            }
        }
        changed
    }

    fn table_dims(&self, shape: ShapeKey) -> Result<(usize, usize), Reject> {
        let (index, id) = self.shape(shape)?;
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slot = find_shape(&document.slides[index].shapes, id).ok_or_else(|| Reject::dead(format!("shape {} is gone", shape.shape)))?;
        match &slot.kind {
            ShapeKind::Table(table) => Ok((table.n_rows(), table.n_cols())),
            _ => Err(Reject::invalid("the shape is not a table")),
        }
    }

    fn table_origin(&self, shape: ShapeKey) -> Result<(f64, f64), Reject> {
        let (index, id) = self.shape(shape)?;
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slot = find_shape(&document.slides[index].shapes, id).ok_or_else(|| Reject::dead(format!("shape {} is gone", shape.shape)))?;
        slot.xfrm.map(|xfrm| (xfrm.x, xfrm.y)).ok_or_else(|| Reject::invalid("the table has no box"))
    }

    /// Re-seed every cell body of `shape` at the accepting version: a structural step moves,
    /// combines or removes cells, so the old character sequences no longer describe the grid.
    fn reseed_table_texts(&mut self, shape: ShapeKey, accepted: u64) -> Result<(), Reject> {
        let cells = self.table_cells(shape)?;
        let owner = Owner::Shape { slide: shape.slide, shape: shape.shape };
        for id in self.texts.ids_on_shape(shape.slide, shape.shape) {
            self.texts.clear(&id, accepted);
        }
        for (cell, text) in cells {
            self.texts.seed_body(body_text_id((shape, Some(cell))), &text, accepted, owner);
        }
        Ok(())
    }

    fn table_cells(&self, shape: ShapeKey) -> Result<Vec<(CellKey, String)>, Reject> {
        let (index, id) = self.shape(shape)?;
        let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
        let slot = find_shape(&document.slides[index].shapes, id).ok_or_else(|| Reject::dead(format!("shape {} is gone", shape.shape)))?;
        let ShapeKind::Table(table) = &slot.kind else { return Err(Reject::invalid("the shape is not a table")) };
        let mut cells = Vec::with_capacity(table.rows.len().saturating_mul(table.cols.len()));
        for (row, line) in table.rows.iter().enumerate() {
            for (col, cell) in line.cells.iter().enumerate() {
                let (Ok(row), Ok(col)) = (u32::try_from(row), u32::try_from(col)) else { continue };
                cells.push((CellKey::new(row, col), cell.text.text()));
            }
        }
        Ok(cells)
    }

    fn table_cell_keys(&self, shape: ShapeKey) -> Vec<BodyKey> {
        self.table_cells(shape).map(|cells| cells.into_iter().map(|(cell, _)| (shape, Some(cell))).collect()).unwrap_or_default()
    }

    /// Grouping and z-order over slide keys. A move keeps the shape in the list that holds it —
    /// the engine has no reparent command, so a `Place.parent` naming another container is
    /// refused instead of guessed — and resolves its anchor through the shared
    /// `craft_structure::Tree`, so the contract owns the placement arithmetic on every client.
    /// A group is the engine's one node substitution: the members are top-level siblings of one
    /// slide and the group takes the topmost member's slot. Ungroup splices the children back
    /// into the group's slot.
    fn apply_arrange(&mut self, change: &Arrange) -> Result<(), Reject> {
        match change {
            Arrange::Move { shape, to } => {
                let (index, id) = self.shape(*shape)?;
                // A container the room dissolved is gone for good, not merely "not this shape's
                // parent": the tombstone is carried through a join, so every replica answers the
                // same way instead of one of them treating the stale id as a live container.
                if let Some(parent) = to.parent
                    && self.retired.contains(&GroupId::new(parent.shape.to_string()))
                {
                    return Err(Reject::dead(format!("the container {} was dissolved", parent.shape)));
                }
                let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
                let page = document.slides.get(index).ok_or_else(|| Reject::dead(format!("slide {} is gone", shape.slide)))?;
                let parent = deckcraft_model::parent_of(&page.shapes, id).ok_or_else(|| Reject::dead(format!("shape {} is gone", shape.shape)))?;
                // Parent and position are one value. The engine cannot move a shape between
                // containers; the contract's reparent is refused, never guessed or appended.
                match (to.parent, parent) {
                    (None, None) => {}
                    (Some(wanted), Some(held)) if held.0 == wanted.shape => {}
                    _ => {
                        return Err(Reject::invalid("the shape is not in that container; a reparent needs the engine's group/ungroup commands"));
                    }
                }
                let to_index = structure_index(page, &self.retired, *shape, to)?;
                self.select_slide(index)?;
                self.call("arrange.reorder", json!({"id": id.0, "index": to_index}))
            }
            Arrange::Group { members } => {
                let first = members.first().ok_or_else(|| Reject::invalid("a group needs at least two members"))?;
                if members.len() < 2 {
                    return Err(Reject::invalid("a group needs at least two members"));
                }
                if members.iter().any(|member| member.slide != first.slide) {
                    return Err(Reject::invalid("a group's members must be on one slide"));
                }
                let (index, _) = self.shape(*first)?;
                let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
                let page = document.slides.get(index).ok_or_else(|| Reject::dead(format!("slide {} is gone", first.slide)))?;
                let mut ids = Vec::with_capacity(members.len());
                let mut seen = HashSet::with_capacity(members.len());
                for member in members {
                    if !seen.insert(member.shape) {
                        return Err(Reject::invalid("a shape appears twice in one group"));
                    }
                    // A dissolved group is a tombstone on every replica, so it is refused as gone
                    // rather than as an id that never named a top-level sibling.
                    if self.retired.contains(&GroupId::new(member.shape.to_string())) {
                        return Err(Reject::dead(format!("the member {} was dissolved", member.shape)));
                    }
                    // A top-level sibling only: a nested member would be a reparent the engine
                    // does not name.
                    let id = page
                        .shapes
                        .iter()
                        .find(|item| item.id.0 == member.shape)
                        .map(|item| item.id)
                        .ok_or_else(|| Reject::invalid("a group's members must be top-level siblings of one slide"))?;
                    ids.push(id);
                }
                self.select_shapes(index, &ids)?;
                self.call("arrange.group", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
            }
            Arrange::Ungroup { group } => {
                let (index, id) = self.shape(*group)?;
                let document = self.document().ok_or_else(|| Reject::invalid("no presentation is open"))?;
                let page = document.slides.get(index).ok_or_else(|| Reject::dead(format!("slide {} is gone", group.slide)))?;
                let item = page.shapes.iter().find(|item| item.id == id).ok_or_else(|| Reject::dead(format!("shape {} is gone", group.shape)))?;
                if !item.is_group() {
                    return Err(Reject::invalid("the shape is not a group"));
                }
                self.select_shapes(index, &[id])?;
                self.call("arrange.ungroup", json!({"ids": [id.0]}))
            }
        }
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

    /// Put the selection on the addressed shapes of `index`'s slide: `arrange.group` and
    /// `arrange.ungroup` take their members from the selection (their `enabled` predicate counts
    /// it), while every replica sets the same ids from the same document.
    fn select_shapes(&mut self, index: usize, ids: &[ShapeId]) -> Result<(), Reject> {
        self.select_slide(index)?;
        let state = self.engine.doc_mut().map_err(|e| Reject::invalid(e.to_string()))?;
        state.selection.shapes = ids.to_vec();
        Ok(())
    }

    fn call(&mut self, command: &str, args: Value) -> Result<(), Reject> {
        self.engine.execute(command, &args).map(|_| ()).map_err(|e| Reject::invalid(format!("{command}: {e}")))
    }
}

/// The final sibling index of a move, resolved by the shared `craft_structure::Tree`
/// (storytold/craft-libs#8547) over the slide both replicas hold. The wire `Place`/`ZOrder` are the
/// contract's own types, instantiated with the slide-scoped [`ShapeKey`]; this function maps them to
/// the contract's opaque `Node` keys for the resolver. See `docs/collab/adapters.md`.
fn structure_index(page: &deckcraft_model::Slide, retired: &BTreeSet<GroupId>, shape: ShapeKey, to: &Place) -> Result<usize, Reject> {
    let moved = find_shape(&page.shapes, shape.shape_id()).ok_or_else(|| Reject::dead(format!("shape {} is gone", shape.shape)))?;
    let node = structure_node(moved);
    let tree = structure_tree(page, retired)?;
    let parent = to.parent.map(|group| GroupId::new(group.shape.to_string()));
    let order = match &to.order {
        ZOrder::Back => StructureZOrder::Back,
        ZOrder::Front => StructureZOrder::Front,
        ZOrder::Before { shape: anchor } | ZOrder::After { shape: anchor } => {
            if anchor.slide != shape.slide || anchor.shape == shape.shape {
                return Err(Reject::invalid("the z anchor is the moved shape or is on another slide"));
            }
            let target = find_shape(&page.shapes, ShapeId(anchor.shape))
                .ok_or_else(|| Reject::invalid("the z anchor is not a sibling in this container; the author re-reads and retries"))?;
            let target = structure_node(target);
            if matches!(&to.order, ZOrder::Before { .. }) {
                StructureZOrder::Before { shape: target }
            } else {
                StructureZOrder::After { shape: target }
            }
        }
    };
    let mut tree = tree;
    tree.apply(&StructureChangeSet { base: 0, ops: vec![StructureOp::Move { node: node.clone(), to: StructurePlace { parent, order } }] })
        .map_err(|refused| Reject::invalid(format!("craft-structure: {refused}")))?;
    let (_, index) = tree.find(&node).ok_or_else(|| Reject::invalid("craft-structure lost the moved shape"))?;
    Ok(index)
}

/// Project one slide into the contract's stacking tree: the root in paint order, then every group,
/// outermost first. The dissolved ids the room carries travel into the projection, so the tree a
/// joining replica builds refuses a retired id exactly as the room's does.
fn structure_tree(page: &deckcraft_model::Slide, retired: &BTreeSet<GroupId>) -> Result<Tree, Reject> {
    let root = page.shapes.iter().map(structure_node).collect();
    let mut tree = Tree::with_retired(root, retired.iter().cloned()).map_err(|conflict| Reject::invalid(format!("craft-structure: {conflict}")))?;
    fill_structure_groups(&mut tree, &page.shapes)?;
    Ok(tree)
}

fn fill_structure_groups(tree: &mut Tree, shapes: &[deckcraft_model::Shape]) -> Result<(), Reject> {
    for shape in shapes.iter().filter(|shape| shape.is_group()) {
        let group = GroupId::new(shape.id.0.to_string());
        let children = shape.children().iter().map(structure_node).collect();
        tree.fill_group(&group, children).map_err(|conflict| Reject::invalid(format!("craft-structure: {conflict}")))?;
        fill_structure_groups(tree, shape.children())?;
    }
    Ok(())
}

fn structure_node(shape: &deckcraft_model::Shape) -> Node {
    let id = shape.id.0.to_string();
    if shape.is_group() { Node::Group(GroupId::new(id)) } else { Node::Object(ObjectId::new(id)) }
}

/// Whether the document still declares `group`, at any depth. A restore can put a dissolved group
/// node back, and a tombstone must not outlive that: the contract refuses a retired id the root
/// names, and the room would then be unable to project its own slide.
fn declares_group(shapes: &[deckcraft_model::Shape], group: &GroupId) -> bool {
    shapes
        .iter()
        .filter(|shape| shape.is_group())
        .any(|shape| GroupId::new(shape.id.0.to_string()) == *group || declares_group(shape.children(), group))
}

fn encode_value<T: serde::Serialize>(value: &T) -> Result<Value, Reject> {
    serde_json::to_value(value).map_err(|e| Reject::invalid(format!("table value: {e}")))
}

fn alignment_value<T: serde::Serialize>(change: &EffectChange<T>) -> Result<Value, Reject> {
    match change {
        EffectChange::Clear => Ok(Value::Null),
        EffectChange::Set(value) => encode_value(value),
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

/// Put a step's slide restores back in two phases: every removal first, then the saved slides in
/// ascending target-index order. A single-slide restore is unchanged; a multi-slide undo no longer
/// inserts one entry and shifts the index that the next entry still names.
fn order_restores(ops: Vec<Op>) -> Vec<Op> {
    enum Slot {
        Remove,
        Before(usize),
        Keep,
    }
    if !ops.iter().any(|op| matches!(op, Op::SlideRestore { .. })) {
        return ops;
    }
    let mut removals = Vec::new();
    let mut inserts: Vec<(usize, Op)> = Vec::new();
    let mut others = Vec::new();
    for op in ops {
        let slot = match &op {
            Op::SlideRestore { value: None, .. } => Slot::Remove,
            Op::SlideRestore { value: Some(_), index, .. } => Slot::Before(*index),
            _ => Slot::Keep,
        };
        match slot {
            Slot::Remove => removals.push(op),
            Slot::Before(index) => inserts.push((index, op)),
            Slot::Keep => others.push(op),
        }
    }
    inserts.sort_by_key(|(index, _)| *index);
    let mut ordered = Vec::with_capacity(removals.len() + inserts.len() + others.len());
    ordered.extend(removals);
    ordered.extend(inserts.into_iter().map(|(_, op)| op));
    ordered.extend(others);
    ordered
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
    // A shape delete also strips the slide's animations for it — including an animation that
    // targets a child of a deleted group — and clears triggers that point at one
    // (`engine/src/cmd/edit.rs`); a shape image cannot carry that data, so the step cannot be put
    // back exactly and is recorded as a barrier instead of a lying redo.
    let animates = |slide: u32, shape: u32| {
        before.slides.iter().find(|page| page.id.0 == slide).is_some_and(|page| {
            let mut ids = vec![shape];
            if let Some(target) = find_shape(&page.shapes, ShapeId(shape)) {
                subtree_ids(target, &mut ids);
            }
            page.animations
                .iter()
                .any(|animation| ids.contains(&animation.shape.0) || animation.trigger.is_some_and(|trigger| ids.contains(&trigger.0)))
        })
    };
    for touch in &unique {
        if let Touch::Shape { slide, shape } = touch
            && animates(*slide, *shape)
        {
            return Step::barrier(id.to_string(), actor.to_string(), keys());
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
                // The same limits `check_restore` applies on redo: an image it would refuse is a
                // barrier here, so a step is never called reversible when its redo is invalid.
                if !before.within_restore_limit() || !after.within_restore_limit() {
                    return Step::barrier(id.to_string(), actor.to_string(), keys());
                }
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
fn seed_body_text(texts: &mut TextStore, key: BodyKey, text: &str, accepted: u64) {
    let owner = Owner::Shape { slide: key.0.slide, shape: key.0.shape };
    texts.seed_body(body_text_id(key), text, accepted, owner);
}

/// Re-seed every body a restored shape subtree carries: its own body, each table cell and a
/// group's children. A structural restore is a whole-object replacement for the sequence too.
fn seed_shape_texts(texts: &mut TextStore, slide: u32, shapes: &[deckcraft_model::Shape], accepted: u64) {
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

/// Whether `shape` is a child of the diagram group `group` on `slide`, in `document`.
fn diagram_holds(document: &Presentation, slide: u32, group: u32, shape: u32) -> bool {
    let Some(page) = document.slides.iter().find(|page| page.id.0 == slide) else { return false };
    let Some(group_shape) = find_shape(&page.shapes, ShapeId(group)) else { return false };
    find_shape(group_shape.children(), ShapeId(shape)).is_some()
}

/// A step that replaces a whole body, so every offset authored before it is meaningless. A
/// restore is a whole-body replacement too: an undo of a text edit resets the sequence, and a
/// shape or slide restore re-seeds every body it carries with new ids at the accepted version.
fn op_replaces_body(op: &Op, key: BodyKey) -> bool {
    match op {
        Op::TextSet { shape, .. } => (*shape, None) == key,
        Op::CellSet { shape, cell, .. } => (*shape, Some(*cell)) == key,
        // A structural table step re-seeds every cell body: it may shift, merge or remove cells,
        // so an offset authored before it is stale rather than anchored to the new coordinates.
        Op::TableStructure { shape: target, .. } => key.0 == *target && key.1.is_some(),
        Op::BodyRestore { shape, cell, .. } => (*shape, *cell) == key,
        Op::ShapeRestore { slide, shape, value, .. } => {
            if key.0.slide != slide.0 {
                return false;
            }
            match value {
                Some(value) => shape_holds(value, key.0.shape),
                None => key.0.shape == *shape,
            }
        }
        Op::SlideRestore { id, value, .. } => {
            if key.0.slide != *id {
                return false;
            }
            match value {
                Some(slide) => slide.shapes.iter().any(|shape| shape_holds(shape, key.0.shape)),
                None => true,
            }
        }
        _ => false,
    }
}

/// The ids of `shape` and every descendant of a group, so an animation or trigger that points at
/// a child of a deleted top-level group is found too.
fn subtree_ids(shape: &deckcraft_model::Shape, ids: &mut Vec<u32>) {
    if let ShapeKind::Group { children, .. } = &shape.kind {
        for child in children {
            if !ids.contains(&child.id.0) {
                ids.push(child.id.0);
            }
            subtree_ids(child, ids);
        }
    }
}

/// Whether `shape` or a group descendant carries the given id.
fn shape_holds(shape: &deckcraft_model::Shape, id: u32) -> bool {
    shape.id.0 == id || matches!(&shape.kind, ShapeKind::Group { children, .. } if children.iter().any(|child| shape_holds(child, id)))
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
