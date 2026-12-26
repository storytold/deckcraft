//! The `Texts` store behind the offset address, built on the shared `craft-crdt` engine.
//!
//! The wire still carries whole-body character offsets inside one text body — a shape's own body,
//! one table cell's, or a slide's speaker notes — with a paragraph break counting as one character
//! (RFC §4.4). Behind that address this module keeps a replicated character sequence in the shared
//! [`craft_crdt::CrdtText`] backend: every character is an [`ElementId`] named causally (the id it
//! follows), a deletion tombstones the ids it names instead of widening a range, and a whole-body
//! replace tombstones the old sequence before the new one is born. The offset an author typed
//! against version *V* is resolved against the characters visible at *V*, so a concurrent insertion
//! inside an explicitly deleted range survives: the delete removes the characters it named and
//! never the ones that arrived afterwards.
//!
//! The adapter's [`TextStore`] is the projection the session drives: one [`TextId`] per addressable
//! text (a shape body, a table cell, a slide's notes), an append-only `(accepted version, op)` log
//! beside the shared engine for versioned visibility, and an id allocator whose counters only
//! decrease. A new character is therefore always the first child of the anchor immediately before
//! the caret, which is what lets an offset be placed *before* its base successor without a second
//! CRDT. [`TextDraft`] is the author's coordinate space for one change set: the ids visible at the
//! base, then the set's own earlier edits, so a batch keeps its order past a concurrent insert.
//!
//! The characters themselves live in the engine — offsets are counts, so the store needs ids and
//! lifetimes, not a second copy of the text. `craft_crdt::CrdtText::text` is what the store returns
//! for parity checks; convergence is the shared engine's property, not a local one.

use std::collections::{BTreeMap, HashMap, HashSet};

use craft_crdt::CrdtText;
use craft_live::{ElementId, ReplicaId, TextId, TextOp};
use deckcraft_model::{Presentation, Shape, ShapeKind, TextBody};

use crate::keys::ShapeKey;
use crate::ops::CellKey;

/// The text body a step writes: a shape's own body (`None`) or one table cell.
pub type BodyKey = (ShapeKey, Option<CellKey>);

/// What a replicated text belongs to, so a removed slide or shape can tombstone its bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Shape { slide: u32, shape: u32 },
    Notes { slide: u32 },
}

/// The stable `TextId` of a shape body or table cell.
pub fn body_text_id(key: BodyKey) -> TextId {
    let (shape, cell) = key;
    match cell {
        Some(cell) => TextId::new(format!("cell:{}.{}.{}.{}", shape.slide, shape.shape, cell.row, cell.col)),
        None => TextId::new(format!("shape:{}.{}", shape.slide, shape.shape)),
    }
}

/// The stable `TextId` of a slide's speaker notes.
pub fn notes_text_id(slide: u32) -> TextId {
    TextId::new(format!("notes:{slide}"))
}

/// A paragraph/character position as a whole-body character offset. Only the tests need the
/// inverse of [`offset_position`] today; the host will build the offset when it submits a step.
#[cfg(test)]
pub fn position_offset(body: &TextBody, pos: (usize, usize)) -> u32 {
    let mut offset = 0usize;
    for (i, paragraph) in body.paragraphs.iter().enumerate() {
        if i > 0 {
            offset += 1;
        }
        if i == pos.0 {
            return u32::try_from(offset + pos.1.min(paragraph.char_len())).unwrap_or(u32::MAX);
        }
        offset += paragraph.char_len();
    }
    u32::try_from(offset).unwrap_or(u32::MAX)
}

/// A whole-body character offset as paragraph/character, clamped to the end of the body.
pub fn offset_position(body: &TextBody, offset: u32) -> (usize, usize) {
    let mut left = offset as usize;
    for (i, paragraph) in body.paragraphs.iter().enumerate() {
        let len = paragraph.char_len();
        if left <= len {
            return (i, left);
        }
        left -= len;
        if i + 1 < body.paragraphs.len() {
            left = left.saturating_sub(1);
        }
    }
    (body.paragraphs.len().saturating_sub(1), body.paragraphs.last().map_or(0, |p| p.char_len()))
}

/// The characters an insertion actually writes. The engine normalizes `\r\n` and a lone `\r` to
/// one paragraph break before inserting (`crates/model/src/edit.rs`), so the sequence advances by
/// the normalized text, not by the typed bytes.
pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// One addressable text: the shared engine, the versioned op log and the object it belongs to.
#[derive(Clone, Debug)]
struct Slot {
    engine: CrdtText,
    /// `(accepted version, op)` in merge order. The shared engine merges in any order; the log is
    /// what answers "the characters visible at version V" for an offset authored against a base.
    log: Vec<(u64, TextOp)>,
    owner: Owner,
}

/// Every replicated text of one document, addressed by [`TextId`].
#[derive(Clone, Debug)]
pub struct TextStore {
    texts: HashMap<TextId, Slot>,
    /// New character counters only decrease, so a fresh id is the first child of its anchor.
    next: u64,
}

impl Default for TextStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TextStore {
    pub fn new() -> Self {
        Self { texts: HashMap::new(), next: u64::MAX }
    }

    /// A store seeded from an opened document: every body and every notes text born at version 0.
    pub fn seed_document(document: &Presentation) -> Self {
        let mut store = TextStore::new();
        for (key, text) in bodies_of(document) {
            let shape = key.0;
            store.seed_body(body_text_id(key), &text, 0, Owner::Shape { slide: shape.slide, shape: shape.shape });
        }
        for slide in &document.slides {
            store.seed_body(notes_text_id(slide.id.0), &slide.notes.text(), 0, Owner::Notes { slide: slide.id.0 });
        }
        store
    }

    pub fn contains(&self, id: &TextId) -> bool {
        self.texts.contains_key(id)
    }

    /// A text as the shared engine materialises it. `None` for an unknown id.
    pub fn text(&self, id: &TextId) -> Option<String> {
        self.texts.get(id).map(|slot| slot.engine.text())
    }

    #[cfg(test)]
    pub fn owner(&self, id: &TextId) -> Option<Owner> {
        self.texts.get(id).map(|slot| slot.owner)
    }

    /// Reserve the ids for `count` new characters. The counters decrease, so the ids sort before
    /// every element already in the store; the caller chains them and they land after the anchor.
    pub fn alloc(&mut self, count: usize) -> Vec<ElementId> {
        let mut ids = Vec::with_capacity(count);
        for _ in 0..count {
            ids.push(ElementId { replica: ReplicaId(0), counter: self.next });
            self.next = self.next.saturating_sub(1);
        }
        ids
    }

    /// The ids visible at `version`, in order: the author's coordinate space.
    pub fn visible_at(&self, id: &TextId, version: u64) -> Vec<ElementId> {
        let Some(slot) = self.texts.get(id) else { return Vec::new() };
        let mut engine = CrdtText::new();
        let mut deleted = HashSet::new();
        for (accepted, op) in &slot.log {
            if *accepted > version {
                continue;
            }
            if let TextOp::Delete { id } = op {
                deleted.insert(*id);
            }
            // The ops are generated here (unique ids, no self-parent), so the engine cannot refuse.
            let _ = engine.apply(op);
        }
        ordered_ids(&engine).into_iter().filter(|id| !deleted.contains(id)).collect()
    }

    /// Insert `text` immediately before `right` (or at the end when the insertion point is past
    /// the body). The new characters are chained after the visible predecessor of `right`, so a
    /// concurrent insertion between the anchor and `right` is never swallowed.
    pub fn insert_before(&mut self, id: &TextId, right: Option<ElementId>, ids: &[ElementId], text: &str, version: u64) {
        let chars: Vec<char> = normalize(text).chars().collect();
        if chars.len() != ids.len() {
            return;
        }
        let Some(slot) = self.texts.get_mut(id) else { return };
        let ordered = ordered_ids(&slot.engine);
        let anchor = match right {
            Some(right) => match ordered.iter().position(|element| *element == right) {
                Some(0) => None,
                Some(index) => Some(ordered[index - 1]),
                None => ordered.last().copied(),
            },
            None => ordered.last().copied(),
        };
        let mut after = anchor;
        for (&id, ch) in ids.iter().zip(chars) {
            let op = TextOp::Insert { id, after, text: ch };
            if slot.engine.apply(&op).is_ok() {
                slot.log.push((version, op));
            }
            after = Some(id);
        }
    }

    /// Tombstone exactly the named characters. A concurrent insertion at a position inside the old
    /// range is not named, so it survives.
    pub fn tombstone(&mut self, id: &TextId, ids: &[ElementId], version: u64) {
        let Some(slot) = self.texts.get_mut(id) else { return };
        for element in ids {
            let op = TextOp::Delete { id: *element };
            if slot.engine.apply(&op).is_ok() {
                slot.log.push((version, op));
            }
        }
    }

    /// Replace the whole body: tombstone everything live and append the new sequence. Returns the
    /// ids of the new characters so the draft sees the set's own replacement.
    pub fn replace(&mut self, id: &TextId, text: &str, version: u64, owner: Owner) -> Vec<ElementId> {
        let Some(slot) = self.texts.get(id) else {
            return self.seed_body(id.clone(), text, version, owner);
        };
        if slot.owner != owner {
            return Vec::new();
        }
        let ordered = ordered_ids(&slot.engine);
        let deleted = deleted_ids(&slot.engine);
        let live: Vec<ElementId> = ordered.into_iter().filter(|element| !deleted.contains(element)).collect();
        let count = normalize(text).chars().count();
        let ids = self.alloc(count);
        let mut insertion = Vec::with_capacity(count);
        if let Some(slot) = self.texts.get_mut(id) {
            for element in &live {
                let op = TextOp::Delete { id: *element };
                if slot.engine.apply(&op).is_ok() {
                    slot.log.push((version, op));
                }
            }
            let mut after = ordered_ids(&slot.engine).last().copied();
            for (&element, ch) in ids.iter().zip(normalize(text).chars()) {
                let op = TextOp::Insert { id: element, after, text: ch };
                if slot.engine.apply(&op).is_ok() {
                    slot.log.push((version, op));
                }
                after = Some(element);
                insertion.push(element);
            }
        }
        insertion
    }

    /// Seed a text that did not exist (a new body, a restored one, or the opened document) as a
    /// whole-body insertion at `version`. Returns the new characters' ids.
    pub fn seed_body(&mut self, id: TextId, text: &str, version: u64, owner: Owner) -> Vec<ElementId> {
        let existing = self.texts.get(&id).map(|slot| slot.owner);
        match existing {
            Some(existing) if existing == owner => return self.replace(&id, text, version, owner),
            Some(_) => return Vec::new(),
            None => {}
        }
        let count = normalize(text).chars().count();
        let ids = self.alloc(count);
        let mut slot = Slot { engine: CrdtText::new(), log: Vec::new(), owner };
        let mut after = None;
        for (&element, ch) in ids.iter().zip(normalize(text).chars()) {
            let op = TextOp::Insert { id: element, after, text: ch };
            if slot.engine.apply(&op).is_ok() {
                slot.log.push((version, op));
            }
            after = Some(element);
        }
        self.texts.insert(id, slot);
        ids
    }

    /// Tombstone everything live in a text (a removed shape or slide), leaving the ids visible to a
    /// base version that predates the removal.
    pub fn clear(&mut self, id: &TextId, version: u64) {
        let Some(slot) = self.texts.get(id) else { return };
        let ordered = ordered_ids(&slot.engine);
        let deleted = deleted_ids(&slot.engine);
        let live: Vec<ElementId> = ordered.into_iter().filter(|element| !deleted.contains(element)).collect();
        self.tombstone(id, &live, version);
    }

    /// The engine offset where a range starting at `right` (or the end) sits, counting visible
    /// characters only.
    pub fn visible_offset_before(&self, id: &TextId, right: Option<ElementId>) -> u32 {
        let Some(slot) = self.texts.get(id) else { return 0 };
        let deleted = deleted_ids(&slot.engine);
        let mut offset = 0u32;
        for element in ordered_ids(&slot.engine) {
            if Some(element) == right {
                break;
            }
            if !deleted.contains(&element) {
                offset = offset.saturating_add(1);
            }
        }
        offset
    }

    /// The visible runs covered by `ids` as `(from, to)` engine offsets. A concurrent insertion
    /// inside the named characters splits the run, so the caller deletes each surviving run.
    pub fn visible_runs(&self, id: &TextId, ids: &[ElementId]) -> Vec<(u32, u32)> {
        let Some(slot) = self.texts.get(id) else { return Vec::new() };
        let named: HashSet<ElementId> = ids.iter().copied().collect();
        let deleted = deleted_ids(&slot.engine);
        let mut positions = Vec::new();
        let mut offset = 0u32;
        for element in ordered_ids(&slot.engine) {
            if deleted.contains(&element) {
                continue;
            }
            if named.contains(&element) {
                positions.push(offset);
            }
            offset = offset.saturating_add(1);
        }
        positions.sort_unstable();
        positions.dedup();
        let mut runs = Vec::new();
        let mut iter = positions.into_iter();
        if let Some(first) = iter.next() {
            let (mut start, mut last) = (first, first);
            for position in iter {
                if position == last + 1 {
                    last = position;
                } else {
                    runs.push((start, last + 1));
                    start = position;
                    last = position;
                }
            }
            runs.push((start, last + 1));
        }
        runs
    }

    /// The texts a removed slide held: every shape/cell body on it and its notes.
    pub fn ids_on_slide(&self, slide: u32) -> Vec<TextId> {
        self.texts
            .iter()
            .filter(|(_, slot)| match slot.owner {
                Owner::Shape { slide: s, .. } | Owner::Notes { slide: s } => s == slide,
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The texts a removed shape held: its own body and its table cells (not its notes).
    pub fn ids_on_shape(&self, slide: u32, shape: u32) -> Vec<TextId> {
        self.texts
            .iter()
            .filter(|(_, slot)| matches!(slot.owner, Owner::Shape { slide: s, shape: sh } if s == slide && sh == shape))
            .map(|(id, _)| id.clone())
            .collect()
    }
}

/// The materialised order of every inserted element, tombstones included. Children sort by
/// [`ElementId`], the rule the shared reference engine and `craft_crdt::CrdtText` both use; the
/// store needs the tombstoned ids too, because a late insert may anchor before one of them.
fn ordered_ids(engine: &CrdtText) -> Vec<ElementId> {
    let mut children: BTreeMap<Option<ElementId>, Vec<ElementId>> = BTreeMap::new();
    let mut inserted = HashSet::new();
    for op in engine.ops() {
        if let TextOp::Insert { id, after, .. } = op
            && inserted.insert(*id)
        {
            children.entry(*after).or_default().push(*id);
        }
    }
    for ids in children.values_mut() {
        ids.sort_unstable();
    }
    let mut out = Vec::new();
    walk(None, &children, &mut HashSet::new(), &mut out);
    out
}

fn walk(parent: Option<ElementId>, children: &BTreeMap<Option<ElementId>, Vec<ElementId>>, seen: &mut HashSet<ElementId>, out: &mut Vec<ElementId>) {
    let Some(ids) = children.get(&parent) else { return };
    for id in ids {
        if !seen.insert(*id) {
            continue;
        }
        out.push(*id);
        walk(Some(*id), children, seen, out);
    }
}

fn deleted_ids(engine: &CrdtText) -> HashSet<ElementId> {
    engine
        .ops()
        .iter()
        .filter_map(|op| match op {
            TextOp::Delete { id } => Some(*id),
            TextOp::Insert { .. } => None,
        })
        .collect()
}

/// The author's coordinate space for one set: the ids visible at its base, then the set's own
/// earlier operations. Offsets are resolved here, so an op is placed against the characters its
/// author saw, while the engine receives the resulting effective offset at the head.
#[derive(Clone, Debug, Default)]
pub struct TextDraft {
    seq: Vec<Option<ElementId>>,
}

impl TextDraft {
    pub fn from_visible(ids: Vec<ElementId>) -> Self {
        TextDraft { seq: ids.into_iter().map(Some).collect() }
    }

    /// Insert reserved ids at the authored offset and return the base-visible successor they were
    /// placed before (`None` for the end of the body).
    pub fn insert(&mut self, at: u32, ids: &[ElementId]) -> Option<ElementId> {
        let at = at as usize;
        let mut seen = 0usize;
        let mut position = self.seq.len();
        let mut right = None;
        for (index, slot) in self.seq.iter().enumerate() {
            if slot.is_some() {
                if seen == at {
                    position = index;
                    right = *slot;
                    break;
                }
                seen += 1;
            }
        }
        // One splice moves the suffix once; a `Vec::insert` per character would shift it once per
        // pasted character (a 64 Ki paste before 64 Ki of text is billions of shifts).
        self.seq.splice(position..position, ids.iter().map(|&id| Some(id)));
        right
    }

    /// The ids the authored span names in this coordinate space.
    pub fn span(&self, from: u32, to: u32) -> Vec<ElementId> {
        let mut seen = 0usize;
        let mut ids = Vec::new();
        for id in self.seq.iter().flatten() {
            if seen >= from as usize && seen < to as usize {
                ids.push(*id);
            }
            seen += 1;
            if seen >= to as usize {
                break;
            }
        }
        ids
    }

    /// Mark the authored span deleted for the set's later operations.
    pub fn delete(&mut self, from: u32, to: u32) {
        let mut seen = 0usize;
        for slot in &mut self.seq {
            if slot.is_some() {
                if seen >= from as usize && seen < to as usize {
                    *slot = None;
                }
                seen += 1;
                if seen >= to as usize {
                    break;
                }
            }
        }
    }

    /// A whole-body replacement resets the coordinate space to the new sequence.
    pub fn replace(&mut self, ids: &[ElementId]) {
        self.seq = ids.iter().map(|id| Some(*id)).collect();
    }
}

/// Every addressable shape/cell text body in a document: a shape's own body (including a group's
/// children) and every table cell, keyed the way a step addresses it. Speaker notes are seeded
/// separately by [`TextStore::seed_document`], because a step replaces them whole.
pub fn bodies_of(document: &Presentation) -> Vec<(BodyKey, String)> {
    fn rec(shapes: &[Shape], slide: u32, out: &mut Vec<(BodyKey, String)>) {
        for shape in shapes {
            let key = ShapeKey { slide, shape: shape.id.0 };
            match &shape.kind {
                ShapeKind::Shape | ShapeKind::Connector { .. } => {
                    out.push(((key, None), shape.text.as_ref().map(TextBody::text).unwrap_or_default()));
                }
                ShapeKind::Table(table) => {
                    for (row, line) in table.rows.iter().enumerate() {
                        for (col, cell) in line.cells.iter().enumerate() {
                            let row = u32::try_from(row).unwrap_or(u32::MAX);
                            let col = u32::try_from(col).unwrap_or(u32::MAX);
                            out.push(((key, Some(CellKey { row, col })), cell.text.text()));
                        }
                    }
                }
                ShapeKind::Group { children, .. } => rec(children, slide, out),
                _ => {}
            }
        }
    }

    let mut out = Vec::new();
    for slide in &document.slides {
        rec(&slide.shapes, slide.id.0, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use deckcraft_model::{Paragraph, TextBody};

    use super::{Owner, TextDraft, TextStore, body_text_id, notes_text_id, offset_position, position_offset};
    use crate::keys::ShapeKey;

    fn body(paragraphs: &[&str]) -> TextBody {
        TextBody { paragraphs: paragraphs.iter().map(|p| Paragraph::new(p)).collect(), ..Default::default() }
    }

    fn owner() -> Owner {
        Owner::Shape { slide: 1, shape: 2 }
    }

    fn key() -> (crate::keys::ShapeKey, Option<crate::ops::CellKey>) {
        (ShapeKey { slide: 1, shape: 2 }, None)
    }

    #[test]
    fn offsets_count_a_paragraph_break_as_one() {
        let body = body(&["abc", "de"]);
        assert_eq!(position_offset(&body, (0, 3)), 3);
        assert_eq!(position_offset(&body, (1, 0)), 4, "the break is one character");
        assert_eq!(position_offset(&body, (1, 2)), 6);
        assert_eq!(offset_position(&body, 3), (0, 3));
        assert_eq!(offset_position(&body, 4), (1, 0));
        assert_eq!(offset_position(&body, 6), (1, 2));
        assert_eq!(offset_position(&body, 99), (1, 2), "out of range clamps to the end");
    }

    #[test]
    fn a_seeded_body_matches_the_shared_engine() {
        let mut store = TextStore::new();
        store.seed_body(body_text_id(key()), "Hello", 0, owner());
        assert_eq!(store.text(&body_text_id(key())).as_deref(), Some("Hello"));
        assert_eq!(store.visible_at(&body_text_id(key()), 0).len(), 5);
        assert_eq!(store.visible_at(&body_text_id(key()), 0), store.visible_at(&body_text_id(key()), 1));
    }

    #[test]
    fn an_insert_lands_before_the_base_successor() {
        let id = body_text_id(key());
        let mut store = TextStore::new();
        store.seed_body(id.clone(), "ac", 0, owner());
        let visible = store.visible_at(&id, 0);
        let mut draft = TextDraft::from_visible(visible.clone());
        let ids = store.alloc(1);
        let right = draft.insert(1, &ids);
        assert_eq!(right, Some(visible[1]));
        store.insert_before(&id, right, &ids, "b", 1);
        assert_eq!(store.text(&id).as_deref(), Some("abc"), "b sits between the two base characters");
    }

    #[test]
    fn a_concurrent_insert_inside_a_tombstoned_range_survives() {
        let id = body_text_id(key());
        let mut store = TextStore::new();
        store.seed_body(id.clone(), "abc", 0, owner());
        let visible = store.visible_at(&id, 0);
        let x = store.alloc(1);
        store.insert_before(&id, Some(visible[2]), &x, "x", 1);
        // The other author's base-[0, 3) deletion names a, b and c, never the new x.
        store.tombstone(&id, &visible, 2);
        assert_eq!(store.text(&id).as_deref(), Some("x"), "the named characters are gone, the concurrent insert stays");
        assert_eq!(store.visible_at(&id, 2), x);
    }

    #[test]
    fn a_replace_resets_the_visible_sequence() {
        let id = body_text_id(key());
        let mut store = TextStore::new();
        store.seed_body(id.clone(), "old", 0, owner());
        let ids = store.replace(&id, "new", 1, owner());
        assert_eq!(store.text(&id).as_deref(), Some("new"));
        assert_eq!(store.visible_at(&id, 1), ids, "the new sequence is the version-1 view");
        assert_eq!(store.visible_at(&id, 0).len(), 3, "the old body is still the version-0 view");
    }

    #[test]
    fn a_draft_resolves_the_authors_offsets_after_its_own_edits() {
        let id = body_text_id(key());
        let mut store = TextStore::new();
        store.seed_body(id.clone(), "Hello", 0, owner());
        let visible = store.visible_at(&id, 0);
        let mut draft = TextDraft::from_visible(visible.clone());
        let ids = store.alloc(1);
        assert_eq!(draft.insert(0, &ids), Some(visible[0]), "a new character is placed before H");
        assert_eq!(draft.span(0, 1), ids, "the author's first character is the insert");
        draft.delete(0, 1);
        assert_eq!(draft.span(0, 1).len(), 1, "after the delete the next offset names H again");
    }

    #[test]
    fn a_draft_paste_keeps_order_and_one_anchor() {
        let id = body_text_id(key());
        let mut store = TextStore::new();
        store.seed_body(id.clone(), "abc", 0, owner());
        let visible = store.visible_at(&id, 0);
        let mut draft = TextDraft::from_visible(visible.clone());
        let ids = store.alloc(10);
        assert_eq!(draft.insert(1, &ids), Some(visible[1]), "the paste lands before the base successor");
        assert_eq!(draft.span(1, 11), ids, "one splice keeps the whole paste in insertion order");
    }

    #[test]
    fn notes_have_their_own_text_id() {
        let mut store = TextStore::new();
        store.seed_body(notes_text_id(7), "speaker notes", 0, Owner::Notes { slide: 7 });
        assert_eq!(store.text(&notes_text_id(7)).as_deref(), Some("speaker notes"));
        assert_eq!(store.owner(&notes_text_id(7)), Some(Owner::Notes { slide: 7 }));
        assert_eq!(store.owner(&body_text_id(key())), None);
        assert_eq!(store.ids_on_slide(7), vec![notes_text_id(7)]);
    }
}
