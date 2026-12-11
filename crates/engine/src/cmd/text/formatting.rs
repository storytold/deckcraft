use std::collections::HashMap;

use super::layout::fit_text_box;
use super::{
    DocState, Hyperlink, Pos, Result, RunProps, SELECT_TEXT_OR_SHAPE, Session, ShapeId, ShapeKind, TextBody, TextSel, Value, bad, body_of, ed,
    edit_shapes, edit_text, json, ok, str_param,
};

/// Apply run formatting to the text selection (or, when not editing, to all text of the
/// selected shapes). A caret without a range formats the word it's in (PowerPoint behaviour),
/// or sets the formatting for what is typed next at a word boundary.
pub(crate) fn format_run(s: &mut Session, f: &(dyn Fn(&mut RunProps) + Send + Sync)) -> Result<Value> {
    format_run_levels(s, f, &|r, _| f(r))
}

/// Like [`format_run`], with a separate change for the list-style levels of a layout or master
/// placeholder: `lf` gets the level's own run props and the level's effective ones (what a run at
/// that level resolves to), so a relative change (grow/shrink) steps each level from its own value.
pub(crate) fn format_run_levels(
    s: &mut Session,
    f: &(dyn Fn(&mut RunProps) + Send + Sync),
    lf: &(dyn Fn(&mut RunProps, &RunProps) + Send + Sync),
) -> Result<Value> {
    format_runs(s, &|r, _| f(r), lf, false)
}

/// Like [`format_run`], for a change that depends on what each run inherits: `f` gets the run's
/// own props and what a run in its paragraph inherits (the paragraph's `defRPr` and the list
/// styles above it, resolved before the edit), so the runs of different paragraphs, shapes and
/// table cells each see their own. A layout or master level gets its effective props.
pub(crate) fn format_run_inherited(s: &mut Session, f: &(dyn Fn(&mut RunProps, &RunProps) + Send + Sync)) -> Result<Value> {
    format_runs(s, f, f, true)
}

/// [`format_run_levels`], with `f` given each run's inherited props when `inherited` is set (and
/// empty props otherwise).
fn format_runs(
    s: &mut Session,
    f: &(dyn Fn(&mut RunProps, &RunProps) + Send + Sync),
    lf: &(dyn Fn(&mut RunProps, &RunProps) + Send + Sync),
    inherited: bool,
) -> Result<Value> {
    let none = RunProps::default();
    let st = s.doc()?;
    let ctx = if inherited { crate::cmd::text::ctx_for(&st.doc, &st.selection) } else { None };
    if let Some(t) = st.selection.text.clone() {
        let (a, b) = format_range(st, &t);
        // Only the levels of the paragraphs the selected range touches.
        let levels = if a == b { Vec::new() } else { master_levels(st, &t, t.ordered()) };
        let inh = match (&ctx, body_of(st, &t)) {
            (Some(ctx), Some(body)) => inherited_by_paragraph(ctx, &st.shape(t.shape).cloned().unwrap_or_default(), body),
            _ => Vec::new(),
        };
        edit_text(s, |body, _| {
            // A body with no paragraph has no end mark to hold the formatting of the text typed next.
            if body.paragraphs.is_empty() {
                body.paragraphs.push(Default::default());
            }
            if levels.is_empty() {
                if inherited {
                    format_paragraphs(body, a, b, f, &inh);
                } else {
                    ed::format(body, a, b, &|r| f(r, &none));
                }
            } else {
                format_by_level(body, a, b, lf, &levels);
            }
            for (l, eff) in &levels {
                let mut lvl = body.list_style.level(*l).cloned().unwrap_or_default();
                lf(&mut lvl.run, eff);
                body.list_style.set(*l, lvl);
            }
        })?;
        return ok();
    }
    let ids = st.selection.shapes.clone();
    if ids.is_empty() {
        return Err(bad("format", SELECT_TEXT_OR_SHAPE));
    }
    let cells = st.selection.cells;
    let inh = ctx.as_ref().map(|ctx| inherited_by_shape(st, ctx, &ids, cells)).unwrap_or_default();
    let inh_of = |id: ShapeId, cell: Option<(usize, usize)>| inh.get(&(id, cell)).map_or(&[][..], Vec::as_slice);
    // Effective run props of every level of the selected placeholders, resolved before editing.
    let effective: Vec<(ShapeId, Vec<RunProps>)> = if editing_master(st) {
        let ctx = crate::cmd::text::ctx_for(&st.doc, &st.selection);
        ids.iter()
            .filter_map(|id| {
                let sh = st.shape(*id).filter(|sh| sh.ph.is_some())?;
                let ctx = ctx.as_ref()?;
                Some((*id, (0..LIST_LEVELS).map(|l| deckcraft_model::resolve::level_style(ctx, sh, l).run).collect()))
            })
            .collect()
    } else {
        Vec::new()
    };
    edit_shapes(s, &json!({"ids": ids}), "format", |sh| {
        let id = sh.id;
        match &mut sh.kind {
            ShapeKind::Table(t) => {
                // Only the selected cells, when a range of them is selected.
                let range = crate::cmd::table::selected_range(cells, id, t);
                for (r, row) in t.rows.iter_mut().enumerate() {
                    for (c, cell) in row.cells.iter_mut().enumerate() {
                        if crate::cmd::table::in_range(range, r, c) {
                            if cell.text.paragraphs.is_empty() {
                                cell.text.paragraphs.push(Default::default());
                            }
                            format_all(&mut cell.text, f, inh_of(id, Some((r, c))));
                        }
                    }
                }
            }
            _ => {
                let body = sh.text.get_or_insert_with(TextBody::default);
                // Text that is still empty keeps the formatting on an end mark, so a size set
                // before the text lands survives it; a body with no paragraph has none.
                if body.paragraphs.is_empty() {
                    body.paragraphs.push(Default::default());
                }
                let eff = effective.iter().find(|(i, _)| *i == id).map(|(_, e)| e);
                match eff {
                    Some(eff) => {
                        let levels: Vec<(u8, RunProps)> = (0..LIST_LEVELS).zip(eff.iter().cloned()).collect();
                        format_by_level(body, (0, 0), (usize::MAX, usize::MAX), lf, &levels);
                    }
                    None => format_all(body, f, inh_of(id, None)),
                }
                // The whole shape is selected: every level of its list style.
                if let Some(eff) = eff {
                    for (l, eff) in (0..LIST_LEVELS).zip(eff) {
                        let mut lvl = body.list_style.level(l).cloned().unwrap_or_default();
                        lf(&mut lvl.run, eff);
                        body.list_style.set(l, lvl);
                    }
                }
            }
        }
        Ok(())
    })?;
    for id in ids {
        fit_text_box(s, id)?;
    }
    ok()
}

/// Format the runs of [a, b) paragraph by paragraph, each with its own level's effective props, so
/// a relative change (grow/shrink) steps every paragraph from its own size instead of one shared
/// value. `a`/`b` are clamped to the body.
fn format_by_level(body: &mut TextBody, a: Pos, b: Pos, lf: &(dyn Fn(&mut RunProps, &RunProps) + Send + Sync), levels: &[(u8, RunProps)]) {
    let Some(last) = body.paragraphs.len().checked_sub(1) else { return };
    let (first, end) = (a.0.min(last), b.0.min(last));
    for pi in first..=end {
        let p = &body.paragraphs[pi];
        let from = if pi == first { a.1.min(p.char_len()) } else { 0 };
        let to = if pi == end { b.1.min(p.char_len()) } else { p.char_len() };
        if from == to && p.char_len() > 0 {
            continue;
        }
        let lvl = p.level.min(LIST_LEVELS - 1);
        let Some((_, eff)) = levels.iter().find(|(l, _)| *l == lvl) else { continue };
        ed::format(body, (pi, from), (pi, to), &|r| lf(r, eff));
    }
}

/// What the runs of the shapes `ids` inherit, paragraph by paragraph ([`inherited_by_paragraph`]),
/// by shape and, in a table, by the (row, column) of each cell that `cells` selects (every cell
/// when none are selected), so a whole-table selection looks each cell up once.
fn inherited_by_shape(
    st: &DocState,
    ctx: &deckcraft_model::resolve::Ctx,
    ids: &[ShapeId],
    cells: Option<(ShapeId, (usize, usize), (usize, usize))>,
) -> HashMap<(ShapeId, Option<(usize, usize)>), Vec<RunProps>> {
    let mut inh = HashMap::new();
    for sh in ids.iter().filter_map(|id| st.shape(*id)) {
        match &sh.kind {
            ShapeKind::Table(t) => {
                let range = crate::cmd::table::selected_range(cells, sh.id, t);
                for (r, row) in t.rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate().filter(|(c, _)| crate::cmd::table::in_range(range, r, *c)) {
                        inh.insert((sh.id, Some((r, c))), inherited_by_paragraph(ctx, sh, &cell.text));
                    }
                }
            }
            _ => {
                inh.insert((sh.id, None), sh.text.as_ref().map(|b| inherited_by_paragraph(ctx, sh, b)).unwrap_or_default());
            }
        }
    }
    inh
}

/// What a run in each paragraph of `body` (in `shape`) inherits: the paragraph's `defRPr` and the
/// list styles above it.
fn inherited_by_paragraph(ctx: &deckcraft_model::resolve::Ctx, shape: &deckcraft_model::Shape, body: &TextBody) -> Vec<RunProps> {
    body.paragraphs.iter().map(|p| deckcraft_model::resolve::run(ctx, shape, p, &RunProps::default())).collect()
}

/// [`ed::format`] over [a, b), paragraph by paragraph, giving `f` each paragraph's entry of `inh`
/// (empty props past its end). Formats the same runs and end marks as one `ed::format` call.
fn format_paragraphs(body: &mut TextBody, a: Pos, b: Pos, f: &dyn Fn(&mut RunProps, &RunProps), inh: &[RunProps]) {
    let Some(last) = body.paragraphs.len().checked_sub(1) else { return };
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let a = if a.0 > last { (last, usize::MAX) } else { a };
    let none = RunProps::default();
    for pi in a.0..=b.0.min(last) {
        let len = body.paragraphs.get(pi).map_or(0, |p| p.char_len());
        let from = if pi == a.0 { a.1.min(len) } else { 0 };
        let to = if pi == b.0 { b.1.min(len) } else { len };
        // A range that ends at the start of a later paragraph leaves that paragraph alone.
        if pi > a.0 && pi == b.0 && to == 0 && len > 0 {
            continue;
        }
        let p_inh = inh.get(pi).unwrap_or(&none);
        ed::format(body, (pi, from), (pi, to), &|r| f(r, p_inh));
    }
}

/// [`ed::format_all`], giving `f` each paragraph's entry of `inh` (empty props past its end).
fn format_all(body: &mut TextBody, f: &dyn Fn(&mut RunProps, &RunProps), inh: &[RunProps]) {
    let none = RunProps::default();
    for (pi, p) in body.paragraphs.iter_mut().enumerate() {
        let p_inh = inh.get(pi).unwrap_or(&none);
        for r in &mut p.runs {
            f(&mut r.props, p_inh);
        }
        f(&mut p.end_props, p_inh);
        p.normalize();
    }
}

/// List-style levels (`lvl1pPr`–`lvl9pPr`) a placeholder passes on to the slides that use it.
const LIST_LEVELS: u8 = 9;

/// Formatting a placeholder on a layout or master (Slide Master view) also sets its list style,
/// which is what the placeholders on slides inherit; its own runs may be few or none.
fn editing_master(st: &DocState) -> bool {
    matches!(st.selection.target, crate::Target::Layout { .. } | crate::Target::Master { .. })
}

/// The distinct list-style levels of the paragraphs `range` touches in a layout or master
/// placeholder, with each level's effective run props. Empty anywhere else.
fn master_levels(st: &DocState, t: &TextSel, range: (Pos, Pos)) -> Vec<(u8, RunProps)> {
    if !editing_master(st) || t.notes || t.cell.is_some() {
        return Vec::new();
    }
    let (Some(sh), Some(body), Some(ctx)) =
        (st.shape(t.shape).filter(|sh| sh.ph.is_some()), body_of(st, t), crate::cmd::text::ctx_for(&st.doc, &st.selection))
    else {
        return Vec::new();
    };
    let mut levels: Vec<u8> =
        body.paragraphs.iter().enumerate().filter(|(i, _)| (range.0.0..=range.1.0).contains(i)).map(|(_, p)| p.level.min(LIST_LEVELS - 1)).collect();
    if body.paragraphs.is_empty() {
        levels.push(0);
    }
    levels.sort_unstable();
    levels.dedup();
    levels.into_iter().map(|l| (l, deckcraft_model::resolve::level_style(&ctx, sh, l).run)).collect()
}

/// What `format_run` formats while editing: the selection, or for a bare caret the word it's in
/// (without its trailing space). Empty when the caret is at a word boundary. Insert Hyperlink
/// edits this same span, so the dialog reads it too.
pub fn format_range(st: &DocState, t: &TextSel) -> (Pos, Pos) {
    let body = body_of(st, t).cloned().unwrap_or_default();
    let (mut a, mut b) = t.ordered();
    if a == b {
        let (wa, wb) = ed::word_at(&body, a);
        let inside = wa.1 < a.1 && a.1 < wb.1;
        if inside {
            a = wa;
            b = wb;
            // Don't include the trailing space.
            let line: Vec<char> = body.paragraphs.get(b.0).map(|p| p.text().chars().collect()).unwrap_or_default();
            while b.1 > a.1 && line.get(b.1 - 1) == Some(&' ') {
                b.1 -= 1;
            }
        }
    }
    (a, b)
}

/// Link the text being edited: the selection or the word at the caret, as `format_run` would.
/// With nothing to link (caret at a word boundary, empty paragraph) `display` is inserted at the
/// caret as linked text in the surrounding formatting, as PowerPoint's Insert Hyperlink does.
pub(crate) fn link_text(s: &mut Session, link: Hyperlink, display: &str) -> Result<Value> {
    let st = s.doc()?;
    let Some(t) = st.selection.text.clone() else { return Err(bad("insert.hyperlink", "not editing text")) };
    let (a, b) = format_range(st, &t);
    if a != b {
        return format_run(s, &move |rp| rp.link = Some(link.clone()));
    }
    if display.is_empty() {
        return Err(bad("insert.hyperlink", "nothing to link: select text or give `text`"));
    }
    let pos = edit_text(s, |body, t| {
        let mut props = ed::props_at(body, a);
        props.link = Some(link);
        let c = ed::insert(body, a, display, Some(props));
        t.anchor = c;
        t.caret = c;
        c
    })?;
    Ok(json!({"caret": [pos.0, pos.1]}))
}

/// Apply paragraph changes to the paragraphs touched by the selection (or all paragraphs of the
/// selected shapes).
pub(crate) fn format_para(s: &mut Session, f: &(dyn Fn(&mut deckcraft_model::text::Paragraph) + Send + Sync)) -> Result<Value> {
    let st = s.doc()?;
    if let Some(t) = st.selection.text.clone() {
        let (a, b) = t.ordered();
        // Only the list-style levels of the paragraphs touched, on a layout or master placeholder.
        let levels: Vec<u8> = master_levels(st, &t, (a, b)).into_iter().map(|(l, _)| l).collect();
        edit_text(s, |body, _| {
            if body.paragraphs.is_empty() {
                body.paragraphs.push(Default::default());
            }
            let last = body.paragraphs.len().saturating_sub(1);
            for pi in a.0..=b.0.min(last) {
                if let Some(p) = body.paragraphs.get_mut(pi) {
                    f(p);
                }
            }
            for l in levels {
                format_list_level(body, l, f);
            }
        })?;
        return ok();
    }
    let ids = st.selection.shapes.clone();
    if ids.is_empty() {
        return Err(bad("format", SELECT_TEXT_OR_SHAPE));
    }
    let cells = st.selection.cells;
    let on_master = editing_master(st);
    edit_shapes(s, &json!({"ids": ids}), "format", |sh| {
        let id = sh.id;
        let inherited = on_master && sh.ph.is_some();
        match &mut sh.kind {
            ShapeKind::Table(t) => {
                let range = crate::cmd::table::selected_range(cells, id, t);
                for (r, row) in t.rows.iter_mut().enumerate() {
                    for (c, cell) in row.cells.iter_mut().enumerate() {
                        if crate::cmd::table::in_range(range, r, c) {
                            cell.text.paragraphs.iter_mut().for_each(f);
                        }
                    }
                }
            }
            _ => {
                let body = sh.text.get_or_insert_with(TextBody::default);
                if body.paragraphs.is_empty() {
                    body.paragraphs.push(Default::default());
                }
                body.paragraphs.iter_mut().for_each(f);
                // The whole shape is selected: every level of its list style.
                if inherited {
                    for l in 0..LIST_LEVELS {
                        format_list_level(body, l, f);
                    }
                }
            }
        }
        Ok(())
    })?;
    for id in ids {
        fit_text_box(s, id)?;
    }
    ok()
}

/// Apply a paragraph change to one level of a body's list style.
fn format_list_level(body: &mut TextBody, l: u8, f: &(dyn Fn(&mut deckcraft_model::text::Paragraph) + Send + Sync)) {
    let mut lvl = body.list_style.level(l).cloned().unwrap_or_default();
    let mut p = deckcraft_model::text::Paragraph { level: l, props: lvl.para, ..Default::default() };
    f(&mut p);
    // A level change (indent/outdent) means nothing for a list-style level.
    if p.level == l {
        lvl.para = p.props;
        body.list_style.set(l, lvl);
    }
}

/// Apply body (text box) changes to the edited or selected shapes.
pub(crate) fn format_body(s: &mut Session, f: &(dyn Fn(&mut deckcraft_model::text::BodyProps) + Send + Sync)) -> Result<Value> {
    let st = s.doc()?;
    let ids: Vec<ShapeId> = match &st.selection.text {
        Some(t) if !t.notes => vec![t.shape],
        _ => st.selection.shapes.clone(),
    };
    if ids.is_empty() {
        return Err(bad("format", "select a shape"));
    }
    edit_shapes(s, &json!({"ids": ids}), "format", |sh| {
        f(&mut sh.text.get_or_insert_with(TextBody::default).body);
        Ok(())
    })?;
    for id in ids {
        fit_text_box(s, id)?;
    }
    ok()
}

pub(super) fn fonts_used(s: &mut Session, _: &Value) -> Result<Value> {
    let mut v = crate::fonts::used_fonts(&s.doc()?.doc);
    v.sort_by_key(|f| f.to_lowercase());
    Ok(json!(v))
}

pub(super) fn replace_font(s: &mut Session, p: &Value) -> Result<Value> {
    let from = str_param(p, "from").map(str::trim).filter(|x| !x.is_empty()).ok_or_else(|| bad("font.replace", "missing `from`"))?.to_string();
    let to = str_param(p, "to").map(str::trim).filter(|x| !x.is_empty()).ok_or_else(|| bad("font.replace", "missing `to`"))?.to_string();
    if to.len() > 256 || to.chars().any(char::is_control) {
        return Err(bad("font.replace", "`to` is not a font name"));
    }
    // Count on a copy first so a replace that finds nothing leaves no undo step.
    let mut probe = (*s.doc()?.doc).clone();
    if crate::fonts::replace_font(&mut probe, &from, &to) == 0 {
        return Ok(json!({"replaced": 0}));
    }
    let n = s.edit(|doc, _| Ok(crate::fonts::replace_font(doc, &from, &to)))?;
    let st = s.doc_mut()?;
    st.missing_fonts = crate::fonts::missing_fonts(&st.doc);
    Ok(json!({"replaced": n}))
}

#[cfg(test)]
mod replace_font_tests {
    use serde_json::json;

    use crate::Session;

    fn fonts(s: &mut Session) -> Vec<String> {
        serde_json::from_value(s.execute("font.used", &json!({})).unwrap()).unwrap()
    }

    #[test]
    fn replaces_runs_tables_notes_and_theme_and_undoes() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "T", "body": "B"})).unwrap();
        let theme = s.doc().unwrap().doc.masters[0].theme.fonts.minor.latin.clone();
        s.execute("insert.textBox", &json!({"rect": [10, 10, 200, 50], "text": "Hello"})).unwrap();
        s.execute("text.exit", &json!({})).unwrap();
        s.execute("format.font", &json!({"family": "Comic Neue"})).unwrap();
        assert!(fonts(&mut s).iter().any(|f| f == "Comic Neue"), "{:?}", fonts(&mut s));
        let r = s.execute("font.replace", &json!({"from": "comic neue", "to": "Lato"})).unwrap();
        assert!(r["replaced"].as_u64().unwrap() >= 1, "{r}");
        let used = fonts(&mut s);
        assert!(!used.iter().any(|f| f == "Comic Neue") && used.iter().any(|f| f == "Lato"), "{used:?}");
        // The theme's body font is replaced too, so placeholders follow.
        s.execute("font.replace", &json!({"from": theme, "to": "Lato"})).unwrap();
        assert_eq!(s.doc().unwrap().doc.masters[0].theme.fonts.minor.latin, "Lato");
        assert!(s.doc().unwrap().doc.validate().is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(fonts(&mut s).iter().any(|f| f == "Comic Neue"));
    }

    #[test]
    fn nothing_to_replace_is_no_undo_step_and_bad_names_fail() {
        let mut s = Session::with_new();
        let undo = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("font.replace", &json!({"from": "Nope Sans", "to": "Inter"})).unwrap()["replaced"], 0);
        assert_eq!(s.execute("font.replace", &json!({"from": "+mn-lt", "to": "Inter"})).unwrap()["replaced"], 0);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        assert!(s.execute("font.replace", &json!({"from": "", "to": "Inter"})).is_err());
        assert!(s.execute("font.replace", &json!({"from": "Inter", "to": "a\nb"})).is_err());
        assert!(s.execute("font.replace", &json!({"from": "Inter"})).is_err());
    }
}
