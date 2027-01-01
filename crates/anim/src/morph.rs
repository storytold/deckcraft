//! Morph: matching shapes between two slides, interpolating their boxes and building the frames.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::{ColorRef, Fill, Geom, Presentation, Rgba, Shape, ShapeId, ShapeKind, Slide, Xfrm, walk};

use crate::clampf;
use crate::easing::smooth;

fn text_of(s: &Shape) -> String {
    s.text.as_ref().map(|t| t.text()).unwrap_or_default()
}

fn content_hash(s: &Shape) -> u64 {
    shape_hash(&content(s))
}

fn geom_hash(s: &Shape) -> u64 {
    shape_hash(&Shape { geom: Geom::default(), ..content(s) })
}

fn crop_hash(s: &Shape) -> u64 {
    shape_hash(&uncropped(s))
}

fn shape_hash(s: &Shape) -> u64 {
    let mut h = DefaultHasher::new();
    // `PartialEq` treats -0.0 and 0.0 as equal; Debug does not, so normalise it before hashing.
    format!("{s:?}").replace("-0.0", "0.0").hash(&mut h);
    h.finish()
}

fn outlined(s: &Shape) -> bool {
    matches!(s.kind, ShapeKind::Shape | ShapeKind::Picture { .. } | ShapeKind::Connector { .. })
}

fn picture(s: &Shape) -> bool {
    matches!(s.kind, ShapeKind::Picture { .. })
}

/// Pairs of (shape on `a`, shape on `b`) that Morph animates from one to the other: first by
/// `!!name` (forced match), then by exact name when the two are the same object, then by the same
/// kind and text, then by the same kind and preset geometry if neither carries text and they are
/// the same object. The same object means the same content, or a difference only in what Morph
/// interpolates (a geometry or a picture's crop): different text, pictures or kinds fade in place
/// unless the name starts with `!!` (#2467). A text box with neither a name nor its text on the
/// other slide stays unpaired and fades in place, as in PowerPoint (#119). Each shape is used
/// once; top-level shapes only (groups move whole).
///
/// Each pass compares a key of the two shapes, so the shapes of `b` are indexed by key once per
/// pass. A strict pass also indexes the exact content and the two properties Morph can interpolate,
/// so a candidate that differs in anything else never shares a queue; matching stays linear.
pub fn morph_pairs(a: &Slide, b: &Slide) -> Vec<(ShapeId, ShapeId)> {
    let mut pairs: Vec<(ShapeId, ShapeId)> = Vec::new();
    let mut used_a = vec![false; a.shapes.len()];
    let mut used_b = vec![false; b.shapes.len()];
    // Each shape's text, worked out once rather than inside every comparison.
    let text_a: Vec<String> = a.shapes.iter().map(text_of).collect();
    let text_b: Vec<String> = b.shapes.iter().map(text_of).collect();
    let forced = |s: &Shape, _: &str| (s.name.starts_with("!!")).then(|| MorphKey::Name(s.name.clone()));
    let named = |s: &Shape, _: &str| (!s.name.is_empty()).then(|| MorphKey::Name(s.name.clone()));
    let same_text = |s: &Shape, t: &str| (!t.trim().is_empty()).then(|| MorphKey::Text(s.kind_name(), t.to_string()));
    let same_geom = |s: &Shape, t: &str| match s.geom.preset_name() {
        Some(g) if t.trim().is_empty() => Some(MorphKey::Geom(s.kind_name(), g.to_string())),
        _ => None,
    };
    // Forced names pair anything; ordinary names and the geometry fallback pair only the same
    // object; the text pass keeps pairing shapes that share their text (#316).
    let passes: [(&dyn Fn(&Shape, &str) -> Option<MorphKey>, bool); 4] = [(&forced, false), (&named, true), (&same_text, false), (&same_geom, true)];
    for (key, strict) in passes {
        let mut index = MatchIndex::new(strict);
        for (j, sb) in b.shapes.iter().enumerate() {
            if used_b.get(j).copied().unwrap_or(true) {
                continue;
            }
            if let Some(k) = key(sb, text_b.get(j).map_or("", String::as_str)) {
                index.insert(k, j, sb);
            }
        }
        if index.is_empty() {
            continue;
        }
        for (i, sa) in a.shapes.iter().enumerate() {
            if used_a.get(i).copied().unwrap_or(true) {
                continue;
            }
            let Some(k) = key(sa, text_a.get(i).map_or("", String::as_str)) else { continue };
            let Some(j) = index.take(k, sa, b, &used_b) else { continue };
            let Some(sb) = b.shapes.get(j) else { continue };
            if let Some(u) = used_a.get_mut(i) {
                *u = true;
            }
            if let Some(u) = used_b.get_mut(j) {
                *u = true;
            }
            pairs.push((sa.id, sb.id));
        }
    }
    pairs
}

/// What one [`morph_pairs`] pass matches shapes on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MorphKey {
    Name(String),
    Text(&'static str, String),
    Geom(&'static str, String),
}

/// The indexed `b` shapes for one pass. A strict pass can pair exact content, a geometry-only
/// change or a crop-only change, so it keeps three queues; any other difference is a different
/// content hash and can never be scanned.
enum MatchIndex {
    Plain(HashMap<MorphKey, VecDeque<usize>>),
    Strict {
        exact: HashMap<(MorphKey, u64), VecDeque<usize>>,
        geom: HashMap<(MorphKey, u64), VecDeque<usize>>,
        crop: HashMap<(MorphKey, u64), VecDeque<usize>>,
    },
}

impl MatchIndex {
    fn new(strict: bool) -> Self {
        if strict { Self::Strict { exact: HashMap::new(), geom: HashMap::new(), crop: HashMap::new() } } else { Self::Plain(HashMap::new()) }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Plain(map) => map.is_empty(),
            Self::Strict { exact, geom, crop } => exact.is_empty() && geom.is_empty() && crop.is_empty(),
        }
    }

    fn insert(&mut self, k: MorphKey, j: usize, sb: &Shape) {
        match self {
            Self::Plain(map) => map.entry(k).or_default().push_back(j),
            Self::Strict { exact, geom, crop } => {
                exact.entry((k.clone(), content_hash(sb))).or_default().push_back(j);
                if outlined(sb) {
                    geom.entry((k.clone(), geom_hash(sb))).or_default().push_back(j);
                }
                if picture(sb) {
                    crop.entry((k, crop_hash(sb))).or_default().push_back(j);
                }
            }
        }
    }

    fn take(&mut self, k: MorphKey, sa: &Shape, b: &Slide, used: &[bool]) -> Option<usize> {
        match self {
            Self::Plain(map) => {
                let q = map.get_mut(&k)?;
                first_plain(q, used)
            }
            Self::Strict { exact, geom, crop } => {
                let exact_key = (k.clone(), content_hash(sa));
                let geom_key = outlined(sa).then(|| (k.clone(), geom_hash(sa)));
                let crop_key = picture(sa).then(|| (k.clone(), crop_hash(sa)));
                first(exact.get_mut(&exact_key), sa, b, used)
                    .into_iter()
                    .chain(geom_key.as_ref().and_then(|k| first(geom.get_mut(k), sa, b, used)))
                    .chain(crop_key.as_ref().and_then(|k| first(crop.get_mut(k), sa, b, used)))
                    .min()
            }
        }
    }
}

/// The first candidate in a hash bucket that is actually the same object. Candidates already used
/// by an earlier shape are popped from the front and skipped, so a sibling queue never rescans
/// them; incompatible candidates stay in place for another source or pass.
fn first(q: Option<&mut VecDeque<usize>>, sa: &Shape, b: &Slide, used: &[bool]) -> Option<usize> {
    let q = q?;
    while q.front().is_some_and(|&j| used.get(j).copied().unwrap_or(true)) {
        q.pop_front();
    }
    q.iter().copied().find(|&j| !used.get(j).copied().unwrap_or(true) && b.shapes.get(j).is_some_and(|sb| morph_match(sa, sb)))
}

/// The non-strict queues hold only matching keys, so the first unused candidate is the pick.
fn first_plain(q: &mut VecDeque<usize>, used: &[bool]) -> Option<usize> {
    while q.front().is_some_and(|&j| used.get(j).copied().unwrap_or(true)) {
        q.pop_front();
    }
    q.front().copied()
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    let v = a + (b - a) * t;
    if v.is_finite() {
        v
    } else if t < 0.5 {
        a
    } else {
        b
    }
}

/// Interpolate a box from `a` to `b` at `t` (0..1): position and size linearly, rotation along the
/// shortest way round; flips switch at the midpoint.
pub fn morph_xfrm(a: Xfrm, b: Xfrm, t: f64) -> Xfrm {
    let t = clampf(t, 0.0, 1.0, 0.0);
    if t >= 1.0 {
        return b;
    }
    if t <= 0.0 {
        return a;
    }
    let ra = if a.rot.is_finite() { a.rot } else { 0.0 };
    let rb = if b.rot.is_finite() { b.rot } else { 0.0 };
    let mut d = (rb - ra).rem_euclid(360.0);
    if d > 180.0 {
        d -= 360.0;
    }
    let rot = (ra + d * t).rem_euclid(360.0);
    let late = t >= 0.5;
    Xfrm {
        x: lerp(a.x, b.x, t),
        y: lerp(a.y, b.y, t),
        w: lerp(a.w, b.w, t),
        h: lerp(a.h, b.h, t),
        rot: if rot.is_finite() { rot } else { 0.0 },
        flip_h: if late { b.flip_h } else { a.flip_h },
        flip_v: if late { b.flip_v } else { a.flip_v },
    }
}

/// One frame of a Morph transition, ready for the renderer's `render_blend`: the backdrops of the
/// two slides cross-fade by [`MorphFrame::mix`], the shapes are drawn in order on top.
#[derive(Clone, Debug, Default)]
pub struct MorphFrame {
    /// Shapes with fresh ids, each flagged `true` when it comes from the old slide (it resolves
    /// its placeholder, theme and style against that slide).
    pub shapes: Vec<(Shape, bool)>,
    /// Opacity of the frame's shapes by id; shapes not listed are opaque.
    pub opacity: Vec<(ShapeId, f64)>,
    pub mix: f64,
    /// With the Words or Characters option: pairs of frame shapes whose texts morph by words or
    /// characters instead of cross-fading (the renderer's `TextMorph`).
    pub text: Vec<MorphText>,
    /// Frame shapes whose outline turns from another geometry into their own (the renderer's
    /// `PathMorph`).
    pub paths: Vec<MorphPath>,
}

/// A frame shape whose outline morphs from `from` (the old shape's geometry) into its own.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphPath {
    pub id: ShapeId,
    pub from: Geom,
    /// The boxes of the old and the new shape on their own slides.
    pub from_box: Xfrm,
    pub to_box: Xfrm,
}

/// Two frame shapes whose texts morph by words or characters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphText {
    /// Frame shape ids: from the old slide, from the new slide.
    pub old: ShapeId,
    pub new: ShapeId,
    /// The boxes of the two shapes on their own slides.
    pub from: Xfrm,
    pub to: Xfrm,
    pub chars: bool,
}

impl MorphFrame {
    /// Opacity of shape `id` of the frame.
    pub fn opacity_of(&self, id: ShapeId) -> f64 {
        self.opacity.iter().find(|(s, _)| *s == id).map(|(_, o)| *o).unwrap_or(1.0)
    }
}

fn mix_color(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let m = |x: u8, y: u8| clampf(lerp(x as f64, y as f64, t), 0.0, 255.0, 0.0).round() as u8;
    Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }
}

fn solid_color(ctx: Option<&Ctx>, s: &Shape) -> Option<Rgba> {
    let ctx = ctx?;
    match resolve::fill(ctx, s) {
        (Some(Fill::Solid { color }), ph) => Some(ctx.color(&color, ph)),
        _ => None,
    }
}

fn box_of(ctx: Option<&Ctx>, s: &Shape) -> Option<Xfrm> {
    match ctx {
        Some(c) => Some(resolve::xfrm(c, s)),
        None => s.xfrm,
    }
}

/// The content of a shape apart from what Morph interpolates (identity, box and fill).
fn content(s: &Shape) -> Shape {
    let mut c = Shape { id: ShapeId(0), name: String::new(), xfrm: None, fill: None, ..s.clone() };
    if matches!(c.kind, ShapeKind::Group { .. } | ShapeKind::Connector { .. }) {
        let mut ids = HashMap::new();
        let mut next = 0u32;
        normalize_ids(&mut c, &mut next, &mut ids, 0);
        remap_refs(&mut c, &ids, 0);
    }
    c
}

/// Gives a shape and its descendants deterministic ids in traversal order. `slide.duplicate`
/// reallocates every descendant id, so the duplicated group must compare equal to its source.
fn normalize_ids(s: &mut Shape, next: &mut u32, ids: &mut HashMap<ShapeId, ShapeId>, depth: u32) {
    if depth > 64 {
        return;
    }
    let old = s.id;
    let new = ShapeId(*next);
    *next += 1;
    ids.insert(old, new);
    s.id = new;
    if let ShapeKind::Group { children, .. } = &mut s.kind {
        for child in children {
            normalize_ids(child, next, ids, depth + 1);
        }
    }
}

/// Rewrites a connector's endpoints through the normalized id map; a reference outside the walked
/// subtree (an external shape) becomes `ShapeId(0)`, as `reid` would leave it outside this group.
fn remap_refs(s: &mut Shape, ids: &HashMap<ShapeId, ShapeId>, depth: u32) {
    if depth > 64 {
        return;
    }
    match &mut s.kind {
        ShapeKind::Group { children, .. } => {
            for child in children {
                remap_refs(child, ids, depth + 1);
            }
        }
        ShapeKind::Connector { start, end } => {
            if let Some((id, _)) = start {
                *id = ids.get(id).copied().unwrap_or(ShapeId(0));
            }
            if let Some((id, _)) = end {
                *id = ids.get(id).copied().unwrap_or(ShapeId(0));
            }
        }
        _ => {}
    }
}

/// Whether two shapes differ in their geometry only, and it is drawn as an outline (shapes,
/// pictures, connectors), so the outline can morph.
fn reshaped(a: &Shape, b: &Shape) -> bool {
    let outlined = |s: &Shape| matches!(s.kind, ShapeKind::Shape | ShapeKind::Picture { .. } | ShapeKind::Connector { .. });
    a.geom != b.geom && outlined(a) && outlined(b) && Shape { geom: Geom::default(), ..content(a) } == Shape { geom: Geom::default(), ..content(b) }
}

/// The content of a shape apart from what Morph interpolates, with a picture's crop left out.
fn uncropped(s: &Shape) -> Shape {
    let mut c = content(s);
    if let ShapeKind::Picture { fill } = &mut c.kind {
        fill.crop = [0.0; 4];
    }
    c
}

fn crop_of(s: &Shape) -> [f64; 4] {
    match &s.kind {
        ShapeKind::Picture { fill } => fill.crop,
        _ => [0.0; 4],
    }
}

/// Whether two pictures differ in their crop only (apart from box and fill), so the crop can morph.
fn recropped(a: &Shape, b: &Shape) -> bool {
    matches!(a.kind, ShapeKind::Picture { .. }) && crop_of(a) != crop_of(b) && uncropped(a) == uncropped(b)
}

/// Whether two shapes are the same object for Morph matching: their content matches, or differs
/// only in a property Morph interpolates (a geometry or a picture's crop). A different text,
/// picture or kind is another object; it fades in place unless its name starts with `!!` (#2467).
fn morph_match(a: &Shape, b: &Shape) -> bool {
    content(a) == content(b) || reshaped(a, b) || recropped(a, b)
}

/// The crop (left, top, right, bottom) of a picture morphing from box `xa` cropped by `ca` to box
/// `xb` cropped by `cb`, when its box is `x` at progress `t`: the whole image moves and scales
/// linearly between where it lies on either slide, and the crop is what of it `x` shows. Falls back
/// to blending the crops when a crop leaves nothing visible.
pub fn morph_crop(ca: [f64; 4], xa: Xfrm, cb: [f64; 4], xb: Xfrm, x: Xfrm, t: f64) -> [f64; 4] {
    // Along one axis: (box start, box size, crop before, crop after) → the crops at `t`.
    let axis = |(pa, sa, la, ha): (f64, f64, f64, f64), (pb, sb, lb, hb): (f64, f64, f64, f64), (p, s): (f64, f64)| {
        let (va, vb) = (1.0 - la - ha, 1.0 - lb - hb);
        if va <= 1e-6 || vb <= 1e-6 {
            return (lerp(la, lb, t), lerp(ha, hb, t));
        }
        // The whole image: its extent and start on either slide.
        let (ea, eb) = (sa / va, sb / vb);
        let e = lerp(ea, eb, t);
        if !e.is_finite() || e.abs() <= 1e-9 {
            return (lerp(la, lb, t), lerp(ha, hb, t));
        }
        let o = lerp(pa - la * ea, pb - lb * eb, t);
        let lo = (p - o) / e;
        (lo, 1.0 - lo - s / e)
    };
    let (l, r) = axis((xa.x, xa.w, ca[0], ca[2]), (xb.x, xb.w, cb[0], cb[2]), (x.x, x.w));
    let (tp, bt) = axis((xa.y, xa.h, ca[1], ca[3]), (xb.y, xb.h, cb[1], cb[3]), (x.y, x.h));
    let c = [l, tp, r, bt];
    if c.iter().all(|v| v.is_finite()) { c } else { cb }
}

/// The recording clocks that filter the ink of the two slides a morph blends: the outgoing
/// slide's own cutoff and the incoming slide's, in ms from each slide's entry. `None` draws the
/// whole ink layer of that slide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InkCutoffs {
    /// The outgoing slide's cutoff.
    pub old_ms: Option<u32>,
    /// The incoming slide's cutoff.
    pub new_ms: Option<u32>,
}

impl InkCutoffs {
    /// Whether the stroke stamped at `at_ms` is on the slide at the cutoff `until`. A stroke
    /// without a timestamp was drawn in the editor: it has no timeline and is always visible.
    fn shows(at_ms: Option<u32>, until: Option<u32>) -> bool {
        match (at_ms, until) {
            (Some(at), Some(until)) => at <= until,
            _ => true,
        }
    }
}

/// Whether `s` is or contains recorded ink.
fn has_ink(s: &Shape) -> bool {
    match &s.kind {
        ShapeKind::Ink { .. } => true,
        ShapeKind::Group { children, .. } => children.iter().any(has_ink),
        _ => false,
    }
}

/// The fragment of a group with the given children: the group's own box and child mapping, the
/// children of one side. `template` carries no children of its own, so a fragment clones only the
/// group's own fields and never the complete original child list.
fn group_fragment(template: &Shape, children: Vec<Shape>) -> Shape {
    let mut fragment = template.clone();
    if let ShapeKind::Group { children: slot, .. } = &mut fragment.kind {
        *slot = children;
    }
    fragment
}

/// An identical ink shape's strokes split between the two recording clocks, in their original
/// paint order: consecutive strokes drawn by the same side share a fragment. A stroke visible
/// under both clocks is carried once by the incoming copy; one only the outgoing clock shows stays
/// with the outgoing copy.
fn split_ink_fragments(old: &Shape, new: &Shape, ink: InkCutoffs) -> Vec<(Shape, bool)> {
    let (ShapeKind::Ink { strokes: os }, ShapeKind::Ink { strokes: ns }) = (&old.kind, &new.kind) else {
        return Vec::new();
    };
    // Stroke-free templates of both sides, cloned once per fragment: a fragment must not clone
    // the complete stroke vectors only to discard them.
    let bare = |s: &Shape| {
        let mut template = s.clone();
        if let ShapeKind::Ink { strokes } = &mut template.kind {
            strokes.clear();
        }
        template
    };
    let (old_template, new_template) = (bare(old), bare(new));
    let mut frags: Vec<(Shape, bool)> = Vec::new();
    let mut run: Vec<deckcraft_model::InkStroke> = Vec::new();
    let mut side = false;
    let push_run = |frags: &mut Vec<(Shape, bool)>, run: &mut Vec<deckcraft_model::InkStroke>, side: bool| {
        if run.is_empty() {
            return;
        }
        let mut shape = if side { old_template.clone() } else { new_template.clone() };
        if let ShapeKind::Ink { strokes } = &mut shape.kind {
            *strokes = std::mem::take(run);
        }
        frags.push((shape, side));
    };
    for (o, n) in os.iter().zip(ns.iter()) {
        let incoming = InkCutoffs::shows(n.at_ms, ink.new_ms);
        let outgoing = !incoming && InkCutoffs::shows(o.at_ms, ink.old_ms);
        if !incoming && !outgoing {
            continue;
        }
        if !run.is_empty() && side != outgoing {
            push_run(&mut frags, &mut run, side);
        }
        side = outgoing;
        run.push(if outgoing { o.clone() } else { n.clone() });
    }
    push_run(&mut frags, &mut run, side);
    frags
}

/// The fragments of a paired group after the ink split: each fragment keeps the group's box and
/// child mapping and holds the children of one side, and the fragments together keep the
/// original child order, so the painter draws the group as it did. A stroke visible under both
/// clocks stays in the incoming fragment only, so it is drawn once.
fn split_group(old: &Shape, new: &Shape, ink: InkCutoffs) -> Vec<(Shape, bool)> {
    let (ShapeKind::Group { children: oc, .. }, ShapeKind::Group { children: nc, .. }) = (&old.kind, &new.kind) else {
        return vec![(new.clone(), false)];
    };
    // Child-free templates of both sides, cloned once per fragment: building a fragment must not
    // deep-clone the complete original child list only to discard it again.
    let bare = |s: &Shape| {
        let mut template = s.clone();
        if let ShapeKind::Group { children, .. } = &mut template.kind {
            children.clear();
        }
        template
    };
    let (old_template, new_template) = (bare(old), bare(new));
    let mut frags: Vec<(Shape, bool)> = Vec::new();
    let mut side = false;
    let mut children: Vec<Shape> = Vec::new();
    let mut open = false;
    // Close the fragment being built and start one of the given side.
    macro_rules! start_fragment {
        ($side:expr) => {{
            if open {
                let template = if side { &old_template } else { &new_template };
                frags.push((group_fragment(template, std::mem::take(&mut children)), side));
            }
            side = $side;
            open = true;
        }};
    }
    for (o, n) in oc.iter().zip(nc.iter()) {
        match (&o.kind, &n.kind) {
            (ShapeKind::Ink { .. }, ShapeKind::Ink { .. }) => {
                for (child, is_old) in split_ink_fragments(o, n, ink) {
                    if !open || side != is_old {
                        start_fragment!(is_old);
                    }
                    children.push(child);
                }
            }
            (ShapeKind::Group { .. }, ShapeKind::Group { .. }) => {
                for (frag, is_old) in split_group(o, n, ink) {
                    if !open || side != is_old {
                        start_fragment!(is_old);
                    }
                    children.push(frag);
                }
            }
            _ => {
                if !open || side {
                    start_fragment!(false);
                }
                children.push(n.clone());
            }
        }
    }
    if open {
        let template = if side { &old_template } else { &new_template };
        frags.push((group_fragment(template, children), side));
    }
    // A shadowed group split into fragments still casts one shadow, from every visible child of
    // all its fragments together and below all of them: a carrier before the fragments paints
    // that shadow, and the fragments keep only their own children (and fill).
    let has_shadow = new_template.effects.as_ref().is_some_and(|e| e.outer_shadow.is_some());
    if frags.len() > 1 && has_shadow {
        let mut carrier = new_template.clone();
        let mut casters = Vec::new();
        for (frag, _) in &frags {
            if let ShapeKind::Group { children, .. } = &frag.kind {
                for c in children.iter().filter(|c| !c.shadow_only) {
                    let mut c = c.clone();
                    // A nested carrier beside its visible fragments would cast the same children
                    // twice in an ancestor's shadow pass; keep the carriers in the fragments only.
                    strip_shadow_carriers(&mut c, 0);
                    // The fragments already hold only the strokes their clock shows: the carrier
                    // casts them all, whatever clock it is resolved under.
                    clear_ink_clock(&mut c);
                    casters.push(c);
                }
            }
        }
        if let ShapeKind::Group { children, .. } = &mut carrier.kind {
            *children = casters;
        }
        carrier.shadow_only = true;
        for (frag, _) in &mut frags {
            if let Some(e) = &mut frag.effects {
                e.outer_shadow = None;
                if e.is_empty() {
                    frag.effects = None;
                }
            }
        }
        let side = frags[0].1;
        frags.insert(0, (carrier, side));
    }
    frags
}

/// Remove shadow carriers below `s`, so a carrier copy casts the visible children once.
fn strip_shadow_carriers(s: &mut Shape, depth: usize) {
    if depth > 64 {
        return;
    }
    if let ShapeKind::Group { children, .. } = &mut s.kind {
        children.retain(|c| !c.shadow_only);
        for c in children {
            strip_shadow_carriers(c, depth + 1);
        }
    }
}

/// Drop the recording clock of the ink in `s` and below, so a shadow silhouette draws every
/// stroke it holds.
fn clear_ink_clock(s: &mut Shape) {
    match &mut s.kind {
        ShapeKind::Ink { strokes } => {
            for stroke in strokes {
                stroke.at_ms = None;
            }
        }
        ShapeKind::Group { children, .. } => {
            for c in children {
                clear_ink_clock(c);
            }
        }
        _ => {}
    }
}

/// Morph frame from slide `a` to slide `b` at progress `t` (0..1, eased here). Paired shapes
/// ([`morph_pairs`]) move along [`morph_xfrm`]; when they differ only in solid fill colour the
/// colour blends, when pictures differ only in crop the crop morphs ([`morph_crop`]), when only
/// in geometry (and fill colour) the outline morphs ([`MorphFrame::paths`]),
/// otherwise the new shape fades in under the fading old one on the same moving
/// box; with the transition option `words` or `characters` their texts are listed in
/// [`MorphFrame::text`] to morph word by word or character by character. Unpaired shapes of `a` fade out, unpaired shapes of `b` fade in, and shapes of `b` for
/// which `hidden_b` is true (entrance animations, hidden media) stay out of the frame.
pub fn morph_frame(pres: &Presentation, a: &Slide, b: &Slide, t: f64, hidden_b: &dyn Fn(ShapeId) -> bool, ink: InkCutoffs) -> MorphFrame {
    let s = smooth(clampf(t, 0.0, 1.0, 0.0));
    let ca = Ctx::for_slide(pres, a);
    let cb = Ctx::for_slide(pres, b);
    let pairs: Vec<(ShapeId, ShapeId)> = morph_pairs(a, b).into_iter().filter(|(_, ib)| !hidden_b(*ib)).collect();
    let mut next = 1u32;
    walk(&a.shapes, &mut |x, _| next = next.max(x.id.0.saturating_add(1)));
    walk(&b.shapes, &mut |x, _| next = next.max(x.id.0.saturating_add(1)));
    let mut f = MorphFrame { mix: s, ..Default::default() };
    let by = b.transition.as_ref().map(|tr| tr.option.as_str()).unwrap_or("");
    let (by_text, chars) = (by == "words" || by == "characters", by == "characters");
    let has_text = |x: &Shape| x.text.as_ref().is_some_and(|t| !t.is_empty()) && !matches!(x.kind, ShapeKind::Group { .. } | ShapeKind::Table(_));
    let mut text = Vec::new();
    let mut paths = Vec::new();
    let mut push = |mut sh: Shape, old: bool, op: f64| {
        let id = ShapeId(next);
        sh.id = id;
        next = next.saturating_add(1);
        if op < 1.0 {
            f.opacity.push((id, op));
        }
        f.shapes.push((sh, old));
        id
    };
    // Lookups by id, built once (the first shape or pair with an id wins, as a search would).
    let paired_a: HashSet<ShapeId> = pairs.iter().map(|(ia, _)| *ia).collect();
    let mut partner: HashMap<ShapeId, ShapeId> = HashMap::with_capacity(pairs.len());
    for (ia, ib) in &pairs {
        partner.entry(*ib).or_insert(*ia);
    }
    let mut a_by_id: HashMap<ShapeId, &Shape> = HashMap::with_capacity(a.shapes.len());
    for x in &a.shapes {
        a_by_id.entry(x.id).or_insert(x);
    }
    for sa in &a.shapes {
        if !paired_a.contains(&sa.id) {
            push(sa.clone(), true, 1.0 - s);
        }
    }
    for sb in &b.shapes {
        let pair = partner.get(&sb.id).and_then(|ia| a_by_id.get(ia).copied());
        let Some(sa) = pair else {
            if !hidden_b(sb.id) {
                push(sb.clone(), false, s);
            }
            continue;
        };
        if matches!(sa.kind, ShapeKind::Ink { .. }) && matches!(sb.kind, ShapeKind::Ink { .. }) {
            // Identical ink is one drawing: the outgoing and the incoming copy differ only in the
            // recording clock that filters them. A stroke visible under both clocks is drawn
            // once, by the outgoing copy; a stroke only the outgoing clock shows stays with it,
            // and one only the incoming clock shows stays with the incoming copy.
            if content(sa) == content(sb) {
                // Emit each stroke in its original paint order: a shared stroke stays with the
                // incoming copy, an outgoing-only stroke with the outgoing copy, and consecutive
                // strokes of one side share a fragment.
                for (fragment, is_old) in split_ink_fragments(sa, sb, ink) {
                    push(fragment, is_old, 1.0);
                }
            } else {
                push(sa.clone(), true, 1.0 - s);
                push(sb.clone(), false, s);
            }
            continue;
        }
        let (xa, xb) = (box_of(ca.as_ref(), sa), box_of(cb.as_ref(), sb));
        let x = match (xa, xb) {
            (Some(xa), Some(xb)) => Some(morph_xfrm(xa, xb, s)),
            (_, xb) => xb,
        };
        let reshape = reshaped(sa, sb);
        let recrop = recropped(sa, sb);
        // An identical group on a duplicated slide (every descendant has a new id) keeps its
        // ordinary children drawn once, but its recorded ink is filtered by each slide's clock:
        // the outgoing copy carries the strokes only its clock shows, the incoming copy the rest.
        if content(sa) == content(sb) && has_ink(sa) {
            // The group is split into fragments in its original child order, so the rectangle
            // under the ink keeps its place: the ink is drawn where the group drew it.
            let fill = match (solid_color(ca.as_ref(), sa), solid_color(cb.as_ref(), sb)) {
                (Some(fa), Some(fb)) if fa != fb => Some(Fill::solid(ColorRef::rgb(mix_color(fa, fb, s)))),
                _ => sb.fill.clone(),
            };
            for (fragment, is_old) in split_group(sa, sb, ink) {
                // Every fragment keeps the group's blended fill: the renderer inherits a group's
                // fill into its children (`Fill::Group`/`None`); it paints no separate background
                // once, so clearing it on later fragments drops the inherited child paint.
                let m = Shape { xfrm: x, fill: fill.clone(), ..fragment };
                push(m, is_old, 1.0);
            }
            continue;
        }
        if reshape || recrop || content(sa) == content(sb) {
            let mut m = Shape { xfrm: x, ..sb.clone() };
            if recrop && let ShapeKind::Picture { fill } = &mut m.kind {
                fill.crop = match (xa, xb, x) {
                    (Some(xa), Some(xb), Some(x)) => morph_crop(crop_of(sa), xa, crop_of(sb), xb, x, s),
                    _ => {
                        let (ca, cb) = (crop_of(sa), crop_of(sb));
                        [lerp(ca[0], cb[0], s), lerp(ca[1], cb[1], s), lerp(ca[2], cb[2], s), lerp(ca[3], cb[3], s)]
                    }
                };
            }
            if let (Some(fa), Some(fb)) = (solid_color(ca.as_ref(), sa), solid_color(cb.as_ref(), sb))
                && fa != fb
            {
                m.fill = Some(Fill::solid(ColorRef::rgb(mix_color(fa, fb, s))));
            }
            let id = push(m, false, 1.0);
            if reshape && let (Some(from_box), Some(to_box)) = (xa, xb) {
                paths.push(MorphPath { id, from: sa.geom.clone(), from_box, to_box });
            }
        } else {
            let new = push(Shape { xfrm: x, ..sb.clone() }, false, s);
            let old = push(Shape { xfrm: x, ..sa.clone() }, true, 1.0 - s);
            // The same text in shapes that differ otherwise (a title slide's centred title and a
            // content slide's title: other placeholder, size, alignment) moves and resizes word
            // by word even with the Objects option, as PowerPoint does, instead of cross-fading.
            let same_text = text_of(sa).trim() == text_of(sb).trim();
            if (by_text || same_text)
                && has_text(sa)
                && has_text(sb)
                && let (Some(from), Some(to)) = (box_of(ca.as_ref(), sa), box_of(cb.as_ref(), sb))
            {
                text.push(MorphText { old, new, from, to, chars });
            }
        }
    }
    f.text = text;
    f.paths = paths;
    f
}
