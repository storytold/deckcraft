//! Review › Compare: the differences between the open presentation and a revised copy of it, slide
//! by slide, and accepting a revised slide into the open one or rejecting it.
//!
//! Slides match by id (a revised copy of the same deck keeps them); when the two decks share no
//! slide id at all, by position. Shapes match by id, then by name. A file in another format has no
//! ids in common with the open deck, so [`align`] pairs them by content first.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_model::resolve::Ctx;
use deckcraft_model::{MediaId, Presentation, Shape, ShapeId, ShapeKind, Slide, SlideId};
use serde::Serialize;

mod align;
mod noise;
pub use align::align;

/// The revised presentation a document is being compared with.
#[derive(Clone, Debug)]
pub struct Compare {
    pub name: String,
    pub revised: Arc<Presentation>,
    /// Slides match by position (the decks shared no slide id when the compare started); fixed
    /// for the session so accepting slides doesn't switch the matching half way.
    pub by_position: bool,
    /// Revisions rejected: no longer listed and never accepted, the open deck left as it is.
    pub rejected: HashSet<ChangeKey>,
    /// The open slides whose move was rejected: they stay where they are, and the others are
    /// placed by those around them.
    pub stay: HashSet<SlideId>,
}

impl Compare {
    /// Keep the open deck as it is where `change` would alter it.
    pub fn reject(&mut self, doc: &Presentation, change: &Change) {
        self.rejected.insert(ChangeKey::of(doc, change));
        if change.to.is_some() {
            self.stay.extend(doc.slides.get(change.slide).map(|s| s.id));
        }
    }
}

/// What a revision is about, stable while slides move: the open slide (for changed and deleted)
/// and the revised slide (for changed and inserted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChangeKey {
    kind: ChangeKind,
    open: Option<SlideId>,
    revised: Option<usize>,
}

impl ChangeKey {
    pub fn of(doc: &Presentation, change: &Change) -> ChangeKey {
        let open = match change.kind {
            ChangeKind::Inserted => None,
            ChangeKind::Changed | ChangeKind::Deleted => doc.slides.get(change.slide).map(|s| s.id),
        };
        ChangeKey { kind: change.kind, open, revised: change.revised }
    }
}

/// The revisions still to review: [`diff`] without the rejected ones.
pub fn pending(doc: &Presentation, c: &Compare) -> Vec<Change> {
    let mut out = diff(doc, &c.revised, c.by_position, &c.stay);
    out.retain(|ch| !is_rejected(doc, c, ch));
    out
}

/// Whether `ch` was rejected. Positional matching re-pairs slides by index when the open deck gains
/// or loses a slide, which changes the open half of the key; the revised index stays put, so any
/// rejected key for the same revised slide counts. An open slide pushed past the end of the revised
/// deck turns into a deletion; it stays kept when a rejected key names it.
fn is_rejected(doc: &Presentation, c: &Compare, ch: &Change) -> bool {
    if c.rejected.contains(&ChangeKey::of(doc, ch)) {
        return true;
    }
    if !c.by_position {
        return false;
    }
    match ch.kind {
        ChangeKind::Deleted => {
            let open = doc.slides.get(ch.slide).map(|s| s.id);
            open.is_some() && c.rejected.iter().any(|k| k.open == open)
        }
        _ => ch.revised.is_some() && c.rejected.iter().any(|k| k.revised == ch.revised),
    }
}

/// Whether `cur` and `rev` share no slide id (then slides match by position).
pub fn unrelated(cur: &Presentation, rev: &Presentation) -> bool {
    let ids: HashSet<SlideId> = rev.slides.iter().map(|s| s.id).collect();
    !cur.slides.iter().any(|s| ids.contains(&s.id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    /// Only in the revised deck.
    Inserted,
    /// Only in the open deck.
    Deleted,
    /// In both, different.
    Changed,
}

/// One slide-level revision.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub kind: ChangeKind,
    /// Index in the open deck (for inserted: where it would go).
    pub slide: usize,
    /// The editor's number of that slide (`slide` + 1).
    pub number: usize,
    /// Which side has it alone: `deck` (the open presentation; accepting deletes it) or `file`
    /// (the compared file; accepting adds it). Absent when both have it and differ.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_in: Option<&'static str>,
    /// Index in the revised deck (none for deleted).
    pub revised: Option<usize>,
    /// What differs, readable: `Title 1: text`, `Picture 3 inserted`, `notes`, `moved` (elsewhere in
    /// the order)…
    pub details: Vec<String>,
    /// For a slide in both that is elsewhere in the order: its index in the open deck once accepted.
    #[serde(skip)]
    to: Option<usize>,
}

const MAX_DETAILS: usize = 50;

/// Slide pairs (open index, revised index).
fn pairs(cur: &Presentation, rev: &Presentation, by_position: bool) -> Vec<(usize, usize)> {
    if by_position {
        return (0..cur.slides.len().min(rev.slides.len())).map(|i| (i, i)).collect();
    }
    let rev_ids: HashMap<SlideId, usize> = rev.slides.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    cur.slides.iter().enumerate().filter_map(|(i, s)| rev_ids.get(&s.id).map(|j| (i, *j))).collect()
}

/// The matched open slides that are elsewhere in the revised order, with the index each one goes to:
/// the fewest that explain it, so the longest run of slides in the same order stays. A moved slide
/// goes after the one of those that comes before it in the revised deck.
fn moves(pairs: &[(usize, usize)]) -> HashMap<usize, usize> {
    let mut seen = HashSet::new();
    let pairs: Vec<_> = pairs.iter().copied().filter(|p| seen.insert(p.1)).collect();
    // For each length, the run of it that ends lowest, by its last pair; and the pair before each.
    let mut ends: Vec<(usize, usize)> = vec![];
    let mut before: HashMap<usize, usize> = HashMap::new();
    for (i, j) in &pairs {
        let at = ends.partition_point(|e| e.1 < *j);
        if let Some(e) = at.checked_sub(1).and_then(|k| ends.get(k)) {
            before.insert(*i, e.0);
        }
        ends.truncate(ends.len().max(at));
        match ends.get_mut(at) {
            Some(e) => *e = (*i, *j),
            None => ends.push((*i, *j)),
        }
    }
    let mut stay = HashSet::new();
    let mut last = ends.last().map(|e| e.0);
    while let Some(i) = last {
        stay.insert(i);
        last = before.get(&i).copied();
    }
    let mut revised = pairs;
    revised.sort_by_key(|p| p.1);
    let mut out = HashMap::new();
    let mut at = 0;
    for (i, _) in revised {
        if stay.contains(&i) {
            at = i + 1;
        } else {
            // Taking it out first brings the ones after it forward.
            out.insert(i, if i < at { at - 1 } else { at });
        }
    }
    out
}

/// What makes `cur` into `rev`. The slides in `stay` keep their place whatever `rev` says.
pub fn diff(cur: &Presentation, rev: &Presentation, by_position: bool, stay: &HashSet<SlideId>) -> Vec<Change> {
    let pairs = pairs(cur, rev, by_position);
    let placed: Vec<_> = pairs.iter().copied().filter(|p| cur.slides.get(p.0).is_some_and(|s| !stay.contains(&s.id))).collect();
    let cur_matched: HashSet<usize> = pairs.iter().map(|p| p.0).collect();
    let rev_matched: HashSet<usize> = pairs.iter().map(|p| p.1).collect();
    let mut out = vec![];
    let mut media = Media::new(cur, rev);
    let moves = if by_position { HashMap::new() } else { moves(&placed) };
    for (i, j) in &pairs {
        let (Some(a), Some(b)) = (cur.slides.get(*i), rev.slides.get(*j)) else { continue };
        let mut details = slide_details(cur, a, rev, b, &mut media);
        let to = moves.get(i).copied();
        if to.is_some() {
            details.insert(0, "moved".into());
        }
        if !details.is_empty() {
            out.push(Change { kind: ChangeKind::Changed, slide: *i, number: i.saturating_add(1), only_in: None, revised: Some(*j), details, to });
        }
    }
    for (i, s) in cur.slides.iter().enumerate() {
        if !cur_matched.contains(&i) {
            out.push(Change {
                kind: ChangeKind::Deleted,
                slide: i,
                number: i.saturating_add(1),
                only_in: Some("deck"),
                revised: None,
                details: vec![slide_title(s)],
                to: None,
            });
        }
    }
    // Each revised slide's open match (the first pair naming it).
    let mut rev_to_cur: HashMap<usize, usize> = HashMap::new();
    for p in &placed {
        rev_to_cur.entry(p.1).or_insert(p.0);
    }
    // After the open slide that matches the nearest matched revised slide before it.
    let mut at = 0;
    for (j, s) in rev.slides.iter().enumerate() {
        if let Some(i) = rev_to_cur.get(&j) {
            at = i + 1;
        }
        if !rev_matched.contains(&j) {
            out.push(Change {
                kind: ChangeKind::Inserted,
                slide: at,
                number: at.saturating_add(1),
                only_in: Some("file"),
                revised: Some(j),
                details: vec![slide_title(s)],
                to: None,
            });
        }
    }
    out.sort_by_key(|c| (c.slide, c.revised.unwrap_or(0)));
    out
}

fn slide_title(s: &Slide) -> String {
    let t = s
        .shapes
        .iter()
        .find(|x| x.ph.as_ref().is_some_and(|p| matches!(p.kind, deckcraft_model::PhType::Title | deckcraft_model::PhType::CtrTitle)))
        .and_then(|x| x.text.as_ref())
        .map(|b| b.text())
        .unwrap_or_default();
    let t = t.trim();
    if t.is_empty() { "Untitled slide".into() } else { t.chars().take(60).collect() }
}

fn shape_label(s: &Shape) -> String {
    if s.name.trim().is_empty() { format!("Shape {}", s.id.0) } else { s.name.clone() }
}

/// Both decks' media bytes by id, and which picture pairs were already compared: a deck can
/// show one picture many times, and its bytes are compared once per pair.
struct Media<'a> {
    cur: HashMap<MediaId, &'a [u8]>,
    rev: HashMap<MediaId, &'a [u8]>,
    same: HashMap<(MediaId, MediaId), bool>,
}

impl<'a> Media<'a> {
    fn new(cur: &'a Presentation, rev: &'a Presentation) -> Self {
        // The first item with an id wins, as in `Presentation::media`.
        let index = |p: &'a Presentation| {
            let mut m = HashMap::new();
            for x in &p.media {
                m.entry(x.id).or_insert(x.data.as_slice());
            }
            m
        };
        Media { cur: index(cur), rev: index(rev), same: HashMap::new() }
    }
    /// Whether the pictures (by media id, `None` for a shape that is not a picture) differ.
    fn differ(&mut self, a: Option<MediaId>, b: Option<MediaId>) -> bool {
        let (ba, bb) = (a.and_then(|x| self.cur.get(&x)), b.and_then(|y| self.rev.get(&y)));
        match (a, b) {
            (Some(x), Some(y)) if ba.is_some() && bb.is_some() => !*self.same.entry((x, y)).or_insert_with(|| ba == bb),
            _ => ba.is_some() || bb.is_some(),
        }
    }
}

/// A shape without its ids (shape and media), for comparing across decks.
fn plain_shape(s: &Shape) -> Shape {
    let mut c = s.clone();
    fn rec(shapes: &mut [Shape]) {
        for s in shapes {
            s.id = ShapeId(0);
            if let Some(ch) = s.children_mut() {
                rec(ch);
            }
        }
    }
    rec(std::slice::from_mut(&mut c));
    c
}

/// The box a shape is drawn with: its own, else the one it inherits from its layout or master
/// placeholder (`ctx`).
fn drawn_box(ctx: Option<&Ctx>, s: &Shape) -> Option<deckcraft_model::Xfrm> {
    s.xfrm.or_else(|| ctx.map(|c| deckcraft_model::resolve::xfrm(c, s)))
}

/// The rotation and flips a shape is drawn with (none without a box).
fn turn(ctx: Option<&Ctx>, s: &Shape) -> (f64, bool, bool) {
    drawn_box(ctx, s).map_or((0.0, false, false), |x| (x.rot, x.flip_h, x.flip_v))
}

fn shape_details(ca: Option<&Ctx>, a: &Shape, cb: Option<&Ctx>, b: &Shape, media: &mut Media, out: &mut Vec<String>) {
    let label = shape_label(b);
    let text = |s: &Shape| s.text.as_ref().map(|t| t.text()).unwrap_or_default();
    let mut what = vec![];
    if text(a) != text(b) {
        what.push("text");
    } else if a.text != b.text {
        what.push("text formatting");
    }
    // Boxes as drawn: a stored box equal to the inherited one is no change.
    match (&drawn_box(ca, a), &drawn_box(cb, b)) {
        (Some(x), Some(y)) if (x.x, x.y) != (y.x, y.y) && (x.w, x.h) == (y.w, y.h) => what.push("moved"),
        (Some(x), Some(y)) if (x.w, x.h) != (y.w, y.h) => what.push("resized"),
        _ => {}
    }
    // Rotation and flips are reported alongside a move or resize, not hidden behind it. No stored
    // box means the inherited one (the layout's or master's), as the shape is drawn.
    let (ta, tb) = (turn(ca, a), turn(cb, b));
    if ta.0 != tb.0 {
        what.push("rotated");
    }
    if (ta.1, ta.2) != (tb.1, tb.2) {
        what.push("flipped");
    }
    if a.geom != b.geom {
        what.push("shape");
    }
    if a.fill != b.fill || a.line != b.line || a.style != b.style || a.effects != b.effects {
        what.push("formatting");
    }
    let pic = |s: &Shape| match &s.kind {
        ShapeKind::Picture { fill } => Some(fill.media),
        _ => None,
    };
    if media.differ(pic(a), pic(b)) {
        what.push("picture");
    }
    // Anything the checks above do not cover (alt text, hidden, a link…) is reported too, also
    // beside them: the fields they compared are left out of this comparison.
    let (mut x, mut y) = (plain_shape(a), plain_shape(b));
    for z in [&mut x, &mut y] {
        z.text = None;
        z.xfrm = None;
        z.geom = Default::default();
        z.fill = None;
        z.line = None;
        z.style = None;
        z.effects = Default::default();
    }
    if let (ShapeKind::Picture { .. }, ShapeKind::Picture { .. }) = (&x.kind, &y.kind) {
        x.kind = ShapeKind::Shape;
        y.kind = ShapeKind::Shape;
    }
    if x != y {
        what.push("properties");
    }
    if !what.is_empty() {
        out.push(format!("{label}: {}", what.join(", ")));
    }
}

fn slide_details(cp: &Presentation, a: &Slide, rp: &Presentation, b: &Slide, media: &mut Media) -> Vec<String> {
    let mut out = vec![];
    let mut used: HashSet<usize> = HashSet::new();
    let (ca, cb) = (Ctx::for_slide(cp, a), Ctx::for_slide(rp, b));
    // The revised shapes by id (first wins) and by name (in order, with a cursor past used ones).
    let mut by_id: HashMap<ShapeId, usize> = HashMap::new();
    let mut by_name: HashMap<&str, (Vec<usize>, usize)> = HashMap::new();
    for (k, x) in b.shapes.iter().enumerate() {
        by_id.entry(x.id).or_insert(k);
        if !x.name.is_empty() {
            by_name.entry(x.name.as_str()).or_default().0.push(k);
        }
    }
    for sa in &a.shapes {
        let k = by_id.get(&sa.id).copied().or_else(|| {
            let (ks, next) = by_name.get_mut(sa.name.as_str())?;
            while ks.get(*next).is_some_and(|k| used.contains(k)) {
                *next += 1;
            }
            ks.get(*next).copied()
        });
        match k {
            Some(k) if !used.contains(&k) => {
                used.insert(k);
                if let Some(sb) = b.shapes.get(k) {
                    shape_details(ca.as_ref(), sa, cb.as_ref(), sb, media, &mut out);
                }
            }
            _ => out.push(format!("{} deleted (only in the deck)", shape_label(sa))),
        }
    }
    for (k, sb) in b.shapes.iter().enumerate() {
        if !used.contains(&k) {
            out.push(format!("{} inserted (only in the file)", shape_label(sb)));
        }
    }
    let order = |s: &Slide| s.shapes.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    if out.is_empty() && order(a) != order(b) {
        out.push("order of objects".into());
    }
    let layout_name = |p: &Presentation, s: &Slide| p.layout(s.layout).map(|(_, l)| l.name.clone());
    if layout_name(cp, a) != layout_name(rp, b) {
        out.push("layout".into());
    }
    if a.notes.text() != b.notes.text() {
        out.push("notes".into());
    }
    if a.transition != b.transition {
        out.push("transition".into());
    }
    if a.animations.len() != b.animations.len()
        || a.animations
            .iter()
            .zip(&b.animations)
            .any(|(x, y)| (&x.effect, x.class, x.start, x.duration_ms, x.delay_ms) != (&y.effect, y.class, y.start, y.duration_ms, y.delay_ms))
    {
        out.push("animations".into());
    }
    if a.background != b.background {
        out.push("background".into());
    }
    if a.hidden != b.hidden {
        out.push(if b.hidden { "hidden" } else { "shown" }.into());
    }
    out.truncate(MAX_DETAILS);
    out
}

fn max_shape_id(shapes: &[Shape], m: &mut u32) {
    deckcraft_model::walk(shapes, &mut |s, _| *m = (*m).max(s.id.0));
}

/// The revised slide made to live in `doc`: its media copied over (remapped on an id clash), shape
/// ids kept unless another slide of `doc` uses them (then fresh, animations following), and its
/// layout matched by id, then by name, then the first layout. An error when `doc` has used every
/// object id and cannot take the slide without duplicating ids (#407).
pub fn adopt(doc: &mut Presentation, rev: &Presentation, slide: &Slide, replacing: Option<SlideId>) -> crate::Result<Slide> {
    let mut sl = slide.clone();
    // Media.
    let mut media_map: HashMap<MediaId, MediaId> = HashMap::new();
    // Both decks' media by id (the first item with an id wins, as in `Presentation::media`),
    // looked up once per reference instead of searched.
    let mut rev_at: HashMap<MediaId, usize> = HashMap::new();
    for (i, m) in rev.media.iter().enumerate() {
        rev_at.entry(m.id).or_insert(i);
    }
    let mut doc_at: HashMap<MediaId, usize> = HashMap::new();
    for (i, m) in doc.media.iter().enumerate() {
        doc_at.entry(m.id).or_insert(i);
    }
    for id in crate::media_refs::slide_media(&sl) {
        let Some(m) = rev_at.get(&id).and_then(|&i| rev.media.get(i)) else { continue };
        match doc_at.get(&id).and_then(|&i| doc.media.get(i)) {
            Some(x) if x.data == m.data => {}
            None => {
                // Keeps the revision's id, so later ids must start past it.
                doc_at.insert(id, doc.media.len());
                doc.media.push(m.clone());
                doc.next_id = doc.next_id.max(id.0);
            }
            Some(_) => {
                let before = doc.media.len();
                let new = doc
                    .add_media(&m.name, &m.content_type, m.data.as_ref().clone())
                    .ok_or_else(|| crate::cmd::bad("review.accept", crate::cmd::NO_ID_SPACE))?;
                if doc.media.len() > before {
                    doc_at.entry(new).or_insert(before);
                }
                media_map.insert(id, new);
            }
        }
    }
    // Shape ids used elsewhere in the open deck.
    let mut taken: HashSet<u32> = HashSet::new();
    for s in doc.slides.iter().filter(|s| Some(s.id) != replacing) {
        deckcraft_model::walk(&s.shapes, &mut |x, _| {
            taken.insert(x.id.0);
        });
    }
    let mut id_map: HashMap<ShapeId, ShapeId> = HashMap::new();
    fn rec(
        doc: &mut Presentation,
        shapes: &mut [Shape],
        taken: &HashSet<u32>,
        ids: &mut HashMap<ShapeId, ShapeId>,
        depth: usize,
    ) -> crate::Result<()> {
        if depth > 64 {
            return Ok(());
        }
        for s in shapes {
            if taken.contains(&s.id.0) {
                let new = ShapeId(doc.alloc_id().ok_or_else(|| crate::cmd::bad("review.accept", crate::cmd::NO_ID_SPACE))?);
                ids.insert(s.id, new);
                s.id = new;
            }
            if let Some(ch) = s.children_mut() {
                rec(doc, ch, taken, ids, depth + 1)?;
            }
        }
        Ok(())
    }
    rec(doc, &mut sl.shapes, &taken, &mut id_map, 0)?;
    crate::media_refs::visit_mut::slide(&mut sl, &mut |m: &mut MediaId| {
        if let Some(n) = media_map.get(m) {
            *m = *n;
        }
    });
    for a in &mut sl.animations {
        if let Some(n) = id_map.get(&a.shape) {
            a.shape = *n;
        }
        if let Some(t) = a.trigger.as_mut()
            && let Some(n) = id_map.get(t)
        {
            *t = *n;
        }
    }
    let mut max = 0;
    max_shape_id(&sl.shapes, &mut max);
    doc.next_id = doc.next_id.max(max);
    // Layout.
    if doc.layout(sl.layout).is_none() {
        let name = rev.layout(slide.layout).map(|(_, l)| l.name.clone());
        let by_name = name.and_then(|n| doc.masters.iter().flat_map(|m| &m.layouts).find(|l| l.name == n).map(|l| l.id));
        sl.layout = by_name.or_else(|| doc.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id)).unwrap_or_default();
    }
    // A placeholder without a box of its own is drawn with its layout's; where this deck's layout
    // draws it otherwise (placed or turned differently), the file's box is stored on it, so the
    // accepted slide looks as the file does and compares equal to it.
    if let (Some(file), Some(here)) = (Ctx::for_slide(rev, slide), Ctx::for_slide(doc, &sl)) {
        let boxes: Vec<Option<deckcraft_model::Xfrm>> = slide
            .shapes
            .iter()
            .zip(&sl.shapes)
            .map(|(f, h)| {
                let want = deckcraft_model::resolve::xfrm(&file, f);
                (h.xfrm.is_none() && deckcraft_model::resolve::xfrm(&here, h) != want).then_some(want)
            })
            .collect();
        for (h, b) in sl.shapes.iter_mut().zip(boxes) {
            if b.is_some() {
                h.xfrm = b;
            }
        }
    }
    match replacing {
        Some(id) => sl.id = id,
        None => {
            if doc.slides.iter().any(|s| s.id == sl.id) || sl.id.0 == 0 {
                sl.id = SlideId(doc.alloc_id().ok_or_else(|| crate::cmd::bad("review.accept", crate::cmd::NO_ID_SPACE))?);
            }
            doc.next_id = doc.next_id.max(sl.id.0);
        }
    }
    Ok(sl)
}

/// Apply `change` (from [`diff`] of `doc` against `rev`) to `doc`. Returns the slide index to show
/// (`None` when the change no longer applies), or an error when `doc` has used every object id.
pub fn accept(doc: &mut Presentation, rev: &Presentation, change: &Change) -> crate::Result<Option<usize>> {
    match change.kind {
        ChangeKind::Changed => {
            let Some(b) = change.revised.and_then(|r| rev.slides.get(r)).cloned() else { return Ok(None) };
            let Some(id) = doc.slides.get(change.slide).map(|s| s.id) else { return Ok(None) };
            let sl = adopt(doc, rev, &b, Some(id))?;
            let Some(slot) = doc.slides.get_mut(change.slide) else { return Ok(None) };
            *slot = Arc::new(sl);
            let Some(to) = change.to else { return Ok(Some(change.slide)) };
            let moved = doc.slides.remove(change.slide);
            let at = to.min(doc.slides.len());
            doc.slides.insert(at, moved);
            crate::cmd::slide::reassign_sections(doc, &[id], at);
            Ok(Some(at))
        }
        ChangeKind::Inserted => {
            let Some(b) = change.revised.and_then(|r| rev.slides.get(r)).cloned() else { return Ok(None) };
            let sl = adopt(doc, rev, &b, None)?;
            let at = change.slide.min(doc.slides.len());
            let id = sl.id;
            doc.slides.insert(at, Arc::new(sl));
            // The new slide joins the section of the slide before it, as slide.new does.
            crate::cmd::slide::reassign_sections(doc, &[id], at);
            Ok(Some(at))
        }
        ChangeKind::Deleted => {
            if change.slide >= doc.slides.len() || doc.slides.len() <= 1 {
                return Ok(None);
            }
            let gone = doc.slides.remove(change.slide).id;
            // As in slide.delete: the slide leaves its section and every custom show.
            crate::cmd::slide::prune_deleted_slides(doc, &[gone]);
            Ok(Some(change.slide.min(doc.slides.len().saturating_sub(1))))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Session;

    /// The sample deck, and a revised copy of it as base64 `.deckcraft` bytes: slide 1's title
    /// retyped, slide 2 deleted, a new slide at the end, a shape moved on slide 3.
    fn decks() -> (Session, String, usize) {
        let mut s = Session::new();
        crate::sample::open_sample(&mut s).unwrap();
        let n = s.doc().unwrap().doc.slides.len();
        let orig = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        // Make the revision in a second document.
        s.execute("file.openBytes", &json!({"name": "rev.deckcraft", "data": orig})).unwrap();
        let first = s.doc().unwrap().doc.slides[0].shapes.iter().find(|x| x.text.is_some()).unwrap().id.0;
        s.execute("edit.select", &json!({"ids": [first]})).unwrap();
        s.execute("text.edit", &json!({"id": first})).unwrap();
        s.execute("edit.selectAll", &json!({})).unwrap();
        s.execute("text.insert", &json!({"text": "Revised title"})).unwrap();
        s.execute("text.exit", &json!({})).unwrap();
        s.execute("slide.delete", &json!({"index": 1})).unwrap();
        s.execute("slide.go", &json!({"index": 1})).ok();
        let moved = s.doc().unwrap().doc.slides[1].shapes[0].id.0;
        s.execute("shape.move", &json!({"ids": [moved], "dx": 30, "dy": 0})).ok();
        s.execute("slide.go", &json!({"index": n - 2})).ok();
        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Brand new", "body": "x"})).unwrap();
        let rev = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        s.close_document(1);
        s.set_active(0);
        (s, rev, n)
    }

    fn kinds(v: &Value) -> Vec<String> {
        v["changes"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn lists_inserted_deleted_and_changed_slides() {
        let (mut s, rev, n) = decks();
        let v = s.execute("review.compare", &json!({"name": "rev.deckcraft", "data": rev})).unwrap();
        let k = kinds(&v);
        assert!(k.contains(&"deleted".into()) && k.contains(&"inserted".into()) && k.contains(&"changed".into()), "{v}");
        let ch = &v["changes"].as_array().unwrap()[0];
        assert_eq!(ch["slide"], 0);
        assert!(ch["details"].to_string().contains("text"), "{ch}");
        let ins = v["changes"].as_array().unwrap().iter().find(|c| c["kind"] == "inserted").unwrap();
        assert_eq!(ins["details"][0], "Brand new");
        let at = ins["slide"].as_u64().unwrap() as usize;
        assert_eq!(at, n, "after the open slide matching the revised one before it");
        assert_eq!(s.doc().unwrap().doc.slides.len(), n, "comparing alone changes nothing");
    }

    /// The slides `titles` as the bytes of a `.pptx`, made on their own.
    fn pptx(titles: &[&str]) -> Vec<u8> {
        let mut s = Session::with_new();
        for t in titles {
            s.execute("slide.new", &json!({"layout": "titleAndContent", "title": t, "body": format!("About {t}")})).unwrap();
        }
        s.execute("slide.delete", &json!({"index": 0})).unwrap();
        deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap()
    }

    /// Two `.pptx` files number their slides and shapes in reading order, so the same id names
    /// different slides once one is added.
    #[test]
    fn pptx_files_compare_by_content_not_by_the_ids_they_got_on_opening() {
        use crate::cmd::base64_encode;

        let mut s = Session::new();
        s.execute("file.openBytes", &json!({"name": "open.pptx", "data": base64_encode(&pptx(&["Water", "Calendar", "What to plant"]))})).unwrap();
        let other = base64_encode(&pptx(&["Welcome", "Water", "Calendar", "What to plant now"]));
        let v = s.execute("review.compare", &json!({"name": "other.pptx", "data": other})).unwrap();
        let changes = v["changes"].as_array().unwrap();
        assert_eq!(kinds(&v), ["inserted", "changed"], "{v}");
        assert_eq!((&changes[0]["slide"], &changes[1]["slide"]), (&json!(0), &json!(2)), "{v}");
        assert_eq!(changes[0]["details"], json!(["Welcome"]));
        assert_eq!(changes[1]["details"].as_array().unwrap().len(), 2, "the title and the text: {v}");
        s.execute("review.accept", &json!({"all": true})).unwrap();
        assert_eq!(s.execute("review.revisions", &json!({})).unwrap()["changes"], json!([]));
        assert_eq!(s.doc().unwrap().doc.slides.iter().map(|x| x.title()).collect::<Vec<_>>(), ["Welcome", "Water", "Calendar", "What to plant now"]);
    }

    #[test]
    fn slides_in_another_order_are_moved() {
        use crate::cmd::base64_encode;

        let mut s = Session::new();
        let titles = ["Water", "Sun", "Calendar", "Tools"];
        s.execute("file.openBytes", &json!({"name": "open.pptx", "data": base64_encode(&pptx(&titles))})).unwrap();
        let ids = |s: &Session| s.doc().unwrap().doc.slides.iter().map(|x| x.id).collect::<Vec<_>>();
        let before = ids(&s);
        for order in [["Sun", "Calendar", "Water", "Tools"], ["Tools", "Water", "Sun", "Calendar"], ["Tools", "Calendar", "Sun", "Water"]] {
            let other = base64_encode(&pptx(&order));
            let v = s.execute("review.compare", &json!({"name": "other.pptx", "data": other})).unwrap();
            let changes = v["changes"].as_array().unwrap();
            assert!(!changes.is_empty() && changes.iter().all(|c| c["kind"] == "changed" && c["details"] == json!(["moved"])), "{v}");
            s.execute("review.accept", &json!({"all": true})).unwrap();
            assert_eq!(s.execute("review.revisions", &json!({})).unwrap()["changes"], json!([]));
            assert_eq!(s.doc().unwrap().doc.slides.iter().map(|x| x.title()).collect::<Vec<_>>(), order);
        }
        let mut after = ids(&s);
        after.sort();
        assert_eq!(after, before, "the slides themselves stay");
    }

    /// A file opened twice has nothing to review, whatever its slides hold: pictures it has twice,
    /// links from one slide to another, in the notes too, and slides without any text.
    #[test]
    fn a_file_compared_with_itself_has_no_changes() {
        use std::sync::Arc;

        use deckcraft_model::style::PictureFill;
        use deckcraft_model::text::{Action, Hyperlink, TextBody};
        use deckcraft_model::{Background, Fill, MediaId, MediaItem, Shape, ShapeId, ShapeKind, SlideId, Transition, defaults};

        let mut cur = defaults::new_presentation(None);
        let first = cur.add_media("a.png", "image/png", vec![7; 64]).unwrap();
        let copy = MediaId(cur.alloc_id().unwrap());
        let twin = MediaItem { id: copy, ..cur.media(first).unwrap().clone() };
        cur.media.push(twin);
        let base = (*cur.slides[0]).clone();
        cur.slides.clear();
        for i in 0..2 {
            let mut sl = base.clone();
            sl.id = SlideId(cur.alloc_id().unwrap());
            sl.shapes = vec![Shape { id: ShapeId(cur.alloc_id().unwrap()), name: "Box".into(), ..Default::default() }];
            if i == 1 {
                let fill = PictureFill { media: copy, ..Default::default() };
                sl.shapes[0].kind = ShapeKind::Picture { fill: fill.clone() };
                sl.background = Some(Background::Fill { fill: Fill::Picture(fill) });
                sl.transition = Some(Transition { kind: "fade".into(), sound: Some(copy), ..Default::default() });
            }
            cur.slides.push(Arc::new(sl));
        }
        let link = |id: SlideId| {
            Some(Hyperlink {
                action: Action::Slide { slide: id },
                tooltip: String::new(),
                highlight_click: false,
                sound: None,
                stop_sound: false,
                zoom_return: None,
            })
        };
        let (one, two) = (cur.slides[0].id, cur.slides[1].id);
        Arc::make_mut(&mut cur.slides[0]).shapes[0].click = link(two);
        let mut notes = TextBody::from_text("See the other one");
        notes.paragraphs[0].runs[0].props.link = link(one);
        Arc::make_mut(&mut cur.slides[1]).notes = notes;
        // The same file under other ids, as another opening of it gives.
        let other = |cur: &deckcraft_model::Presentation| {
            let mut rev = cur.clone();
            let far = |id: SlideId| SlideId(id.0 + 1000);
            let map = rev.slides.iter().map(|s| (s.id, far(s.id))).collect();
            for sl in &mut rev.slides {
                let sl = Arc::make_mut(sl);
                sl.id = far(sl.id);
                crate::cmd::reuse::relink_shapes(None, &mut sl.shapes, &map, &mut 0, 0);
                crate::cmd::reuse::relink_text(&mut sl.notes, &[], false, &map, &mut 0);
                sl.shapes[0].id.0 += 1000;
            }
            rev.next_id += 2000;
            rev
        };
        for slides in [2, 1] {
            cur.slides.truncate(slides);
            if slides == 1 {
                Arc::make_mut(&mut cur.slides[0]).shapes[0].click = None;
            }
            let mut rev = other(&cur);
            let related = super::align(&cur, &mut rev).unwrap();
            assert_eq!(related, slides == 2, "a slide without words or pictures says nothing");
            assert_eq!(super::diff(&cur, &rev, !related, &Default::default()), []);
            assert_eq!(rev.slides, cur.slides);
        }
        cur.next_id = u32::MAX - 50_000;
        let mut rev = other(&{
            let mut p = cur.clone();
            p.next_id = 5000;
            p
        });
        assert_eq!(super::align(&cur, &mut rev), None, "no ids left");
    }

    #[test]
    fn a_repeated_pptx_slide_goes_with_its_neighbours() {
        use crate::cmd::base64_encode;

        let mut s = Session::new();
        let open = pptx(&["Break", "Break", "Water", "Break", "Calendar"]);
        s.execute("file.openBytes", &json!({"name": "open.pptx", "data": base64_encode(&open)})).unwrap();
        let other = base64_encode(&pptx(&["Break", "Break", "Water", "Sun", "Break", "Calendar"]));
        let v = s.execute("review.compare", &json!({"name": "other.pptx", "data": other})).unwrap();
        assert_eq!(kinds(&v), ["inserted"], "{v}");
        assert_eq!(v["changes"][0]["details"], json!(["Sun"]));
        let other = base64_encode(&pptx(&["Break", "Break", "Break", "Water", "Break", "Calendar"]));
        let v = s.execute("review.compare", &json!({"name": "other.pptx", "data": other})).unwrap();
        assert_eq!(kinds(&v), ["inserted"], "{v}");
        assert_eq!(v["changes"][0]["slide"], json!(0));
    }

    #[test]
    fn many_inserted_slides_and_same_named_pictures_compare_by_index() {
        use std::sync::Arc;

        use deckcraft_model::style::PictureFill;
        use deckcraft_model::{Shape, ShapeId, ShapeKind, SlideId, defaults};

        // One slide of 3,000 pictures of one image, all named "Box"; the revision has the same
        // pictures under other ids (matched by name, in order) and 3,000 slides inserted after it.
        let mut cur = defaults::new_presentation(None);
        let img = cur.add_media("a.png", "image/png", vec![7; 4096]).unwrap();
        let mut rev = cur.clone();
        let pic = |id: u32| Shape {
            id: ShapeId(id),
            name: "Box".into(),
            xfrm: Some(deckcraft_model::Xfrm::new(10.0, 10.0, 50.0, 50.0)),
            kind: ShapeKind::Picture { fill: PictureFill { media: img, ..Default::default() } },
            ..Default::default()
        };
        Arc::make_mut(&mut cur.slides[0]).shapes = (0..3000).map(|k| pic(100_000 + k)).collect();
        Arc::make_mut(&mut rev.slides[0]).shapes = (0..3000).map(|k| pic(200_000 + k)).collect();
        let mut base = (*rev.slides[0]).clone();
        base.shapes.clear();
        for k in 0..3000 {
            let mut s = base.clone();
            s.id = SlideId(300_000 + k);
            rev.slides.push(Arc::new(s));
        }
        let changes = super::diff(&cur, &rev, false, &Default::default());
        assert_eq!(changes.len(), 3000, "only the inserted slides differ");
        assert!(changes.iter().all(|c| c.kind == super::ChangeKind::Inserted && c.slide == 1));
    }

    /// A deck with one slide: a table whose cell has a picture fill, a picture background and a
    /// transition sound. `tag` starts the bytes of each.
    fn media_deck(tag: &str) -> deckcraft_model::Presentation {
        use std::sync::Arc;

        use deckcraft_model::style::PictureFill;
        use deckcraft_model::{Background, Fill, Shape, ShapeId, ShapeKind, Table, Transition, defaults};

        let mut p = defaults::new_presentation(None);
        let cell = p.add_media("cell.png", "image/png", format!("{tag} cell").into_bytes()).expect("media");
        let back = p.add_media("back.png", "image/png", format!("{tag} background").into_bytes()).expect("media");
        let sound = p.add_media("sound.wav", "audio/wav", format!("{tag} sound").into_bytes()).expect("media");
        let mut t = Table::new(1, 1, 100.0, 40.0);
        t.rows[0].cells[0].fill = Some(Fill::Picture(PictureFill { media: cell, ..Default::default() }));
        let id = ShapeId(p.alloc_id().expect("id"));
        let mut s = (*p.slides.first().cloned().unwrap_or_default()).clone();
        s.shapes.push(Shape { id, kind: ShapeKind::Table(t), ..Default::default() });
        s.background = Some(Background::Fill { fill: Fill::Picture(PictureFill { media: back, ..Default::default() }) });
        s.transition = Some(Transition { kind: "fade".into(), sound: Some(sound), ..Default::default() });
        p.slides = vec![Arc::new(s)];
        p
    }

    #[test]
    fn an_accepted_slide_keeps_its_cell_picture_background_and_sound() {
        use deckcraft_model::{Background, Fill, MediaId, ShapeKind};

        // Both decks hold the same media ids with different bytes.
        let mut doc = media_deck("open");
        let rev = media_deck("revised");
        let sl = super::adopt(&mut doc, &rev, &rev.slides[0], None).unwrap();
        let bytes = |id: MediaId| doc.media(id).unwrap().data.as_ref().clone();
        let table = sl.shapes.iter().find_map(|x| if let ShapeKind::Table(t) = &x.kind { Some(t) } else { None }).unwrap();
        let Some(Fill::Picture(cell)) = &table.rows[0].cells[0].fill else { panic!("no cell picture") };
        let Some(Background::Fill { fill: Fill::Picture(back) }) = &sl.background else { panic!("no background picture") };
        let sound = sl.transition.as_ref().and_then(|t| t.sound).unwrap();
        assert_eq!(
            [bytes(cell.media), bytes(back.media), bytes(sound)],
            ["revised cell", "revised background", "revised sound"].map(|x| x.as_bytes().to_vec())
        );
        // The open deck's own slide is untouched.
        let own = &doc.slides[0];
        let Some(Background::Fill { fill: Fill::Picture(back) }) = &own.background else { panic!("no background picture") };
        assert_eq!(bytes(back.media), b"open background");
    }

    /// NN6: a slide reset drops the placeholders' stored boxes; comparing it with the copy from
    /// before the reset must not call that a rotation (no stored box is rotation 0).
    #[test]
    fn a_reset_slide_is_not_rotated_against_its_earlier_copy() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "T", "body": "b"})).unwrap();
        let ids: Vec<u32> = s.doc().unwrap().doc.slides[1].shapes.iter().map(|x| x.id.0).collect();
        for id in &ids {
            s.execute("shape.move", &json!({"ids": [id], "dx": 10, "dy": 0})).unwrap();
            s.execute("shape.move", &json!({"ids": [id], "dx": -10, "dy": 0})).unwrap();
        }
        let before = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        s.execute("slide.reset", &json!({"index": 1})).unwrap();
        let v = s.execute("review.compare", &json!({"name": "before.deckcraft", "data": before})).unwrap();
        assert!(!v.to_string().contains("rotated"), "{v}");
    }

    /// A shape both moved and rotated reports both, not only the move.
    #[test]
    fn a_moved_and_rotated_shape_reports_both() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 50]})).unwrap()["id"].as_u64().unwrap();
        let before = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        s.execute("shape.move", &json!({"ids": [id], "dx": 40, "dy": 0})).unwrap();
        s.execute("shape.rotate", &json!({"ids": [id], "deg": 30})).unwrap();
        let v = s.execute("review.compare", &json!({"name": "before.deckcraft", "data": before})).unwrap().to_string();
        assert!(v.contains("moved") && v.contains("rotated"), "{v}");
    }

    /// A property no other check covers (here the alt text) is reported beside a flip.
    #[test]
    fn a_flipped_shape_with_new_alt_text_reports_both() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 50]})).unwrap()["id"].as_u64().unwrap();
        let before = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        s.execute("shape.flip", &json!({"ids": [id]})).unwrap();
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
        sl.shapes.iter_mut().find(|x| x.id.0 as u64 == id).unwrap().descr = "A red box".into();
        let v = s.execute("review.compare", &json!({"name": "before.deckcraft", "data": before})).unwrap().to_string();
        assert!(v.contains("flipped") && v.contains("properties"), "{v}");
    }

    /// A flip and a change of shape (rectangle to ellipse) are both reported.
    #[test]
    fn a_flipped_shape_that_changed_shape_reports_both() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 50]})).unwrap()["id"].as_u64().unwrap();
        let before = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        s.execute("shape.flip", &json!({"ids": [id]})).unwrap();
        s.execute("shape.change", &json!({"ids": [id], "preset": "ellipse"})).unwrap();
        let v = s.execute("review.compare", &json!({"name": "before.deckcraft", "data": before})).unwrap().to_string();
        assert!(v.contains("flipped") && v.contains("shape\""), "{v}");
    }

    /// A placeholder with no box of its own is drawn with its layout's rotation; setting it to 0
    /// on the slide is a rotation change, and compare says so.
    #[test]
    fn an_inherited_rotation_counts_when_compared() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "titleOnly", "title": "T"})).unwrap();
        s.execute("slide.reset", &json!({"index": 1})).unwrap();
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let layout = doc.slides[1].layout;
        let title = |sh: &deckcraft_model::Shape| sh.ph.as_ref().is_some_and(|p| matches!(p.kind, deckcraft_model::PhType::Title));
        let (mi, li) = doc.masters.iter().enumerate().find_map(|(m, x)| x.layouts.iter().position(|l| l.id == layout).map(|l| (m, l))).unwrap();
        let ph = std::sync::Arc::make_mut(&mut doc.masters[mi]).layouts[li].shapes.iter_mut().find(|x| title(x)).unwrap();
        let mut x = ph.xfrm.unwrap();
        x.rot = 30.0;
        ph.xfrm = Some(x);
        assert!(doc.slides[1].shapes.iter().find(|x| title(x)).unwrap().xfrm.is_none(), "the title inherits its box");
        let before = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let sl = std::sync::Arc::make_mut(&mut doc.slides[1]);
        let t = sl.shapes.iter_mut().find(|x| title(x)).unwrap();
        x.rot = 0.0;
        t.xfrm = Some(x);
        let v = s.execute("review.compare", &json!({"name": "before.deckcraft", "data": before})).unwrap();
        assert!(v.to_string().contains("rotated"), "{v}");
    }

    /// The file's placeholder inherits an unturned box from its layout while this deck's layout
    /// turns it: accepting stores the file's box on the placeholder, so the slide is drawn as in the
    /// file and nothing is left to accept.
    #[test]
    fn accepting_an_inherited_box_takes_the_files_box() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "titleOnly", "title": "T"})).unwrap();
        s.execute("slide.reset", &json!({"index": 1})).unwrap();
        let file = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
        let title = |sh: &deckcraft_model::Shape| sh.ph.as_ref().is_some_and(|p| matches!(p.kind, deckcraft_model::PhType::Title));
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let layout = doc.slides[1].layout;
        let (mi, li) = doc.masters.iter().enumerate().find_map(|(m, x)| x.layouts.iter().position(|l| l.id == layout).map(|l| (m, l))).unwrap();
        let ph = std::sync::Arc::make_mut(&mut doc.masters[mi]).layouts[li].shapes.iter_mut().find(|x| title(x)).unwrap();
        let mut x = ph.xfrm.unwrap();
        x.rot = 30.0;
        ph.xfrm = Some(x);
        let v = s.execute("review.compare", &json!({"name": "file.deckcraft", "data": file})).unwrap();
        assert!(v.to_string().contains("rotated"), "{v}");
        s.execute("review.accept", &json!({"all": true})).unwrap();
        let st = s.doc().unwrap();
        let t = st.doc.slides[1].shapes.iter().find(|x| title(x)).unwrap();
        assert_eq!(t.xfrm.map(|x| x.rot), Some(0.0), "the file's box is stored: {:?}", t.xfrm);
        let v = s.execute("review.compare", &json!({"name": "file.deckcraft", "data": file})).unwrap();
        assert!(v["changes"].as_array().is_some_and(|c| c.is_empty()), "nothing left to accept: {v}");
    }

    #[test]
    fn each_change_says_which_side_it_is_on() {
        let (mut s, rev, _) = decks();
        let v = s.execute("review.compare", &json!({"name": "rev.deckcraft", "data": rev})).unwrap();
        for c in v["changes"].as_array().unwrap() {
            assert_eq!(c["number"].as_u64().unwrap(), c["slide"].as_u64().unwrap() + 1, "{c}");
            match c["kind"].as_str().unwrap() {
                "deleted" => assert_eq!(c["onlyIn"], "deck", "{c}"),
                "inserted" => assert_eq!(c["onlyIn"], "file", "{c}"),
                _ => assert!(c.get("onlyIn").is_none(), "{c}"),
            }
        }
        // A shape only in the open deck reads as only in the deck.
        s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10.0, 10.0, 40.0, 40.0]})).unwrap();
        let v = s.execute("review.revisions", &json!({})).unwrap();
        assert!(v.to_string().contains("deleted (only in the deck)"), "{v}");
    }

    #[test]
    fn accept_one_then_all_makes_the_decks_equal_and_undoes() {
        let (mut s, rev, n) = decks();
        s.execute("review.compare", &json!({"name": "rev.deckcraft", "data": rev})).unwrap();
        let before = s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().len();
        s.execute("review.accept", &json!({"index": 0})).unwrap();
        let after = s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().len();
        assert_eq!(after, before - 1);
        assert!(s.doc().unwrap().doc.slides[0].shapes.iter().any(|x| x.text.as_ref().is_some_and(|t| t.text().contains("Revised title"))));
        s.execute("review.accept", &json!({"all": true})).unwrap();
        let left = s.execute("review.revisions", &json!({})).unwrap();
        assert!(left["changes"].as_array().unwrap().is_empty(), "{left}");
        assert!(s.doc().unwrap().doc.validate().is_empty(), "{:?}", s.doc().unwrap().doc.validate());
        assert_eq!(s.doc().unwrap().doc.slides.len(), n);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().len(), before);
        s.execute("review.endCompare", &json!({})).unwrap();
        assert!(s.execute("review.revisions", &json!({})).is_err());
        assert!(s.execute("review.accept", &json!({"all": true})).is_err());
    }

    #[test]
    fn accepted_slides_keep_sections_and_custom_shows_in_step() {
        let (mut s, rev, _) = decks();
        let ids = |s: &Session| -> Vec<deckcraft_model::SlideId> { s.doc().unwrap().doc.slides.iter().map(|x| x.id).collect() };
        let before = ids(&s);
        assert!(!s.doc().unwrap().doc.sections.is_empty(), "the sample deck has sections");
        let show: Vec<_> = before.iter().take(3).copied().collect();
        s.edit(|doc, _| {
            doc.custom_shows = vec![deckcraft_model::CustomShow { name: "Short".into(), slides: show.clone() }];
            Ok(())
        })
        .unwrap();
        s.execute("review.compare", &json!({"name": "rev.deckcraft", "data": rev})).unwrap();
        s.execute("review.accept", &json!({"all": true})).unwrap();

        let st = s.doc().unwrap();
        let after = ids(&s);
        let gone = before[1];
        assert!(!after.contains(&gone), "the revision deleted slide 2");
        let in_sections: Vec<_> = st.doc.sections.iter().flat_map(|x| x.slides.iter().copied()).collect();
        assert_eq!(in_sections, after, "every slide is in one section, in deck order, and no section keeps the deleted slide");
        let new = st.doc.slides.iter().find(|x| super::slide_title(x) == "Brand new").unwrap().id;
        assert!(st.doc.section_of(new).is_some(), "the inserted slide joins a section");
        assert!(!st.doc.custom_shows[0].slides.contains(&gone), "the deleted slide leaves the custom show");
        assert_eq!(st.doc.custom_shows[0].slides.len(), show.len() - 1);
    }

    #[test]
    fn reject_keeps_the_open_deck_and_accept_all_skips_rejected_revisions() {
        let (mut s, rev, n) = decks();
        s.execute("review.compare", &json!({"name": "rev.deckcraft", "data": rev})).unwrap();
        let before = s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().clone();
        let ins = before.iter().position(|c| c["kind"] == "inserted").unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("review.reject", &json!({"index": ins})).unwrap()["rejected"], 1);
        assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc), "rejecting leaves the open deck as it is");
        let left = s.execute("review.revisions", &json!({})).unwrap();
        assert_eq!(kinds(&left).len(), before.len() - 1);
        assert!(!kinds(&left).contains(&"inserted".into()), "{left}");
        // Accept All takes the rest, never the rejected slide.
        s.execute("review.accept", &json!({"all": true})).unwrap();
        let st = s.doc().unwrap();
        assert_eq!(st.doc.slides.len(), n - 1, "the deleted slide goes, the rejected insertion never comes");
        assert!(!st.doc.slides.iter().any(|x| super::slide_title(x) == "Brand new"));
        assert!(s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "rejecting is not an undo step");
        // Reject All: nothing left to review, the deck as it was; Accept All then has nothing to take.
        assert_eq!(s.execute("review.reject", &json!({"all": true})).unwrap()["rejected"], before.len() - 1);
        assert!(s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().is_empty());
        assert!(s.execute("review.accept", &json!({"all": true})).is_err());
        assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc));
        assert!(s.execute("review.reject", &json!({"all": true})).is_err(), "nothing left to reject");
        assert!(s.execute("review.reject", &json!({})).is_err());
        s.execute("review.endCompare", &json!({})).unwrap();
        assert!(s.execute("review.reject", &json!({"index": 0})).is_err());
    }

    /// A slide whose move is rejected stays, and doesn't say where the others go.
    #[test]
    fn a_rejected_move_places_no_other_slide() {
        let mut s = Session::with_new();
        for _ in 0..2 {
            s.execute("slide.new", &json!({})).unwrap();
        }
        let ids = |p: &deckcraft_model::Presentation| p.slides.iter().map(|x| x.id).collect::<Vec<_>>();
        let doc = s.doc().unwrap().doc.clone();
        let [a, b, _] = ids(&doc)[..] else { panic!("three slides") };
        // The open deck is A, B; the revised one B, A, X.
        let (mut open, mut revised) = (doc.as_ref().clone(), doc.as_ref().clone());
        open.slides.truncate(2);
        revised.slides.swap(0, 1);
        let none = Default::default();
        let change = super::diff(&open, &revised, false, &none).into_iter().find(|c| c.to.is_some()).unwrap();
        let mut c = super::Compare {
            name: "rev".into(),
            revised: std::sync::Arc::new(revised),
            by_position: false,
            rejected: Default::default(),
            stay: Default::default(),
        };
        c.reject(&open, &change);
        let left = super::pending(&open, &c);
        assert_eq!(left.len(), 1, "{left:?}");
        super::accept(&mut open, &c.revised, &left[0]).unwrap();
        assert_eq!(ids(&open)[..2], [a, b]);
        assert_eq!(open.slides.len(), 3);
        assert!(super::pending(&open, &c).is_empty());
    }

    #[test]
    fn rejecting_one_revision_keeps_the_others_in_order() {
        let (mut s, rev, _) = decks();
        s.execute("review.compare", &json!({"name": "rev.deckcraft", "data": rev})).unwrap();
        let before = s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().clone();
        assert!(s.execute("review.reject", &json!({"index": before.len()})).is_err());
        s.execute("review.reject", &json!({"index": 0})).unwrap();
        let left = s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().clone();
        assert_eq!(left.as_slice(), &before[1..], "the rejected one goes, the others stay in order");
    }

    #[test]
    fn unrelated_decks_match_by_position_and_bad_input_fails() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "title", "title": "A"})).unwrap();
        let mut other = Session::with_new();
        other.execute("slide.new", &json!({"layout": "title", "title": "B"})).unwrap();
        other.execute("slide.new", &json!({"layout": "title", "title": "C"})).unwrap();
        let data = other.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap()["data"].as_str().unwrap().to_string();
        let v = s.execute("review.compare", &json!({"name": "o.pptx", "data": data})).unwrap();
        assert!(kinds(&v).contains(&"inserted".into()), "{v}");
        s.execute("review.accept", &json!({"all": true})).unwrap();
        assert!(s.execute("review.revisions", &json!({})).unwrap()["changes"].as_array().unwrap().is_empty());
        assert!(s.doc().unwrap().doc.validate().is_empty());
        assert!(s.execute("review.compare", &json!({"data": "!!"})).is_err());
        assert!(s.execute("review.compare", &json!({"name": "x.bin", "data": "AAAA"})).is_err());
        assert!(s.execute("review.compare", &json!({})).is_err());
        assert!(s.execute("review.accept", &json!({"index": 999})).is_err());
    }

    fn slide_texts(s: &Session) -> Vec<String> {
        s.doc().unwrap().doc.slides.iter().map(|sl| sl.shapes.iter().filter_map(|x| x.text.as_ref()).map(|t| t.text()).collect::<String>()).collect()
    }

    /// By position, a rejected revision stays rejected when a slide is inserted into the open deck
    /// and the same revised slide now pairs with a different open slide.
    #[test]
    fn a_rejected_positional_revision_stays_rejected_after_a_slide_is_inserted() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "title", "title": "A"})).unwrap();
        let mut other = Session::with_new();
        other.execute("slide.new", &json!({"layout": "title", "title": "B"})).unwrap();
        let data = other.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap()["data"].as_str().unwrap().to_string();
        let v = s.execute("review.compare", &json!({"name": "o.pptx", "data": data})).unwrap();
        assert_eq!(v["byPosition"], true, "{v}");
        let changed = |v: &Value| -> Vec<u64> {
            v["changes"].as_array().unwrap().iter().filter(|c| c["kind"] == "changed").map(|c| c["revised"].as_u64().unwrap()).collect()
        };
        let revised = changed(&v);
        let last = *revised.last().expect("a changed slide");
        let at = v["changes"].as_array().unwrap().iter().position(|c| c["revised"] == last).unwrap();
        s.execute("review.reject", &json!({"index": at})).unwrap();
        // A new slide at the front shifts every open slide down by one.
        s.execute("slide.new", &json!({"layout": "title", "title": "N"})).unwrap();
        let n_at = slide_texts(&s).iter().position(|t| t.contains('N')).unwrap();
        s.execute("slide.move", &json!({"from": n_at, "to": 0})).unwrap();
        assert_eq!(slide_texts(&s).iter().position(|t| t.contains('N')), Some(0));
        let now = s.execute("review.revisions", &json!({})).unwrap();
        assert!(!changed(&now).contains(&last), "{now}");
        s.execute("review.accept", &json!({"all": true})).unwrap();
        let texts = slide_texts(&s);
        assert!(!texts.iter().any(|t| t.contains('B')), "{texts:?}");
    }

    /// By position, inserting a slide before a rejected pair pushes the pair's open slide past the
    /// end of the revised deck; it must not turn into a deletion that Accept All carries out.
    #[test]
    fn a_rejected_positional_revision_does_not_become_a_deletion_when_a_slide_is_inserted() {
        let mut s = Session::with_new();
        let mut other = Session::with_new();
        for t in ["A", "X"] {
            s.execute("slide.new", &json!({"layout": "title", "title": t})).unwrap();
        }
        for t in ["B", "Y"] {
            other.execute("slide.new", &json!({"layout": "title", "title": t})).unwrap();
        }
        let data = other.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap()["data"].as_str().unwrap().to_string();
        let v = s.execute("review.compare", &json!({"name": "o.pptx", "data": data})).unwrap();
        assert_eq!(v["byPosition"], true, "{v}");
        let changes = v["changes"].as_array().unwrap();
        let last = changes.iter().filter(|c| c["kind"] == "changed").map(|c| c["revised"].as_u64().unwrap()).max().expect("a changed slide");
        let at = changes.iter().position(|c| c["kind"] == "changed" && c["revised"] == last).unwrap();
        let open_id = s.doc().unwrap().doc.slides[last as usize].id;
        s.execute("review.reject", &json!({"index": at})).unwrap();
        s.execute("slide.new", &json!({"layout": "title", "title": "N"})).unwrap();
        let n_at = slide_texts(&s).iter().position(|t| t.contains('N')).unwrap();
        s.execute("slide.move", &json!({"from": n_at, "to": 0})).unwrap();
        s.execute("review.accept", &json!({"all": true})).unwrap();
        assert!(s.doc().unwrap().doc.slides.iter().any(|sl| sl.id == open_id), "the open slide whose revision was rejected was deleted");
    }
}
