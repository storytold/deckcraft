//! Slide Show: full-screen playback with transitions and animations (`deckcraft-anim`),
//! keyboard/mouse navigation, pen, black/white screens, See All Slides, zoom, presenter view
//! and rehearsed timings.

use craft::behavior::canvas::zoom as view_zoom;
use craft::behavior::kurbo::{Point, Size};
use deckcraft_anim::{Click, HitShape, Layer, LinkJump, ShowAction, ShowState, Source, StepStamp, Timeline, TriggerPlay};
use deckcraft_color::Rgba;
use deckcraft_media::MicIn;
use deckcraft_model::text::Hyperlink;
use deckcraft_model::{Presentation, ShapeId};
use deckcraft_render::{ParaState, PlacedLink, PlacedShape, RenderOpts, ShapeState};
use egui::Pos2;
use egui::{Color32, Mesh, Rect, Ui, pos2, vec2};
use serde_json::json;

/// What the pointer draws in a recorded show: the arrow selects, the pen and highlighter leave
/// ink, the eraser removes whole strokes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InkMode {
    #[default]
    Arrow,
    Pen,
    Highlighter,
    Eraser,
}

impl InkMode {
    pub(crate) fn draws(self) -> bool {
        matches!(self, Self::Pen | Self::Highlighter)
    }

    pub(crate) fn width_scale(self) -> f64 {
        if self == Self::Highlighter { 3.0 } else { 1.0 }
    }
}

/// One live stroke on the show canvas, in normalized slide coordinates.
#[derive(Clone, Debug)]
pub(crate) struct InkStroke {
    pub points: Vec<Pos2>,
    pub mode: InkMode,
    pub color: Rgba,
    /// Width in slide points; the highlighter's is already scaled.
    pub width: f64,
    /// A stroke drawn while the take was paused is the presenter's, not the recording's.
    /// Milliseconds from the slide's entry when the stroke was drawn, when known.
    pub at_ms: Option<u32>,
    pub in_take: bool,
}

/// One visible live stroke with the style it was drawn with (slide points).
#[derive(Clone, Debug)]
pub(crate) struct LiveStroke {
    pub points: Vec<Point>,
    pub mode: InkMode,
    pub color: Rgba,
    pub width: f64,
}

/// A navigation action queued from a pass, with the slide it departs from before its state
/// mutation overwrote the previous slide.
#[derive(Clone, Copy, Debug)]
pub(crate) struct QueuedAction {
    pub action: ShowAction,
    pub from: Option<usize>,
}

pub(crate) type MicSlot = Option<Box<dyn MicIn>>;

use crate::{SlideApp, media::MediaHost};

mod media;
mod presenter;
mod render;
mod ui;
mod zoom;

pub(crate) use presenter::format_elapsed;
use presenter::{NOTES_DEFAULT, PresenterTimer};
pub(crate) use ui::ui;

/// Playback state shared by the audience and presenter windows.
pub struct Show {
    view: craft::behavior::CanvasView,
    zoomed: bool,
    frames: frames::ShowFrames,
    next_preview: Option<(std::sync::Arc<Presentation>, usize)>,
    /// Requested presenter mode, resolved by the show's first visible pass.
    pub(crate) presenter_start: PresenterStart,
    /// Native presenter identity for capture requests while its body is open.
    pub(crate) presenter_viewport: Option<egui::ViewportId>,
    remote_images: crate::presenter::DeltaCache,
    /// A control-requested logical time; wall-clock wakeups cannot advance it.
    hold: Option<f64>,

    /// Monotonic identity of this show instance. Starting a show again (even at the same slide
    /// and step) is a new instance, so a queued click cannot cross an ABA transition.
    pub(crate) instance: u64,
    /// The presentation this show was opened over. A recorded take is unsaved work of that
    /// document, not of every document in the session.
    pub(crate) doc_uid: Option<u64>,
    pub state: ShowState,
    pub reading: bool,
    pub presenter: bool,
    /// Preview from the Transitions/Animations tab: exits after the current slide.
    pub preview_only: bool,
    /// Play every step automatically (animation preview).
    pub autoplay: bool,
    pub rehearse: bool,
    /// Preview from the Record tab: plays recorded timings and narration, saving nothing.
    pub recording_preview: bool,
    /// Record Slide Show: keep timings, narration, ink and laser when the show ends.
    pub record: bool,
    /// The Record view moves its state out while it draws, so capture paths use this flag.
    pub(crate) capturing: bool,
    /// The Record view shell's own state (clock, layout, sections, device hooks).
    pub(crate) record_view: record::RecordView,
    /// Version of the captured take material; bumped whenever new material is captured.
    capture_version: u64,
    /// The capture version last committed by `save_take`, if any.
    committed_version: Option<u64>,
    /// The show clock at the last committed checkpoint, so a capture that is still running knows
    /// it has dwell time to finalize even when no callback advanced the version.
    committed_at: Option<f64>,
    /// When a recording pause started; the show clock is shifted by the pause length.
    record_paused_at: Option<f64>,
    /// The slide the take was held on, so a slide opened while held starts its clock at resume.
    pause_slide: Option<usize>,
    /// The held visit's slide clock origin, to tell the held visit from one opened during the pause.
    pause_slide_start: Option<f64>,
    /// The frame clock of the last drawn pass, used to date the take's last slide.
    pub(crate) last_now: f64,
    /// Why the microphone stopped on its own during the take.
    pub(crate) mic_error: Option<String>,
    /// Set Up Slide Show ▸ Keep mouse cursor visible: a still pointer is not hidden (#1445).
    pub keep_cursor: bool,
    timeline: Option<(usize, Timeline)>,
    step_start: f64,
    /// The incoming slide's first automatic step waits for its transition.
    deferred_first_step: bool,
    slide_start: f64,
    step_end: f64,
    trans: Option<Transition>,
    /// When an input cut the slide's transition short (#2084): timed advancement waits until a
    /// later pass, so the revealed slide is drawn before an elapsed After timing moves on.
    trans_cut: Option<f64>,
    remote_preview: Option<crate::presenter::Preview>,
    /// All slides thumbnails sent to the web presenter window while its grid is open (#1866).
    remote_grid: Vec<crate::presenter::Preview>,
    remote_sent: f64,
    remote_opened: bool,
    blank: Option<Blank>,
    /// See All Slides covers the show until a slide is chosen.
    pub grid: bool,
    /// The Presenter View's own See All Slides: the grid replaces the slide and notes in that window only; the audience keeps the slide.
    pub presenter_grid: bool,
    /// The next click on the slide zooms in there.
    pub zoom_arm: bool,
    pen: bool,
    /// A dot that follows the pointer and leaves no ink (`Cmd/Ctrl+L`).
    laser: bool,
    strokes: Vec<LiveStroke>,
    /// Index in `ink_strokes` of the stroke currently being drawn, for exact release/cancel pairing.
    ink_active: Option<usize>,
    /// Previous eraser point, kept across tool/canvas passes within one drag.
    pub(crate) last_erase: Option<Point>,
    /// The ink tool selected for the show or the recording toolbar.
    ink_mode: InkMode,
    /// The colour the pen and highlighter draw with.
    ink_color: Rgba,
    /// The pen's width in slide points; the highlighter scales this by three.
    #[allow(dead_code)]
    ink_width: f64,
    /// Ink with tool, colour and timestamp, kept for a recorded take.
    ink_strokes: Vec<InkStroke>,
    /// Pen strokes kept while recording, in slide points with the time drawn.
    recorded: Vec<(usize, Vec<(f64, f64)>, InkMode, Rgba, f64, u32)>,
    /// Laser samples on the current slide, and the traces saved with a take. The flag marks a
    /// hidden/off sample, which carries no position and hides the dot until the next visible one.
    laser_live: Vec<(f64, f64, u32, bool)>,
    laser_saved: Vec<(usize, Vec<(f64, f64, u32, bool)>)>,
    /// A live laser segment hit its 4096-sample cap before it was stashed.
    laser_live_cut: bool,
    /// Slides whose laser trace lost samples to a cap.
    laser_cut_slides: std::collections::BTreeSet<usize>,
    /// Slide ids captured for take data, so a slide-order change cannot retarget a take. Scoped to
    /// the running take: cleared when capture starts.
    take_slide_ids: std::collections::HashMap<usize, deckcraft_model::SlideId>,
    /// Time already recorded for this slide on earlier visits, added to revisit ink and laser
    /// timestamps so Preview replays them on the combined timeline.
    visit_offset_ms: u32,
    /// Raw narration samples by slide, encoded once when the take is saved.
    narration: Vec<(usize, u32, Vec<f32>)>,
    narration_cut: bool,
    pub(crate) mic_tried: bool,
    pub(crate) mic_ok: bool,
    /// Digits typed for Go to Slide, shown until Enter, Esc, or a short pause.
    goto: String,
    goto_at: f64,
    started: bool,
    show_start: f64,
    /// Elapsed time in presenter view. Pausing it does not pause the show.
    timer: PresenterTimer,
    /// Speaker-notes size in presenter view, in points.
    notes_px: f32,
    timings: Vec<(usize, f64)>,
    /// Index in `timings` of the current slide visit's entry, so Pause/Resume replaces the
    /// cumulative value instead of summing it again. `None` on entering a new visit.
    timing_entry: Option<usize>,
    last_move: f64,
    /// Leftover fraction of a discrete wheel line. High-resolution and free-spin wheels send
    /// fractions of a line, so the delta accumulates here and each whole line is one slide.
    wheel_carry: f32,
    /// A discrete wheel line was handled this frame, so the canvas tool must not turn the page too.
    wheel_taken: bool,
    pub ended: bool,
    /// The slide whose media was last started (auto-play runs once per visit).
    media_slide: Option<usize>,
    /// The slide shown before the current one (the Last Slide Viewed action).
    last_viewed: Option<usize>,
    /// Click areas on slide `.0`, in slide points: hyperlinks and shape actions, and the slide's
    /// shapes in drawing order.
    links: Option<(usize, Vec<PlacedLink>, Vec<PlacedShape>)>,
    /// The main step whose media effects are being set off, and how far into it they have been.
    media_clock: Option<(usize, f64)>,
    /// Media effects set off and not yet carried out: (shape, effect id).
    media_cues: Vec<(ShapeId, String)>,
    /// Automatic clips waiting for their slide-start delay: (shape, due time).
    pub(crate) pending_media: Vec<(ShapeId, f64)>,
    /// Whether the take's pause is holding the show's own media, and which show-owned voices it
    /// paused so the resume restarts only those (a manually paused clip stays paused).
    take_media_held: bool,
    take_media_paused: Vec<ShapeId>,
    /// Hidden-logic time anchor: the last visible egui time and the monotonic instant of that
    /// visible frame. `run_logic` does not refresh `InputState::time`, so this lets a hidden show
    /// keep playing from wall time without a draw.
    hidden_anchor: Option<(f64, web_time::Instant)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    slide: usize,
    step: usize,
    size: (u32, u32),
    doc: usize,
    /// Media hidden while not playing.
    hidden: Vec<ShapeId>,
    /// Clicks played of each triggered animation (what the shapes look like when none is running).
    plays: Vec<(ShapeId, usize)>,
    /// The frames animated GIFs show.
    gif: u64,
    /// Preview recorded-ink cutoff; changes when the next recorded stroke becomes due.
    ink_until: Option<u32>,
}

/// Recorded-ink timestamps on a slide's ink layers, including grouped layers.
fn walk_slide_ink_ms(shapes: &[deckcraft_model::Shape], f: &mut dyn FnMut(u32)) {
    for shape in shapes {
        match &shape.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => {
                for stroke in strokes {
                    if let Some(at) = stroke.at_ms {
                        f(at);
                    }
                }
            }
            deckcraft_model::ShapeKind::Group { children, .. } => walk_slide_ink_ms(children, f),
            _ => {}
        }
    }
}

fn slide_ink_ms(doc: &Presentation, slide: usize) -> Vec<u32> {
    let mut times = Vec::new();
    if let Some(sl) = doc.slides.get(slide) {
        walk_slide_ink_ms(&sl.shapes, &mut |at| times.push(at));
    }
    times
}

/// The latest recorded-ink timestamp already due at `elapsed_ms`: a recording Preview reveals
/// strokes up to this point and hides later ones. Passing this (rather than the raw clock) keeps
/// the render cache key stable between strokes.
pub(super) fn preview_ink_until_ms(doc: &Presentation, slide: usize, elapsed_ms: u32) -> u32 {
    let mut until = 0;
    if let Some(sl) = doc.slides.get(slide) {
        walk_slide_ink_ms(&sl.shapes, &mut |at| {
            if at <= elapsed_ms {
                until = until.max(at);
            }
        });
    }
    until
}

/// The next recorded-ink timestamp after `elapsed_ms`, for Preview wakeups.
pub(super) fn preview_next_ink_ms(doc: &Presentation, slide: usize, elapsed_ms: u32) -> Option<u32> {
    slide_ink_ms(doc, slide).into_iter().filter(|at| *at > elapsed_ms).min()
}

/// Milliseconds since the current slide entered, clamped to the stored timestamp range.
pub(super) fn preview_elapsed_ms(show: &Show, now: f64) -> u32 {
    let secs = (now - show.slide_start).max(0.0);
    if secs.is_finite() { (secs * 1000.0).min(f64::from(u32::MAX)) as u32 } else { 0 }
}

/// Distance from `at` to the polyline `points`, in slide points.
fn stroke_distance(points: &[Point], at: Point) -> f64 {
    if points.is_empty() {
        return f64::INFINITY;
    }
    if points.len() == 1 {
        return (points[0] - at).hypot();
    }
    points
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len2 = dx * dx + dy * dy;
            if len2 <= 0.0 {
                return (a - at).hypot();
            }
            let t = (((at.x - a.x) * dx + (at.y - a.y) * dy) / len2).clamp(0.0, 1.0);
            (Point::new(a.x + dx * t, a.y + dy * t) - at).hypot()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Whether a stroke comes within `radius` of `at`.
fn stroke_hit(points: &[Point], at: Point, radius: f64) -> bool {
    stroke_distance(points, at) <= radius
}

/// The next recorded laser sample time after `now`, for Preview wakeups.
fn preview_next_laser_ms(show: &Show, doc: &Presentation, now: f64) -> Option<u32> {
    if !show.recording_preview || show.ended {
        return None;
    }
    let elapsed = preview_elapsed_ms(show, now);
    let trace = doc.slides.get(show.state.slide)?.laser.as_ref()?;
    trace.points.iter().map(|p| p.t_ms).filter(|t| *t > elapsed).min()
}

/// What a slide's backdrop was rendered for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BackKey {
    slide: usize,
    size: (u32, u32),
    doc: usize,
}

struct Transition {
    /// The slide left behind, whose shapes Morph matches.
    from: Option<usize>,
    /// The outgoing slide's recorded-ink cutoff at the moment the presenter left it, so a stroke
    /// stamped later stays hidden while the transition draws the slide that was left.
    ink_until: Option<u32>,
    /// The time of the key press. A hidden show, which draws nothing, expires the transition
    /// from it.
    start: f64,
    /// Where the drawn transition's clock starts: the frame after the first one (see `progress`),
    /// because rendering the new slide and the transition's pictures can take longer than the
    /// whole transition (#1385). `None` until then.
    clock: Option<f64>,
    /// The first frame of the transition has been drawn: the new slide and the pictures the
    /// transition needs exist, so the time they took is not part of the transition.
    primed: bool,
    kind: String,
    option: String,
    dur: f64,
    /// Going back: the transition of the slide left behind plays from its end to its start, so
    /// the old slide takes the new slide's part (#1531).
    reverse: bool,
}

impl Transition {
    /// How far the transition has come at frame time `now`, from 0 to 1. The first frame is the
    /// one that renders the new slide and the transition's pictures and the second one starts the
    /// clock, so a slow render never eats the transition's duration (#1385).
    fn progress(&mut self, now: f64) -> f64 {
        if !self.primed {
            self.primed = true;
            return 0.0;
        }
        let clock = *self.clock.get_or_insert(now);
        ((now - clock) / self.dur.max(0.01)).clamp(0.0, 1.0)
    }
}

/// A copy of the show's clock origins for regressions that must not depend on wall time.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClockSnapshot {
    pub step_start: f64,
    pub slide_start: f64,
    pub step_end: f64,
    pub show_start: f64,
    pub last_move: f64,
}

/// The parts of a show that change what a window-point event means. Coordinates are relative
/// to the whole viewport, so the step, end screen, reading/presenter layout, pen/grid/zoom modes
/// and blank screen all have to match the batch's target as well as the instance and slide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShowInputState {
    pub instance: u64,
    pub slide: usize,
    pub step: usize,
    pub ended: bool,
    pub reading: bool,
    pub presenter: bool,
    pub grid: bool,
    pub pen: bool,
    pub laser: bool,
    pub blank: Option<[u8; 4]>,
    pub zoom: Option<[u32; 3]>,
    pub zoom_arm: bool,
}

impl Show {
    /// Initialise show state at the requested slide with reading/presenter modes; an out-of-range
    /// slide starts an ended show.
    pub fn new(doc: &Presentation, from: usize, reading: bool, presenter: bool) -> Self {
        Show {
            view: craft::behavior::CanvasView::new(egui::Rect::NOTHING, Point::ORIGIN, 1.0),
            zoomed: false,
            frames: Default::default(),
            next_preview: None,
            presenter_start: if presenter { PresenterStart::Forced } else { PresenterStart::Off },
            presenter_viewport: None,
            remote_images: Default::default(),
            hold: None,
            instance: 0,
            doc_uid: None,
            state: ShowState::start_at(doc, from),
            reading,
            presenter,
            preview_only: false,
            autoplay: false,
            rehearse: false,
            keep_cursor: false,
            recording_preview: false,
            record: false,
            capturing: false,
            record_view: record::RecordView::default(),
            capture_version: 0,
            committed_at: None,
            committed_version: None,
            record_paused_at: None,
            pause_slide: None,
            pause_slide_start: None,
            last_now: 0.0,
            mic_error: None,
            timeline: None,
            step_start: 0.0,
            deferred_first_step: false,
            slide_start: 0.0,
            step_end: 0.0,
            trans: None,
            trans_cut: None,
            remote_preview: None,
            remote_grid: vec![],
            remote_sent: f64::NEG_INFINITY,
            remote_opened: false,
            blank: None,
            grid: false,
            presenter_grid: false,
            zoom_arm: false,
            pen: false,
            laser: false,
            strokes: vec![],
            ink_active: None,
            ink_mode: InkMode::Arrow,
            ink_color: doc.show.pen_color,
            ink_width: 2.25,
            ink_strokes: vec![],
            last_erase: None,
            recorded: vec![],
            laser_live: vec![],
            laser_saved: vec![],
            laser_live_cut: false,
            laser_cut_slides: Default::default(),
            take_slide_ids: Default::default(),
            visit_offset_ms: 0,
            narration: vec![],
            narration_cut: false,
            mic_tried: false,
            mic_ok: false,
            goto: String::new(),
            goto_at: 0.0,
            started: false,
            show_start: 0.0,
            timer: PresenterTimer::start(0.0),
            notes_px: NOTES_DEFAULT,
            timings: vec![],
            timing_entry: None,
            last_move: 0.0,
            wheel_carry: 0.0,
            wheel_taken: false,
            ended: false,
            media_slide: None,
            last_viewed: None,
            links: None,
            media_clock: None,
            media_cues: vec![],
            pending_media: vec![],
            take_media_held: false,
            take_media_paused: vec![],
            hidden_anchor: None,
        }
    }

    /// Play this slide's transition from the previous slide (or black for slide 0) as a preview (#1654).
    pub fn start_transition_preview(&mut self, doc: &Presentation, now: f64) {
        let i = self.state.slide;
        let from = i.checked_sub(1);
        let (kind, option, dur) = doc
            .slides
            .get(i)
            .and_then(|s| s.transition.as_ref())
            .map(|t| (t.kind.clone(), t.option.clone(), t.duration_ms as f64 / 1000.0))
            .unwrap_or(("none".into(), String::new(), 0.0));
        self.trans = if kind != "none" && dur > 0.0 && !doc.show.without_animation {
            Some(Transition { from, start: now, clock: None, primed: false, kind, option, dur, reverse: false, ink_until: None })
        } else {
            None
        };
        self.preview_only = true;
        self.slide_start = now;
        self.step_start = now;
        self.step_end = now;
    }

    /// Identity of the show state a queued window-point event belongs to.
    pub(crate) fn input_state(&self) -> ShowInputState {
        let bits = |v: f32| if v.is_finite() { v.to_bits() } else { 0 };
        ShowInputState {
            instance: self.instance,
            slide: self.state.slide,
            step: self.state.step,
            ended: self.ended || self.state.ended,
            reading: self.reading,
            presenter: self.presenter,
            grid: self.grid,
            pen: self.pen,
            laser: self.laser,
            blank: self
                .blank
                .map(|c| match c {
                    Blank::Black => Color32::BLACK,
                    Blank::White => Color32::WHITE,
                })
                .map(|c| [c.r(), c.g(), c.b(), c.a()]),
            zoom: self.zoomed.then(|| [bits(self.view.center.x as f32), bits(self.view.center.y as f32), bits(self.view.zoom as f32)]),
            zoom_arm: self.zoom_arm,
        }
    }

    /// The show time for a hidden logic pass. `run_logic` leaves `InputState::time` at the last
    /// visible frame, so anchor that value to the monotonic instant of the visible frame and
    /// advance from wall time. Only a full visible UI pass re-anchors to egui's real frame time;
    /// a visible logic-only pass must not reuse its stale input time as a new anchor.
    pub(crate) fn hidden_logic_time(&self, visible_time: f64, now: web_time::Instant) -> f64 {
        let (base, at) = self.hidden_anchor.unwrap_or((visible_time, now));
        base + now.saturating_duration_since(at).as_secs_f64()
    }

    /// A visible UI pass drives the clocks through its real frame time and records the anchor a
    /// later hidden logic tick advances from.
    pub(crate) fn observe_visible_frame(&mut self, visible_time: f64, now: web_time::Instant) {
        self.hidden_anchor = Some((visible_time, now));
        let Some(trans) = &mut self.trans else { return };
        if trans.clock.is_some() {
            return;
        }
        // The first draw primes the transition. Bind its actual clock on the next visible
        // pass, before advancing steps or media. Until then the entrance stays deferred.
        if trans.primed {
            trans.clock = Some(visible_time);
        }
        if self.deferred_first_step && self.state.playing && self.state.step == 0 {
            self.step_start = visible_time + trans.dur.max(0.01);
        }
    }

    /// Whether hidden logic is running a show that has already passed its first visible frame.
    pub(crate) fn hidden_started(&self) -> bool {
        self.started
    }

    /// Advance the show's own clocks and automatic steps on a hidden logic pass. Drawing is a
    /// separate concern, so a minimized show keeps playing instead of inventing a pause policy.
    /// Returns false when the show should close (preview ended).
    pub(crate) fn advance_hidden(&mut self, mic: &mut MicSlot, media: &MediaHost, doc: &Presentation, now: f64) -> bool {
        let now = self.clock(now);
        if self.deferred_first_step
            && self.state.playing
            && self.state.step == 0
            && let Some(trans) = self.trans.as_ref().filter(|trans| trans.clock.is_none())
        {
            // Hidden playback that never got a timed transition frame still uses the press.
            self.step_start = trans.start + trans.dur.max(0.01);
        }
        let playback = self.playback_time(now);
        self.tick_triggers(doc, playback);
        self.expire_goto(now);
        if self.trans.is_some() && !self.transition_active(playback) {
            self.trans = None;
        }
        let mut actions: Vec<QueuedAction> = Vec::new();
        let mut keep = self.queue_clock_actions(doc, media, now, &mut actions);
        for queued in actions {
            before_slide_change_with(mic, self, doc, now, &queued.action, queued.from);
            if !self.apply_with_source(queued.action, doc, now, queued.from) {
                keep = false;
            }
        }
        if self.state.playing {
            let step = self.state.step;
            self.cue_media(doc, step, playback - self.step_start);
        }
        keep
    }

    /// Queue the step/auto-advance actions for `now`. Shared by the visible UI pass and the
    /// hidden logic tick so both read the same clock. Returns false when a preview should close.
    fn queue_clock_actions(&mut self, doc: &Presentation, media: &MediaHost, now: f64, actions: &mut Vec<QueuedAction>) -> bool {
        // Transition previews end with the transition, not the slide's click sequence.
        // Autoplay previews still play their animation steps before closing.
        if self.preview_only && !self.autoplay && self.trans.is_none() {
            return false;
        }
        let now = self.playback_time(now);
        let (step, playing) = (self.state.step, self.state.playing);
        let t_step = if playing { now - self.step_start } else { 0.0 };
        if playing {
            let dur = self.timeline(doc).step_duration(step);
            if t_step >= dur {
                let from = self.state.slide;
                let action = self.state.step_done(doc);
                actions.push(QueuedAction { action, from: Some(from) });
                self.step_end = now;
            }
        } else if self.trans.is_none() {
            // Auto-advance (After: timings) or autoplay preview. An automatic first step is started
            // by `ShowState` as the slide appears; starting it here too replayed it after Back (#844).
            // A Record Preview replays the recorded time on the slide: its deadline comes from the
            // slide-entry clock, not from the end of the last step.
            let idle_from = if self.recording_preview { self.slide_start } else { self.step_end.max(self.slide_start) };
            let idle = now - idle_from;
            let cur_step = self.state.step;
            let n_steps = self.timeline(doc).steps();
            let step_due = self.autoplay && cur_step < n_steps && idle > AUTOPLAY_DELAY;
            // The pass whose input cut the transition short draws the revealed slide first.
            let holding = self.clock_navigation_held() || self.trans_cut.is_some_and(|cut| now <= cut);
            if !holding && (step_due || (!self.rehearse && !self.preview_only && self.auto_advance_due(doc, idle) && !self.ended)) {
                // After timings still start pending animation steps. Only leaving the slide waits
                // for its playing audio, without restarting an already elapsed timer.
                if !self.audio_holds_departure(doc, media, n_steps) {
                    let from = self.state.slide;
                    let action = self.state.next(doc);
                    actions.push(QueuedAction { action, from: Some(from) });
                }
            } else if self.preview_only && cur_step >= n_steps && idle > PREVIEW_DELAY {
                return false;
            }
        }
        true
    }

    /// A click, a forward key, the wheel or a Next button while the slide's transition is still
    /// playing finishes the transition instead of going on, as PowerPoint does (#2084): the slide
    /// shows in full and a first step deferred by the transition starts from the cut.
    /// An On Click step still waits for another input. Returns whether a transition was cut short.
    pub(crate) fn finish_transition(&mut self, now: f64) -> bool {
        let now = self.playback_time(now);
        // The drawn transition runs from its own clock, which a slow first frame puts well after
        // the press. Once that frame is drawn, it is playing while it waits for the clock.
        let playing = self.trans.as_ref().is_some_and(|t| t.primed && t.clock.is_none()) || self.transition_active(now);
        if playing {
            if self.state.playing && self.state.step == 0 && self.step_start > now {
                self.step_start = now;
            }
            self.trans = None;
            self.trans_cut = Some(now);
        }
        playing
    }
    /// The time animation, transition and advance clocks read: a recording pause holds them at
    /// the pause instant while the pause itself is still measured from the real clock.
    pub(crate) fn playback_time(&self, now: f64) -> f64 {
        let now = self.clock(now);
        match self.record_paused_at {
            Some(at) => now.min(at),
            None => now,
        }
    }
    fn transition_active(&self, at: f64) -> bool {
        self.trans.as_ref().is_some_and(|trans| at < trans.clock.unwrap_or(trans.start) + trans.dur.max(0.01))
    }

    /// The clock origins used by the show, for deterministic hidden/resume regressions.
    #[cfg(test)]
    pub(crate) fn clock_snapshot(&self) -> ClockSnapshot {
        ClockSnapshot {
            step_start: self.step_start,
            slide_start: self.slide_start,
            step_end: self.step_end,
            show_start: self.show_start,
            last_move: self.last_move,
        }
    }

    /// Presenter elapsed seconds at `now`, using the same clock as the view.
    #[cfg(test)]
    pub(crate) fn presenter_elapsed(&self, now: f64) -> f64 {
        self.timer.elapsed(now)
    }

    /// True while the pointer moved in the last 2.5 s; the media controls and GIF button hide after that.
    fn pointer_awake(&self, now: f64) -> bool {
        now - self.last_move < POINTER_IDLE
    }

    /// Whether a still pointer is hidden: after 2.5 s in a full-screen show, unless Keep mouse
    /// cursor visible is on. Reading View always keeps it.
    fn hides_idle_cursor(&self, now: f64) -> bool {
        !self.pointer_awake(now) && !self.reading && !self.keep_cursor
    }

    /// Pen and laser are different pointers: turning one on puts the other away.
    fn set_pen(&mut self, on: bool) {
        self.pen = on;
        self.ink_mode = if on { InkMode::Pen } else { InkMode::Arrow };
        if on {
            self.laser = false;
        }
    }

    fn set_laser(&mut self, on: bool) {
        self.laser = on;
        if on {
            self.pen = false;
            self.ink_mode = InkMode::Arrow;
        }
    }

    /// The arrow pointer: no ink and no laser dot.
    fn arrow(&mut self) {
        self.pen = false;
        self.laser = false;
        self.ink_mode = InkMode::Arrow;
    }

    /// A Record preview plays the deck's narration even when Play Narrations is off.
    fn without_narration(&self, doc: &Presentation) -> bool {
        doc.show.without_narration && !self.recording_preview
    }

    /// Seconds until the slide's recorded After timing: a Record preview replays the recording
    /// even when the deck's Use Timings setting is off. Ordinary playback keeps that setting.
    fn preview_advance_after(&self, doc: &Presentation) -> Option<f64> {
        if self.recording_preview && !self.ended {
            doc.slides.get(self.state.slide).and_then(|s| s.transition.as_ref()).and_then(|t| t.advance_after_ms).map(|ms| ms as f64 / 1000.0)
        } else {
            self.state.advance_after(doc)
        }
    }

    /// Whether this pass is due to advance, using the preview's timing lookup.
    fn auto_advance_due(&self, doc: &Presentation, elapsed: f64) -> bool {
        self.preview_advance_after(doc).is_some_and(|after| !self.state.playing && elapsed.is_finite() && elapsed >= after)
    }
    /// Whether hidden logic still has time-driven work and should keep requesting wake-ups.
    #[allow(dead_code)]
    pub(crate) fn hidden_time_driven(&self, doc: &Presentation) -> bool {
        self.started
            && !self.ended
            && (self.state.playing
                || self.trans.is_some()
                || self.autoplay
                || self.preview_advance_after(doc).is_some()
                || !self.pending_media.is_empty())
    }
    /// Whether this show keeps timings, narration, ink and laser: a rehearsal or a live take.
    fn keeps_recording(&self) -> bool {
        if self.recording_preview {
            return false;
        }

        self.rehearse || (self.record && self.capturing)
    }

    /// A take that quitting must not silently drop, capturing or already stopped but unsaved.
    #[allow(dead_code)]
    pub(crate) fn has_unsaved_take(&self) -> bool {
        if self.recording_preview {
            return false;
        }
        let exists = self.rehearse || (self.record && (self.capturing || self.record_view.captured));
        // A capture that is still running has moved on since its checkpoint even when no callback
        // advanced the version: the new dwell time must be finalized. A paused or stopped take
        // with no other change stays a no-op.
        let elapsed = self.capturing && self.committed_at.is_some_and(|at| self.last_now - at > 0.05);
        exists && (self.committed_version != Some(self.capture_version) || elapsed)
    }

    /// Whether this show holds an unsaved take owned by the presentation `uid`.
    pub(crate) fn has_unsaved_take_for(&self, uid: u64) -> bool {
        self.doc_uid == Some(uid) && self.has_unsaved_take()
    }

    pub(crate) fn unsaved_take_version_for(&self, uid: u64) -> Option<u64> {
        self.has_unsaved_take_for(uid).then_some(self.capture_version)
    }

    pub(crate) fn unsaved_take_identity(&self) -> Option<(u64, u64)> {
        if self.has_unsaved_take() { self.doc_uid.map(|uid| (uid, self.capture_version)) } else { None }
    }

    /// Whether a live recording show owns the shared microphone.
    pub(crate) fn owns_microphone(&self) -> bool {
        !self.recording_preview && (self.mic_tried || self.mic_ok) && (self.record || self.rehearse)
    }

    pub(crate) fn capture_changed(&mut self) {
        self.capture_version = self.capture_version.wrapping_add(1);
    }

    pub(crate) fn remember_slide(&mut self, doc: &Presentation, index: usize) {
        if let Some(slide) = doc.slides.get(index) {
            // The first slide recorded at an index keeps it: a different slide that later lands on
            // the same index (a delete or a reorder) must not take over the material captured for
            // the earlier one, or the save writes that material to the wrong slide.
            self.take_slide_ids.entry(index).or_insert(slide.id);
        }
    }

    /// Whether the Record view's chrome is on screen: its clicks are not clicks on the slide.
    #[allow(dead_code)]
    fn record_chrome(&self) -> bool {
        self.record && !self.recording_preview
    }

    /// The red Record button starts capture: restart the clocks and empty the take's buffers.
    pub(crate) fn begin_recording(&mut self, now: f64) {
        // Record resets the slide-origin clock; delayed starts still pending belong to the new
        // origin, so shift their deadlines instead of letting them fire early in the take.
        let old_start = self.slide_start;
        let shift = now - old_start;
        if shift.is_finite() && shift != 0.0 {
            for (_, due) in &mut self.pending_media {
                *due += shift;
            }
        }
        self.step_start = now;
        self.slide_start = now;
        self.step_end = now;
        self.show_start = now;
        self.last_move = now;
        self.record_paused_at = None;
        self.pause_slide = None;
        self.pause_slide_start = None;
        self.mic_tried = false;
        self.mic_error = None;
        self.capturing = true;
        self.capture_version = self.capture_version.wrapping_add(1);
        self.committed_version = None;
        self.committed_at = None;
        self.timings.clear();
        self.timing_entry = None;
        self.take_slide_ids.clear();
        self.visit_offset_ms = 0;
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.ink_strokes.clear();
        self.ink_active = None;
        self.laser_live.clear();
        self.laser_live_cut = false;
        self.laser_cut_slides.clear();
        self.take_media_held = false;
        self.take_media_paused.clear();
    }

    /// Drop a retained rejected take's buffers on an explicit discard, leaving nothing to save.
    pub(crate) fn discard_take(&mut self) {
        self.end_recording();
        self.rehearse = false;
        self.mic_tried = false;
        self.mic_ok = false;
        self.mic_error = None;
        self.timings.clear();
        self.take_slide_ids.clear();
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.ink_strokes.clear();
        self.laser_live.clear();
        self.laser_live_cut = false;
        self.laser_cut_slides.clear();
        self.record_view.awaiting_retry = false;
        self.record_view.captured = false;
        self.record_view.pending_discard = false;
        self.record_view.status = record::RecordStatus::Idle;
        self.take_media_held = false;
        self.take_media_paused.clear();
    }

    /// Start a control-requested take through the Record view, so its status, clock and captured
    /// flag match the capture the show is running.
    pub(crate) fn start_record_view(&mut self, now: f64) {
        let mut rec = std::mem::take(&mut self.record_view);
        rec.start(self, now);
        self.record_view = rec;
    }

    /// Hold the slide clocks while the recording is paused, shifting them on resume.
    pub(crate) fn pause_recording(&mut self, now: f64) {
        self.capturing = false;
        if self.record_paused_at.is_none() {
            self.record_paused_at = Some(now);
            self.pause_slide = Some(self.state.slide);
            self.pause_slide_start = Some(self.slide_start);
        }
    }

    /// Pause a live Record take and its microphone before Quit waits on other answers.
    pub(crate) fn pause_capture(&mut self, doc: &Presentation, mut mic: Option<&mut (dyn MicIn + 'static)>, now: f64) {
        let mut rec = std::mem::take(&mut self.record_view);
        rec.pause(self, now);
        let slide = self.state.slide;
        // The microphone may belong to a standalone recorder when this show's toggle is off.
        if self.owns_microphone() {
            take_narration(mic.as_deref_mut(), self, slide, now);
            if let Some(mic) = mic {
                mic.stop();
            }
            self.mic_ok = false;
        }
        self.stash_ink(doc, slide, true, now);
        self.stash_laser(slide, true, now);
        self.end_take_timing(now);
        self.record_view = rec;
    }

    /// Resume the take paused by `pause_capture` after the Quit was cancelled.
    pub(crate) fn resume_capture(&mut self, now: f64) {
        let mut rec = std::mem::take(&mut self.record_view);
        rec.resume(self, now);
        self.record_view = rec;
    }

    pub(crate) fn resume_recording(&mut self, now: f64) {
        let held_at = self.playback_time(now);
        let Some(at) = self.record_paused_at.take() else { return };
        self.capturing = true;
        self.capture_changed();
        let dt = (now - at).max(0.0);
        let held_start = self.pause_slide_start.take();
        // A visit opened during the pause (leaving and returning to the held slide) reset
        // `slide_start`, so shifting it by the pause length would put it in the future and drop
        // the dwell after Resume. Only a visit that stayed put gets the pause shift.
        let held = self.pause_slide.take() == Some(self.state.slide) && held_start.is_some_and(|origin| (origin - self.slide_start).abs() <= 1e-9);
        if held {
            if dt.is_finite() {
                if self.transition_active(held_at) {
                    if let Some(trans) = &mut self.trans {
                        trans.start += dt;
                        if let Some(clock) = trans.clock.as_mut() {
                            *clock += dt;
                        }
                    }
                } else {
                    self.trans = None;
                }
                self.step_start += dt;
                self.slide_start += dt;
                self.step_end += dt;
                // Delayed automatic starts keep their remaining delay across the hold.
                for (_, due) in &mut self.pending_media {
                    *due += dt;
                }
            }
        } else {
            self.trans = None;
            self.step_start = now;
            self.slide_start = now;
            self.step_end = now;
            self.media_slide = None;
            self.pending_media.clear();
        }
        if dt.is_finite() {
            self.show_start += dt;
            self.last_move += dt;
        }
    }

    pub(crate) fn end_recording(&mut self) {
        self.capturing = false;
        self.record_paused_at = None;
        self.pause_slide = None;
        self.pause_slide_start = None;
    }

    /// Test fixture: push `n` recorded ink strokes on slide 0, each becoming one `ink.stroke`
    /// command in the take's save batch.
    #[cfg(test)]
    pub(crate) fn record_test_strokes(&mut self, n: usize) {
        for _ in 0..n {
            self.recorded.push((0, vec![(1.0, 1.0), (2.0, 2.0)], InkMode::Pen, Rgba::rgb(0, 0, 0), 2.0, 0));
        }
    }

    pub(crate) fn end_take_timing(&mut self, now: f64) {
        let secs = now - self.slide_start;
        let slide = self.state.slide;
        self.record_timing(slide, secs);
    }

    /// Record the current visit's cumulative dwell, replacing an earlier checkpoint in the same
    /// visit (Pause/Resume shifts `slide_start`, so every reading is cumulative for the visit).
    fn record_timing(&mut self, slide: usize, secs: f64) {
        if !secs.is_finite() || secs < 0.0 {
            return;
        }
        let changed = match self.timing_entry {
            Some(i) if i < self.timings.len() && self.timings[i].0 == slide => {
                let changed = self.timings[i].1 != secs;
                self.timings[i] = (slide, secs);
                changed
            }
            _ => {
                self.timing_entry = Some(self.timings.len());
                self.timings.push((slide, secs));
                true
            }
        };
        if changed {
            self.capture_changed();
        }
    }

    pub(crate) fn set_ink_mode(&mut self, mode: InkMode) {
        self.ink_mode = mode;
        self.pen = mode.draws();
        if mode != InkMode::Arrow {
            self.laser = false;
        }
    }

    pub(crate) fn ink_mode(&self) -> InkMode {
        self.ink_mode
    }

    pub(crate) fn set_ink_color(&mut self, color: Rgba) {
        self.ink_color = color;
    }

    pub(crate) fn ink_color(&self) -> Rgba {
        self.ink_color
    }

    pub(crate) fn ink_active(&self) -> bool {
        self.ink_mode.draws()
    }

    pub(crate) fn has_ink(&self) -> bool {
        !self.ink_strokes.is_empty()
    }

    pub(crate) fn stroke_count(&self) -> usize {
        self.ink_strokes.len()
    }

    /// Move the pen's strokes into the recording, in slide points. Always clears live ink.
    fn stash_ink(&mut self, doc: &Presentation, slide: usize, keep: bool, now: f64) {
        let at_ms = ((now - self.slide_start).max(0.0) * 1000.0) as u32 + self.visit_offset_ms;
        let strokes = std::mem::take(&mut self.ink_strokes);
        self.ink_active = None;
        let (w, h) = (doc.slide_size.width, doc.slide_size.height);
        if !keep || !(w > 0.0 && h > 0.0) {
            return;
        }
        let mut recorded = false;
        for stroke in strokes {
            if !stroke.in_take {
                continue;
            }
            let mut pts = Vec::new();
            for q in stroke.points.iter().take(4096) {
                let (x, y) = (q.x as f64 * w, q.y as f64 * h);
                if x.is_finite() && y.is_finite() {
                    pts.push((x, y));
                }
            }
            if pts.len() >= 2 {
                self.recorded.push((slide, pts, stroke.mode, stroke.color, stroke.width, stroke.at_ms.unwrap_or(at_ms)));
                recorded = true;
            }
        }
        if recorded {
            self.capture_changed();
        }
    }

    fn stash_laser(&mut self, slide: usize, keep: bool, now: f64) {
        let mut pts = std::mem::take(&mut self.laser_live);
        let mut cut = std::mem::take(&mut self.laser_live_cut);
        if keep {
            // A stashed segment ends with the dot hidden: the presenter stopped drawing or
            // paused, so a Preview replay must not leave the last dot standing.
            if !pts.is_empty() && !pts.last().is_some_and(|p| p.3) {
                if pts.len() < 4096 {
                    let end_ms = (((now - self.slide_start).max(0.0) * 1000.0).min(f64::from(u32::MAX)) as u32).saturating_add(self.visit_offset_ms);
                    let t = pts.last().map(|p| p.2).unwrap_or(0).max(end_ms);
                    pts.push((0.0, 0.0, t, true));
                } else {
                    cut = true;
                }
            }
            if cut {
                self.laser_cut_slides.insert(slide);
            }
            if !pts.is_empty() {
                self.laser_saved.push((slide, pts));
                self.capture_changed();
            }
        }
    }

    fn note_laser(&mut self, x: f64, y: f64, t_ms: u32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        if self.laser_live.len() >= 4096 {
            self.laser_live_cut = true;
            return;
        }
        if let Some((px, py, pt, hidden)) = self.laser_live.last() {
            let moved = (x - px).hypot(y - py) >= 1.5;
            if !*hidden && t_ms.saturating_sub(*pt) < 40 && !moved {
                return;
            }
        }
        self.laser_live.push((x, y, t_ms, false));
        self.capture_changed();
    }

    /// Record that the live laser dot is hidden from `t_ms` on, if it was showing.
    fn note_laser_hidden(&mut self, t_ms: u32) {
        if self.laser_live.last().is_some_and(|p| p.3) {
            return;
        }
        let visible = self.laser_live.last().is_some_and(|p| !p.3)
            || self.laser_saved.iter().rev().find(|(i, _)| *i == self.state.slide).and_then(|(_, pts)| pts.last()).is_some_and(|p| !p.3);
        if !visible {
            return;
        }
        if self.laser_live.len() >= 4096 {
            self.laser_live_cut = true;
            return;
        }
        let last = self.laser_live.last().map(|p| p.2).unwrap_or(0);
        self.laser_live.push((0.0, 0.0, t_ms.max(last), true));
        self.capture_changed();
    }

    /// Remove the whole live or recorded strokes on this slide passing near `at`, in slide
    /// points. Returns whether anything was removed.
    pub(crate) fn erase_ink_at(&mut self, doc: &Presentation, at: Point, radius: f64) -> bool {
        let (w, h) = (doc.slide_size.width, doc.slide_size.height);
        let slide = self.state.slide;
        let before_strokes = self.strokes.len();
        self.strokes.retain(|stroke| !stroke_hit(&stroke.points, at, radius + stroke.width / 2.0));
        let before_ink = self.ink_strokes.len();
        self.ink_strokes.retain(|stroke| {
            if stroke.in_take && w > 0.0 && h > 0.0 {
                let pts: Vec<Point> = stroke.points.iter().map(|p| Point::new(f64::from(p.x) * w, f64::from(p.y) * h)).collect();
                return !stroke_hit(&pts, at, radius + stroke.width / 2.0);
            }
            true
        });
        let before_recorded = self.recorded.len();
        self.recorded.retain(|(s, pts, _, _, width, _)| {
            if *s != slide {
                return true;
            }
            let pts: Vec<Point> = pts.iter().map(|(x, y)| Point::new(*x, *y)).collect();
            !stroke_hit(&pts, at, radius + width / 2.0)
        });
        self.ink_active = None;
        let removed_live = self.strokes.len() != before_strokes;
        let removed_captured = self.ink_strokes.len() != before_ink || self.recorded.len() != before_recorded;
        if removed_captured || (removed_live && self.keeps_recording()) {
            self.capture_changed();
        }
        removed_live || removed_captured
    }

    #[allow(dead_code)]
    fn record_bar_hit(&self, ctx: &egui::Context) -> bool {
        ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| self.record_bar_hit_at(ctx, p))
    }

    #[allow(dead_code)]
    fn record_bar_hit_at(&self, ctx: &egui::Context, pos: Pos2) -> bool {
        self.record_chrome() && self.record_view.chrome_contains(ctx.content_rect(), pos)
    }

    fn timeline(&mut self, doc: &Presentation) -> &Timeline {
        let i = self.state.slide;
        if self.timeline.as_ref().is_none_or(|(k, _)| *k != i) {
            self.timeline = Some((i, ShowState::timeline(doc, i)));
        }
        match &self.timeline {
            Some((_, t)) => t,
            None => {
                static EMPTY: std::sync::OnceLock<Timeline> = std::sync::OnceLock::new();
                EMPTY.get_or_init(Timeline::default)
            }
        }
    }

    #[allow(dead_code)]
    fn apply(&mut self, a: ShowAction, doc: &Presentation, now: f64) -> bool {
        self.apply_with_source(a, doc, now, None)
    }

    pub(crate) fn apply_with_source(&mut self, a: ShowAction, doc: &Presentation, now: f64, source: Option<usize>) -> bool {
        let now = self.clock(now);
        match a {
            ShowAction::PlayStep(k) => {
                self.deferred_first_step = false;
                self.step_start = now;
                self.media_clock = Some((k, f64::NEG_INFINITY));
            }
            ShowAction::FinishStep(n) => {
                // A step cut short by a click still sets off the media it holds.
                self.cue_media(doc, n, f64::INFINITY);
                self.step_end = now;
            }
            ShowAction::StepBack(_) => {
                self.media_clock = None;
                self.step_end = now;
            }
            ShowAction::Slide(i) => {
                self.remember_slide(doc, i);
                self.ended = false;
                // The next canvas pass has the current room and restores fit before painting.
                self.zoomed = false;
                self.zoom_arm = false;
                let outgoing = source.or_else(|| self.state.departed().or_else(|| self.timeline.as_ref().map(|t| t.0))).unwrap_or(self.state.slide);
                if self.rehearse || (self.record && self.capturing && !self.recording_preview) {
                    let secs = now - self.slide_start;
                    self.record_timing(outgoing, secs);
                }
                // Revisited ink and laser keep their time on the combined slide timeline.
                if i != outgoing {
                    let prior: f64 = self.timings.iter().filter(|(slide, _)| *slide == i).map(|(_, secs)| *secs).sum();
                    self.visit_offset_ms = (prior.max(0.0) * 1000.0).round().min(f64::from(u32::MAX)) as u32;
                }
                self.timing_entry = None;
                let from = self.frames.shown_slide();
                if from != Some(i) {
                    self.last_viewed = from;
                }
                // Going back plays the transition the slide left behind came in with, reversed
                // (#1531); a queued Back that a later step overtook keeps the forward one.
                let back = self.state.backward && self.state.slide == i && from.is_some_and(|f| f != i);
                let (kind, option, dur) = doc
                    .slides
                    .get(if back { from.unwrap_or(i) } else { i })
                    .and_then(|s| s.transition.as_ref())
                    .map(|t| (t.kind.clone(), t.option.clone(), t.duration_ms as f64 / 1000.0))
                    .unwrap_or(("none".into(), String::new(), 0.0));
                // Morph needs no reversing: a Morph from the old slide to the new one is the
                // reversed Morph.
                let reverse = back && kind != "morph";
                // Dated before the slide clock is reset below, so the outgoing picture shows only
                // what had been drawn when the presenter left it.
                let ink_until = self.recording_preview.then(|| {
                    let left = source.or_else(|| self.state.departed()).unwrap_or(self.state.slide);
                    preview_ink_until_ms(doc, left, preview_elapsed_ms(self, now))
                });
                self.trans = if kind != "none" && dur > 0.0 && !doc.show.without_animation {
                    Some(Transition { from, start: now, clock: None, primed: false, kind, option, dur, reverse, ink_until })
                } else {
                    None
                };
                self.slide_start = now;
                self.step_start = now;
                self.step_end = now;
                self.media_clock = None;
                self.strokes.clear();
                // The live ink was already stashed for the slide being left by the navigation
                // hook; nothing drawn there may paint or save on the slide that arrives.
                self.ink_strokes.clear();
                self.ink_active = None;
                self.last_erase = None;
                if self.preview_only {
                    return false;
                }
                self.after_enter(doc, now);
            }
            ShowAction::End => {
                self.ended = true;
                if self.preview_only {
                    return false;
                }
            }
            ShowAction::Exit => return false,
            ShowAction::None => {}
        }
        true
    }

    /// On entering a slide: auto-play its first step when it begins With/After Previous, once the
    /// slide's transition is over.
    /// `ShowState` already starts such a step when it enters the slide (#631: asking it for the
    /// next step again finished the step at once, so the slide appeared fully built), so only
    /// its clock starts here. Autoplay previews start an On Click first step themselves.
    fn after_enter(&mut self, doc: &Presentation, now: f64) {
        let started = if self.state.playing {
            Some(self.state.step)
        } else if self.autoplay {
            match self.state.next(doc) {
                ShowAction::PlayStep(k) => Some(k),
                _ => None,
            }
        } else {
            None
        };
        self.deferred_first_step = self.trans.is_some() && started == Some(0);
        if let Some(k) = started {
            // The slide's transition plays first; its animations start when it has finished, as
            // in PowerPoint (#2089). Hidden playback uses the key press until there is a drawn clock.
            self.step_start = self.trans.as_ref().map_or(now, |t| now.max(t.start + t.dur.max(0.01)));
            self.media_clock = Some((k, f64::NEG_INFINITY));
        }
    }

    /// Queue the media effects (Play, Pause, Stop) of main step `step` that the show reached since
    /// the last call, up to `t` seconds into the step (#116).
    fn cue_media(&mut self, doc: &Presentation, step: usize, t: f64) {
        let Some((k, from)) = self.media_clock else { return };
        if k != step {
            self.media_clock = None;
            return;
        }
        let slide = self.state.slide;
        let cues = self.timeline(doc).media_cues(step, from, t);
        let effects: Vec<(ShapeId, String)> =
            cues.iter().filter_map(|e| doc.slides.get(slide).and_then(|s| s.animations.get(e.anim)).map(|a| (e.shape, a.effect.clone()))).collect();
        self.media_cues.extend(effects);
        self.media_clock = if t.is_finite() { Some((k, t)) } else { None };
    }
}

fn state_for(tl: &Timeline, id: ShapeId, step: usize, t: f64, plays: &[TriggerPlay], stamps: &[StepStamp]) -> ShapeState {
    let a = tl.state_ordered(id, None, step, t, plays, stamps);
    ShapeState {
        paras: tl.paragraph_targets(id).into_iter().map(|p| (p, ParaState::from(tl.state_ordered(id, Some(p), step, t, plays, stamps)))).collect(),
        ..ShapeState::from(a)
    }
}

/// Whether starting the show takes the whole screen. Reading view and "Browsed by an individual (window)" stay in the window.
fn show_fills_screen(reading: bool, show_type: &str) -> bool {
    !reading && show_type != "browsed"
}

#[cfg(test)]
mod tests;

/// The requested presenter start mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresenterStart {
    /// Do not open a presenter window.
    Off,
    /// Use the saved setting and available displays.
    Setting,
    /// Open the presenter regardless of the display count.
    Forced,
}

/// The blank audience screen colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blank {
    /// Black audience screen.
    Black,
    /// White audience screen.
    White,
}

impl Show {
    /// The current zoom window in slide space.
    pub(crate) fn zoom_window(&self) -> Option<craft::behavior::kurbo::Rect> {
        self.zoomed.then(|| self.view.visible())
    }

    /// The active recorded laser sample at `now` during a Record Preview, and its colour.
    pub(crate) fn preview_laser(&self, doc: &Presentation, now: f64) -> Option<(f64, f64, deckcraft_model::Rgba)> {
        if !self.recording_preview || self.ended || self.blank.is_some() {
            return None;
        }
        let elapsed = preview_elapsed_ms(self, now);
        let trace = doc.slides.get(self.state.slide)?.laser.as_ref()?;
        let sample = trace.points.iter().filter(|p| p.t_ms <= elapsed).max_by_key(|p| p.t_ms)?;
        if sample.hidden {
            return None;
        }
        Some((sample.x, sample.y, trace.color))
    }
}

impl Show {
    /// Zooms the audience at a slide point.
    pub(crate) fn zoom_at(&mut self, at: craft::behavior::kurbo::Point, inputs: &ShowZoomInputs<'_>) {
        if !at.x.is_finite() || !at.y.is_finite() {
            return;
        }
        let current = view_zoom::device(&self.view, inputs.pixels_per_point);
        let next = inputs.scheme.step(current, 1, inputs.size);
        let target = inputs.scheme.clamp(next.min(current * zoom::ZOOM_SCALE), inputs.size);
        let screen = self.view.to_screen(at);
        view_zoom::about(&mut self.view, screen, target, true, inputs.pixels_per_point);
        self.zoomed = true;
        self.zoom_arm = false;
    }

    fn update_zoomed(&mut self, pixels_per_point: f32, scheme: &craft::behavior::ZoomScheme) {
        self.zoomed = view_zoom::device(&self.view, pixels_per_point) > scheme.hundred * 1.001;
    }
}

impl Show {
    /// The next show wake deadline.
    pub(crate) fn next_wake(&self, doc: &Presentation, media: &MediaHost, now: f64) -> Option<f64> {
        if self.hold.is_some() || !now.is_finite() {
            return None;
        }
        let mut wake: Option<f64> = None;
        let mut consider = |deadline: f64| {
            if deadline.is_finite() {
                let deadline = deadline.max(now);
                wake = Some(wake.map_or(deadline, |old| old.min(deadline)));
            }
        };
        if let Some(trans) = &self.trans {
            consider((now + 1.0 / 60.0).min(trans.clock.unwrap_or(trans.start) + trans.dur.max(0.01)));
        }
        let fallback;
        let timeline = match &self.timeline {
            Some((slide, tl)) if *slide == self.state.slide => tl,
            _ => {
                fallback = ShowState::timeline(doc, self.state.slide);
                &fallback
            }
        };
        if self.state.playing {
            consider((now + 1.0 / 60.0).min(self.step_start + timeline.step_duration(self.state.step)));
        }
        if self.state.trigger_playing() {
            consider(now + 1.0 / 60.0);
        }
        if !self.state.playing && self.trans.is_none() {
            let idle_from = if self.recording_preview { self.slide_start } else { self.step_end.max(self.slide_start) };
            if !self.clock_navigation_held() {
                if self.autoplay && self.state.step < timeline.steps() {
                    consider(idle_from + AUTOPLAY_DELAY);
                }
                // The media clock already wakes the show while the expired timer waits.
                if !self.rehearse
                    && !self.preview_only
                    && !self.ended
                    && let Some(deadline) = self.preview_advance_after(doc).map(|after| idle_from + after)
                    && (deadline > now || !self.audio_holds_departure(doc, media, timeline.steps()))
                {
                    consider(deadline);
                }
            }
            if self.preview_only && self.autoplay && self.state.step >= timeline.steps() {
                consider(idle_from + PREVIEW_DELAY);
            }
        }
        if !self.goto.is_empty() {
            consider(self.goto_at + zoom::GOTO_HOLD);
        }
        // The rehearsal readout counts in tenths of a second.
        if self.rehearse && !self.ended {
            consider(now + 0.1);
        }
        for (_, due) in &self.pending_media {
            consider(*due);
        }
        if self.pointer_awake(now) {
            consider(self.last_move + POINTER_IDLE);
        }
        if self.presenter {
            if !self.timer.paused() {
                let elapsed = self.timer.elapsed(now);
                consider(now + 1.0 - elapsed.fract());
            }
            if self.remote_opened {
                consider(self.remote_sent + 0.2);
            }
        }
        if self.recording_preview && !self.ended {
            let elapsed = preview_elapsed_ms(self, now);
            if let Some(next) = preview_next_ink_ms(doc, self.state.slide, elapsed) {
                consider(self.slide_start + f64::from(next) / 1000.0);
            }
            if let Some(next) = preview_next_laser_ms(self, doc, now) {
                consider(self.slide_start + f64::from(next) / 1000.0);
            }
        }
        wake
    }

    fn clock_navigation_held(&self) -> bool {
        self.grid || self.presenter_grid || self.zoomed || self.zoom_arm
    }

    fn audio_holds_departure(&self, doc: &Presentation, media: &MediaHost, steps: usize) -> bool {
        (doc.show.without_animation || self.state.step >= steps)
            && !self.preview_only
            && self.media_slide == Some(self.state.slide)
            && media.playing_slide_audio(doc, self.state.slide)
    }
}

/// Idle delay between steps in an autoplay preview.
const AUTOPLAY_DELAY: f64 = 0.3;

/// Idle delay before a completed preview closes.
const PREVIEW_DELAY: f64 = 0.8;

/// Idle interval shared by the cursor and transient media controls.
const POINTER_IDLE: f64 = 2.5;

impl Show {
    /// Holds every clock `t` seconds after the show's start; `None` lets them run again.
    pub(crate) fn set_hold(&mut self, t: Option<f64>) {
        self.hold = t.filter(|t| t.is_finite());
    }

    /// The time the show's clocks read for a frame at `now`: the held time, once the show has started.
    pub(crate) fn clock(&self, now: f64) -> f64 {
        match self.hold {
            Some(t) if self.started => self.show_start + t,
            _ => now,
        }
    }
}

impl Show {
    /// The shell page kind for this show.
    pub(crate) fn page_kind(&self, doc: &Presentation, remote: bool) -> craft::ui::shell::PageKind {
        if show_fills_screen(self.reading, &doc.show.show_type) && !(self.presenter_start != PresenterStart::Off && remote) {
            craft::ui::shell::PageKind::Presentation
        } else {
            craft::ui::shell::PageKind::Window
        }
    }
}

pub use grid::GridSource;

pub(crate) mod bars;
pub(crate) mod commands;
pub(crate) mod frames;
pub(crate) mod grid;
pub(crate) mod record;
pub(crate) mod tool;

/// The show command scope shared with the browser presenter shell.
pub const SHOW_SCOPE: craft::ui::runtime::commands::CommandScope = <commands::ShowCommands as craft::ui::runtime::commands::CommandSet>::SCOPE;

/// Current canvas inputs used by show zoom operations.
pub(crate) struct ShowZoomInputs<'a> {
    /// Slide extent in document units.
    pub size: Size,
    /// Device scale of the current window.
    pub pixels_per_point: f32,
    /// The scope's edge-to-edge fitted zoom scheme.
    pub scheme: &'a craft::behavior::ZoomScheme,
}

/// The largest narration WAV `show.narration` accepts, in bytes.
const MAX_NARRATION_BYTES: usize = 48_000_000;

fn narration_sample_cap() -> usize {
    (MAX_NARRATION_BYTES - 44) / 2
}

struct NarrationWav {
    wav: Vec<u8>,
    cut: bool,
}

fn narration_wav(rate: u32, samples: &[f32]) -> Option<NarrationWav> {
    if !(8_000..=192_000).contains(&rate) {
        return None;
    }
    // Synchronization padding is inserted silence before a late segment; it is not captured
    // audio and must not dilute the RMS that decides whether the microphone heard anything.
    // Validate a separate slice, but encode the padded buffer so the speech keeps its clock.
    let first = samples.iter().position(|s| s.is_finite() && *s != 0.0)?;
    let min_n = (rate as u64).saturating_mul(200) / 1000 + (rate as u64) / 100;
    let max = MAX_NARRATION_BYTES.saturating_sub(44) / 2;
    let cut = samples.len() > max;
    let samples = &samples[..samples.len().min(max)];
    let voice = &samples[first.min(samples.len())..];
    let mut sum = 0.0f64;
    let mut n = 0u64;
    for s in voice {
        if s.is_finite() {
            let v = *s as f64;
            sum += v * v;
            n += 1;
        }
    }
    if n < min_n.max(1) {
        return None;
    }
    let rms = (sum / n as f64).sqrt();
    if !rms.is_finite() || rms < 0.008 {
        return None;
    }
    Some(NarrationWav { wav: deckcraft_media::wav_mono(rate, samples).ok()?, cut })
}

fn saved_status(narr: bool, ink: bool, laser: bool) -> &'static str {
    match (narr, ink, laser) {
        (false, false, false) => "Recording saved: slide timings.",
        (true, false, false) => "Recording saved: slide timings and narration.",
        (false, true, false) => "Recording saved: slide timings and ink.",
        (false, false, true) => "Recording saved: slide timings and laser.",
        (true, true, false) => "Recording saved: slide timings, narration and ink.",
        (true, false, true) => "Recording saved: slide timings, narration and laser.",
        (false, true, true) => "Recording saved: slide timings, ink and laser.",
        (true, true, true) => "Recording saved: slide timings, narration, ink and laser.",
    }
}

/// The same navigation hook for a section that holds the microphone rather than the app. A slide
/// change drains everything the take gathered on the slide being left: narration, ink and laser.
pub(crate) fn before_slide_change_with(mic: &mut MicSlot, show: &mut Show, doc: &Presentation, now: f64, action: &ShowAction, from: Option<usize>) {
    if show.keeps_recording() && matches!(action, ShowAction::Slide(_)) {
        let left = from.or_else(|| show.state.departed()).unwrap_or(show.state.slide);
        take_narration(mic.as_deref_mut(), show, left, now);
        show.stash_ink(doc, left, true, now);
        show.stash_laser(left, true, now);
    }
}

pub(crate) fn before_slide_change(app: &mut SlideApp, show: &mut Show, doc: &Presentation, now: f64, action: &ShowAction, from: Option<usize>) {
    before_slide_change_with(&mut app.services.mic, show, doc, now, action, from);
}

/// Open the microphone for a live slide-show take. The Record view shows its device as on from
/// the host's services alone; the stream must actually start, or a recorded show quietly saves
/// timings and ink with no narration.
pub(crate) fn start_show_mic(mic: &mut MicSlot, show: &mut Show) {
    // Starting host capture is the person's decision: a folder-confined agent request may resume
    // a take, but no path under confinement may open the microphone. Record the refusal so later
    // frames do not retry it until the person acts.
    if deckcraft_engine::file_access::current().is_some() {
        show.mic_tried = true;
        show.mic_ok = false;
        show.mic_error = Some("Microphone recording is not available to agent requests: start it in the app".to_string());
        return;
    }
    show.mic_tried = true;
    let Some(mic) = mic.as_mut() else {
        show.mic_ok = false;
        show.mic_error = Some("The microphone is not available".to_string());
        return;
    };
    match mic.start() {
        Ok(()) => {
            show.mic_ok = true;
            show.mic_error = None;
        }
        Err(e) => {
            show.mic_ok = false;
            show.mic_error = Some(e);
        }
    }
}

/// Hand the microphone's buffer to `slide`, padding muted stretches so each segment keeps its
/// position on the recording clock (silence before a later segment, not a removed gap).
pub(crate) fn take_narration(mic: Option<&mut (dyn MicIn + 'static)>, show: &mut Show, slide: usize, now: f64) {
    if !show.mic_ok {
        return;
    }
    let Some(mic) = mic else { return };
    let mut cut = show.narration_cut;
    if mic.dropped() {
        cut = true;
    }
    let (rate, samples) = mic.take();
    if samples.is_empty() || !(8_000..=192_000).contains(&rate) {
        show.narration_cut = cut;
        return;
    }
    let sample_count = samples.len();
    let segment: Vec<f32> = samples.into_iter().take(narration_sample_cap()).collect();
    if sample_count > narration_sample_cap() {
        cut = true;
    }
    let elapsed = (now - show.slide_start).max(0.0);
    let elapsed = if elapsed.is_finite() { elapsed } else { 0.0 };
    let max_keep = (rate as usize).saturating_mul(600).min(narration_sample_cap());
    // Place the segment by its uncapped interval on the slide clock, then cut only the part
    // beyond the storage horizon; late speech must not shift earlier to fit.
    let raw_end = elapsed * rate as f64;
    let raw_end = if raw_end.is_finite() && raw_end > 0.0 { raw_end.round().min(usize::MAX as f64) as usize } else { 0 };
    // Place the segment by the interval the microphone actually captured: the capped prefix keeps
    // the start it was recorded at, so a long take is cut at the storage horizon instead of being
    // shifted later with silence in front of it.
    // Earlier visits occupy the head of this slide's narration timeline.
    let visit_base = (show.visit_offset_ms as usize).saturating_mul(rate as usize) / 1000;
    let raw_start = visit_base.saturating_add(raw_end.saturating_sub(sample_count));
    if raw_start >= max_keep {
        cut = true;
    } else {
        let take = segment.len().min(max_keep - raw_start);
        if take < segment.len() {
            cut = true;
        }
        match show.narration.iter_mut().find(|(i, _, _)| *i == slide) {
            Some((_, take_rate, kept)) if *take_rate == rate => {
                if raw_start > kept.len() {
                    kept.resize(raw_start, 0.0);
                }
                if kept.len() > max_keep {
                    kept.truncate(max_keep);
                }
                let room = max_keep.saturating_sub(kept.len());
                if take > room {
                    cut = true;
                }
                kept.extend(segment[..take.min(room)].iter().copied());
            }
            Some(entry) => {
                // A resumed capture can come from a device with a different default rate:
                // resample the segment to the take's rate and append it after earlier narration
                // instead of replacing what was already spoken.
                let target_rate = entry.1;
                let scaled = resample_linear(&segment[..take], rate, target_rate);
                let scale = target_rate as f64 / rate as f64;
                let start_at = (raw_start as f64 * scale).round() as usize;
                let max_keep_target = (target_rate as usize).saturating_mul(600).min(narration_sample_cap());
                if entry.2.len() > max_keep_target {
                    entry.2.truncate(max_keep_target);
                }
                if entry.2.len() < start_at {
                    entry.2.resize(start_at, 0.0);
                }
                let room = max_keep_target.saturating_sub(entry.2.len());
                if scaled.len() > room {
                    cut = true;
                }
                entry.2.extend(scaled.into_iter().take(room));
            }
            None => {
                let mut kept = Vec::new();
                if raw_start > 0 {
                    kept.resize(raw_start, 0.0);
                }
                let room = max_keep.saturating_sub(kept.len());
                if take > room {
                    cut = true;
                }
                kept.extend(segment[..take.min(room)].iter().copied());
                show.narration.push((slide, rate, kept));
            }
        }
    }
    show.narration_cut = cut;
    show.capture_changed();
}

/// Linearly resample mono samples from `from` Hz to `to` Hz.
fn resample_linear(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if samples.is_empty() || from == 0 || to == 0 || from == to {
        return samples.to_vec();
    }
    let out_len = ((samples.len() as f64) * to as f64 / from as f64).round().max(1.0) as usize;
    let step = from as f64 / to as f64;
    let last = samples.len().saturating_sub(1);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * step;
        let lo = (pos.floor() as usize).min(last);
        let hi = (lo + 1).min(last);
        let frac = (pos - pos.floor()) as f32;
        out.push(samples[lo] * (1.0 - frac) + samples[hi] * frac);
    }
    out
}

/// What a take's `edit.batch` did: how many commands ran, and any failures.
#[derive(Clone, Debug, Default)]
pub(crate) struct TakeSave {
    pub commands: usize,
    pub ran: usize,
    pub failed: Vec<String>,
    pub refused: bool,
}

impl TakeSave {
    /// Nothing was written: the take must stay unsaved so it can be retried or kept.
    pub(crate) fn failed_totally(&self) -> bool {
        // An explicit refusal is a failure even when no command was assembled for it; the default
        // empty result stays the successful no-op.
        if self.refused {
            return true;
        }
        self.commands > 0 && self.ran == 0 && !self.failed.is_empty()
    }

    pub(crate) fn failure_reason(&self) -> String {
        self.failed.first().cloned().unwrap_or_else(|| "the recording could not be saved".to_string())
    }
}

/// Write the take's timings, narration, ink and laser into the deck as one undo step.
fn resolve_take_slide(doc: &Presentation, show: &Show, index: usize) -> Result<usize, String> {
    if let Some(id) = show.take_slide_ids.get(&index).copied() {
        doc.slide_index(id).ok_or_else(|| format!("the slide recorded at position {} is no longer in the presentation", index.saturating_add(1)))
    } else if index < doc.slides.len() {
        Ok(index)
    } else {
        Err(format!("the slide recorded at position {} is no longer in the presentation", index.saturating_add(1)))
    }
}

#[allow(clippy::cognitive_complexity)]
pub(crate) fn save_take(app: &mut SlideApp, show: &mut Show, doc: &Presentation, now: f64) -> TakeSave {
    if !show.has_unsaved_take() || !(show.rehearse || (show.record && show.record_view.captured)) {
        return TakeSave::default();
    }
    let live = show.rehearse || show.record_view.status == record::RecordStatus::Recording;
    let live_recording = show.record && show.record_view.status == record::RecordStatus::Recording;
    if show.mic_tried
        && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
    {
        show.mic_error = Some(e);
    }
    if show.record {
        take_narration(app.services.mic.as_deref_mut(), show, show.state.slide, now);
    }
    show.stash_ink(doc, show.state.slide, live, now);
    show.stash_laser(show.state.slide, live, now);
    if live {
        let slide = show.state.slide;
        let secs = now - show.slide_start;
        show.record_timing(slide, secs);
    }
    let mut source_indices: Vec<usize> = Vec::new();
    source_indices.extend(show.timings.iter().map(|(i, _)| *i));
    source_indices.extend(show.recorded.iter().map(|(i, ..)| *i));
    source_indices.extend(show.narration.iter().map(|(i, ..)| *i));
    source_indices.extend(show.laser_saved.iter().map(|(i, _)| *i));
    source_indices.extend(show.laser_cut_slides.iter().copied());
    source_indices.sort_unstable();
    source_indices.dedup();
    let mut slide_map: std::collections::HashMap<usize, usize> = Default::default();
    for index in source_indices {
        match resolve_take_slide(doc, show, index) {
            Ok(slide) => {
                slide_map.insert(index, slide);
            }
            Err(reason) => {
                let outcome = TakeSave { commands: 0, ran: 0, failed: vec![reason.clone()], refused: true };
                if show.record {
                    app.notify(format!("Recording could not be saved: {reason}"));
                } else {
                    app.notify(format!("Slide timings could not be saved: {reason}"));
                }
                return outcome;
            }
        }
    }
    let mut commands: Vec<serde_json::Value> = Vec::new();
    if show.record {
        let mut touched: Vec<usize> = slide_map.values().copied().collect();
        touched.sort_unstable();
        touched.dedup();
        for i in touched {
            commands.push(json!({"id": "show.clearRecording", "params": {"scope": "current", "index": i}}));
        }
    }
    // A slide visited twice keeps both visits' narration on one timeline, so its timing is the sum
    // of those visits: the engine keeps the last `transition.timing` written for an index.
    let mut dwell: std::collections::BTreeMap<usize, f64> = Default::default();
    for (i, secs) in &show.timings {
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        *dwell.entry(*i).or_insert(0.0) += secs;
    }
    for (i, secs) in dwell {
        let Some(&index) = slide_map.get(&i) else { continue };
        let ms = (secs * 1000.0).round() as u64;
        commands.push(json!({"id": "transition.timing", "params": {"index": index, "after": ms}}));
    }
    let mut cut = 0usize;
    let mut laser_cut_slides: std::collections::BTreeSet<usize> = show.laser_cut_slides.iter().filter_map(|i| slide_map.get(i).copied()).collect();
    let mut recorded_narration = 0usize;
    if show.record {
        for (i, pts, mode, color, width, at_ms) in &show.recorded {
            let Some(&index) = slide_map.get(i) else { continue };
            let points: Vec<_> = pts.iter().map(|(x, y)| json!([x, y, 0.5])).collect();
            commands.push(json!({"id": "ink.stroke", "params": {
                "index": index,
                "points": points,
                "width": width,
                "color": [color.r, color.g, color.b],
                "highlighter": *mode == InkMode::Highlighter,
                "at": at_ms,
            }}));
        }
        for (i, rate, samples) in &show.narration {
            let Some(&index) = slide_map.get(i) else { continue };
            let Some(wav) = narration_wav(*rate, samples) else { continue };
            cut += usize::from(wav.cut);
            recorded_narration = recorded_narration.saturating_add(1);
            commands.push(json!({"id": "show.narration", "params": {
                "index": index, "name": "narration.wav", "data": deckcraft_engine::cmd::base64_encode(&wav.wav)
            }}));
        }
        let lc = doc.show.laser_color;
        // `show.laser` replaces the slide's whole trace, so Pause/Stop segments on one slide
        // are concatenated in recorded order before emitting one command per slide.
        let mut laser_by_slide: std::collections::BTreeMap<usize, Vec<(f64, f64, u32, bool)>> = Default::default();
        for (i, pts) in &show.laser_saved {
            if let Some(&index) = slide_map.get(i) {
                laser_by_slide.entry(index).or_default().extend_from_slice(pts);
            }
        }
        for (i, mut pts) in laser_by_slide {
            if pts.len() > 4096 {
                pts.truncate(4096);
                laser_cut_slides.insert(i);
            }
            let points: Vec<_> = pts.iter().map(|(x, y, t, hidden)| if *hidden { json!([x, y, t, true]) } else { json!([x, y, t]) }).collect();
            commands.push(json!({"id": "show.laser", "params": {"index": i, "points": points, "color": [lc.r, lc.g, lc.b]}}));
        }
        commands.push(json!({"id": "show.setup", "params": {"useTimings": true}}));
    }
    let command_count = commands.len();
    let batch_refused = command_count > 10_000;
    // A live take refused at the batch limit must keep capturing: the close prompt can be
    // cancelled and the Record view must still match the running microphone.
    let preserve_capture = live_recording && batch_refused;
    let capture_stopped = show.mic_tried && !preserve_capture;
    if capture_stopped {
        app.stop_mic();
        show.mic_ok = false;
    }
    let mut failed: Vec<String> = Vec::new();
    let mut ran = 0usize;
    if !commands.is_empty() {
        if batch_refused {
            failed.push("the take is larger than the 10,000-command batch limit".to_string());
        } else {
            match app.run("edit.batch", json!({"commands": commands, "atomic": true})) {
                Ok(v) => {
                    ran = v.get("ran").and_then(|r| r.as_u64()).and_then(|r| usize::try_from(r).ok()).unwrap_or(0);
                    failed = v
                        .get("failed")
                        .and_then(|f| f.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                }
                Err(e) => failed.push(e),
            }
        }
    }
    let outcome = TakeSave { commands: command_count, ran, failed, refused: batch_refused };
    let total_failure = outcome.failed_totally();
    // A partial replacement is still a failed commit: the batch rolled back atomically and the
    // take buffers stay unsaved so the user can retry instead of saving half a recording.
    if outcome.failed.is_empty() {
        show.committed_version = Some(show.capture_version);
        show.committed_at = Some(now);
    }
    if show.record && capture_stopped && show.record_view.status == record::RecordStatus::Recording {
        // The microphone is gone but the Record view stays open: hold it, so Resume starts the
        // microphone again instead of recording silent material under a new version.
        let mut rec = std::mem::take(&mut show.record_view);
        rec.pause(show, now);
        show.record_view = rec;
    }
    if show.record {
        let narration_limit = if cut == 0 && !show.narration_cut {
            None
        } else {
            let slides = cut.max(usize::from(show.narration_cut));
            Some(format!(
                "the narration on {slides} slide{} was cut at the {:.0} MB limit",
                if slides == 1 { "" } else { "s" },
                MAX_NARRATION_BYTES as f64 / 1_000_000.0
            ))
        };
        let laser_cut = laser_cut_slides.len();
        let laser_limit = (laser_cut > 0)
            .then(|| format!("the laser on {laser_cut} slide{} was cut at the 4096-sample limit", if laser_cut == 1 { "" } else { "s" }));
        let limit = match (narration_limit, laser_limit) {
            (Some(a), Some(b)) => Some(format!("{a} and {b}")),
            (a, b) => a.or(b),
        };
        let status = if total_failure {
            format!("Recording could not be saved: {}", outcome.failure_reason())
        } else if !outcome.failed.is_empty() {
            let n = outcome.failed.len();
            format!(
                "Recording could not be saved completely: {n} part{} failed ({}); the take is kept to retry",
                if n == 1 { "" } else { "s" },
                outcome.failed[0]
            )
        } else {
            match (&show.mic_error, &limit) {
                (Some(e), Some(l)) => format!("Recording saved, but the microphone stopped: {e}, and {l}"),
                (Some(e), None) => format!("Recording saved, but the microphone stopped: {e}"),
                (None, Some(l)) => format!("Recording saved, but {l}"),
                (None, None) => saved_status(recorded_narration > 0, !show.recorded.is_empty(), !show.laser_saved.is_empty()).to_string(),
            }
        };
        app.notify(status);
    } else if !outcome.failed.is_empty() {
        app.notify(format!("Slide timings could not be saved: {}", outcome.failure_reason()));
    } else {
        app.notify("Slide timings recorded.");
    }
    outcome
}

/// Whether the open Record view holds a typed notes script owned by `uid` that its document does
/// not have yet: closing `uid` would lose it unless the user saves or explicitly discards it.
pub(crate) fn has_unsaved_notes(show: Option<&Show>, active: Option<u64>, uid: u64) -> bool {
    show.is_some_and(|show| record::notes::has_unsaved_for(&show.record_view, uid, active.or(show.doc_uid)))
}

/// Drop `uid`'s pending Record notes draft, keeping the document and its other state.
pub(crate) fn discard_notes_for(app: &mut SlideApp, uid: u64) {
    let owned = app.show.as_ref().is_some_and(|show| record::notes::owner(app, &show.record_view) == Some(uid));
    if owned && let Some(show) = app.show.as_mut() {
        show.record_view.notes_edit.reset_in(uid, None);
    }
}

/// Write the Record view's pending notes draft into its document, so a save that follows reads the
/// text the presenter typed. The draft is kept when the write fails. With `uid`, only a draft
/// owned by that presentation is flushed; another presentation's unwritable draft never blocks
/// saving this one (`None` flushes the draft whichever document owns it, for Save All/Quit).
pub(crate) fn flush_record_notes(app: &mut SlideApp, uid: Option<u64>) -> Result<(), String> {
    let Some(mut show) = app.show.take() else { return Ok(()) };
    let mut rec = std::mem::take(&mut show.record_view);
    let owned = uid.is_none_or(|uid| record::notes::owner(app, &rec) == Some(uid));
    let result = if owned { record::notes::flush(app, &mut rec, show.state.slide) } else { Ok(()) };
    show.record_view = rec;
    app.show = Some(show);
    result
}

/// Commit the show's unsaved take to the presentation it recorded, once, restoring whichever
/// presentation was active before the batch.
pub(crate) fn finalize_show_take_for(app: &mut SlideApp, show: &mut Show, uid: u64, now: f64) -> Result<TakeSave, String> {
    if !show.has_unsaved_take() {
        return Ok(TakeSave::default());
    }
    if show.doc_uid.is_some_and(|owner| owner != uid) {
        return Err("the recording belongs to another presentation".into());
    }
    let now = show.clock(now);
    let previous = app.session.active().map(|d| d.uid);
    let switch = if previous != Some(uid) {
        let Some(index) = app.session.documents().iter().position(|d| d.uid == uid) else {
            show.record_view.awaiting_retry = true;
            show.record_view.status = record::RecordStatus::Idle;
            return Err("the recorded presentation is no longer open".into());
        };
        Some(app.session.switch_active_background(index))
    } else {
        None
    };
    let Some(doc) = app.session.active().filter(|d| d.uid == uid).map(|d| d.doc.clone()) else {
        if let Some(switch) = switch {
            app.session.restore_active_background(switch);
        }
        show.record_view.awaiting_retry = true;
        show.record_view.status = record::RecordStatus::Idle;
        return Err("the recorded presentation is no longer open".into());
    };
    let outcome = save_take(app, show, &doc, now);
    if let Some(switch) = switch {
        app.session.restore_active_background(switch);
    }
    if !outcome.failed.is_empty() {
        show.record_view.awaiting_retry = true;
        show.record_view.status = record::RecordStatus::Idle;
        return Err(format!("the recording could not be saved: {}", outcome.failure_reason()));
    }
    show.record_view.awaiting_retry = false;
    Ok(outcome)
}

/// Commit the show's unsaved take to its owning presentation once.
pub(crate) fn finalize_show_take(app: &mut SlideApp, show: &mut Show, now: f64) -> Result<TakeSave, String> {
    if !show.has_unsaved_take() {
        return Ok(TakeSave::default());
    }
    let uid = show.doc_uid.or_else(|| app.session.active().map(|d| d.uid)).ok_or("no presentation open")?;
    finalize_show_take_for(app, show, uid, now)
}

/// Finish a closing show: commit its take once, close presenter/media and return the editor to the
/// slide the show ended on. On total save failure `Err` leaves the take in `show` for a retry.
pub(crate) fn finish_show(app: &mut SlideApp, show: &mut Show, now: f64) -> Result<(), String> {
    // An edit still in the Record view's notes field belongs to the document too: write it before
    // the take is finalized and the show closes. A failed write keeps the show open with the draft.
    {
        let mut rec = std::mem::take(&mut show.record_view);
        let result = record::notes::flush(app, &mut rec, show.state.slide);
        show.record_view = rec;
        result?;
    }
    finalize_show_take(app, show, now)?;
    if let Some(host) = app.services.presenter.as_mut() {
        host.close();
    }
    app.media.stop_owned(crate::media::Owner::Show);
    if !show.recording_preview && !show.preview_only {
        let last = show.state.slide;
        let params = json!({"index": last});
        if let Some(idx) = show.doc_uid.and_then(|uid| app.session.documents().iter().position(|d| d.uid == uid)) {
            if app.session.active_index() == Some(idx) {
                let _ = app.run("slide.go", params);
            } else if let Err(error) = app.session.with_active(idx, |session| session.execute("slide.go", &params)) {
                // `with_active` keeps the user's active document and its open text-edit session
                // (the Cancel baseline) intact while the show selects its owner's last slide.
                app.set_status(error.to_string());
            }
        } else {
            let _ = app.run("slide.go", params);
        }
    }
    Ok(())
}

/// End the active show definitively (control/automation `show.end`). If the take cannot be saved
/// at all, the show stays open with the take intact.
pub(crate) fn end_show(app: &mut SlideApp, now: f64) -> Result<(), String> {
    let Some(mut show) = app.show.take() else {
        return Ok(());
    };
    match finish_show(app, &mut show, now) {
        Ok(()) => Ok(()),
        Err(reason) => {
            app.show = Some(show);
            Err(reason)
        }
    }
}

/// Whether a clip's autoplay applies with the show's narration policy.
pub(crate) fn play_on_enter(clip: &deckcraft_model::MediaClip, without_narration: bool) -> bool {
    clip.autoplay && !(clip.narration && without_narration)
}
