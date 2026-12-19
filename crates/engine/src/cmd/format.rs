//! Home ▸ Font and Paragraph, Format menu: character, paragraph and text box formatting, and
//! the Format Painter.

use deckcraft_model::edit as ed;
use deckcraft_model::resolve;
use deckcraft_model::text::{Align, Anchor, AutoFit, Bullet, Caps, ParaProps, RunProps, Spacing, Strike, TabStop, TextBody, TextDir};
use deckcraft_model::{ColorRef, ColorTransform, Effects, Fill, Line, SchemeSlot, Shape, ShapeKind};
use serde_json::{Value, json};
use std::sync::Arc;

use super::text::{format_body, format_para, format_run, format_run_levels, format_run_resolved};
use super::{
    CommandSpec, always, bad, base64_decode, bool_or, bool_param, cmd, color_param, edit_shapes, f64_or, f64_param, has_doc, has_text,
    has_text_or_shapes, ids_param, ok, require_any, str_param,
};
use crate::{DocState, Result, Session};
use deckcraft_model::ShapeId;

mod font;
mod painter;
mod paragraph;
mod ruler;
mod text_effects;

pub use font::SIZES;
use font::{
    bold, caps, clear, color, font, font_dialog, grow, highlight, italic, language, language_all, shrink, size, spacing, strike, subscript,
    superscript, text_transparency, underline,
};
pub use painter::Painted;
pub(crate) use painter::apply_painted;
use painter::{font_add, font_rescan, painter_apply, painter_enabled, painter_pick, state};
// PLAN: assumed paragraph::PARAGRAPH_PT_RANGE: RangeInclusive<f64> (dialogs-w8)
// PLAN: assumed paragraph::COLUMN_COUNT_RANGE: RangeInclusive<u32> (dialogs-w8)
pub use paragraph::{COLUMN_COUNT_RANGE, PARAGRAPH_PT_RANGE};
use paragraph::{
    align, align_to, anchor, autofit, bullets, columns, direction, level, line_spacing, margins, numbering, paragraph, paragraph_dialog, rtl, wrap,
};
use ruler::{ruler, tabs};
use text_effects::{case, text_outline, text_outline_width, text_shadow, text_warp};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "font.add", "Add Font", [], None, "{data: base64 TTF/OTF/TTC} → {faces} added for this session", always, font_add),
        cmd!(noundo "font.rescan", "Rescan Installed Fonts", ["Home", "Font"], None, "{} → {faces, families} (fonts installed since start-up)", always, font_rescan),
        cmd!("format.bold", "Bold", ["Home", "Font"], Some("Cmd+B"), "{on?: bool}", has_text_or_shapes, bold),
        cmd!("format.italic", "Italic", ["Home", "Font"], Some("Cmd+I"), "{on?: bool}", has_text_or_shapes, italic),
        cmd!(
            "format.underline",
            "Underline",
            ["Home", "Font"],
            Some("Cmd+U"),
            "{on?: bool, style?: sng|dbl|heavy|dotted|dash|wavy}",
            has_text_or_shapes,
            underline
        ),
        cmd!(
            "format.strikethrough",
            "Strikethrough",
            ["Home", "Font"],
            Some("Cmd+Shift+X"),
            "{on?: bool, double?: bool}",
            has_text_or_shapes,
            strike
        ),
        cmd!("format.superscript", "Superscript", ["Home", "Font"], Some("Cmd+Shift+="), "{on?: bool}", has_text_or_shapes, superscript),
        cmd!("format.subscript", "Subscript", ["Home", "Font"], Some("Cmd+="), "{on?: bool}", has_text_or_shapes, subscript),
        cmd!(
            "format.font",
            "Font",
            ["Home", "Font"],
            None,
            "{family, eastAsia?: family, complexScript?: family} — `family` is the Latin typeface (`a:latin`); the other two set the East Asian (`a:ea`) and complex-script (`a:cs`) typefaces, which are left alone when not given",
            has_text_or_shapes,
            font
        ),
        cmd!("format.size", "Font Size", ["Home", "Font"], None, "{size: pt}", has_text_or_shapes, size),
        cmd!("format.grow", "Increase Font Size", ["Home", "Font"], Some("Cmd+Shift+."), "{}", has_text_or_shapes, grow),
        cmd!("format.shrink", "Decrease Font Size", ["Home", "Font"], Some("Cmd+Shift+,"), "{}", has_text_or_shapes, shrink),
        cmd!("format.color", "Font Color", ["Home", "Font"], None, "{color: #RRGGBB|accent1..6|tx1…|{scheme, lumMod…}}", has_text_or_shapes, color),
        cmd!(
            "format.textTransparency",
            "Text Transparency",
            ["Shape Format", "Decorative Text Styles"],
            None,
            "{value: 0..1} — 0 opaque, 1 invisible; keeps the text's colour (inherited colours included)",
            has_text_or_shapes,
            text_transparency
        ),
        cmd!(
            "format.language",
            "Language",
            ["Review", "Language"],
            None,
            "{lang?, noProof?: bool} (proofing language of the selected text, and Do Not Check Spelling)",
            has_text_or_shapes,
            language
        ),
        cmd!(
            "format.languageAll",
            "Language for All Text",
            ["Review", "Language"],
            None,
            "{lang?, noProof?: bool} (proofing language of every text in the presentation: slides, tables, notes, masters and layouts, and the default for new text; one undo step)",
            has_doc,
            language_all
        ),
        cmd!("format.highlight", "Text Highlight Color", ["Home", "Font"], None, "{color? (absent = none)}", has_text_or_shapes, highlight),
        cmd!(
            "format.case",
            "Change Case",
            ["Home", "Font"],
            Some("Shift+F3"),
            "{mode?: cycle|sentence|lower|upper|title|toggle} — cycle (Shift+F3, the default) goes lowercase → Capitalize Each Word → UPPERCASE; a caret in a word changes that word",
            has_text_or_shapes,
            case
        ),
        cmd!("format.caps", "Caps", [], None, "{caps: none|small|all}", has_text_or_shapes, caps),
        cmd!(
            "format.spacing",
            "Character Spacing",
            ["Home", "Font"],
            None,
            "{pt} (veryTight -3, tight -1.5, normal 0, loose 3, veryLoose 6)",
            has_text_or_shapes,
            spacing
        ),
        cmd!("format.clear", "Clear All Formatting", ["Home", "Font"], Some("Cmd+Space"), "{}", has_text_or_shapes, clear),
        cmd!(
            "format.fontDialog",
            "Font…",
            ["Home", "Font"],
            Some("Cmd+T"),
            "{family?, size?: pt, bold?: bool, italic?: bool, underline?: none|sng|dbl|heavy|dotted|dash|wavy, color?, strike?: none|sng|dbl, baseline?: none|super|sub|<fraction>, caps?: none|small|all, spacing?: pt} — with none of these, opens the Font dialog",
            has_text_or_shapes,
            font_dialog
        ),
        cmd!(
            "format.textShadow",
            "Text Shadow",
            ["Home", "Font"],
            None,
            "{on?: bool} toggles the outer text shadow; {transparency: 0..1} adjusts an existing shadow's transparency without changing its colour",
            has_text_or_shapes,
            text_shadow
        ),
        cmd!(
            "format.textOutline",
            "Text Outline",
            ["Shape Format", "Decorative Text Styles"],
            None,
            "{color?, width?: pt} (no color = none)",
            has_text_or_shapes,
            text_outline
        ),
        cmd!(
            "format.textOutlineWidth",
            "Text Outline Width",
            ["Shape Format", "Decorative Text Styles"],
            None,
            "{width: 0.25..100 pt} changes the width of an existing text outline without changing its colour",
            has_text_or_shapes,
            text_outline_width
        ),
        cmd!(
            "format.textWarp",
            "Text Transform",
            ["Shape Format", "Decorative Text Styles"],
            None,
            "{preset: a prstTxWarp name or none, adj?: [finite raw guide values, at most 8]} — none clears the transform; omitted adj uses the preset's defaults",
            has_text_or_shapes,
            text_warp
        ),
        cmd!(
            "format.align",
            "Align",
            ["Home", "Paragraph"],
            None,
            "{align: left|center|right|justify|justifyLow|distributed}",
            has_text_or_shapes,
            align
        ),
        cmd!(
            "format.rtl",
            "Right-to-Left Text Direction",
            ["Home", "Paragraph"],
            None,
            "{on?: bool} (off = left-to-right; switching mirrors left/right alignment)",
            has_text_or_shapes,
            rtl
        ),
        cmd!("format.alignLeft", "Align Left", ["Home", "Paragraph"], Some("Cmd+L"), "{}", has_text_or_shapes, |s, _| align_to(s, Align::Left)),
        cmd!("format.alignCenter", "Center", ["Home", "Paragraph"], Some("Cmd+E"), "{}", has_text_or_shapes, |s, _| align_to(s, Align::Center)),
        cmd!("format.alignRight", "Align Right", ["Home", "Paragraph"], Some("Cmd+R"), "{}", has_text_or_shapes, |s, _| align_to(s, Align::Right)),
        cmd!("format.justify", "Justify", ["Home", "Paragraph"], Some("Cmd+J"), "{}", has_text_or_shapes, |s, _| align_to(s, Align::Justify)),
        cmd!(
            "format.bullets",
            "Bullets",
            ["Home", "Paragraph"],
            None,
            "{on?: bool, char?: •|○|■|□|◆|➢|✓|–, color?, size?: % of text}",
            has_text_or_shapes,
            bullets
        ),
        cmd!(
            "format.numbering",
            "Numbering",
            ["Home", "Paragraph"],
            None,
            "{on?: bool, scheme?: arabicPeriod|arabicParenR|romanUcPeriod|romanLcPeriod|alphaUcPeriod|alphaLcParenR|alphaLcPeriod, start?: n (a numbered paragraph whose start differs from that of the last numbered paragraph at its level begins a new run of numbers at n, as PowerPoint's Start at does), color?, size?: % of text}",
            has_text_or_shapes,
            numbering
        ),
        cmd!("format.indent", "Increase List Level", ["Home", "Paragraph"], Some("Tab"), "{}", has_text_or_shapes, |s, _| level(s, 1)),
        cmd!("format.outdent", "Decrease List Level", ["Home", "Paragraph"], Some("Shift+Tab"), "{}", has_text_or_shapes, |s, _| level(s, -1)),
        cmd!(
            "format.lineSpacing",
            "Line Spacing",
            ["Home", "Paragraph"],
            None,
            "{lines?: 1.0|1.5|2.0…, pt?: exactly}",
            has_text_or_shapes,
            line_spacing
        ),
        cmd!(
            "format.paragraph",
            "Paragraph…",
            ["Format"],
            None,
            "{align?, indentLeft?: pt, indentFirst?: pt (negative = hanging), spaceBefore?: pt, spaceAfter?: pt, lineSpacing?: lines, lineSpacingPt?: pt} (at least one key)",
            has_text_or_shapes,
            paragraph
        ),
        cmd!(query "format.ruler", "Ruler", [], None, "{} → {x, y, width, rotated, marginLeft, indent, tabs: [{pos, align}], defaultTab} for the paragraph with the caret (x, y: the text area's top-left in slide pt)", has_text, ruler),
        cmd!(
            "format.paragraphDialog",
            "Paragraph…",
            ["Home", "Paragraph"],
            None,
            "{align?: left|center|right|justify|justLow|distributed, indentLeft?: pt, indentRight?: pt, special?: none|first|hanging, specialBy?: pt, indentFirst?: pt, spaceBefore?: pt, spaceAfter?: pt, spaceBeforeKind?: pts|pct, spaceAfterKind?: pts|pct, lineSpacing?: lines, lineSpacingPt?: pt} — with none of these, opens the Paragraph dialog",
            has_text_or_shapes,
            paragraph_dialog
        ),
        cmd!(
            "format.tabs",
            "Tabs…",
            ["Home", "Paragraph"],
            None,
            "{set?: [{pos, align?}] (replaces all), add?: {pos, align?: l|ctr|r|dec}, move?: {from, to}, remove?: pos, clear?: bool, defaultTab?: pt} on the selected paragraphs; with none of them, opens the Tabs dialog (pos in pt from the text area's left)",
            has_text_or_shapes,
            tabs
        ),
        cmd!("format.anchor", "Align Text", ["Home", "Paragraph"], None, "{anchor: top|middle|bottom}", has_text_or_shapes, anchor),
        cmd!(
            "format.direction",
            "Text Direction",
            ["Home", "Paragraph"],
            None,
            "{dir: horizontal|rotate90|rotate270|stacked}",
            has_text_or_shapes,
            direction
        ),
        cmd!(
            "format.columns",
            "Columns",
            ["Home", "Paragraph"],
            None,
            "{count?: 1-16, spacing?: pt between columns}; a key left out keeps the shape's value, and with neither the Columns dialog opens",
            has_text_or_shapes,
            columns
        ),
        cmd!("format.autofit", "Autofit", ["Format Shape", "Text Box"], None, "{mode: none|shrink|resize}", has_text_or_shapes, autofit),
        cmd!("format.wrap", "Wrap Text in Shape", ["Format Shape", "Text Box"], None, "{on: bool}", has_text_or_shapes, wrap),
        cmd!(
            "format.margins",
            "Text Box Margins",
            ["Format Shape", "Text Box"],
            None,
            "{left?: pt, top?: pt, right?: pt, bottom?: pt} (at least one key)",
            has_text_or_shapes,
            margins
        ),
        cmd!(noundo "format.painter", "Format Painter", ["Home", "Clipboard"], Some("Cmd+Shift+C"), "{sticky?: bool, on?: bool}", painter_enabled, painter_pick),
        cmd!(
            "format.painterApply",
            "Paste Formatting",
            [],
            Some("Cmd+Shift+V"),
            "{ids?, slide?: zero-based index (requires ids; defaults to current slide)}",
            has_text_or_shapes,
            painter_apply
        ),
        cmd!(query "format.state", "Formatting State", [], None, "{} → the effective formatting at the selection (font, size, bold, …)", has_doc, state),
    ]
}

fn on_param(p: &Value, current: Option<bool>) -> bool {
    bool_param(p, "on").unwrap_or(!current.unwrap_or(false))
}

/// The body read for a selected shape with no text edit open: a table's first selected cell
/// (the whole table without a cell range: its first cell), else the shape's own text.
/// `current_run` and `current_para` share it so run and paragraph state come from the same
/// body (#2643).
fn selected_body<'a>(st: &'a DocState, sh: &'a Shape) -> Option<&'a TextBody> {
    match &sh.kind {
        ShapeKind::Table(tb) => {
            let first = super::table::selected_range(st.selection.cells, sh.id, tb).map_or((0, 0), |(a, _)| a);
            tb.cell(first.0, first.1).map(|c| &c.text)
        }
        _ => sh.text.as_ref(),
    }
}

/// The effective run props at the selection (first selected run).
fn current_run(s: &Session) -> RunProps {
    let Ok(st) = s.doc() else { return RunProps::default() };
    let ctx = super::text::ctx_for(&st.doc, &st.selection);
    let (shape, para, run) = match &st.selection.text {
        Some(t) => {
            let Some(body) = super::text::body_of(st, t) else { return RunProps::default() };
            let a = t.ordered().0;
            let rp = if t.is_range() { ed::props_at(body, (a.0, a.1 + 1)) } else { ed::props_at(body, a) };
            let para = body.paragraphs.get(a.0).cloned().unwrap_or_default();
            (st.shape(t.shape).cloned().unwrap_or_default(), para, rp)
        }
        None => {
            let Some(sh) = st.selected_shapes().first().map(|x| (*x).clone()) else { return RunProps::default() };
            let body = selected_body(st, &sh);
            let para = body.and_then(|t| t.paragraphs.first().cloned()).unwrap_or_default();
            let rp = para.runs.first().map(|r| r.props.clone()).unwrap_or_else(|| para.end_props.clone());
            (sh, para, rp)
        }
    };
    match ctx {
        Some(c) => resolve::run(&c, &shape, &para, &run),
        None => run,
    }
}

fn current_para(s: &Session) -> ParaProps {
    let Ok(st) = s.doc() else { return ParaProps::default() };
    let ctx = super::text::ctx_for(&st.doc, &st.selection);
    let (shape, para) = match &st.selection.text {
        Some(t) => {
            let para = super::text::body_of(st, t).and_then(|b| b.paragraphs.get(t.caret.0).cloned()).unwrap_or_default();
            (st.shape(t.shape).cloned().unwrap_or_default(), para)
        }
        None => {
            let Some(sh) = st.selected_shapes().first().map(|x| (*x).clone()) else { return ParaProps::default() };
            let para = selected_body(st, &sh).and_then(|t| t.paragraphs.first().cloned()).unwrap_or_default();
            (sh, para)
        }
    };
    match ctx {
        Some(c) => resolve::para(&c, &shape, &para),
        None => para.props,
    }
}

#[cfg(test)]
#[path = "ruler_tests.rs"]
mod ruler_tests;

#[cfg(test)]
mod tests {
    use deckcraft_model::text::{Align, Caps, ParaProps, Spacing, Strike};
    use deckcraft_model::{ColorBase, Fill, SchemeSlot};
    use serde_json::json;

    use super::*;
    use crate::{Session, UiRequest};

    #[test]
    fn an_armed_format_painter_can_disarm_without_a_source_but_cannot_rearm() -> crate::Result<()> {
        let mut s = Session::with_new();
        s.execute("shape.insert", &json!({"preset": "rect"}))?;
        s.execute("format.painter", &json!({"sticky": true}))?;
        s.select(|_, sel| {
            sel.shapes.clear();
            sel.text = None;
        })?;
        assert!(s.execute("format.painter", &json!({})).is_err());
        assert!(s.painter.is_some(), "a refused pick keeps the armed painter available to disarm");
        s.execute("format.painter", &json!({"on": false}))?;
        assert!(s.painter.is_none());
        assert!(s.execute("format.painter", &json!({})).is_err());
        assert!(s.painter.is_none());
        Ok(())
    }

    fn shape() -> Session {
        let mut s = Session::with_new();
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 240.0, 80.0], "text": "Hello"})).unwrap();
        s
    }

    fn props(s: &Session) -> RunProps {
        s.doc()
            .unwrap()
            .selected_shapes()
            .first()
            .and_then(|sh| sh.text.as_ref())
            .and_then(|t| t.paragraphs.first())
            .and_then(|p| p.runs.first())
            .unwrap()
            .props
            .clone()
    }

    /// #2643: with a table selected (no text edit open), `format.state` reports the first
    /// selected cell's paragraph formatting, not the table shape's (empty) text.
    #[test]
    fn state_reads_paragraph_state_from_the_selected_table_cell() -> crate::Result<()> {
        let mut s = Session::with_new();
        let id = s.execute(
            "insert.table",
            &json!({"rows": 2, "cols": 2, "rect": [100.0, 100.0, 200.0, 80.0], "data": [["Alpha", "Beta"], ["Gamma", "Delta"]]}),
        )?["id"]
            .clone();
        s.execute("text.edit", &json!({"id": id, "cell": [0, 0]}))?;
        s.execute("text.selectAll", &json!({}))?;
        s.execute("format.paragraph", &json!({"align": "center"}))?;
        s.execute("format.bold", &json!({"on": true}))?;
        s.execute("text.exit", &json!({}))?;
        let state = s.execute("format.state", &json!({}))?;
        assert_eq!(state["align"], json!("ctr"), "paragraph state comes from the cell, not the table shape");
        assert_eq!(state["bold"], json!(true), "run state already read the cell");
        Ok(())
    }

    #[test]
    fn text_effect_controls_materialize_inherited_values_and_replace_all_alpha_transforms() -> crate::Result<()> {
        let mut s = shape();
        s.execute("format.textOutline", &json!({"color": "#336699"}))?;
        s.execute("format.textShadow", &json!({"on": true}))?;
        {
            let st = s.doc_mut()?;
            let selection = st.selection.clone();
            let doc = Arc::make_mut(&mut st.doc);
            let shapes = crate::shapes_mut(doc, &selection).ok_or_else(|| crate::EngineError::Other("selected slide has no shapes".into()))?;
            let sh = deckcraft_model::find_shape_mut(shapes, selection.shapes[0])
                .ok_or_else(|| crate::EngineError::Other("selected shape disappeared".into()))?;
            let para = sh
                .text
                .as_mut()
                .and_then(|body| body.paragraphs.first_mut())
                .ok_or_else(|| crate::EngineError::Other("shape has no text paragraph".into()))?;
            para.def_props.outline = para.runs.first_mut().and_then(|run| run.props.outline.take());
            para.def_props.shadow = para.runs.first_mut().and_then(|run| run.props.shadow.take());
            if let Some(shadow) = para.def_props.shadow.as_mut() {
                shadow.color.mods.extend([ColorTransform::AlphaMod(50_000), ColorTransform::LumMod(75_000), ColorTransform::AlphaOff(10_000)]);
            }
            para.runs[0].props.bold = Some(true);
        }
        s.execute("format.textOutlineWidth", &json!({"width": 5.25}))?;
        s.execute("format.textShadow", &json!({"transparency": 0.0}))?;
        let run = props(&s);
        assert_eq!(run.outline.as_ref().and_then(|line| line.width), Some(5.25));
        assert_eq!(run.shadow.as_ref().map(|shadow| shadow.color.alpha()), Some(1.0));
        assert!(run.shadow.as_ref().is_some_and(|shadow| {
            shadow.color.mods.iter().all(|m| !matches!(m, ColorTransform::Alpha(_) | ColorTransform::AlphaMod(_) | ColorTransform::AlphaOff(_)))
        }));
        assert!(run.shadow.as_ref().is_some_and(|shadow| shadow.color.mods.contains(&ColorTransform::LumMod(75_000))));
        assert_eq!(run.bold, Some(true), "unrelated run properties survive materialization");
        Ok(())
    }

    #[test]
    fn resolved_text_effect_formatting_handles_notes_without_a_shape() -> crate::Result<()> {
        let mut s = Session::with_new();
        s.execute("text.edit", &json!({"notes": true}))?;
        s.execute("text.insert", &json!({"text": "Speaker note"}))?;
        s.execute("text.selectAll", &json!({}))?;
        s.execute("format.textShadow", &json!({"on": true}))?;
        s.execute("format.textShadow", &json!({"transparency": 0.35}))?;
        let state = s.doc()?;
        let note = state
            .current_slide()
            .and_then(|slide| slide.notes.paragraphs.first())
            .and_then(|para| para.runs.first())
            .ok_or_else(|| crate::EngineError::Other("note text was not retained".into()))?;
        assert_eq!(note.text, "Speaker note");
        assert_eq!(note.props.shadow.as_ref().map(|shadow| shadow.color.alpha()), Some(0.65));
        assert!(state.selection.text.as_ref().is_some_and(|selection| selection.notes));
        Ok(())
    }

    #[test]
    fn resolved_text_effect_formatting_materializes_an_empty_caret_body() -> crate::Result<()> {
        let mut s = Session::with_new();
        s.execute("text.edit", &json!({"notes": true}))?;
        s.execute("format.textOutlineWidth", &json!({"width": 2.5}))?;
        let state = s.doc()?;
        let notes = &state.current_slide().ok_or_else(|| crate::EngineError::Other("slide is missing".into()))?.notes;
        assert_eq!(notes.paragraphs.len(), 1);
        assert!(notes.paragraphs[0].runs.is_empty());
        assert!(state.selection.text.as_ref().is_some_and(|selection| selection.notes));
        Ok(())
    }

    #[test]
    fn resolved_text_effect_range_leaves_cross_paragraph_endpoint_untouched() -> crate::Result<()> {
        let mut s = shape();
        s.execute("format.textShadow", &json!({"on": true}))?;
        let id = s.doc()?.selection.shapes[0];
        {
            let st = s.doc_mut()?;
            let selection = st.selection.clone();
            let doc = Arc::make_mut(&mut st.doc);
            let shapes = crate::shapes_mut(doc, &selection).ok_or_else(|| crate::EngineError::Other("selected slide has no shapes".into()))?;
            let sh = deckcraft_model::find_shape_mut(shapes, id).ok_or_else(|| crate::EngineError::Other("selected shape disappeared".into()))?;
            let body = sh.text.as_mut().ok_or_else(|| crate::EngineError::Other("shape text is missing".into()))?;
            body.paragraphs.push(deckcraft_model::text::Paragraph::new("Next"));
            let shadow = body.paragraphs[0].runs[0].props.shadow.clone().ok_or_else(|| crate::EngineError::Other("shadow is missing".into()))?;
            body.paragraphs[1].end_props.shadow = Some(shadow);
            if let Some(shadow) = body.paragraphs[1].end_props.shadow.as_mut() {
                super::font::with_transparency(&mut shadow.color, 0.4);
            }
        }
        s.execute("text.edit", &json!({"id": id, "at": [0, 0]}))?;
        s.select(|_, selection| {
            if let Some(text) = selection.text.as_mut() {
                text.anchor = (0, 0);
                text.caret = (1, 0);
            }
        })?;
        s.execute("format.textShadow", &json!({"transparency": 0.2}))?;
        let st = s.doc()?;
        let body = st.shape(id).and_then(|shape| shape.text.as_ref()).ok_or_else(|| crate::EngineError::Other("shape text is missing".into()))?;
        assert_eq!(body.paragraphs[0].runs[0].props.shadow.as_ref().map(|shadow| shadow.color.alpha()), Some(0.8));
        assert_eq!(body.paragraphs[0].end_props.shadow.as_ref().map(|shadow| shadow.color.alpha()), Some(0.8));
        assert!(body.paragraphs[1].runs[0].props.shadow.is_none(), "the paragraph beginning at the exclusive endpoint stays untouched");
        assert_eq!(body.paragraphs[1].end_props.shadow.as_ref().map(|shadow| shadow.color.alpha()), Some(0.6));
        Ok(())
    }

    #[test]
    fn resolved_text_effect_uses_table_cell_list_style() -> crate::Result<()> {
        let mut s = Session::with_new();
        let id = s.execute("insert.table", &json!({"rows": 1, "cols": 2, "rect": [100.0, 100.0, 200.0, 80.0], "data": [["Left", "Right"]]}))?["id"]
            .clone();
        s.execute("text.edit", &json!({"id": id, "cell": [0, 1]}))?;
        s.execute("text.selectAll", &json!({}))?;
        s.execute("format.textShadow", &json!({"on": true}))?;
        let shape_id = s.doc()?.selection.shapes[0];
        {
            let st = s.doc_mut()?;
            let selection = st.selection.clone();
            let doc = Arc::make_mut(&mut st.doc);
            let shapes = crate::shapes_mut(doc, &selection).ok_or_else(|| crate::EngineError::Other("selected slide has no table".into()))?;
            let sh = deckcraft_model::find_shape_mut(shapes, shape_id).ok_or_else(|| crate::EngineError::Other("table disappeared".into()))?;
            let deckcraft_model::ShapeKind::Table(table) = &mut sh.kind else {
                return Err(crate::EngineError::Other("selection is not a table".into()));
            };
            let cell = &mut table.cell_mut(0, 1).ok_or_else(|| crate::EngineError::Other("selected cell disappeared".into()))?.text;
            let shadow = cell.paragraphs[0].runs[0].props.shadow.take().ok_or_else(|| crate::EngineError::Other("shadow is missing".into()))?;
            let mut level = cell.list_style.level(0).cloned().unwrap_or_default();
            level.run.shadow = Some(shadow);
            cell.list_style.set(0, level);
        }
        s.execute("format.textShadow", &json!({"transparency": 0.25}))?;
        let st = s.doc()?;
        let sh = st.shape(shape_id).ok_or_else(|| crate::EngineError::Other("table disappeared".into()))?;
        let deckcraft_model::ShapeKind::Table(table) = &sh.kind else { return Err(crate::EngineError::Other("selection is not a table".into())) };
        let run = table
            .cell(0, 1)
            .and_then(|cell| cell.text.paragraphs.first())
            .and_then(|para| para.runs.first())
            .ok_or_else(|| crate::EngineError::Other("cell text disappeared".into()))?;
        assert_eq!(run.props.shadow.as_ref().map(|shadow| shadow.color.alpha()), Some(0.75));
        Ok(())
    }

    #[test]
    fn resolved_text_effect_updates_selected_placeholder_list_level() -> crate::Result<()> {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Title", "body": "Body"}))?;
        let (layout_index, placeholder_id) = {
            let st = s.doc()?;
            let layout = st.doc.masters[0]
                .layouts
                .iter()
                .enumerate()
                .find(|(_, layout)| layout.shapes.iter().any(|shape| shape.ph.is_some() && shape.text.is_some()))
                .ok_or_else(|| crate::EngineError::Other("no text placeholder layout is available".into()))?;
            let id = layout
                .1
                .shapes
                .iter()
                .find(|shape| shape.ph.is_some() && shape.text.is_some())
                .map(|shape| shape.id)
                .ok_or_else(|| crate::EngineError::Other("no text placeholder is available".into()))?;
            (layout.0, id)
        };
        s.select(|_, selection| {
            selection.target = crate::Target::Layout { master: 0, layout: layout_index };
            selection.shapes = vec![placeholder_id];
            selection.text = None;
        })?;
        s.execute("format.textOutline", &json!({"color": "#336699"}))?;
        s.execute("format.textOutlineWidth", &json!({"width": 6.5}))?;
        let st = s.doc()?;
        let layout = &st.doc.masters[0].layouts[layout_index];
        let placeholder = layout
            .shapes
            .iter()
            .find(|shape| shape.id == placeholder_id)
            .ok_or_else(|| crate::EngineError::Other("placeholder disappeared".into()))?;
        let outline = placeholder.text.as_ref().and_then(|body| body.list_style.level(0)).and_then(|style| style.run.outline.as_ref());
        assert_eq!(outline.and_then(|line| line.width), Some(6.5));
        Ok(())
    }

    #[test]
    fn font_dialog_applies_character_formatting_in_one_undo() {
        let mut s = shape();
        let before = s.doc().unwrap().history.undo.len();
        s.execute(
            "format.fontDialog",
            &json!({
                "family": "Liberation Serif",
                "size": 28,
                "bold": true,
                "italic": false,
                "underline": "wavy",
                "color": "#112233",
                "strike": "dbl",
                "baseline": "super",
                "caps": "small",
                "spacing": 3
            }),
        )
        .unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Font…");
        let r = props(&s);
        assert_eq!(r.font.as_deref(), Some("Liberation Serif"));
        assert_eq!(r.size, Some(28.0));
        assert_eq!(r.bold, Some(true));
        assert_eq!(r.italic, Some(false));
        assert_eq!(r.underline.as_deref(), Some("wavy"));
        assert!(matches!(r.fill, Some(Fill::Solid { color }) if matches!(color.base, ColorBase::Rgb { .. })));
        assert_eq!(r.strike, Some(Strike::Double));
        assert_eq!(r.baseline, Some(0.3));
        assert_eq!(r.caps, Some(Caps::Small));
        assert_eq!(r.spacing, Some(3.0));
        s.execute("edit.undo", &json!({})).unwrap();
        let r = props(&s);
        assert!(r.font.is_none() && r.size.is_none() && r.bold.is_none() && r.underline.is_none() && r.fill.is_none());
        assert_eq!(r.strike, None);
        assert_eq!(r.caps, None);
    }

    #[test]
    fn font_dialog_changes_only_the_fields_it_is_given() {
        let mut s = shape();
        s.execute("format.bold", &json!({"on": true})).unwrap();
        s.execute("format.fontDialog", &json!({"size": 22, "color": {"scheme": "accent2", "lumMod": 50000}})).unwrap();
        let r = props(&s);
        assert_eq!(r.bold, Some(true));
        assert_eq!(r.size, Some(22.0));
        assert!(r.font.is_none() && r.italic.is_none());
        let Some(Fill::Solid { color }) = r.fill else { panic!("solid fill") };
        assert!(matches!(color.base, ColorBase::Scheme { slot: SchemeSlot::Accent2 }));
        assert!(color.mods.iter().any(|m| m.xml_name() == "lumMod"));
        s.execute("edit.undo", &json!({})).unwrap();
        let r = props(&s);
        assert_eq!(r.bold, Some(true));
        assert!(r.size.is_none() && r.fill.is_none());
    }

    #[test]
    fn font_dialog_ok_keeps_the_text_color() {
        use deckcraft_color::Rgba;
        let preset = ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![] }.with(ColorTransform::LumMod(50_000));
        let system = ColorRef { base: ColorBase::System { name: "windowText".into(), last: Rgba::rgb(0x12, 0x34, 0x56) }, mods: vec![] }
            .with(ColorTransform::Alpha(60_000));
        // A transform without a value, and a color that is not opaque.
        let inverted = ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![] }.with(ColorTransform::Inv);
        let translucent = ColorRef { base: ColorBase::System { name: "windowText".into(), last: Rgba::rgba(0x12, 0x34, 0x56, 0x80) }, mods: vec![] };
        let rgb = ColorRef::rgb(Rgba::rgba(0x12, 0x34, 0x56, 0x80));
        // A repeated transform, and two transforms in an order that is not alphabetical.
        let twice = inverted.clone().with(ColorTransform::Inv);
        let ordered = ColorRef::scheme(SchemeSlot::Accent2).with(ColorTransform::LumOff(20_000)).with(ColorTransform::LumMod(50_000));
        for color in [preset, system, inverted, translucent, rgb, twice, ordered] {
            let mut s = shape();
            let fill = Fill::Solid { color: color.clone() };
            format_run(&mut s, &|r| r.fill = Some(fill.clone())).unwrap();
            s.ui_requests.clear();
            s.execute("format.fontDialog", &json!({})).unwrap();
            let Some(UiRequest::Dialog { params, .. }) = s.ui_requests.last().cloned() else { panic!("dialog request") };
            s.execute("format.fontDialog", &json!({"color": params["color"]})).unwrap();
            assert_eq!(props(&s).fill, Some(Fill::Solid { color }), "{}", params["color"]);
        }
    }

    #[test]
    fn font_dialog_ok_without_color_keeps_colors_a_command_cannot_give() {
        use deckcraft_color::Rgba;
        let last = Rgba::rgb(0x12, 0x34, 0x56);
        let preset = ColorRef { base: ColorBase::Preset { name: "notAColor".into() }, mods: vec![] }.with(ColorTransform::LumMod(50_000));
        let system = ColorRef { base: ColorBase::System { name: "notAColor".into(), last }, mods: vec![] };
        // More transforms than a command's `mods` list may carry, as an opened file can hold.
        let many = ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![ColorTransform::Inv; crate::cmd::MAX_COLOR_MODS + 1] };
        for color in [preset, system, many] {
            let mut s = shape();
            let fill = Fill::Solid { color: color.clone() };
            format_run(&mut s, &|r| r.fill = Some(fill.clone())).unwrap();
            s.ui_requests.clear();
            s.execute("format.fontDialog", &json!({})).unwrap();
            let Some(UiRequest::Dialog { mut params, .. }) = s.ui_requests.last().cloned() else { panic!("dialog request") };
            // OK with the Color field untouched and another field edited, as the dialog sends it.
            params.as_object_mut().unwrap().remove("color");
            params["size"] = json!(20.0);
            params["bold"] = json!(true);
            s.execute("format.fontDialog", &params).unwrap();
            let r = props(&s);
            assert_eq!((r.size, r.bold), (Some(20.0), Some(true)));
            assert_eq!(r.fill, Some(Fill::Solid { color }));
        }
    }

    #[test]
    fn font_dialog_color_mods_round_trip_and_unknown_ops_are_errors() {
        let two = ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![] }
            .with(ColorTransform::LumMod(75_000))
            .with(ColorTransform::LumOff(10_000));
        let mut s = shape();
        let fill = Fill::Solid { color: two.clone() };
        format_run(&mut s, &|r| r.fill = Some(fill.clone())).unwrap();
        s.ui_requests.clear();
        s.execute("format.fontDialog", &json!({})).unwrap();
        let Some(UiRequest::Dialog { params, .. }) = s.ui_requests.last().cloned() else { panic!("dialog request") };
        assert_eq!(params["color"], json!({"preset": "red", "mods": [{"op": "lumMod", "val": 75_000}, {"op": "lumOff", "val": 10_000}]}));
        s.execute("format.fontDialog", &json!({"color": params["color"]})).unwrap();
        assert_eq!(props(&s).fill, Some(Fill::Solid { color: two.clone() }));
        // An unknown op is an error, and the run keeps its color.
        let n = s.doc().unwrap().history.undo.len();
        let err = s.execute("format.fontDialog", &json!({"color": {"preset": "red", "mods": [{"op": "sparkle"}]}})).unwrap_err();
        assert!(err.to_string().contains("color"), "{err}");
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        assert_eq!(props(&s).fill, Some(Fill::Solid { color: two }));
        // An empty list gives the color with no transforms.
        s.execute("format.fontDialog", &json!({"color": {"preset": "red", "mods": []}})).unwrap();
        assert_eq!(props(&s).fill, Some(Fill::Solid { color: ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![] } }));
        // A scheme color with a keyed `lumMod` and a list keeps both, the keyed one first.
        s.execute("format.fontDialog", &json!({"color": {"scheme": "accent2", "lumMod": 75_000, "mods": [{"op": "lumOff", "val": 10_000}]}}))
            .unwrap();
        let scheme = ColorRef::scheme(SchemeSlot::Accent2).with(ColorTransform::LumMod(75_000)).with(ColorTransform::LumOff(10_000));
        assert_eq!(props(&s).fill, Some(Fill::Solid { color: scheme }));
    }

    #[test]
    fn font_dialog_with_no_fields_asks_the_ui_to_open() {
        let mut s = shape();
        s.execute("format.italic", &json!({"on": true})).unwrap();
        let rev = s.doc().unwrap().revision;
        let n = s.doc().unwrap().history.undo.len();
        s.ui_requests.clear();
        s.execute("format.fontDialog", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().revision, rev);
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        let Some(UiRequest::Dialog { id, params }) = s.ui_requests.last() else { panic!("dialog request") };
        assert_eq!(id, "font");
        assert_eq!(params["italic"], true);
        assert_eq!(params["bold"], false);
        assert!(params["family"].as_str().is_some_and(|f| !f.is_empty()));
        assert!(params["size"].as_f64().is_some_and(|n| n > 0.0));
    }

    #[test]
    fn font_dialog_rejects_bad_fields_without_editing() {
        let mut s = shape();
        let n = s.doc().unwrap().history.undo.len();
        let err = s.execute("format.fontDialog", &json!({"underline": "sparkle"})).unwrap_err();
        assert!(err.to_string().contains("underline"), "{err}");
        assert!(s.execute("format.fontDialog", &json!({"size": "large"})).is_err());
        assert!(s.execute("format.fontDialog", &json!({"bold": 1})).is_err());
        assert!(s.execute("format.fontDialog", &json!({"family": "  "})).is_err());
        assert!(s.execute("format.fontDialog", &json!({"color": "not-a-color"})).is_err());
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        assert!(props(&s).underline.is_none());
        s.execute("edit.deselect", &json!({})).unwrap();
        assert!(s.execute("format.fontDialog", &json!({"bold": true})).is_err());
    }

    fn para(s: &Session) -> ParaProps {
        s.doc().unwrap().selected_shapes().first().and_then(|sh| sh.text.as_ref()).and_then(|t| t.paragraphs.first()).unwrap().props.clone()
    }

    #[test]
    fn paragraph_dialog_applies_alignment_indent_and_spacing_in_one_undo() {
        let mut s = shape();
        let before = s.doc().unwrap().history.undo.len();
        s.execute(
            "format.paragraphDialog",
            &json!({
                "align": "justify",
                "indentLeft": 36.0,
                "indentRight": 18.0,
                "special": "hanging",
                "specialBy": 18.0,
                "spaceBefore": 6.0,
                "spaceAfter": 8.0,
                "lineSpacing": 1.5
            }),
        )
        .unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Paragraph…");
        let p = para(&s);
        assert_eq!(p.align, Some(Align::Justify));
        assert_eq!(p.margin_left, Some(36.0));
        assert_eq!(p.margin_right, Some(18.0));
        assert_eq!(p.indent, Some(-18.0));
        assert_eq!(p.space_before, Some(Spacing::Pts(6.0)));
        assert_eq!(p.space_after, Some(Spacing::Pts(8.0)));
        assert_eq!(p.line_spacing, Some(Spacing::Pct(1.5)));
        s.execute("edit.undo", &json!({})).unwrap();
        let p = para(&s);
        assert_eq!(p.align, Some(Align::Center), "undo restores the alignment shape.insert wrote");
        assert!(p.margin_left.is_none() && p.indent.is_none() && p.space_before.is_none() && p.line_spacing.is_none());
    }

    #[test]
    fn paragraph_dialog_first_line_and_exact_spacing_replace_only_those_fields() {
        let mut s = shape();
        s.execute("format.paragraphDialog", &json!({"align": "right"})).unwrap();
        s.execute("format.paragraphDialog", &json!({"special": "first", "specialBy": 27.0, "lineSpacingPt": 20.0})).unwrap();
        let p = para(&s);
        assert_eq!(p.align, Some(Align::Right));
        assert_eq!(p.indent, Some(27.0));
        assert_eq!(p.line_spacing, Some(Spacing::Pts(20.0)));
        assert!(p.margin_left.is_none());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(para(&s).align, Some(Align::Right));
        assert!(para(&s).indent.is_none());
    }

    #[test]
    fn paragraph_dialog_with_no_fields_asks_the_ui_to_open() {
        let mut s = shape();
        let rev = s.doc().unwrap().revision;
        let n = s.doc().unwrap().history.undo.len();
        s.ui_requests.clear();
        s.execute("format.paragraphDialog", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().revision, rev);
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        let Some(UiRequest::Dialog { id, params }) = s.ui_requests.last() else { panic!("dialog request") };
        assert_eq!(id, "paragraph");
        assert_eq!(params["align"], "center", "a new shape's text is centred");
        assert_eq!(params["special"], "none");
        assert_eq!(params["lineKind"], "multiple");
        assert!(params["lineValue"].as_f64().is_some_and(|v| v > 0.0));
    }

    #[test]
    fn paragraph_dialog_rejects_bad_fields_without_editing() {
        let mut s = shape();
        let n = s.doc().unwrap().history.undo.len();
        assert!(s.execute("format.paragraphDialog", &json!({"align": "sparkle"})).unwrap_err().to_string().contains("align"));
        assert!(s.execute("format.paragraphDialog", &json!({"special": "middle"})).is_err());
        assert!(s.execute("format.paragraphDialog", &json!({"indentLeft": "wide"})).is_err());
        assert!(s.execute("format.paragraphDialog", &json!({"lineSpacing": "double"})).is_err());
        assert!(s.execute("format.paragraphDialog", &json!({"spaceBeforeKind": "lines", "spaceBefore": 4.0})).is_err());
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        assert_eq!(para(&s).align, Some(Align::Center));
        assert!(para(&s).indent.is_none());
    }

    fn body(s: &Session) -> deckcraft_model::text::BodyProps {
        s.doc().unwrap().selected_shapes().first().and_then(|sh| sh.text.as_ref()).map(|t| t.body.clone()).unwrap_or_default()
    }

    #[test]
    fn columns_set_the_number_and_spacing_and_a_left_out_key_keeps_its_value() {
        let mut s = shape();
        let n = s.doc().unwrap().history.undo.len();
        s.execute("format.columns", &json!({"count": 4, "spacing": 36.0})).unwrap();
        assert_eq!((body(&s).columns, body(&s).col_spacing), (Some(4), Some(36.0)));
        assert_eq!(s.doc().unwrap().history.undo.len(), n + 1, "one undo step");
        s.execute("format.columns", &json!({"count": 2})).unwrap();
        assert_eq!((body(&s).columns, body(&s).col_spacing), (Some(2), Some(36.0)), "the spacing stays");
        s.execute("format.columns", &json!({"spacing": 9.0})).unwrap();
        assert_eq!((body(&s).columns, body(&s).col_spacing), (Some(2), Some(9.0)), "the number stays");
    }

    #[test]
    fn columns_with_no_fields_open_the_dialog_with_the_shapes_values() {
        let mut s = shape();
        s.execute("format.columns", &json!({"count": 3, "spacing": 27.0})).unwrap();
        let rev = s.doc().unwrap().revision;
        let n = s.doc().unwrap().history.undo.len();
        s.ui_requests.clear();
        s.execute("format.columns", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().revision, rev);
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        let Some(UiRequest::Dialog { id, params }) = s.ui_requests.last() else { panic!("dialog request") };
        assert_eq!(id, "columns");
        assert_eq!(params["count"], 3);
        assert_eq!(params["spacing"], 27.0);
    }

    #[test]
    fn columns_reject_a_bad_number_or_spacing_without_editing() {
        let mut s = shape();
        let n = s.doc().unwrap().history.undo.len();
        for p in [json!({"count": 0}), json!({"count": 17}), json!({"count": 2.5}), json!({"count": "two"}), json!({"spacing": "wide"})] {
            let err = s.execute("format.columns", &p).unwrap_err().to_string();
            assert!(err.contains("format.columns"), "{p}: {err}");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        assert_eq!(body(&s).columns, None);
    }

    #[test]
    fn tabs_dialog_sets_stops_in_one_undo_and_opens_with_no_fields() {
        let mut s = shape();
        let before = s.doc().unwrap().history.undo.len();
        s.execute(
            "format.tabs",
            &json!({"set": [{"pos": 144.0, "align": "center"}, {"pos": 72.0, "align": "dec"}, {"pos": 72.02, "align": "right"}], "defaultTab": 36.0}),
        )
        .unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Tabs…");
        let p = para(&s);
        let tabs = p.tabs.unwrap();
        assert_eq!(tabs.len(), 2, "stops within 0.05 pt collapse");
        assert_eq!(tabs[0].pos, 72.02);
        assert_eq!(tabs[0].align, "r");
        assert_eq!(tabs[1].align, "ctr");
        assert_eq!(p.default_tab, Some(36.0));
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(para(&s).tabs.is_none() && para(&s).default_tab.is_none());

        let n = s.doc().unwrap().history.undo.len();
        s.ui_requests.clear();
        s.execute("format.tabs", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
        let Some(UiRequest::Dialog { id, params }) = s.ui_requests.last() else { panic!("dialog request") };
        assert_eq!(id, "tabs");
        assert!(params["tabs"].as_array().is_some_and(|a| a.is_empty()));
        assert!(s.execute("format.tabs", &json!({"set": [{"pos": 10.0, "align": "sparkle"}]})).is_err());
        assert!(s.execute("format.tabs", &json!({"set": "nope"})).is_err());
        assert_eq!(s.doc().unwrap().history.undo.len(), n);
    }
}
