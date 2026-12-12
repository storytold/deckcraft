//! The `Texts` contract behind the offset address.
//!
//! The wire still carries whole-body character offsets inside one text body — a shape's own body
//! or one table cell's — with a paragraph break counting as one character (RFC §4.4). Behind that
//! address this module keeps a replicated character sequence: every character gets a stable id at
//! the version it was accepted, a deletion tombstones the ids it names instead of widening a
//! range, and a whole-body replace tombstones the old sequence before the new one is born. The
//! offset an author typed against version *V* is resolved against the characters visible at *V*,
//! so a concurrent insertion inside an explicitly deleted range survives: the delete removes the
//! characters it named and never the ones that arrived afterwards.
//!
//! This is the application side of the `craft-crdt` `Texts` seam, not a second CRDT: the ordered
//! journal makes the sequence deterministic, and the ids are only used to keep the author's
//! coordinates while the engine performs the actual write. The mature shared implementation plugs
//! into the same address when it lands; the session keeps allocating, tombstoning and resolving
//! through this type. The characters themselves live in the engine — offsets are counts, so the
//! sequence needs ids and lifetimes, not a second copy of the text.

use std::collections::{HashMap, HashSet};

use deckcraft_model::{Presentation, Shape, ShapeKind, TextBody};

use crate::keys::ShapeKey;
use crate::ops::CellKey;

/// The text body a step writes: a shape's own body (`None`) or one table cell.
pub type BodyKey = (ShapeKey, Option<CellKey>);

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

#[derive(Clone, Debug, PartialEq)]
struct Char {
    id: u64,
    born: u64,
    deleted: Option<u64>,
}

impl Char {
    fn visible_at(&self, version: u64) -> bool {
        self.born <= version && self.deleted.is_none_or(|deleted| deleted > version)
    }

    fn visible_now(&self) -> bool {
        self.deleted.is_none()
    }
}

/// One body's replicated character sequence and the fast path the session drives.
#[derive(Clone, Debug, Default)]
pub struct Texts {
    chars: Vec<Char>,
    next: u64,
}

impl Texts {
    /// A body as it stands at `born`: the session seeds an opened file at version 0 and a body a
    /// structural step created at the version that created it.
    pub fn seed(text: &str, born: u64) -> Self {
        let mut texts = Texts::default();
        let count = normalize(text).chars().count();
        let ids = texts.alloc(count);
        texts.chars = ids.into_iter().map(|id| Char { id, born, deleted: None }).collect();
        texts
    }

    /// Reserve the ids for `count` new characters. A caller inserts the same ids it reserved, so
    /// the draft it resolved the author's offsets against and the committed sequence agree.
    pub fn alloc(&mut self, count: usize) -> Vec<u64> {
        let mut ids = Vec::with_capacity(count);
        for _ in 0..count {
            ids.push(self.next);
            self.next = self.next.saturating_add(1);
        }
        ids
    }

    /// The ids visible at `version`, in order: the author's coordinate space.
    pub fn visible_at(&self, version: u64) -> Vec<u64> {
        self.chars.iter().filter(|c| c.visible_at(version)).map(|c| c.id).collect()
    }

    /// Insert reserved ids immediately before `right` (or at the end when the insertion point is
    /// past the body). Placing before the base-visible successor keeps two inserts at one caret in
    /// arrival order and never swallows a concurrent character.
    pub fn insert_before(&mut self, right: Option<u64>, ids: &[u64], born: u64) {
        let index = match right {
            Some(id) => self.chars.iter().position(|c| c.id == id).unwrap_or(self.chars.len()),
            None => self.chars.len(),
        };
        let new: Vec<Char> = ids.iter().map(|&id| Char { id, born, deleted: None }).collect();
        self.chars.splice(index..index, new);
    }

    /// Tombstone exactly the named characters. A concurrent insertion at a position inside the
    /// old range is not named, so it survives.
    pub fn tombstone(&mut self, ids: &[u64], version: u64) {
        let named: HashSet<u64> = ids.iter().copied().collect();
        for c in &mut self.chars {
            if named.contains(&c.id) && c.deleted.is_none() {
                c.deleted = Some(version);
            }
        }
    }

    /// Replace the whole body: tombstone everything live and append the new sequence.
    pub fn replace(&mut self, ids: &[u64], version: u64) {
        for c in &mut self.chars {
            if c.deleted.is_none() {
                c.deleted = Some(version);
            }
        }
        self.chars.extend(ids.iter().map(|&id| Char { id, born: version, deleted: None }));
    }

    /// The engine offset where a range starting at `right` (or the end) sits, counting visible
    /// characters only.
    pub fn visible_offset_before(&self, right: Option<u64>) -> u32 {
        let mut offset = 0u32;
        for c in &self.chars {
            if Some(c.id) == right {
                break;
            }
            if c.visible_now() {
                offset = offset.saturating_add(1);
            }
        }
        offset
    }

    /// The visible runs covered by `ids` as `(from, to)` engine offsets. A concurrent insertion
    /// inside the named characters splits the run, so the caller deletes each surviving run.
    pub fn visible_runs(&self, ids: &[u64]) -> Vec<(u32, u32)> {
        let named: HashSet<u64> = ids.iter().copied().collect();
        let mut runs = Vec::new();
        let mut offset = 0u32;
        let mut start: Option<u32> = None;
        for c in &self.chars {
            if !c.visible_now() {
                continue;
            }
            if named.contains(&c.id) {
                if start.is_none() {
                    start = Some(offset);
                }
            } else if let Some(from) = start.take() {
                runs.push((from, offset));
            }
            offset = offset.saturating_add(1);
        }
        if let Some(from) = start {
            runs.push((from, offset));
        }
        runs
    }
}

/// The author's coordinate space for one set: the ids visible at its base, then the set's own
/// earlier operations. Offsets are resolved here, so an op is placed against the characters its
/// author saw, while the engine receives the resulting effective offset at the head.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    seq: Vec<Option<u64>>,
}

impl Draft {
    pub fn from_visible(ids: Vec<u64>) -> Self {
        Draft { seq: ids.into_iter().map(Some).collect() }
    }

    /// Insert reserved ids at the authored offset and return the base-visible successor they were
    /// placed before (`None` for the end of the body).
    pub fn insert(&mut self, at: u32, ids: &[u64]) -> Option<u64> {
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
    pub fn span(&self, from: u32, to: u32) -> Vec<u64> {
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
    pub fn replace(&mut self, ids: &[u64]) {
        self.seq = ids.iter().map(|id| Some(*id)).collect();
    }
}

/// Every addressable text body in a document: a shape's own body (including a group's children)
/// and every table cell, keyed the way a step addresses it.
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

/// The `Texts` state an opened document starts from: every current body born at version 0.
pub fn seed_document(document: &Presentation) -> HashMap<BodyKey, Texts> {
    bodies_of(document).into_iter().map(|(key, text)| (key, Texts::seed(&text, 0))).collect()
}

#[cfg(test)]
mod tests {
    use deckcraft_model::{Paragraph, TextBody};

    use super::{Draft, Texts, offset_position, position_offset};

    fn body(paragraphs: &[&str]) -> TextBody {
        TextBody { paragraphs: paragraphs.iter().map(|p| Paragraph::new(p)).collect(), ..Default::default() }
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
    fn a_seeded_body_is_visible_at_its_birth() {
        let texts = Texts::seed("Hello", 0);
        assert_eq!(texts.visible_at(0), vec![0, 1, 2, 3, 4]);
        assert_eq!(texts.visible_at(0), texts.visible_at(1), "nothing was edited, every version sees the seed");
    }

    #[test]
    fn an_insert_lands_before_the_base_successor() {
        let mut texts = Texts::seed("ac", 0);
        let visible = texts.visible_at(0);
        let ids = texts.alloc(1);
        texts.insert_before(visible.get(1).copied(), &ids, 1);
        assert_eq!(texts.visible_at(1), vec![0, 2, 1], "b sits between the base characters, not after c");
    }

    #[test]
    fn a_concurrent_insert_inside_a_tombstoned_range_survives() {
        let mut texts = Texts::seed("abc", 0);
        let visible = texts.visible_at(0);
        let x = texts.alloc(1);
        // A concurrent author typed X between b and c.
        texts.insert_before(visible.get(2).copied(), &x, 1);
        // The other author's base-[0, 3) deletion names a, b and c, never the new X.
        texts.tombstone(&[visible[0], visible[1], visible[2]], 2);
        assert_eq!(texts.visible_at(2), vec![3], "the named characters are gone, the concurrent insert stays");
    }

    #[test]
    fn a_replace_resets_the_visible_sequence() {
        let mut texts = Texts::seed("old", 0);
        let ids = texts.alloc(3);
        texts.replace(&ids, 1);
        assert_eq!(texts.visible_at(1), vec![3, 4, 5]);
        assert_eq!(texts.visible_at(0), vec![0, 1, 2], "the old body is still the version-0 view");
    }

    #[test]
    fn a_draft_resolves_the_authors_offsets_after_its_own_edits() {
        let texts = Texts::seed("Hello", 0);
        let mut draft = Draft::from_visible(texts.visible_at(0));
        let ids = [100u64];
        assert_eq!(draft.insert(0, &ids), Some(0), "A is placed before H");
        assert_eq!(draft.span(0, 1), vec![100], "the author's first character is the insert");
        draft.delete(0, 1);
        assert_eq!(draft.span(0, 1), vec![0], "after the delete the next offset names H again");
    }

    #[test]
    fn a_draft_paste_keeps_order_and_one_anchor() {
        let texts = Texts::seed("abc", 0);
        let mut draft = Draft::from_visible(texts.visible_at(0));
        let ids: Vec<u64> = (10..20).collect();
        let right = draft.insert(1, &ids);
        assert_eq!(right, Some(1), "the anchor is the character the paste lands before");
        assert_eq!(draft.span(0, 4), vec![0, 10, 11, 12], "the pasted ids stay in order after the authored character");
        assert_eq!(draft.span(1, 11), ids, "one splice keeps the whole paste in insertion order");
    }
}
