//! Whole-body character offsets and the rebase of `TextInsert`/`TextDelete`.
//!
//! An offset is counted inside one text body — a shape's own body — with a paragraph break
//! counting as one character, the same coordinates the branch's `TextInsert`/`TextDelete` use
//! (RFC §4.4). The adapter owns the transform here and delegates the write to the engine, so
//! the CRDT/`Texts` implementation that later arrives behind the seam plugs into this address
//! instead of re-cutting it, and no lock is needed on the text body meanwhile.

use deckcraft_model::TextBody;

use crate::ops::Op;

/// A paragraph/character position as a whole-body character offset.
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

/// Move an offset past a journal entry that edited the same body. Insertions at or before the
/// point push it right; a deletion fully before it pulls it left and a point inside a removed
/// range collapses to the range's start. Ties go to the earlier operation, so two people typing
/// at one caret both keep their text.
pub fn shift(point: &mut u32, prior: &Op) {
    match prior {
        Op::TextInsert { at, text, .. } => {
            if *at <= *point {
                *point = point.saturating_add(u32::try_from(text.chars().count()).unwrap_or(u32::MAX));
            }
        }
        Op::TextDelete { from, to, .. } => {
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

    use super::{offset_position, position_offset, shift};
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
}
