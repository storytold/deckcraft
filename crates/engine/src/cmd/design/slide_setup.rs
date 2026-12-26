use super::{
    Arc, NO_ID_SPACE, PhType, Result, Run, RunKind, Session, Shape, ShapeId, Size, TextBody, Value, bad, bool_or, bool_param, defaults, f64_param,
    json, ok, str_param,
};
use deckcraft_model::{Presentation, Slide, resolve};

/// The size unsized table-cell text draws at, per outline level 0–8: the master's other-text
/// style, then the presentation default text style, then 18 pt — the order `resolve::level_style`
/// resolves a table cell in. A cell with no size of its own is materialised at this size (scaled)
/// when the slide size changes, so it tracks the slide instead of jumping to a scaled 18 pt in a
/// deck whose other-text style is smaller (or larger).
pub(super) fn cell_default_sizes(other: &deckcraft_model::text::ListStyle, default: &deckcraft_model::text::ListStyle) -> [f64; 9] {
    std::array::from_fn(|i| {
        let level = i as u8;
        other.level(level).and_then(|l| l.run.size).or_else(|| default.level(level).and_then(|l| l.run.size)).unwrap_or(18.0)
    })
}

/// How far `scale_shapes` stretches things: geometry by `sx`/`sy` (plus the `ox`/`oy` offset),
/// shape text sizes by `k`, and table cell text and margins by `table_k`. `cell_sizes` is the
/// unsized-cell-text size per outline level (see `cell_default_sizes`).
pub(super) struct ShapeScale {
    pub(super) sx: f64,
    pub(super) sy: f64,
    pub(super) k: f64,
    pub(super) table_k: f64,
    pub(super) cell_sizes: [f64; 9],
    pub(super) ox: f64,
    pub(super) oy: f64,
}

pub(super) fn scale_shapes(shapes: &mut [Shape], scale: ShapeScale) {
    let ShapeScale { sx, sy, k, table_k, cell_sizes, ox, oy } = scale;
    for sh in shapes {
        if let Some(x) = sh.xfrm.as_mut() {
            x.x = x.x * sx + ox;
            x.y = x.y * sy + oy;
            x.w *= sx;
            x.h *= sy;
        }
        if let Some(t) = sh.text.as_mut() {
            deckcraft_model::edit::format_all(t, &|r| {
                if let Some(sz) = r.size.as_mut() {
                    *sz = (*sz * k).max(1.0);
                }
            });
        }
        if let deckcraft_model::ShapeKind::Table(table) = &mut sh.kind {
            for col in &mut table.cols {
                *col *= sx;
            }
            for row in &mut table.rows {
                row.height *= sy;
                for cell in &mut row.cells {
                    if table_k != 1.0 {
                        let margins = cell.margins.unwrap_or([7.2, 7.2, 3.6, 3.6]);
                        cell.margins = Some(margins.map(|margin| margin * table_k));
                    }
                    for paragraph in &mut cell.text.paragraphs {
                        // What unsized text at this level draws at, scaled with the slide: the
                        // cell's own list-style size for the level if it has one (cells draw
                        // through a stand-in shape carrying the cell text, whose list style
                        // `level_style` reads first), else the master's other-text size.
                        let default_size = cell
                            .text
                            .list_style
                            .level(paragraph.level)
                            .and_then(|l| l.run.size)
                            .or_else(|| cell_sizes.get(paragraph.level as usize).copied())
                            .unwrap_or(18.0);
                        if let Some(size) = paragraph.def_props.size.as_mut() {
                            *size = (*size * table_k).max(1.0);
                        }
                        // The paragraph mark sizes empty paragraphs and cells, which have no runs.
                        if let Some(size) = paragraph.end_props.size.as_mut() {
                            *size = (*size * table_k).max(1.0);
                        } else if paragraph.def_props.size.is_none() && table_k != 1.0 {
                            paragraph.end_props.size = Some((default_size * table_k).max(1.0));
                        }
                        for run in &mut paragraph.runs {
                            if let Some(size) = run.props.size.as_mut() {
                                *size = (*size * table_k).max(1.0);
                            } else if paragraph.def_props.size.is_none() && table_k != 1.0 {
                                // Table cells without explicit sizes use the other-text default.
                                run.props.size = Some((default_size * table_k).max(1.0));
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The supported slide dimensions in points.
pub const SLIDE_SIZE_RANGE: std::ops::RangeInclusive<f64> = 72.0..=4032.0;

pub(super) fn slide_size(s: &mut Session, p: &Value) -> Result<Value> {
    let size = if let Some(pre) = str_param(p, "preset") {
        let k = pre.to_ascii_lowercase();
        let found = defaults::SLIDE_SIZES.iter().find(|(l, _, _)| l.to_ascii_lowercase().starts_with(&k) || l.to_ascii_lowercase().contains(&k));
        let (_, w, h) = found.ok_or_else(|| bad("design.slideSize", format!("unknown preset `{pre}`")))?;
        Size::new(*w, *h)
    } else {
        Size::new(
            f64_param(p, "w").ok_or_else(|| bad("design.slideSize", "missing `w`"))?.clamp(*SLIDE_SIZE_RANGE.start(), *SLIDE_SIZE_RANGE.end()),
            f64_param(p, "h").ok_or_else(|| bad("design.slideSize", "missing `h`"))?.clamp(*SLIDE_SIZE_RANGE.start(), *SLIDE_SIZE_RANGE.end()),
        )
    };
    let size = match str_param(p, "orientation") {
        Some("portrait") if size.width > size.height => Size::new(size.height, size.width),
        Some("landscape") if size.height > size.width => Size::new(size.height, size.width),
        Some("portrait" | "landscape") | None => size,
        Some(o) => return Err(bad("design.slideSize", format!("unknown orientation `{o}`"))),
    };
    let mode = str_param(p, "scale").unwrap_or("ensureFit").to_string();
    s.edit(|doc, _| {
        let old = doc.slide_size;
        let (sx, sy) = (size.width / old.width.max(1.0), size.height / old.height.max(1.0));
        let (sx, sy, k, ox, oy) = match mode.as_str() {
            "none" => (1.0, 1.0, 1.0, 0.0, 0.0),
            "maximize" => {
                let k = sx.max(sy);
                (k, k, k, (size.width - old.width * k) / 2.0, (size.height - old.height * k) / 2.0)
            }
            _ => {
                let k = sx.min(sy);
                (k, k, k, (size.width - old.width * k) / 2.0, (size.height - old.height * k) / 2.0)
            }
        };
        // Masters and layouts stretch to the new size; slides scale by mode.
        let (msx, msy) = (size.width / old.width.max(1.0), size.height / old.height.max(1.0));
        let mk = msx.min(msy);
        // Each master's own other-text sizes: collected first, while the masters are only read.
        let master_sizes: Vec<[f64; 9]> = doc.masters.iter().map(|m| cell_default_sizes(&m.other_style, &doc.default_text_style)).collect();
        for (m, cell_sizes) in doc.masters.iter_mut().zip(master_sizes) {
            let m = Arc::make_mut(m);
            scale_shapes(&mut m.shapes, ShapeScale { sx: msx, sy: msy, k: 1.0, table_k: mk, cell_sizes, ox: 0.0, oy: 0.0 });
            for l in &mut m.layouts {
                scale_shapes(&mut l.shapes, ShapeScale { sx: msx, sy: msy, k: 1.0, table_k: mk, cell_sizes, ox: 0.0, oy: 0.0 });
            }
        }
        // A slide's cells take their sizes from the other-text style of the slide's own master.
        let slide_sizes: Vec<[f64; 9]> = doc
            .slides
            .iter()
            .map(|sl| match doc.master_for(sl) {
                Some((master, _)) => cell_default_sizes(&master.other_style, &doc.default_text_style),
                None => cell_default_sizes(&deckcraft_model::text::ListStyle::default(), &doc.default_text_style),
            })
            .collect();
        for (sl, cell_sizes) in doc.slides.iter_mut().zip(slide_sizes) {
            scale_shapes(&mut Arc::make_mut(sl).shapes, ShapeScale { sx, sy, k, table_k: k, cell_sizes, ox, oy });
        }
        doc.slide_size = size;
        Ok(())
    })?;
    Ok(json!({"w": size.width, "h": size.height}))
}

pub(super) fn header_footer(s: &mut Session, p: &Value) -> Result<Value> {
    s.edit(|doc, sel| {
        let hf = &mut doc.header_footer;
        if let Some(v) = bool_param(p, "date") {
            hf.date = v;
        }
        if let Some(v) = str_param(p, "dateText") {
            hf.date_text = v.into();
        }
        if let Some(v) = str_param(p, "dateFormat") {
            // Refused rather than ignored: a format that renders nothing would leave the
            // placeholder showing its saved text for ever.
            if !deckcraft_text::datetime::DATE_KINDS.contains(&v) {
                return Err(bad("design.headerFooter", "dateFormat: one of datetime1…datetime13"));
            }
            hf.date_format = v.into();
        }
        if let Some(v) = bool_param(p, "slideNumber") {
            hf.slide_number = v;
        }
        if let Some(v) = bool_param(p, "footer") {
            hf.footer = v;
        }
        if let Some(v) = str_param(p, "footerText") {
            hf.footer_text = v.into();
            hf.footer = hf.footer || !v.is_empty();
        }
        if let Some(v) = bool_param(p, "hideOnTitle") {
            hf.hide_on_title = v;
        }
        let hf = hf.clone();
        let lang = crate::deck_lang(doc);
        let date_given = str_param(p, "dateText").is_some();
        let format_given = str_param(p, "dateFormat").is_some();
        let all = bool_or(p, "all", true);
        let list: Vec<usize> = if all { (0..doc.slides.len()).collect() } else { vec![sel.slide] };
        for i in list {
            let Some(layout) = doc.slides.get(i).map(|x| x.layout) else { continue };
            let lay = doc.layout(layout).map(|(_, l)| l.clone());
            let is_title = lay.as_ref().is_some_and(|l| l.kind == deckcraft_model::LayoutType::Title);
            let want = |k: PhType| {
                !(hf.hide_on_title && is_title)
                    && match k {
                        PhType::Date => hf.date,
                        PhType::SlideNum => hf.slide_number,
                        PhType::Footer => hf.footer,
                        _ => false,
                    }
            };
            let mut new_ids = vec![];
            for _ in 0..3 {
                new_ids.push(ShapeId(doc.alloc_id().ok_or_else(|| bad("design.headerFooter", NO_ID_SPACE))?));
            }
            // The language a date would take from the layout and master styles when it names none.
            let inherited = doc.slides.get(i).and_then(|sl| date_lang(doc, sl, lay.as_ref()));
            let field_langs = doc.slides.get(i).map(|sl| date_field_langs(doc, sl)).unwrap_or_default();
            let Some(sl) = doc.slides.get_mut(i) else { continue };
            let sl = Arc::make_mut(sl);
            for (n, k) in [PhType::Date, PhType::Footer, PhType::SlideNum].into_iter().enumerate() {
                let has = sl.shapes.iter().position(|x| x.ph_type() == Some(k));
                match (has, want(k)) {
                    (Some(pos), false) => {
                        sl.shapes.remove(pos);
                    }
                    (None, true) => {
                        let lp = lay.as_ref().and_then(|l| l.shapes.iter().find(|x| x.ph_type() == Some(k)).cloned());
                        let Some(lp) = lp else { continue };
                        let body = match k {
                            PhType::SlideNum => TextBody {
                                paragraphs: vec![deckcraft_model::Paragraph {
                                    runs: vec![Run {
                                        text: "‹#›".into(),
                                        props: Default::default(),
                                        kind: RunKind::Field { field: "slidenum".into() },
                                    }],
                                    ..Default::default()
                                }],
                                ..Default::default()
                            },
                            PhType::Date if hf.date_text.is_empty() => {
                                let (text, lang) = date_now(&hf.date_format, [inherited.as_deref(), lang.as_deref()]);
                                TextBody {
                                    paragraphs: vec![deckcraft_model::Paragraph {
                                        runs: vec![Run {
                                            text,
                                            props: deckcraft_model::text::RunProps { lang, ..Default::default() },
                                            kind: RunKind::Field { field: date_kind(&hf.date_format).into() },
                                        }],
                                        ..Default::default()
                                    }],
                                    ..Default::default()
                                }
                            }
                            PhType::Date => TextBody::from_text(&hf.date_text),
                            _ => TextBody::from_text(&hf.footer_text),
                        };
                        sl.shapes.push(Shape {
                            id: new_ids.get(n).copied().unwrap_or_default(),
                            name: lp.name.clone(),
                            ph: lp.ph.clone(),
                            text: Some(body),
                            ..Default::default()
                        });
                    }
                    (Some(pos), true) if k == PhType::Footer => {
                        if let Some(sh) = sl.shapes.get_mut(pos) {
                            sh.text = Some(TextBody::from_text(&hf.footer_text));
                        }
                    }
                    (Some(pos), true) if k == PhType::Date && (date_given || format_given) => {
                        if let Some(sh) = sl.shapes.get_mut(pos) {
                            // The deck's format always travels; whether the caller asked for it
                            // is what decides if it may rewrite a field the slide already has
                            // (see `set_date`).
                            set_date(sh, (&hf.date_text, &hf.date_format, format_given), (inherited.as_deref(), &field_langs), lang.as_deref());
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    })?;
    ok()
}

/// The date field type `format` names, `datetime1` when it is empty or unknown.
fn date_kind(format: &str) -> &str {
    if deckcraft_text::datetime::DATE_KINDS.contains(&format) { format } else { "datetime1" }
}

/// The saved text of a date field of `format`, as it shows now, and the language it is in: the first
/// of `langs` that can write the format, else US English. The field has to name it: one in a language
/// that can't write its format, its own or one from the master's styles, keeps this day's text for ever.
pub(crate) fn date_now<'a>(format: &str, langs: impl IntoIterator<Item = Option<&'a str>>) -> (String, Option<String>) {
    use deckcraft_text::datetime::{DateTime, field_text};
    let kind = date_kind(format);
    let lang = date_format_lang(kind, langs);
    (DateTime::now_local().and_then(|now| field_text(kind, Some(lang), now)).unwrap_or_else(today), Some(lang.to_owned()))
}

/// The language a date of `format` is written in: the first of `langs` that can write it, else US English.
pub fn date_format_lang<'a>(format: &str, langs: impl IntoIterator<Item = Option<&'a str>>) -> &'a str {
    langs.into_iter().flatten().find(|l| deckcraft_text::datetime::can_write(format, Some(l))).unwrap_or("en-US")
}

/// The languages the slides show their dates in ([`date_lang`]), each once, that of slide `first` first.
pub fn date_langs(doc: &Presentation, first: usize) -> Vec<Option<String>> {
    let mut found = Vec::new();
    for sl in doc.slides.get(first).into_iter().chain(&doc.slides) {
        let lang = date_lang(doc, sl, doc.layout(sl.layout).map(|(_, l)| l));
        if !found.contains(&lang) {
            found.push(lang);
        }
    }
    found
}

/// The language `slide` shows its date in: that of the date field, else of the placeholder's first
/// run, with what the paragraph, layout and master styles say. A slide without the placeholder has
/// the one `layout` would give it. `None` where nothing says one.
pub(crate) fn date_lang(doc: &Presentation, slide: &Slide, layout: Option<&deckcraft_model::Layout>) -> Option<String> {
    let is_date = |x: &&Shape| x.ph_type() == Some(PhType::Date);
    let (own, given) = (slide.shapes.iter().find(is_date), layout.and_then(|l| l.shapes.iter().find(is_date)));
    let from_layout = given.map(|x| Shape { ph: x.ph.clone(), ..Default::default() });
    let ctx = resolve::Ctx::for_slide(doc, slide)?;
    shape_date_lang(&ctx, own.or(from_layout.as_ref())?)
}

/// [`date_lang`] of the date placeholder `sh`.
pub(crate) fn shape_date_lang(ctx: &resolve::Ctx, sh: &Shape) -> Option<String> {
    let runs = || sh.text.iter().flat_map(|t| &t.paragraphs).flat_map(|p| p.runs.iter().map(move |r| (p, r)));
    let empty = deckcraft_model::Paragraph::default();
    let found = runs().find(|(_, r)| date_field(r).is_some()).or_else(|| runs().next());
    let (para, props) = found.map_or((&empty, &empty.end_props), |(p, r)| (p, &r.props));
    resolve::run(ctx, sh, para, props).lang
}

/// The language each date field in `slide`'s date placeholder shows its date in, in reading order.
fn date_field_langs(doc: &Presentation, slide: &Slide) -> Vec<Option<String>> {
    let Some(sh) = slide.shapes.iter().find(|x| x.ph_type() == Some(PhType::Date)) else { return Vec::new() };
    let Some(ctx) = resolve::Ctx::for_slide(doc, slide) else { return Vec::new() };
    let runs = sh.text.iter().flat_map(|t| &t.paragraphs).flat_map(|p| p.runs.iter().map(move |r| (p, r)));
    runs.filter(|(_, r)| date_field(r).is_some()).map(|(p, r)| resolve::run(&ctx, sh, p, &r.props).lang).collect()
}

/// The field type of a run that shows an automatic date.
fn date_field(r: &Run) -> Option<&String> {
    match &r.kind {
        RunKind::Field { field } if deckcraft_text::datetime::is_date_field(field) => Some(field),
        _ => None,
    }
}

/// Point a slide's date placeholder at a fixed date (its own plain text) or, for an empty
/// `fixed`, at an automatic date field.
///
/// `format_given` is whether the caller named a format. The dialog always sends `dateText`, so an
/// Apply with no format selection reached here carrying the deck's global format and rewrote a
/// slide's own `datetime11` field to it -- a format the caller never mentioned. A field the slide
/// already has therefore keeps its own format unless one was asked for.
///
/// That holds only where there *is* a field to keep. A placeholder showing a fixed date has no
/// date field and no format of its own, so clearing `dateText` without naming a format used to
/// build a `datetime1`: a slide that went from `datetime11` to fixed text and back came away on
/// the short date. With nothing to preserve, the deck's remembered format is the right one to
/// take (noted in review).
///
/// The date is in the language the placeholder shows, `shown` (see [`date_lang`]), else in the
/// deck's, `deck`. Each field that keeps its format but has no language (`fields`, see
/// [`date_field_langs`]) takes the deck's too, in place: the text around it stays. One of a type that
/// isn't known keeps its saved text.
fn set_date(
    sh: &mut Shape,
    (fixed, format, format_given): (&str, &str, bool),
    (shown, fields): (Option<&str>, &[Option<String>]),
    deck: Option<&str>,
) {
    use deckcraft_text::datetime::can_write;
    let runs = || sh.text.iter().flat_map(|t| &t.paragraphs).flat_map(|p| &p.runs);
    let field_run = runs().find(|r| date_field(r).is_some());
    let field_now = field_run.and_then(date_field).cloned();
    let mut props = runs().next().map(|r| r.props.clone()).unwrap_or_default();
    let want = date_kind(format);
    let (text, kind) = match (fixed, field_now) {
        // Automatic: keep the field, but follow a format that has changed, or that was asked for
        // and stands still in the field's language.
        ("", Some(now)) if !format_given || (now == want && can_write(want, shown)) => {
            let runs = sh.text.iter_mut().flat_map(|t| &mut t.paragraphs).flat_map(|p| &mut p.runs);
            for (r, _) in runs.filter(|r| date_field(r).is_some()).zip(fields).filter(|(_, lang)| lang.is_none()) {
                let Some(kind) = date_field(r).filter(|kind| deck.is_some_and(|l| can_write(kind, Some(l)))) else { continue };
                (r.text, r.props.lang) = date_now(kind, [deck]);
            }
            return;
        }
        ("", _) => {
            if let Some(r) = field_run {
                props = r.props.clone();
            }
            let (text, lang) = date_now(want, [shown, deck]);
            props.lang = lang;
            (text, RunKind::Field { field: want.into() })
        }
        (_, None) if sh.text.as_ref().is_some_and(|t| t.text() == fixed) => return,
        _ => {
            // Named on the run: the paragraph that may have given it is replaced.
            props.lang = shown.or(deck).map(str::to_owned);
            (fixed.to_string(), RunKind::Text)
        }
    };
    let para = deckcraft_model::Paragraph { runs: vec![Run { text, props, kind }], ..Default::default() };
    sh.text = Some(TextBody { paragraphs: vec![para], ..sh.text.clone().unwrap_or_default() });
}

/// Today's local date as a `datetime1` field shows it (M/D/YYYY): the saved text of a new date
/// field. Empty where there is no clock (wasm).
pub fn today() -> String {
    date_field_text("datetime1")
}

/// What date field `kind` shows now (empty if unknown or there is no clock).
pub fn date_field_text(kind: &str) -> String {
    use deckcraft_text::datetime::{DateTime, field_text};
    DateTime::now_local().and_then(|now| field_text(kind, None, now)).unwrap_or_default()
}

/// Days since 1970-01-01 → (year, month, day), exact for every `i64`.
pub fn civil(z: i64) -> (i64, u32, u32) {
    use chrono::Datelike;
    // `NaiveDate` covers only about ±262143 years, and the Gregorian calendar repeats every 400
    // years (146_097 days). chrono converts the day within its cycle and whole cycles go back
    // into the year (an i128 for i64::MAX/MIN). 1970-01-01 is `num_days_from_ce` 719_163, and
    // 0..146_097 days from it always fits.
    let (cycles, rest) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    match i32::try_from(rest + 719_163).ok().and_then(chrono::NaiveDate::from_num_days_from_ce_opt) {
        Some(d) => {
            let y = i128::from(d.year()) + i128::from(cycles) * 400;
            (i64::try_from(y).unwrap_or(if y < 0 { i64::MIN } else { i64::MAX }), d.month(), d.day())
        }
        None => (1970, 1, 1),
    }
}

#[cfg(test)]
mod header_footer_date_tests {
    use deckcraft_model::PhType;
    use deckcraft_model::text::RunKind;
    use serde_json::json;

    use crate::Session;

    /// The date field of the Date placeholders of every slide: (saved text, field type).
    fn dates(s: &Session) -> Vec<(String, Option<String>)> {
        let d = &s.doc().unwrap().doc;
        d.slides
            .iter()
            .flat_map(|sl| sl.shapes.iter())
            .filter(|sh| sh.ph_type() == Some(PhType::Date))
            .flat_map(|sh| sh.text.iter())
            .flat_map(|t| t.paragraphs.iter())
            .flat_map(|p| p.runs.iter())
            .map(|r| {
                let kind = match &r.kind {
                    RunKind::Field { field } => Some(field.clone()),
                    _ => None,
                };
                (r.text.clone(), kind)
            })
            .collect()
    }

    fn sample(kind: &str) -> String {
        let now = deckcraft_text::datetime::DateTime::now_local().expect("a local date");
        deckcraft_text::datetime::field_text(kind, None, now).expect("a sample")
    }

    /// Runs `design.headerFooter` and checks the slide's date run is an automatic `kind` field.
    /// The clock is read before and after the command, so a second ticking over between the
    /// command and the read cannot fail the comparison. Returns the run text.
    fn run_automatic(s: &mut Session, params: serde_json::Value, kind: &str) -> String {
        let before = sample(kind);
        s.execute("design.headerFooter", &params).unwrap();
        let after = sample(kind);
        let got = dates(s);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1.as_deref(), Some(kind));
        assert!(got[0].0 == before || got[0].0 == after, "{got:?} is neither {before:?} nor {after:?}");
        got[0].0.clone()
    }

    /// The dialog always sends `dateText`, so an Apply with no format selection reached
    /// `set_date` with the deck's global format and rewrote a slide's own date field to it. The
    /// format the caller did not mention is not a format the caller asked for (noted in review).
    #[test]
    fn an_apply_with_no_format_leaves_each_slides_own_format_alone() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("design.headerFooter", &json!({"date": true, "dateFormat": "datetime11", "all": true})).unwrap();
        let kinds = |s: &Session| dates(s).into_iter().map(|(_, k)| k).collect::<Vec<_>>();
        assert_eq!(kinds(&s), vec![Some("datetime11".to_string()); 2], "both slides start on the time format");

        // One slide alone takes a different format, which also becomes the deck's global one.
        s.execute("design.headerFooter", &json!({"date": true, "dateFormat": "datetime5", "all": false})).unwrap();
        assert_eq!(kinds(&s), vec![Some("datetime11".to_string()), Some("datetime5".to_string())]);
        assert_eq!(s.doc().unwrap().doc.header_footer.date_format, "datetime5");

        // Apply with no `dateFormat`: the first slide keeps datetime11 rather than being rewritten
        // to the global datetime5.
        s.execute("design.headerFooter", &json!({"date": true, "dateText": "", "all": true})).unwrap();
        assert_eq!(kinds(&s), vec![Some("datetime11".to_string()), Some("datetime5".to_string())], "neither slide was rewritten");

        // And a format that *is* given still reaches every slide, so the guard is not a block.
        s.execute("design.headerFooter", &json!({"date": true, "dateFormat": "datetime2", "all": true})).unwrap();
        assert_eq!(kinds(&s), vec![Some("datetime2".to_string()); 2], "a format the caller asked for still applies");
    }

    /// A fixed date is plain text, so the placeholder has no date field and no format of its
    /// own. Clearing `dateText` without naming a format therefore has nothing to preserve, and
    /// built a `datetime1`: a slide that went from `datetime11` to fixed text and back came away
    /// on the short date (noted in review).
    #[test]
    fn a_fixed_date_turned_automatic_again_comes_back_on_the_remembered_format() {
        let mut s = Session::with_new();
        run_automatic(&mut s, json!({"date": true, "dateFormat": "datetime11", "all": true}), "datetime11");

        s.execute("design.headerFooter", &json!({"date": true, "dateText": "4 July 1776", "all": true})).unwrap();
        assert_eq!(dates(&s), vec![("4 July 1776".to_string(), None)], "fixed: plain text, no field");

        // No `dateFormat` in this call, which is what the dialog sends on an Apply.
        run_automatic(&mut s, json!({"date": true, "dateText": "", "all": true}), "datetime11");

        // And the guard this must not undo: where there *is* a field, an Apply naming no format
        // still leaves the slide's own format alone, although the deck's format now reaches
        // `set_date` either way.
        s.execute("design.headerFooter", &json!({"date": true, "dateFormat": "datetime5", "all": false})).unwrap();
        s.execute("design.headerFooter", &json!({"date": true, "dateText": "", "all": true})).unwrap();
        assert_eq!(dates(&s)[0].1.as_deref(), Some("datetime5"), "the slide's own format survives");
    }

    /// Header & Footer's automatic date takes the format it is given. `HeaderFooter::date_format`
    /// existed for this and was never read: the placeholder was always `datetime1`, and a
    /// `dateFormat` parameter was accepted and silently dropped.
    #[test]
    fn the_automatic_date_takes_the_format_it_is_given() {
        let mut s = Session::with_new();

        // Default: the short date, as before.
        run_automatic(&mut s, json!({"date": true, "dateText": "", "all": true}), "datetime1");

        // A format: the field type changes and the saved text is that format's.
        run_automatic(&mut s, json!({"date": true, "dateFormat": "datetime5", "all": true}), "datetime5");
        assert_eq!(s.doc().unwrap().doc.header_footer.date_format, "datetime5");

        // A time format works the same way, and these two differ, so the format is really read.
        let time = run_automatic(&mut s, json!({"date": true, "dateFormat": "datetime11", "all": true}), "datetime11");
        assert_ne!(time, sample("datetime5"));

        // Asking again changes nothing (and does not rewrite the run).
        let again = run_automatic(&mut s, json!({"date": true, "dateFormat": "datetime11", "all": true}), "datetime11");
        assert_eq!(again, time);

        // A fixed date still wins: plain text, no field.
        s.execute("design.headerFooter", &json!({"date": true, "dateText": "4 July 1776", "all": true})).unwrap();
        assert_eq!(dates(&s), vec![("4 July 1776".to_string(), None)]);

        // Back to automatic: the remembered format comes back, not datetime1.
        run_automatic(&mut s, json!({"date": true, "dateText": "", "dateFormat": "datetime11", "all": true}), "datetime11");

        // An unknown format is refused rather than ignored, and changes nothing.
        for bad in ["datetime0", "datetime14", "nonsense", ""] {
            assert!(s.execute("design.headerFooter", &json!({"date": true, "dateFormat": bad})).is_err(), "{bad}");
        }
        assert_eq!(s.doc().unwrap().doc.header_footer.date_format, "datetime11");
        let got = dates(&s);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1.as_deref(), Some("datetime11"));
    }
}

#[cfg(test)]
mod table_scale_tests {
    use std::sync::Arc;

    use deckcraft_model::{Shape, ShapeKind, Table};
    use serde_json::json;

    use crate::Session;

    fn session_with_table() -> Session {
        let mut s = Session::with_new();
        s.edit(|doc, _| {
            let id = doc.alloc_id().ok_or_else(|| super::bad("test", "no id"))?;
            let mut table = Table::new(2, 2, 768.0, 40.0);
            if let Some(cell) = table.cell_mut(0, 0) {
                cell.grid_span = 2;
                cell.text = deckcraft_model::text::TextBody::from_text("Cell");
                if let Some(run) = cell.text.paragraphs.first_mut().and_then(|paragraph| paragraph.runs.first_mut()) {
                    run.props.size = Some(18.0);
                }
            }
            if let Some(cell) = table.cell_mut(0, 1) {
                cell.h_merge = true;
            }
            if let Some(cell) = table.cell_mut(1, 0) {
                cell.margins = Some([8.0, 6.0, 4.0, 2.0]);
                cell.text = deckcraft_model::text::TextBody::from_text("Default size");
            }
            let slide = doc.slides.get_mut(0).ok_or_else(|| super::bad("test", "no slide"))?;
            Arc::make_mut(slide).shapes.push(Shape {
                id: deckcraft_model::ShapeId(id),
                xfrm: Some(deckcraft_model::Xfrm::new(96.0, 180.0, 768.0, 80.0)),
                kind: ShapeKind::Table(table),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        s
    }

    fn table(s: &Session) -> &Table {
        s.doc().unwrap().doc.slides[0]
            .shapes
            .iter()
            .find_map(|shape| match &shape.kind {
                ShapeKind::Table(table) => Some(table),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn ensure_fit_scales_table_grid_cells_and_survives_undo_and_reopen() {
        let mut s = session_with_table();
        s.execute("design.slideSize", &json!({"w": 480, "h": 270, "scale": "ensureFit"})).unwrap();

        let t = table(&s);
        assert_eq!(t.width(), 384.0);
        assert_eq!(t.height(), 40.0);
        assert_eq!(t.cols, [192.0, 192.0]);
        assert_eq!(t.rows.iter().map(|row| row.height).collect::<Vec<_>>(), [20.0, 20.0]);
        assert_eq!(t.cell(0, 0).map(|cell| (cell.grid_span, cell.h_merge)), Some((2, false)));
        assert_eq!(t.cell(0, 1).map(|cell| cell.h_merge), Some(true));
        assert_eq!(t.cell(0, 0).and_then(|cell| cell.text.paragraphs.first()?.runs.first()?.props.size), Some(9.0));
        assert_eq!(t.cell(1, 0).and_then(|cell| cell.text.paragraphs.first()?.runs.first()?.props.size), Some(9.0));
        assert_eq!(t.cell(0, 0).and_then(|cell| cell.margins), Some([3.6, 3.6, 1.8, 1.8]));
        assert_eq!(t.cell(1, 0).and_then(|cell| cell.margins), Some([4.0, 3.0, 2.0, 1.0]));

        let saved = deckcraft_format::save(&s.doc().unwrap().doc).unwrap();
        let reopened = deckcraft_format::load(&saved).unwrap();
        let restored = reopened.slides[0]
            .shapes
            .iter()
            .find_map(|shape| match &shape.kind {
                ShapeKind::Table(table) => Some(table),
                _ => None,
            })
            .unwrap();
        assert_eq!(restored.width(), 384.0);
        assert_eq!(restored.height(), 40.0);
        assert_eq!(restored.cell(0, 1).map(|cell| cell.h_merge), Some(true));

        s.execute("edit.undo", &json!({})).unwrap();
        let t = table(&s);
        assert_eq!(t.width(), 768.0);
        assert_eq!(t.height(), 80.0);
        assert_eq!(t.cell(0, 0).and_then(|cell| cell.text.paragraphs.first()?.runs.first()?.props.size), Some(18.0));
        assert_eq!(t.cell(0, 0).and_then(|cell| cell.margins), None);
    }

    #[test]
    fn ensure_fit_shrinks_empty_table_cells_so_rows_do_not_grow() {
        let mut s = Session::with_new();
        let id = s.execute("insert.table", &json!({"rows": 2, "cols": 2, "rect": [80.0, 90.0, 400.0, 80.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("design.slideSize", &json!({"w": 480, "h": 270, "scale": "ensureFit"})).unwrap();
        let d = s.doc().unwrap();
        let sh = d.shape(deckcraft_model::ShapeId(id as u32)).unwrap();
        let ShapeKind::Table(t) = &sh.kind else { panic!("not a table") };
        let stored: Vec<f64> = t.rows.iter().map(|row| row.height).collect();
        let drawn = crate::cmd::table_drawn_heights(&d.doc, &d.selection, t);
        for (stored, drawn) in stored.iter().zip(&drawn) {
            assert!((stored - drawn).abs() < 1e-6, "stored {stored:?} drawn {drawn:?}");
        }
    }

    #[test]
    fn master_text_keeps_its_size_while_master_table_text_scales() {
        let mut s = session_with_table();
        s.edit(|doc, _| {
            let table = doc.slides[0].shapes.iter().find(|shape| matches!(shape.kind, ShapeKind::Table(_))).cloned();
            let mut text = deckcraft_model::text::TextBody::from_text("Confidential");
            deckcraft_model::edit::format_all(&mut text, &|run| run.size = Some(18.0));
            let master = Arc::make_mut(doc.masters.get_mut(0).ok_or_else(|| super::bad("test", "no master"))?);
            master.shapes = table.into_iter().chain([Shape { text: Some(text), ..Default::default() }]).collect();
            Ok(())
        })
        .unwrap();
        s.execute("design.slideSize", &json!({"w": 720, "h": 540, "scale": "none"})).unwrap();

        let shapes = &s.doc().unwrap().doc.masters[0].shapes;
        let caption = shapes.iter().find_map(|shape| shape.text.as_ref()?.paragraphs.first()?.runs.first()?.props.size);
        assert_eq!(caption, Some(18.0));
        let cell = shapes.iter().find_map(|shape| match &shape.kind {
            ShapeKind::Table(table) => table.cell(0, 0)?.text.paragraphs.first()?.runs.first()?.props.size,
            _ => None,
        });
        assert!(cell.is_some_and(|size| size < 18.0), "{cell:?}");
    }

    /// Unsized cell text materialises at the master's other-text size for its outline level
    /// (times the scale), not at a scaled 18 pt: in a deck whose other style is 12 pt, an
    /// Ensure Fit at half size takes unsized cells from 12 pt to 6 pt, not up to 9 pt. A level
    /// the other style leaves unsized takes the presentation default style's size, as drawn,
    /// and a cell list-style size for the level beats the master's, as drawn.
    #[test]
    fn ensure_fit_scales_unsized_cell_text_by_the_other_style_size_at_its_level() {
        let mut s = session_with_table();
        s.edit(|doc, _| {
            let sized = |pt: f64| deckcraft_model::text::LevelStyle {
                run: deckcraft_model::text::RunProps { size: Some(pt), ..Default::default() },
                ..Default::default()
            };
            doc.default_text_style.set(2, sized(30.0));
            let master = Arc::make_mut(doc.masters.get_mut(0).ok_or_else(|| super::bad("test", "no master"))?);
            master.other_style.set(0, sized(12.0));
            master.other_style.set(1, sized(8.0));
            master.other_style.set(2, deckcraft_model::text::LevelStyle::default());
            let slide = doc.slides.get_mut(0).ok_or_else(|| super::bad("test", "no slide"))?;
            let shape = Arc::make_mut(slide)
                .shapes
                .iter_mut()
                .find(|shape| matches!(shape.kind, ShapeKind::Table(_)))
                .ok_or_else(|| super::bad("test", "no table"))?;
            let ShapeKind::Table(table) = &mut shape.kind else { return Err(super::bad("test", "no table")) };
            let cell = table.cell_mut(1, 0).ok_or_else(|| super::bad("test", "no cell"))?;
            for (level, text) in [(1u8, "Deep"), (2, "Deeper")] {
                cell.text.paragraphs.push(deckcraft_model::Paragraph { level, runs: vec![deckcraft_model::Run::new(text)], ..Default::default() });
            }
            let styled = table.cell_mut(1, 1).ok_or_else(|| super::bad("test", "no cell"))?;
            styled.text = deckcraft_model::text::TextBody::from_text("Styled");
            styled.text.list_style.set(0, sized(48.0));
            Ok(())
        })
        .unwrap();
        s.execute("design.slideSize", &json!({"w": 480, "h": 270, "scale": "ensureFit"})).unwrap();

        let t = table(&s);
        let cell = t.cell(1, 0).unwrap();
        let sizes: Vec<(Option<f64>, Option<f64>)> =
            cell.text.paragraphs.iter().map(|p| (p.runs.first().and_then(|r| r.props.size), p.end_props.size)).collect();
        assert_eq!(sizes, [(Some(6.0), Some(6.0)), (Some(4.0), Some(4.0)), (Some(15.0), Some(15.0))]);
        // The styled cell's own list-style 48 pt beats the master's 12 pt, halved to 24 pt.
        let styled = t.cell(1, 1).unwrap();
        let para = styled.text.paragraphs.first().unwrap();
        assert_eq!((para.runs.first().and_then(|r| r.props.size), para.end_props.size), (Some(24.0), Some(24.0)));
    }

    #[test]
    fn maximize_scales_table_grid_with_the_shape_transform() {
        let mut s = session_with_table();
        s.execute("design.slideSize", &json!({"w": 480, "h": 400, "scale": "maximize"})).unwrap();
        let t = table(&s);
        let factor = 400.0 / 540.0;
        assert!((t.width() - 768.0 * factor).abs() < 1e-9);
        assert!((t.height() - 80.0 * factor).abs() < 1e-9);
        assert!(
            (t.cell(0, 0).and_then(|cell| cell.text.paragraphs.first()?.runs.first()?.props.size).unwrap_or_default() - 18.0 * factor).abs() < 1e-9
        );
    }
}
