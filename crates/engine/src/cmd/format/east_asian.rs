//! Whether a picked font also becomes a run's East Asian typeface.
//!
//! A run names a typeface per script, and Korean, Japanese and Chinese text draws in `a:ea`. Setting
//! only `a:latin` leaves that text in the typeface it had. With `followEastAsia` the family becomes
//! `a:ea` as well when it draws the selected East Asian text, so the text never loses a typeface
//! that draws it to one that doesn't.

use std::collections::BTreeMap;

use deckcraft_fonts::script::{ScriptTag, script_of, slot_of_script};
use deckcraft_fonts::{FontDb, FontSlot};

use super::{Result, Session, ShapeKind, Value, bad, ed};

/// A Han ideograph, a Hangul syllable and a hiragana, for a selection with no East Asian text.
const LETTERS: [char; 3] = ['\u{4E2D}', '\u{AC00}', '\u{3042}'];

/// The East Asian typeface `p`'s `followEastAsia` gives with `family`.
pub(super) fn followed(s: &Session, p: &Value, command: &str, family: &str) -> Result<Option<String>> {
    match p.get("followEastAsia") {
        None | Some(Value::Null | Value::Bool(false)) => return Ok(None),
        Some(Value::Bool(true)) => {}
        Some(v) => return Err(bad(command, format!("`followEastAsia` must be a bool: {v}"))),
    }
    // A family that is not available draws nothing itself; its stand-in is not what was picked.
    let db = FontDb::global();
    if !db.has_family(family) {
        return Ok(None);
    }
    let face = db.face(family, "Regular");
    Ok(draws_east_asian(&selected_text(s)?, &|c| face.covers(c)).then(|| family.to_string()))
}

/// Whether a face draws the East Asian part of `text`: most characters of every script in it. Most,
/// because one rare ideograph should not keep the family from the rest. Without East Asian text, any
/// of [`LETTERS`] will do.
fn draws_east_asian(text: &str, draws: &dyn Fn(char) -> bool) -> bool {
    let mut scripts: BTreeMap<ScriptTag, (usize, usize)> = BTreeMap::new();
    for c in text.chars() {
        if let Some(script) = script_of(c).filter(|script| slot_of_script(*script) == FontSlot::EastAsian) {
            let (all, drawn) = scripts.entry(script).or_default();
            *all += 1;
            *drawn += usize::from(draws(c));
        }
    }
    if scripts.is_empty() {
        return LETTERS.iter().any(|c| draws(*c));
    }
    scripts.values().all(|(all, drawn)| drawn * 2 > *all)
}

/// The text a format command changes: the edited range, or all text of the selected shapes and cells.
fn selected_text(s: &Session) -> Result<String> {
    let st = s.doc()?;
    if let Some(t) = &st.selection.text {
        let (a, b) = crate::cmd::text::format_range(st, t);
        return Ok(crate::cmd::text::body_of(st, t).map(|body| ed::text_range(body, a, b)).unwrap_or_default());
    }
    let mut text = String::new();
    let mut add = |body| text.push_str(&ed::text_range(body, (0, 0), (usize::MAX, usize::MAX)));
    for sh in st.selected_shapes() {
        if let ShapeKind::Table(t) = &sh.kind {
            let range = crate::cmd::table::selected_range(st.selection.cells, sh.id, t);
            for (r, row) in t.rows.iter().enumerate() {
                for (c, cell) in row.cells.iter().enumerate() {
                    if crate::cmd::table::in_range(range, r, c) {
                        add(&cell.text);
                    }
                }
            }
        } else if let Some(body) = &sh.text {
            add(body);
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_face_must_draw_every_east_asian_script_in_the_text() {
        let draws = |text: &str, drawn: &str| draws_east_asian(text, &|c| drawn.contains(c));
        assert!(draws("한글 Text", "한글"));
        assert!(!draws("한글 Text", "Text"), "a Latin face");
        assert!(!draws("한글", "中あ"), "a Japanese face without Hangul");
        assert!(!draws("한글한글 中", "한글"), "the Han part would lose its typeface");
        assert!(draws("中文字體龘", "中文字體"), "one rare ideograph");
        assert!(draws("Text", "가"), "no East Asian text yet: what is typed next");
        assert!(!draws("Text", "Text"));
    }

    /// The first run's East Asian typeface after `command` runs on `text`, which names one of its own
    /// as a deck from another app does.
    fn after(text: &str, command: &str, params: Value) -> Result<String> {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"}))?;
        s.execute("insert.textBox", &json!({"rect": [10, 10, 300, 50], "text": text}))?;
        s.execute("text.exit", &json!({}))?;
        s.execute("format.font", &json!({"family": "Lato", "eastAsia": "Old"}))?;
        s.execute(command, &params)?;
        let shapes = s.doc()?.selected_shapes();
        Ok(shapes[0].text.as_ref().unwrap().paragraphs[0].runs[0].props.font_ea.clone().unwrap())
    }

    #[test]
    fn a_picked_family_becomes_the_typeface_of_east_asian_text_it_draws() {
        for (family, text, other) in [
            ("NanumGothic", "한국어 글꼴", None),
            ("BIZ UDPGothic", "日本語のフォント", Some("한국어 글꼴")),
            ("Noto Sans CJK SC", "简体中文字体", None),
            ("Noto Sans CJK SC", "繁體中文字體", None),
        ] {
            if !FontDb::global().has_family(family) {
                assert!(option_env!("CRAFT_FONTS_REQUIRED").is_none(), "CRAFT_FONTS_REQUIRED must embed {family}");
                continue;
            }
            for command in ["format.font", "format.fontDialog"] {
                let follow = json!({"family": family, "followEastAsia": true});
                assert_eq!(after(text, command, follow.clone()).unwrap(), family, "{command}: {text}");
                assert_eq!(after(text, command, json!({"family": family})).unwrap(), "Old", "{command} must be asked");
                assert_eq!(after(text, command, json!({"family": "Inter", "followEastAsia": true})).unwrap(), "Old", "{command}: a Latin family");
                if let Some(other) = other {
                    assert_eq!(after(other, command, follow).unwrap(), "Old", "{command}: {family} on {other}");
                }
            }
            let explicit = json!({"family": family, "eastAsia": "Other", "followEastAsia": true});
            assert_eq!(after(text, "format.font", explicit).unwrap(), "Other", "an explicit typeface wins");
        }
        for command in ["format.font", "format.fontDialog"] {
            assert!(after("한국어", command, json!({"family": "Lato", "followEastAsia": "yes"})).is_err());
        }
    }
}
