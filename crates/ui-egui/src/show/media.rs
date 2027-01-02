use super::{Click, HitShape, Hyperlink, PlacedShape, Presentation, Rect, ShapeId, Show, pos2, vec2};
use crate::SlideApp;
use crate::media::{MediaHost, Owner};
use craft::behavior::kurbo::Point;
use craft::behavior::{CanvasView, Proposal};
use craft::timeline::ui::transport::MediaControls;
use craft::ui::contract::ShowContainer as _;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::{Env, Word};
use deckcraft_anim::AnimState;
use deckcraft_model::MediaClip;

/// The media-host voice for slide transition sounds (no shape has this id).
pub(crate) const TRANSITION_SOUND: ShapeId = ShapeId(u32::MAX);

impl Show {
    /// Bind voices to the current slide before applying that tick's authored media cues.
    pub(crate) fn sync_media(&mut self, media: &mut MediaHost, doc_uid: u64, doc: &Presentation, now: f64) {
        show_media(media, self, doc_uid, doc, now);
        run_pending_media(media, self, doc_uid, doc, now);
        run_media_cues(media, self, doc_uid, doc);
        reconcile_take_media(media, self);
    }
}

/// Hold the show's own media while a take is paused, and restart exactly what the pause stopped.
/// A clip the presenter had already paused is not among the voices the pause stopped, so the
/// resume does not restart it.
pub(super) fn reconcile_take_media(media: &mut MediaHost, show: &mut Show) {
    if show.record_paused_at.is_some() {
        show.take_media_held = true;
        for id in media.ids() {
            if media.owner(id) != Some(crate::media::Owner::Show) || !media.is_playing(id) {
                continue;
            }
            media.pause(id);
            if !show.take_media_paused.contains(&id) {
                show.take_media_paused.push(id);
            }
        }
        return;
    }
    if !show.take_media_held {
        return;
    }
    show.take_media_held = false;
    for id in std::mem::take(&mut show.take_media_paused) {
        if media.owner(id) == Some(crate::media::Owner::Show) && media.status(id).is_some_and(|s| s.state == deckcraft_media::PlayState::Paused) {
            media.resume(id);
        }
    }
}

/// Start the media of a newly shown slide: media from the previous slide stops unless it plays
/// across slides; media set to start automatically plays. Everything stops at the end.
fn show_media(media: &mut MediaHost, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    let cur = if show.ended { None } else { Some(show.state.slide) };
    if show.media_slide == cur {
        return;
    }
    show.media_slide = cur;
    // A pending start belongs to the slide it was scheduled on.
    show.pending_media.clear();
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
            // A transition sound held by a take pause carries over too, so Resume can restart it.
            .chain(
                (sound.is_none() && !stop_previous)
                    .then_some(TRANSITION_SOUND)
                    .filter(|id| media.is_playing(*id) || show.take_media_paused.contains(id)),
            )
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
            if !super::play_on_enter(&clip, show.without_narration(doc)) || keep.contains(&id) {
                continue;
            }
            match clip.start_delay_ms.unwrap_or(0) {
                // A delayed automatic clip starts that long after the slide, as in PowerPoint.
                delay if delay > 0 => show.pending_media.push((id, now + f64::from(delay) / 1000.0)),
                // A held take holds the show's media: a clip due now waits for the resume.
                _ if show.record_paused_at.is_some() => show.pending_media.push((id, now)),
                _ => media.play(doc_uid, doc, id, &clip, None, Owner::Show),
            }
        }
    }
}

/// Start the automatic clips whose slide-start delay has come. Entries for a slide the show has
/// left are dropped, so a pending start never fires late on another slide.
fn run_pending_media(media: &mut MediaHost, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    if show.record_paused_at.is_some() {
        return;
    }
    let current = Some(show.state.slide);
    show.pending_media.retain(|(id, due)| {
        if *due > now {
            return true;
        }
        if show.media_slide != current {
            return false;
        }
        let Some(clip) = crate::media::find_clip(doc, *id, current) else { return false };
        media.play(doc_uid, doc, *id, &clip, None, Owner::Show);
        false
    });
}

/// Drop a clip's pending automatic start: the presenter took it over by hand, so the deadline
/// must not fire the clip back up (or resume a manual pause) later.
pub(super) fn cancel_pending_media(show: &mut Show, id: ShapeId) {
    show.pending_media.retain(|(pending, _)| *pending != id);
}

/// A media-bar play/pause click: the presenter now owns the clip, so its pending automatic
/// start is cancelled before toggling.
pub(super) fn media_bar_toggle(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip) {
    cancel_pending_media(show, id);
    app.media.toggle(doc_uid, doc, id, clip, crate::media::Owner::Show);
}

/// A media-bar seek: seeking also takes ownership of the clip and cancels its pending start.
pub(super) fn media_bar_seek(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, position: f64) {
    cancel_pending_media(show, id);
    app.media.seek(doc_uid, doc, id, clip, position, crate::media::Owner::Show);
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
        // The presenter took over the clip: a start scheduled for it must not fire later.
        cancel_pending_media(show, id);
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

/// The slide's shapes at the pointer, for [`ShowState::click`].
#[derive(Default)]
pub(crate) struct Under {
    shapes: Vec<HitShape>,
    /// Whether each of `shapes` is currently shown (an animation may have hidden it).
    visible: Vec<bool>,
    /// The topmost text link or actionable shape at this pass's pointer.
    pub(super) pick: Option<Pick>,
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
        show.links = Some((i, placed.links, placed.shapes));
    }
    show.timeline(doc);
    let (Some((_, tl)), Some((_, links, shapes))) = (&show.timeline, &show.links) else { return None };
    let (step, plays, stamps) = (show.state.step, show.state.trigger_plays(), show.state.trigger_stamps());
    let t = if show.state.playing { now - show.step_start } else { 0.0 };
    let states: Vec<AnimState> = shapes.iter().map(|s| tl.state_ordered(s.id, None, step, t, &plays, &stamps)).collect();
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
    let mut under = Under { shapes: hits, visible, pick: None };
    let shown = |id: ShapeId| under.visible(id);
    // A hyperlink in text applies when its shape is the one on top.
    let top = show.state.top(doc, tl, &under.shapes, &shown);
    let text = links.iter().rev().filter(|l| l.text).find(|l| {
        let Some(i) = shapes.iter().position(|s| s.id == l.shape) else { return false };
        let Some((x, y)) = point_for(i) else { return false };
        if !(l.rect.x0 <= x && x <= l.rect.x1 && l.rect.y0 <= y && y <= l.rect.y1) {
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
    Some(under)
}

impl Show {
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
        PlacedShape { id: ShapeId(id), parent, is_group: parent.is_none(), rect, link: None }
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use deckcraft_model::{MediaClip, ShapeKind};
    use serde_json::json;

    use super::*;
    use crate::SlideApp;

    /// A blank deck whose first slide holds one automatic audio clip starting `delay_ms` late.
    fn app_with_delayed_clip(delay_ms: Option<u32>) -> SlideApp {
        let mut s = deckcraft_engine::Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        s.edit(|doc, _| {
            let bytes = deckcraft_media::wav_mono(8_000, &vec![0.0; 32_000]).expect("silent wav");
            let media = doc
                .add_media("tone.wav", "audio/wav", bytes)
                .ok_or_else(|| deckcraft_engine::EngineError::BadParams { cmd: "test".into(), msg: "no media".into() })?;
            let id = deckcraft_model::ShapeId(
                doc.alloc_id().ok_or_else(|| deckcraft_engine::EngineError::BadParams { cmd: "test".into(), msg: "no id".into() })?,
            );
            let shape = deckcraft_model::Shape {
                id,
                xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 40.0, 40.0)),
                kind: ShapeKind::Media(MediaClip { media, autoplay: true, duration_ms: 500, start_delay_ms: delay_ms, ..Default::default() }),
                ..Default::default()
            };
            std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.push(shape);
            Ok(())
        })
        .unwrap();
        crate::test_harness::test_app(s, crate::Services::default())
    }

    /// A delayed automatic clip waits for its delay instead of starting with the slide.
    #[test]
    fn a_delayed_automatic_clip_waits_for_its_delay() {
        let mut app = app_with_delayed_clip(Some(2_000));
        let doc = app.session.active().unwrap().doc.clone();
        let uid = app.session.active().unwrap().uid;
        let mut show = Show::new(&doc, 0, false, false);
        show_media(&mut app.media, &mut show, uid, &doc, 10.0);
        assert_eq!(show.pending_media.len(), 1, "the clip is scheduled, not started");
        assert!((show.pending_media[0].1 - 12.0).abs() < 1e-9);
        // Before its time the start is kept; the slide it belongs to is still showing.
        run_pending_media(&mut app.media, &mut show, uid, &doc, 11.0);
        assert_eq!(show.pending_media.len(), 1);
    }

    /// The hidden logic tick must keep waking for a pending start, or a hidden window leaves the
    /// clip silent past its deadline.
    #[test]
    fn a_pending_start_keeps_hidden_playback_awake() {
        let mut app = app_with_delayed_clip(Some(2_000));
        let doc = app.session.active().unwrap().doc.clone();
        let uid = app.session.active().unwrap().uid;
        let mut show = Show::new(&doc, 0, false, false);
        show.started = true;
        show_media(&mut app.media, &mut show, uid, &doc, 10.0);
        assert!(show.hidden_time_driven(&doc), "the pending clip is time-driven");
        show.pending_media.clear();
        assert!(!show.hidden_time_driven(&doc), "nothing is left to wake for");
    }

    /// A clip with no delay is started by the slide itself, so nothing is scheduled.
    #[test]
    fn a_clip_without_a_delay_is_not_scheduled() {
        let mut app = app_with_delayed_clip(None);
        let doc = app.session.active().unwrap().doc.clone();
        let uid = app.session.active().unwrap().uid;
        let mut show = Show::new(&doc, 0, false, false);
        show_media(&mut app.media, &mut show, uid, &doc, 10.0);
        assert!(show.pending_media.is_empty());
    }
    /// A presenter who starts and pauses a delayed clip owns it: the pending automatic start
    /// must not resume it at the deadline (thread `show/media.rs:70`).
    #[test]
    fn a_manually_paused_clip_stays_paused_past_its_deadline() {
        let mut app = app_with_delayed_clip(Some(2_000));
        let doc = app.session.active().unwrap().doc.clone();
        let uid = app.session.active().unwrap().uid;
        let mut show = Show::new(&doc, 0, false, false);
        show_media(&mut app.media, &mut show, uid, &doc, 10.0);
        assert_eq!(show.pending_media.len(), 1, "the delayed start is scheduled");
        let id = show.pending_media[0].0;
        let clip = clip_of(&doc, id);
        // The presenter takes over through the media bar before the deadline: play, then pause.
        // Valid media lets the assertion prove playback actually started and then stopped.
        media_bar_toggle(&mut app, &mut show, uid, &doc, id, &clip);
        assert!(app.media.is_playing(id), "the bar's play starts the clip");
        media_bar_toggle(&mut app, &mut show, uid, &doc, id, &clip);
        assert!(!app.media.is_playing(id), "the bar's pause stops the clip");
        assert!(show.pending_media.is_empty(), "the manual take owns the clip now");
        // Past the deadline the automatic start must not fire the clip back up.
        run_pending_media(&mut app.media, &mut show, uid, &doc, 13.0);
        assert!(!app.media.is_playing(id), "manual pause holds past the deadline");
    }

    fn clip_of(doc: &Presentation, id: deckcraft_model::ShapeId) -> MediaClip {
        crate::media::find_clip(doc, id, Some(0)).expect("the delayed clip")
    }
}
