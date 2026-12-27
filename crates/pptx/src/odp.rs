//! OpenDocument Presentation (`.odp`) import, written from the public OASIS ODF 1.3 standard.
//!
//! Slides and their size, text frames and placeholders, lists, shapes, paths, connectors, groups,
//! pictures, tables, charts, transitions, animations, click actions and speaker notes. Each master
//! page becomes a master with one layout. Anything else is skipped. Sizes, counts and depths are
//! bounded as in the PPTX reader.

use std::collections::HashMap;
use std::sync::Arc;

use craft_odf::{Limits, Package};
use deckcraft_color::Rgba;
use deckcraft_geom::{Size, Xfrm};
use deckcraft_model::table::{Cell, Row, Table};
use deckcraft_model::text::{Align, Anchor, Bullet, Paragraph, Run, RunKind, RunProps, TextBody};
use deckcraft_model::{ColorRef, Fill, Geom, LayoutType, Line, Presentation, Shape, ShapeId, ShapeKind, defaults};

use crate::PptxError;
use crate::xml::{El, Node};

const MAX_XML: u64 = 64 << 20;
const MAX_MEDIA: u64 = 200 << 20;
pub(crate) const MAX_PAGES: usize = 5_000;
const MAX_SHAPES: usize = 20_000;
/// Deepest nesting of groups, read and written.
pub(crate) const MAX_GROUP_DEPTH: usize = 64;
const MAX_MASTERS: usize = 200;
const MAX_TABLE: usize = 1_000;
/// Most table cells in a file, its tables together.
const MAX_FILE_CELLS: usize = 200_000;
const MAX_ANIMATIONS: usize = 2_000;
const MAX_EFFECT_NODES: usize = 64;
const MAX_PARAGRAPHS: usize = 100_000;
const MAX_RUNS: usize = 100_000;
/// Most bytes that repeats (`text:s`, repeated table cells) may add to a file's own content.
const MAX_REPEATED_TEXT: usize = 32 << 20;
/// What an element in a repeated cell counts for: about a run or paragraph with its properties.
const ELEMENT_COST: usize = 512;
/// Most bytes of font names and link addresses in a file's runs, which each hold their own.
const MAX_RUN_STRINGS: usize = 32 << 20;
/// Archive bounds: entry count, one file, and everything inflated together.
const LIMITS: Limits = Limits { max_entries: 20_000, max_entry: MAX_MEDIA, max_total: 1 << 30 };

fn is_presentation_mime(m: &str) -> bool {
    m == craft_odf::mime::PRESENTATION || m == craft_odf::mime::PRESENTATION_TEMPLATE
}

/// Is this an OpenDocument presentation or template, packaged (`.odp`, `.otp`) or flat (`.fodp`)?
pub fn sniff(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"PK") {
        let Ok(mut z) = Package::open(bytes, &LIMITS) else { return false };
        // Old packages may lack `mimetype`; the manifest's root entry names the type then.
        let mime = z.mimetype().or_else(|| z.manifest().entries.into_iter().find(|e| e.path == "/").map(|e| e.media_type));
        return mime.is_some_and(|m| is_presentation_mime(m.trim()));
    }
    flat_mime(bytes).is_some_and(is_presentation_mime)
}

/// The `office:mimetype` of a flat document, read from its first few kilobytes.
fn flat_mime(bytes: &[u8]) -> Option<&str> {
    let head = bytes.get(..bytes.len().min(16 << 10))?;
    let head = std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()])).ok()?;
    let doc = head.match_indices("<office:document").find(|(i, t)| head[i + t.len()..].starts_with(char::is_whitespace))?.0;
    let mut rest = head[doc..].split_once(char::is_whitespace)?.1;
    // The start tag's attributes, one `name = "value"` at a time.
    loop {
        let (name, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|q| matches!(q, '"' | '\''))?;
        let (value, next) = after[1..].split_once(quote)?;
        if name.trim() == "office:mimetype" {
            return Some(value);
        }
        rest = next;
    }
}

fn entry(z: &mut Package, name: &str, max: u64) -> Option<Vec<u8>> {
    if z.declared_size(name)? > max {
        log::warn!("odp: {name} is too large");
        return None;
    }
    z.read(name).ok().flatten()
}

/// A media type for a picture or media file, from its extension.
fn mime_for(file: &str) -> &'static str {
    match file.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("emf") => "image/x-emf",
        Some("wmf") => "image/x-wmf",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg" | "oga") => "audio/ogg",
        _ => "application/octet-stream",
    }
}

/// A length (`2.5cm`, `10mm`, `1in`, `12pt`, `1pc`, `16px`) in points.
fn length(v: &str) -> Option<f64> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(v.len());
    let (n, unit) = v.split_at(split);
    let n: f64 = n.trim().parse().ok().filter(|x: &f64| x.is_finite())?;
    let k = match unit {
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "in" | "inch" => 72.0,
        "pt" | "" => 1.0,
        "pc" => 12.0,
        "px" => 0.75,
        _ => return None,
    };
    Some((n * k).clamp(-1.0e6, 1.0e6))
}

fn color(v: &str) -> Option<ColorRef> {
    Rgba::from_hex(v.trim().trim_start_matches('#')).map(ColorRef::rgb)
}

/// One style: family, parent and the properties of its `*-properties` children (local names).
#[derive(Clone, Debug, Default)]
struct Style {
    parent: Option<String>,
    props: HashMap<String, String>,
}

#[derive(Default)]
struct Styles {
    named: HashMap<(String, String), Style>,
    defaults: HashMap<String, Style>,
    /// `draw:gradient` definitions by name.
    gradients: HashMap<String, El>,
    /// `draw:fill-image` picture paths by name.
    images: HashMap<String, String>,
    /// `text:list-style` definitions by name.
    lists: HashMap<String, El>,
    /// `table:table-template` definitions by name.
    templates: HashMap<String, El>,
}

impl Styles {
    fn add_from(&mut self, container: &El) {
        for st in container.elements() {
            if let Some(n) = st.attr("name") {
                if st.is("gradient") {
                    self.gradients.insert(n.to_string(), st.clone());
                    continue;
                }
                if st.is("list-style") {
                    self.lists.insert(n.to_string(), st.clone());
                    continue;
                }
                if st.is("table-template") {
                    self.templates.insert(n.to_string(), st.clone());
                    continue;
                }
                if st.is("fill-image") {
                    if let Some(h) = st.attr("href") {
                        self.images.insert(n.to_string(), h.trim_start_matches("./").to_string());
                    }
                    continue;
                }
            }
            let family = st.attr("family").unwrap_or("").to_string();
            let mut s = Style { parent: st.attr("parent-style-name").map(str::to_string), props: HashMap::new() };
            for p in st.elements().filter(|e| e.local().ends_with("-properties")) {
                for (k, v) in &p.attrs {
                    let local = k.rsplit_once(':').map_or(k.as_str(), |x| x.1);
                    s.props.insert(local.to_string(), v.clone());
                }
                if let Some(h) = p.child("sound").and_then(|c| c.attr("href")) {
                    s.props.insert("sound-href".into(), h.to_string());
                }
                if let (Some(n), Some(l)) = (st.attr("name"), p.child("list-style")) {
                    let key = format!("{family}/{n}");
                    s.props.insert("list-style-name".into(), key.clone());
                    self.lists.insert(key, l.clone());
                }
            }
            if st.is("default-style") {
                self.defaults.insert(family, s);
            } else if st.is("style")
                && let Some(n) = st.attr("name")
            {
                self.named.insert((family, n.to_string()), s);
            }
        }
    }

    /// Property `key` of style `name` (family `family`), following parents, then the default.
    /// A style's own value or its parents', without the family default.
    fn get_named(&self, family: &str, name: Option<&str>, key: &str) -> Option<String> {
        let mut cur = name.map(str::to_string);
        for _ in 0..32 {
            let Some(n) = cur else { break };
            let s = self.named.get(&(family.to_string(), n))?;
            if let Some(v) = s.props.get(key) {
                return Some(v.clone());
            }
            cur = s.parent.clone();
        }
        None
    }

    fn get(&self, family: &str, name: Option<&str>, key: &str) -> Option<String> {
        let mut cur = name.map(str::to_string);
        for _ in 0..32 {
            let Some(n) = cur else { break };
            let Some(s) = self.named.get(&(family.to_string(), n)) else { break };
            if let Some(v) = s.props.get(key) {
                return Some(v.clone());
            }
            cur = s.parent.clone();
        }
        self.defaults.get(family).and_then(|s| s.props.get(key).cloned())
    }
}

struct Ctx<'a> {
    styles: Styles,
    zip: Package<'a>,
    shapes: usize,
    /// Fill images by name, added to the presentation's media.
    images: HashMap<String, deckcraft_model::MediaId>,
    /// The current page's shapes by `draw:id` / `xml:id`, for animation targets.
    ids: HashMap<String, ShapeId>,
    /// The current page's paragraphs by `xml:id` / `text:id`: (shape, index).
    paras: HashMap<String, (ShapeId, u32)>,
    /// The current page's click sounds: (shape, mouse-over, package path).
    sounds: Vec<(ShapeId, bool, String)>,
    /// Bytes of repeated content that may still be added ([`MAX_REPEATED_TEXT`]); `None` once
    /// some was refused.
    text_left: std::cell::Cell<Option<usize>>,
    /// Bytes of font names and links that runs may still hold ([`MAX_RUN_STRINGS`]).
    strings_left: std::cell::Cell<usize>,
    /// Table cells that may still be added ([`MAX_FILE_CELLS`]).
    cells_left: std::cell::Cell<usize>,
    /// What chart data may still be added.
    charts: crate::odp_chart::Budget,
    /// What was cut to fit a limit.
    cuts: std::cell::RefCell<std::collections::BTreeSet<&'static str>>,
}

impl Ctx<'_> {
    /// Takes `bytes` of repeated content from what the file may still add; false once it is spent.
    fn take_text(&self, bytes: impl FnOnce() -> usize) -> bool {
        let Some(left) = self.text_left.get() else { return false };
        let left = left.checked_sub(bytes());
        self.text_left.set(left);
        if left.is_none() {
            self.cut("repeated text past the limit was left out");
        }
        left.is_some()
    }
    /// A copy of `props` for a run to keep, without its font and link when the file's runs hold
    /// too many of those already.
    fn run_look(&self, props: &RunProps) -> RunProps {
        let link = props.link.as_ref().map_or(0, |l| if let deckcraft_model::text::Action::Url { url } = &l.action { url.len() } else { 0 });
        let bytes = props.font.as_ref().map_or(0, String::len).saturating_add(link);
        if let Some(left) = self.strings_left.get().checked_sub(bytes) {
            self.strings_left.set(left);
            return props.clone();
        }
        self.cut("some fonts and links past the limit were left out");
        RunProps { font: None, link: None, ..props.clone() }
    }
    /// Notes what a limit cut.
    fn cut(&self, what: &'static str) {
        self.cuts.borrow_mut().insert(what);
    }
}

/// Read an `.odp` package: the presentation, and what was cut to fit a limit.
pub fn import(bytes: &[u8]) -> Result<(Presentation, Vec<String>), PptxError> {
    if !bytes.starts_with(b"PK") {
        let pkg = craft_odf::flat::to_package(bytes, craft_odf::mime::PRESENTATION, &LIMITS).map_err(|e| PptxError::NotPptx(e.to_string()))?;
        return import_package(&pkg);
    }
    import_package(bytes)
}

fn import_package(bytes: &[u8]) -> Result<(Presentation, Vec<String>), PptxError> {
    let mut zip = Package::open(bytes, &LIMITS).map_err(|e| PptxError::NotPptx(e.to_string()))?;
    if zip.is_encrypted() {
        return Err(PptxError::Unsupported("the presentation is password-protected".into()));
    }
    let content = entry(&mut zip, "content.xml", MAX_XML).ok_or_else(|| PptxError::NotPptx("no content.xml".into()))?;
    let content = crate::xml::parse(&content)?;
    let styles_doc = entry(&mut zip, "styles.xml", MAX_XML).and_then(|b| crate::xml::parse(&b).ok());
    let mut styles = Styles::default();
    let mut size = defaults::WIDE;
    if let Some(sd) = &styles_doc {
        for c in sd.root.elements() {
            if c.is("styles") || c.is("automatic-styles") {
                styles.add_from(c);
            }
        }
        // The first master page's layout gives the slide size (the notes layout may come first).
        let wanted = sd.root.find("master-page").and_then(|m| m.attr("page-layout-name"));
        let by_master = sd
            .root
            .child("automatic-styles")
            .and_then(|a| a.children_named("page-layout").find(|l| wanted.is_some() && l.attr("name") == wanted))
            .and_then(|l| l.child("page-layout-properties"));
        if let Some(pl) = by_master.or_else(|| sd.root.find("page-layout-properties"))
            && let (Some(w), Some(h)) = (pl.attr("page-width").and_then(length), pl.attr("page-height").and_then(length))
            && w > 1.0
            && h > 1.0
        {
            size = Size::new(w.min(4000.0), h.min(4000.0));
        }
    }
    let mut p = defaults::blank_presentation(size, Default::default(), false);
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).or_else(|| p.masters.first().and_then(|m| m.layouts.first().map(|l| l.id)));
    let Some(layout) = layout else { return Err(PptxError::Unsupported("no layout".into())) };
    let mut cx = Ctx {
        styles,
        zip,
        shapes: 0,
        images: HashMap::new(),
        ids: HashMap::new(),
        paras: HashMap::new(),
        sounds: Vec::new(),
        text_left: std::cell::Cell::new(Some(MAX_REPEATED_TEXT)),
        strings_left: std::cell::Cell::new(MAX_RUN_STRINGS),
        cells_left: std::cell::Cell::new(MAX_FILE_CELLS),
        charts: crate::odp_chart::Budget::default(),
        cuts: Default::default(),
    };
    fill_images(&mut cx, &mut p);
    // Master pages use styles.xml's automatic styles, whose names content.xml may reuse: read
    // them before content's styles are added.
    // Each master page becomes a master with one layout of its name.
    let mut master_layouts: HashMap<String, deckcraft_model::LayoutId> = HashMap::new();
    // Each master page's slide number, footer and date frames, shown on the slides that ask.
    let mut master_fields: HashMap<String, Vec<Shape>> = HashMap::new();
    let mut masters = Vec::new();
    if let Some(ms) = styles_doc.as_ref().and_then(|d| d.root.child("master-styles")) {
        if ms.children_named("master-page").nth(MAX_MASTERS).is_some() {
            cx.cut("some master pages past the limit were left out");
        }
        for mp in ms.children_named("master-page").take(MAX_MASTERS) {
            let Some(name) = mp.attr("name") else { continue };
            let (Some(base_master), Some(base)) = (p.masters.first().cloned(), p.layout(layout).map(|(_, l)| l.clone())) else { break };
            let mut shapes = Vec::new();
            let mut areas = Vec::new();
            let mut fields = Vec::new();
            for el in mp.elements() {
                match el.attr("class") {
                    None if !el.is("notes") => shapes_of(&mut cx, &mut p, el, &mut shapes, 0),
                    Some("title" | "outline" | "subtitle") => shapes_of(&mut cx, &mut p, el, &mut areas, 0),
                    Some("page-number" | "footer" | "date-time") => shapes_of(&mut cx, &mut p, el, &mut fields, 0),
                    _ => {}
                }
            }
            master_fields.insert(name.to_string(), fields.clone());
            areas.extend(fields);
            // The layout's placeholders are copies of the master's title and text areas.
            let mut copies = Vec::new();
            for a in &areas {
                let Some(id) = p.alloc_id().map(ShapeId) else { break };
                copies.push(Shape { id, ..a.clone() });
            }
            let kinds: Vec<_> = areas.iter().filter_map(|a| a.ph.as_ref().map(|ph| ph.kind)).collect();
            let has = |k: deckcraft_model::PhType| kinds.contains(&k);
            let kind = match (has(deckcraft_model::PhType::Title), has(deckcraft_model::PhType::Body), has(deckcraft_model::PhType::SubTitle)) {
                (true, true, _) => LayoutType::TitleAndContent,
                (true, false, true) => LayoutType::Title,
                (true, false, false) => LayoutType::TitleOnly,
                (false, true, _) => LayoutType::Custom,
                _ => LayoutType::Blank,
            };
            let (Some(mid), Some(id)) = (p.alloc_id().map(deckcraft_model::MasterId), p.alloc_id().map(deckcraft_model::LayoutId)) else { break };
            let display = mp.attr("display-name").unwrap_or(name).to_string();
            let lay = deckcraft_model::Layout { id, name: display.clone(), kind, shapes: copies, background: None, show_master_shapes: true, ..base };
            shapes.extend(areas);
            let master = deckcraft_model::Master {
                id: mid,
                name: display,
                shapes,
                background: page_background(&cx, mp.attr("style-name")),
                layouts: vec![lay],
                ..(*base_master).clone()
            };
            masters.push(Arc::new(master));
            master_layouts.insert(name.to_string(), id);
        }
    }
    let layout = match masters.first().and_then(|m| m.layouts.first()) {
        Some(l) => {
            let id = l.id;
            p.masters = masters;
            id
        }
        None => layout,
    };
    if let Some(a) = content.root.child("automatic-styles") {
        cx.styles.add_from(a);
    }
    let pres = content.root.path(&["body", "presentation"]).ok_or_else(|| PptxError::NotPptx("no office:presentation".into()))?;
    for page in pres.children_named("page").take(MAX_PAGES) {
        let lay = page.attr("master-page-name").and_then(|m| master_layouts.get(m)).copied().unwrap_or(layout);
        let Some(mut slide) = defaults::new_slide(&mut p, lay) else { break };
        slide.shapes.clear();
        slide.background = page_background(&cx, page.attr("style-name"));
        slide.transition = page_transition(&cx, page.attr("style-name"));
        slide.name = page.attr("name").unwrap_or("").to_string();
        slide.hidden = cx.styles.get("drawing-page", page.attr("style-name"), "visibility").as_deref() == Some("hidden");
        slide.show_master_shapes = cx.styles.get("drawing-page", page.attr("style-name"), "background-objects-visible").as_deref() != Some("false");
        cx.ids.clear();
        cx.paras.clear();
        cx.sounds.clear();
        if let Some(t) = slide.transition.as_mut()
            && let Some(h) = cx.styles.get("drawing-page", page.attr("style-name"), "sound-href")
        {
            t.sound = load_media(&mut cx, &mut p, &h);
        }
        for el in page.elements() {
            if el.is("notes") {
                for f in el.children_named("frame") {
                    if f.attr("class") == Some("notes")
                        && let Some(tb) = f.child("text-box")
                    {
                        slide.notes = text_body(&cx, tb, false);
                    }
                }
            } else if !el.is("par") {
                shapes_of(&mut cx, &mut p, el, &mut slide.shapes, 0);
            }
        }
        let fields = page.attr("master-page-name").and_then(|m| master_fields.get(m)).map(Vec::as_slice).unwrap_or_default();
        slide_fields(&cx, &mut p, pres, page, fields, &mut slide.shapes);
        if let Some(root) = page.children_named("par").find(|e| e.attr("node-type") == Some("timing-root")) {
            slide.animations = animations(&cx, root);
            crate::fold_paragraph_builds(&mut slide);
            intro_sound(&mut cx, &mut p, root, &mut slide);
        }
        for (id, hover, href) in std::mem::take(&mut cx.sounds) {
            let media = load_media(&mut cx, &mut p, &href);
            if let Some(sh) = deckcraft_model::find_shape_mut(&mut slide.shapes, id)
                && let Some(l) = if hover { sh.hover.as_mut() } else { sh.click.as_mut() }
            {
                l.sound = media;
            }
        }
        p.slides.push(Arc::new(slide));
    }
    resolve_jumps(&mut p);
    if let Some(settings) = pres.child("settings") {
        show_settings(&cx, &mut p, settings);
    }
    if p.slides.is_empty()
        && let Some(s) = defaults::new_slide(&mut p, layout)
    {
        p.slides.push(Arc::new(s));
    }
    let cut = cut_to_fit(&cx, pres.children_named("page").count());
    Ok((p, cut))
}

/// Adds the fill pictures the styles name to the presentation.
fn fill_images(cx: &mut Ctx, p: &mut Presentation) {
    let named: Vec<(String, String)> = cx.styles.images.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    if named.len() > MAX_MASTERS {
        cx.cut("some fill pictures past the limit were left out");
    }
    for (name, path) in named.into_iter().take(MAX_MASTERS) {
        if !path.contains("://")
            && let Some(data) = entry(&mut cx.zip, &path, MAX_MEDIA)
        {
            let file = path.rsplit('/').next().unwrap_or(&path).to_string();
            if let Some(media) = p.add_media(&file, mime_for(&file), data) {
                cx.images.insert(name, media);
            }
        }
    }
}

/// What a file of `pages` slides lost to the limits.
fn cut_to_fit(cx: &Ctx, pages: usize) -> Vec<String> {
    let mut cut = Vec::new();
    if pages > MAX_PAGES {
        cut.push(format!("{pages} slides, of which only the first {MAX_PAGES} were read"));
    }
    if cx.charts.is_cut() {
        cx.cut("some chart data past the limit was left out");
    }
    cut.extend(cx.cuts.borrow().iter().map(|c| c.to_string()));
    cut
}

/// A page's or master page's background from its `drawing-page` style.
fn page_background(cx: &Ctx, style: Option<&str>) -> Option<deckcraft_model::Background> {
    style?;
    let fill = fill_from(cx, &|k| cx.styles.get("drawing-page", style, k), false)?;
    (!fill.is_none()).then_some(deckcraft_model::Background::Fill { fill })
}

/// A page's transition from its `drawing-page` style (`smil:type`, `smil:subtype`,
/// `smil:direction`, `presentation:transition-speed`, automatic advance after
/// `presentation:duration`).
fn page_transition(cx: &Ctx, style: Option<&str>) -> Option<deckcraft_model::anim::Transition> {
    style?;
    let g = |k: &str| cx.styles.get("drawing-page", style, k);
    let mut t = deckcraft_model::anim::Transition::default();
    let sub = g("subtype").unwrap_or_default();
    let reverse = g("direction").as_deref() == Some("reverse");
    let fade = g("fadeColor");
    let (kind, option) = match g("type").as_deref() {
        Some(ty) => crate::odp_fx::transition_of(ty, &sub, reverse, fade.as_deref()).unwrap_or(("fade", "smoothly")),
        None => ("none", ""),
    };
    // A transition the nearest preset doesn't write back as it was keeps its own SMIL form.
    if let Some(ty) = g("type") {
        let black = |c: Option<&str>| c.unwrap_or("#000000").to_ascii_lowercase();
        let same = crate::odp_fx::transition_smil(kind, option).is_some_and(|(t2, s2, r2, c2)| {
            t2 == ty && s2 == sub && r2 == reverse && (sub != "fadeOverColor" || black(c2) == black(fade.as_deref()))
        });
        if !same {
            t.odf = Some(deckcraft_model::anim::OdfTransition {
                kind: ty.chars().take(64).collect(),
                subtype: sub.chars().take(64).collect(),
                reverse,
                fade_color: fade.filter(|c| c.len() <= 16),
            });
        }
    }
    let auto = g("transition-type").as_deref() == Some("automatic");
    let after = g("duration").and_then(|d| iso_ms(&d));
    if kind == "none" && !auto {
        return None;
    }
    t.kind = kind.into();
    t.option = option.into();
    t.duration_ms = match (g("dur").and_then(|d| clock_ms(&d)), g("transition-speed").as_deref()) {
        (Some(ms), _) => ms.min(60_000),
        (None, Some("slow")) => 1000,
        (None, Some("fast")) => 500,
        _ => 750,
    };
    if auto {
        t.advance_after_ms = Some(after.unwrap_or(0));
    }
    Some(t)
}

/// Milliseconds of a SMIL clock value: `1.5s`, `500ms`, `0:00:02`, a bare number of seconds.
fn clock_ms(v: &str) -> Option<u32> {
    let v = v.trim();
    let secs = if let Some(ms) = v.strip_suffix("ms") {
        ms.trim().parse::<f64>().ok()? / 1000.0
    } else if let Some(m) = v.strip_suffix("min") {
        m.trim().parse::<f64>().ok()? * 60.0
    } else if let Some(h) = v.strip_suffix('h') {
        h.trim().parse::<f64>().ok()? * 3600.0
    } else if let Some(s) = v.strip_suffix('s') {
        s.trim().parse::<f64>().ok()?
    } else if v.contains(':') {
        v.split(':').try_fold(0.0, |acc, part| part.trim().parse::<f64>().ok().map(|n| acc * 60.0 + n))?
    } else {
        v.parse::<f64>().ok()?
    };
    (secs.is_finite() && secs >= 0.0).then(|| (secs * 1000.0).min(3_600_000.0).round() as u32)
}

/// The main sequence's effects: each `par` with a preset class becomes one animation, its
/// start from the node type, its delay from its begin and its look from the preset or its nodes.
fn animations(cx: &Ctx, root: &El) -> Vec<deckcraft_model::anim::Animation> {
    let mut out = Vec::new();
    if let Some(main) = root.children_named("seq").find(|s| s.attr("node-type") == Some("main-sequence")) {
        effects_in(cx, main, &mut out, 0);
    }
    // Interactive sequences: effects started by a click on a shape (`shape.click`).
    for seq in root.children_named("seq").filter(|s| s.attr("node-type") == Some("interactive-sequence")) {
        for par in seq.children_named("par") {
            let Some(trigger) = par.attr("begin").and_then(|b| b.split_once(".click")).and_then(|(id, _)| cx.ids.get(id.trim())).copied() else {
                continue;
            };
            let from = out.len();
            effects_in(cx, par, &mut out, 1);
            for a in out.iter_mut().skip(from) {
                a.trigger = Some(trigger);
            }
        }
    }
    out
}

/// What [`Ctx::cut`] notes for animations past a limit.
const CUT_EFFECTS: &str = "some animations past the limit were left out";

fn effects_in(cx: &Ctx, el: &El, out: &mut Vec<deckcraft_model::anim::Animation>, depth: usize) {
    if depth > 8 {
        cx.cut(CUT_EFFECTS);
        return;
    }
    for c in el.elements() {
        if c.attr("preset-class").is_some() {
            if let Some(a) = effect(cx, c) {
                if out.len() >= MAX_ANIMATIONS {
                    cx.cut(CUT_EFFECTS);
                    return;
                }
                out.push(a);
            }
        } else if c.is("par") || c.is("seq") {
            effects_in(cx, c, out, depth + 1);
        }
    }
}

fn effect(cx: &Ctx, par: &El) -> Option<deckcraft_model::anim::Animation> {
    use deckcraft_model::anim::{AnimClass, AnimStart, Animation};
    let mut nodes = Vec::new();
    collect_nodes(cx, par, &mut nodes, 0);
    let target = par.attr("targetElement").or_else(|| nodes.iter().find_map(|n| n.attr("targetElement")))?;
    let (shape, paragraph) = match cx.ids.get(target) {
        Some(id) => (*id, None),
        None => cx.paras.get(target).map(|(s, i)| (*s, Some(*i)))?,
    };
    let class = crate::odp_fx::class_of(par.attr("preset-class")?)?;
    let real = |n: &&&El| !(n.is("set") && n.attr("attributeName") == Some("visibility"));
    let dur = nodes.iter().filter(real).filter_map(|n| n.attr("dur").and_then(clock_ms)).max().unwrap_or(0);
    let mut a = Animation {
        shape,
        class,
        start: match par.attr("node-type") {
            Some("with-previous") => AnimStart::WithPrevious,
            Some("after-previous") => AnimStart::AfterPrevious,
            _ => AnimStart::OnClick,
        },
        duration_ms: dur,
        delay_ms: par.attr("begin").and_then(clock_ms).unwrap_or(0),
        paragraph,
        text_build: match (par.is("iterate"), par.attr("iterate-type")) {
            (true, Some("by-word")) => deckcraft_model::anim::TextBuild::ByWord,
            (true, Some("by-letter")) => deckcraft_model::anim::TextBuild::ByLetter,
            _ => deckcraft_model::anim::TextBuild::AsOne,
        },
        ..Default::default()
    };
    a.repeat = match par.attr("repeatCount") {
        Some("indefinite") => u32::MAX,
        Some(n) => n.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 1.0).map_or(1, |v| v.min(1000.0) as u32),
        None => 1,
    };
    a.auto_reverse = par.attr("autoReverse") == Some("true");
    let media = nodes.iter().find(|n| n.is("command")).and_then(|n| n.attr("command")).and_then(crate::odp_fx::media_effect);
    let known = par.attr("preset-id").and_then(|id| crate::odp_fx::effect_of(class, id, par.attr("preset-sub-type")));
    let known = known.or(media.map(|m| (m, String::new())));
    let (effect, option) = known.map(|(e, o)| (e.to_string(), o)).unwrap_or_else(|| guess_effect(class, &nodes));
    a.effect = effect;
    a.option = option;
    for n in &nodes {
        if n.is("animateMotion") {
            a.path = n.attr("path").map(|p| p.chars().take(100_000).collect());
        } else if n.is("animateTransform") {
            let by: Vec<f64> =
                n.attr("by").unwrap_or("").split([',', ' ']).filter_map(|v| v.trim().parse().ok()).filter(|v: &f64| v.is_finite()).collect();
            match n.attr("type") {
                Some("rotate") => {
                    if let Some(&d) = by.first() {
                        a.amount = Some(d.abs().min(36_000.0));
                        if d < 0.0 && a.effect == "spin" {
                            a.option = "counterClockwise".into();
                        }
                    }
                }
                Some("scale") => {
                    let (sx, sy) = (by.first().copied().unwrap_or(0.0), by.get(1).copied().unwrap_or(0.0));
                    // The larger change, its sign kept: a negative one shrinks.
                    let by = if sx.abs() >= sy.abs() { sx } else { sy };
                    a.amount = Some((1.0 + by).clamp(0.01, 100.0));
                    if a.effect == "growShrink" {
                        a.option = if sy == 0.0 && sx != 0.0 {
                            "horz"
                        } else if sx == 0.0 && sy != 0.0 {
                            "vert"
                        } else {
                            ""
                        }
                        .into();
                    }
                }
                _ => {}
            }
        } else if n.is("set") && n.attr("attributeName") == Some("opacity") {
            a.amount = n.attr("to").and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).map(|v| (1.0 - v).clamp(0.0, 1.0));
        } else if n.is("animateColor") && a.color.is_none() {
            a.color = n.attr("to").and_then(color);
        }
    }
    if class == AnimClass::Path && a.path.is_none() {
        return None;
    }
    Some(a)
}

/// The animation nodes under an effect, depth first.
fn collect_nodes<'a>(cx: &Ctx, el: &'a El, out: &mut Vec<&'a El>, depth: usize) {
    if depth > 8 {
        cx.cut(CUT_EFFECTS);
        return;
    }
    for c in el.elements() {
        if out.len() >= MAX_EFFECT_NODES {
            cx.cut(CUT_EFFECTS);
            return;
        }
        if c.is("par") || c.is("seq") || c.is("iterate") {
            collect_nodes(cx, c, out, depth + 1);
        } else {
            out.push(c);
        }
    }
}

/// An effect for a preset name we don't know, from what its nodes do.
fn guess_effect(class: deckcraft_model::anim::AnimClass, nodes: &[&El]) -> (String, String) {
    use deckcraft_model::anim::AnimClass;
    let has = |tag: &str, attr: Option<&str>| nodes.iter().any(|n| n.is(tag) && (attr.is_none() || n.attr("attributeName") == attr));
    let e = match class {
        AnimClass::Path => "customPath",
        AnimClass::Media => "play",
        AnimClass::Emphasis if has("animateTransform", None) => {
            if nodes.iter().any(|n| n.attr("type") == Some("rotate")) {
                "spin"
            } else {
                "growShrink"
            }
        }
        AnimClass::Emphasis if has("set", Some("opacity")) => "transparency",
        AnimClass::Emphasis if has("animateColor", Some("color")) => "fontColor",
        AnimClass::Emphasis if has("animateColor", Some("stroke-color")) => "lineColor",
        AnimClass::Emphasis if has("animateColor", None) => "fillColor",
        AnimClass::Emphasis => "pulse",
        AnimClass::Entrance if has("animate", Some("x")) || has("animate", Some("y")) => "fly",
        AnimClass::Entrance if has("transitionFilter", None) => "fade",
        AnimClass::Entrance => "appear",
        AnimClass::Exit if has("animate", Some("x")) || has("animate", Some("y")) => "flyOut",
        AnimClass::Exit if has("transitionFilter", None) => "fadeOut",
        _ => "disappear",
    };
    (e.to_string(), String::new())
}

/// Milliseconds of an ISO 8601 duration such as `PT5S` or `PT00H01M02.5S`.
fn iso_ms(d: &str) -> Option<u32> {
    let t = d.trim().strip_prefix("PT")?;
    let mut total = 0.0;
    let mut num = String::new();
    for ch in t.chars() {
        match ch {
            '0'..='9' | '.' => num.push(ch),
            'H' | 'M' | 'S' => {
                let v: f64 = num.parse().ok()?;
                total += v * match ch {
                    'H' => 3600.0,
                    'M' => 60.0,
                    _ => 1.0,
                };
                num.clear();
            }
            _ => return None,
        }
    }
    (total.is_finite()).then(|| (total * 1000.0).min(86_400_000.0) as u32)
}

/// A fill from style properties read through `g`: solid, gradient, bitmap or none. `implicit`: a
/// fill colour with no `draw:fill` counts as solid.
fn fill_from(cx: &Ctx, g: &dyn Fn(&str) -> Option<String>, implicit: bool) -> Option<Fill> {
    match g("fill").as_deref() {
        Some("none") => Some(Fill::None),
        None if !implicit => None,
        Some("gradient") => {
            g("fill-gradient-name").and_then(|n| gradient(cx, &n)).or_else(|| g("fill-color").and_then(|c| color(&c)).map(Fill::solid))
        }
        Some("bitmap") => g("fill-image-name")
            .and_then(|n| cx.images.get(&n).copied())
            .map(|media| {
                let mut pf = deckcraft_model::style::PictureFill { media, ..Default::default() };
                if g("repeat").as_deref() != Some("stretch") {
                    pf.mode =
                        deckcraft_model::style::PictureMode::Tile { tx: 0.0, ty: 0.0, sx: 1.0, sy: 1.0, flip: "none".into(), align: "tl".into() };
                }
                Fill::Picture(pf)
            })
            .or_else(|| g("fill-color").and_then(|c| color(&c)).map(Fill::solid)),
        // Solid, and hatches by their background colour.
        _ => g("fill-color").and_then(|c| color(&c)).map(Fill::solid),
    }
}

/// A `draw:gradient`: linear and axial become linear stops, the rest path gradients centred on
/// `draw:cx/cy`.
fn gradient(cx: &Ctx, name: &str) -> Option<Fill> {
    use deckcraft_model::style::{Gradient, GradientShape, GradientStop};
    let el = cx.styles.gradients.get(name)?;
    let start = el.attr("start-color").and_then(color)?;
    let end = el.attr("end-color").and_then(color)?;
    let pct = |k: &str| {
        el.attr(k).and_then(|v| v.trim().trim_end_matches('%').parse::<f64>().ok()).filter(|v| v.is_finite()).map(|v| (v / 100.0).clamp(0.0, 1.0))
    };
    let border = pct("border").unwrap_or(0.0).min(0.99);
    // `draw:angle`: tenths of a degree (ODF 1.2) or with a unit, counter-clockwise; 0 runs top to bottom.
    let angle = el
        .attr("angle")
        .and_then(|a| {
            let a = a.trim();
            if let Some(d) = a.strip_suffix("deg") {
                d.parse::<f64>().ok()
            } else if let Some(r) = a.strip_suffix("rad") {
                r.parse::<f64>().ok().map(f64::to_degrees)
            } else {
                a.parse::<f64>().ok().map(|t| t / 10.0)
            }
        })
        .filter(|a| a.is_finite())
        .unwrap_or(0.0);
    let stop = |pos: f64, color: &ColorRef| GradientStop { pos, color: color.clone() };
    let (stops, shape) = match el.attr("style").unwrap_or("linear") {
        "linear" => (
            vec![stop(0.0, &start), stop(border, &start), stop(1.0, &end)],
            GradientShape::Linear { angle: (90.0 - angle).rem_euclid(360.0), scaled: false },
        ),
        // Axial: the start colour at both edges (widened by the border), the end colour in the middle.
        "axial" => (
            vec![stop(0.0, &start), stop(border / 2.0, &start), stop(0.5, &end), stop(1.0 - border / 2.0, &start), stop(1.0, &start)],
            GradientShape::Linear { angle: (90.0 - angle).rem_euclid(360.0), scaled: false },
        ),
        kind => {
            let (fx, fy) = (pct("cx").unwrap_or(0.5), pct("cy").unwrap_or(0.5));
            let path = if matches!(kind, "square" | "rectangular") { "rect" } else { "circle" };
            // ODF puts the end colour at the centre; DrawingML path stops run from the centre out.
            (
                vec![stop(0.0, &end), stop(1.0 - border, &start), stop(1.0, &start)],
                GradientShape::Path { path: path.into(), focus: [fx, fy, 1.0 - fx, 1.0 - fy] },
            )
        }
    };
    Some(Fill::Gradient(Gradient { stops, shape, flip: None, rotate_with_shape: true, tile: [0.0; 4] }))
}

/// The box of a drawing element: `svg:x/y/width/height`, moved by `draw:transform`.
fn xfrm_of(el: &El) -> Option<Xfrm> {
    let g = |k: &str| el.attr(k).and_then(length).unwrap_or(0.0);
    let mut x = Xfrm::new(g("x"), g("y"), g("width").max(0.0), g("height").max(0.0));
    if let Some(geom) = el.child("enhanced-geometry") {
        x.flip_h = geom.attr("mirror-horizontal") == Some("true");
        x.flip_v = geom.attr("mirror-vertical") == Some("true");
    }
    // LibreOffice mirrors a custom shape after turning it, so one mirror turns the other way.
    let turned_back = x.flip_h != x.flip_v;
    let mut x = transformed(el, x)?;
    if turned_back {
        x.rot = (-x.rot).rem_euclid(360.0);
    }
    Some(x)
}

/// `x` after the element's `draw:transform`: its operations apply in order, about the page's
/// origin, and `rotate` turns counter-clockwise. Skews have no box form and are left out.
fn transformed(el: &El, mut x: Xfrm) -> Option<Xfrm> {
    // (a, b, c, d, e, f): x' = a x + c y + e, y' = b x + d y + f.
    let mut m = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    let mut rest = el.attr("transform").unwrap_or("");
    while let Some(i) = rest.find('(') {
        let name = rest.get(..i).unwrap_or("").trim_matches([' ', ',']);
        let Some(j) = rest.find(')') else { break };
        let args: Vec<&str> = rest.get(i + 1..j).unwrap_or("").split([' ', ',']).filter(|s| !s.is_empty()).collect();
        let num = |k: usize| args.get(k).and_then(|v| v.parse::<f64>().ok());
        let len = |k: usize| args.get(k).and_then(|v| length(v)).unwrap_or(0.0);
        let op = match name {
            "rotate" => {
                let (s, c) = num(0).unwrap_or(0.0).sin_cos();
                (c, -s, s, c, 0.0, 0.0)
            }
            "translate" => (1.0, 0.0, 0.0, 1.0, len(0), len(1)),
            "scale" => {
                let sx = num(0).unwrap_or(1.0);
                (sx, 0.0, 0.0, num(1).unwrap_or(sx), 0.0, 0.0)
            }
            "matrix" => (num(0).unwrap_or(1.0), num(1).unwrap_or(0.0), num(2).unwrap_or(0.0), num(3).unwrap_or(1.0), len(4), len(5)),
            _ => (1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
        };
        m = (
            op.0 * m.0 + op.2 * m.1,
            op.1 * m.0 + op.3 * m.1,
            op.0 * m.2 + op.2 * m.3,
            op.1 * m.2 + op.3 * m.3,
            op.0 * m.4 + op.2 * m.5 + op.4,
            op.1 * m.4 + op.3 * m.5 + op.5,
        );
        rest = rest.get(j + 1..).unwrap_or("");
    }
    if m != (1.0, 0.0, 0.0, 1.0, 0.0, 0.0) {
        let (cx, cy) = (x.x + x.w / 2.0, x.y + x.h / 2.0);
        let (cx, cy) = (m.0 * cx + m.2 * cy + m.4, m.1 * cx + m.3 * cy + m.5);
        let det = m.0 * m.3 - m.1 * m.2;
        let sx = m.0.hypot(m.1);
        x.w *= sx;
        x.h *= if sx > 0.0 { det.abs() / sx } else { 0.0 };
        x.x = cx - x.w / 2.0;
        x.y = cy - x.h / 2.0;
        x.rot = m.1.atan2(m.0).to_degrees().rem_euclid(360.0);
        x.flip_v ^= det < 0.0;
    }
    x.is_finite().then_some(x)
}

/// A drawing's fill from its style. `implicit`: a fill colour with no `draw:fill` counts (shapes
/// default to a solid fill, text frames to none).
fn graphic_fill(cx: &Ctx, style: Option<&str>, implicit: bool) -> Option<Fill> {
    let g = |k: &str| cx.styles.get("graphic", style, k).or_else(|| cx.styles.get("presentation", style, k));
    fill_from(cx, &g, implicit)
}

fn graphic_line(cx: &Ctx, style: Option<&str>) -> Option<Line> {
    let g = |k: &str| cx.styles.get("graphic", style, k).or_else(|| cx.styles.get("presentation", style, k));
    match g("stroke").as_deref() {
        Some("none") => Some(Line::none()),
        Some(kind) => {
            let c = g("stroke-color").and_then(|c| color(&c)).unwrap_or(ColorRef::rgb(Rgba::rgb(0x34, 0x65, 0xa4)));
            let w = g("stroke-width").and_then(|v| length(&v)).unwrap_or(0.0).max(0.0);
            let mut l = Line::solid(c, if w > 0.0 { w } else { 0.75 });
            if kind == "dash" {
                l.dash = Some(deckcraft_model::style::Dash::Preset { name: "dash".into() });
            }
            let end = |k: &str| {
                g(k).filter(|m| !m.trim().is_empty()).map(|_| deckcraft_model::style::LineEnd {
                    kind: "triangle".into(),
                    w: "med".into(),
                    len: "med".into(),
                })
            };
            l.head = end("marker-start");
            l.tail = end("marker-end");
            Some(l)
        }
        None => None,
    }
}

fn preset_for(kind: &str) -> &'static str {
    match kind {
        "ellipse" | "circle" => "ellipse",
        "round-rectangle" => "roundRect",
        "isosceles-triangle" => "triangle",
        "right-triangle" => "rtTriangle",
        "diamond" => "diamond",
        "pentagon" => "pentagon",
        "hexagon" => "hexagon",
        "octagon" => "octagon",
        "parallelogram" => "parallelogram",
        "trapezoid" => "trapezoid",
        "right-arrow" => "rightArrow",
        "left-arrow" => "leftArrow",
        "up-arrow" => "upArrow",
        "down-arrow" => "downArrow",
        "left-right-arrow" => "leftRightArrow",
        "star4" => "star4",
        "star5" => "star5",
        "star6" => "star6",
        "star8" => "star8",
        "heart" => "heart",
        "smiley" => "smileyFace",
        "cloud" => "cloud",
        "moon" => "moon",
        "sun" => "sun",
        "can" => "can",
        "cube" => "cube",
        "frame" => "frame",
        "ring" => "donut",
        "block-arc" => "blockArc",
        "flowchart-process" => "flowChartProcess",
        "flowchart-decision" => "flowChartDecision",
        "flowchart-terminator" => "flowChartTerminator",
        "flowchart-document" => "flowChartDocument",
        _ => "rect",
    }
}

/// A new shape with a fresh id, or `None` when the deck has no ids left.
fn new_shape(p: &mut Presentation, name: &str, x: Xfrm) -> Option<Shape> {
    let id = ShapeId(p.alloc_id()?);
    Some(Shape { id, name: if name.is_empty() { format!("Shape {}", id.0) } else { name.to_string() }, xfrm: Some(x), ..Default::default() })
}

/// The placeholder a `presentation:class` stands for (notes and handout pages aside).
fn placeholder_of(class: &str) -> Option<deckcraft_model::PhType> {
    use deckcraft_model::PhType;
    Some(match class {
        "title" => PhType::Title,
        "subtitle" => PhType::SubTitle,
        "outline" | "text" => PhType::Body,
        "object" | "graphic" | "orgchart" => PhType::Obj,
        "chart" => PhType::Chart,
        "table" => PhType::Table,
        "date-time" => PhType::Date,
        "footer" => PhType::Footer,
        "header" => PhType::Header,
        "page-number" => PhType::SlideNum,
        _ => return None,
    })
}

fn push_shape(cx: &mut Ctx, out: &mut Vec<Shape>, mut sh: Shape, el: &El) {
    if sh.descr.is_empty() {
        sh.descr = el.child("desc").map(|d| d.text()).unwrap_or_default();
    }
    if sh.title.is_empty() {
        sh.title = el.child("title").map(|d| d.text()).unwrap_or_default();
    }
    sh.hidden = el.attr("display") == Some("none");
    cx.shapes += 1;
    if let Some(id) = el.attr("id")
        && cx.ids.len() < MAX_SHAPES
    {
        cx.ids.insert(id.to_string(), sh.id);
    }
    if sh.text.is_some() {
        let mut n = 0u32;
        para_ids(cx, el, sh.id, &mut n, 0);
    }
    for l in el.child("event-listeners").map(|e| e.elements().take(16).collect::<Vec<_>>()).unwrap_or_default() {
        let hover = match l.attr("event-name") {
            Some("dom:click") => false,
            Some("dom:mouseover") => true,
            _ => continue,
        };
        let Some(action) = event_action(l) else { continue };
        if let Some(h) = l.child("sound").and_then(|c| c.attr("href")) {
            cx.sounds.push((sh.id, hover, h.to_string()));
        }
        let link = Some(link(action));
        if hover {
            sh.hover = link;
        } else {
            sh.click = link;
        }
    }
    out.push(sh);
}

/// The master's slide number, footer and date frames the page shows (`presentation:display-*`,
/// true unless set false), copied onto the slide with the page's footer and fixed date text.
fn slide_fields(cx: &Ctx, p: &mut Presentation, pres: &El, page: &El, fields: &[Shape], out: &mut Vec<Shape>) {
    use deckcraft_model::PhType;
    let decl = |tag: &str, name: Option<&str>| {
        let d = pres.children_named(tag).find(|d| name.is_some() && d.attr("name") == name)?;
        (d.attr("source") != Some("current-date")).then(|| d.text()).filter(|t| !t.trim().is_empty())
    };
    for f in fields {
        let (key, text) = match f.ph.as_ref().map(|ph| ph.kind) {
            Some(PhType::SlideNum) => ("display-page-number", None),
            Some(PhType::Footer) => ("display-footer", decl("footer-decl", page.attr("use-footer-name"))),
            Some(PhType::Date) => ("display-date-time", decl("date-time-decl", page.attr("use-date-time-name"))),
            _ => continue,
        };
        if cx.styles.get("drawing-page", page.attr("style-name"), key).as_deref() == Some("false") {
            continue;
        }
        let Some(id) = p.alloc_id().map(ShapeId) else { return };
        let mut sh = Shape { id, ..f.clone() };
        if let (Some(t), Some(body)) = (text, sh.text.as_mut()) {
            let props = body.paragraphs.first().and_then(|q| q.runs.first()).map(|r| r.props.clone()).unwrap_or_default();
            let mut para = body.paragraphs.first().cloned().unwrap_or_default();
            para.runs = vec![Run { text: t, props, kind: RunKind::Text }];
            body.paragraphs = vec![para];
        }
        if sh.text.as_ref().is_some_and(|t| !t.text().trim().is_empty()) {
            out.push(sh);
        }
    }
}

/// A plain hyperlink for `action`.
fn link(action: deckcraft_model::text::Action) -> deckcraft_model::text::Hyperlink {
    deckcraft_model::text::Hyperlink { action, tooltip: String::new(), highlight_click: false, sound: None, stop_sound: false, zoom_return: None }
}

/// The action of a `presentation:event-listener`; slide jumps stay `#name` links until
/// [`resolve_jumps`] maps them.
fn event_action(l: &El) -> Option<deckcraft_model::text::Action> {
    use deckcraft_model::text::Action;
    let href = l.attr("href").map(str::trim).filter(|h| !h.is_empty()).map(|h| h.chars().take(4096).collect::<String>());
    Some(match l.attr("action")? {
        "next-page" => Action::NextSlide,
        "previous-page" => Action::PreviousSlide,
        "first-page" => Action::FirstSlide,
        "last-page" => Action::LastSlide,
        "stop" => Action::EndShow,
        "last-visited-page" => Action::LastViewed,
        "execute" => Action::Program { path: href? },
        "show" => {
            let h = href?;
            // LibreOffice writes some PowerPoint jumps as `#page#action?jump=...`.
            match h.split_once("action?jump=").map(|x| x.1) {
                Some("nextslide") => Action::NextSlide,
                Some("previousslide") => Action::PreviousSlide,
                Some("firstslide") => Action::FirstSlide,
                Some("lastslide") => Action::LastSlide,
                Some("lastslideviewed") => Action::LastViewed,
                Some("endshow") => Action::EndShow,
                Some(_) => return None,
                None => Action::Url { url: h },
            }
        }
        _ => return None,
    })
}

/// Maps `#name` links on shapes and text to the slides with those page names; drops the rest.
fn resolve_jumps(p: &mut Presentation) {
    use deckcraft_model::text::Action;
    let names: HashMap<String, deckcraft_model::SlideId> = p.slides.iter().rev().map(|s| (s.name.clone(), s.id)).collect();
    let fix = |l: &mut Option<deckcraft_model::text::Hyperlink>| {
        let Some(Action::Url { url }) = l.as_ref().map(|l| &l.action) else { return };
        let Some(name) = url.strip_prefix('#') else { return };
        match names.get(name) {
            Some(id) => {
                if let Some(l) = l.as_mut() {
                    l.action = Action::Slide { slide: *id };
                }
            }
            None => *l = None,
        }
    };
    fn walk(shapes: &mut [Shape], fix: &dyn Fn(&mut Option<deckcraft_model::text::Hyperlink>), depth: usize) {
        for sh in shapes {
            fix(&mut sh.click);
            fix(&mut sh.hover);
            for r in sh.text.iter_mut().flat_map(|t| t.paragraphs.iter_mut()).flat_map(|q| q.runs.iter_mut()) {
                fix(&mut r.props.link);
            }
            if let ShapeKind::Group { children, .. } = &mut sh.kind
                && depth < 64
            {
                walk(children, fix, depth + 1);
            }
        }
    }
    for sl in &mut p.slides {
        walk(&mut Arc::make_mut(sl).shapes, &fix, 0);
    }
}

/// A package file as presentation media (`vnd.sun.star.Package:` and `./` prefixes allowed).
fn load_media(cx: &mut Ctx, p: &mut Presentation, href: &str) -> Option<deckcraft_model::MediaId> {
    let path = href.trim().trim_start_matches("vnd.sun.star.Package:").trim_start_matches("./");
    let data = entry(&mut cx.zip, path, MAX_MEDIA)?;
    let file = path.rsplit('/').next().unwrap_or(path);
    p.add_media(file, mime_for(file), data)
}

/// The timing root's opening `par` on the page's begin: the transition sound, looping, or a stop.
fn intro_sound(cx: &mut Ctx, p: &mut Presentation, root: &El, slide: &mut deckcraft_model::Slide) {
    let Some(par) = root.children_named("par").find(|e| e.attr("begin").is_some_and(|b| b.trim_end().ends_with(".begin"))) else { return };
    let t = slide.transition.get_or_insert_with(|| deckcraft_model::anim::Transition { kind: "none".into(), ..Default::default() });
    if let Some(a) = par.child("audio") {
        if t.sound.is_none()
            && let Some(h) = a.attr("href")
        {
            t.sound = load_media(cx, p, h);
        }
        t.sound_loop = a.attr("repeatCount") == Some("indefinite");
    } else if par.children_named("command").any(|c| c.attr("command") == Some("stop-audio")) {
        t.stop_sound = true;
    }
}

/// `presentation:settings`: looping, manual advance, the show to run and the custom shows.
fn show_settings(cx: &Ctx, p: &mut Presentation, s: &El) {
    let names: HashMap<&str, deckcraft_model::SlideId> = p.slides.iter().rev().map(|sl| (sl.name.as_str(), sl.id)).collect();
    let mut shows = Vec::new();
    if s.children_named("show").nth(1000).is_some() {
        cx.cut("some custom shows past the limit were left out");
    }
    for c in s.children_named("show").take(1000) {
        let Some(name) = c.attr("name").filter(|n| !n.trim().is_empty()) else { continue };
        let slides = c.attr("pages").unwrap_or("").split(',').filter_map(|n| names.get(n.trim()).copied()).take(MAX_PAGES).collect();
        shows.push(deckcraft_model::CustomShow { name: name.to_string(), slides });
    }
    p.custom_shows = shows;
    p.show.loop_until_esc = s.attr("endless") == Some("true");
    p.show.use_timings = s.attr("force-manual") != Some("true");
    p.show.custom_show = s.attr("show").filter(|n| p.custom_shows.iter().any(|c| c.name == *n)).map(str::to_string);
}

/// Records the `xml:id`s of a shape's paragraphs, counted in the order [`collect_paras`] reads them.
fn para_ids(cx: &mut Ctx, el: &El, shape: ShapeId, n: &mut u32, depth: usize) {
    if depth > 24 {
        return;
    }
    for c in el.elements() {
        match c.local() {
            "p" | "h" => {
                if let Some(id) = c.attr("xml:id").or(c.attr("id"))
                    && cx.paras.len() < MAX_SHAPES
                {
                    cx.paras.insert(id.to_string(), (shape, *n));
                }
                *n += 1;
            }
            "text-box" | "list" | "list-item" | "list-header" => para_ids(cx, c, shape, n, depth + 1),
            _ => {}
        }
    }
}

fn shapes_of(cx: &mut Ctx, p: &mut Presentation, el: &El, out: &mut Vec<Shape>, depth: usize) {
    if cx.shapes >= MAX_SHAPES || depth > MAX_GROUP_DEPTH {
        if matches!(
            el.local(),
            "g" | "frame" | "rect" | "ellipse" | "circle" | "custom-shape" | "polygon" | "polyline" | "path" | "line" | "connector"
        ) {
            cx.cut("some shapes past the limit were left out");
        }
        return;
    }
    let style = el.attr("style-name");
    let name = el.attr("name").unwrap_or("");
    match el.local() {
        "g" => {
            let mut kids = Vec::new();
            for c in el.elements() {
                shapes_of(cx, p, c, &mut kids, depth + 1);
            }
            let boxes: Vec<Xfrm> = kids.iter().filter_map(|k| k.xfrm).collect();
            if boxes.is_empty() {
                return;
            }
            let x0 = boxes.iter().map(|b| b.x).fold(f64::INFINITY, f64::min);
            let y0 = boxes.iter().map(|b| b.y).fold(f64::INFINITY, f64::min);
            let x1 = boxes.iter().map(|b| b.x + b.w).fold(f64::NEG_INFINITY, f64::max);
            let y1 = boxes.iter().map(|b| b.y + b.h).fold(f64::NEG_INFINITY, f64::max);
            let bx = Xfrm::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0));
            if !bx.is_finite() {
                return;
            }
            // The children keep their places in `bx`; the group's own transform moves that box.
            let Some(outer) = transformed(el, bx) else { return };
            let Some(mut g) = new_shape(p, name, outer) else { return };
            g.kind = ShapeKind::Group { children: kids, child: bx };
            push_shape(cx, out, g, el);
        }
        "frame" => {
            let Some(x) = xfrm_of(el) else { return };
            let class = el.attr("class").unwrap_or("");
            let ph = placeholder_of(class).map(|kind| deckcraft_model::Placeholder {
                kind,
                idx: if matches!(kind, deckcraft_model::PhType::Title | deckcraft_model::PhType::SubTitle) { 0 } else { 1 },
                ..Default::default()
            });
            if let Some(plugin) = el.child("plugin")
                && let Some(href) = plugin.attr("href")
                && !href.contains("://")
                && let Some(data) = entry(&mut cx.zip, href.trim_start_matches("./"), MAX_MEDIA)
            {
                let file = href.rsplit('/').next().unwrap_or(href);
                let mime = plugin.attr("mime-type").filter(|m| m.contains('/')).unwrap_or_else(|| mime_for(file)).to_string();
                let Some(media) = p.add_media(file, &mime, data) else { return };
                let param = |n: &str| plugin.children_named("param").find(|q| q.attr("name") == Some(n)).and_then(|q| q.attr("value"));
                let clip = deckcraft_model::MediaClip {
                    media,
                    video: mime.starts_with("video/"),
                    loop_play: param("Loop") == Some("true"),
                    volume: if param("Mute") == Some("true") { 0.0 } else { 1.0 },
                    ..Default::default()
                };
                let Some(mut sh) = new_shape(p, name, x) else { return };
                sh.kind = ShapeKind::Media(clip);
                push_shape(cx, out, sh, el);
                return;
            }
            // A chart object, read from its own content.xml.
            if let Some(href) = el.child("object").and_then(|o| o.attr("href"))
                && !href.contains("://")
                && let Some(xml) = entry(&mut cx.zip, &format!("{}/content.xml", href.trim_start_matches("./").trim_end_matches('/')), MAX_XML)
                && let Ok(doc) = crate::xml::parse(&xml)
                && let Some(chart) = crate::odp_chart::read(&doc.root, &cx.charts)
            {
                let Some(mut sh) = new_shape(p, name, x) else { return };
                sh.kind = ShapeKind::Chart(Box::new(chart));
                push_shape(cx, out, sh, el);
                return;
            }
            // A table, before its preview picture.
            if let Some(t) = el.child("table").and_then(|t| table(cx, t)) {
                let Some(mut sh) = new_shape(p, name, x) else { return };
                sh.kind = ShapeKind::Table(t);
                push_shape(cx, out, sh, el);
                return;
            }
            // A picture, or the fallback picture of an embedded object (chart, OLE).
            let images: Vec<&El> = el.children_named("image").collect();
            let pick =
                images.iter().find(|i| i.attr("href").is_some_and(|h| !h.ends_with(".svg") && !h.contains("ObjectReplacements"))).or(images.first());
            if let Some(img) = pick
                && let Some(href) = img.attr("href")
                && !href.contains("://")
                && let Some(data) = entry(&mut cx.zip, href.trim_start_matches("./"), MAX_MEDIA)
            {
                let file = href.rsplit('/').next().unwrap_or(href);
                let Some(media) = p.add_media(file, mime_for(file), data) else { return };
                let mut x = x;
                for side in cx.styles.get("graphic", style, "mirror").unwrap_or_default().split_whitespace() {
                    x.flip_h ^= side == "horizontal";
                    x.flip_v ^= side == "vertical";
                }
                let Some(mut sh) = new_shape(p, name, x) else { return };
                sh.kind = ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, ..Default::default() } };
                sh.ph = ph.filter(|p| {
                    !matches!(p.kind, deckcraft_model::PhType::Title | deckcraft_model::PhType::SubTitle | deckcraft_model::PhType::Body)
                });
                push_shape(cx, out, sh, el);
                return;
            }
            let tb = el.child("text-box");
            // An empty placeholder (`presentation:placeholder`) still marks where text goes.
            if tb.is_none() && ph.is_none() {
                return;
            }
            let pstyle = el.attr("presentation:style-name").or(style);
            let Some(mut sh) = new_shape(p, name, x) else { return };
            sh.text_box = ph.is_none();
            sh.ph = ph;
            sh.fill = graphic_fill(cx, pstyle, false).or(Some(Fill::None));
            sh.line = graphic_line(cx, pstyle).or(Some(Line::none()));
            let outline_list = cx.styles.get("presentation", pstyle, "list-style-name");
            let mut body = match tb {
                Some(tb) => text_body_in(cx, tb, class == "outline", outline_list.as_deref()),
                None => text_body(cx, el, false),
            };
            body_props(cx, pstyle, &mut body);
            // A text frame grows to its text unless its style says otherwise (ODF's default).
            if body.body.autofit.is_none() {
                body.body.autofit = Some(deckcraft_model::text::AutoFit::Shape);
            }
            // Paragraphs without their own alignment take the presentation style's.
            let align = match cx.styles.get("presentation", pstyle, "text-align").as_deref() {
                Some("center") => Some(Align::Center),
                Some("end" | "right") => Some(Align::Right),
                Some("justify") => Some(Align::Justify),
                _ => None,
            };
            for para in body.paragraphs.iter_mut().filter(|p| p.props.align.is_none()) {
                para.props.align = align;
            }
            default_sizes(&mut body, class);
            sh.text = Some(body);
            push_shape(cx, out, sh, el);
        }
        "rect" | "ellipse" | "circle" | "custom-shape" | "polygon" | "polyline" | "path" => {
            let Some(x) = xfrm_of(el) else { return };
            let geom = match el.local() {
                "custom-shape" => el.child("enhanced-geometry").map_or_else(|| Geom::preset("rect"), enhanced_geometry),
                "polygon" | "polyline" => poly_geometry(el, el.is("polygon")),
                "path" => svg_path_geometry(el),
                "rect" if el.attr("corner-radius").and_then(length).is_some_and(|r| r > 0.0) => Geom::preset("roundRect"),
                k => Geom::preset(preset_for(k)),
            };
            let Some(mut sh) = new_shape(p, name, x) else { return };
            sh.geom = geom;
            let open = el.is("polyline");
            sh.fill =
                if open { Some(Fill::None) } else { graphic_fill(cx, style, true).or(Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x72, 0x9f, 0xcf))))) };
            sh.line = graphic_line(cx, style).or(Some(Line::solid(ColorRef::rgb(Rgba::rgb(0x34, 0x65, 0xa4)), 0.75)));
            if el.children_named("p").next().is_some() || el.children_named("list").next().is_some() {
                let mut body = text_body(cx, el, false);
                body.body.anchor = Some(Anchor::Middle);
                body_props(cx, style, &mut body);
                for para in &mut body.paragraphs {
                    para.props.align.get_or_insert(Align::Center);
                }
                sh.text = Some(body);
            }
            push_shape(cx, out, sh, el);
        }
        "line" | "connector" => {
            let g = |k: &str| el.attr(k).and_then(length).unwrap_or(0.0);
            let (x1, y1, x2, y2) = (g("x1"), g("y1"), g("x2"), g("y2"));
            let mut x = Xfrm::new(x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs());
            x.flip_h = x2 < x1;
            x.flip_v = y2 < y1;
            let Some(x) = transformed(el, x) else { return };
            let Some(mut sh) = new_shape(p, name, x) else { return };
            sh.geom = Geom::preset("line");
            sh.line = graphic_line(cx, style).or(Some(Line::solid(ColorRef::rgb(Rgba::rgb(0x34, 0x65, 0xa4)), 0.75)));
            if el.children_named("p").next().is_some() {
                sh.text = Some(text_body(cx, el, false));
            }
            push_shape(cx, out, sh, el);
        }
        _ => {}
    }
}

/// A `draw:enhanced-geometry`: a known `draw:type` as a preset (`ooxml-*` names are DrawingML's
/// own), else its `draw:enhanced-path` when that uses plain numbers.
fn enhanced_geometry(g: &El) -> Geom {
    let kind = g.attr("type").unwrap_or("rectangle");
    if let Some(name) = kind.strip_prefix("ooxml-").filter(|n| deckcraft_geom::preset::info(n).is_some()) {
        let adj = g.attr("modifiers").unwrap_or("").split_whitespace().take(16).map_while(|v| v.parse().ok()).filter(|v: &f64| v.is_finite());
        return Geom::Preset { name: name.into(), adj: adj.collect() };
    }
    let preset = preset_for(kind);
    if preset != "rect" || kind == "rectangle" {
        return Geom::preset(preset);
    }
    let (w, h) = view_box(g).map_or((21600.0, 21600.0), |v| (v.2, v.3));
    g.attr("enhanced-path").and_then(|d| enhanced_path(d, w, h)).unwrap_or_else(|| Geom::preset("rect"))
}

/// `svg:viewBox`: min-x, min-y, width, height.
fn view_box(el: &El) -> Option<(f64, f64, f64, f64)> {
    let v: Vec<f64> = el.attr("viewBox")?.split([' ', ',']).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    match v.as_slice() {
        [x, y, w, h] if w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0 => Some((*x, *y, *w, *h)),
        _ => None,
    }
}

/// An enhanced path of plain coordinates (`M L C Q Z`, `N` ends a sub-path, `F` no fill, `S` no
/// stroke). Formulas (`?f0`) and modifiers (`$0`) and arc commands are not evaluated: `None`.
fn enhanced_path(d: &str, w: f64, h: f64) -> Option<Geom> {
    use deckcraft_model::CustomPath;
    let mut paths = Vec::new();
    let mut cur = CustomPath { w, h, ..Default::default() };
    let mut cmd = 'M';
    let mut nums: Vec<f64> = Vec::new();
    let flush = |cmd: char, nums: &mut Vec<f64>, out: &mut String| -> Option<()> {
        let n = match cmd {
            'M' | 'L' => 2,
            'C' => 6,
            'Q' => 4,
            _ => return nums.is_empty().then_some(()),
        };
        if !nums.len().is_multiple_of(n) {
            return None;
        }
        for (k, chunk) in nums.chunks(n).enumerate() {
            let c = if cmd == 'M' && k > 0 { 'L' } else { cmd };
            out.push(c);
            for v in chunk {
                out.push_str(&format!(" {v}"));
            }
            out.push(' ');
        }
        nums.clear();
        Some(())
    };
    for tok in d.split([' ', ',']).filter(|t| !t.is_empty()) {
        if let Ok(v) = tok.parse::<f64>() {
            nums.push(v);
            continue;
        }
        if tok.len() != 1 {
            return None;
        }
        flush(cmd, &mut nums, &mut cur.d)?;
        let c = tok.chars().next()?;
        match c {
            'M' | 'L' | 'C' | 'Q' => cmd = c,
            'Z' => cur.d.push_str("Z "),
            'N' => {
                if !cur.d.trim().is_empty() {
                    paths.push(std::mem::replace(&mut cur, CustomPath { w, h, ..Default::default() }));
                }
            }
            'F' => cur.fill = deckcraft_geom::preset::FillMode::None,
            'S' => cur.stroke = false,
            _ => return None,
        }
        if paths.len() > 1_000 || cur.d.len() > 1 << 20 {
            return None;
        }
    }
    flush(cmd, &mut nums, &mut cur.d)?;
    if !cur.d.trim().is_empty() {
        paths.push(cur);
    }
    (!paths.is_empty()).then_some(Geom::Custom { paths })
}

/// `draw:polygon` / `draw:polyline`: `svg:points` in the `svg:viewBox` space.
fn poly_geometry(el: &El, closed: bool) -> Geom {
    use deckcraft_model::CustomPath;
    let Some((vx, vy, w, h)) = view_box(el) else { return Geom::preset("rect") };
    let nums: Vec<f64> = el.attr("points").unwrap_or("").split([' ', ',']).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    if nums.len() < 4 {
        return Geom::preset("rect");
    }
    let mut d = String::new();
    for (k, p) in nums.as_chunks::<2>().0.iter().take(100_000).enumerate() {
        d.push_str(&format!("{} {} {} ", if k == 0 { 'M' } else { 'L' }, p[0] - vx, p[1] - vy));
    }
    if closed {
        d.push('Z');
    }
    let fill = if closed { deckcraft_geom::preset::FillMode::Norm } else { deckcraft_geom::preset::FillMode::None };
    Geom::Custom { paths: vec![CustomPath { w, h, d: d.trim().to_string(), fill, stroke: true }] }
}

/// `draw:path`: SVG path data in the `svg:viewBox` space, made absolute (`M L C Q Z`; an arc
/// becomes a line to its end point).
fn svg_path_geometry(el: &El) -> Geom {
    use deckcraft_model::CustomPath;
    let Some((vx, vy, w, h)) = view_box(el) else { return Geom::preset("rect") };
    let d = el.attr("d").unwrap_or("");
    // Tokenize: commands and numbers (`-` and a second `.` start a new number).
    let mut toks: Vec<String> = Vec::new();
    let mut num = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() && ch != 'e' && ch != 'E' {
            if !num.is_empty() {
                toks.push(std::mem::take(&mut num));
            }
            toks.push(ch.to_string());
        } else if ch == ',' || ch.is_whitespace() {
            if !num.is_empty() {
                toks.push(std::mem::take(&mut num));
            }
        } else {
            if (ch == '-' && !num.is_empty() && !num.ends_with(['e', 'E'])) || (ch == '.' && num.contains('.')) {
                toks.push(std::mem::take(&mut num));
            }
            num.push(ch);
        }
        if toks.len() > 400_000 {
            return Geom::preset("rect");
        }
    }
    if !num.is_empty() {
        toks.push(num);
    }
    let mut out = String::new();
    let (mut cx_, mut cy_, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    // The last curve's second control point, for the smooth curves (`S`, `T`) that mirror it.
    let mut ctrl: Option<(char, f64, f64)> = None;
    let mut i = 0;
    let mut cmd = 'M';
    let n = |i: &mut usize| -> Option<f64> {
        let v = toks.get(*i)?.parse::<f64>().ok().filter(|v| v.is_finite())?;
        *i += 1;
        Some(v)
    };
    while i < toks.len() {
        if let Some(c) = toks[i].chars().next().filter(|c| c.is_ascii_alphabetic()) {
            cmd = c;
            i += 1;
            if matches!(cmd, 'Z' | 'z') {
                out.push_str("Z ");
                cx_ = sx;
                cy_ = sy;
                ctrl = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx_, cy_) } else { (0.0, 0.0) };
        let pt = |out: &mut String, x: f64, y: f64| out.push_str(&format!("{} {} ", x - vx, y - vy));
        let start = i;
        let (from_x, from_y) = (cx_, cy_);
        let mirrored = |kind: char| ctrl.filter(|c| c.0 == kind).map_or((from_x, from_y), |(_, x, y)| (2.0 * from_x - x, 2.0 * from_y - y));
        let mut next_ctrl = None;
        match cmd.to_ascii_uppercase() {
            'M' => {
                let (Some(x), Some(y)) = (n(&mut i), n(&mut i)) else { break };
                let (x, y) = (ox + x, oy + y);
                out.push_str("M ");
                pt(&mut out, x, y);
                (cx_, cy_, sx, sy) = (x, y, x, y);
                // Further pairs after a move are lines.
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let (Some(x), Some(y)) = (n(&mut i), n(&mut i)) else { break };
                (cx_, cy_) = (ox + x, oy + y);
                out.push_str("L ");
                pt(&mut out, cx_, cy_);
            }
            'H' => {
                let Some(x) = n(&mut i) else { break };
                cx_ = if rel { cx_ + x } else { x };
                out.push_str("L ");
                pt(&mut out, cx_, cy_);
            }
            'V' => {
                let Some(y) = n(&mut i) else { break };
                cy_ = if rel { cy_ + y } else { y };
                out.push_str("L ");
                pt(&mut out, cx_, cy_);
            }
            'C' => {
                let v: Vec<f64> = (0..6).filter_map(|_| n(&mut i)).collect();
                let [x1, y1, x2, y2, x, y] = v.as_slice() else { break };
                out.push_str("C ");
                pt(&mut out, ox + x1, oy + y1);
                pt(&mut out, ox + x2, oy + y2);
                pt(&mut out, ox + x, oy + y);
                next_ctrl = Some(('C', ox + x2, oy + y2));
                (cx_, cy_) = (ox + x, oy + y);
            }
            'S' => {
                let v: Vec<f64> = (0..4).filter_map(|_| n(&mut i)).collect();
                let [x2, y2, x, y] = v.as_slice() else { break };
                let (x1, y1) = mirrored('C');
                out.push_str("C ");
                pt(&mut out, x1, y1);
                pt(&mut out, ox + x2, oy + y2);
                pt(&mut out, ox + x, oy + y);
                next_ctrl = Some(('C', ox + x2, oy + y2));
                (cx_, cy_) = (ox + x, oy + y);
            }
            'Q' => {
                let v: Vec<f64> = (0..4).filter_map(|_| n(&mut i)).collect();
                let [x1, y1, x, y] = v.as_slice() else { break };
                out.push_str("Q ");
                pt(&mut out, ox + x1, oy + y1);
                pt(&mut out, ox + x, oy + y);
                next_ctrl = Some(('Q', ox + x1, oy + y1));
                (cx_, cy_) = (ox + x, oy + y);
            }
            'T' => {
                let (Some(x), Some(y)) = (n(&mut i), n(&mut i)) else { break };
                let (x1, y1) = mirrored('Q');
                (cx_, cy_) = (ox + x, oy + y);
                out.push_str("Q ");
                pt(&mut out, x1, y1);
                pt(&mut out, cx_, cy_);
                next_ctrl = Some(('Q', x1, y1));
            }
            'A' => {
                let v: Vec<f64> = (0..7).filter_map(|_| n(&mut i)).collect();
                let [_, _, _, _, _, x, y] = v.as_slice() else { break };
                (cx_, cy_) = (ox + x, oy + y);
                out.push_str("L ");
                pt(&mut out, cx_, cy_);
            }
            _ => break,
        }
        ctrl = next_ctrl;
        if i == start {
            break;
        }
    }
    if out.trim().is_empty() {
        return Geom::preset("rect");
    }
    let closed = out.contains('Z');
    let fill = if closed { deckcraft_geom::preset::FillMode::Norm } else { deckcraft_geom::preset::FillMode::None };
    Geom::Custom { paths: vec![CustomPath { w, h, d: out.trim().to_string(), fill, stroke: true }] }
}

/// The `name` elements of a table and how often each repeats (`repeated`), up to [`MAX_TABLE`] in
/// all, taken out of their header and group wrappers.
fn table_parts<'a>(cx: &Ctx, el: &'a El, name: &str, out: &mut Vec<(&'a El, usize)>, left: &mut usize, depth: usize) {
    let repeated = if name == "table-row" { "number-rows-repeated" } else { "number-columns-repeated" };
    if depth > 8 {
        cx.cut(CUT_TABLE);
        return;
    }
    for e in el.elements() {
        if e.is(name) {
            let wanted = repeats(e, repeated);
            let n = wanted.min(*left);
            if n < wanted {
                cx.cut(CUT_TABLE);
            }
            if n == 0 {
                return;
            }
            *left -= n;
            out.push((e, n));
        } else if matches!(
            e.local(),
            "table-rows" | "table-header-rows" | "table-row-group" | "table-columns" | "table-header-columns" | "table-column-group"
        ) {
            table_parts(cx, e, name, out, left, depth + 1);
        }
    }
}

fn repeats(el: &El, attr: &str) -> usize {
    el.attr(attr).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1)
}

/// What an element and its content count for when they repeat.
fn cost(el: &El) -> usize {
    let own = |n: &Node| match n {
        Node::Text(t) => t.len(),
        Node::El(e) => ELEMENT_COST.saturating_add(cost(e)),
    };
    el.children.iter().map(own).fold(0, usize::saturating_add)
}

/// A row's cells, each as often as it repeats (without end: the caller takes [`MAX_TABLE`]).
fn row_cells(row: &El) -> impl Iterator<Item = (&El, usize)> {
    let cells = row.elements().filter(|e| e.is("table-cell") || e.is("covered-table-cell"));
    cells.flat_map(|c| (0..repeats(c, "number-columns-repeated")).map(move |k| (c, k)))
}

/// What [`Ctx::cut`] notes for table rows, columns and cells past a limit.
const CUT_TABLE: &str = "some table rows or columns past the limit were left out";

/// A `table:table`: column widths, row heights, cell text and fill, and merged cells. `None`
/// when the file's tables already hold all the cells they may.
fn table(cx: &Ctx, t: &El) -> Option<Table> {
    let (mut col_els, mut left) = (Vec::new(), MAX_TABLE);
    table_parts(cx, t, "table-column", &mut col_els, &mut left, 0);
    let mut cols = Vec::new();
    for (c, n) in col_els {
        let w = cx.styles.get("table-column", c.attr("style-name"), "column-width").and_then(|v| length(&v)).filter(|w| *w > 0.0).unwrap_or(72.0);
        cols.resize(cols.len() + n, w.min(4000.0));
    }
    let (mut row_els, mut left) = (Vec::new(), MAX_TABLE);
    table_parts(cx, t, "table-row", &mut row_els, &mut left, 0);
    let n_rows = MAX_TABLE - left;
    let widest = row_els.iter().map(|(r, _)| row_cells(r).take(MAX_TABLE).count()).max().unwrap_or(0);
    if cols.len() < widest {
        cols.resize(widest, 72.0);
    }
    // Only the rows `Table::normalize` keeps are built.
    let across = cols.len().max(1);
    let kept = n_rows.min((deckcraft_model::table::MAX_CELLS / across).max(1)).min(cx.cells_left.get() / across);
    if kept < n_rows || row_els.iter().any(|(r, _)| row_cells(r).nth(MAX_TABLE).is_some()) {
        cx.cut(CUT_TABLE);
    }
    if kept < n_rows.min(1) {
        return None;
    }
    cx.cells_left.set(cx.cells_left.get() - kept * across);
    let template = t.attr("template-name").and_then(|n| cx.styles.templates.get(n));
    let mut rows: Vec<Row> = Vec::new();
    // How far down each column's merges reach: a covered cell above that row is `v_merge`.
    let mut merged_to = vec![0usize; cols.len()];
    for (ri, (r, copy)) in row_els.into_iter().flat_map(|(r, n)| (0..n).map(move |k| (r, k))).take(kept).enumerate() {
        let height = cx
            .styles
            .get("table-row", r.attr("style-name"), "row-height")
            .or_else(|| cx.styles.get("table-row", r.attr("style-name"), "min-row-height"));
        let mut row = Row { height: height.and_then(|v| length(&v)).unwrap_or(0.0).clamp(0.0, 4000.0), cells: vec![] };
        let n_cols = row_cells(r).take(MAX_TABLE).count();
        for (ci, (c, repeat)) in row_cells(r).take(MAX_TABLE).enumerate() {
            let mut cell = Cell::new("");
            if c.is("covered-table-cell") {
                cell.h_merge = true;
            } else {
                if copy + repeat == 0 || cx.take_text(|| cost(c)) {
                    cell.text = text_body(cx, c, false);
                }
                let st = c.attr("style-name");
                let tmpl = template.and_then(|tp| template_style(t, tp, (ri, n_rows), (ci, n_cols)));
                // The cell's own style, then the template's style for its place, then defaults.
                let g = |k: &str| {
                    cx.styles
                        .get_named("table-cell", st, k)
                        .or_else(|| cx.styles.get_named("graphic", st, k))
                        .or_else(|| tmpl.and_then(|n| cx.styles.get("table-cell", Some(n), k)))
                        .or_else(|| cx.styles.get("table-cell", None, k))
                };
                cell.fill = fill_from(cx, &g, false);
                let sides = [g("border-left"), g("border-right"), g("border-top"), g("border-bottom")];
                let all = g("border");
                for (k, side) in sides.into_iter().enumerate() {
                    cell.borders[k] = side.or_else(|| all.clone()).and_then(|v| border_line(&v));
                }
                let pad = |k: &str| g(k).or_else(|| g("padding")).and_then(|v| length(&v)).filter(|v| (0.0..500.0).contains(v));
                if let (Some(l), Some(r), Some(t), Some(b)) = (pad("padding-left"), pad("padding-right"), pad("padding-top"), pad("padding-bottom")) {
                    cell.margins = Some([l, r, t, b]);
                }
                // Merges end where the table does.
                let span = |k: &str, room: usize| c.attr(k).and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, room.max(1) as u32);
                cell.grid_span = span("number-columns-spanned", cols.len() - ci);
                cell.row_span = span("number-rows-spanned", kept - ri);
                match g("textarea-vertical-align").or_else(|| g("vertical-align")).as_deref() {
                    Some("middle") => cell.anchor = Some(Anchor::Middle),
                    Some("bottom") => cell.anchor = Some(Anchor::Bottom),
                    _ => {}
                }
            }
            // A covered cell under a vertical merge is v_merge, not h_merge.
            if let Some(to) = merged_to.get_mut(ci) {
                if ri < *to {
                    cell.h_merge = false;
                    cell.v_merge = true;
                }
                *to = (*to).max(ri + cell.row_span as usize);
            }
            row.cells.push(cell);
        }
        rows.push(row);
    }
    let mut table = Table { cols, rows, style: "grid".into(), first_row: false, band_row: false, ..Default::default() };
    table.normalize();
    Some(table)
}

/// The template cell style for a cell at (row, rows) and (column, columns), as the table's
/// `table:use-*-styles` flags ask.
fn template_style<'a>(t: &El, tp: &'a El, (r, rows): (usize, usize), (c, cols): (usize, usize)) -> Option<&'a str> {
    let on = |k: &str| t.attr(k) == Some("true");
    let part = |k: &str| tp.child(k).and_then(|e| e.attr("style-name"));
    let first_row = on("use-first-row-styles");
    let first_col = on("use-first-column-styles");
    let pick = if first_row && r == 0 {
        part("first-row")
    } else if on("use-last-row-styles") && r + 1 == rows {
        part("last-row")
    } else if first_col && c == 0 {
        part("first-column")
    } else if on("use-last-column-styles") && c + 1 == cols {
        part("last-column")
    } else if on("use-banding-rows-styles") && (r - usize::from(first_row)) % 2 == 0 {
        part("odd-rows")
    } else if on("use-banding-columns-styles") && (c - usize::from(first_col)) % 2 == 0 {
        part("odd-columns")
    } else {
        None
    };
    pick.or_else(|| part("body"))
}

/// A cell border such as `0.03cm solid #000000`; `none` is an explicit no-border.
fn border_line(v: &str) -> Option<Line> {
    let v = v.trim();
    if v == "none" || v == "hidden" {
        return Some(Line { fill: Some(Fill::None), ..Default::default() });
    }
    let mut width = None;
    let mut fill = None;
    for part in v.split_whitespace() {
        if let Some(w) = length(part) {
            width = Some(w.clamp(0.0, 100.0));
        } else if let Some(c) = color(part) {
            fill = Some(Fill::solid(c));
        }
    }
    Some(Line { fill: Some(fill?), width, ..Default::default() })
}

/// Insets and vertical alignment from a frame's style.
fn body_props(cx: &Ctx, style: Option<&str>, body: &mut TextBody) {
    let g = |k: &str| cx.styles.get("graphic", style, k).or_else(|| cx.styles.get("presentation", style, k));
    let pad = |k: &str| g(k).or_else(|| g("padding")).and_then(|v| length(&v));
    body.body.inset_l = pad("padding-left").or(body.body.inset_l);
    body.body.inset_r = pad("padding-right").or(body.body.inset_r);
    body.body.inset_t = pad("padding-top").or(body.body.inset_t);
    body.body.inset_b = pad("padding-bottom").or(body.body.inset_b);
    use deckcraft_model::text::AutoFit;
    if g("shrink-to-fit").as_deref() == Some("true") || g("fit-to-size").as_deref() == Some("shrink-to-fit") {
        body.body.autofit = Some(AutoFit::Shrink { font_scale: None, line_reduction: 0.0 });
    } else if let Some(v) = g("auto-grow-height") {
        body.body.autofit = Some(if v == "true" { AutoFit::Shape } else { AutoFit::None });
    }
    match g("textarea-vertical-align").as_deref() {
        Some("middle") => body.body.anchor = Some(Anchor::Middle),
        Some("bottom") => body.body.anchor = Some(Anchor::Bottom),
        Some("top") => body.body.anchor = Some(Anchor::Top),
        _ => {}
    }
}

/// LibreOffice's sizes for title and outline text that names none.
fn default_sizes(body: &mut TextBody, class: &str) {
    let size = |level: u8| match class {
        "title" => Some(44.0),
        "subtitle" => Some(32.0),
        "outline" => Some([32.0, 28.0, 24.0, 20.0, 20.0][level.min(4) as usize]),
        _ => None,
    };
    for para in &mut body.paragraphs {
        if let Some(s) = size(para.level) {
            for r in &mut para.runs {
                r.props.size.get_or_insert(s);
            }
            para.end_props.size.get_or_insert(s);
        }
    }
}

fn run_props(cx: &Ctx, family: &str, style: Option<&str>, base: &RunProps) -> RunProps {
    // A span without a style keeps its paragraph's look; a paragraph without one has the defaults.
    let g = |k: &str| if style.is_none() && family == "text" { None } else { cx.styles.get(family, style, k) };
    let mut r = base.clone();
    if let Some(v) = g("font-size") {
        // A percentage scales the size the text inherits.
        let pct = v.trim().strip_suffix('%').and_then(|n| n.parse::<f64>().ok()).filter(|n| n.is_finite());
        let size = match pct {
            Some(p) => base.size.map(|b| b * p / 100.0),
            None => length(&v),
        };
        if let Some(s) = size.filter(|s| *s > 0.0) {
            r.size = Some(s.min(4000.0));
        }
    }
    if let Some(w) = g("font-weight") {
        r.bold = Some(w == "bold" || w.parse::<u32>().is_ok_and(|n| n >= 600));
    }
    if let Some(i) = g("font-style") {
        r.italic = Some(i == "italic" || i == "oblique");
    }
    if let Some(u) = g("text-underline-style") {
        r.underline = Some(if u == "none" {
            "none".into()
        } else if g("text-underline-type").as_deref() == Some("double") {
            "dbl".into()
        } else {
            "sng".into()
        });
    }
    if let Some(t) = g("text-line-through-style") {
        use deckcraft_model::text::Strike;
        r.strike = Some(if t == "none" {
            Strike::None
        } else if g("text-line-through-type").as_deref() == Some("double") {
            Strike::Double
        } else {
            Strike::Single
        });
    }
    if let Some(pos) = g("text-position") {
        // `super`, `sub`, `33%` or `-33% 58%`: the raise as a share of the font size.
        let first = pos.split_whitespace().next().unwrap_or("");
        let b = match first {
            "super" => Some(0.33),
            "sub" => Some(-0.33),
            v => v.trim_end_matches('%').parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| (n / 100.0).clamp(-1.0, 1.0)),
        };
        if let Some(b) = b {
            r.baseline = Some(b);
        }
    }
    if g("text-transform").as_deref() == Some("uppercase") {
        r.caps = Some(deckcraft_model::text::Caps::All);
    } else if g("font-variant").as_deref() == Some("small-caps") {
        r.caps = Some(deckcraft_model::text::Caps::Small);
    }
    if let Some(sp) = g("letter-spacing").filter(|v| v != "normal").and_then(|v| length(&v)) {
        r.spacing = Some(sp.clamp(-400.0, 400.0));
    }
    if let Some(c) = g("color").and_then(|c| color(&c)) {
        r.fill = Some(Fill::solid(c));
    }
    if let Some(c) = g("background-color").filter(|v| v != "transparent").and_then(|c| color(&c)) {
        r.highlight = Some(c);
    }
    if let Some(f) = g("font-name").or_else(|| g("font-family")) {
        let f = f.trim_matches(['\'', '"']).to_string();
        if !f.is_empty() {
            r.font = Some(f);
        }
    }
    r
}

/// Where a list's paragraphs get their bullets: the `text:list-style` in force, or a plain
/// bullet for presentation outlines that name none.
#[derive(Clone, Copy)]
struct ListCtx<'a> {
    style: Option<&'a str>,
    /// Outline text: list items without a list style still get a bullet.
    bullets: bool,
}

/// Paragraphs of a text container (`draw:text-box`, or a shape holding `text:p` directly).
fn text_body(cx: &Ctx, el: &El, bullets: bool) -> TextBody {
    text_body_in(cx, el, bullets, None)
}

/// [`text_body`] whose lists default to `list_style` (a presentation style's outline list).
fn text_body_in(cx: &Ctx, el: &El, bullets: bool, list_style: Option<&str>) -> TextBody {
    let mut paras = Vec::new();
    collect_paras(cx, el, None, ListCtx { style: list_style, bullets }, &mut paras, 0);
    if paras.is_empty() {
        paras.push(Paragraph::default());
    }
    TextBody { paragraphs: paras, ..Default::default() }
}

/// What [`Ctx::cut`] notes for paragraphs and runs past a limit.
const CUT_TEXT: &str = "some text past the limit was left out";

/// `level`: `None` outside any list, else the list depth (0 for the outermost).
fn collect_paras(cx: &Ctx, el: &El, level: Option<u8>, list: ListCtx, out: &mut Vec<Paragraph>, depth: usize) {
    if depth > 24 {
        cx.cut(CUT_TEXT);
        return;
    }
    for c in el.elements() {
        if out.len() >= MAX_PARAGRAPHS {
            cx.cut(CUT_TEXT);
            return;
        }
        match c.local() {
            "p" | "h" => out.push(paragraph(cx, c, level, false, list)),
            "list" => {
                let next = level.map_or(0, |l| l.saturating_add(1).min(8));
                let inner = ListCtx { style: c.attr("style-name").filter(|n| cx.styles.lists.contains_key(*n)).or(list.style), ..list };
                for item in c.elements().filter(|e| e.is("list-item") || e.is("list-header")) {
                    let header = item.is("list-header");
                    for ic in item.elements() {
                        if out.len() >= MAX_PARAGRAPHS {
                            cx.cut(CUT_TEXT);
                            return;
                        }
                        match ic.local() {
                            "p" | "h" => out.push(paragraph(cx, ic, Some(next), header, inner)),
                            "list" => collect_paras(
                                cx,
                                &El { children: vec![Node::El(ic.clone())], ..Default::default() },
                                Some(next),
                                inner,
                                out,
                                depth + 1,
                            ),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The bullet and indents a list level gives its paragraphs.
fn list_level(cx: &Ctx, style: &str, level: u8) -> Option<(Option<Bullet>, Option<f64>, Option<f64>, Option<f64>)> {
    let ls = cx.styles.lists.get(style)?;
    let want = (level + 1).to_string();
    let lv = ls.elements().find(|e| e.local().starts_with("list-level-style") && e.attr("level") == Some(want.as_str()))?;
    let bullet = match lv.local() {
        "list-level-style-bullet" => match lv.attr("bullet-char").map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => Some(Bullet::Char { char: c.chars().next().map(String::from).unwrap_or_default() }),
            None => Some(Bullet::None),
        },
        "list-level-style-number" => {
            let fmt = lv.attr("num-format").unwrap_or("");
            let suf = lv.attr("num-suffix").unwrap_or("");
            let pre = lv.attr("num-prefix").unwrap_or("");
            let kind = match fmt {
                "1" => "arabic",
                "i" => "romanLc",
                "I" => "romanUc",
                "a" => "alphaLc",
                "A" => "alphaUc",
                _ => "",
            };
            let tail = match (pre, suf) {
                ("(", ")") => "ParenBoth",
                (_, ")") => "ParenR",
                (_, ".") => "Period",
                _ => "Plain",
            };
            let start = lv.u32("start-value").unwrap_or(1).clamp(1, 32_767);
            if kind.is_empty() { Some(Bullet::None) } else { Some(Bullet::AutoNum { scheme: format!("{kind}{tail}"), start_at: start }) }
        }
        "list-level-style-image" => Some(Bullet::Char { char: "•".into() }),
        _ => None,
    };
    let props = lv.child("list-level-properties");
    let before = props.and_then(|p| p.attr("space-before")).and_then(length);
    let label = props.and_then(|p| p.attr("min-label-width")).and_then(length);
    let size = lv.attr("bullet-relative-size").and_then(|v| v.trim().trim_end_matches('%').parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0);
    Some((bullet, before.map(|b| b + label.unwrap_or(0.0)), label.map(|l| -l), size.map(|v| (v / 100.0).clamp(0.25, 4.0))))
}

fn spacing_of(v: &str) -> Option<deckcraft_model::text::Spacing> {
    use deckcraft_model::text::Spacing;
    let v = v.trim();
    if let Some(p) = v.strip_suffix('%') {
        return p.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).map(|n| Spacing::Pct((n / 100.0).min(10.0)));
    }
    length(v).map(|p| Spacing::Pts(p.clamp(0.0, 4000.0)))
}

fn paragraph(cx: &Ctx, el: &El, level: Option<u8>, header: bool, list: ListCtx) -> Paragraph {
    let pstyle = el.attr("style-name");
    let base = run_props(cx, "paragraph", pstyle, &RunProps::default());
    let mut para = Paragraph { level: level.unwrap_or(0), ..Default::default() };
    let g = |k: &str| cx.styles.get("paragraph", pstyle, k);
    match g("text-align").as_deref() {
        Some("center") => para.props.align = Some(Align::Center),
        Some("end" | "right") => para.props.align = Some(Align::Right),
        Some("justify") => para.props.align = Some(Align::Justify),
        Some("start" | "left") => para.props.align = Some(Align::Left),
        _ => {}
    }
    para.props.space_before = g("margin-top").and_then(|v| spacing_of(&v)).filter(|s| !matches!(s, deckcraft_model::text::Spacing::Pct(_)));
    para.props.space_after = g("margin-bottom").and_then(|v| spacing_of(&v)).filter(|s| !matches!(s, deckcraft_model::text::Spacing::Pct(_)));
    para.props.line_spacing = g("line-height")
        .filter(|v| v != "normal")
        .and_then(|v| spacing_of(&v))
        .or_else(|| g("line-height-at-least").and_then(|v| length(&v)).map(|p| deckcraft_model::text::Spacing::Pts(p.clamp(0.0, 4000.0))));
    if level.is_some() && !header {
        let own = g("list-style-name").filter(|n| cx.styles.lists.contains_key(n));
        let found = list.style.and_then(|s| list_level(cx, s, para.level)).or_else(|| own.and_then(|s| list_level(cx, &s, para.level)));
        match found {
            Some((bullet, margin, indent, size)) => {
                para.props.bullet = bullet;
                para.props.margin_left = margin;
                para.props.indent = indent;
                para.props.bullet_size = size;
            }
            None => para.props.bullet = Some(if list.bullets { Bullet::Char { char: "•".into() } } else { Bullet::None }),
        }
    } else {
        para.props.bullet = Some(Bullet::None);
        para.props.margin_left = g("margin-left").and_then(|v| length(&v));
        para.props.indent = g("text-indent").and_then(|v| length(&v));
    }
    spans(cx, el, &base, &mut para.runs, 0);
    para.end_props = cx.run_look(&base);
    para.runs.retain(|r| !r.text.is_empty() || !matches!(r.kind, RunKind::Text));
    para
}

fn spans(cx: &Ctx, el: &El, props: &RunProps, runs: &mut Vec<Run>, depth: usize) {
    if depth > 24 {
        cx.cut(CUT_TEXT);
        return;
    }
    let push = |runs: &mut Vec<Run>, t: &str, props: &RunProps| {
        if let Some(last) = runs.last_mut()
            && matches!(last.kind, RunKind::Text)
            && last.props == *props
        {
            last.text.push_str(t);
        } else {
            runs.push(Run { text: t.to_string(), props: cx.run_look(props), ..Run::new("") });
        }
    };
    for n in &el.children {
        if runs.len() >= MAX_RUNS {
            cx.cut(CUT_TEXT);
            return;
        }
        match n {
            Node::Text(t) => {
                // ODF collapses white space in text (spaces are `text:s`).
                let words: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
                let lead = t.starts_with(char::is_whitespace);
                let trail = t.ends_with(char::is_whitespace);
                let mut s = String::new();
                if lead && !words.is_empty() {
                    s.push(' ');
                }
                s.push_str(&words);
                if trail && !words.is_empty() {
                    s.push(' ');
                }
                if words.is_empty() && (lead || trail) {
                    s.push(' ');
                }
                if !s.is_empty() {
                    push(runs, &s, props);
                }
            }
            Node::El(c) => match c.local() {
                "span" => {
                    let p2 = run_props(cx, "text", c.attr("style-name"), props);
                    spans(cx, c, &p2, runs, depth + 1);
                }
                "a" => {
                    let mut p2 = run_props(cx, "text", c.attr("style-name"), props);
                    if let Some(h) = c.attr("href").filter(|h| !h.trim().is_empty()) {
                        p2.link = Some(link(deckcraft_model::text::Action::Url { url: h.trim().to_string() }));
                    }
                    spans(cx, c, &p2, runs, depth + 1);
                }
                "s" => {
                    let wanted = c.attr("c").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1);
                    let n = wanted.clamp(1, 1000);
                    if n < wanted {
                        cx.cut(CUT_TEXT);
                    }
                    push(runs, &" ".repeat(if cx.take_text(|| n - 1) { n } else { 1 }), props);
                }
                "tab" => push(runs, "\t", props),
                "line-break" => runs.push(Run { text: String::new(), props: cx.run_look(props), kind: RunKind::Break }),
                "page-number" => runs.push(Run { text: c.text(), props: cx.run_look(props), kind: RunKind::Field { field: "slidenum".into() } }),
                // Notes, annotations and change marks hold text that isn't the paragraph's.
                "note" | "annotation" | "tracked-changes" | "bookmark-start" | "bookmark-end" | "soft-page-break" => {}
                _ => spans(cx, c, props, runs, depth + 1),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths() {
        assert_eq!(length("1in"), Some(72.0));
        assert!((length("2.54cm").unwrap() - 72.0).abs() < 1e-9);
        assert_eq!(length("12pt"), Some(12.0));
        assert_eq!(length("x"), None);
        assert_eq!(length("3furlongs"), None);
    }
}
