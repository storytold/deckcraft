//! Whole-body character offsets and the rebase of `TextInsert`/`TextDelete`.
//!
//! An offset is counted inside one text body — a shape's own body — with a paragraph break
//! counting as one character, the same coordinates the branch's `TextInsert`/`TextDelete` use
//! (RFC §4.4). The adapter owns the transform here and delegates the write to the engine, so
//! the CRDT/`Texts` implementation that later arrives behind the seam plugs into this address
//! instead of re-cutting it, and no lock is needed on the text body meanwhile.

use deckcraft_model::TextBody;

use crate::ops::Op;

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
/// one paragraph break before inserting (`crates/model/src/edit.rs`), so an offset advances by the
/// normalized length, not by the typed bytes.
pub fn inserted_len(text: &str) -> usize {
    text.replace("\r\n", "\n").replace('\r', "\n").chars().count()
}

/// Re-express a concurrent insert/delete in the coordinates that follow `prefix` — the same-body
/// operations a set applies before the one being rebased. Without this, a later operation in a
/// batch is compared against a concurrent step in the batch's base coordinates.
pub fn rebase_prior(prior: &Op, prefix: &[Op]) -> Option<Op> {
    let (mut from, mut to) = prior.offsets()?;
    for op in prefix {
        shift(&mut from, op);
        shift(&mut to, op);
    }
    let mut moved = prior.clone();
    moved.set_offsets(from, to);
    Some(moved)
}

/// Move an offset past a journal entry that edited the same body. Insertions at or before the
/// point push it right; a deletion fully before it pulls it left and a point inside a removed
/// range collapses to the range's start. Formatting changes no characters, so it moves no offset.
/// Ties go to the earlier operation, so two people typing at one caret both keep their text.
pub fn shift(point: &mut u32, prior: &Op) {
    match prior {
        Op::TextInsert { at, text, .. } | Op::CellInsert { at, text, .. } => {
            if *at <= *point {
                *point = point.saturating_add(u32::try_from(inserted_len(text)).unwrap_or(u32::MAX));
            }
        }
        Op::TextDelete { from, to, .. } | Op::CellDelete { from, to, .. } => {
            if *to <= *point {
                *point = point.saturating_sub(to.saturating_sub(*from));
            } else if *from < *point {
                *point = *from;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use deckcraft_model::{Paragraph, TextBody};

    use super::{inserted_len, offset_position, position_offset, shift};
    use crate::ShapeKey;
    use crate::ops::Op;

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
    fn a_shift_moves_points_past_the_earlier_edit() {
        let shape = ShapeKey { slide: 0, shape: 0 };
        let mut at = 2;
        shift(&mut at, &Op::TextInsert { shape, at: 1, text: "xy".into() });
        assert_eq!(at, 4, "an insertion before the point pushes it right");
        let mut at = 2;
        shift(&mut at, &Op::TextInsert { shape, at: 3, text: "xy".into() });
        assert_eq!(at, 2, "an insertion after the point leaves it alone");
        let mut at = 5;
        shift(&mut at, &Op::TextDelete { shape, from: 2, to: 4 });
        assert_eq!(at, 3);
        let mut at = 3;
        shift(&mut at, &Op::TextDelete { shape, from: 2, to: 4 });
        assert_eq!(at, 2, "a point inside a removed range collapses to its start");
    }

    #[test]
    fn a_crlf_insert_counts_one_paragraph_break() {
        assert_eq!(inserted_len("a\r\nb"), 3, "CRLF is one break, as the engine writes it");
        assert_eq!(inserted_len("a\rb"), 3, "a lone CR is one break too");
        assert_eq!(inserted_len("ab"), 2);
    }

    #[test]
    fn a_format_step_moves_no_offset() {
        let shape = ShapeKey { slide: 0, shape: 0 };
        let mut from = 2;
        let mut to = 4;
        let format = Op::TextFormat { shape, from: 0, to: 5, format: Default::default() };
        shift(&mut from, &format);
        shift(&mut to, &format);
        assert_eq!((from, to), (2, 4), "formatting changes no characters, so no span moves");
    }
}
