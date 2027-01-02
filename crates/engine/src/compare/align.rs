//! Pairing the slides and objects of a compared file with those of the open presentation.
//!
//! A `.deckcraft` copy has the ids of the presentation it was copied from. Other formats get theirs
//! on opening, in reading order, so in two files the same id names different things: the compared
//! presentation is given the open one's ids here, by what the slides hold.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use deckcraft_model::text::TextBody;
use deckcraft_model::{LayoutId, MediaId, Presentation, Shape, ShapeId, ShapeKind, Slide, SlideId, walk};

use crate::media_refs::visit_mut;

/// Two slides with less than this in common are different slides, unless they share a title.
const ALIKE: f64 = 0.5;
/// New ids start this far past the ones in use: the open presentation gives out its own while it is
/// being compared.
const GAP: u32 = 100_000;
/// Slides left after pairing the equal ones are compared one by one, up to this many times.
const MAX_SCORED: usize = 1_000_000;

/// Give the slides, objects, layouts and media of `rev` the ids of their match in `cur`, and the ones
/// without a match ids of their own. Returns whether the slides matched by what they hold; when none
/// did they match by position. `None` when there are no ids left to give.
pub fn align(cur: &Presentation, rev: &mut Presentation) -> Option<bool> {
    let mut ids = Fresh(cur.next_id.max(rev.next_id).checked_add(GAP)?);
    let layouts = layout_ids(cur, rev, &mut ids)?;
    let media = share_media(cur, rev, &mut ids)?;
    let pairs = slide_pairs(cur, rev, &media);
    let related = pairs.is_some();
    let pairs = pairs.unwrap_or_else(|| (0..cur.slides.len().min(rev.slides.len())).map(|i| (i, i)).collect());
    let mut slides: HashMap<SlideId, SlideId> = HashMap::new();
    for (j, s) in rev.slides.iter().enumerate() {
        let id = match pairs.get(&j).and_then(|i| cur.slides.get(*i)) {
            Some(open) => open.id,
            None => SlideId(ids.next()?),
        };
        slides.insert(s.id, id);
    }
    for (j, slide) in rev.slides.iter_mut().enumerate() {
        let slide = Arc::make_mut(slide);
        follow(&mut slide.id, &slides);
        follow(&mut slide.layout, &layouts);
        let mut shapes = HashMap::new();
        if let Some(open) = pairs.get(&j).and_then(|i| cur.slides.get(*i)) {
            pair_shapes(&open.shapes, &slide.shapes, &mut shapes, 0);
        }
        let mut left = vec![];
        walk(&slide.shapes, &mut |s, _| {
            if !shapes.contains_key(&s.id) {
                left.push(s.id);
            }
        });
        for id in left {
            shapes.insert(id, ShapeId(ids.next()?));
        }
        rename(&mut slide.shapes, &shapes, 0);
        crate::cmd::reuse::remap_connectors(&mut slide.shapes, &shapes, 0);
        crate::cmd::reuse::relink_shapes(None, &mut slide.shapes, &slides, &mut 0, 0);
        crate::cmd::reuse::relink_text(&mut slide.notes, &[], false, &slides, &mut 0);
        for a in &mut slide.animations {
            follow(&mut a.shape, &shapes);
            if let Some(t) = &mut a.trigger {
                follow(t, &shapes);
            }
        }
        for s in slide.comments.iter_mut().filter_map(|c| c.shape.as_mut()) {
            follow(s, &shapes);
        }
        if let Some(open) = pairs.get(&j).and_then(|i| cur.slides.get(*i)) {
            super::noise::settle(&open.shapes, &mut slide.shapes, &media, 0);
            // The same picture behind the slide, or sound of its transition, by another of its copies.
            let mut first = Slide { background: open.background.clone(), transition: open.transition.clone(), ..Default::default() };
            visit_mut::slide(&mut first, &mut |id: &mut MediaId| follow(id, &media));
            if first.background == slide.background {
                slide.background.clone_from(&open.background);
            }
            if first.transition == slide.transition {
                slide.transition.clone_from(&open.transition);
            }
        }
    }
    rev.next_id = ids.0;
    Some(related)
}

struct Fresh(u32);

impl Fresh {
    fn next(&mut self) -> Option<u32> {
        self.0 = self.0.checked_add(1)?;
        Some(self.0)
    }
}

fn follow<T: Copy + Eq + Hash>(id: &mut T, map: &HashMap<T, T>) {
    *id = map.get(id).copied().unwrap_or(*id);
}

/// Layouts match by name, in order. Renames them in `rev` and returns the new ids.
fn layout_ids(cur: &Presentation, rev: &mut Presentation, ids: &mut Fresh) -> Option<HashMap<LayoutId, LayoutId>> {
    let mut by_name: HashMap<&str, Vec<LayoutId>> = HashMap::new();
    for l in cur.masters.iter().rev().flat_map(|m| m.layouts.iter().rev()) {
        by_name.entry(l.name.as_str()).or_default().push(l.id);
    }
    let mut out = HashMap::new();
    for m in &mut rev.masters {
        for l in &mut Arc::make_mut(m).layouts {
            let id = match by_name.get_mut(l.name.as_str()).and_then(Vec::pop) {
                Some(id) => id,
                None => LayoutId(ids.next()?),
            };
            out.insert(l.id, id);
            l.id = id;
        }
    }
    Some(out)
}

/// The same picture or file goes by the same id in both, so objects that show it are equal.
/// Returns the first copy of each one in `cur`.
fn share_media(cur: &Presentation, rev: &mut Presentation, ids: &mut Fresh) -> Option<HashMap<MediaId, MediaId>> {
    let mut open: HashMap<(&[u8], Option<&str>), MediaId> = HashMap::new();
    let mut first = HashMap::new();
    for m in &cur.media {
        first.insert(m.id, *open.entry((m.data.as_slice(), m.link.as_deref())).or_insert(m.id));
    }
    let mut map = HashMap::new();
    for m in &mut rev.media {
        let id = match open.get(&(m.data.as_slice(), m.link.as_deref())) {
            Some(id) => *id,
            None => MediaId(ids.next()?),
        };
        map.entry(m.id).or_insert(id);
        m.id = id;
    }
    let f: &mut visit_mut::F = &mut |id: &mut MediaId| follow(id, &map);
    for s in &mut rev.slides {
        visit_mut::slide(Arc::make_mut(s), f);
    }
    for m in rev.masters.iter_mut().chain(&mut rev.notes_master).chain(&mut rev.handout_master) {
        visit_mut::master(Arc::make_mut(m), f);
    }
    visit_mut::list(&mut rev.default_text_style, f);
    for t in &mut rev.table_styles {
        visit_mut::table_style(t, f);
    }
    for e in &mut rev.embedded_fonts {
        visit_mut::font(e, f);
    }
    // An object that settles as its match names the copy that one shows, so `rev` has them all.
    let shared: HashSet<MediaId> = rev.media.iter().map(|m| m.id).collect();
    let copies = cur.media.iter().filter(|m| first.get(&m.id).is_some_and(|f| *f != m.id && shared.contains(f)));
    rev.media.extend(copies.cloned());
    Some(first)
}

/// The open slide (index) of each compared one: first the slides with the same contents, then the
/// most alike; among equals, the nearest. `None` when only empty slides match: the two are unrelated.
fn slide_pairs(cur: &Presentation, rev: &Presentation, media: &HashMap<MediaId, MediaId>) -> Option<HashMap<usize, usize>> {
    let ours: Vec<_> = cur.slides.iter().map(|s| contents(s, media)).collect();
    let theirs: Vec<_> = rev.slides.iter().map(|s| contents(s, media)).collect();
    let related = |pairs: HashMap<usize, usize>| pairs.keys().any(|j| theirs.get(*j).is_some_and(|w| !w.is_empty())).then_some(pairs);
    let mut pairs = HashMap::new();
    let mut taken = HashSet::new();
    let mut same: HashMap<&[String], Vec<usize>> = HashMap::new();
    for (i, words) in ours.iter().enumerate() {
        same.entry(words.as_slice()).or_default().push(i);
    }
    let mut repeats: HashMap<&[String], usize> = HashMap::new();
    for words in &theirs {
        *repeats.entry(words.as_slice()).or_default() += 1;
    }
    let mut take = |pairs: &mut HashMap<usize, usize>, j: usize, choose: &dyn Fn(&[usize]) -> Option<usize>| {
        if pairs.contains_key(&j) {
            return;
        }
        let Some(open) = theirs.get(j).and_then(|w| same.get_mut(w.as_slice())) else { return };
        if let Some(i) = choose(open) {
            open.retain(|o| *o != i);
            taken.insert(i);
            pairs.insert(j, i);
        }
    };
    // Repeated contents say little: those slides go with their neighbours, in both directions.
    for (j, words) in theirs.iter().enumerate() {
        if repeats.get(words.as_slice()) == Some(&1) {
            take(&mut pairs, j, &|open| if let [i] = open { Some(*i) } else { None });
        }
    }
    for j in 1..theirs.len() {
        if let Some(i) = pairs.get(&(j - 1)).map(|i| i + 1) {
            take(&mut pairs, j, &|open| open.contains(&i).then_some(i));
        }
    }
    for j in (0..theirs.len()).rev() {
        if let Some(i) = pairs.get(&(j + 1)).and_then(|i| i.checked_sub(1)) {
            take(&mut pairs, j, &|open| open.contains(&i).then_some(i));
        }
    }
    for j in 0..theirs.len() {
        take(&mut pairs, j, &|open| open.iter().copied().min_by_key(|i| i.abs_diff(j)));
    }
    let left_cur: Vec<_> =
        ours.iter().zip(&cur.slides).enumerate().filter(|(i, _)| !taken.contains(i)).map(|(i, (w, s))| (i, w, s.title())).collect();
    let left_rev: Vec<_> =
        theirs.iter().zip(&rev.slides).enumerate().filter(|(j, _)| !pairs.contains_key(j)).map(|(j, (w, s))| (j, w, s.title())).collect();
    if left_cur.len().saturating_mul(left_rev.len()) > MAX_SCORED {
        return related(pairs);
    }
    let mut found = vec![];
    for (j, their, title) in &left_rev {
        for (i, our, open_title) in &left_cur {
            let score = alike(their, our);
            if score >= ALIKE || (!title.trim().is_empty() && title == open_title) {
                found.push((score, i.abs_diff(*j), *j, *i));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, _, j, i) in found {
        if !pairs.contains_key(&j) && taken.insert(i) {
            pairs.insert(j, i);
        }
    }
    related(pairs)
}

/// The words, pictures, charts and other objects of a slide, sorted. `media` gives the first copy of
/// each repeated picture, so equal ones have one name.
fn contents(slide: &Slide, media: &HashMap<MediaId, MediaId>) -> Vec<String> {
    let mut words = vec![];
    let mut pictures = vec![];
    let mut add = |t: &TextBody| words.extend(t.text().split_whitespace().map(str::to_lowercase));
    walk(&slide.shapes, &mut |s, _| {
        s.text.iter().for_each(&mut add);
        match &s.kind {
            ShapeKind::Table(t) => t.rows.iter().flat_map(|r| &r.cells).for_each(|c| add(&c.text)),
            ShapeKind::Picture { fill } => pictures.push(format!("picture {}", media.get(&fill.media).unwrap_or(&fill.media).0)),
            ShapeKind::Chart(_) | ShapeKind::Opaque { .. } => pictures.push(format!("{} {}", s.kind_name(), s.name)),
            _ => {}
        }
    });
    words.append(&mut pictures);
    words.sort_unstable();
    words
}

/// How much two sorted lists have in common, from 0 to 1.
fn alike(a: &[String], b: &[String]) -> f64 {
    let (mut x, mut y) = (a.iter().peekable(), b.iter().peekable());
    let mut common = 0u32;
    while let (Some(p), Some(q)) = (x.peek(), y.peek()) {
        match p.cmp(q) {
            std::cmp::Ordering::Less => drop(x.next()),
            std::cmp::Ordering::Greater => drop(y.next()),
            std::cmp::Ordering::Equal => {
                common += 1;
                x.next();
                y.next();
            }
        }
    }
    2.0 * f64::from(common) / (a.len() + b.len()).max(1) as f64
}

/// Objects match by name and kind, in order; the ones inside a group, within its match.
fn pair_shapes(cur: &[Shape], rev: &[Shape], map: &mut HashMap<ShapeId, ShapeId>, depth: usize) {
    if depth > 64 {
        return;
    }
    let mut open: HashMap<(&str, &str), Vec<&Shape>> = HashMap::new();
    for s in cur.iter().rev() {
        open.entry((s.name.as_str(), s.kind_name())).or_default().push(s);
    }
    for s in rev {
        if let Some(o) = open.get_mut(&(s.name.as_str(), s.kind_name())).and_then(Vec::pop) {
            map.insert(s.id, o.id);
            pair_shapes(o.children(), s.children(), map, depth + 1);
        }
    }
}

fn rename(shapes: &mut [Shape], map: &HashMap<ShapeId, ShapeId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for s in shapes {
        follow(&mut s.id, map);
        if let Some(ch) = s.children_mut() {
            rename(ch, map, depth + 1);
        }
    }
}
