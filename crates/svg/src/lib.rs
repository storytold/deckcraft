//! SVG pictures (`image/svg+xml`): read by the shared [`craft_svg`] reader, which runs usvg behind
//! its bounded preflight (SVGZ, entity expansion, nesting, attributes, embedded images), and mapped
//! onto the geometry the renderer draws: absolute bezier paths with a fill and a stroke.
//!
//! usvg resolves what a document means before this crate sees it: transforms, `use`, styles,
//! `display` and `visibility`, markers, and text as glyph outlines (with the fonts this app ships).
//! What remains here is the mapping: usvg paints, gradient coordinate spaces, paths and the opacity
//! an element sits under.
//!
//! Painting that the renderer has no model for is reported through [`Skipped`] rather than drawn
//! wrong, so a caller holding a raster fallback can prefer it: filters, masks, clip paths, patterns
//! and embedded images. A group's opacity multiplies each shape it paints rather than compositing
//! the group once. That is exact for a single fill or stroke; a translucent group that paints more
//! than that (overlapping shapes, or a fill under its own stroke) is reported in
//! [`Skipped::group_opacity`] instead, since its overlaps would show.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::sync::{Arc, OnceLock};

use craft_svg::tree::{self, Limits, usvg};
use deckcraft_color::Rgba;
use kurbo::{Affine, BezPath, Shape as _};

/// Most shapes read from one picture.
pub const MAX_ITEMS: usize = 100_000;
/// Largest document read, unpacked.
const MAX_BYTES: usize = 64 << 20;
/// Most path segments kept per picture, across all shapes.
const MAX_SEGMENTS_TOTAL: usize = 2_000_000;
/// Element nesting followed. usvg uses about 15 kB of stack per level, so this fits a thread with
/// a 1 MB stack (the wasm build's).
const DEPTH: usize = 24;
/// Largest coordinate taken from a shape; a bigger one would only tessellate absurdly.
const MAX_COORD: f64 = 1e5;
/// Most cells one pattern may cover; a finer repeat is left to the shared rasterizer.
const MAX_PATTERN_CELLS: usize = 4096;
/// Most clip references kept across the shapes of one picture.
const MAX_CLIP_REFS: usize = 2_000_000;
/// Most gradient stops retained across the shapes of one picture.
const MAX_PAINT_STOPS: usize = 1_000_000;
/// Most stroke dash entries retained across the shapes of one picture.
const MAX_DASH_ENTRIES: usize = 1_000_000;

/// An SVG document as the renderer draws it.
#[derive(Clone, Debug, Default)]
pub struct Svg {
    /// The size the picture asks for, in 96-dpi pixels. The geometry below is in that space: usvg
    /// has already applied the document's `viewBox`.
    pub size: (f64, f64),
    /// Features this picture uses that nothing here draws. A caller that has a raster fallback
    /// should prefer it, because the drawing would be missing them.
    pub skipped: Skipped,
    /// Every shape, in painting order.
    pub items: Vec<Item>,
}

/// The features a picture uses that the vector mapping does not draw, so a caller can fall back to
/// the shared rasterizer for the whole picture. Clip paths and plain patterns are drawn here and
/// are not listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    pub filters: bool,
    pub masks: bool,
    /// A pattern this mapping could not turn into tiles (nested, or too many cells).
    pub patterns: bool,
    pub images: bool,
    /// A translucent group (`opacity` below 1) whose shapes overlap one another: SVG composites
    /// the group once and then fades it, which the per-shape alpha here cannot reproduce.
    pub group_opacity: bool,
    /// One clip path cut from several shapes: SVG unions them, while clips here intersect.
    pub clips: bool,
    /// An item, segment, paint or geometry limit left drawable content out.
    pub limits: bool,
    /// A stroke under a non-uniform transform, whose width this mapping cannot scale evenly.
    pub strokes: bool,
}

impl Skipped {
    pub fn any(&self) -> bool {
        self.filters || self.masks || self.patterns || self.images || self.group_opacity || self.clips || self.limits || self.strokes
    }
}

/// One filled and/or stroked shape.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: BezPath,
    pub even_odd: bool,
    pub fill: Option<Paint>,
    pub stroke: Option<(Paint, kurbo::Stroke)>,
    /// Clip paths the shape is drawn inside, in user units; they intersect.
    pub clips: Vec<Clip>,
}

/// One clip path: geometry the picture is clipped to.
#[derive(Clone, Debug)]
pub struct Clip {
    pub path: Arc<BezPath>,
    pub even_odd: bool,
}

/// What a fill or a stroke paints.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid(Rgba),
    Gradient(Gradient),
}

impl Paint {
    /// The paint with every colour's alpha multiplied by `k`.
    fn faded(self, k: f64) -> Paint {
        match self {
            Paint::Solid(c) => Paint::Solid(c.with_alpha(mul_alpha(c.a, k))),
            Paint::Gradient(mut g) => {
                for (_, c) in &mut g.stops {
                    *c = c.with_alpha(mul_alpha(c.a, k));
                }
                Paint::Gradient(g)
            }
        }
    }
}

/// A gradient with the stops and coordinate space it was declared in. usvg resolves the space, so
/// every gradient here is in user units (the picture's own coordinates) with its transform.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub kind: GradientKind,
    /// Stops by offset, ascending.
    pub stops: Vec<(f64, Rgba)>,
    /// `gradientTransform`, applied in the gradient's own space.
    pub transform: Affine,
    pub spread: Spread,
}

/// Where a gradient ramps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientKind {
    Linear {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    /// A circle at `(cx, cy)` of radius `r`, its first stop at `(fx, fy)`.
    Radial {
        cx: f64,
        cy: f64,
        r: f64,
        fx: f64,
        fy: f64,
    },
}

/// What a gradient paints outside its last stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spread {
    Pad,
    Reflect,
    Repeat,
}

/// Does `bytes` look like an SVG picture, plain or gzip-compressed?
pub fn is_svg(bytes: &[u8]) -> bool {
    root_is_svg(bytes) || craft_svg::sniff::is_svgz(bytes)
}

/// Any start tag in `head` whose local name is `svg`. `craft_svg`'s sniffer wants the literal
/// `<svg`, so a root written with a namespace prefix (`<s:svg>` with `xmlns:s`) would not be
/// recognised there.
fn root_is_svg(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let head = bytes.get(..bytes.len().min(4096)).unwrap_or(bytes);
    let first = head.iter().find(|b| !b.is_ascii_whitespace()).copied().unwrap_or(0);
    if first != b'<' {
        return false;
    }
    head.iter().enumerate().filter(|(_, b)| **b == b'<').any(|(i, _)| {
        let rest = head.get(i + 1..).unwrap_or(&[]);
        let end = rest.iter().position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))).unwrap_or(rest.len());
        let name = rest.get(..end).unwrap_or(&[]);
        name.rsplit(|b| *b == b':').next().unwrap_or(name).eq_ignore_ascii_case(b"svg")
    })
}

/// Memory the shared rasterizer may spend on one picture, including its intermediate layers.
const DRAW_BUDGET: u64 = 512 << 20;

fn limits() -> Limits {
    // usvg can recurse once per level of its tree; half `DEPTH`, also inside one embedded SVG,
    // stays within the 1 MB stack of the wasm build at about 15 kB per level.
    Limits { bytes: MAX_BYTES, depth: DEPTH, tree_depth: DEPTH / 2, embedded_depth: 1, ..Limits::default() }
}

fn options(limits: Limits) -> usvg::Options<'static> {
    usvg::Options {
        font_family: deckcraft_fonts::FALLBACK_FAMILY.to_string(),
        fontdb: fonts().clone(),
        font_resolver: resolver(),
        image_href_resolver: tree::image_resolver(limits),
        ..Default::default()
    }
}

/// The picture drawn by the shared, memory-checked resvg draw as straight RGBA, fitted into
/// `width` × `height`. For pictures that need what the vector mapping does not apply — filters,
/// masks, clip paths, patterns, embedded images: those are reported in [`Svg::skipped`], and this
/// is the complete drawing. `None` when the bytes don't parse or the drawing would exceed the
/// budget.
pub fn rasterize(bytes: &[u8], width: u32, height: u32) -> Option<image::RgbaImage> {
    let limits = limits();
    let tree = tree::parse(bytes, &limits, &options(limits)).ok()?;
    let size = tree.size();
    let (w, h) = (f64::from(size.width()), f64::from(size.height()));
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) || width == 0 || height == 0 {
        return None;
    }
    let k = (f64::from(width) / w).min(f64::from(height) / h);
    let (tw, th) = ((w * k).round().clamp(1.0, f64::from(width.max(1))) as u32, (h * k).round().clamp(1.0, f64::from(height.max(1))) as u32);
    let mut pixmap = tree::draw::render(&tree, usvg::Transform::from_scale(k as f32, k as f32), tw, th, 0, DRAW_BUDGET).ok()?;
    // tiny-skia keeps premultiplied RGBA; every other layer of this app works in straight alpha.
    for p in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in p.iter_mut().take(3) {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), pixmap.take())
}

/// Read a picture. `None` when the bytes are not a readable SVG within the reader's limits.
pub fn parse(bytes: &[u8]) -> Option<Svg> {
    let limits = limits();
    let parsed = tree::parse(bytes, &limits, &options(limits)).ok()?;
    let size = parsed.size();
    let (w, h) = (f64::from(size.width()), f64::from(size.height()));
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && w <= MAX_COORD * 100.0 && h <= MAX_COORD * 100.0) {
        return None;
    }
    let mut build = Build {
        items: Vec::new(),
        segments: 0,
        skipped: Skipped::default(),
        clips: Vec::new(),
        clip_refs: 0,
        paint_stops: 0,
        dash_entries: 0,
        pattern_depth: 0,
    };
    build.group(parsed.root(), 1.0);
    Some(Svg { size: (w, h), skipped: build.skipped, items: build.items })
}

/// The fonts text is laid out with: the faces this app ships, once.
fn fonts() -> &'static Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for bytes in deckcraft_fonts::bundled() {
            db.load_font_data(bytes.to_vec());
        }
        Arc::new(db)
    })
}

/// Font selection for text: the families the picture asks for, then the substitutes this app maps
/// missing families to, then the faces it ships. Without that, a picture naming Arial would lose
/// its labels where the app has no Arial.
fn resolver() -> usvg::FontResolver<'static> {
    usvg::FontResolver {
        select_font: Box::new(|font, db| {
            let asked: Vec<String> = font
                .families()
                .iter()
                .map(|f| match f {
                    usvg::FontFamily::Serif => "serif".to_string(),
                    usvg::FontFamily::SansSerif => "sans-serif".to_string(),
                    usvg::FontFamily::Cursive => "cursive".to_string(),
                    usvg::FontFamily::Fantasy => "fantasy".to_string(),
                    usvg::FontFamily::Monospace => "monospace".to_string(),
                    usvg::FontFamily::Named(n) => n.clone(),
                })
                .collect();
            let mut names: Vec<String> = Vec::new();
            for name in &asked {
                names.push(name.clone());
                names.extend(deckcraft_fonts::substitutes(name).iter().map(|s| (*s).to_string()));
            }
            names.push(deckcraft_fonts::FALLBACK_FAMILY.to_string());
            names.push(deckcraft_fonts::LAST_RESORT_FAMILY.to_string());
            let families: Vec<usvg::fontdb::Family> = names
                .iter()
                .map(|n| match n.as_str() {
                    "serif" => usvg::fontdb::Family::Serif,
                    "sans-serif" => usvg::fontdb::Family::SansSerif,
                    "cursive" => usvg::fontdb::Family::Cursive,
                    "fantasy" => usvg::fontdb::Family::Fantasy,
                    "monospace" => usvg::fontdb::Family::Monospace,
                    other => usvg::fontdb::Family::Name(other),
                })
                .collect();
            let query = usvg::fontdb::Query {
                families: &families,
                weight: usvg::fontdb::Weight(font.weight()),
                stretch: stretch(font.stretch()),
                style: style(font.style()),
            };
            db.query(&query).or_else(|| db.faces().next().map(|f| f.id))
        }),
        select_fallback: usvg::FontResolver::default_fallback_selector(),
    }
}

fn stretch(s: usvg::FontStretch) -> usvg::fontdb::Stretch {
    match s {
        usvg::FontStretch::UltraCondensed => usvg::fontdb::Stretch::UltraCondensed,
        usvg::FontStretch::ExtraCondensed => usvg::fontdb::Stretch::ExtraCondensed,
        usvg::FontStretch::Condensed => usvg::fontdb::Stretch::Condensed,
        usvg::FontStretch::SemiCondensed => usvg::fontdb::Stretch::SemiCondensed,
        usvg::FontStretch::Normal => usvg::fontdb::Stretch::Normal,
        usvg::FontStretch::SemiExpanded => usvg::fontdb::Stretch::SemiExpanded,
        usvg::FontStretch::Expanded => usvg::fontdb::Stretch::Expanded,
        usvg::FontStretch::ExtraExpanded => usvg::fontdb::Stretch::ExtraExpanded,
        usvg::FontStretch::UltraExpanded => usvg::fontdb::Stretch::UltraExpanded,
    }
}

fn style(s: usvg::FontStyle) -> usvg::fontdb::Style {
    match s {
        usvg::FontStyle::Normal => usvg::fontdb::Style::Normal,
        usvg::FontStyle::Italic => usvg::fontdb::Style::Italic,
        usvg::FontStyle::Oblique => usvg::fontdb::Style::Oblique,
    }
}

struct Build {
    items: Vec<Item>,
    /// Path elements kept, so a document cannot pile up behind [`MAX_ITEMS`].
    segments: usize,
    skipped: Skipped,
    /// Clip paths in force, in user units.
    clips: Vec<Clip>,
    /// Clip references held by emitted shapes.
    clip_refs: usize,
    /// Gradient stops held by emitted shapes.
    paint_stops: usize,
    /// Dash entries held by emitted shapes.
    dash_entries: usize,
    /// How deep inside a pattern tile the walk is; a pattern within a pattern is not tiled.
    pattern_depth: u32,
}

impl Build {
    fn group(&mut self, group: &usvg::Group, parent_opacity: f64) {
        if group.mask().is_some() {
            self.skipped.masks = true;
        }
        if !group.filters().is_empty() {
            self.skipped.filters = true;
        }
        let opacity = parent_opacity * f64::from(group.opacity().get());
        let first = self.items.len();
        let saved = self.clips.len();
        if let Some(clip) = group.clip_path() {
            let base = affine(group.abs_transform());
            self.push_clip(clip, base);
        }
        for node in group.children() {
            match node {
                usvg::Node::Group(g) => self.group(g, opacity),
                // Text arrives as the glyph outlines usvg laid out.
                usvg::Node::Text(t) => self.group(t.flattened(), opacity),
                usvg::Node::Path(p) => self.path(p, opacity),
                usvg::Node::Image(_) => self.skipped.images = true,
            }
        }
        if group.opacity().get() < 1.0 {
            let painted = self.items.get(first..).unwrap_or(&[]);
            if painted.len() > 1 || painted.iter().any(|i| i.fill.is_some() && i.stroke.is_some()) {
                self.skipped.group_opacity = true;
            }
        }
        self.clips.truncate(saved);
    }

    /// Add a clip path, with the clip it nests inside, to the clips in force. `parent` is the
    /// transform of the element referencing the clip; a clip subroot's own transforms do not
    /// include it, nor the `clipPath`'s own `transform`.
    fn push_clip(&mut self, clip: &usvg::ClipPath, parent: Affine) {
        let base = parent * affine(clip.transform());
        if let Some(inner) = clip.clip_path() {
            self.push_clip(inner, base);
        }
        let before = self.clips.len();
        for node in clip.root().children() {
            self.clip_geometry(node, base);
        }
        // `clips` intersect, but the shapes of one clip path are a union: leave it to the
        // rasterizer rather than clip the picture down to their overlap.
        if self.clips.len() - before > 1 {
            self.clips.truncate(before);
            self.skipped.clips = true;
        }
    }

    fn clip_geometry(&mut self, node: &usvg::Node, base: Affine) {
        match node {
            usvg::Node::Group(g) => {
                // A clip inside a clip is not folded into the union here; the rasterizer draws it.
                if g.clip_path().is_some() {
                    self.skipped.clips = true;
                }
                for child in g.children() {
                    self.clip_geometry(child, base);
                }
            }
            usvg::Node::Path(p) => {
                if !p.is_visible() {
                    return;
                }
                let Some(mut path) = to_bez(p.data()) else { return };
                let segments = path.elements().len();
                if self.clips.len() >= MAX_ITEMS || self.segments.saturating_add(segments) > MAX_SEGMENTS_TOTAL {
                    self.skipped.clips = true;
                    return;
                }
                path.apply_affine(base * affine(p.abs_transform()));
                let bb = path.bounding_box();
                if !(bb.x0.is_finite()
                    && bb.y0.is_finite()
                    && bb.x1.is_finite()
                    && bb.y1.is_finite()
                    && bb.width() <= MAX_COORD
                    && bb.height() <= MAX_COORD)
                {
                    self.skipped.clips = true;
                    return;
                }
                self.segments += segments;
                let even_odd = p.fill().is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
                self.clips.push(Clip { path: Arc::new(path), even_odd });
            }
            usvg::Node::Text(t) => {
                for child in t.flattened().children() {
                    self.clip_geometry(child, base);
                }
            }
            usvg::Node::Image(_) => {}
        }
    }

    fn path(&mut self, path: &usvg::Path, opacity: f64) {
        if !path.is_visible() {
            return;
        }
        if self.items.len() >= MAX_ITEMS {
            self.skipped.limits = true;
            return;
        }
        let Some(mut bez) = to_bez(path.data()) else { return };
        let segments = bez.elements().len();
        let clip_work = self.clips.iter().map(|c| c.path.elements().len()).sum::<usize>();
        let m = affine(path.abs_transform());
        bez.apply_affine(m);
        let bb = bez.bounding_box();
        if !(bb.x0.is_finite() && bb.y0.is_finite() && bb.x1.is_finite() && bb.y1.is_finite() && bb.width() <= MAX_COORD && bb.height() <= MAX_COORD)
        {
            self.skipped.limits = true;
            return;
        }
        let charge = segments.saturating_add(clip_work);
        if self.segments.saturating_add(charge) > MAX_SEGMENTS_TOTAL {
            self.skipped.limits = true;
            return;
        }
        // A non-uniform transform cannot scale a stroke evenly; the pen marks the picture for the
        // rasterizer instead of drawing a wrong width.
        let scale = m.determinant().abs().sqrt();
        let even_odd = path.fill().is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
        let fill = match path.fill().map(|f| f.paint()) {
            Some(usvg::Paint::Pattern(p)) => {
                let k = opacity * path.fill().map(|f| f64::from(f.opacity().get())).unwrap_or(1.0);
                if self.tile_pattern(p, &bez, even_odd, k, m) {
                    // The tiles are the fill; only the outline is left to draw.
                    self.stroke(path, opacity, scale, &bez, segments);
                    return;
                }
                // A pattern that cannot be tiled here is reported, so the picture can be composed
                // by the shared rasterizer instead.
                self.skipped.patterns = true;
                Some(Paint::Solid(Rgba::BLACK.with_alpha(mul_alpha(255, k))))
            }
            Some(other) => {
                if !self.charge_stops(other) {
                    return;
                }
                Some(shifted(paint(other, opacity * path.fill().map(|f| f64::from(f.opacity().get())).unwrap_or(1.0)), m, 1.0))
            }
            None => None,
        };
        let stroke = self.pen(path, opacity, scale);
        if fill.is_none() && stroke.is_none() {
            return;
        }
        if self.clip_refs.saturating_add(self.clips.len()) > MAX_CLIP_REFS {
            self.skipped.clips = true;
            return;
        }
        self.clip_refs += self.clips.len();
        self.segments += charge;
        self.items.push(Item { path: bez, even_odd, fill, stroke, clips: self.clips.clone() });
    }

    /// Emit `path`'s outline, if it has one, over a fill that was drawn some other way (a pattern).
    fn stroke(&mut self, path: &usvg::Path, opacity: f64, scale: f64, bez: &BezPath, segments: usize) {
        if self.items.len() >= MAX_ITEMS {
            self.skipped.limits = true;
            return;
        }
        let clip_work = self.clips.iter().map(|c| c.path.elements().len()).sum::<usize>();
        let charge = segments.saturating_add(clip_work);
        if self.segments.saturating_add(charge) > MAX_SEGMENTS_TOTAL {
            self.skipped.limits = true;
            return;
        }
        let Some(stroke) = self.pen(path, opacity, scale) else { return };
        if self.clip_refs.saturating_add(self.clips.len()) > MAX_CLIP_REFS {
            self.skipped.clips = true;
            return;
        }
        self.clip_refs += self.clips.len();
        self.segments += charge;
        self.items.push(Item { path: bez.clone(), even_odd: false, fill: None, stroke: Some(stroke), clips: self.clips.clone() });
    }

    /// Charge a paint's gradient stops against the picture's paint budget.
    fn charge_stops(&mut self, p: &usvg::Paint) -> bool {
        let stops = match p {
            usvg::Paint::LinearGradient(g) => g.stops().len(),
            usvg::Paint::RadialGradient(g) => g.stops().len(),
            _ => 0,
        };
        if stops > 0 && self.paint_stops.saturating_add(stops) > MAX_PAINT_STOPS {
            self.skipped.limits = true;
            return false;
        }
        self.paint_stops += stops;
        true
    }

    fn pen(&mut self, path: &usvg::Path, opacity: f64, scale: f64) -> Option<(Paint, kurbo::Stroke)> {
        let s = path.stroke().filter(|s| s.width().get() > 0.0)?;
        let m = affine(path.abs_transform());
        if !is_similarity(m) {
            self.skipped.strokes = true;
            return None;
        }
        let color = match s.paint() {
            usvg::Paint::Pattern(_) => {
                // A patterned outline is not tiled here: report the picture so the rasterizer
                // draws it, rather than draw the outline black.
                self.skipped.patterns = true;
                Paint::Solid(Rgba::BLACK.with_alpha(mul_alpha(255, opacity * f64::from(s.opacity().get()))))
            }
            other => {
                if !self.charge_stops(other) {
                    return None;
                }
                shifted(paint(other, opacity * f64::from(s.opacity().get())), m, 1.0)
            }
        };
        let mut pen = kurbo::Stroke::new(f64::from(s.width().get()) * scale)
            .with_caps(cap(s.linecap()))
            .with_join(join(s.linejoin()))
            .with_miter_limit(f64::from(s.miterlimit().get()));
        if let Some(dash) = s.dasharray().filter(|d| d.len() >= 2 && d.iter().all(|v| *v > 0.0)) {
            if self.dash_entries.saturating_add(dash.len()) > MAX_DASH_ENTRIES {
                self.skipped.limits = true;
                return None;
            }
            self.dash_entries += dash.len();
            let pattern: Vec<f64> = dash.iter().map(|v| f64::from(*v) * scale).collect();
            // The offset is a length in the same units as the dashes, so it scales with them.
            pen = pen.with_dashes(f64::from(s.dashoffset()) * scale, pattern);
        }
        Some((color, pen))
    }

    /// Draw a pattern fill as geometry: the tile's own items, repeated over the shape and clipped
    /// to it. `false` when the pattern is nested or would need too many cells, which leaves the
    /// caller to report it (and the rasterizer draws the picture whole).
    fn tile_pattern(&mut self, pattern: &usvg::Pattern, shape: &BezPath, even_odd: bool, opacity: f64, shape_transform: Affine) -> bool {
        if self.pattern_depth > 0 {
            return false;
        }
        let to_user = shape_transform * affine(pattern.transform());
        let from_user = to_user.inverse();
        let rect = pattern.rect();
        let (rx, ry, rw, rh) = (f64::from(rect.x()), f64::from(rect.y()), f64::from(rect.width()), f64::from(rect.height()));
        if !(rw > 1e-9 && rh > 1e-9) {
            return false;
        }
        // The cells that cover the shape, in the pattern's own space (the pattern content's
        // coordinate system, whose origin is the tile's `x`/`y` corner).
        let bbox = shape.bounding_box();
        let corners = [bbox.origin(), kurbo::Point::new(bbox.x1, bbox.y0), kurbo::Point::new(bbox.x0, bbox.y1), kurbo::Point::new(bbox.x1, bbox.y1)];
        let mapped: Vec<kurbo::Point> = corners.iter().map(|p| from_user * *p).collect();
        let xs: Vec<f64> = mapped.iter().map(|p| p.x).collect();
        let ys: Vec<f64> = mapped.iter().map(|p| p.y).collect();
        let (x0, x1) = (xs.iter().cloned().fold(f64::INFINITY, f64::min), xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
        let (y0, y1) = (ys.iter().cloned().fold(f64::INFINITY, f64::min), ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return false;
        }
        let i0 = ((x0 - rx) / rw).floor() as i64;
        let j0 = ((y0 - ry) / rh).floor() as i64;
        let i1 = ((x1 - rx) / rw).ceil() as i64;
        let j1 = ((y1 - ry) / rh).ceil() as i64;
        let cols = i1.saturating_sub(i0).max(0);
        let rows = j1.saturating_sub(j0).max(0);
        let cells = (cols as u128).saturating_mul(rows as u128);
        if cells == 0 || cells > MAX_PATTERN_CELLS as u128 {
            return false;
        }
        let cells = cells as usize;
        // The tile's contents, mapped once in the pattern's own space.
        let (items, saved_paint_stops, saved_dash_entries) = {
            let saved_items = std::mem::take(&mut self.items);
            let saved_clips = std::mem::take(&mut self.clips);
            let saved_segments = self.segments;
            let saved_paint_stops = self.paint_stops;
            let saved_dash_entries = self.dash_entries;
            self.pattern_depth += 1;
            for node in pattern.root().children() {
                match node {
                    usvg::Node::Group(g) => self.group(g, 1.0),
                    usvg::Node::Path(p) => self.path(p, 1.0),
                    usvg::Node::Text(t) => self.group(t.flattened(), 1.0),
                    usvg::Node::Image(_) => self.skipped.images = true,
                }
            }
            self.pattern_depth -= 1;
            let items = std::mem::replace(&mut self.items, saved_items);
            self.clips = saved_clips;
            self.segments = saved_segments;
            (items, saved_paint_stops, saved_dash_entries)
        };
        self.paint_stops = saved_paint_stops;
        self.dash_entries = saved_dash_entries;
        if items.is_empty() {
            return false;
        }
        if items.iter().any(|i| i.stroke.is_some()) && !is_similarity(to_user) {
            self.skipped.strokes = true;
            return false;
        }
        if self.items.len().saturating_add(items.len().saturating_mul(cells)) > MAX_ITEMS {
            self.skipped.limits = true;
            return false;
        }
        // Every clone carries its path, its clips, the shape clip and the cell's tile clip.
        let outer_clip_segments = self
            .clips
            .iter()
            .map(|c| c.path.elements().len())
            .sum::<usize>()
            .saturating_add(shape.elements().len())
            .saturating_add(rect_path(0.0, 0.0, 1.0, 1.0).elements().len());
        let per_item: Vec<usize> = items
            .iter()
            .map(|i| {
                i.path
                    .elements()
                    .len()
                    .saturating_add(i.clips.iter().map(|c| c.path.elements().len()).sum::<usize>())
                    .saturating_add(outer_clip_segments)
            })
            .collect();
        let per_cell = per_item.iter().fold(0usize, |a, b| a.saturating_add(*b));
        let total_segments = per_cell.saturating_mul(cells);
        if self.segments.saturating_add(total_segments) > MAX_SEGMENTS_TOTAL {
            self.skipped.limits = true;
            return false;
        }
        // One reference per outer clip, the shape clip and the cell's tile clip.
        let outer_refs = self.clips.len().saturating_add(2);
        let refs_per_item = items.iter().map(|i| i.clips.len().saturating_add(outer_refs)).fold(0usize, |a, b| a.saturating_add(b));
        if self.clip_refs.saturating_add(refs_per_item.saturating_mul(cells)) > MAX_CLIP_REFS {
            self.skipped.clips = true;
            return false;
        }
        let item_stops: Vec<usize> = items.iter().map(paint_stops_of_item).collect();
        let stops_total = item_stops.iter().fold(0usize, |a, b| a.saturating_add(*b)).saturating_mul(cells);
        if self.paint_stops.saturating_add(stops_total) > MAX_PAINT_STOPS {
            self.skipped.limits = true;
            return false;
        }
        let item_dashes: Vec<usize> = items.iter().map(|i| i.stroke.as_ref().map_or(0, |(_, pen)| pen.dash_pattern.len())).collect();
        let dashes_total = item_dashes.iter().fold(0usize, |a, b| a.saturating_add(*b)).saturating_mul(cells);
        if self.dash_entries.saturating_add(dashes_total) > MAX_DASH_ENTRIES {
            self.skipped.limits = true;
            return false;
        }
        let mut outer = self.clips.clone();
        outer.push(Clip { path: Arc::new(shape.clone()), even_odd });
        for i in i0..i1 {
            for j in j0..j1 {
                // A cell's content is placed as the pattern places it: the tile's origin plus its
                // cell offset, through the pattern transform.
                let cell_x = rx + i as f64 * rw;
                let cell_y = ry + j as f64 * rh;
                let placement = to_user * Affine::translate((cell_x, cell_y));
                // Pattern content is clipped to the cell's tile rectangle.
                let tile = to_user * rect_path(cell_x, cell_y, rw, rh);
                let mut cell_clips = outer.clone();
                cell_clips.push(Clip { path: Arc::new(tile), even_odd: false });
                for (((item, &segments), &stops), &dashes) in items.iter().zip(per_item.iter()).zip(item_stops.iter()).zip(item_dashes.iter()) {
                    if self.items.len() >= MAX_ITEMS || self.segments.saturating_add(segments) > MAX_SEGMENTS_TOTAL {
                        self.skipped.limits = true;
                        return true;
                    }
                    let mut clone = item.clone();
                    clone.path.apply_affine(placement);
                    clone.fill = clone.fill.map(|p| shifted(p, placement, opacity));
                    clone.stroke = clone.stroke.map(|(p, pen)| (shifted(p, placement, opacity), scaled_pen(pen, placement)));
                    // The shape and outer clips confine the tile; clips the tile content itself
                    // carries travel with it.
                    let mut clips = cell_clips.clone();
                    clips.extend(item.clips.iter().map(|c| {
                        let mut c = c.clone();
                        let path = Arc::make_mut(&mut c.path);
                        path.apply_affine(placement);
                        c
                    }));
                    if self.clip_refs.saturating_add(clips.len()) > MAX_CLIP_REFS || self.dash_entries.saturating_add(dashes) > MAX_DASH_ENTRIES {
                        self.skipped.limits = true;
                        return true;
                    }
                    clone.clips = clips;
                    self.segments += segments;
                    self.clip_refs += clone.clips.len();
                    self.paint_stops += stops;
                    self.dash_entries += dashes;
                    self.items.push(clone);
                }
            }
        }
        true
    }
}

/// The path of a rectangle, as a clip path for one pattern cell.
fn rect_path(x: f64, y: f64, w: f64, h: f64) -> BezPath {
    kurbo::Rect::new(x, y, x + w, y + h).to_path(0.1)
}

/// A paint moved by `placement` (a tile's copy), with its alpha scaled by `opacity`.
fn shifted(paint: Paint, placement: Affine, opacity: f64) -> Paint {
    match paint.faded(opacity) {
        Paint::Gradient(mut g) => {
            g.transform = placement * g.transform;
            Paint::Gradient(g)
        }
        other => other,
    }
}
/// A stroke pen scaled by the transform of a tile's copy.
fn scaled_pen(mut pen: kurbo::Stroke, m: Affine) -> kurbo::Stroke {
    let k = m.determinant().abs().sqrt();
    pen.width *= k;
    for v in &mut pen.dash_pattern {
        *v *= k;
    }
    pen.dash_offset *= k;
    pen
}

fn paint_stops_of_item(item: &Item) -> usize {
    let count = |p: &Option<Paint>| match p {
        Some(Paint::Gradient(g)) => g.stops.len(),
        _ => 0,
    };
    count(&item.fill).saturating_add(item.stroke.as_ref().map_or(0, |(p, _)| match p {
        Paint::Gradient(g) => g.stops.len(),
        _ => 0,
    }))
}

/// Whether a transform is a similar transform: equal axis lengths and perpendicular axes, so a
/// stroke width scales evenly.
fn is_similarity(m: Affine) -> bool {
    let [a, b, c, d, _, _] = m.as_coeffs();
    let x = a.hypot(b);
    let y = c.hypot(d);
    x > 0.0 && y > 0.0 && x.is_finite() && y.is_finite() && (x - y).abs() <= 1e-6 * x.max(y) && (a * c + b * d).abs() <= 1e-6 * x * y
}

/// A usvg paint as this renderer draws it, `opacity` multiplied into every colour's alpha.
fn paint(p: &usvg::Paint, opacity: f64) -> Paint {
    match p {
        usvg::Paint::Color(c) => Paint::Solid(Rgba::rgb(c.red, c.green, c.blue).with_alpha(mul_alpha(255, opacity))),
        usvg::Paint::LinearGradient(g) => Paint::Gradient(gradient(
            GradientKind::Linear { x1: f64::from(g.x1()), y1: f64::from(g.y1()), x2: f64::from(g.x2()), y2: f64::from(g.y2()) },
            g,
        ))
        .faded(opacity),
        usvg::Paint::RadialGradient(g) => Paint::Gradient(gradient(
            GradientKind::Radial {
                cx: f64::from(g.cx()),
                cy: f64::from(g.cy()),
                r: f64::from(g.r().get()),
                fx: f64::from(g.fx()),
                fy: f64::from(g.fy()),
            },
            g,
        ))
        .faded(opacity),
        // A pattern is a painting model of its own; the picture is reported as partly unreadable.
        usvg::Paint::Pattern(_) => Paint::Solid(Rgba::BLACK.with_alpha(mul_alpha(255, opacity))),
    }
}

fn gradient(kind: GradientKind, g: &usvg::BaseGradient) -> Gradient {
    let stops = g
        .stops()
        .iter()
        .map(|s| {
            let c = s.color();
            let a = mul_alpha(255, f64::from(s.opacity().get()));
            (f64::from(s.offset().get()), Rgba::rgb(c.red, c.green, c.blue).with_alpha(a))
        })
        .collect();
    Gradient { kind, stops, transform: affine(g.transform()), spread: spread(g.spread_method()) }
}

fn spread(s: usvg::SpreadMethod) -> Spread {
    match s {
        usvg::SpreadMethod::Pad => Spread::Pad,
        usvg::SpreadMethod::Reflect => Spread::Reflect,
        usvg::SpreadMethod::Repeat => Spread::Repeat,
    }
}

/// `k` (0–1) into the alpha of a `a`-alpha colour.
fn mul_alpha(a: u8, k: f64) -> u8 {
    (f64::from(a) * k.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8
}

fn cap(c: usvg::LineCap) -> kurbo::Cap {
    match c {
        usvg::LineCap::Round => kurbo::Cap::Round,
        usvg::LineCap::Square => kurbo::Cap::Square,
        usvg::LineCap::Butt => kurbo::Cap::Butt,
    }
}

fn join(j: usvg::LineJoin) -> kurbo::Join {
    match j {
        usvg::LineJoin::Round => kurbo::Join::Round,
        usvg::LineJoin::Bevel => kurbo::Join::Bevel,
        usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => kurbo::Join::Miter,
    }
}

/// usvg's transforms are tiny-skia's: `x' = sx·x + kx·y + tx`.
fn affine(t: usvg::Transform) -> Affine {
    Affine::new([f64::from(t.sx), f64::from(t.ky), f64::from(t.kx), f64::from(t.sy), f64::from(t.tx), f64::from(t.ty)])
}

/// A usvg path as kurbo geometry.
fn to_bez(path: &usvg::tiny_skia_path::Path) -> Option<BezPath> {
    let p = |pt: usvg::tiny_skia_path::Point| (f64::from(pt.x), f64::from(pt.y));
    let mut bez = BezPath::new();
    for seg in path.segments() {
        match seg {
            usvg::tiny_skia_path::PathSegment::MoveTo(pt) => bez.move_to(p(pt)),
            usvg::tiny_skia_path::PathSegment::LineTo(pt) => bez.line_to(p(pt)),
            usvg::tiny_skia_path::PathSegment::QuadTo(a, b) => bez.quad_to(p(a), p(b)),
            usvg::tiny_skia_path::PathSegment::CubicTo(a, b, c) => bez.curve_to(p(a), p(b), p(c)),
            usvg::tiny_skia_path::PathSegment::Close => bez.close_path(),
        }
    }
    (!bez.elements().is_empty()).then_some(bez)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> Svg {
        parse(format!("<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24' viewBox='0 0 24 24'>{body}</svg>").as_bytes()).expect("reads")
    }

    #[test]
    fn a_translucent_group_that_overlaps_itself_is_left_to_the_rasterizer() {
        // One shape, or a fill or stroke alone: per-shape alpha is exact.
        assert!(!svg("<g opacity='0.5'><rect width='4' height='4' fill='red'/></g>").skipped.any());
        assert!(!svg("<rect width='4' height='4' fill='red' opacity='0.5'/>").skipped.any());
        assert!(!svg("<g opacity='1'><rect width='4' height='4'/><rect x='2' width='4' height='4'/></g>").skipped.any());
        // Two shapes, or a fill under its own stroke: the group is composited once, then faded.
        assert!(
            svg("<g opacity='0.5'><rect width='4' height='4' fill='red'/><rect x='2' width='4' height='4' fill='lime'/></g>").skipped.group_opacity
        );
        assert!(svg("<rect width='4' height='4' fill='red' stroke='blue' opacity='0.5'/>").skipped.group_opacity);
    }

    #[test]
    fn reads_a_path_with_its_fill_and_stroke() {
        let s = svg("<path d='M0 0 L10 0 L10 10 Z' fill='#ff0000' stroke='#0000ff' stroke-width='2'/>");
        assert_eq!(s.items.len(), 1);
        let it = &s.items[0];
        assert_eq!(it.fill, Some(Paint::Solid(Rgba::rgb(255, 0, 0))));
        let (c, pen) = it.stroke.as_ref().expect("stroked");
        assert_eq!(*c, Paint::Solid(Rgba::rgb(0, 0, 255)));
        assert_eq!(pen.width, 2.0);
        assert!(!it.even_odd);
    }

    #[test]
    fn the_view_box_lands_in_the_pictures_size() {
        let s = parse(b"<svg width='48' height='24' viewBox='0 0 2 1'><rect width='2' height='1' fill='black'/></svg>").expect("reads");
        assert_eq!(s.size, (48.0, 24.0));
        let b = s.items[0].path.bounding_box();
        assert!((b.width() - 48.0).abs() < 1e-6 && (b.height() - 24.0).abs() < 1e-6, "{b:?}");
    }

    #[test]
    fn stroke_width_follows_the_transform() {
        let s = svg("<g transform='scale(3)'><path d='M0 0 L5 5' stroke='black' stroke-width='1'/></g>");
        let (_, pen) = s.items[0].stroke.as_ref().expect("stroked");
        assert!((pen.width - 3.0).abs() < 1e-6, "{}", pen.width);
    }

    #[test]
    fn a_style_attribute_wins_over_presentation_attributes() {
        let s = svg("<rect width='4' height='4' fill='red' style='fill:#00ff00;stroke:none'/>");
        assert_eq!(s.items[0].fill, Some(Paint::Solid(Rgba::rgb(0, 255, 0))));
        assert!(s.items[0].stroke.is_none());
    }

    #[test]
    fn groups_pass_their_fill_and_opacity_down() {
        let s = svg("<g fill='blue' fill-opacity='0.5'><rect width='4' height='4'/></g>");
        assert_eq!(s.items[0].fill, Some(Paint::Solid(Rgba::rgba(0, 0, 255, 128))));
    }

    #[test]
    fn display_none_and_visibility_hidden_are_honoured() {
        let s = svg("<g display='none'><rect width='4' height='4'/></g>");
        assert!(s.items.is_empty());
        let s = svg("<g visibility='hidden'><rect width='4' height='4'/><rect width='4' height='4' visibility='visible'/></g>");
        assert_eq!(s.items.len(), 1);
    }

    #[test]
    fn use_draws_the_element_it_names() {
        let s = svg("<defs><rect id='r' width='4' height='4' fill='red'/></defs><use href='#r' x='10' y='5'/>");
        assert_eq!(s.items.len(), 1);
        let b = s.items[0].path.bounding_box();
        assert_eq!((b.x0, b.y0), (10.0, 5.0));
    }

    #[test]
    fn a_symbol_is_scaled_into_the_use_viewport() {
        let s = svg(
            "<defs><symbol id='s' viewBox='0 0 10 10'><rect width='10' height='10' fill='black'/></symbol></defs><use href='#s' width='100' height='100'/>",
        );
        let b = s.items[0].path.bounding_box();
        assert!((b.width() - 100.0).abs() < 1e-6 && (b.height() - 100.0).abs() < 1e-6, "{b:?}");
    }

    #[test]
    fn a_gradient_fill_keeps_its_stops_and_space() {
        let s = svg(
            "<defs><linearGradient id='g' x1='0' y1='0' x2='1' y2='0'><stop stop-color='#000000'/><stop offset='1' stop-color='#ffffff'/></linearGradient></defs><rect width='4' height='4' fill='url(#g)'/>",
        );
        let Some(Paint::Gradient(g)) = s.items[0].fill.clone() else { panic!("gradient fill") };
        assert_eq!(g.stops.len(), 2);
        assert_eq!(g.stops[0].1, Rgba::rgb(0, 0, 0));
        assert_eq!(g.stops[1].0, 1.0);
        // The picture's own space: an object-bounding-box ramp spans the 4 × 4 rectangle.
        let span = g.transform * bez_point(1.0, 0.0) - g.transform * bez_point(0.0, 0.0);
        assert!((span.x - 4.0).abs() < 1e-6, "{span:?}");
    }

    fn bez_point(x: f64, y: f64) -> kurbo::Point {
        kurbo::Point::new(x, y)
    }

    #[test]
    fn circles_and_rounded_rectangles_become_paths() {
        let s = svg("<circle cx='5' cy='5' r='2' fill='black'/><rect width='10' height='4' rx='2' fill='black'/>");
        assert_eq!(s.items.len(), 2);
        assert!(s.items[0].path.elements().len() > 3);
        assert!(s.items[1].path.elements().len() > 4);
    }

    #[test]
    fn text_arrives_as_glyph_outlines() {
        let s = svg("<text x='1' y='10' font-size='8' fill='black'>Hi</text>");
        assert!(!s.items.is_empty(), "the glyphs are paths");
        assert!(s.items.iter().all(|i| i.fill.is_some()));
    }

    #[test]
    fn a_clip_path_travels_with_the_shapes_it_clips() {
        let s = svg("<defs><clipPath id='c'><rect width='2' height='4'/></clipPath></defs><g clip-path='url(#c)'><rect width='4' height='4'/></g>");
        assert!(!s.skipped.any(), "clips are geometry the renderer applies");
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].clips.len(), 1);
        assert!((s.items[0].clips[0].path.bounding_box().width() - 2.0).abs() < 1e-6);
        let s = svg("<rect width='4' height='4' fill='url(#none)'/>");
        assert!(!s.skipped.any(), "a missing paint server is not a pattern");
    }

    #[test]
    fn a_clip_path_of_several_shapes_is_left_to_the_rasterizer() {
        // SVG unions the shapes of one clip path; the clips here intersect, so two disjoint
        // rects would clip the content away entirely.
        let s = svg(
            "<defs><clipPath id='c'><rect width='2' height='4'/><rect x='2' width='2' height='4'/></clipPath></defs><g clip-path='url(#c)'><rect width='4' height='4'/></g>",
        );
        assert!(s.skipped.clips, "a union clip is reported");
        assert!(s.items[0].clips.is_empty(), "no clip is applied here");
        let _ = &s.items;
    }

    #[test]
    fn a_dash_offset_scales_with_the_dash_pattern() {
        // The offset is a length like the dashes, so both follow the shape's scale.
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24' viewBox='0 0 12 12'><line x1='0' y1='2' x2='12' y2='2' stroke='black' stroke-width='1' stroke-dasharray='2 1' stroke-dashoffset='1'/></svg>",
        )
        .expect("reads");
        let (_, pen) = s.items[0].stroke.as_ref().expect("stroked");
        assert!((pen.dash_offset - 2.0).abs() < 1e-6, "1 user unit at scale 2: {}", pen.dash_offset);
        assert_eq!(pen.dash_pattern.len(), 2);
        assert!((pen.dash_pattern[0] - 4.0).abs() < 1e-6 && (pen.dash_pattern[1] - 2.0).abs() < 1e-6, "{:?}", pen.dash_pattern);
    }

    #[test]
    fn a_pattern_fill_becomes_tiles_clipped_to_the_shape() {
        // A 2 by 2 dotted tile over a 4 by 4 square: four cells, each clipped to the square.
        let s = svg(
            "<defs><pattern id='p' width='2' height='2' patternUnits='userSpaceOnUse'><circle cx='1' cy='1' r='0.5' fill='#000000'/></pattern></defs><rect width='4' height='4' fill='url(#p)'/>",
        );
        assert!(!s.skipped.any(), "a plain pattern is tiled here");
        assert_eq!(s.items.len(), 4, "one tile per cell");
        assert!(s.items.iter().all(|i| i.fill.is_some() && i.clips.len() == 2), "each tile is clipped to the square and its cell");
    }

    #[test]
    fn a_clip_path_transform_moves_the_clip() {
        let s = svg(
            "<defs><clipPath id='c' transform='translate(50 0)'><rect width='10' height='10'/></clipPath></defs><g clip-path='url(#c)'><rect width='10' height='10'/></g>",
        );
        assert_eq!(s.items[0].clips.len(), 1);
        let b = s.items[0].clips[0].path.bounding_box();
        assert!((b.x0 - 50.0).abs() < 1e-3, "the clip moves with its clipPath transform: {b:?}");
    }

    #[test]
    fn a_clip_path_moves_with_its_referencing_group() {
        let s = svg(
            "<defs><clipPath id='c'><rect width='10' height='10'/></clipPath></defs><g transform='translate(50 0)' clip-path='url(#c)'><rect width='10' height='10'/></g>",
        );
        let b = s.items[0].clips[0].path.bounding_box();
        assert!((b.x0 - 50.0).abs() < 1e-3, "the clip sits where the group is: {b:?}");
    }

    #[test]
    fn a_pattern_tile_follows_its_transform_and_origin() {
        // scale(2) doubles the 5-unit tile content, the 30-unit translation moves it into place.
        let s = svg(
            "<defs><pattern id='p' width='10' height='10' patternUnits='userSpaceOnUse' patternTransform='translate(30 0) scale(2)'><rect width='5' height='5' fill='black'/></pattern></defs><rect width='20' height='20' fill='url(#p)'/>",
        );
        assert!(!s.skipped.any());
        let boxes: Vec<_> = s.items.iter().map(|i| i.path.bounding_box()).collect();
        assert!(boxes.iter().any(|b| (b.x0 - 10.0).abs() < 1e-3 && (b.width() - 10.0).abs() < 1e-3), "{boxes:?}");
    }

    #[test]
    fn a_pattern_tile_keeps_the_rectangle_origin() {
        let s = svg(
            "<defs><pattern id='p' x='4' y='4' width='10' height='10' patternUnits='userSpaceOnUse'><rect width='4' height='4' fill='black'/></pattern></defs><rect width='20' height='20' fill='url(#p)'/>",
        );
        let boxes: Vec<_> = s.items.iter().map(|i| i.path.bounding_box()).collect();
        assert!(boxes.iter().any(|b| (b.x0 - 4.0).abs() < 1e-3), "a tile sits at the pattern's x: {boxes:?}");
    }

    #[test]
    fn a_pattern_tile_that_would_blow_the_segment_budget_is_reported() {
        let mut d = String::from("M0 0");
        for i in 0..2000 {
            d.push_str(if i % 2 == 0 { " l1 0" } else { " l0 1" });
        }
        let src = format!(
            "<svg width='64' height='64' viewBox='0 0 64 64'><defs><pattern id='p' width='1' height='1' patternUnits='userSpaceOnUse'><path d='{d}' fill='black'/></pattern></defs><rect width='64' height='64' fill='url(#p)'/></svg>"
        );
        let s = parse(src.as_bytes()).expect("reads");
        assert!(s.skipped.patterns, "4096 cells of a 2000-segment tile exceed the budget");
    }

    #[test]
    fn a_pattern_tile_keeps_its_own_clip() {
        let s = svg(
            "<defs><clipPath id='c'><rect width='4' height='10'/></clipPath><pattern id='p' width='10' height='10' patternUnits='userSpaceOnUse'><rect width='10' height='10' fill='red' clip-path='url(#c)'/></pattern></defs><rect width='10' height='10' fill='url(#p)'/>",
        );
        assert!(!s.skipped.any());
        let clips = &s.items[0].clips;
        assert!(clips.iter().any(|c| (c.path.bounding_box().width() - 4.0).abs() < 1e-3), "the tile's own clip survives: {clips:?}");
    }

    #[test]
    fn a_pattern_tile_gradient_moves_with_each_copy() {
        let s = svg(
            "<defs><linearGradient id='g' x1='0' y1='0' x2='4' y2='0' gradientUnits='userSpaceOnUse'><stop stop-color='#000000'/><stop offset='1' stop-color='#ffffff'/></linearGradient><pattern id='p' width='4' height='4' patternUnits='userSpaceOnUse'><rect width='4' height='4' fill='url(#g)'/></pattern></defs><rect width='8' height='8' fill='url(#p)'/>",
        );
        let starts: Vec<u32> = s
            .items
            .iter()
            .filter_map(|i| match &i.fill {
                Some(Paint::Gradient(g)) => {
                    let p = g.transform * kurbo::Point::ZERO;
                    Some((p.x * 100.0).round() as u32)
                }
                _ => None,
            })
            .collect();
        assert!(starts.len() >= 2, "{starts:?}");
        assert!(starts.iter().any(|&x| x != starts[0]), "the copies carry different gradients: {starts:?}");
    }

    #[test]
    fn a_stroke_keeps_its_miter_limit() {
        let s = svg("<path d='M0 0 L10 0 L10 10' fill='none' stroke='black' stroke-width='2' stroke-miterlimit='8'/>");
        let (_, pen) = s.items[0].stroke.as_ref().expect("stroked");
        assert!((pen.miter_limit - 8.0).abs() < 1e-6, "{}", pen.miter_limit);
    }

    #[test]
    fn a_picture_the_mapping_skips_composes_through_the_shared_rasterizer() {
        let filtered = b"<svg width='40' height='40' viewBox='0 0 40 40'><defs><filter id='f'><feGaussianBlur stdDeviation='3'/></filter></defs><rect x='10' y='10' width='20' height='20' fill='#ff0000' filter='url(#f)'/></svg>";
        let s = parse(filtered).expect("reads");
        assert!(s.skipped.filters, "the vector mapping cannot draw a filter");
        let img = rasterize(filtered, 40, 40).expect("the rasterizer can");
        assert_eq!(img.dimensions(), (40, 40));
        assert!(img.get_pixel(20, 20)[3] > 0 && img.get_pixel(20, 20)[0] > 100, "{:?}", img.get_pixel(20, 20));
        assert_eq!(rasterize(b"not xml", 10, 10), None);
    }

    #[test]
    fn sniffing_accepts_svg_svgz_and_prefixed_roots() {
        assert!(is_svg(b"\xEF\xBB\xBF<?xml version='1.0'?><svg xmlns='http://www.w3.org/2000/svg'/>"));
        assert!(is_svg(b"  <SVG viewBox='0 0 1 1'/>"));
        assert!(is_svg(b"<s:svg xmlns:s='http://www.w3.org/2000/svg'><s:rect width='1' height='1'/></s:svg>"));
        assert!(is_svg(b"\x1f\x8b\x08\x00"), "gzip: an SVGZ, decided after unpacking");
        assert!(!is_svg(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_svg(b"<svga viewBox='0 0 1 1'/>"));
    }

    #[test]
    fn broken_documents_read_as_nothing() {
        assert!(parse(b"<svg").is_none());
        assert!(parse(b"not xml").is_none());
    }

    #[test]
    fn a_gradient_follows_its_shape_transform() {
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><defs><linearGradient id='g' gradientUnits='userSpaceOnUse' x1='0' y1='0' x2='10' y2='0'><stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/></linearGradient></defs><g transform='translate(50 0)'><rect width='10' height='10' fill='url(#g)'/></g></svg>",
        )
        .expect("reads");
        let Some(Paint::Gradient(g)) = &s.items[0].fill else { panic!("a gradient fill") };
        let p0 = g.transform * kurbo::Point::new(0.0, 0.0);
        let p1 = g.transform * kurbo::Point::new(10.0, 0.0);
        assert!((p0.x - 50.0).abs() < 1e-3 && (p1.x - 60.0).abs() < 1e-3, "the gradient sits in its group: {p0:?} {p1:?}");
    }

    #[test]
    fn a_pattern_in_a_transformed_group_moves_and_scales_its_stroke() {
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><defs><pattern id='p' width='10' height='10' patternUnits='userSpaceOnUse'><rect width='10' height='10' fill='#00ff00'/><path d='M0 0 L10 0' stroke='#000000' stroke-width='1'/></pattern></defs><g transform='translate(20 0) scale(2)'><rect width='10' height='10' fill='url(#p)'/></g></svg>",
        )
        .expect("reads");
        let tile = s.items.iter().find(|i| i.fill.is_some()).expect("a tile");
        let b = tile.path.bounding_box();
        assert!((b.x0 - 20.0).abs() < 1e-3 && (b.width() - 20.0).abs() < 1e-3, "the tile follows the group: {b:?}");
        let pen = s.items.iter().find_map(|i| i.stroke.as_ref().map(|(_, p)| p)).expect("a stroked tile item");
        assert!((pen.width - 2.0).abs() < 1e-6, "the stroke scales with the tile: {}", pen.width);
    }

    #[test]
    fn an_absurd_pattern_scale_is_reported_not_a_panic() {
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><defs><pattern id='p' width='0.00000001' height='0.00000001' patternUnits='userSpaceOnUse' patternTransform='scale(0.000000000001)'><rect width='1' height='1' fill='#000000'/></pattern></defs><rect width='10' height='10' fill='url(#p)'/></svg>",
        )
        .expect("reads");
        assert!(s.skipped.patterns, "too many cells is left to the rasterizer");
    }

    #[test]
    fn a_flat_use_chain_beyond_the_tree_depth_is_refused() {
        let mut doc = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><defs><rect id='r0' width='1' height='1'/>");
        for i in 1..=20 {
            doc.push_str(&format!("<g id='r{i}'><use href='#r{}'/></g>", i - 1));
        }
        doc.push_str("</defs><use href='#r20'/></svg>");
        assert!(parse(doc.as_bytes()).is_none(), "a 21-level use chain exceeds the tree depth");
    }

    #[test]
    fn a_clip_beyond_the_coordinate_bound_is_reported() {
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><defs><clipPath id='c'><rect width='10' height='10' transform='scale(1000000)'/></clipPath></defs><g clip-path='url(#c)'><rect width='10' height='10'/></g></svg>",
        )
        .expect("reads");
        assert!(s.skipped.clips, "an oversized clip is left to the rasterizer");
        assert!(s.items[0].clips.is_empty(), "the oversized clip is not applied");
    }

    #[test]
    fn a_view_box_scaled_shape_is_kept() {
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100' viewBox='0 0 1000000 1000000'><rect width='1000000' height='1000000' fill='red'/></svg>",
        )
        .expect("reads");
        assert_eq!(s.items.len(), 1);
        assert!(!s.skipped.limits, "the transformed rectangle fits the bounds");
        let b = s.items[0].path.bounding_box();
        assert!((b.width() - 100.0).abs() < 1e-3, "{b:?}");
    }

    #[test]
    fn a_non_uniform_stroke_is_left_to_the_rasterizer() {
        let s = parse(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><path d='M0 0 L25 0' transform='scale(4 1)' stroke='black' stroke-width='4' fill='none'/></svg>",
        )
        .expect("reads");
        assert!(s.skipped.strokes, "a non-uniform stroke transform is reported");
        assert!(s.items.iter().all(|i| i.stroke.is_none()), "no stroke is drawn at the wrong width");
    }

    #[test]
    fn gradient_stops_are_bounded_across_shapes() {
        let mut doc = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><defs><linearGradient id='g'>");
        for i in 0..20_000 {
            doc.push_str(&format!("<stop offset='{}' stop-color='red'/>", i as f64 / 20_000.0));
        }
        doc.push_str("</linearGradient></defs>");
        for _ in 0..60 {
            doc.push_str("<rect width='10' height='10' fill='url(#g)'/>");
        }
        doc.push_str("</svg>");
        let s = parse(doc.as_bytes()).expect("reads");
        assert!(s.skipped.limits, "stops beyond the budget are reported");
        assert!(s.items.len() < 60, "later shapes are left to the rasterizer: {}", s.items.len());
    }

    #[test]
    fn clip_work_is_charged_per_shape() {
        let mut d = String::from("M0 0");
        for _ in 0..20_000 {
            d.push_str(" l0.001 0");
        }
        let mut doc = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><defs><clipPath id='c'><path d='{d}'/></clipPath></defs><g clip-path='url(#c)'>"
        );
        for _ in 0..120 {
            doc.push_str("<rect width='10' height='10' fill='black'/>");
        }
        doc.push_str("</g></svg>");
        let s = parse(doc.as_bytes()).expect("reads");
        assert!(s.skipped.limits, "clip work across shapes is bounded");
        assert!(s.items.len() < 120, "later shapes are left to the rasterizer: {}", s.items.len());
    }

    #[test]
    fn dash_entries_are_bounded_across_shapes() {
        let dash = "1 ".repeat(500);
        let mut doc = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'>");
        for _ in 0..2100 {
            doc.push_str(&format!("<rect width='1' height='1' fill='none' stroke='black' stroke-dasharray='{}'/>", dash.trim()));
        }
        doc.push_str("</svg>");
        let s = parse(doc.as_bytes()).expect("reads");
        assert!(s.skipped.limits, "dash entries beyond the budget are reported");
        assert!(s.items.len() < 2100, "later shapes are left to the rasterizer: {}", s.items.len());
    }

    #[test]
    fn pattern_copy_dashes_are_bounded() {
        let dash = "1 ".repeat(500);
        let doc = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='63' height='63'><defs><pattern id='p' width='1' height='1' patternUnits='userSpaceOnUse'><path d='M0 0 L1 0' stroke='black' stroke-width='0.1' stroke-dasharray='{}'/></pattern></defs><rect width='63' height='63' fill='url(#p)'/></svg>",
            dash.trim()
        );
        let s = parse(doc.as_bytes()).expect("reads");
        assert!(s.skipped.limits, "pattern dash copies beyond the budget are reported");
        assert!(s.items.len() < 3969, "the pattern copies are not all emitted: {}", s.items.len());
    }
}
