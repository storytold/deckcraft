//! Morph: matching shapes between two slides, interpolating their boxes and building the frames.

use std::borrow::Cow;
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
    canonical_signed_zero(&format!("{s:?}")).hash(&mut h);
    h.finish()
}

/// Canonicalize a standalone numeric -0.0 in derived Debug output. Quoted
/// strings and chars may contain the same bytes, including after an escape.
fn canonical_signed_zero(debug: &str) -> Cow<'_, str> {
    if !debug.contains("-0.0") {
        return Cow::Borrowed(debug);
    }

    let bytes = debug.as_bytes();
    let continues_token = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.');
    let mut quote = None;
    let mut escaped = false;
    let mut canonical = None;
    let mut copied_through = 0;

    for (index, &byte) in bytes.iter().enumerate() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == delimiter {
                quote = None;
            }
            continue;
        }
        if matches!(byte, b'"' | b'\'') {
            quote = Some(byte);
            continue;
        }
        if byte == b'-'
            && bytes[index..].starts_with(b"-0.0")
            && !index.checked_sub(1).is_some_and(|previous| continues_token(bytes[previous]))
            && !bytes.get(index + 4).copied().is_some_and(continues_token)
        {
            let canonical = canonical.get_or_insert_with(|| String::with_capacity(debug.len()));
            canonical.push_str(&debug[copied_through..index]);
            copied_through = index + 1;
        }
    }

    match canonical {
        Some(mut value) => {
            value.push_str(&debug[copied_through..]);
            Cow::Owned(value)
        }
        None => Cow::Borrowed(debug),
    }
}

fn outlined(s: &Shape) -> bool {
    matches!(s.kind, ShapeKind::Shape | ShapeKind::Picture { .. } | ShapeKind::Connector { .. })
}

fn picture(s: &Shape) -> bool {
    matches!(s.kind, ShapeKind::Picture { .. })
}

/// Pairs shapes on `a` and `b` for Morph animation. Forced-name matches are attempted first and
/// can pair any shapes. Subsequent indexed passes compare exact names, same-kind text, and
/// same-kind preset geometry. Strict passes also index exact content, geometry-only changes, and
/// picture-crop-only changes. Different text, pictures, or kinds fade in place unless the name
/// starts with `!!` (#2467). A text box with neither a name nor its text on the other slide stays
/// unpaired and fades in place, as in PowerPoint (#119). Each shape is used once, and only
/// top-level shapes are paired (groups move whole).
///
/// After those passes, a named presentation fallback can pair shapes and groups whose normalized
/// payload and child order match despite presentation changes. Connector attachments are
/// normalized by traversal position for internal targets and by established shape pairs for
/// external targets, then compared structurally in order. Hashes select candidate buckets, while
/// structural equality decides whether signatures match. Hash collisions can add candidate
/// comparisons, so these indexes do not imply an unconditional complexity bound.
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
    let passes: [(&dyn Fn(&Shape, &str) -> Option<MorphKey>, bool); 3] = [(&named, true), (&same_text, false), (&same_geom, true)];
    let run_pass = |key: &dyn Fn(&Shape, &str) -> Option<MorphKey>,
                    strict,
                    scope: MatchScope<'_>,
                    used_a: &mut [bool],
                    used_b: &mut [bool],
                    pairs: &mut Vec<_>| {
        let mut index = MatchIndex::new(strict);
        for (j, sb) in b.shapes.iter().enumerate() {
            if used_b.get(j).copied().unwrap_or(true) {
                continue;
            }
            if let Some(attachment) = scope.attachment(sb, false)
                && let Some(k) = key(sb, text_b.get(j).map_or("", String::as_str))
            {
                index.insert(k, attachment, j, sb);
            }
        }
        if index.is_empty() {
            return;
        }
        // Connectors with an exact endpoint match go first, so a connector with an unsupported
        // endpoint cannot take the candidate that one of them is waiting for.
        for exact_only in [true, false] {
            for (i, sa) in a.shapes.iter().enumerate() {
                if used_a.get(i).copied().unwrap_or(true) {
                    continue;
                }
                let Some(attachment) = scope.attachment(sa, true) else { continue };
                if exact_only && !matches!(attachment, Attachment::Ends(_)) {
                    continue;
                }
                let Some(k) = key(sa, text_a.get(i).map_or("", String::as_str)) else { continue };
                let Some(j) = index.take(k, attachment, exact_only, sa, b, used_b) else { continue };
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
    };
    run_pass(&forced, false, MatchScope::Forced, &mut used_a, &mut used_b, &mut pairs);
    for (key, strict) in passes {
        run_pass(key, strict, MatchScope::Shapes, &mut used_a, &mut used_b, &mut pairs);
    }
    // After exact matches, pair named objects whose presentation alone changed.
    // The frame builder already moves and cross-fades differing content in the shared box.
    let mut counts_a = HashMap::new();
    let mut counts_b = HashMap::new();
    walk(&a.shapes, &mut |s, _| *counts_a.entry(s.id).or_insert(0usize) += 1);
    walk(&b.shapes, &mut |s, _| *counts_b.entry(s.id).or_insert(0usize) += 1);
    let unique_roots = |slide: &Slide| {
        let mut names = HashMap::new();
        for s in slide.shapes.iter().filter(|s| !connector(s) && !s.name.is_empty()) {
            *names.entry((s.kind_name(), s.name.clone())).or_insert(0usize) += 1;
        }
        slide
            .shapes
            .iter()
            .filter(|s| !connector(s) && !s.name.is_empty() && names.get(&(s.kind_name(), s.name.clone())) == Some(&1))
            .map(|s| (s.id, (s.kind_name(), s.name.clone())))
            .collect::<HashMap<_, _>>()
    };
    let roots_a = unique_roots(a);
    let roots_b = unique_roots(b);
    let mut external_a = HashMap::new();
    let mut external_b = HashMap::new();
    for &(from, to) in &pairs {
        if counts_a.get(&from) == Some(&1) && counts_b.get(&to) == Some(&1) && roots_a.get(&from).is_some_and(|key| roots_b.get(&to) == Some(key)) {
            external_a.insert(from, from);
            external_b.insert(to, from);
        }
    }
    // Ordinary targets can themselves require presentation matching. Pair them first so a
    // group can reference them regardless of slide order. Newly paired groups never become
    // external targets here, preventing cycles and order-dependent group matching.
    for groups in [false, true] {
        let mut presentation: HashMap<(String, u64), Vec<(PresentationSignature, VecDeque<usize>)>> = HashMap::new();
        for (j, shape) in b.shapes.iter().enumerate() {
            if !used_b[j]
                && !shape.name.is_empty()
                && !connector(shape)
                && matches!(shape.kind, ShapeKind::Group { .. }) == groups
                && let Some(signature) = presentation_signature(shape, &counts_b, &external_b)
            {
                let bucket = presentation.entry((shape.name.clone(), signature.hash)).or_default();
                if let Some((_, queue)) = bucket.iter_mut().find(|(candidate, _)| candidate == &signature) {
                    queue.push_back(j);
                } else {
                    bucket.push((signature, VecDeque::from([j])));
                }
            }
        }
        for (i, shape) in a.shapes.iter().enumerate() {
            if used_a[i] || shape.name.is_empty() || connector(shape) || matches!(shape.kind, ShapeKind::Group { .. }) != groups {
                continue;
            }
            let Some(signature) = presentation_signature(shape, &counts_a, &external_a) else { continue };
            let Some(bucket) = presentation.get_mut(&(shape.name.clone(), signature.hash)) else { continue };
            let Some((_, queue)) = bucket.iter_mut().find(|(candidate, _)| candidate == &signature) else { continue };
            if let Some(j) = first_plain(queue, &used_b) {
                used_a[i] = true;
                used_b[j] = true;
                let (from, to) = (shape.id, b.shapes[j].id);
                pairs.push((from, to));
                if !groups
                    && counts_a.get(&from) == Some(&1)
                    && counts_b.get(&to) == Some(&1)
                    && roots_a.get(&from).is_some_and(|key| roots_b.get(&to) == Some(key))
                {
                    external_a.insert(from, from);
                    external_b.insert(to, from);
                }
            }
        }
    }
    if a.shapes.iter().any(connector) && b.shapes.iter().any(connector) {
        let mut a_targets = connector_targets(a);
        let mut b_targets = connector_targets(b);
        for &(from, to) in &pairs {
            if let (Some(a_target), Some(b_target)) = (a_targets.get_mut(&from), b_targets.get_mut(&to)) {
                *a_target = Some(from);
                *b_target = Some(from);
            }
        }
        // An edited shape (new text, outline or effects) has no partner, but a connector glued to
        // it is not reattached: shapes left over on both slides still correspond when they share
        // their kind and name. They are not paired for morphing, only as connector endpoints.
        let mut leftovers: HashMap<(&'static str, &str), VecDeque<ShapeId>> = HashMap::new();
        for sa in a.shapes.iter().filter(|s| !connector(s) && !s.name.is_empty()) {
            if a_targets.get(&sa.id) == Some(&None) {
                leftovers.entry((sa.kind_name(), sa.name.as_str())).or_default().push_back(sa.id);
            }
        }
        for sb in b.shapes.iter().filter(|s| !connector(s) && !s.name.is_empty()) {
            if b_targets.get(&sb.id) != Some(&None) {
                continue;
            }
            let Some(from) = leftovers.get_mut(&(sb.kind_name(), sb.name.as_str())).and_then(VecDeque::pop_front) else { continue };
            if let (Some(a_target), Some(b_target)) = (a_targets.get_mut(&from), b_targets.get_mut(&sb.id)) {
                *a_target = Some(from);
                *b_target = Some(from);
            }
        }
        for (key, strict) in passes {
            run_pass(key, strict, MatchScope::Connectors(&a_targets, &b_targets), &mut used_a, &mut used_b, &mut pairs);
        }
    }
    pairs
}

type EndpointKey = (bool, u32, u32);
type AttachmentKey = (Option<EndpointKey>, Option<EndpointKey>);

fn presentation_hash(shape: &Shape, attachments: &[AttachmentKey]) -> u64 {
    let mut h = DefaultHasher::new();
    shape_hash(shape).hash(&mut h);
    attachments.hash(&mut h);
    h.finish()
}

#[derive(Clone, Debug, PartialEq)]
struct PresentationSignature {
    hash: u64,
    shape: Shape,
    attachments: Vec<AttachmentKey>,
}

/// Identity for presentation-only changes. Keep payloads and child order in the key.
fn presentation_signature(shape: &Shape, counts: &HashMap<ShapeId, usize>, external: &HashMap<ShapeId, ShapeId>) -> Option<PresentationSignature> {
    // Traversal positions identify corresponding children after duplication. Reject duplicate
    // ids, including collisions elsewhere on the slide, before resolving any reference.
    let mut internal = HashMap::new();
    let mut valid = true;
    let mut next = 0u32;
    walk(std::slice::from_ref(shape), &mut |s, _| {
        if counts.get(&s.id) != Some(&1) || internal.insert(s.id, (next, !connector(s))).is_some() {
            valid = false;
        }
        next = next.saturating_add(1);
    });
    if !valid {
        return None;
    }
    // The tag distinguishes internal traversal positions from external, already paired ids.
    let mut attachments = Vec::new();
    let mut resolve_end = |end: Option<(ShapeId, u32)>| -> Option<Option<EndpointKey>> {
        let Some((id, site)) = end else { return Some(None) };
        if let Some(&(position, true)) = internal.get(&id) {
            return Some(Some((false, position, site)));
        }
        if internal.contains_key(&id) {
            return None;
        }
        external.get(&id).map(|id| Some((true, id.0, site)))
    };
    fn normalize(
        shape: &mut Shape,
        depth: u32,
        resolve_end: &mut impl FnMut(Option<(ShapeId, u32)>) -> Option<Option<EndpointKey>>,
        attachments: &mut Vec<AttachmentKey>,
    ) -> Option<()> {
        if depth > 64 {
            return None;
        }
        // Connector endpoints are compared separately with ordered sites and explicit
        // internal/external identities. Presentation formatting is normalized below.
        if let ShapeKind::Connector { start, end } = &mut shape.kind {
            if depth == 0 {
                return None;
            }
            attachments.push((resolve_end(*start)?, resolve_end(*end)?));
            *start = None;
            *end = None;
            shape.id = ShapeId(0);
            shape.name.clear();
            shape.xfrm = None;
            shape.fill = None;
            shape.line = None;
            shape.effects = None;
            shape.style = None;
            return Some(());
        }
        if !matches!(shape.kind, ShapeKind::Shape | ShapeKind::Picture { .. } | ShapeKind::Group { .. }) {
            if depth == 0 {
                return None;
            }
            shape.id = ShapeId(0);
            shape.name.clear();
            shape.xfrm = None;
            shape.fill = None;
            shape.line = None;
            shape.effects = None;
            shape.style = None;
            return Some(());
        }
        shape.id = ShapeId(0);
        shape.name.clear();
        shape.xfrm = None;
        shape.fill = None;
        shape.line = None;
        shape.effects = None;
        shape.style = None;
        match &mut shape.kind {
            ShapeKind::Shape => {}
            ShapeKind::Picture { fill } => {
                fill.crop = [0.0; 4];
                fill.alpha = None;
                fill.adjust = Default::default();
                fill.upright = false;
            }
            ShapeKind::Group { children, child } => {
                *child = Default::default();
                for child in children {
                    normalize(child, depth + 1, resolve_end, attachments)?;
                }
            }
            _ => return None,
        }
        Some(())
    }
    let mut normalized = shape.clone();
    normalize(&mut normalized, 0, &mut resolve_end, &mut attachments)?;
    let hash = presentation_hash(&normalized, &attachments);
    Some(PresentationSignature { hash, shape: normalized, attachments })
}

fn connector(s: &Shape) -> bool {
    matches!(s.kind, ShapeKind::Connector { .. })
}

/// A top-level nonconnector is present even if it has no partner on the other slide.
type ConnectorTargets = HashMap<ShapeId, Option<ShapeId>>;

fn connector_targets(slide: &Slide) -> ConnectorTargets {
    slide.shapes.iter().filter(|s| !connector(s)).map(|s| (s.id, None)).collect()
}

enum MatchScope<'a> {
    Forced,
    Shapes,
    Connectors(&'a ConnectorTargets, &'a ConnectorTargets),
}

impl MatchScope<'_> {
    fn attachment(&self, shape: &Shape, from: bool) -> Option<Attachment> {
        match self {
            Self::Forced => Some(Attachment::Any),
            Self::Shapes => (!connector(shape)).then_some(Attachment::Any),
            Self::Connectors(a, b) => {
                let ShapeKind::Connector { start, end } = &shape.kind else { return None };
                Some(Attachment::for_ends([*start, *end], if from { a } else { b }))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Attachment {
    /// The original matching rules, also indexed for fallback when an attachment is unsupported.
    Any,
    /// Free connectors, or endpoints outside the supported top-level shape correspondence.
    Unsupported,
    /// A top-level endpoint exists but did not pair with another shape.
    Unpaired,
    /// Ordered endpoints keyed by the originating slide's shape ids and each glue site.
    Ends([Option<(ShapeId, u32)>; 2]),
}

impl Attachment {
    fn for_ends(ends: [Option<(ShapeId, u32)>; 2], targets: &ConnectorTargets) -> Self {
        if ends == [None, None] || ends.iter().flatten().any(|(id, _)| !targets.contains_key(id)) {
            return Self::Unsupported;
        }
        let mut paired = [None; 2];
        for (out, end) in paired.iter_mut().zip(ends) {
            if let Some((id, site)) = end {
                let Some(&Some(partner)) = targets.get(&id) else { return Self::Unpaired };
                *out = Some((partner, site));
            }
        }
        Self::Ends(paired)
    }
}

/// What one [`morph_pairs`] pass matches shapes on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MorphKey {
    Name(String),
    Text(&'static str, String),
    Geom(&'static str, String),
}

type MatchKey = (MorphKey, Attachment);

/// The indexed `b` shapes for one pass. A strict pass can pair exact content, a geometry-only
/// change or a crop-only change, so it keeps three queues; any other difference is a different
/// content hash and can never be scanned.
enum MatchIndex {
    Plain(HashMap<MatchKey, VecDeque<usize>>),
    Strict {
        exact: HashMap<(MatchKey, u64), VecDeque<usize>>,
        geom: HashMap<(MatchKey, u64), VecDeque<usize>>,
        crop: HashMap<(MatchKey, u64), VecDeque<usize>>,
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

    fn insert(&mut self, key: MorphKey, attachment: Attachment, j: usize, shape: &Shape) {
        if matches!(attachment, Attachment::Unsupported | Attachment::Ends(_)) {
            self.insert_key((key.clone(), attachment), j, shape);
        }
        self.insert_key((key, Attachment::Any), j, shape);
    }

    fn insert_key(&mut self, k: MatchKey, j: usize, sb: &Shape) {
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

    /// With `exact_only`, a connector with paired endpoints looks only for the same endpoints and
    /// never falls back to an unsupported candidate.
    fn take(&mut self, key: MorphKey, attachment: Attachment, exact_only: bool, shape: &Shape, slide: &Slide, used: &[bool]) -> Option<usize> {
        match attachment {
            Attachment::Any | Attachment::Unsupported => self.take_key((key, Attachment::Any), shape, slide, used),
            Attachment::Unpaired => self.take_key((key, Attachment::Unsupported), shape, slide, used),
            Attachment::Ends(_) => {
                let exact = self.take_key((key.clone(), attachment), shape, slide, used);
                if exact.is_some() || exact_only { exact } else { self.take_key((key, Attachment::Unsupported), shape, slide, used) }
            }
        }
    }

    fn take_key(&mut self, k: MatchKey, sa: &Shape, b: &Slide, used: &[bool]) -> Option<usize> {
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

/// Morph frame from slide `a` to slide `b` at progress `t` (0..1, eased here). Paired shapes
/// ([`morph_pairs`]) move along [`morph_xfrm`]; when they differ only in solid fill colour the
/// colour blends, when pictures differ only in crop the crop morphs ([`morph_crop`]), when only
/// in geometry (and fill colour) the outline morphs ([`MorphFrame::paths`]),
/// otherwise the new shape fades in under the fading old one on the same moving
/// box; with the transition option `words` or `characters` their texts are listed in
/// [`MorphFrame::text`] to morph word by word or character by character. Unpaired shapes of `a` fade out, unpaired shapes of `b` fade in, and shapes of `b` for
/// which `hidden_b` is true (entrance animations, hidden media) stay out of the frame.
pub fn morph_frame(pres: &Presentation, a: &Slide, b: &Slide, t: f64, hidden_b: &dyn Fn(ShapeId) -> bool) -> MorphFrame {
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
        let (xa, xb) = (box_of(ca.as_ref(), sa), box_of(cb.as_ref(), sb));
        let x = match (xa, xb) {
            (Some(xa), Some(xb)) => Some(morph_xfrm(xa, xb, s)),
            (_, xb) => xb,
        };
        let reshape = reshaped(sa, sb);
        let recrop = recropped(sa, sb);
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

#[cfg(test)]
mod hash_tests {
    use super::{Geom, Shape, canonical_signed_zero, shape_hash};

    #[test]
    fn shape_hash_preserves_quoted_descriptions() {
        let numeric = |adjustment| Shape { geom: Geom::Preset { name: "rect".into(), adj: vec![adjustment] }, ..Default::default() };
        assert_eq!(shape_hash(&numeric(-0.0)), shape_hash(&numeric(0.0)));
        assert_ne!(shape_hash(&numeric(-0.05)), shape_hash(&numeric(0.05)));
        assert_ne!(shape_hash(&numeric(-0.001)), shape_hash(&numeric(0.001)));

        let described = |descr: &str| Shape { descr: descr.into(), ..Default::default() };
        assert_ne!(shape_hash(&described("-0.0")), shape_hash(&described("0.0")));
        assert_ne!(shape_hash(&described(r#"quoted: "-0.0" after \"#)), shape_hash(&described(r#"quoted: "0.0" after \"#)));
    }

    #[test]
    fn signed_zero_normalization_preserves_escaped_quotes_and_nonzero_tokens() {
        let input = r#"[-0.0, -0.05, -0.0e2, "\"-0.0\"", '\\', '"', -0.0]"#;
        let expected = r#"[0.0, -0.05, -0.0e2, "\"-0.0\"", '\\', '"', 0.0]"#;
        assert_eq!(canonical_signed_zero(input), expected);
    }
}
