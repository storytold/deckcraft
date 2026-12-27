//! OpenDocument Presentation (.odp) export: slides (size, background, hidden, transitions),
//! autoshapes and text boxes with their text, connectors, groups, pictures (with crops), tables,
//! charts, master pages, and speaker notes.
//!
//! Everything is written with explicit formatting (automatic styles resolved through the
//! placeholder and theme chain), so the file looks the same without our masters. Gradients keep
//! their first and last colours; dashes map to ODF stroke dashes; line patterns become hatches
//! and dotted patterns a blended colour; picture fills become bitmap fills. Charts become ODF chart
//! objects; chart types with no ODF form (and objects we only keep) are written as pictures drawn
//! by the caller's hook. Audio and video are embedded as plugins, ink strokes become polylines and
//! animations become ODF animation nodes. What can't be kept is reported. Not written yet: shadows
//! and other shape effects.

use std::collections::HashMap;
use std::fmt::Write as _;

use deckcraft_color::Rgba;
use deckcraft_geom::{Rect, Xfrm};
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::style::Fill;
use deckcraft_model::style::{Dash, GradientShape};
use deckcraft_model::table::Table;
use deckcraft_model::text::{Align, Anchor, Bullet, Caps, Paragraph, RunKind, Spacing, Strike, TextBody};
use deckcraft_model::{Geom, MediaId, Presentation, Shape, ShapeKind, Slide};

use crate::PptxError;

pub const MIMETYPE: &str = "application/vnd.oasis.opendocument.presentation";

const NS: [(&str, &str); 15] = [
    ("xmlns:anim", "urn:oasis:names:tc:opendocument:xmlns:animation:1.0"),
    ("xmlns:office", "urn:oasis:names:tc:opendocument:xmlns:office:1.0"),
    ("xmlns:style", "urn:oasis:names:tc:opendocument:xmlns:style:1.0"),
    ("xmlns:text", "urn:oasis:names:tc:opendocument:xmlns:text:1.0"),
    ("xmlns:table", "urn:oasis:names:tc:opendocument:xmlns:table:1.0"),
    ("xmlns:draw", "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"),
    ("xmlns:fo", "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"),
    ("xmlns:xlink", "http://www.w3.org/1999/xlink"),
    ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
    ("xmlns:meta", "urn:oasis:names:tc:opendocument:xmlns:meta:1.0"),
    ("xmlns:svg", "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"),
    ("xmlns:presentation", "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"),
    ("xmlns:smil", "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0"),
    ("xmlns:script", "urn:oasis:names:tc:opendocument:xmlns:script:1.0"),
    ("xmlns:dom", "http://www.w3.org/2001/xml-events"),
];

fn root(name: &str) -> A {
    let mut a = A::new();
    for (k, v) in NS {
        a = a.a(k, v);
    }
    let _ = name;
    a.a("office:version", "1.3")
}

fn cm(pt: f64) -> String {
    format!("{:.3}cm", if pt.is_finite() { pt } else { 0.0 } / 72.0 * 2.54)
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// Escaped attribute value (characters XML 1.0 forbids are dropped).
fn esc_attr(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    craft_xml::push_esc_attr(&mut o, s);
    o
}

/// Attributes for an element's start tag.
#[derive(Default)]
struct A {
    v: Vec<(&'static str, String)>,
}

impl A {
    fn new() -> Self {
        A::default()
    }
    fn a(mut self, k: &'static str, v: impl ToString) -> Self {
        self.v.push((k, v.to_string()));
        self
    }
}

/// An XML part built as a string.
struct W {
    s: String,
}

impl W {
    fn new() -> Self {
        W { s: String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n") }
    }
    fn open(&mut self, name: &str, a: A) {
        let _ = write!(self.s, "<{name}");
        for (k, v) in &a.v {
            let _ = write!(self.s, " {k}=\"{}\"", esc_attr(v));
        }
        self.s.push('>');
    }
    fn close(&mut self, name: &str) {
        let _ = write!(self.s, "</{name}>");
    }
    fn raw(&mut self, xml: &str) {
        self.s.push_str(xml);
    }
    fn finish(self) -> Vec<u8> {
        self.s.into_bytes()
    }
}

/// Automatic styles, de-duplicated by their properties.
#[derive(Default)]
struct Styles {
    xml: String,
    seen: HashMap<String, String>,
    n: usize,
    /// Put before every name (styles.xml's master page styles stay apart from content.xml's).
    tag: &'static str,
}

impl Styles {
    /// A style of `family` with `props` (the inner XML); returns its name.
    fn get(&mut self, prefix: &str, family: &str, props: String) -> String {
        let key = format!("{family}|{props}");
        if let Some(n) = self.seen.get(&key) {
            return n.clone();
        }
        self.n += 1;
        let name = format!("{}{prefix}{}", self.tag, self.n);
        if family == "list" {
            let _ = write!(self.xml, "<text:list-style style:name=\"{name}\">{props}</text:list-style>");
        } else {
            let _ = write!(self.xml, "<style:style style:name=\"{name}\" style:family=\"{family}\">{props}</style:style>");
        }
        self.seen.insert(key, name.clone());
        name
    }
}

fn attrs(a: &[(&str, String)]) -> String {
    let mut s = String::new();
    for (k, v) in a {
        let _ = write!(s, " {k}=\"{}\"", esc_attr(v));
    }
    s
}

/// How a table cell looks under its table style (the renderer knows the built-in styles).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellLook {
    pub fill: Option<Rgba>,
    pub text: Option<Rgba>,
    pub bold: bool,
    /// Left, right, top, bottom: colour and width in points.
    pub borders: [Option<(Rgba, f64)>; 4],
}

/// Supplies [`CellLook`]s: `(presentation, slide, table, row, column)`.
pub type CellLookFn<'a> = &'a dyn Fn(&Presentation, &Slide, &Table, usize, usize) -> Option<CellLook>;

/// Draws a shape ODF can't describe (charts, kept objects) as PNG bytes: `(presentation, slide,
/// shape)`.
pub type PictureFn<'a> = &'a dyn Fn(&Presentation, &Slide, &Shape) -> Option<Vec<u8>>;

/// What the caller can supply that this crate can't compute itself.
#[derive(Default, Clone, Copy)]
pub struct Hooks<'a> {
    pub cell_look: Option<CellLookFn<'a>>,
    pub picture: Option<PictureFn<'a>>,
}

struct Out<'a> {
    pres: &'a Presentation,
    styles: Styles,
    /// Named styles for `office:styles` in styles.xml (gradients, stroke dashes).
    named: String,
    named_seen: HashMap<String, String>,
    cell_look: Option<CellLookFn<'a>>,
    picture_hook: Option<PictureFn<'a>>,
    /// The slide being written, and its animated shapes (they get `draw:id`s).
    slide: Option<&'a Slide>,
    animated: Vec<deckcraft_model::ShapeId>,
    /// Paragraphs animated on their own (shape, index): they get `xml:id`s.
    para_targets: Vec<(deckcraft_model::ShapeId, usize)>,
    /// Generated pictures: (package path, PNG bytes).
    generated: Vec<(String, Vec<u8>)>,
    media: Vec<(MediaId, String)>,
    skipped: usize,
    /// Shapes written on the current slide, so animations never target a missing one.
    written: Vec<deckcraft_model::ShapeId>,
    /// Group nesting depth, capped at [`MAX_GROUP_DEPTH`].
    depth: usize,
    /// What the file could not keep, one English phrase each.
    lost: Vec<String>,
    /// styles.xml's automatic styles for the master pages.
    master_styles: String,
    /// Chart objects: folder (`Object 1`) and its content.xml.
    objects: Vec<(String, String)>,
    /// Each slide's `draw:name`, for slide jumps.
    page_names: Vec<(deckcraft_model::SlideId, String)>,
}

use crate::odp::MAX_GROUP_DEPTH;

impl Out<'_> {
    fn lose(&mut self, what: &str) {
        if !self.lost.iter().any(|l| l == what) {
            self.lost.push(what.to_string());
        }
    }

    /// A named `office:styles` element built by `f(name)`, de-duplicated by `key`.
    fn named(&mut self, prefix: &str, key: String, f: impl FnOnce(&str) -> String) -> String {
        if let Some(n) = self.named_seen.get(&key) {
            return n.clone();
        }
        let name = format!("{prefix}{}", self.named_seen.len() + 1);
        self.named.push_str(&f(&name));
        self.named_seen.insert(key, name.clone());
        name
    }
    fn picture(&mut self, id: MediaId) -> Option<String> {
        if let Some((_, n)) = self.media.iter().find(|m| m.0 == id) {
            return Some(n.clone());
        }
        let m = self.pres.media(id)?;
        let ext = match m.content_type.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/svg+xml" => "svg",
            "image/bmp" => "bmp",
            "image/tiff" => "tif",
            "image/webp" => "webp",
            "image/x-emf" | "image/emf" => "emf",
            "image/x-wmf" | "image/wmf" => "wmf",
            "video/mp4" => "mp4",
            "video/quicktime" => "mov",
            "video/webm" => "webm",
            "video/x-msvideo" => "avi",
            "video/x-ms-wmv" => "wmv",
            "audio/mpeg" => "mp3",
            "audio/wav" | "audio/x-wav" => "wav",
            "audio/ogg" => "ogg",
            "audio/mp4" | "audio/x-m4a" => "m4a",
            _ => "bin",
        };
        let folder = if m.content_type.starts_with("image/") { "Pictures" } else { "Media" };
        let name = format!("{folder}/media{}.{ext}", id.0);
        self.media.push((id, name.clone()));
        Some(name)
    }
}

/// Position attributes: plain `svg:x/y` or, when rotated, `draw:transform` about the centre.
fn place(x: &Xfrm) -> Vec<(&'static str, String)> {
    let mut v = vec![("svg:width", cm(x.w)), ("svg:height", cm(x.h))];
    if x.rot.abs() < 1e-6 {
        v.push(("svg:x", cm(x.x)));
        v.push(("svg:y", cm(x.y)));
    } else {
        // ODF rotates counter-clockwise about the shape's origin, then translates.
        let a = -x.rot.to_radians();
        let (s, c) = a.sin_cos();
        let (hw, hh) = (x.w / 2.0, x.h / 2.0);
        let (rx, ry) = (hw * c + hh * s, -hw * s + hh * c);
        let (tx, ty) = (x.x + hw - rx, x.y + hh - ry);
        v.push(("draw:transform", format!("rotate ({a:.6}) translate ({} {})", cm(tx), cm(ty))));
    }
    v
}

/// [`place`] for a custom shape: LibreOffice mirrors it after turning it, so one mirror turns the
/// other way.
fn place_mirrored(x: &Xfrm) -> Vec<(&'static str, String)> {
    let rot = if x.flip_h == x.flip_v { x.rot } else { (-x.rot).rem_euclid(360.0) };
    place(&Xfrm { rot, ..*x })
}

/// The flips as `draw:enhanced-geometry` attributes.
fn mirror(x: &Xfrm) -> String {
    let on = |f: bool, k: &str| if f { format!(" draw:mirror-{k}=\"true\"") } else { String::new() };
    on(x.flip_h, "horizontal") + &on(x.flip_v, "vertical")
}

/// A group child's box on the slide, the group's own rotation and flips worked into it.
fn child_box(group: &Xfrm, ch: &Xfrm, c: &Xfrm) -> Xfrm {
    let a = deckcraft_geom::group_child_affine(group, Rect::new(ch.x, ch.y, ch.x + ch.w, ch.y + ch.h));
    let sx = if ch.w.abs() > 1e-9 { group.w / ch.w } else { 1.0 };
    let sy = if ch.h.abs() > 1e-9 { group.h / ch.h } else { 1.0 };
    // The group scales the child as already turned, so its edges are scaled, not its box (exact
    // for quarter turns; a skew has no place in a box).
    let (sin, cos) = c.rot.to_radians().sin_cos();
    let along = deckcraft_geom::Vec2::new(sx * cos, sy * sin);
    let (w, h) = (c.w * along.hypot(), c.h * (sx * sin).hypot(sy * cos));
    let rot = along.y.atan2(along.x).to_degrees();
    let mid = a * deckcraft_geom::Point::new(c.x + c.w / 2.0, c.y + c.h / 2.0);
    // One flip turns the child's own rotation the other way.
    let turn = if group.flip_h != group.flip_v { -rot } else { rot };
    Xfrm {
        x: mid.x - w / 2.0,
        y: mid.y - h / 2.0,
        w,
        h,
        rot: (group.rot + turn).rem_euclid(360.0),
        flip_h: group.flip_h != c.flip_h,
        flip_v: group.flip_v != c.flip_v,
    }
}

/// Does its group's stretch slant a turned child, which [`child_box`] can't keep?
fn slants(group: &Xfrm, ch: &Xfrm, c: &Xfrm) -> bool {
    if [ch.w, ch.h, c.w, c.h].iter().any(|v| v.abs() < 1e-9) {
        return false;
    }
    let (sx, sy) = (group.w / ch.w, group.h / ch.h);
    let (sin, cos) = c.rot.to_radians().sin_cos();
    // The cosine between the edges, 0 while they stay square; under half a degree isn't seen.
    let square = (sx * cos).hypot(sy * sin) * (sx * sin).hypot(sy * cos);
    (sin * cos * (sy * sy - sx * sx)).abs() > 0.01 * square
}

/// PowerPoint preset → ODF `draw:type` (LibreOffice also reads `ooxml-<preset>` for the rest).
fn draw_type(name: &str) -> String {
    match name {
        "rect" => "rectangle",
        "roundRect" => "round-rectangle",
        "ellipse" => "ellipse",
        "triangle" => "isosceles-triangle",
        "rtTriangle" => "right-triangle",
        "diamond" => "diamond",
        "parallelogram" => "parallelogram",
        "trapezoid" => "trapezoid",
        "hexagon" => "hexagon",
        "octagon" => "octagon",
        "pentagon" => "pentagon",
        "star4" => "star4",
        "star5" => "star5",
        "star8" => "star8",
        "star24" => "star24",
        "rightArrow" => "right-arrow",
        "leftArrow" => "left-arrow",
        "upArrow" => "up-arrow",
        "downArrow" => "down-arrow",
        "leftRightArrow" => "left-right-arrow",
        "upDownArrow" => "up-down-arrow",
        "heart" => "heart",
        "cloud" => "cloud",
        "can" => "can",
        "cube" => "cube",
        "smileyFace" => "smiley",
        "sun" => "sun",
        "moon" => "moon",
        "lightningBolt" => "lightning",
        "donut" => "ring",
        "plus" => "cross",
        "frame" => "frame",
        "flowChartProcess" => "flowchart-process",
        "flowChartDecision" => "flowchart-decision",
        "flowChartTerminator" => "flowchart-terminator",
        other => return format!("ooxml-{other}"),
    }
    .to_string()
}

/// Enhanced-path units in a point (its numbers are whole).
const PATH_SCALE: f64 = 100.0;

/// A preset's outline as a `draw:enhanced-path`.
fn preset_path(g: &deckcraft_geom::preset::Geometry) -> String {
    use deckcraft_geom::PathEl;
    let mut d = String::new();
    for p in &g.paths {
        for el in p.path.elements() {
            let (cmd, pts) = match *el {
                PathEl::MoveTo(a) => ("M", vec![a]),
                PathEl::LineTo(a) => ("L", vec![a]),
                PathEl::QuadTo(a, b) => ("Q", vec![a, b]),
                PathEl::CurveTo(a, b, c) => ("C", vec![a, b, c]),
                PathEl::ClosePath => ("Z", vec![]),
            };
            d.push_str(cmd);
            for q in pts {
                let _ = write!(d, " {:.0} {:.0}", q.x * PATH_SCALE, q.y * PATH_SCALE);
            }
            d.push(' ');
        }
        if matches!(p.fill, deckcraft_geom::preset::FillMode::None) {
            d.push_str("F ");
        }
        if !p.stroke {
            d.push_str("S ");
        }
        d.push_str("N ");
    }
    d.trim_end().to_string()
}

fn geometry(g: &Geom, x: &Xfrm) -> String {
    let mirror = mirror(x);
    match g {
        Geom::Preset { name, .. } if name == "rect" => {
            format!(
                "<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\"{mirror} draw:type=\"rectangle\" draw:enhanced-path=\"M 0 0 L 21600 0 21600 21600 0 21600 Z N\"/>"
            )
        }
        Geom::Preset { name, adj } => {
            let kind = draw_type(name);
            if adj.is_empty() && !kind.starts_with("ooxml-") {
                return format!("<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\"{mirror} draw:type=\"{kind}\"/>");
            }
            // ODF readers know no `ooxml-*` outline, nor DrawingML's adjustments: both are given.
            let (w, h) = (x.w.max(0.01), x.h.max(0.01));
            let d = deckcraft_geom::preset::build(name, w, h, adj).map(|g| preset_path(&g)).unwrap_or_default();
            let modifiers = adj.iter().map(f64::to_string).collect::<Vec<_>>().join(" ");
            format!(
                "<draw:enhanced-geometry svg:viewBox=\"0 0 {:.0} {:.0}\"{mirror} draw:type=\"ooxml-{}\" draw:modifiers=\"{modifiers}\" draw:enhanced-path=\"{d}\"/>",
                (w * PATH_SCALE).ceil(),
                (h * PATH_SCALE).ceil(),
                esc_attr(name)
            )
        }
        Geom::Custom { paths } => {
            let (w, h) = paths.iter().fold((1.0f64, 1.0f64), |(w, h), p| (w.max(p.w), h.max(p.h)));
            let mut d = String::new();
            for p in paths {
                let k = (if p.w > 0.0 { w / p.w } else { 1.0 }, if p.h > 0.0 { h / p.h } else { 1.0 });
                let mut xy = 0;
                for tok in p.d.split_whitespace() {
                    match tok.parse::<f64>() {
                        Ok(v) => {
                            let s = if xy % 2 == 0 { k.0 } else { k.1 };
                            let _ = write!(d, "{} ", (v * s).round());
                            xy += 1;
                        }
                        Err(_) => {
                            d.push_str(tok);
                            d.push(' ');
                            xy = 0;
                        }
                    }
                }
                if matches!(p.fill, deckcraft_geom::preset::FillMode::None) {
                    d.push_str("F ");
                }
                if !p.stroke {
                    d.push_str("S ");
                }
                d.push_str("N ");
            }
            format!(
                "<draw:enhanced-geometry svg:viewBox=\"0 0 {} {}\"{mirror} draw:type=\"non-primitive\" draw:enhanced-path=\"{}\"/>",
                w.round(),
                h.round(),
                esc_attr(d.trim())
            )
        }
    }
}

fn fill_props(o: &mut Out, ctx: &Ctx, f: Option<&Fill>, ph: Option<Rgba>) -> Vec<(&'static str, String)> {
    let solid = |c: Rgba| {
        let mut v = vec![("draw:fill", "solid".to_string()), ("draw:fill-color", hex(c))];
        if c.a < 255 {
            v.push(("draw:opacity", format!("{:.0}%", c.a as f64 / 2.55)));
        }
        v
    };
    match f {
        Some(Fill::Solid { color }) => solid(ctx.color(color, ph)),
        Some(Fill::Gradient(g)) if g.stops.len() >= 2 => {
            let mut stops = g.stops.clone();
            stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            let (c0, c1) = (ctx.color(&stops[0].color, ph), ctx.color(&stops[stops.len() - 1].color, ph));
            let (style, extra) = match &g.shape {
                // DrawingML: degrees clockwise from left→right; ODF: tenths counter-clockwise from top→bottom.
                GradientShape::Linear { angle, .. } => {
                    ("linear", format!(" draw:angle=\"{}\"", (((90.0 - angle) % 360.0 + 360.0) % 360.0 * 10.0).round() as i64))
                }
                GradientShape::Path { path, focus } => {
                    let cx = (focus[0] + (1.0 - focus[2])) / 2.0 * 100.0;
                    let cy = (focus[1] + (1.0 - focus[3])) / 2.0 * 100.0;
                    (if path == "circle" { "radial" } else { "rectangular" }, format!(" draw:cx=\"{cx:.0}%\" draw:cy=\"{cy:.0}%\""))
                }
            };
            // A path gradient runs from its centre (DrawingML's first stop) outwards; ODF's radial
            // runs from the border (start) to the centre (end).
            let (start, end) = if style == "linear" { (c0, c1) } else { (c1, c0) };
            let key = format!("{style}{extra}{}{}", hex(start), hex(end));
            let name = o.named("Gradient_", key, |n| {
                format!(
                    "<draw:gradient draw:name=\"{n}\" draw:style=\"{style}\"{extra} draw:start-color=\"{}\" draw:end-color=\"{}\" draw:start-intensity=\"100%\" draw:end-intensity=\"100%\" draw:border=\"0%\"/>",
                    hex(start),
                    hex(end)
                )
            });
            vec![("draw:fill", "gradient".into()), ("draw:fill-gradient-name", name)]
        }
        Some(Fill::Gradient(g)) => g.stops.first().map(|s| solid(ctx.color(&s.color, ph))).unwrap_or_else(|| vec![("draw:fill", "none".into())]),
        Some(Fill::Pattern(pf)) => {
            let (fg, bg) = (ctx.color(&pf.fg, ph), ctx.color(&pf.bg, ph));
            match hatch(&pf.preset) {
                Some((style, angle, dist)) => {
                    let key = format!("{style}/{angle}/{dist}/{}", hex(fg));
                    let name = o.named("Hatch_", key, |n| {
                        format!(
                            "<draw:hatch draw:name=\"{n}\" draw:style=\"{style}\" draw:color=\"{}\" draw:distance=\"{}\" draw:rotation=\"{}\"/>",
                            hex(fg),
                            cm(dist),
                            angle * 10
                        )
                    });
                    vec![
                        ("draw:fill", "hatch".into()),
                        ("draw:fill-hatch-name", name),
                        ("draw:fill-hatch-solid", "true".into()),
                        ("draw:fill-color", hex(bg)),
                    ]
                }
                // Dotted and textured patterns: their average colour.
                None => {
                    let k = pattern_cover(&pf.preset);
                    let mix = |a: u8, b: u8| (a as f64 * k + b as f64 * (1.0 - k)).round() as u8;
                    solid(Rgba { r: mix(fg.r, bg.r), g: mix(fg.g, bg.g), b: mix(fg.b, bg.b), a: 255 })
                }
            }
        }
        Some(Fill::Picture(pf)) => {
            match o.picture(pf.media) {
                Some(href) => {
                    let name = o.named("Bitmap_", format!("bmp:{href}"), |n| {
                    format!("<draw:fill-image draw:name=\"{n}\" xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>", esc_attr(&href))
                });
                    let repeat = if matches!(pf.mode, deckcraft_model::style::PictureMode::Tile { .. }) { "repeat" } else { "stretch" };
                    vec![("draw:fill", "bitmap".into()), ("draw:fill-image-name", name), ("style:repeat", repeat.into())]
                }
                None => vec![("draw:fill", "none".into())],
            }
        }
        _ => vec![("draw:fill", "none".into())],
    }
}

/// A line pattern as an ODF hatch: (style, rotation in degrees, line distance in points).
fn hatch(preset: &str) -> Option<(&'static str, i32, f64)> {
    Some(match preset {
        "horz" => ("single", 0, 6.0),
        "ltHorz" | "narHorz" => ("single", 0, 3.0),
        "dkHorz" | "wdHorz" => ("single", 0, 4.0),
        "dashHorz" => ("single", 0, 6.0),
        "vert" => ("single", 90, 6.0),
        "ltVert" | "narVert" => ("single", 90, 3.0),
        "dkVert" | "wdVert" | "dashVert" => ("single", 90, 4.0),
        "upDiag" | "wdUpDiag" | "dashUpDiag" => ("single", 45, 5.0),
        "ltUpDiag" | "dkUpDiag" => ("single", 45, 3.0),
        "dnDiag" | "wdDnDiag" | "dashDnDiag" => ("single", 135, 5.0),
        "ltDnDiag" | "dkDnDiag" => ("single", 135, 3.0),
        "cross" | "lgGrid" => ("double", 0, 6.0),
        "smGrid" => ("double", 0, 3.0),
        "diagCross" | "openDmnd" => ("double", 45, 5.0),
        _ => return None,
    })
}

/// How much of a dotted pattern is foreground (`pct20` → 0.2).
fn pattern_cover(preset: &str) -> f64 {
    preset.strip_prefix("pct").and_then(|n| n.parse::<f64>().ok()).map(|v| v / 100.0).unwrap_or(0.5).clamp(0.0, 1.0)
}

/// A DrawingML dash as ODF `(dots1, dots1-length, dots2, dots2-length, distance)`, lengths as
/// multiples of the line width.
fn dash_parts(d: &Dash) -> Option<(u32, f64, u32, f64, f64)> {
    Some(match d {
        Dash::Preset { name } => match name.as_str() {
            "solid" => return None,
            "sysDot" => (1, 1.0, 0, 0.0, 1.0),
            "dot" => (1, 1.0, 0, 0.0, 3.0),
            "sysDash" => (1, 3.0, 0, 0.0, 1.0),
            "dash" => (1, 4.0, 0, 0.0, 3.0),
            "lgDash" => (1, 8.0, 0, 0.0, 3.0),
            "sysDashDot" => (1, 3.0, 1, 1.0, 1.0),
            "dashDot" => (1, 4.0, 1, 1.0, 3.0),
            "lgDashDot" => (1, 8.0, 1, 1.0, 3.0),
            "sysDashDotDot" => (1, 3.0, 2, 1.0, 1.0),
            "lgDashDotDot" => (1, 8.0, 2, 1.0, 3.0),
            _ => (1, 4.0, 0, 0.0, 3.0),
        },
        Dash::Custom { pattern } => {
            let (d, sp) = pattern.first().copied()?;
            (1, d.max(0.01), 0, 0.0, sp.max(0.01))
        }
    })
}

fn line_props(o: &mut Out, ctx: &Ctx, shape: &Shape) -> Vec<(&'static str, String)> {
    let (l, ph) = resolve::line(ctx, shape);
    let color = match &l.fill {
        Some(Fill::Solid { color }) => ctx.color(color, ph),
        Some(Fill::Gradient(g)) if !g.stops.is_empty() => ctx.color(&g.stops[0].color, ph),
        _ => return vec![("draw:stroke", "none".into())],
    };
    let mut v = vec![("svg:stroke-color", hex(color)), ("svg:stroke-width", cm(l.width.unwrap_or(0.75)))];
    if color.a < 255 {
        v.push(("svg:stroke-opacity", format!("{:.0}%", color.a as f64 / 2.55)));
    }
    match l.dash.as_ref().and_then(dash_parts) {
        Some((d1, l1, d2, l2, dist)) => {
            let pct = |x: f64| format!("{:.0}%", x * 100.0);
            let key = format!("{d1}/{l1}/{d2}/{l2}/{dist}");
            let name = o.named("Dash_", key, |n| {
                let two = if d2 > 0 { format!(" draw:dots2=\"{d2}\" draw:dots2-length=\"{}\"", pct(l2)) } else { String::new() };
                format!("<draw:stroke-dash draw:name=\"{n}\" draw:style=\"rect\" draw:dots1=\"{d1}\" draw:dots1-length=\"{}\"{two} draw:distance=\"{}\"/>", pct(l1), pct(dist))
            });
            v.insert(0, ("draw:stroke-dash", name));
            v.insert(0, ("draw:stroke", "dash".into()));
        }
        None => v.insert(0, ("draw:stroke", "solid".into())),
    }
    v
}

fn graphic_style(o: &mut Out, ctx: &Ctx, shape: &Shape, with_text: bool) -> String {
    let (f, ph) = resolve::fill(ctx, shape);
    let mut a = fill_props(o, ctx, f.as_ref(), ph);
    a.extend(line_props(o, ctx, shape));
    if with_text {
        let b = resolve::body(ctx, shape);
        let va = match b.anchor {
            Some(Anchor::Middle) => "middle",
            Some(Anchor::Bottom) => "bottom",
            Some(Anchor::Justified | Anchor::Distributed) => "justify",
            _ => "top",
        };
        a.push(("draw:textarea-vertical-align", va.into()));
        if b.anchor_ctr == Some(true) {
            a.push(("draw:textarea-horizontal-align", "center".into()));
        }
        use deckcraft_model::text::AutoFit;
        a.push(("draw:auto-grow-height", if b.autofit == Some(AutoFit::Shape) { "true" } else { "false" }.into()));
        a.push(("draw:auto-grow-width", "false".into()));
        if matches!(b.autofit, Some(AutoFit::Shrink { .. })) {
            a.push(("style:shrink-to-fit", "true".into()));
        }
        a.push(("fo:wrap-option", if b.wrap == Some(false) { "no-wrap" } else { "wrap" }.into()));
        a.push(("fo:padding-left", cm(b.inset_l.unwrap_or(7.2))));
        a.push(("fo:padding-right", cm(b.inset_r.unwrap_or(7.2))));
        a.push(("fo:padding-top", cm(b.inset_t.unwrap_or(3.6))));
        a.push(("fo:padding-bottom", cm(b.inset_b.unwrap_or(3.6))));
    }
    o.styles.get("gr", "graphic", format!("<style:graphic-properties{}/>", attrs(&a)))
}

fn spacing(s: &Option<Spacing>) -> Option<String> {
    match s {
        Some(Spacing::Pts(p)) => Some(cm(*p)),
        _ => None,
    }
}

fn num_format(scheme: &str) -> (&'static str, &'static str, &'static str) {
    let fmt = if scheme.starts_with("roman") {
        if scheme.starts_with("romanUc") { "I" } else { "i" }
    } else if scheme.starts_with("alphaUc") {
        "A"
    } else if scheme.starts_with("alphaLc") {
        "a"
    } else {
        "1"
    };
    let (pre, suf) = if scheme.ends_with("ParenBoth") {
        ("(", ")")
    } else if scheme.ends_with("ParenR") {
        ("", ")")
    } else if scheme.ends_with("Plain") {
        ("", "")
    } else {
        ("", ".")
    };
    (fmt, pre, suf)
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    craft_xml::push_esc(&mut o, s);
    o
}

/// Text with tabs, line breaks and runs of spaces as ODF elements.
fn push_text(w: &mut String, t: &str) {
    let mut spaces = 0usize;
    let flush = |w: &mut String, n: &mut usize| {
        if *n > 0 {
            w.push(' ');
            if *n > 1 {
                let _ = write!(w, "<text:s text:c=\"{}\"/>", *n - 1);
            }
            *n = 0;
        }
    };
    let mut buf = String::new();
    for c in t.chars() {
        if c == ' ' {
            if !buf.is_empty() {
                w.push_str(&esc(&buf));
                buf.clear();
            }
            spaces += 1;
            continue;
        }
        flush(w, &mut spaces);
        match c {
            '\t' | '\u{b}' | '\n' => {
                w.push_str(&esc(&buf));
                buf.clear();
                w.push_str(if c == '\t' { "<text:tab/>" } else { "<text:line-break/>" });
            }
            c if c.is_control() => {}
            c => buf.push(c),
        }
    }
    w.push_str(&esc(&buf));
    flush(w, &mut spaces);
}

fn paragraph(o: &mut Out, ctx: &Ctx, shape: &Shape, p: &Paragraph, index: usize, w: &mut String) {
    let pp = resolve::para(ctx, shape, p);
    let mut pa: Vec<(&str, String)> = vec![];
    pa.push((
        "fo:text-align",
        match pp.align {
            Some(Align::Center) => "center",
            Some(Align::Right) => "end",
            Some(Align::Left) | None => "start",
            Some(_) => "justify",
        }
        .into(),
    ));
    if let Some(v) = spacing(&pp.space_before) {
        pa.push(("fo:margin-top", v));
    }
    if let Some(v) = spacing(&pp.space_after) {
        pa.push(("fo:margin-bottom", v));
    }
    match pp.line_spacing {
        Some(Spacing::Pct(v)) => pa.push(("fo:line-height", format!("{:.0}%", v * 100.0))),
        Some(Spacing::Pts(v)) => pa.push(("style:line-height-at-least", cm(v))),
        None => {}
    }
    let bulleted = matches!(pp.bullet, Some(Bullet::Char { .. } | Bullet::AutoNum { .. }));
    if !bulleted {
        pa.push(("fo:margin-left", cm(pp.margin_left.unwrap_or(0.0))));
        pa.push(("fo:text-indent", cm(pp.indent.unwrap_or(0.0))));
    }
    let first = p.runs.iter().find(|r| matches!(r.kind, RunKind::Text)).map(|r| r.props.clone()).unwrap_or_else(|| p.end_props.clone());
    // The paragraph's own size (bullets scale with it; empty paragraphs keep their height).
    let psize = resolve::run(ctx, shape, p, &first).size.map(|v| format!("<style:text-properties fo:font-size=\"{v}pt\"/>")).unwrap_or_default();
    let pstyle = o.styles.get("P", "paragraph", format!("<style:paragraph-properties{}/>{psize}", attrs(&pa)));
    let lvl = p.level.min(8) as usize;
    if bulleted {
        let r0 = resolve::run(ctx, shape, p, &first);
        let level = lvl + 1;
        let margin = pp.margin_left.unwrap_or(0.0);
        let indent = pp.indent.unwrap_or(0.0);
        // Impress lays bullets out in the older "position" mode: the label starts at
        // space-before and the text after min-label-width.
        let align = format!(
            "<style:list-level-properties text:space-before=\"{}\" text:min-label-width=\"{}\"/>",
            cm((margin + indent).max(0.0)),
            cm((-indent).max(0.0))
        );
        let color = pp.bullet_color.as_ref().map(|c| ctx.color(c, None)).unwrap_or_else(|| resolve::text_color(ctx, &r0));
        let rel = format!("{:.0}%", pp.bullet_size.unwrap_or(1.0) * 100.0);
        let props = match &pp.bullet {
            Some(Bullet::Char { char }) => format!(
                "<text:list-level-style-bullet text:level=\"{level}\" text:bullet-char=\"{}\" text:bullet-relative-size=\"{rel}\">{align}<style:text-properties fo:color=\"{}\"{}/></text:list-level-style-bullet>",
                esc_attr(char.chars().next().map(String::from).as_deref().unwrap_or("•")),
                hex(color),
                pp.bullet_font.as_ref().map(|f| format!(" fo:font-family=\"{}\"", esc_attr(f))).unwrap_or_default()
            ),
            Some(Bullet::AutoNum { scheme, start_at }) => {
                let (fmt, pre, suf) = num_format(scheme);
                format!(
                    "<text:list-level-style-number text:level=\"{level}\" style:num-format=\"{fmt}\" style:num-prefix=\"{pre}\" style:num-suffix=\"{suf}\" text:start-value=\"{start_at}\">{align}<style:text-properties fo:color=\"{}\" fo:font-size=\"{rel}\"/></text:list-level-style-number>",
                    hex(color)
                )
            }
            _ => String::new(),
        };
        let lstyle = o.styles.get("L", "list", props);
        for i in 0..=lvl {
            if i == 0 {
                let _ = write!(w, "<text:list text:style-name=\"{lstyle}\" text:continue-numbering=\"true\">");
            } else {
                w.push_str("<text:list>");
            }
            w.push_str("<text:list-item>");
        }
    }
    let _ = write!(w, "<text:p text:style-name=\"{pstyle}\"");
    if o.para_targets.contains(&(shape.id, index)) {
        let _ = write!(w, " xml:id=\"{0}\" text:id=\"{0}\"", para_id(shape.id, index));
    }
    w.push('>');
    for r in &p.runs {
        if matches!(r.kind, RunKind::Break) {
            w.push_str("<text:line-break/>");
            continue;
        }
        let rp = resolve::run(ctx, shape, p, &r.props);
        let mut ta: Vec<(&str, String)> = vec![("fo:font-family", resolve::font_family(ctx, &rp))];
        if let Some(sz) = rp.size {
            ta.push(("fo:font-size", format!("{sz}pt")));
        }
        ta.push(("fo:font-weight", if rp.bold == Some(true) { "bold" } else { "normal" }.into()));
        ta.push(("fo:font-style", if rp.italic == Some(true) { "italic" } else { "normal" }.into()));
        let c = resolve::text_color(ctx, &rp);
        ta.push(("fo:color", hex(c)));
        if let Some(u) = rp.underline.as_deref().filter(|u| *u != "none") {
            ta.push(("style:text-underline-style", "solid".into()));
            ta.push(("style:text-underline-width", "auto".into()));
            ta.push(("style:text-underline-color", "font-color".into()));
            if u == "dbl" {
                ta.push(("style:text-underline-type", "double".into()));
            }
        }
        match rp.strike {
            Some(Strike::Single) => ta.push(("style:text-line-through-style", "solid".into())),
            Some(Strike::Double) => {
                ta.push(("style:text-line-through-style", "solid".into()));
                ta.push(("style:text-line-through-type", "double".into()));
            }
            _ => {}
        }
        if let Some(b) = rp.baseline.filter(|b| b.abs() > 1e-6) {
            ta.push(("style:text-position", format!("{:.0}% 58%", b * 100.0)));
        }
        match rp.caps {
            Some(Caps::All) => ta.push(("fo:text-transform", "uppercase".into())),
            Some(Caps::Small) => ta.push(("fo:font-variant", "small-caps".into())),
            _ => {}
        }
        if let Some(sp) = rp.spacing.filter(|s| s.abs() > 1e-6) {
            ta.push(("fo:letter-spacing", cm(sp)));
        }
        let tstyle = o.styles.get("T", "text", format!("<style:text-properties{}/>", attrs(&ta)));
        let _ = write!(w, "<text:span text:style-name=\"{tstyle}\">");
        let link = text_link(o, &rp);
        if let Some(u) = &link {
            let _ = write!(w, "<text:a xlink:type=\"simple\" xlink:href=\"{}\">", esc_attr(u));
        }
        match &r.kind {
            RunKind::Field { field } if field == "slidenum" => {
                w.push_str("<text:page-number>");
                push_text(w, &r.text);
                w.push_str("</text:page-number>");
            }
            _ => push_text(w, &r.text),
        }
        if link.is_some() {
            w.push_str("</text:a>");
        }
        w.push_str("</text:span>");
    }
    w.push_str("</text:p>");
    if bulleted {
        for _ in 0..=lvl {
            w.push_str("</text:list-item></text:list>");
        }
    }
}

/// A run's `text:a` target: a web link or `#page` jump; other actions are named as lost.
fn text_link(o: &mut Out, rp: &deckcraft_model::text::RunProps) -> Option<String> {
    use deckcraft_model::text::Action;
    if rp.hover.is_some() {
        o.lose("mouse-over actions on text");
    }
    match rp.link.as_ref().map(|l| &l.action)? {
        Action::Url { url } if !url.is_empty() => Some(url.clone()),
        Action::Slide { slide } => o.page_names.iter().find(|n| n.0 == *slide).map(|n| format!("#{}", n.1)),
        _ => {
            o.lose("text links that are not web links or slide jumps");
            None
        }
    }
}

fn text_body(o: &mut Out, ctx: &Ctx, shape: &Shape, t: &TextBody, w: &mut String) {
    for (i, p) in t.paragraphs.iter().enumerate() {
        paragraph(o, ctx, shape, p, i, w);
    }
}

/// The `presentation:class` of a rectangular title, subtitle or body placeholder.
fn placeholder_class(sh: &Shape) -> Option<&'static str> {
    use deckcraft_model::PhType;
    if sh.geom.preset_name() != Some("rect") {
        return None;
    }
    Some(match sh.ph.as_ref()?.kind {
        PhType::Title | PhType::CtrTitle => "title",
        PhType::SubTitle => "subtitle",
        PhType::Body | PhType::Obj => "outline",
        _ => return None,
    })
}

fn shape(o: &mut Out, ctx: &Ctx, sh: &Shape, xf: Xfrm, w: &mut String) {
    if resolve::effects(ctx, sh).0.is_some_and(|e| !e.is_empty()) {
        o.lose("shadows, glows and other shape effects");
    }
    let ev = events(o, sh);
    o.written.push(sh.id);
    let mut name = if sh.name.is_empty() { String::new() } else { format!(" draw:name=\"{}\"", esc_attr(&sh.name)) };
    if o.animated.contains(&sh.id) {
        let _ = write!(name, " draw:id=\"shape{0}\" xml:id=\"shape{0}\"", sh.id.0);
    }
    if sh.hidden {
        name.push_str(" draw:display=\"none\"");
    }
    // Title and description, with the event listeners before (frames) or after (shapes) them.
    let title_only = |w: &mut String| {
        if !sh.title.is_empty() {
            let _ = write!(w, "<svg:title>{}</svg:title>", esc(&sh.title));
        }
        if !sh.descr.is_empty() {
            let _ = write!(w, "<svg:desc>{}</svg:desc>", esc(&sh.descr));
        }
    };
    let title = |w: &mut String| {
        w.push_str(&ev);
        title_only(w);
    };
    let head = |w: &mut String| {
        title_only(w);
        w.push_str(&ev);
    };
    match &sh.kind {
        ShapeKind::Shape if placeholder_class(sh).is_some() => {
            // A title, subtitle or body placeholder: a presentation frame, so it stays one.
            let class = placeholder_class(sh).unwrap_or("outline");
            let st = graphic_style(o, ctx, sh, true);
            let _ = write!(w, "<draw:frame presentation:class=\"{class}\" draw:style-name=\"{st}\"{name}{}>", attrs(&place(&xf)));
            w.push_str("<draw:text-box>");
            match &sh.text {
                Some(t) => text_body(o, ctx, sh, t, w),
                None => w.push_str("<text:p/>"),
            }
            w.push_str("</draw:text-box>");
            title(w);
            w.push_str("</draw:frame>");
        }
        ShapeKind::Shape => {
            let st = graphic_style(o, ctx, sh, true);
            let _ = write!(w, "<draw:custom-shape draw:style-name=\"{st}\"{name}{}>", attrs(&place_mirrored(&xf)));
            head(w);
            if let Some(t) = &sh.text {
                text_body(o, ctx, sh, t, w);
            }
            w.push_str(&geometry(&sh.geom, &xf));
            w.push_str("</draw:custom-shape>");
        }
        ShapeKind::Picture { fill } => {
            let Some(href) = o.picture(fill.media) else {
                o.skipped += 1;
                o.written.retain(|x| *x != sh.id);
                return;
            };
            let mut a = vec![("draw:fill", "none".to_string())];
            a.extend(line_props(o, ctx, sh));
            if let Some(clip) = clip(o.pres, fill) {
                a.push(("fo:clip", clip));
            }
            // LibreOffice mirrors pictures sideways only: upside down is that and half a turn.
            let mut xf = xf;
            if xf.flip_v {
                xf = Xfrm { flip_h: !xf.flip_h, flip_v: false, rot: (xf.rot + 180.0).rem_euclid(360.0), ..xf };
            }
            if xf.flip_h {
                a.push(("style:mirror", "horizontal".into()));
            }
            let st = o.styles.get("gr", "graphic", format!("<style:graphic-properties{}/>", attrs(&a)));
            let _ = write!(w, "<draw:frame draw:style-name=\"{st}\"{name}{}>", attrs(&place(&xf)));
            let _ = write!(
                w,
                "<draw:image xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"><text:p/></draw:image>",
                esc_attr(&href)
            );
            title(w);
            w.push_str("</draw:frame>");
        }
        ShapeKind::Connector { .. } => {
            let st = graphic_style(o, ctx, sh, false);
            // The ends of the box's diagonal, flipped and turned with it.
            let m = xf.affine();
            let (p1, p2) = (m * deckcraft_geom::Point::ZERO, m * deckcraft_geom::Point::new(xf.w, xf.h));
            let _ = write!(
                w,
                "<draw:line draw:style-name=\"{st}\"{name} svg:x1=\"{}\" svg:y1=\"{}\" svg:x2=\"{}\" svg:y2=\"{}\">",
                cm(p1.x),
                cm(p1.y),
                cm(p2.x),
                cm(p2.y)
            );
            head(w);
            w.push_str("<text:p/></draw:line>");
        }
        ShapeKind::Group { children, child } => {
            if o.depth >= MAX_GROUP_DEPTH {
                o.lose("groups nested too deep");
                o.written.retain(|x| *x != sh.id);
                return;
            }
            let _ = write!(w, "<draw:g{name}>");
            head(w);
            o.depth += 1;
            for c in children {
                let cx = c.xfrm.unwrap_or_else(|| resolve::xfrm(ctx, c));
                if slants(&xf, child, &cx) {
                    o.lose("the slant of turned shapes in stretched groups");
                }
                shape(o, ctx, c, child_box(&xf, child, &cx), w);
            }
            o.depth -= 1;
            w.push_str("</draw:g>");
        }
        ShapeKind::Table(t) => {
            table(o, ctx, sh, t, xf, &name, w);
            title(w);
            w.push_str("</draw:frame>");
        }
        ShapeKind::Media(m) => {
            let Some(href) = o.picture(m.media) else {
                o.skipped += 1;
                o.written.retain(|x| *x != sh.id);
                return;
            };
            let mime = o.pres.media(m.media).map(|x| x.content_type.clone()).unwrap_or_default();
            let _ = write!(w, "<draw:frame{name}{}>", attrs(&place(&xf)));
            let _ = write!(
                w,
                "<draw:plugin xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\" draw:mime-type=\"{}\"><draw:param draw:name=\"Loop\" draw:value=\"{}\"/><draw:param draw:name=\"Mute\" draw:value=\"{}\"/><draw:param draw:name=\"VolumeDB\" draw:value=\"{}\"/></draw:plugin>",
                esc_attr(&href),
                esc_attr(&mime),
                m.loop_play,
                m.volume <= 0.0,
                if m.volume > 0.0 { (20.0 * m.volume.log10()).round() as i64 } else { 0 }
            );
            title(w);
            w.push_str("</draw:frame>");
        }
        ShapeKind::Ink { strokes } => {
            let _ = write!(w, "<draw:g{name}>");
            head(w);
            for st in strokes.iter().filter(|s| s.points.len() >= 2) {
                let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for &(x, y, _) in &st.points {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
                let (bw, bh) = ((x1 - x0).max(0.01), (y1 - y0).max(0.01));
                let pts: Vec<String> =
                    st.points.iter().map(|&(x, y, _)| format!("{},{}", ((x - x0) * 100.0).round(), ((y - y0) * 100.0).round())).collect();
                let mut a = vec![
                    ("draw:fill", "none".to_string()),
                    ("draw:stroke", "solid".into()),
                    ("svg:stroke-color", hex(st.color)),
                    ("svg:stroke-width", cm(st.width)),
                    ("svg:stroke-linecap", "round".into()),
                    ("draw:stroke-linejoin", "round".into()),
                ];
                if st.highlighter || st.color.a < 255 {
                    let op = if st.highlighter { 50.0 } else { st.color.a as f64 / 2.55 };
                    a.push(("svg:stroke-opacity", format!("{op:.0}%")));
                }
                let gs = o.styles.get("gr", "graphic", format!("<style:graphic-properties{}/>", attrs(&a)));
                let _ = write!(
                    w,
                    "<draw:polyline draw:style-name=\"{gs}\" svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\" svg:viewBox=\"0 0 {} {}\" draw:points=\"{}\"><text:p/></draw:polyline>",
                    cm(x0),
                    cm(y0),
                    cm(bw),
                    cm(bh),
                    (bw * 100.0).round().max(1.0),
                    (bh * 100.0).round().max(1.0),
                    pts.join(" ")
                );
            }
            w.push_str("</draw:g>");
        }
        ShapeKind::Chart(c) if crate::odp_chart::writable(c) => {
            let colors = |i: usize| chart_color(ctx, c, i);
            let color_of = |r: &deckcraft_model::style::ColorRef| ctx.color(r, None);
            let Some(xml) = crate::odp_chart::write(c, &colors, &color_of, xf.w, xf.h) else { return };
            let dir = format!("Object {}", o.objects.len() + 1);
            o.objects.push((dir.clone(), xml));
            let _ = write!(w, "<draw:frame{name}{}>", attrs(&place(&xf)));
            let _ = write!(w, "<draw:object xlink:href=\"./{dir}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>");
            // A picture of it for readers without charts.
            if let (Some(f), Some(sl)) = (o.picture_hook, o.slide)
                && let Some(png) = f(o.pres, sl, sh)
            {
                let href = format!("ObjectReplacements/{dir}");
                o.generated.push((href.clone(), png));
                let _ = write!(w, "<draw:image xlink:href=\"./{href}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>");
            }
            title(w);
            w.push_str("</draw:frame>");
        }
        ShapeKind::Chart(_) | ShapeKind::Opaque { .. } | ShapeKind::Model3d { .. } => {
            o.lose("chart types this format has no form for, 3D models and embedded objects (saved as pictures)");
            let png = match (o.picture_hook, o.slide) {
                (Some(f), Some(sl)) => f(o.pres, sl, sh),
                _ => None,
            };
            let href = match png {
                Some(png) => {
                    let href = format!("Pictures/object{}-{}.png", sh.id.0, o.generated.len() + 1);
                    o.generated.push((href.clone(), png));
                    Some(href)
                }
                // The stored preview keeps its own type (EMF, JPEG...).
                None => match &sh.kind {
                    ShapeKind::Opaque { preview: Some(id), .. } | ShapeKind::Model3d { poster: Some(id), .. } => o.picture(*id),
                    _ => None,
                },
            };
            let Some(href) = href else {
                o.skipped += 1;
                o.written.retain(|x| *x != sh.id);
                return;
            };
            let _ = write!(w, "<draw:frame{name}{}>", attrs(&place(&xf)));
            let _ = write!(
                w,
                "<draw:image xlink:href=\"{href}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"><text:p/></draw:image>"
            );
            title(w);
            w.push_str("</draw:frame>");
        }
    }
}

/// Series (or pie slice) `i`'s colour: the theme's accents, then darker and lighter rounds, as
/// the renderer paints charts.
fn chart_color(ctx: &Ctx, c: &deckcraft_model::chart::Chart, i: usize) -> Rgba {
    use deckcraft_color::{ColorTransform, SchemeSlot};
    const SLOTS: [SchemeSlot; 6] =
        [SchemeSlot::Accent1, SchemeSlot::Accent2, SchemeSlot::Accent3, SchemeSlot::Accent4, SchemeSlot::Accent5, SchemeSlot::Accent6];
    let mono = c.palette.starts_with("monochrome");
    let slot = if mono { SchemeSlot::Accent1 } else { SLOTS[i % 6] };
    let base = ctx.color(&deckcraft_model::style::ColorRef::scheme(slot), None);
    match if mono { i } else { i / 6 } {
        0 => base,
        1 => deckcraft_color::apply(base, &[ColorTransform::Shade(60000)]),
        2 => deckcraft_color::apply(base, &[ColorTransform::Tint(60000)]),
        n => deckcraft_color::apply(base, &[ColorTransform::LumMod(100000 - (n as i32 % 5) * 12000)]),
    }
}

/// `fo:clip` for a cropped picture: insets measured on the picture's own size.
fn clip(p: &Presentation, f: &deckcraft_model::style::PictureFill) -> Option<String> {
    if f.crop.iter().all(|c| *c <= 1e-6) {
        return None;
    }
    let (w, h) = pixel_size(&p.media(f.media)?.data)?;
    let (w, h) = (w as f64 * 0.75, h as f64 * 0.75);
    let [l, t, r, b] = f.crop.map(|c| c.max(0.0));
    Some(format!("rect({}, {}, {}, {})", cm(t * h), cm(r * w), cm(b * h), cm(l * w)))
}

/// A PNG, JPEG or GIF's size in pixels, from its header.
fn pixel_size(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |i: usize| b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    let be16 = |i: usize| b.get(i..i + 2).map(|x| u16::from_be_bytes([x[0], x[1]]) as u32);
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some((be32(16)?, be32(20)?)).filter(|s| s.0 > 0 && s.1 > 0);
    }
    if b.starts_with(b"GIF8") {
        let le16 = |i: usize| b.get(i..i + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as u32);
        return Some((le16(6)?, le16(8)?)).filter(|s| s.0 > 0 && s.1 > 0);
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
                return Some((be16(i + 7)?, be16(i + 5)?)).filter(|s| s.0 > 0 && s.1 > 0);
            }
            i += 2 + be16(i + 2)? as usize;
        }
    }
    None
}

fn border(side: Option<(Rgba, f64)>) -> String {
    match side {
        Some((c, w)) if c.a > 0 && w > 0.0 => format!("{} solid {}", cm(w), hex(c)),
        _ => "none".into(),
    }
}

/// A table frame's table; the caller closes the frame.
fn table(o: &mut Out, ctx: &Ctx, sh: &Shape, t: &Table, xf: Xfrm, name: &str, w: &mut String) {
    let _ = write!(w, "<draw:frame{name}{}><table:table>", attrs(&place(&xf)));
    for cw in &t.cols {
        let st = o.styles.get("co", "table-column", format!("<style:table-column-properties style:column-width=\"{}\"/>", cm(*cw)));
        let _ = write!(w, "<table:table-column table:style-name=\"{st}\"/>");
    }
    let slide = ctx.pres.slides.iter().find(|s| s.shapes.iter().any(|x| x.id == sh.id) || deckcraft_model::find_shape(&s.shapes, sh.id).is_some());
    for (r, row) in t.rows.iter().enumerate() {
        let rs = o.styles.get("ro", "table-row", format!("<style:table-row-properties style:row-height=\"{}\"/>", cm(row.height)));
        let _ = write!(w, "<table:table-row table:style-name=\"{rs}\">");
        for (c, cell) in row.cells.iter().enumerate() {
            if cell.h_merge || cell.v_merge {
                w.push_str("<table:covered-table-cell/>");
                continue;
            }
            let look = match (o.cell_look, slide) {
                (Some(f), Some(sl)) => f(ctx.pres, sl, t, r, c).unwrap_or_default(),
                _ => CellLook::default(),
            };
            let mut ga = match &cell.fill {
                Some(f) => fill_props(o, ctx, Some(f), None),
                None => match look.fill {
                    Some(c) if c.a > 0 => vec![("draw:fill", "solid".to_string()), ("draw:fill-color", hex(c))],
                    _ => vec![("draw:fill", "none".to_string())],
                },
            };
            let [ml, mr, mt, mb] = cell.margins.unwrap_or([7.2, 7.2, 3.6, 3.6]);
            ga.push(("fo:padding-left", cm(ml)));
            ga.push(("fo:padding-right", cm(mr)));
            ga.push(("fo:padding-top", cm(mt)));
            ga.push(("fo:padding-bottom", cm(mb)));
            let va = match cell.anchor {
                Some(Anchor::Middle) => "middle",
                Some(Anchor::Bottom) => "bottom",
                _ => "top",
            };
            ga.push(("draw:textarea-vertical-align", va.into()));
            let mut sides = look.borders;
            for (k, b) in cell.borders.iter().enumerate() {
                if let Some(l) = b {
                    sides[k] = match &l.fill {
                        Some(Fill::Solid { color }) => Some((ctx.color(color, None), l.width.unwrap_or(0.75))),
                        _ => None,
                    };
                }
            }
            let pa = [
                ("fo:border-left", border(sides[0])),
                ("fo:border-right", border(sides[1])),
                ("fo:border-top", border(sides[2])),
                ("fo:border-bottom", border(sides[3])),
            ];
            let cs =
                o.styles.get("ce", "table-cell", format!("<style:graphic-properties{}/><style:paragraph-properties{}/>", attrs(&ga), attrs(&pa)));
            let span = if cell.grid_span > 1 || cell.row_span > 1 {
                format!(" table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{}\"", cell.grid_span.max(1), cell.row_span.max(1))
            } else {
                String::new()
            };
            let _ = write!(w, "<table:table-cell table:style-name=\"{cs}\"{span}>");
            // The table style's text colour and boldness apply where the runs don't say.
            let mut body = cell.text.clone();
            for para in &mut body.paragraphs {
                for run in &mut para.runs {
                    if run.props.fill.is_none()
                        && let Some(c) = look.text
                    {
                        run.props.fill = Some(Fill::solid(deckcraft_model::style::ColorRef::rgb(c)));
                    }
                    if run.props.bold.is_none() && look.bold {
                        run.props.bold = Some(true);
                    }
                }
            }
            if body.paragraphs.is_empty() {
                w.push_str("<text:p/>");
            }
            text_body(o, ctx, sh, &body, w);
            w.push_str("</table:table-cell>");
        }
        w.push_str("</table:table-row>");
    }
    w.push_str("</table:table>");
}

/// Can this animation be written: a class ODF names, an effect it keeps, no trigger shape.
fn writable(a: &deckcraft_model::anim::Animation) -> bool {
    crate::odp_fx::class_name(a.class).is_some() && crate::odp_fx::effect_supported(&a.effect)
}

/// The `xml:id` of an animated paragraph.
fn para_id(shape: deckcraft_model::ShapeId, index: usize) -> String {
    format!("p{}-{index}", shape.0)
}

/// The slide's writable animations, a by-paragraph build split into one effect per paragraph
/// (the PPTX writer's split: top paragraphs click or follow, deeper ones go with them).
fn expanded(sl: &Slide) -> Vec<deckcraft_model::anim::Animation> {
    use deckcraft_model::anim::{AnimStart, Animation, BuildRole, TextBuild, build_filled, paragraph_build_roles};
    let mut out = Vec::new();
    for a in sl.animations.iter().filter(|a| writable(a)) {
        let text = deckcraft_model::find_shape(&sl.shapes, a.shape).and_then(|s| s.text.as_ref());
        let (Some(text), TextBuild::ByParagraph, None) = (text, a.text_build, a.paragraph) else {
            out.push(a.clone());
            continue;
        };
        let start = out.len();
        for (i, role) in paragraph_build_roles(text).into_iter().enumerate() {
            let first = out.len() == start;
            let s = match role {
                BuildRole::Top if first => a.start,
                BuildRole::Top if a.start == AnimStart::OnClick => AnimStart::OnClick,
                BuildRole::Top => AnimStart::AfterPrevious,
                BuildRole::Member(_) if !first && text.paragraphs.get(i).is_some_and(build_filled) => AnimStart::WithPrevious,
                _ => continue,
            };
            let delay = if first { a.delay_ms } else { 0 };
            out.push(Animation { start: s, delay_ms: delay, paragraph: u32::try_from(i).ok(), text_build: TextBuild::AsOne, ..a.clone() });
        }
        if out.len() == start {
            out.push(a.clone());
        }
    }
    out
}

fn secs(ms: u32) -> String {
    format!("{}.{:03}s", ms / 1000, ms % 1000)
}

/// One effect's SMIL nodes: visibility sets, transition filters, property animations, colour
/// changes and motion, as the engine plays the effect.
fn behaviors(ctx: &Ctx, a: &deckcraft_model::anim::Animation, w: &mut String) {
    use deckcraft_model::anim::AnimClass;
    let t = match a.paragraph {
        Some(i) => para_id(a.shape, i as usize),
        None => format!("shape{}", a.shape.0),
    };
    let dur = secs(a.duration_ms.clamp(1, 3_600_000));
    let vis = |w: &mut String, begin: &str, to: &str| {
        let _ = write!(
            w,
            "<anim:set smil:begin=\"{begin}\" smil:dur=\"0.001s\" smil:fill=\"hold\" smil:targetElement=\"{t}\" smil:attributeName=\"visibility\" smil:to=\"{to}\"/>"
        );
    };
    let filt = |w: &mut String, out: bool| {
        let (ty, sub, rev) = crate::odp_fx::filter(&a.effect, &a.option);
        let _ = write!(w, "<anim:transitionFilter smil:dur=\"{dur}\" smil:targetElement=\"{t}\" smil:type=\"{ty}\" smil:subtype=\"{sub}\"");
        if out {
            w.push_str(" smil:mode=\"out\"");
        }
        if rev {
            w.push_str(" smil:direction=\"reverse\"");
        }
        w.push_str("/>");
    };
    let prop = |w: &mut String, attr: &str, from: &str, to: &str| {
        let _ = write!(
            w,
            "<anim:animate smil:dur=\"{dur}\" smil:fill=\"hold\" smil:targetElement=\"{t}\" smil:attributeName=\"{attr}\" smil:values=\"{from};{to}\" smil:keyTimes=\"0;1\" presentation:additive=\"base\"/>"
        );
    };
    let color = |w: &mut String, attr: &str, to: &str, extra: &str| {
        let _ = write!(
            w,
            "<anim:animateColor smil:dur=\"{dur}\" smil:fill=\"hold\" smil:targetElement=\"{t}\" smil:attributeName=\"{attr}\" {to} anim:color-interpolation=\"{}\" anim:color-interpolation-direction=\"clockwise\"{extra}/>",
            if to.starts_with("smil:by") { "hsl" } else { "rgb" }
        );
    };
    let fly_from = |o: &str| {
        let x = if o.contains('l') {
            "0-width/2"
        } else if o.contains('r') {
            "1+width/2"
        } else {
            "x"
        };
        let y = if o.contains('t') {
            "0-height/2"
        } else if o.contains('b') || o.is_empty() {
            "1+height/2"
        } else {
            "y"
        };
        (x, y)
    };
    match a.class {
        AnimClass::Entrance => {
            vis(w, "0s", "visible");
            match a.effect.as_str() {
                "appear" => {}
                "fly" => {
                    let (x, y) = fly_from(&a.option);
                    prop(w, "x", x, "x");
                    prop(w, "y", y, "y");
                }
                "zoom" | "grow" | "expand" | "spinner" => {
                    prop(w, "width", "0", "width");
                    prop(w, "height", "0", "height");
                    filt(w, false);
                }
                "float" | "rise" => {
                    prop(w, "y", if a.option == "d" { "y-.1" } else { "y+.1" }, "y");
                    filt(w, false);
                }
                _ => filt(w, false),
            }
        }
        AnimClass::Exit => {
            match a.effect.as_str() {
                "disappear" => {}
                "flyOut" => {
                    let (x, y) = fly_from(&a.option);
                    prop(w, "x", "x", x);
                    prop(w, "y", "y", y);
                }
                "floatOut" | "sinkDown" => {
                    prop(w, "y", "y", if a.effect == "sinkDown" || a.option == "d" { "y+.1" } else { "y-.1" });
                    filt(w, true);
                }
                "zoomOut" | "shrinkTurn" | "spinnerOut" | "contract" => {
                    prop(w, "width", "width", "0");
                    prop(w, "height", "height", "0");
                    filt(w, true);
                }
                _ => filt(w, true),
            }
            vis(w, if a.effect == "disappear" { "0s" } else { &dur }, "hidden");
        }
        AnimClass::Emphasis => {
            let rgb = |d: deckcraft_model::ColorRef| format!("smil:to=\"{}\"", hex(ctx.color(&a.color.clone().unwrap_or(d), None)));
            let accent = || deckcraft_model::ColorRef::scheme(deckcraft_model::SchemeSlot::Accent2);
            match a.effect.as_str() {
                "spin" | "teeter" => {
                    let deg = a.amount.filter(|v| v.is_finite()).unwrap_or(if a.effect == "teeter" { 4.0 } else { 360.0 });
                    let deg = if a.option == "counterClockwise" { -deg.abs() } else { deg };
                    let _ = write!(
                        w,
                        "<anim:animateTransform smil:dur=\"{dur}\" smil:fill=\"hold\" smil:targetElement=\"{t}\" smil:attributeName=\"transform\" smil:by=\"{}\" svg:type=\"rotate\"/>",
                        deg.clamp(-36_000.0, 36_000.0)
                    );
                }
                "transparency" => {
                    let _ = write!(
                        w,
                        "<anim:set smil:dur=\"{dur}\" smil:fill=\"hold\" smil:targetElement=\"{t}\" smil:attributeName=\"opacity\" smil:to=\"{:.2}\"/>",
                        (1.0 - a.amount.unwrap_or(0.5)).clamp(0.0, 1.0)
                    );
                }
                "colorPulse" => {
                    let to = rgb(deckcraft_model::ColorRef::rgb(Rgba::rgb(0xC0, 0, 0)));
                    color(w, "color", &to, " smil:autoReverse=\"true\"");
                    color(w, "fill-color", &to, " smil:autoReverse=\"true\"");
                }
                "darken" | "desaturate" => {
                    let by = if a.effect == "darken" { "smil:by=\"hsl(0,0%,-25.098%)\"" } else { "smil:by=\"hsl(0,-70.588%,0%)\"" };
                    for attr in ["color", "fill-color", "stroke-color"] {
                        color(w, attr, by, "");
                    }
                }
                "fillColor" | "objectColor" | "fontColor" | "lineColor" | "complementaryColor" | "lighten" => {
                    let attr = match a.effect.as_str() {
                        "fontColor" => "color",
                        "lineColor" => "stroke-color",
                        _ => "fill-color",
                    };
                    color(w, attr, &rgb(accent()), "");
                }
                _ => {
                    let s =
                        a.amount.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(if a.effect == "growShrink" { 1.5 } else { 1.1 }).clamp(0.01, 100.0);
                    let (sx, sy) = match a.option.as_str() {
                        "horz" => (s, 1.0),
                        "vert" => (1.0, s),
                        _ => (s, s),
                    };
                    let _ = write!(
                        w,
                        "<anim:animateTransform smil:dur=\"{dur}\" smil:fill=\"hold\" smil:targetElement=\"{t}\" smil:attributeName=\"transform\" smil:by=\"{},{}\" svg:type=\"scale\"/>",
                        sx - 1.0,
                        sy - 1.0
                    );
                }
            }
        }
        AnimClass::Path => {
            let path = a.path.as_deref().filter(|p| !p.trim().is_empty()).unwrap_or(match a.option.as_str() {
                "up" => "M 0 0 L 0 -0.25",
                "right" => "M 0 0 L 0.25 0",
                "left" => "M 0 0 L -0.25 0",
                _ => "M 0 0 L 0 0.25",
            });
            let path: String = path.split_whitespace().filter(|t| *t != "E").collect::<Vec<_>>().join(" ");
            let _ =
                write!(w, "<anim:animateMotion smil:dur=\"{dur}\" smil:fill=\"hold\" smil:targetElement=\"{t}\" svg:path=\"{}\"/>", esc_attr(&path));
        }
        AnimClass::Media => {
            if let Some(cmd) = crate::odp_fx::media_command(&a.effect) {
                let _ = write!(w, "<anim:command smil:begin=\"0s\" smil:targetElement=\"{t}\" anim:command=\"{cmd}\"/>");
            }
        }
    }
}

/// A slide's transition sound: the page style's `presentation:sound`, and the timing root's
/// opening `par` that plays it (looping) or stops a sound still playing.
fn transition_sound(o: &mut Out, sl: &Slide, index: usize) -> (String, String) {
    let Some(t) = &sl.transition else { return (String::new(), String::new()) };
    let begin = format!("page{}.begin", index + 1);
    match t.sound.and_then(|m| o.picture(m)) {
        Some(href) => {
            let href = esc_attr(&href);
            let repeat = if t.sound_loop { " smil:repeatCount=\"indefinite\"" } else { "" };
            (
                format!("<presentation:sound xlink:href=\"{href}\" xlink:type=\"simple\" xlink:show=\"new\" xlink:actuate=\"onRequest\"/>"),
                format!("<anim:par smil:begin=\"{begin}\"><anim:audio xlink:href=\"{href}\"{repeat}/></anim:par>"),
            )
        }
        None if t.stop_sound => (String::new(), format!("<anim:par smil:begin=\"{begin}\"><anim:command anim:command=\"stop-audio\"/></anim:par>")),
        None => (String::new(), String::new()),
    }
}

/// The slide's timing: `intro` (the transition sound), the main sequence, then one interactive
/// sequence per trigger shape.
fn animations(ctx: &Ctx, all: &[deckcraft_model::anim::Animation], written: &[deckcraft_model::ShapeId], intro: &str, w: &mut String) {
    let list: Vec<_> = all.iter().filter(|a| written.contains(&a.shape) && a.trigger.is_none_or(|t| written.contains(&t))).collect();
    if list.is_empty() && intro.is_empty() {
        return;
    }
    w.push_str("<anim:par presentation:node-type=\"timing-root\">");
    w.push_str(intro);
    let main: Vec<_> = list.iter().copied().filter(|a| a.trigger.is_none()).collect();
    if !main.is_empty() {
        w.push_str("<anim:seq presentation:node-type=\"main-sequence\">");
        sequence(ctx, &main, None, w);
        w.push_str("</anim:seq>");
    }
    let mut triggers = Vec::new();
    for t in list.iter().filter_map(|a| a.trigger) {
        if !triggers.contains(&t) {
            triggers.push(t);
        }
    }
    for t in triggers {
        let seq: Vec<_> = list.iter().copied().filter(|a| a.trigger == Some(t)).collect();
        w.push_str(
            "<anim:seq smil:fill=\"hold\" smil:restart=\"whenNotActive\" smil:endsync=\"all\" presentation:node-type=\"interactive-sequence\">",
        );
        sequence(ctx, &seq, Some(t), w);
        w.push_str("</anim:seq>");
    }
    w.push_str("</anim:par>");
}

/// One sequence's effects: a `par` per click (on the trigger shape, if any), then the effects
/// starting with it (with previous) or after it.
fn sequence(ctx: &Ctx, list: &[&deckcraft_model::anim::Animation], trigger: Option<deckcraft_model::ShapeId>, w: &mut String) {
    use deckcraft_model::anim::AnimStart;
    let mut open_click = false;
    let mut open_group = false;
    let mut group_start = 0u32;
    let mut group_end = 0u32;
    for (i, a) in list.iter().enumerate() {
        let new_click = i == 0 || a.start == AnimStart::OnClick;
        if new_click {
            if open_group {
                w.push_str("</anim:par>");
            }
            if open_click {
                w.push_str("</anim:par>");
            }
            let begin = match trigger {
                Some(t) => format!("shape{}.click", t.0),
                None if a.start == AnimStart::OnClick => "indefinite".into(),
                None => "0s".into(),
            };
            let _ = write!(w, "<anim:par smil:begin=\"{begin}\" smil:fill=\"hold\">");
            open_click = true;
            open_group = false;
            group_end = 0;
        }
        if new_click || a.start == AnimStart::AfterPrevious {
            if open_group {
                w.push_str("</anim:par>");
            }
            group_start = if new_click { 0 } else { group_end };
            let _ = write!(w, "<anim:par smil:begin=\"{}\" smil:fill=\"hold\">", secs(group_start));
            open_group = true;
        }
        let dur = a.duration_ms.max(1);
        let reps = if a.repeat == u32::MAX { 1 } else { a.repeat.clamp(1, 1000) } * if a.auto_reverse { 2 } else { 1 };
        group_end = group_end.max(group_start.saturating_add(a.delay_ms).saturating_add(dur.saturating_mul(reps)));
        effect(ctx, a, w);
    }
    if open_group {
        w.push_str("</anim:par>");
    }
    if open_click {
        w.push_str("</anim:par>");
    }
}

/// One effect: a `par`, or an `iterate` over its words or letters.
fn effect(ctx: &Ctx, a: &deckcraft_model::anim::Animation, w: &mut String) {
    use deckcraft_model::anim::{AnimStart, TextBuild};
    let node = match a.start {
        AnimStart::OnClick => "on-click",
        AnimStart::WithPrevious => "with-previous",
        AnimStart::AfterPrevious => "after-previous",
    };
    let iterate = match (a.text_build, a.paragraph) {
        (TextBuild::ByWord, None) => Some("by-word"),
        (TextBuild::ByLetter, None) => Some("by-letter"),
        _ => None,
    };
    let tag = if iterate.is_some() { "anim:iterate" } else { "anim:par" };
    let reps = if a.repeat == u32::MAX { 1 } else { a.repeat.clamp(1, 1000) };
    let class = crate::odp_fx::class_name(a.class).unwrap_or("entrance");
    let (preset, sub) = crate::odp_fx::preset(&a.effect, a.class, &a.option).unwrap_or_default();
    let _ = write!(
        w,
        "<{tag} smil:begin=\"{}\" smil:fill=\"hold\" presentation:node-type=\"{node}\" presentation:preset-class=\"{class}\"",
        secs(a.delay_ms)
    );
    if !preset.is_empty() {
        let _ = write!(w, " presentation:preset-id=\"{preset}\"");
    }
    if let Some(sub) = sub {
        let _ = write!(w, " presentation:preset-sub-type=\"{sub}\"");
    }
    if a.repeat == u32::MAX {
        w.push_str(" smil:repeatCount=\"indefinite\"");
    } else if a.repeat > 1 {
        let _ = write!(w, " smil:repeatCount=\"{reps}\"");
    }
    if a.auto_reverse {
        w.push_str(" smil:autoReverse=\"true\"");
    }
    let mut inner = String::new();
    behaviors(ctx, a, &mut inner);
    if let Some(kind) = iterate {
        // The iterate names the target; its nodes animate each word or letter in turn.
        let target = format!(" smil:targetElement=\"shape{}\"", a.shape.0);
        let _ = write!(w, "{target} anim:iterate-type=\"{kind}\" anim:iterate-interval=\"{}\"", secs((a.duration_ms / 10).max(10)));
        inner = inner.replace(&target, "");
    }
    w.push('>');
    w.push_str(&inner);
    let _ = write!(w, "</{tag}>");
}

/// Unique page names: a slide's own name when no other slide uses it, else `pageN`.
fn page_names(p: &Presentation) -> Vec<(deckcraft_model::SlideId, String)> {
    p.slides
        .iter()
        .enumerate()
        .map(|(i, sl)| {
            let own = sl.name.trim();
            let unique = !own.is_empty() && p.slides.iter().filter(|s| s.name.trim() == own).count() == 1 && !own.starts_with("page");
            (sl.id, if unique { own.to_string() } else { format!("page{}", i + 1) })
        })
        .collect()
}

/// The ODF `presentation:action` and link of a click action; `None` for what ODF has no action for.
fn event_action(o: &Out, a: &deckcraft_model::text::Action) -> Option<(&'static str, Option<String>)> {
    use deckcraft_model::text::Action;
    Some(match a {
        Action::Url { url } => ("show", Some(url.clone())),
        Action::Slide { slide } => ("show", Some(format!("#{}", o.page_names.iter().find(|n| n.0 == *slide)?.1))),
        Action::NextSlide => ("next-page", None),
        Action::PreviousSlide => ("previous-page", None),
        Action::FirstSlide => ("first-page", None),
        Action::LastSlide => ("last-page", None),
        Action::EndShow => ("stop", None),
        Action::LastViewed => ("last-visited-page", None),
        Action::Program { path } => ("execute", Some(path.clone())),
        Action::CustomShow { .. } | Action::PlayMedia => return None,
    })
}

/// A shape's click and mouse-over actions as `office:event-listeners`.
fn events(o: &mut Out, sh: &Shape) -> String {
    let mut w = String::new();
    for (event, link) in [("dom:click", &sh.click), ("dom:mouseover", &sh.hover)] {
        let Some(l) = link else { continue };
        let Some((action, href)) = event_action(o, &l.action) else {
            if !matches!(l.action, deckcraft_model::text::Action::Slide { .. }) {
                o.lose("click actions that run a custom show or play media");
            }
            continue;
        };
        let _ = write!(w, "<presentation:event-listener script:event-name=\"{event}\" presentation:action=\"{action}\"");
        if let Some(h) = href {
            let _ = write!(w, " xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onRequest\"", esc_attr(&h));
        }
        match l.sound.and_then(|m| o.picture(m)) {
            Some(snd) => {
                let _ = write!(
                    w,
                    "><presentation:sound xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"new\" xlink:actuate=\"onRequest\"/></presentation:event-listener>",
                    esc_attr(&snd)
                );
            }
            None => w.push_str("/>"),
        }
    }
    if w.is_empty() { w } else { format!("<office:event-listeners>{w}</office:event-listeners>") }
}

/// `presentation:settings`: looping, timings, the show to run and the custom shows.
fn show_settings(o: &Out) -> String {
    let sh = &o.pres.show;
    let mut a = vec![("presentation:endless", sh.loop_until_esc.to_string()), ("presentation:force-manual", (!sh.use_timings).to_string())];
    if let Some(c) = &sh.custom_show {
        a.push(("presentation:show", c.clone()));
    }
    let mut w = format!("<presentation:settings{}>", attrs(&a));
    for c in &o.pres.custom_shows {
        let pages: Vec<&str> = c.slides.iter().filter_map(|id| o.page_names.iter().find(|n| n.0 == *id)).map(|n| n.1.as_str()).collect();
        let _ = write!(w, "<presentation:show presentation:name=\"{}\" presentation:pages=\"{}\"/>", esc_attr(&c.name), esc_attr(&pages.join(",")));
    }
    w.push_str("</presentation:settings>");
    w
}

/// A style name (an XML NCName) for `name`, other characters written `_hex_` as LibreOffice does.
fn style_name(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        let ok = c.is_ascii_alphanumeric() || c == '_' || (i > 0 && matches!(c, '-' | '.'));
        if ok && !(i == 0 && c.is_ascii_digit()) {
            out.push(c);
        } else {
            let _ = write!(out, "_{:x}_", c as u32);
        }
    }
    if out.is_empty() { "Default".into() } else { out }
}

/// One master page per master and layout pair the slides use: its background, the master's and
/// layout's graphics and title and outline areas. Returns the pages' XML and each slide's page.
fn master_pages(o: &mut Out) -> (String, Vec<Option<String>>) {
    let p = o.pres;
    let mut keys: Vec<(deckcraft_model::MasterId, Option<deckcraft_model::LayoutId>, String, usize)> = Vec::new();
    let mut of = Vec::with_capacity(p.slides.len());
    for (i, sl) in p.slides.iter().enumerate() {
        let Some(ctx) = Ctx::for_slide(p, sl) else {
            of.push(None);
            continue;
        };
        let key = (ctx.master.id, ctx.layout.map(|l| l.id));
        let at = match keys.iter().position(|k| (k.0, k.1) == key) {
            Some(at) => at,
            None => {
                let own = ctx.layout.map(|l| l.name.trim()).filter(|n| !n.is_empty()).unwrap_or(ctx.master.name.trim());
                let own = if own.is_empty() { "Default" } else { own };
                let mut name = own.to_string();
                let mut n = 1;
                while keys.iter().any(|k| style_name(&k.2) == style_name(&name)) {
                    n += 1;
                    name = format!("{own} {n}");
                }
                keys.push((key.0, key.1, name, i));
                keys.len() - 1
            }
        };
        of.push(keys.get(at).map(|k| style_name(&k.2)));
    }
    let content_styles = std::mem::replace(&mut o.styles, Styles { tag: "M", ..Default::default() });
    let mut xml = String::new();
    for (_, _, name, first) in &keys {
        let Some(sl) = p.slides.get(*first) else { continue };
        let Some(ctx) = Ctx::for_slide(p, sl) else { continue };
        o.slide = Some(sl);
        o.written.clear();
        o.animated.clear();
        o.para_targets.clear();
        let (bg, ph) = resolve::background(&ctx, None);
        let mut a = fill_props(o, &ctx, Some(&bg), ph);
        a.push(("presentation:background-visible", "true".into()));
        a.push(("presentation:background-objects-visible", "true".into()));
        let dp = o.styles.get("dp", "drawing-page", format!("<style:drawing-page-properties{}/>", attrs(&a)));
        let _ = write!(
            xml,
            "<style:master-page style:name=\"{}\" style:display-name=\"{}\" style:page-layout-name=\"PM1\" draw:style-name=\"{dp}\">",
            style_name(name),
            esc_attr(name)
        );
        let show_master = ctx.layout.is_none_or(|l| l.show_master_shapes);
        let graphics = show_master.then_some(ctx.master.shapes.as_slice()).into_iter().chain(ctx.layout.map(|l| l.shapes.as_slice()));
        for list in graphics {
            for sh in list.iter().filter(|x| x.ph.is_none()) {
                let xf = sh.xfrm.unwrap_or_default();
                shape(o, &ctx, sh, xf, &mut xml);
            }
        }
        // Where slide titles and text go, from the layout, else the master.
        for class in ["title", "outline"] {
            let is = |sh: &&Shape| {
                let k = sh.ph.as_ref().map(|ph| ph.kind);
                match class {
                    "title" => matches!(k, Some(deckcraft_model::PhType::Title | deckcraft_model::PhType::CtrTitle)),
                    _ => matches!(k, Some(deckcraft_model::PhType::Body | deckcraft_model::PhType::Obj)),
                }
            };
            let found = ctx.layout.and_then(|l| l.shapes.iter().find(is)).or_else(|| ctx.master.shapes.iter().find(is));
            if let Some(sh) = found {
                let xf = resolve::xfrm(&ctx, sh);
                let _ = write!(
                    xml,
                    "<draw:frame presentation:class=\"{class}\" presentation:placeholder=\"true\"{}><draw:text-box/></draw:frame>",
                    attrs(&place(&xf))
                );
            }
        }
        xml.push_str("</style:master-page>");
    }
    let master = std::mem::replace(&mut o.styles, content_styles);
    o.master_styles = master.xml;
    o.slide = None;
    (xml, of)
}

/// How the presentation is packaged: `.odp`, a template (`.otp`) or one flat XML file (`.fodp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OdpKind {
    #[default]
    Presentation,
    Template,
    Flat,
}

fn package(files: Vec<(String, String, Vec<u8>, bool)>, folders: &[String], kind: OdpKind) -> Result<Vec<u8>, PptxError> {
    let mime = if kind == OdpKind::Template { craft_odf::mime::PRESENTATION_TEMPLATE } else { MIMETYPE };
    let mut w = craft_odf::PackageWriter::new(mime);
    for f in folders {
        w.folder(&format!("{f}/"), "application/vnd.oasis.opendocument.chart");
    }
    for (name, mime, data, compress) in &files {
        if *compress {
            w.file(name, mime, data);
        } else {
            w.stored(name, mime, data);
        }
    }
    w.finish().map_err(|e| PptxError::Write(e.to_string()))
}

/// Write `p` as an OpenDocument presentation.
pub fn export_odp(p: &Presentation) -> Result<Vec<u8>, PptxError> {
    export_odp_with(p, Hooks::default())
}

/// Write `p` as an OpenDocument presentation. `hooks.cell_look` gives table cells their table
/// style's look and `hooks.picture` draws charts (the engine passes the renderer's); without
/// them only explicit cell formatting is written and charts are left out.
pub fn export_odp_with(p: &Presentation, hooks: Hooks) -> Result<Vec<u8>, PptxError> {
    export_odp_as(p, hooks, OdpKind::Presentation)
}

/// [`export_odp_with`] packaged as `kind`.
pub fn export_odp_as(p: &Presentation, hooks: Hooks, kind: OdpKind) -> Result<Vec<u8>, PptxError> {
    export_odp_report(p, hooks, kind).map(|r| r.0)
}

/// [`export_odp_as`], with what the file could not keep (one English phrase each).
pub fn export_odp_report(p: &Presentation, hooks: Hooks, kind: OdpKind) -> Result<(Vec<u8>, Vec<String>), PptxError> {
    let mut o = Out {
        pres: p,
        styles: Styles::default(),
        named: String::new(),
        named_seen: HashMap::new(),
        cell_look: hooks.cell_look,
        picture_hook: hooks.picture,
        slide: None,
        animated: vec![],
        para_targets: vec![],
        generated: vec![],
        media: vec![],
        skipped: 0,
        written: vec![],
        depth: 0,
        lost: vec![],
        master_styles: String::new(),
        objects: vec![],
        page_names: page_names(p),
    };
    if p.slides.len() > crate::odp::MAX_PAGES {
        o.lose("slides past the first 5,000 (in the file, but DeckCraft opens no more than that)");
    }
    let (masters, master_of) = master_pages(&mut o);
    let mut body = String::new();
    for (i, sl) in p.slides.iter().enumerate() {
        let Some(ctx) = Ctx::for_slide(p, sl) else { continue };
        o.slide = Some(sl);
        o.written.clear();
        let anims = expanded(sl);
        o.animated = anims.iter().filter(|a| a.paragraph.is_none()).map(|a| a.shape).chain(anims.iter().filter_map(|a| a.trigger)).collect();
        o.para_targets = anims.iter().filter_map(|a| Some((a.shape, a.paragraph? as usize))).collect();
        // A slide without its own background shows its master page's.
        let mut a = match &sl.background {
            Some(_) => {
                let (bg, ph) = resolve::background(&ctx, Some(sl));
                fill_props(&mut o, &ctx, Some(&bg), ph)
            }
            None => vec![],
        };
        lost_on_slide(&mut o, sl);
        if let Some(t) = &sl.transition {
            let smil = match &t.odf {
                Some(f) => Some((f.kind.as_str(), f.subtype.as_str(), f.reverse, f.fade_color.as_deref())),
                None => crate::odp_fx::transition_smil(&t.kind, &t.option),
            };
            if let Some((ty, sub, rev, color)) = smil {
                a.push(("smil:type", ty.into()));
                if !sub.is_empty() {
                    a.push(("smil:subtype", sub.into()));
                }
                if rev {
                    a.push(("smil:direction", "reverse".into()));
                }
                if let Some(c) = color {
                    a.push(("smil:fadeColor", c.into()));
                }
                a.push(("smil:dur", secs(t.duration_ms.min(60_000))));
                a.push((
                    "presentation:transition-speed",
                    if t.duration_ms <= 500 {
                        "fast"
                    } else if t.duration_ms <= 1000 {
                        "medium"
                    } else {
                        "slow"
                    }
                    .into(),
                ));
            }
            if let Some(ms) = t.advance_after_ms {
                a.push(("presentation:transition-type", "automatic".into()));
                a.push(("presentation:duration", format!("PT{}.{:03}S", ms / 1000, ms % 1000)));
            }
        }
        if sl.hidden {
            a.push(("presentation:visibility", "hidden".into()));
        }
        a.push(("presentation:background-visible", "true".into()));
        a.push(("presentation:background-objects-visible", sl.show_master_shapes.to_string()));
        let (sound, intro) = transition_sound(&mut o, sl, i);
        let dp = o.styles.get("dp", "drawing-page", format!("<style:drawing-page-properties{}>{sound}</style:drawing-page-properties>", attrs(&a)));
        let page_name = o.page_names.get(i).map(|n| n.1.clone()).unwrap_or_default();
        let master = master_of.get(i).and_then(|m| m.as_deref()).unwrap_or("Default");
        let page_id = if intro.is_empty() { String::new() } else { format!(" draw:id=\"page{0}\" xml:id=\"page{0}\"", i + 1) };
        let _ = write!(
            body,
            "<draw:page draw:name=\"{}\" draw:style-name=\"{dp}\" draw:master-page-name=\"{}\"{page_id}>",
            esc_attr(&page_name),
            esc_attr(master)
        );
        for sh in &sl.shapes {
            let xf = resolve::xfrm(&ctx, sh);
            shape(&mut o, &ctx, sh, xf, &mut body);
        }
        if sl.notes.paragraphs.iter().any(|q| !q.is_empty()) {
            let ns = p.notes_size;
            let (nw, nh) = if ns.width > 0.0 && ns.height > 0.0 { (ns.width, ns.height) } else { (540.0, 720.0) };
            let _ = write!(
                body,
                "<presentation:notes><draw:page-thumbnail presentation:class=\"page\" draw:page-number=\"{}\" svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\"/>",
                i + 1,
                cm(nw * 0.125),
                cm(nh * 0.075),
                cm(nw * 0.75),
                cm(nh * 0.375)
            );
            let _ = write!(
                body,
                "<draw:frame presentation:class=\"notes\" svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\"><draw:text-box>",
                cm(nw * 0.1),
                cm(nh * 0.48),
                cm(nw * 0.8),
                cm(nh * 0.42)
            );
            for q in &sl.notes.paragraphs {
                body.push_str("<text:p>");
                for r in &q.runs {
                    if matches!(r.kind, RunKind::Break) {
                        body.push_str("<text:line-break/>");
                    } else {
                        push_text(&mut body, &r.text);
                    }
                }
                body.push_str("</text:p>");
            }
            body.push_str("</draw:text-box></draw:frame></presentation:notes>");
        }
        animations(&ctx, &anims, &o.written, &intro, &mut body);
        body.push_str("</draw:page>");
    }

    let mut content = W::new();
    content.open("office:document-content", root("content"));
    content.raw("<office:automatic-styles>");
    content.raw(&o.styles.xml);
    content.raw("</office:automatic-styles><office:body><office:presentation>");
    content.raw(&body);
    content.raw(&show_settings(&o));
    content.raw("</office:presentation></office:body>");
    content.close("office:document-content");

    let size = p.slide_size;
    let mut styles = W::new();
    styles.open("office:document-styles", root("styles"));
    // ODF's order: named styles, then automatic ones (LibreOffice drops the page size otherwise).
    styles.raw("<office:styles>");
    styles.raw(&o.named);
    styles.raw("</office:styles>");
    styles.raw(&format!(
        "<office:automatic-styles>{}<style:page-layout style:name=\"PM1\"><style:page-layout-properties fo:margin-top=\"0cm\" fo:margin-bottom=\"0cm\" fo:margin-left=\"0cm\" fo:margin-right=\"0cm\" fo:page-width=\"{}\" fo:page-height=\"{}\" style:print-orientation=\"{}\"/></style:page-layout></office:automatic-styles>",
        o.master_styles,
        cm(size.width),
        cm(size.height),
        if size.width >= size.height { "landscape" } else { "portrait" }
    ));
    styles.raw("<office:master-styles>");
    styles.raw(if masters.is_empty() { "<style:master-page style:name=\"Default\" style:page-layout-name=\"PM1\"/>" } else { &masters });
    styles.raw("</office:master-styles>");
    styles.close("office:document-styles");

    let mut meta = W::new();
    meta.open("office:document-meta", root("meta"));
    meta.raw("<office:meta><meta:generator>DeckCraft</meta:generator>");
    if !p.props.title.is_empty() {
        meta.raw(&format!("<dc:title>{}</dc:title>", esc(&p.props.title)));
    }
    meta.raw("</office:meta>");
    meta.close("office:document-meta");

    let mut files: Vec<(String, String, Vec<u8>, bool)> = vec![
        ("content.xml".into(), "text/xml".into(), content.finish(), true),
        ("styles.xml".into(), "text/xml".into(), styles.finish(), true),
        ("meta.xml".into(), "text/xml".into(), meta.finish(), true),
    ];
    for (id, name) in &o.media {
        let Some(m) = p.media(*id) else { continue };
        files.push((name.clone(), m.content_type.clone(), m.data.as_ref().clone(), false));
    }
    for (name, data) in &o.generated {
        files.push((name.clone(), "image/png".into(), data.clone(), false));
    }
    let mut folders = Vec::new();
    for (dir, xml) in std::mem::take(&mut o.objects) {
        files.push((format!("{dir}/content.xml"), "text/xml".into(), xml.into_bytes(), true));
        files.push((format!("{dir}/styles.xml"), "text/xml".into(), crate::odp_chart::styles().into_bytes(), true));
        folders.push(dir);
    }
    if o.skipped > 0 {
        o.lose("shapes with missing pictures or media");
    }
    let lost = std::mem::take(&mut o.lost);
    let pkg = package(files, &folders, kind)?;
    if kind == OdpKind::Flat {
        let limits = craft_odf::Limits { max_entries: 1 << 20, max_entry: u64::MAX, max_total: u64::MAX };
        return craft_odf::flat::from_package(&pkg, &limits).map(|b| (b, lost)).map_err(|e| PptxError::Write(e.to_string()));
    }
    Ok((pkg, lost))
}

/// Notes what a slide's transition and animations lose in ODF.
fn lost_on_slide(o: &mut Out, sl: &Slide) {
    use crate::odp_fx;
    if let Some(t) = sl.transition.as_ref().filter(|t| t.odf.is_none()) {
        if !odp_fx::transition_supported(&t.kind) {
            o.lose("slide transitions this format has no form for");
        } else if !t.option.is_empty()
            && !odp_fx::transition_options(&t.kind).is_empty()
            && !odp_fx::transition_options(&t.kind).contains(&t.option.as_str())
        {
            o.lose("some transition directions and variants");
        }
    }
    for a in &sl.animations {
        if !writable(a) {
            o.lose("animation effects this format has no form for");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::io::{Cursor, Read};

    fn transparent_png() -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn read(zip: &[u8], name: &str) -> String {
        let mut z = zip::ZipArchive::new(Cursor::new(zip)).unwrap();
        let mut s = String::new();
        z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    }

    #[test]
    fn rotation_keeps_the_centre() {
        let x = Xfrm { x: 100.0, y: 50.0, w: 200.0, h: 100.0, rot: 90.0, ..Default::default() };
        let t = place(&x).into_iter().find(|a| a.0 == "draw:transform").unwrap().1;
        // 90° clockwise about the centre (200, 100): the origin corner lands at (250, 0).
        assert!(t.starts_with("rotate (-1.570796) translate (8.819cm 0.000cm)"), "{t}");
    }

    #[test]
    fn named_styles_come_before_automatic_ones() {
        // LibreOffice falls back to its default slide size when they don't.
        let styles = read(&export_odp(&deckcraft_model::defaults::new_presentation(None)).unwrap(), "styles.xml");
        let (named, auto) = (styles.find("<office:styles"), styles.find("<office:automatic-styles"));
        assert!(named.is_some() && named < auto, "{styles}");
    }

    #[test]
    fn writes_a_valid_package() {
        let mut p = deckcraft_model::defaults::new_presentation(None);
        let png = transparent_png();
        let media = p.add_media("dot.png", "image/png", png).unwrap();
        let sl = std::sync::Arc::make_mut(&mut p.slides[0]);
        if let Some(t) = sl.shapes.iter_mut().find(|s| s.ph_type().is_some_and(|k| k.is_title())) {
            t.text = Some(TextBody::from_text("Hello & <ODF>"));
        }
        sl.shapes.push(Shape {
            id: deckcraft_model::ShapeId(500),
            xfrm: Some(Xfrm::new(10.0, 10.0, 50.0, 50.0)),
            kind: ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, ..Default::default() } },
            ..Default::default()
        });
        sl.notes = TextBody::from_text("Say  hi");
        let bytes = export_odp(&p).unwrap();
        let mut z = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        {
            let first = z.by_index(0).unwrap();
            assert_eq!(first.name(), "mimetype");
            assert_eq!(first.compression(), zip::CompressionMethod::Stored);
        }
        let content = read(&bytes, "content.xml");
        crate::xml::parse(content.as_bytes()).unwrap();
        crate::xml::parse(read(&bytes, "styles.xml").as_bytes()).unwrap();
        crate::xml::parse(read(&bytes, "META-INF/manifest.xml").as_bytes()).unwrap();
        assert!(content.contains("Hello &amp; &lt;ODF&gt;"), "{content}");
        assert!(content.contains("<draw:image xlink:href=\"Pictures/media"));
        assert!(content.contains("<presentation:notes>") && content.contains("Say <text:s text:c=\"1\"/>hi"));
        assert!(read(&bytes, "META-INF/manifest.xml").contains("image/png"));
        assert!(read(&bytes, "styles.xml").contains("fo:page-width=\"33.867cm\""));
    }

    #[test]
    fn master_graphics_transitions_and_crops() {
        let mut p = deckcraft_model::defaults::new_presentation(None);
        let master = std::sync::Arc::make_mut(&mut p.masters[0]);
        master.shapes.push(Shape {
            id: deckcraft_model::ShapeId(900),
            name: "Logo bar".into(),
            xfrm: Some(Xfrm::new(0.0, 500.0, 960.0, 40.0)),
            ..Default::default()
        });
        let png = transparent_png();
        assert_eq!(pixel_size(&png), Some((1, 1)));
        let media = p.add_media("dot.png", "image/png", png).unwrap();
        let sl = std::sync::Arc::make_mut(&mut p.slides[0]);
        sl.transition = Some(deckcraft_model::anim::Transition {
            kind: "wipe".into(),
            option: "d".into(),
            duration_ms: 2000,
            advance_after_ms: Some(3500),
            ..Default::default()
        });
        sl.shapes.push(Shape {
            id: deckcraft_model::ShapeId(501),
            xfrm: Some(Xfrm::new(10.0, 10.0, 50.0, 50.0)),
            kind: ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, crop: [0.5, 0.0, 0.0, 0.0], ..Default::default() } },
            ..Default::default()
        });
        let bytes = export_odp(&p).unwrap();
        let content = read(&bytes, "content.xml");
        let styles = read(&bytes, "styles.xml");
        assert!(styles.contains("draw:name=\"Logo bar\""), "the master's graphic is on its master page");
        assert!(!content.contains("Logo bar"), "and not copied onto the slide");
        assert!(content.contains("smil:type=\"barWipe\" smil:subtype=\"topToBottom\""), "{content}");
        assert!(content.contains("presentation:transition-speed=\"slow\"") && content.contains("presentation:duration=\"PT3.500S\""));
        assert!(content.contains("fo:clip=\"rect(0.000cm, 0.000cm, 0.000cm, 0.013cm)\""), "half of a 0.75 pt picture");
        let sl = std::sync::Arc::make_mut(&mut p.slides[0]);
        sl.show_master_shapes = false;
        assert!(read(&export_odp(&p).unwrap(), "content.xml").contains("presentation:background-objects-visible=\"false\""));
    }

    #[test]
    fn ink_media_and_picture_fills() {
        use deckcraft_model::{InkStroke, MediaClip, ShapeId};
        let mut p = deckcraft_model::defaults::new_presentation(None);
        let png = p.add_media("dot.png", "image/png", transparent_png()).unwrap();
        let clip = p.add_media("clip.mp4", "video/mp4", vec![0; 8]).unwrap();
        let sl = std::sync::Arc::make_mut(&mut p.slides[0]);
        sl.shapes.push(Shape {
            id: ShapeId(601),
            xfrm: Some(Xfrm::new(10.0, 10.0, 100.0, 100.0)),
            kind: ShapeKind::Ink {
                strokes: vec![InkStroke { points: vec![(10.0, 10.0, 1.0), (60.0, 80.0, 1.0)], width: 3.0, highlighter: true, ..Default::default() }],
            },
            ..Default::default()
        });
        sl.shapes.push(Shape {
            id: ShapeId(602),
            xfrm: Some(Xfrm::new(200.0, 10.0, 160.0, 90.0)),
            kind: ShapeKind::Media(MediaClip { media: clip, video: true, loop_play: true, volume: 0.5, ..Default::default() }),
            ..Default::default()
        });
        sl.shapes.push(Shape {
            id: ShapeId(603),
            xfrm: Some(Xfrm::new(400.0, 10.0, 100.0, 100.0)),
            fill: Some(deckcraft_model::style::Fill::Picture(deckcraft_model::style::PictureFill { media: png, ..Default::default() })),
            ..Default::default()
        });
        let bytes = export_odp(&p).unwrap();
        let content = read(&bytes, "content.xml");
        let styles = read(&bytes, "styles.xml");
        assert!(content.contains("<draw:polyline ") && content.contains("svg:stroke-opacity=\"50%\""), "{content}");
        assert!(
            content.contains("<draw:plugin ") && content.contains("Media/") && content.contains("draw:name=\"Loop\" draw:value=\"true\""),
            "{content}"
        );
        assert!(styles.contains("<draw:fill-image ") && content.contains("draw:fill=\"bitmap\""), "{styles}");
        assert!(read(&bytes, "META-INF/manifest.xml").contains("video/mp4"));
    }

    #[test]
    fn dashes_map_to_odf_parts() {
        assert_eq!(dash_parts(&Dash::Preset { name: "solid".into() }), None);
        assert_eq!(dash_parts(&Dash::Preset { name: "lgDashDotDot".into() }), Some((1, 8.0, 2, 1.0, 3.0)));
    }
}
