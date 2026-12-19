use super::{
    Arc, Caps, ColorRef, ColorTransform, Fill, Result, RunProps, SchemeSlot, Session, Shape, ShapeId, ShapeKind, Strike, Value, bad, bool_or,
    bool_param, color_param, current_run, ed, edit_shapes, f64_param, format_run, format_run_levels, json, ok, on_param, resolve, str_param,
};

pub(super) fn bold(s: &mut Session, p: &Value) -> Result<Value> {
    let v = on_param(p, current_run(s).bold);
    format_run(s, &move |r| r.bold = Some(v))
}

pub(super) fn italic(s: &mut Session, p: &Value) -> Result<Value> {
    let v = on_param(p, current_run(s).italic);
    format_run(s, &move |r| r.italic = Some(v))
}

pub(super) fn underline(s: &mut Session, p: &Value) -> Result<Value> {
    let cur = current_run(s).underline.is_some_and(|u| u != "none");
    let v = on_param(p, Some(cur));
    let style = str_param(p, "style").unwrap_or("sng").to_string();
    format_run(s, &move |r| r.underline = Some(if v { style.clone() } else { "none".into() }))
}

pub(super) fn strike(s: &mut Session, p: &Value) -> Result<Value> {
    let cur = current_run(s).strike.is_some_and(|x| x != Strike::None);
    let v = on_param(p, Some(cur));
    let d = bool_or(p, "double", false);
    format_run(s, &move |r| {
        r.strike = Some(if !v {
            Strike::None
        } else if d {
            Strike::Double
        } else {
            Strike::Single
        })
    })
}

pub(super) fn superscript(s: &mut Session, p: &Value) -> Result<Value> {
    let v = on_param(p, Some(current_run(s).baseline.unwrap_or(0.0) > 0.0));
    format_run(s, &move |r| r.baseline = Some(if v { 0.3 } else { 0.0 }))
}

pub(super) fn subscript(s: &mut Session, p: &Value) -> Result<Value> {
    let v = on_param(p, Some(current_run(s).baseline.unwrap_or(0.0) < 0.0));
    format_run(s, &move |r| r.baseline = Some(if v { -0.25 } else { 0.0 }))
}

/// A typeface name from `key`: trimmed, and the length `format.fontDialog` allows.
///
/// Absent, as `opt_usize_param` and `id_param` read an absent key, so a call that leaves a script
/// out keeps that typeface. Present but not a string is refused: `str_param` answers `None` to
/// both, so `{"family": "Lato", "eastAsia": 42}` used to set the Latin typeface, leave the East
/// Asian one alone and report success -- the one thing the caller asked for silently not done.
fn typeface_param(p: &Value, key: &str) -> Result<Option<String>> {
    let v = match p.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v.as_str().ok_or_else(|| bad("format.font", format!("`{key}` is not a typeface name: {v}")))?,
    };
    let t = v.trim();
    if t.is_empty() || t.chars().count() > 200 {
        return Err(bad("format.font", format!("`{key}` must be 1-200 characters")));
    }
    Ok(Some(t.to_string()))
}

pub(super) fn font(s: &mut Session, p: &Value) -> Result<Value> {
    let f = typeface_param(p, "family")?.ok_or_else(|| bad("format.font", "missing `family`"))?;
    // A run carries a typeface per script (ECMA-376 §21.1.2.3): `a:latin`, `a:ea` and `a:cs`.
    // Setting only the Latin one leaves a CJK run drawing -- and saving -- in whatever `a:ea`
    // named before, so the two are settable (#786). Left out, they keep their value, which is
    // what `format.font` has always done.
    let ea = typeface_param(p, "eastAsia")?;
    let cs = typeface_param(p, "complexScript")?;
    format_run(s, &move |r| {
        r.font = Some(f.clone());
        if let Some(v) = &ea {
            r.font_ea = Some(v.clone());
        }
        if let Some(v) = &cs {
            r.font_cs = Some(v.clone());
        }
    })
}

/// Runs `f` and puts the selection back as it was: regenerating a SmartArt graphic selects the
/// graphic alone, which must not drop the other selected shapes or the text range from a format
/// command that goes on to format them.
fn keeping_selection<T>(s: &mut Session, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let (shapes, text, cells) = {
        let st = s.doc()?;
        (st.selection.shapes.clone(), st.selection.text.clone(), st.selection.cells)
    };
    let r = f(s);
    if let Ok(st) = s.doc_mut() {
        st.selection.shapes = shapes;
        st.selection.text = text;
        st.selection.cells = cells;
    }
    r
}

/// Home ▸ Font on a selection holding SmartArt graphics: `graphic` formats each graphic as a whole
/// (all its nodes, kept across regeneration), then `rest` formats the other selected shapes. The
/// selection is left as it was. `None` when no graphic is selected (or text is): format as usual.
fn on_graphics(
    s: &mut Session,
    graphic: impl Fn(&mut Session, ShapeId) -> Result<()>,
    rest: impl FnOnce(&mut Session) -> Result<Value>,
) -> Option<Result<Value>> {
    if s.doc().ok()?.selection.text.is_some() {
        return None;
    }
    let graphics = crate::cmd::smartart::selected_graphics(s);
    if graphics.is_empty() {
        return None;
    }
    let selected = s.doc().ok()?.selection.shapes.len();
    if let Err(e) = keeping_selection(s, |s| graphics.iter().try_for_each(|gid| graphic(s, *gid))) {
        return Some(Err(e));
    }
    if graphics.len() == selected {
        return Some(ok());
    }
    Some(keeping_selection(s, |s| {
        s.doc_mut()?.selection.shapes.retain(|id| !graphics.contains(id));
        rest(s)
    }))
}

pub(super) fn size(s: &mut Session, p: &Value) -> Result<Value> {
    let v = f64_param(p, "size").ok_or_else(|| bad("format.size", "missing `size`"))?.clamp(1.0, 4000.0);
    // A selected SmartArt graphic: one size for all its nodes (like smartArt.fontSize).
    let graphic = |s: &mut Session, gid| crate::cmd::smartart::set_font_size(s, gid, Some(v), "format.size");
    if let Some(r) = on_graphics(s, graphic, |s| format_run(s, &move |r| r.size = Some(v))) {
        return r;
    }
    format_run(s, &move |r| r.size = Some(v))
}

/// PowerPoint's font size list, as the Font Size box lists it (grow/shrink steps through it).
pub const SIZES: [f64; 24] =
    [8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 32.0, 36.0, 40.0, 44.0, 48.0, 54.0, 60.0, 66.0, 72.0, 80.0, 88.0, 96.0];

/// Grow steps up the list, then 8 points at a time past its top; shrink steps back down the same
/// way. A size past the top used to shrink straight to 66 (#2059).
fn step(cur: f64, up: bool) -> f64 {
    let top = SIZES[SIZES.len() - 1];
    if up {
        SIZES.iter().copied().find(|v| *v > cur + 0.01).unwrap_or((cur + 8.0).min(4000.0))
    } else if cur - 0.01 > top {
        (cur - 8.0).max(top)
    } else {
        SIZES.iter().rev().copied().find(|v| *v < cur - 0.01).unwrap_or((cur - 1.0).max(1.0))
    }
}

fn grow_shrink(s: &mut Session, up: bool) -> Result<Value> {
    // A selected SmartArt graphic steps all its nodes from the size they share, as format.size
    // sets them; a run edit would be lost when the graphic is next regenerated. Where the shown
    // sizes differ (a title over its bullets), Increase steps from the largest and Decrease from
    // the smallest, so the one size every node gets never moves any text the other way.
    let cmd = if up { "format.grow" } else { "format.shrink" };
    let graphic = |s: &mut Session, gid| {
        let (smallest, largest) = crate::cmd::smartart::shown_sizes(s, gid).unwrap_or((18.0, 18.0));
        let to = step(if up { largest } else { smallest }, up);
        crate::cmd::smartart::set_font_size(s, gid, Some(to), cmd)
    };
    if let Some(r) = on_graphics(s, graphic, |s| grow_shrink_runs(s, up)) {
        return r;
    }
    grow_shrink_runs(s, up)
}

fn grow_shrink_runs(s: &mut Session, up: bool) -> Result<Value> {
    // Each run steps from its own size, like PowerPoint.
    let st = s.doc()?;
    let ctx_sizes = current_run(s).size.unwrap_or(18.0);
    let _ = st;
    let base = ctx_sizes;
    // A layout/master level steps from its own effective size, not the first run's.
    format_run_levels(
        s,
        &move |r| {
            let cur = r.size.unwrap_or(base);
            r.size = Some(step(cur, up));
        },
        &move |r, eff| {
            let cur = r.size.or(eff.size).unwrap_or(18.0);
            r.size = Some(step(cur, up));
        },
    )
}

pub(super) fn grow(s: &mut Session, _p: &Value) -> Result<Value> {
    grow_shrink(s, true)
}

pub(super) fn shrink(s: &mut Session, _p: &Value) -> Result<Value> {
    grow_shrink(s, false)
}

pub(super) fn color(s: &mut Session, p: &Value) -> Result<Value> {
    // `color: null` is Automatic: a selected SmartArt graphic goes back to its style's text colour,
    // and the shapes selected with it lose their text colour too, as Automatic does in PowerPoint.
    if p.get("color").is_some_and(Value::is_null) {
        let automatic = |s: &mut Session, gid| crate::cmd::smartart::clear_text_color(s, gid, "format.color");
        return on_graphics(s, automatic, automatic_rest)
            .unwrap_or_else(|| Err(bad("format.color", "missing or invalid `color` (null is Automatic, for a Diagram graphic)")));
    }
    let c = color_param(p, "color").ok_or_else(|| bad("format.color", "missing or invalid `color`"))?;
    // A selected chart has no runs: Font Color colours its text (title, axes, legend, labels),
    // which used to answer and change nothing.
    let st = s.doc()?;
    if st.selection.text.is_none() {
        let charts: Vec<ShapeId> =
            st.selection.shapes.iter().copied().filter(|id| matches!(st.shape(*id).map(|sh| &sh.kind), Some(ShapeKind::Chart(_)))).collect();
        let only_charts = charts.len() == st.selection.shapes.len();
        if !charts.is_empty() {
            let tc = c.clone();
            edit_shapes(s, &json!({"ids": charts}), "format.color", |sh| {
                if let ShapeKind::Chart(ch) = &mut sh.kind {
                    ch.text_color = Some(tc.clone());
                    ch.legend_entries.iter_mut().for_each(|e| e.color = None);
                    ch.raw = None;
                }
                Ok(())
            })?;
            if only_charts {
                return ok();
            }
        }
        // A selected SmartArt graphic: the colour of all its nodes' text.
        let tc = c.clone();
        let graphic = move |s: &mut Session, gid| crate::cmd::smartart::set_text_color(s, gid, tc.clone(), "format.color");
        let fill = c.clone();
        if let Some(r) = on_graphics(s, graphic, move |s| format_run(s, &move |r| r.fill = Some(Fill::solid(fill.clone())))) {
            return r;
        }
    }
    format_run(s, &move |r| r.fill = Some(Fill::solid(c.clone())))
}

/// Automatic for the shapes selected with a SmartArt graphic: a chart's text and the other shapes'
/// runs lose their colour and show the one they inherit.
fn automatic_rest(s: &mut Session) -> Result<Value> {
    let st = s.doc()?;
    let charts: Vec<ShapeId> =
        st.selection.shapes.iter().copied().filter(|id| matches!(st.shape(*id).map(|sh| &sh.kind), Some(ShapeKind::Chart(_)))).collect();
    let only_charts = charts.len() == st.selection.shapes.len();
    if !charts.is_empty() {
        edit_shapes(s, &json!({"ids": charts}), "format.color", |sh| {
            // A legend entry's own colour is drawn before the chart's, so it goes too (its size and
            // weight stay). A chart with no colour of its own is already Automatic: its imported
            // XML is kept.
            if let ShapeKind::Chart(ch) = &mut sh.kind {
                let entries = ch.legend_entries.iter_mut().filter_map(|e| e.color.take()).count();
                if ch.text_color.take().is_some() || entries > 0 {
                    ch.raw = None;
                }
            }
            Ok(())
        })?;
        if only_charts {
            return ok();
        }
    }
    format_run(s, &|r| r.fill = None)
}

/// `a:alpha` for `transparency` (0–1) on `c`, replacing any alpha it had; fully opaque drops it.
fn with_transparency(c: &mut ColorRef, transparency: f64) {
    c.mods.retain(|m| !matches!(m, ColorTransform::Alpha(_)));
    if transparency > 0.0 {
        c.mods.push(ColorTransform::Alpha(((1.0 - transparency) * 100_000.0).round() as i32));
    }
}

/// Text Fill › Transparency: the text keeps its colour and gets an alpha. A run without its own
/// fill takes the colour it shows now (from the placeholder, master or theme) so only its
/// opacity changes.
pub(super) fn text_transparency(s: &mut Session, p: &Value) -> Result<Value> {
    let v = f64_param(p, "value").ok_or_else(|| bad("format.textTransparency", "missing `value` (0–1)"))?;
    if !v.is_finite() {
        return Err(bad("format.textTransparency", "`value` must be a number from 0 to 1"));
    }
    let v = v.clamp(0.0, 1.0);
    let shown = match current_run(s).fill {
        Some(f @ (Fill::Solid { .. } | Fill::Gradient(_))) => f,
        _ => Fill::solid(ColorRef::scheme(SchemeSlot::Tx1)),
    };
    format_run(s, &move |r| {
        let mut f = match &r.fill {
            Some(f @ (Fill::Solid { .. } | Fill::Gradient(_))) => f.clone(),
            Some(Fill::None) => return,
            _ => shown.clone(),
        };
        match &mut f {
            Fill::Solid { color } => with_transparency(color, v),
            Fill::Gradient(g) => g.stops.iter_mut().for_each(|st| with_transparency(&mut st.color, v)),
            _ => {}
        }
        r.fill = Some(f);
    })
}

/// The `lang` and `noProof` params of the language commands, checked: a run-props setter.
fn language_edit(id: &str, p: &Value) -> Result<impl Fn(&mut RunProps) + Send + Sync + 'static> {
    let lang = str_param(p, "lang").map(str::to_string);
    let no_proof = bool_param(p, "noProof");
    if lang.is_none() && no_proof.is_none() {
        return Err(bad(id, "give `lang` or `noProof`"));
    }
    if lang.as_deref().is_some_and(|l| l.is_empty() || l.len() > 35 || !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) {
        return Err(bad(id, "`lang` is a language tag such as en-US"));
    }
    Ok(move |r: &mut RunProps| {
        if let Some(l) = &lang {
            r.lang = Some(l.clone());
        }
        if let Some(n) = no_proof {
            r.no_proof = n.then_some(true);
        }
    })
}

/// Review › Language on the selected text (or the selected shapes' text).
pub(super) fn language(s: &mut Session, p: &Value) -> Result<Value> {
    let f = language_edit("format.language", p)?;
    format_run(s, &f)
}

/// Every run in the deck, and the text styles new text inherits from, in one language.
pub(super) fn language_all(s: &mut Session, p: &Value) -> Result<Value> {
    let f = language_edit("format.languageAll", p)?;
    /// Runs, end marks and the body's own list style levels (never creating one).
    fn body(t: &mut deckcraft_model::text::TextBody, f: &dyn Fn(&mut RunProps)) {
        ed::format_all(t, f);
        t.list_style.levels.iter_mut().flatten().for_each(|lv| f(&mut lv.run));
    }
    /// Every text body in `list`: shapes, table cells and groups (nested at most 64 deep).
    fn shapes(list: &mut [Shape], f: &dyn Fn(&mut RunProps), depth: usize) {
        if depth > 64 {
            return;
        }
        for sh in list {
            if let Some(t) = &mut sh.text {
                body(t, f);
            }
            match &mut sh.kind {
                deckcraft_model::ShapeKind::Table(t) => t.rows.iter_mut().flat_map(|r| &mut r.cells).for_each(|c| body(&mut c.text, f)),
                deckcraft_model::ShapeKind::Group { children, .. } => shapes(children, f, depth + 1),
                _ => {}
            }
        }
    }
    /// A master or presentation text style's levels: what new text inherits.
    fn styles(l: &mut deckcraft_model::text::ListStyle, f: &dyn Fn(&mut RunProps)) {
        // Level 1 always, so a deck without a default text style gets one.
        if l.level(0).is_none() {
            l.set(0, Default::default());
        }
        l.levels.iter_mut().flatten().for_each(|lv| f(&mut lv.run));
    }
    s.edit(|doc, _| {
        for sl in &mut doc.slides {
            let sl = Arc::make_mut(sl);
            shapes(&mut sl.shapes, &f, 0);
            body(&mut sl.notes, &f);
        }
        let extra = [doc.notes_master.as_mut(), doc.handout_master.as_mut()];
        for m in doc.masters.iter_mut().chain(extra.into_iter().flatten()) {
            let m = Arc::make_mut(m);
            shapes(&mut m.shapes, &f, 0);
            m.layouts.iter_mut().for_each(|l| shapes(&mut l.shapes, &f, 0));
            [&mut m.title_style, &mut m.body_style, &mut m.other_style].into_iter().for_each(|l| styles(l, &f));
        }
        styles(&mut doc.default_text_style, &f);
        Ok(())
    })?;
    ok()
}

pub(super) fn highlight(s: &mut Session, p: &Value) -> Result<Value> {
    let c = color_param(p, "color");
    if c.is_none() && p.get("color").is_some_and(|v| !v.is_null()) {
        return Err(bad("format.highlight", "`color` is not a valid colour"));
    }
    format_run(s, &move |r| r.highlight = c.clone())
}

pub(super) fn caps(s: &mut Session, p: &Value) -> Result<Value> {
    let c = match str_param(p, "caps").unwrap_or("none") {
        "small" => Caps::Small,
        "all" => Caps::All,
        _ => Caps::None,
    };
    format_run(s, &move |r| r.caps = Some(c))
}

pub(super) fn spacing(s: &mut Session, p: &Value) -> Result<Value> {
    let v = f64_param(p, "pt").unwrap_or(0.0).clamp(-100.0, 400.0);
    format_run(s, &move |r| r.spacing = Some(v))
}

/// Character formatting applied together, so the Font dialog is one undo step.
struct FontEdits {
    family: Option<String>,
    size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<String>,
    color: Option<deckcraft_model::ColorRef>,
    strike: Option<Strike>,
    baseline: Option<f64>,
    caps: Option<Caps>,
    spacing: Option<f64>,
}

impl FontEdits {
    fn is_empty(&self) -> bool {
        self.family.is_none()
            && self.size.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underline.is_none()
            && self.color.is_none()
            && self.strike.is_none()
            && self.baseline.is_none()
            && self.caps.is_none()
            && self.spacing.is_none()
    }

    /// The settings that are neither the size nor the colour: what a SmartArt graphic keeps as its text look.
    fn look(&self) -> RunProps {
        RunProps {
            font: self.family.clone(),
            bold: self.bold,
            italic: self.italic,
            underline: self.underline.clone(),
            strike: self.strike,
            baseline: self.baseline,
            caps: self.caps,
            spacing: self.spacing,
            ..Default::default()
        }
    }

    fn write(&self, r: &mut RunProps) {
        if let Some(f) = &self.family {
            r.font = Some(f.clone());
        }
        if let Some(v) = self.size {
            r.size = Some(v);
        }
        if let Some(v) = self.bold {
            r.bold = Some(v);
        }
        if let Some(v) = self.italic {
            r.italic = Some(v);
        }
        if let Some(u) = &self.underline {
            r.underline = Some(u.clone());
        }
        if let Some(c) = &self.color {
            r.fill = Some(Fill::solid(c.clone()));
        }
        if let Some(v) = self.strike {
            r.strike = Some(v);
        }
        if let Some(v) = self.baseline {
            r.baseline = Some(v);
        }
        if let Some(v) = self.caps {
            r.caps = Some(v);
        }
        if let Some(v) = self.spacing {
            r.spacing = Some(v);
        }
    }
}

fn font_bool(p: &Value, key: &str) -> Result<Option<bool>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(bad("format.fontDialog", format!("`{key}` must be a bool"))),
    }
}

fn font_str<'a>(p: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(bad("format.fontDialog", format!("`{key}` must be a string"))),
    }
}

fn font_edits(p: &Value) -> Result<FontEdits> {
    let family = match font_str(p, "family")? {
        None => None,
        Some(s) => {
            let t = s.trim();
            if t.is_empty() || t.chars().count() > 200 {
                return Err(bad("format.fontDialog", "`family` must be 1–200 characters"));
            }
            Some(t.to_string())
        }
    };
    let size = match p.get("size") {
        None => None,
        Some(v) => {
            let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad("format.fontDialog", "`size` must be a finite number"))?;
            Some(n.clamp(1.0, 4000.0))
        }
    };
    let underline = match font_str(p, "underline")? {
        None => None,
        Some(s) => {
            if !matches!(s, "none" | "sng" | "dbl" | "heavy" | "dotted" | "dash" | "wavy") {
                return Err(bad("format.fontDialog", "`underline` must be none, sng, dbl, heavy, dotted, dash or wavy"));
            }
            Some(s.to_string())
        }
    };
    let color =
        if p.get("color").is_some() { Some(color_param(p, "color").ok_or_else(|| bad("format.fontDialog", "invalid `color`"))?) } else { None };
    let strike = match font_str(p, "strike")? {
        None => None,
        Some("none") => Some(Strike::None),
        Some("sng" | "single") => Some(Strike::Single),
        Some("dbl" | "double") => Some(Strike::Double),
        Some(_) => return Err(bad("format.fontDialog", "`strike` must be none, sng or dbl")),
    };
    let baseline = match p.get("baseline") {
        None => None,
        Some(Value::String(s)) => match s.as_str() {
            "none" => Some(0.0),
            "super" | "superscript" => Some(0.3),
            "sub" | "subscript" => Some(-0.25),
            _ => return Err(bad("format.fontDialog", "`baseline` must be none, super, sub or a fraction")),
        },
        Some(Value::Number(n)) => {
            let f = n.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad("format.fontDialog", "`baseline` must be finite"))?;
            Some(f.clamp(-1.0, 1.0))
        }
        Some(_) => return Err(bad("format.fontDialog", "`baseline` must be none, super, sub or a fraction")),
    };
    let caps = match font_str(p, "caps")? {
        None => None,
        Some("none") => Some(Caps::None),
        Some("small") => Some(Caps::Small),
        Some("all") => Some(Caps::All),
        Some(_) => return Err(bad("format.fontDialog", "`caps` must be none, small or all")),
    };
    let spacing = match p.get("spacing") {
        None => None,
        Some(v) => {
            let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad("format.fontDialog", "`spacing` must be a finite number"))?;
            Some(n.clamp(-100.0, 400.0))
        }
    };
    Ok(FontEdits { family, size, bold: font_bool(p, "bold")?, italic: font_bool(p, "italic")?, underline, color, strike, baseline, caps, spacing })
}

/// A colour as a `format.fontDialog` / `format.color` parameter, including transforms.
fn color_command_value(c: &deckcraft_model::ColorRef) -> Value {
    use deckcraft_model::ColorBase;
    let mut o = serde_json::Map::new();
    // An ordered list, so the order of the transforms and repeated ones such as `[inv, inv]` are kept.
    if !c.mods.is_empty() {
        o.insert("mods".into(), json!(c.mods));
    }
    // `#RRGGBB`, or `#RRGGBBAA` for a color that is not opaque.
    let hex = |c: &deckcraft_color::Rgba| if c.a == 255 { format!("#{}", c.hex()) } else { format!("#{}{:02X}", c.hex(), c.a) };
    // A preset or system name that `color_value` does not know (kept from an opened file) is given as
    // the color it is drawn with, so a caller that sends this `color` back gets a valid color. The
    // Font dialog sends no `color` when its Color field is untouched, so the run keeps the stored name.
    let base = match &c.base {
        ColorBase::Preset { name } if !deckcraft_color::is_preset_name(name) => ColorBase::Rgb { rgb: deckcraft_color::Rgba::BLACK },
        ColorBase::System { name, last } if !deckcraft_color::is_system_name(name) => ColorBase::Rgb { rgb: *last },
        b => b.clone(),
    };
    match &base {
        ColorBase::Rgb { rgb } if o.is_empty() => json!(hex(rgb)),
        ColorBase::Rgb { rgb } => {
            o.insert("rgb".into(), json!(hex(rgb)));
            Value::Object(o)
        }
        ColorBase::Scheme { slot } => {
            o.insert("scheme".into(), json!(slot.xml_name()));
            Value::Object(o)
        }
        ColorBase::Preset { name } => {
            o.insert("preset".into(), json!(name));
            Value::Object(o)
        }
        ColorBase::System { name, last } => {
            o.insert("system".into(), json!(name));
            o.insert("last".into(), json!(hex(last)));
            Value::Object(o)
        }
    }
}

/// The size the Font dialog opens with for graphic `gid`: the size its text shows (the smallest,
/// where the nodes differ), to the dialog's two decimals.
fn graphic_dialog_size(s: &Session, gid: ShapeId) -> Option<f64> {
    crate::cmd::smartart::shown_size(s, gid).map(|z| (z * 100.0).round() / 100.0)
}

/// The size the Font dialog opens with when only SmartArt graphics are selected: the first one's.
fn dialog_size_for_graphics(s: &Session) -> Option<f64> {
    let graphics = crate::cmd::smartart::selected_graphics(s);
    let only = s.doc().is_ok_and(|st| st.selection.text.is_none() && st.selection.shapes.len() == graphics.len());
    graphics.first().filter(|_| only).and_then(|gid| graphic_dialog_size(s, *gid))
}

/// The size the Font dialog opens with for the selection: the graphics' when only SmartArt graphics
/// are selected (a graphic has no text of its own), else the first selected run's.
fn dialog_size(s: &Session, run: &RunProps) -> f64 {
    dialog_size_for_graphics(s).or(run.size).unwrap_or(18.0)
}

/// The text look the Font dialog opens with when only SmartArt graphics are selected: the one set on the
/// first graphic (a graphic has no text of its own to read it from).
fn dialog_look_for_graphics(s: &Session) -> Option<RunProps> {
    let graphics = crate::cmd::smartart::selected_graphics(s);
    let st = s.doc().ok()?;
    if st.selection.text.is_some() || st.selection.shapes.len() != graphics.len() {
        return None;
    }
    st.shape(*graphics.first()?)?.diagram.as_ref()?.text_style.clone()
}

/// The settings of `look` that differ from `shown`, what the Font dialog opened with: the dialog sends every
/// setting back, and one left as it was shown is not the user's.
fn changed_look(look: RunProps, shown: &RunProps) -> RunProps {
    let near = |a: Option<f64>, b: Option<f64>| matches!((a, b), (Some(a), Some(b)) if (a - b).abs() < 1e-6);
    RunProps {
        font: look.font.filter(|f| shown.font.as_ref() != Some(f)),
        bold: look.bold.filter(|v| shown.bold != Some(*v)),
        italic: look.italic.filter(|v| shown.italic != Some(*v)),
        underline: look.underline.filter(|u| shown.underline.as_ref() != Some(u)),
        strike: look.strike.filter(|v| shown.strike != Some(*v)),
        baseline: look.baseline.filter(|v| !near(Some(*v), shown.baseline)),
        caps: look.caps.filter(|v| shown.caps != Some(*v)),
        spacing: look.spacing.filter(|v| !near(Some(*v), shown.spacing)),
        ..Default::default()
    }
}

fn font_dialog_params(s: &Session) -> Value {
    let mut r = current_run(s);
    r.size = Some(dialog_size(s, &r));
    if let Some(look) = dialog_look_for_graphics(s) {
        r.font = look.font.or(r.font);
        r.bold = look.bold.or(r.bold);
        r.italic = look.italic.or(r.italic);
        r.underline = look.underline.or(r.underline);
        r.strike = look.strike.or(r.strike);
        r.baseline = look.baseline.or(r.baseline);
        r.caps = look.caps.or(r.caps);
        r.spacing = look.spacing.or(r.spacing);
    }
    let family =
        s.doc().ok().and_then(|st| crate::cmd::text::ctx_for(&st.doc, &st.selection).map(|c| resolve::font_family(&c, &r))).unwrap_or_default();
    let baseline = r.baseline.unwrap_or(0.0);
    let mut v = json!({
        "family": family,
        "size": r.size.unwrap_or(18.0),
        "bold": r.bold.unwrap_or(false),
        "italic": r.italic.unwrap_or(false),
        "underline": r.underline.as_deref().filter(|u| *u != "none").unwrap_or("none"),
        "strike": match r.strike {
            Some(Strike::Double) => "dbl",
            Some(Strike::Single) => "sng",
            _ => "none",
        },
        "baseline": if baseline > 0.0 { "super" } else if baseline < 0.0 { "sub" } else { "none" },
        "caps": match r.caps {
            Some(Caps::Small) => "small",
            Some(Caps::All) => "all",
            _ => "none",
        },
        "spacing": r.spacing.unwrap_or(0.0),
    });
    if let Some(Fill::Solid { color }) = &r.fill {
        v["color"] = color_command_value(color);
    }
    v
}

pub(super) fn font_dialog(s: &mut Session, p: &Value) -> Result<Value> {
    let edits = font_edits(p)?;
    if edits.is_empty() {
        s.ui_requests.push(crate::UiRequest::Dialog { id: "font".into(), params: font_dialog_params(s) });
        return ok();
    }
    // A selected SmartArt graphic: every setting of the dialog is the diagram's, like format.size and format.color
    // (size, colour) and the text look the layout applies (the rest), so it lasts across a regenerate.
    // The dialog sends the size it opened with when the user leaves Size alone. That is no new
    // size for any selected graphic, whatever it shows (the first graphic's size, or the first
    // run's when other shapes are selected too), so an automatically sized graphic stays
    // automatic. A size typed equal to the one the dialog opened with cannot be told from it.
    let opened = dialog_size(s, &current_run(s));
    let size = edits.size.map(|z| z.clamp(1.0, 4000.0)).filter(|z| (opened - z).abs() >= 0.01);
    // The other settings come back as the dialog showed them too: only the ones the user changed are the
    // graphic's, so a new colour does not also set every node to not bold and one fixed family.
    let mut shown = font_dialog_params(s);
    if let Some(o) = shown.as_object_mut() {
        o.retain(|k, v| !matches!(k.as_str(), "color" | "size") && v.as_str() != Some(""));
    }
    let shown = font_edits(&shown).map(|e| e.look()).unwrap_or_default();
    let (color, look) = (edits.color.clone(), changed_look(edits.look(), &shown));
    let graphic = move |s: &mut Session, gid| {
        if let Some(z) = size {
            crate::cmd::smartart::set_font_size(s, gid, Some(z), "format.fontDialog")?;
        }
        if let Some(c) = color.clone() {
            crate::cmd::smartart::set_text_color(s, gid, c, "format.fontDialog")?;
        }
        if look != RunProps::default() {
            crate::cmd::smartart::set_text_props(s, gid, look.clone(), "format.fontDialog")?;
        }
        Ok(())
    };
    if let Some(r) = on_graphics(s, graphic, |s| format_run(s, &|r| edits.write(r))) {
        return r;
    }
    format_run(s, &|r| edits.write(r))
}

pub(super) fn clear(s: &mut Session, _p: &Value) -> Result<Value> {
    // A selected SmartArt graphic: all its text formatting goes (colour, size and the rest), as on text.
    let graphic = |s: &mut Session, gid| crate::cmd::smartart::clear_text_look(s, gid, "format.clear");
    if let Some(r) =
        on_graphics(s, graphic, |s| format_run(s, &|r| *r = RunProps { lang: r.lang.clone(), link: r.link.clone(), ..Default::default() }))
    {
        return r;
    }
    format_run(s, &|r| *r = RunProps { lang: r.lang.clone(), link: r.link.clone(), ..Default::default() })
}
