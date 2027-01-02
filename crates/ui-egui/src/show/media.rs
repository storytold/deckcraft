use super::{Click, HitShape, Hyperlink, PlacedShape, Presentation, Rect, ShapeId, Show, pos2, vec2};
use crate::media::{MediaHost, Owner};
use craft::behavior::kurbo::Point;
use craft::behavior::{CanvasView, Proposal};
use craft::timeline::ui::transport::MediaControls;
use craft::ui::contract::ShowContainer as _;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::{Env, Word};
use deckcraft_anim::AnimState;

/// The media-host voice for slide transition sounds (no shape has this id).
pub(crate) const TRANSITION_SOUND: ShapeId = ShapeId(u32::MAX);

impl Show {
    /// Bind voices to the current slide before applying that tick's authored media cues.
    pub(crate) fn sync_media(&mut self, media: &mut MediaHost, doc_uid: u64, doc: &Presentation) {
        show_media(media, self, doc_uid, doc);
        run_media_cues(media, self, doc_uid, doc);
    }
}

/// Start the media of a newly shown slide: media from the previous slide stops unless it plays
/// across slides; media set to start automatically plays. Everything stops at the end.
fn show_media(media: &mut MediaHost, show: &mut Show, doc_uid: u64, doc: &Presentation) {
    let cur = if show.ended { None } else { Some(show.state.slide) };
    if show.media_slide == cur {
        return;
    }
    show.media_slide = cur;
    let transition_only = show.preview_only && !show.autoplay;
    let trans = cur.and_then(|i| doc.slides.get(i)).and_then(|s| s.transition.as_ref());
    let sound = trans.and_then(|t| t.sound);
    let sound_loop = trans.is_some_and(|t| t.sound_loop);
    // [Stop Previous Sound] ends a transition sound still playing.
    let stop_previous = trans.is_some_and(|t| t.stop_sound);
    let keep: Vec<ShapeId> = match cur {
        Some(i) => media
            .ids()
            .into_iter()
            .filter(|id| !transition_only && media.clip(*id).is_some_and(|c| crate::media::carries_over(c, doc, *id, i)))
            // A transition sound plays to its end, as in PowerPoint, unless the new slide has its own.
            .chain((sound.is_none() && !stop_previous).then_some(TRANSITION_SOUND).filter(|id| media.is_playing(*id)))
            .collect(),
        None => vec![],
    };
    for id in media.ids() {
        if !keep.contains(&id) {
            media.stop(id);
        }
    }
    if let Some(sound_id) = sound {
        // Loop Until Next Sound: it repeats until another slide's sound or Stop Previous Sound.
        let clip = deckcraft_model::MediaClip { media: sound_id, volume: 1.0, loop_play: sound_loop, ..Default::default() };
        media.play(doc_uid, doc, TRANSITION_SOUND, &clip, None, Owner::Show);
    }
    if !transition_only && let Some(i) = cur {
        for (id, _, clip) in crate::media::slide_media(doc, i) {
            if clip.autoplay && !keep.contains(&id) {
                media.play(doc_uid, doc, id, &clip, None, Owner::Show);
            }
        }
    }
}

/// Carry out the media effects the show's steps set off: Play starts from the beginning unless
/// the clip is already playing, Pause toggles, Stop stops.
fn run_media_cues(media: &mut MediaHost, show: &mut Show, doc_uid: u64, doc: &Presentation) {
    if show.preview_only && !show.autoplay {
        show.media_cues.clear();
        return;
    }
    for (id, effect) in std::mem::take(&mut show.media_cues) {
        let Some(clip) = crate::media::find_clip(doc, id, Some(show.state.slide)) else { continue };
        match effect.as_str() {
            "pause" => media.toggle(doc_uid, doc, id, &clip, Owner::Show),
            "stop" => media.stop(id),
            // Already playing (it also starts automatically): leave it running.
            _ if media.is_playing(id) => {}
            _ => media.play(doc_uid, doc, id, &clip, Some(0.0), Owner::Show),
        }
    }
}

/// The widest a clip's playback bar grows.
const BAR_WIDEST: f32 = 420.0;

/// The height of a clip's playback bar as the show draws it: the over-picture media controls.
pub(super) fn media_bar_height(ctx: &egui::Context, env: &Env) -> f32 {
    Stack::new()
        .measure_with_env(ctx, env, Proposal::Width(BAR_WIDEST), |ui, _| {
            MediaControls::new(Word::plain("Media controls"), 0.0, 1.0).over_picture().show(ui)
        })
        .y
}

/// Playback bar `h` high for one clip: along the bottom inside a large shape, just under a small icon.
fn media_bar_rect(shape: Rect, h: f32) -> Rect {
    let w = shape.width().clamp(160.0, BAR_WIDEST);
    if shape.height() >= h + 16.0 && shape.width() >= 160.0 {
        Rect::from_min_size(pos2(shape.min.x + 4.0, shape.max.y - h - 4.0), vec2((shape.width() - 8.0).min(w), h))
    } else {
        Rect::from_min_size(pos2(shape.center().x - w / 2.0, shape.max.y + 4.0), vec2(w, h))
    }
}
fn current_hidden<'a>(show: &'a Show, doc: &Presentation, slide: usize) -> std::borrow::Cow<'a, [ShapeId]> {
    show.frames.hidden(slide).map(std::borrow::Cow::Borrowed).unwrap_or_else(|| super::render::hidden_on_entry(doc, slide).into())
}

/// Map visible media through the canvas view before placing its playback bars, `bar_height` high.
pub(super) fn slide_media_bars(
    view: CanvasView,
    doc: &Presentation,
    slide: usize,
    bar_height: f32,
    hidden: &[ShapeId],
) -> Vec<(ShapeId, deckcraft_model::MediaClip, Rect, Rect)> {
    crate::media::slide_media(doc, slide)
        .into_iter()
        .filter(|(id, _, _)| !hidden.contains(id))
        .map(|(id, x, clip)| {
            let r = Rect::from_two_pos(view.to_screen(Point::new(x.x, x.y)), view.to_screen(Point::new(x.x + x.w, x.y + x.h)));
            let bar = media_bar_rect(r, bar_height);
            (id, clip, r, bar)
        })
        .collect()
}

/// The clip whose bar or shape is under the pointer, when Show Media Controls is on.
pub(super) fn media_bar_target(
    doc: &Presentation,
    show: &Show,
    view: CanvasView,
    at: Point,
    bar_height: f32,
) -> Option<(ShapeId, deckcraft_model::MediaClip, Rect)> {
    if !doc.show.show_media_controls || show.pen || show.ended || show.blank.is_some() {
        return None;
    }
    let p = view.to_screen(at);
    let hidden = current_hidden(show, doc, show.state.slide);
    let items = slide_media_bars(view, doc, show.state.slide, bar_height, &hidden);
    if let Some((id, clip, _, bar)) = items.iter().rev().find(|(_, _, _, bar)| bar.contains(p)) {
        return Some((*id, clip.clone(), *bar));
    }
    let (id, clip, _, bar) = items.iter().rev().find(|(_, _, r, _)| r.contains(p))?;
    Some((*id, clip.clone(), *bar))
}

/// The visible media shape at the slide-space point.
pub(super) fn media_hit(doc: &Presentation, show: &Show, at: Point) -> Option<(ShapeId, deckcraft_model::MediaClip)> {
    let hidden = current_hidden(show, doc, show.state.slide);
    crate::media::slide_media(doc, show.state.slide)
        .into_iter()
        .rev()
        .filter(|(id, _, _)| !hidden.contains(id))
        .find_map(|(id, x, clip)| (at.x >= x.x && at.x <= x.x + x.w && at.y >= x.y && at.y <= x.y + x.h).then_some((id, clip)))
}

/// What a click on the pointer's spot acts on.
#[derive(Clone)]
pub(super) enum Pick {
    /// A hyperlink in text.
    Text(Hyperlink),
    /// A shape with an action or a triggered animation.
    Shape,
}

/// Identity of a Mouse Over target in one slide's cached placement. A text target identifies
/// a logical span independently of its hyperlink value or its shaped/line-wrapped pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HoverTarget {
    Shape(usize),
    Text(usize),
}

/// The slide's shapes at the pointer, for [`ShowState::click`].
#[derive(Default)]
pub(crate) struct Under {
    shapes: Vec<HitShape>,
    /// Whether each of `shapes` is currently shown (an animation may have hidden it).
    visible: Vec<bool>,
    /// The topmost text link or actionable shape at this pass's pointer.
    pub(super) pick: Option<Pick>,
    pub(super) hover: Option<HoverTarget>,
}

/// Convert a slide-space point back into a shape's own coordinates, undoing its animation.
fn hit_point(point: (f64, f64), shapes: &[PlacedShape], states: &[AnimState], index: usize) -> Option<(f64, f64)> {
    let shape = shapes.get(index)?;
    inverse_transform_point(point, (shape.rect.center().x, shape.rect.center().y), *states.get(index)?)
}

fn inverse_transform_point(p: (f64, f64), center: (f64, f64), state: AnimState) -> Option<(f64, f64)> {
    if state.scale_x.abs() <= f64::EPSILON || state.scale_y.abs() <= f64::EPSILON {
        return None;
    }
    let (x, y) = (p.0 - center.0 - state.offset_x, p.1 - center.1 - state.offset_y);
    let angle = -state.rotate.to_radians();
    let (x, y) = (x * angle.cos() - y * angle.sin(), x * angle.sin() + y * angle.cos());
    Some((center.0 + x / state.scale_x, center.1 + y / state.scale_y))
}

impl Under {
    pub(super) fn visible(&self, id: ShapeId) -> bool {
        self.shapes.iter().zip(&self.visible).find(|(h, _)| h.id == id).is_none_or(|(_, v)| *v)
    }
}

/// What is under the pointer on the shown slide: the slide's shapes with their animation state, the
/// topmost of them that does something when clicked, and a text hyperlink on it. Only shapes that
/// are shown can be clicked, and a shape without an action hides the ones beneath it.
pub(super) fn shapes_under_pointer(show: &mut Show, doc: &Presentation, at: Point, now: f64) -> Option<Under> {
    let (x, y) = (at.x, at.y);
    let i = show.state.slide;
    if show.links.as_ref().is_none_or(|(s, ..)| *s != i) {
        let placed = deckcraft_render::place_slide(doc, i);
        show.links = Some((i, placed.links, placed.shapes, placed.hovers));
        show.hover_layout.clear();
    }
    show.timeline(doc);
    let (Some((_, tl)), Some((_, _, shapes, _))) = (&show.timeline, &show.links) else { return None };
    let (step, plays, stamps) = (show.state.step, show.state.trigger_plays(), show.state.trigger_stamps());
    let t = if show.state.playing { now - show.step_start } else { 0.0 };
    let states: Vec<AnimState> = shapes.iter().map(|s| tl.state_ordered(s.id, None, step, t, &plays, &stamps)).collect();
    // Only grouped scale/rotation can change the point-size text box. Preserve cached authored
    // geometry otherwise, including after a retained scale has returned to identity.
    let layout_key = |shape: &PlacedShape, state: &AnimState| {
        if shape.parent.is_some() { (state.scale_x, state.scale_y, state.rotate) } else { (1.0, 1.0, 0.0) }
    };
    let layout_changed = show.hover_layout.len() != states.len()
        || show.hover_layout.iter().zip(shapes.iter().zip(&states)).any(|(old, (shape, state))| *old != layout_key(shape, state));
    if layout_changed {
        let keys: Vec<_> = shapes.iter().zip(&states).map(|(shape, state)| layout_key(shape, state)).collect();
        let changed = !show.hover_layout.is_empty() || keys.iter().any(|key| *key != (1.0, 1.0, 0.0));
        if changed {
            let state = |id| tl.state_ordered(id, None, step, t, &plays, &stamps).into();
            let placed = deckcraft_render::place_slide_with(doc, i, &deckcraft_render::RenderOpts { state: Some(&state), ..Default::default() });
            show.links = Some((i, placed.links, placed.shapes, placed.hovers));
        }
        show.hover_layout = keys;
    }
    let (_, links, shapes, hovers) = show.links.as_ref()?;
    let point_for = |i: usize| hit_point((x, y), shapes, &states, i);
    let hits: Vec<HitShape> = shapes
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let under_pointer = point_for(i).is_some_and(|(x, y)| s.rect.x0 <= x && x <= s.rect.x1 && s.rect.y0 <= y && y <= s.rect.y1);
            HitShape { id: s.id, parent: s.parent, is_group: s.is_group, link: s.link.as_ref().map(|l| l.action.clone()), under_pointer }
        })
        .collect();
    let hidden = current_hidden(show, doc, i);
    let visible: Vec<bool> = shapes.iter().zip(&states).map(|(s, a)| a.visible && a.opacity > 0.0 && !hidden.contains(&s.id)).collect();
    let mut under = Under { shapes: hits, visible, pick: None, hover: None };
    let shown = |id: ShapeId| under.visible(id);
    // A hyperlink in text applies when its shape is the one on top.
    let top = show.state.top(doc, tl, &under.shapes, &shown);
    let para = |shape, p| super::ParaState::from(tl.state_ordered(shape, Some(p), step, t, &plays, &stamps));
    let text = links.iter().rev().find(|l| {
        let Some(p) = l.para else { return false };
        let Some(i) = shapes.iter().position(|s| s.id == l.shape) else { return false };
        let Some((x, y)) = point_for(i) else { return false };
        if !(l.rect.x0 <= x && x <= l.rect.x1 && l.rect.y0 <= y && y <= l.rect.y1) {
            return false;
        }
        let state = para(l.shape, p);
        if !state.visible || state.opacity <= 0.001 {
            return false;
        }
        let mut at = top;
        (0..=under.shapes.len()).any(|_| match at.and_then(|k| under.shapes.get(k)) {
            Some(h) if h.id == l.shape => true,
            Some(h) => {
                at = h.parent;
                false
            }
            None => false,
        })
    });
    under.pick = match text {
        Some(l) => Some(Pick::Text(l.link.clone())),
        None => show.state.target(doc, tl, &under.shapes, &shown).map(|_| Pick::Shape),
    };
    under.hover = hover_target(at, shapes, hovers, &states, &under, &para);
    Some(under)
}

/// Mouse Over follows the actual transformed geometry and the same drawing order. Its shape
/// action wins over text on that shape (or on a descendant of an actionable group). A visible
/// overlaid shape without an action still blocks the targets beneath it.
fn hover_target(
    at: Point,
    shapes: &[PlacedShape],
    hovers: &[deckcraft_render::PlacedHover],
    states: &[AnimState],
    under: &Under,
    para: &dyn Fn(ShapeId, usize) -> super::ParaState,
) -> Option<HoverTarget> {
    if hovers.is_empty() && !shapes.iter().any(|s| s.hover.is_some()) {
        return None;
    }
    let point_for = |i: usize| shapes.get(i)?.hover_point(at, *states.get(i)?);
    let shown = |mut i: usize| {
        for _ in 0..=shapes.len() {
            let Some(s) = shapes.get(i) else { return false };
            if !under.visible.get(i).copied().unwrap_or(false) || states.get(i).is_none_or(|a| a.opacity <= 0.001) || point_for(i).is_none() {
                return false;
            }
            match s.parent {
                Some(parent) => i = parent,
                None => return true,
            }
        }
        false
    };
    let top = (0..shapes.len()).rev().find(|&i| {
        let s = &shapes[i];
        !(s.is_group && s.hover.is_none())
            && shown(i)
            && point_for(i).is_some_and(|point| {
                s.contains_with(point, |p| para(s.id, p)) || hovers.iter().any(|h| h.shape == s.id && h.contains_with(point, para(h.shape, h.para)))
            })
    })?;
    let mut i = top;
    for _ in 0..=shapes.len() {
        let s = shapes.get(i)?;
        if s.hover.is_some() {
            return Some(HoverTarget::Shape(i));
        }
        match s.parent {
            Some(parent) => i = parent,
            None => break,
        }
    }
    let s = shapes.get(top)?;
    let point = point_for(top)?;
    hovers.iter().rev().find(|h| h.shape == s.id && h.contains_with(point, para(h.shape, h.para))).map(|h| HoverTarget::Text(h.span))
}

impl Show {
    /// Navigation, rather than the next input frame, establishes which target the pointer
    /// landed on. Continuous movement inside that target is not another entry.
    pub(super) fn seed_hover(&mut self, doc: &Presentation, now: f64) {
        let target = self.hover_at.and_then(|at| shapes_under_pointer(self, doc, at, now)).and_then(|under| under.hover);
        self.hover_entry(target, false);
    }

    /// Revealing another slide, animation or mode under a resting pointer records occupancy,
    /// never entry. Otherwise a pair of reciprocal hover links could navigate forever.
    pub(super) fn hover_entry(&mut self, target: Option<HoverTarget>, moved: bool) -> bool {
        let current = target.map(|target| (self.state.slide, target));
        let entered = moved && current.is_some() && current != self.hover;
        self.hover = current;
        self.hover_slide = self.state.slide;
        entered
    }

    pub(super) fn follow_hover(&mut self, doc: &Presentation, target: HoverTarget) -> super::LinkJump {
        let Some((_, _, shapes, hovers)) = &self.links else { return super::LinkJump::None };
        let link = match target {
            HoverTarget::Shape(i) => shapes.get(i).and_then(|s| s.hover.as_ref()),
            HoverTarget::Text(span) => hovers.iter().find(|h| h.span == span).map(|h| &h.link),
        };
        match link {
            Some(link) => self.state.follow_link(doc, link, self.last_viewed),
            None => super::LinkJump::None,
        }
    }

    /// Advance the clock of the running triggered animations.
    pub(super) fn tick_triggers(&mut self, doc: &Presentation, now: f64) {
        self.timeline(doc);
        if let Some((_, tl)) = &self.timeline {
            self.state.tick(tl, now);
        }
    }

    /// A click on the slide: the shape under the pointer acts, or the background advances.
    pub(super) fn click_slide(&mut self, doc: &Presentation, under: &Under, now: f64) -> Click {
        self.timeline(doc);
        let last = self.last_viewed;
        match &self.timeline {
            Some((_, tl)) => self.state.click(doc, tl, &under.shapes, &|id| under.visible(id), now, last),
            None => Click::None,
        }
    }
}

#[cfg(test)]
mod hit_tests {
    use super::*;

    fn shape(id: u32, parent: Option<usize>, rect: deckcraft_geom::Rect) -> PlacedShape {
        let mut doc = Presentation::default();
        std::sync::Arc::make_mut(&mut doc.slides[0]).shapes = vec![deckcraft_model::Shape {
            id: ShapeId(id),
            xfrm: Some(deckcraft_geom::Xfrm::new(rect.x0, rect.y0, rect.width(), rect.height())),
            ..Default::default()
        }];
        let mut placed = deckcraft_render::place_slide(&doc, 0).shapes.pop().unwrap();
        placed.parent = parent;
        placed.is_group = parent.is_none();
        placed
    }

    #[test]
    fn motion_path_moves_the_hit_box() {
        let shapes = [shape(1, None, deckcraft_geom::Rect::new(10.0, 10.0, 30.0, 30.0))];
        let states = [AnimState { offset_x: 50.0, scale_x: 2.0, ..Default::default() }];

        let moved = hit_point((65.0, 20.0), &shapes, &states, 0);
        let abandoned = hit_point((15.0, 20.0), &shapes, &states, 0);
        assert!(moved.is_some_and(|(x, y)| (10.0..=30.0).contains(&x) && (10.0..=30.0).contains(&y)));
        assert!(!abandoned.is_some_and(|(x, y)| (10.0..=30.0).contains(&x) && (10.0..=30.0).contains(&y)));
    }

    #[test]
    fn scale_and_rotation_move_the_hit_box() {
        let shapes = [shape(1, None, deckcraft_geom::Rect::new(10.0, 10.0, 30.0, 30.0))];
        let states = [AnimState { scale_x: 2.0, scale_y: 1.0, rotate: 90.0, ..Default::default() }];

        // The shape center is (20, 20); local (25, 25) scales and rotates to (15, 30).
        let transformed = hit_point((15.0, 30.0), &shapes, &states, 0);
        assert!(transformed.is_some_and(|(x, y)| (24.9..=25.1).contains(&x) && (24.9..=25.1).contains(&y)));
    }

    #[test]
    fn parent_animation_does_not_move_child_hit_box() {
        let shapes =
            [shape(1, None, deckcraft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), shape(2, Some(0), deckcraft_geom::Rect::new(10.0, 10.0, 30.0, 30.0))];
        let states = [AnimState { offset_x: 40.0, ..Default::default() }, AnimState::default()];

        let unchanged = hit_point((15.0, 20.0), &shapes, &states, 1);
        let displaced = hit_point((55.0, 20.0), &shapes, &states, 1);
        assert!(unchanged.is_some_and(|(x, y)| (10.0..=30.0).contains(&x) && (10.0..=30.0).contains(&y)));
        assert!(!displaced.is_some_and(|(x, y)| (10.0..=30.0).contains(&x) && (10.0..=30.0).contains(&y)));
    }
}
