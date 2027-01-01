//! Slide Show: full-screen playback with transitions and animations (`deckcraft-anim`),
//! keyboard/mouse navigation, pen, black/white screens, See All Slides, zoom, presenter view
//! and rehearsed timings.

use craft::behavior::canvas::zoom as view_zoom;
use craft::behavior::kurbo::{Point, Size};
use deckcraft_anim::{Click, HitShape, Layer, LinkJump, ShowAction, ShowState, Source, StepStamp, Timeline, TriggerPlay};
use deckcraft_color::Rgba;
use deckcraft_media::MicIn;
use deckcraft_model::text::Hyperlink;
use deckcraft_model::{Presentation, ShapeId, SlideId};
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

    #[allow(dead_code)]
    pub(crate) fn width_scale(self) -> f64 {
        if self == Self::Highlighter { 3.0 } else { 1.0 }
    }
}

/// One live stroke on the show canvas, in normalized slide coordinates.
#[derive(Clone, Debug)]
pub(crate) struct InkStroke {
    /// The slide the stroke was drawn on, independent of the show's current index by save time.
    pub slide: usize,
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

pub(crate) type MicSlot = Option<Box<dyn MicIn>>;

use crate::SlideApp;

mod media;
mod presenter;
pub(crate) mod render;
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
    /// Transition-only preview requested by the control channel or Transitions ribbon.
    pub transition_preview: bool,
    /// Record Slide Show: keep timings, narration, ink and laser when the show ends.
    pub record: bool,
    /// The Record view moves its state out while it draws, so capture paths use this flag.
    pub(crate) capturing: bool,
    /// The Record view shell's own state (clock, layout, sections, device hooks).
    pub(crate) record_view: record::RecordView,
    /// When a recording pause started; the show clock is shifted by the pause length.
    record_paused_at: Option<f64>,
    /// Last `save_take` fell back to an in-memory pending payload (no recovery file on disk).
    save_memory_only: bool,
    /// A held close stopped show-owned media; Record Resume must restart autoplay media.
    pub(crate) held_media: bool,
    /// A transition sound whose slide was entered while the take was paused; Resume starts it.
    pub(crate) held_transition_sound: Option<(deckcraft_model::MediaId, bool)>,
    /// Autoplay clips deferred while the take was paused; Resume starts exactly these unless the
    /// presenter took one over by hand.
    pub(crate) deferred_media: Vec<deckcraft_model::ShapeId>,
    /// The slide the take was held on, so a slide opened while held starts its clock at resume.
    pause_slide: Option<usize>,
    /// The frame clock of the last drawn pass, used to date the take's last slide.
    pub(crate) last_now: f64,
    /// A pause stashed the gesture currently under the pointer into `recorded`; a subsequent
    /// cancel must remove that prefix too.
    pub(crate) paused_gesture_prefix: bool,
    /// `recorded.len()` before the pause's stash, so cancel never removes an older stroke.
    pub(crate) paused_recorded_len: usize,
    /// A resumed drag added a second display entry seeded with the previous endpoint.
    pub(crate) display_continuation: bool,
    /// The pointer is currently down for a pen gesture (cleared on release/cancel).
    pub(crate) gesture_down: bool,
    /// Why the microphone stopped on its own during the take.
    pub(crate) mic_error: Option<String>,
    /// When the first captured samples arrived (`slide`, active elapsed seconds); earlier active
    /// time on that slide is preserved as leading silence.
    pub(crate) mic_first_samples: Option<(usize, f64)>,
    /// Leading-silence measurement is done for this microphone attempt.
    pub(crate) mic_silence_done: bool,
    /// Detached recovery commands retained after a memory-only close attempt, so retries reuse
    /// the same payload instead of copying private recording data again.
    detached_recovery: Option<(Vec<serde_json::Value>, String)>,
    /// Index in `PENDING_TAKES` for the memory-only copy held for this take, so it can be cleared
    /// when the payload is invalidated or later written durably.
    detached_pending: Option<usize>,
    /// Set Up Slide Show ▸ Keep mouse cursor visible: a still pointer is not hidden (#1445).
    pub keep_cursor: bool,
    timeline: Option<(usize, Timeline)>,
    step_start: f64,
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
    strokes: Vec<Vec<Point>>,
    /// The ink tool selected for the show or the recording toolbar.
    ink_mode: InkMode,
    /// The colour the pen and highlighter draw with.
    ink_color: Rgba,
    /// The pen's width in slide points; the highlighter scales this by three.
    #[allow(dead_code)]
    ink_width: f64,
    /// Ink with tool, colour and timestamp, kept for a recorded take.
    ink_strokes: Vec<InkStroke>,
    /// Styled strokes kept for display across Pause/Resume; `ink_strokes` is drained into the take.
    ink_display: Vec<InkStroke>,
    /// Pen strokes kept while recording, in slide points with the time drawn.
    recorded: Vec<(usize, Vec<(f64, f64)>, InkMode, Rgba, f64, u32)>,
    /// Laser samples on the current slide, and the traces saved with a take.
    laser_live: Vec<(f64, f64, u32)>,
    laser_saved: Vec<(usize, Vec<(f64, f64, u32)>)>,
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
    media_cues: Vec<(ShapeId, String, f64)>,
    /// Automatic clips waiting for their slide-start delay: (shape, due time).
    pub(crate) pending_media: Vec<(ShapeId, f64)>,
    /// The slide narration still belongs to. Producers move `state.slide` before `advance` sees
    /// their action, so this lags one change and the departing slide receives its take.
    pub(crate) narration_slide: usize,
    /// The take was stashed by `save_take`; closing later must not stash it again.
    pub(crate) take_saved: bool,
    /// Slide identities at show start: captured indices resolve through these, so a slide move
    /// while the show runs cannot redirect narration/ink to the slide that took its place.
    take_slide_ids: Vec<SlideId>,
    /// The presentation dimensions at show start, used to serialize ink even after a deck switch.
    document_size: (f64, f64),
    /// The laser colour at show start, kept for detached recovery after a deck switch.
    laser_color: Rgba,
    /// The slide whose duration the next slide-change timing belongs to, independent of the
    /// timeline cache (two queued changes in one frame share that cache).
    timing_slide: usize,
    /// Active recording time (from `slide_start`) already stored in `timings` for the current
    /// slide visit. Pause stores a prefix while Resume keeps `slide_start` (the ink timestamp
    /// clock), so later segments record only the new time instead of overlapping it.
    timing_base: f64,
    /// Completed visit durations per slide index: saved ink adds the total of earlier visits so
    /// a stroke on a revisited slide keeps its place after those visits during replay. A pause
    /// does not end a visit, so its segments never become an offset for the same visit.
    ink_visits: Vec<(usize, f64)>,
    /// When the Microphone switch was turned Off during a take; unmuting inserts the muted
    /// interval as silence so later speech keeps its place on the recording clock.
    /// `(slide, active recording seconds)` when the microphone was switched off mid-take.
    narration_muted: Option<(usize, f64)>,
    /// The document this show started in; a take is saved only while it is still active.
    pub(crate) doc_uid: u64,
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
    /// Live layers (playing videos, Cameos) painted over the base frame.
    live: Vec<ShapeId>,
    /// Clicks played of each triggered animation (what the shapes look like when none is running).
    plays: Vec<(ShapeId, usize)>,
    /// The frames animated GIFs show.
    gif: u64,
    /// Sequence of the baked camera frame when a Cameo inside a fading group is rendered from it;
    /// `None` for a camera-free frame (sequence `0` is a real first frame).
    camera: Option<u64>,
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
    /// The departing slide's recording-preview ink cutoff (ms), frozen when the transition began.
    old_ink_until_ms: Option<u32>,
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
            state: ShowState::start_at(doc, from),
            take_slide_ids: doc.slides.iter().map(|s| s.id).collect(),
            document_size: (doc.slide_size.width, doc.slide_size.height),
            laser_color: doc.show.laser_color,
            timing_slide: from,
            timing_base: 0.0,
            ink_visits: vec![],
            reading,
            presenter,
            preview_only: false,
            autoplay: false,
            rehearse: false,
            keep_cursor: false,
            recording_preview: false,
            transition_preview: false,
            record: false,
            capturing: false,
            record_view: record::RecordView::default(),
            record_paused_at: None,
            save_memory_only: false,
            held_media: false,
            held_transition_sound: None,
            deferred_media: Vec::new(),
            pause_slide: None,
            last_now: 0.0,
            paused_gesture_prefix: false,
            paused_recorded_len: 0,
            display_continuation: false,
            gesture_down: false,
            mic_error: None,
            mic_first_samples: None,
            mic_silence_done: false,
            detached_recovery: None,
            detached_pending: None,
            timeline: None,
            step_start: 0.0,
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
            ink_mode: InkMode::Arrow,
            ink_color: Rgba::rgb(0xFF, 0x00, 0x00),
            ink_width: 2.25,
            ink_strokes: vec![],
            ink_display: vec![],
            recorded: vec![],
            laser_live: vec![],
            laser_saved: vec![],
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
            narration_slide: from,
            take_saved: false,
            narration_muted: None,
            doc_uid: 0,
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
            Some(Transition {
                from,
                start: now,
                clock: None,
                primed: false,
                kind,
                option,
                dur,
                reverse: false,
                old_ink_until_ms: self.recording_preview.then(|| ((now - self.slide_start).max(0.0) * 1000.0) as u32),
            })
        } else {
            None
        };
        self.preview_only = true;
        self.transition_preview = true;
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
    }

    /// Whether hidden logic is running a show that has already passed its first visible frame.
    pub(crate) fn hidden_started(&self) -> bool {
        self.started
    }

    /// Advance the show's own clocks and automatic steps on a hidden logic pass. Drawing is a
    /// separate concern, so a minimized show keeps playing instead of inventing a pause policy.
    /// Returns false when the show should close (preview ended).
    pub(crate) fn advance_hidden(&mut self, doc: &Presentation, now: f64) -> bool {
        let now = self.clock(now);
        self.last_now = now;
        self.tick_triggers(doc, now);
        self.expire_goto(now);
        if self.trans.as_ref().is_some_and(|trans| now - trans.start >= trans.dur.max(0.01)) {
            self.trans = None;
        }
        let mut actions = Vec::new();
        let mut keep = self.queue_clock_actions(doc, now, &mut actions);
        for action in actions {
            if !self.apply(action, doc, now) {
                keep = false;
            }
        }
        if self.state.playing {
            let step = self.state.step;
            self.cue_media(doc, step, now - self.step_start);
        }
        keep
    }

    /// Queue the step/auto-advance actions for `now`. Shared by the visible UI pass and the
    /// hidden logic tick so both read the same clock. Returns false when a preview should close.
    fn queue_clock_actions(&mut self, doc: &Presentation, now: f64, actions: &mut Vec<ShowAction>) -> bool {
        let now = self.clock(now);
        let (step, playing) = (self.state.step, self.state.playing);
        let t_step = if playing { now - self.step_start } else { 0.0 };
        if playing {
            let dur = self.timeline(doc).step_duration(step);
            if t_step >= dur {
                actions.push(self.state.step_done(doc));
                self.step_end = now;
            }
        } else if self.trans.is_none() {
            // Auto-advance (After: timings) or autoplay preview. An automatic first step is started
            // by `ShowState` as the slide appears; starting it here too replayed it after Back (#844).
            let idle = now - self.step_end.max(self.slide_start);
            let cur_step = self.state.step;
            let n_steps = self.timeline(doc).steps();
            let step_due = self.autoplay && cur_step < n_steps && idle > AUTOPLAY_DELAY;
            // The pass whose input cut the transition short draws the revealed slide first.
            let holding = self.clock_navigation_held() || self.trans_cut.is_some_and(|cut| now <= cut);
            if !holding && (step_due || (!self.rehearse && self.state.auto_advance_due(doc, idle) && !self.ended)) {
                actions.push(self.state.next(doc));
            } else if self.preview_only && cur_step >= n_steps && idle > PREVIEW_DELAY {
                return false;
            }
        }
        true
    }

    /// A click, a forward key, the wheel or a Next button while the slide's transition is still
    /// playing finishes the transition instead of going on, as PowerPoint does (#2084): the slide
    /// shows in full and the next animation waits for another input. Returns whether a transition
    /// was cut short.
    pub(crate) fn finish_transition(&mut self, now: f64) -> bool {
        let playing = self.trans.as_ref().is_some_and(|t| now - t.start < t.dur.max(0.01));
        if playing {
            self.trans = None;
            self.trans_cut = Some(now);
        }
        playing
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
        doc.show.without_narration && !(self.recording_preview && !self.transition_preview)
    }
    /// Whether hidden logic still has time-driven work and should keep requesting wake-ups.
    #[allow(dead_code)]
    pub(crate) fn hidden_time_driven(&self, doc: &Presentation) -> bool {
        self.started
            && !self.ended
            && (self.state.playing
                || self.trans.is_some()
                || self.autoplay
                || self.state.advance_after(doc).is_some()
                || !self.pending_media.is_empty())
    }
    /// Whether this show keeps timings, narration, ink and laser: a rehearsal or a live take.
    fn keeps_recording(&self) -> bool {
        if self.recording_preview {
            return false;
        }

        self.rehearse || (self.record && self.capturing)
    }

    /// Whether a recording take is paused: automatic media waits while its clock is held.
    pub(crate) fn take_paused(&self) -> bool {
        self.record && !self.recording_preview && self.record_paused_at.is_some()
    }

    /// A take that quitting must not silently drop, capturing or already stopped but unsaved.
    #[allow(dead_code)]
    pub(crate) fn has_unsaved_take(&self) -> bool {
        if self.recording_preview {
            return false;
        }
        self.rehearse || (self.record && (self.capturing || self.record_view.captured))
    }

    /// Whether the Record view's chrome is on screen: its clicks are not clicks on the slide.
    #[allow(dead_code)]
    fn record_chrome(&self) -> bool {
        self.record && !self.recording_preview
    }

    /// New capture invalidates any cached close-retry payload: it describes older work only, and
    /// its process-memory fallback slot is cleared so obsolete private recording data is not kept.
    fn invalidate_detached_recovery(&mut self) {
        self.detached_recovery = None;
        clear_pending_slot(&mut self.detached_pending);
    }

    /// Show a recovery/error sentence in the Record view's notice slot (visible in Show).
    pub(crate) fn set_record_notice(&mut self, message: &str) {
        self.record_view.notice = Some(message.to_string());
    }

    /// After a failed native close holds Show with capture disabled, align the Record view:
    /// pause its timer/status and reset mic bookkeeping without invalidating the held recovery.
    pub(crate) fn hold_after_failed_close(&mut self, now: f64) {
        self.record_view.hold_paused(now);
        self.mic_tried = false;
        self.mic_ok = false;
        self.capturing = false;
        if self.record_paused_at.is_none() {
            self.record_paused_at = Some(now);
            if self.pause_slide.is_none() {
                self.pause_slide = Some(self.state.slide);
            }
        }
    }

    /// The red Record button starts capture: restart the clocks and empty the take's buffers.
    /// Record that narration capture is muted; `elapsed` is the take's active recording clock,
    /// so a pause between mute and unmute is not counted as muted time.
    pub(crate) fn mute_narration(&mut self, elapsed: f64) {
        self.narration_muted.get_or_insert((self.state.slide, elapsed.max(0.0)));
    }

    /// Unmute and preserve the muted interval as silence for this slide's take. `elapsed` is the
    /// take's active recording clock; on a slide change the padding is bounded by the time spent
    /// on the new slide.
    pub(crate) fn unmute_narration(&mut self, slide: usize, elapsed: f64) {
        let Some((muted_slide, start)) = self.narration_muted.take() else { return };
        let end = elapsed.max(0.0);
        let secs = if muted_slide == slide { (end - start).max(0.0) } else { 0.0 }.clamp(0.0, 600.0);
        self.pad_narration(slide, secs);
    }

    fn pad_narration(&mut self, slide: usize, secs: f64) {
        let secs = secs.clamp(0.0, 600.0);
        if secs <= 0.0 {
            return;
        }
        let rate = self.narration.iter().find(|(i, _, _)| *i == slide).map(|(_, r, _)| *r).unwrap_or(48_000).max(1);
        let want = ((secs * f64::from(rate)) as usize).min(narration_sample_cap());
        if want == 0 {
            return;
        }
        match self.narration.iter_mut().find(|(i, _, _)| *i == slide) {
            Some((_, _, kept)) => {
                let room = narration_room(rate, kept.len()).min(want);
                kept.extend(std::iter::repeat_n(0.0, room));
            }
            None => self.narration.push((slide, rate, vec![0.0; want])),
        }
    }

    /// Close a mute interval at a slide change: pad the departing slide with its muted seconds
    /// and reopen the interval on the destination when capture remains muted.
    fn finalize_mute_for_slide_change(&mut self, now: f64, departure: usize, destination: usize) {
        let Some((muted_slide, start)) = self.narration_muted.take() else { return };
        let elapsed = (now - self.slide_start).max(0.0);
        let secs = if muted_slide == departure { (elapsed - start).max(0.0) } else { 0.0 };
        self.pad_narration(muted_slide, secs);
        self.narration_muted = Some((destination, 0.0));
    }

    /// Open the microphone for a take started by the Record view. The switch may be off; the
    /// caller only invokes this when it is on. Failures surface through `mic_error`.
    pub(crate) fn start_mic_capture(&mut self, mic: &mut MicSlot) {
        if self.mic_tried {
            return;
        }
        self.mic_tried = true;
        self.invalidate_detached_recovery();
        self.mic_first_samples = None;
        self.mic_silence_done = false;
        match mic.as_deref_mut() {
            Some(mic) => match mic.start() {
                Ok(()) => {
                    self.mic_ok = true;
                    self.mic_error = None;
                }
                Err(e) => {
                    self.mic_ok = false;
                    self.mic_error = Some(e);
                }
            },
            None => {
                self.mic_ok = false;
                self.mic_error = Some("no microphone is available".into());
            }
        }
    }

    /// Bind the show's take identity to the deck on screen: the deck a take records and the
    /// slide snapshot its captured indices resolve through. A deck switch under an open show (a
    /// control-channel `file.new`) leaves the previous deck's identity behind while the show
    /// renders the active deck.
    pub(crate) fn bind_deck(&mut self, doc_uid: u64, doc: &Presentation) {
        if self.doc_uid == doc_uid {
            return;
        }
        self.doc_uid = doc_uid;
        self.take_slide_ids = doc.slides.iter().map(|s| s.id).collect();
        self.document_size = (doc.slide_size.width, doc.slide_size.height);
    }

    /// Shared recording-start transition for control-channel takes: initializes the Record view
    /// status/timer and capture state together.
    pub(crate) fn start_take(&mut self, now: f64) {
        self.invalidate_detached_recovery();
        let mut rec = std::mem::take(&mut self.record_view);
        rec.start(self, now);
        self.record_view = rec;
    }

    pub(crate) fn begin_recording(&mut self, now: f64) {
        self.invalidate_detached_recovery();
        self.step_start = now;
        self.slide_start = now;
        self.step_end = now;
        self.show_start = now;
        self.last_move = now;
        self.record_paused_at = None;
        self.mic_tried = false;
        self.mic_ok = false;
        self.mic_error = None;
        self.mic_first_samples = None;
        self.mic_silence_done = false;
        self.narration_muted = None;
        self.capturing = true;
        // A take narrates the slide on screen, even when a command moved the show without a
        // visible pass updating the owner.
        self.narration_slide = self.state.slide;
        self.timings.clear();
        self.timing_slide = self.state.slide;
        self.timing_base = 0.0;
        self.ink_visits.clear();
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.ink_strokes.clear();
        self.ink_display.clear();
        self.laser_live.clear();
    }

    /// Hold the slide clocks while the recording is paused, shifting them on resume.
    pub(crate) fn pause_recording(&mut self, now: f64) {
        self.invalidate_detached_recovery();
        self.capturing = false;
        if self.record_paused_at.is_none() {
            self.record_paused_at = Some(now);
            self.pause_slide = Some(self.state.slide);
        }
    }

    pub(crate) fn resume_recording(&mut self, now: f64) {
        let Some(at) = self.record_paused_at.take() else { return };
        self.invalidate_detached_recovery();
        self.capturing = true;
        let dt = (now - at).max(0.0);
        let moved = self.pause_slide.take().is_some_and(|held| held != self.state.slide);
        if moved {
            self.step_start = now;
            self.slide_start = now;
            self.timing_base = 0.0;
        } else if dt.is_finite() {
            self.step_start += dt;
            self.slide_start += dt;
            self.step_end += dt;
        }
        if dt.is_finite() {
            // Absolute deadlines move with the origins, so a clip due during the hold keeps its
            // remaining active delay instead of firing immediately on Resume.
            for (_, due) in &mut self.pending_media {
                *due += dt;
            }
            for (_, _, due) in &mut self.media_cues {
                *due += dt;
            }
        }
        if dt.is_finite() {
            self.show_start += dt;
            self.last_move += dt;
            self.state.shift_trigger_clock(dt);
            if let Some(tr) = self.trans.as_mut() {
                tr.start += dt;
                if let Some(clock) = tr.clock.as_mut() {
                    *clock += dt;
                }
            }
        }
    }

    pub(crate) fn end_recording(&mut self) {
        self.capturing = false;
        self.record_paused_at = None;
        self.pause_slide = None;
    }

    /// Drain the departing slide's microphone buffer before a hidden timed advance and move the
    /// narration owner to the landing slide, matching visible navigation.
    pub(crate) fn flush_hidden_narration(&mut self, mic: &mut MicSlot) {
        if self.record && self.capturing && self.mic_ok {
            take_narration(mic.as_deref_mut(), self, self.narration_slide);
        }
    }

    pub(crate) fn reset_narration_slide(&mut self) {
        self.narration_slide = self.state.slide;
    }

    /// A deleted slide's pending capture is finalized before its ownership moves on: the
    /// microphone buffer is drained into that slide's narration — with the startup silence it
    /// is still owed — and the slide's elapsed time is stored. The capture that follows the
    /// deletion belongs to the slide on screen.
    pub(crate) fn finalize_deleted_capture(&mut self, old_ids: &[SlideId], new_ids: &[SlideId], mic: &mut MicSlot, now: f64) {
        let deleted = |i: usize| old_ids.get(i).is_some_and(|id| !new_ids.contains(id));
        // A paused take already stored its timing segment, but deleting the slide it was paused
        // on still closes that slide's ink visit: a later visit (for example after Undo) keeps
        // its offset. Paused strokes stay excluded (they are not `in_take`).
        if !self.keeps_recording() {
            if let Some(paused_at) = self.record_paused_at
                && !self.recording_preview
                && self.record
                && deleted(self.timing_slide)
            {
                let elapsed = (paused_at - self.slide_start).max(0.0);
                self.close_ink_visit(self.timing_slide, elapsed);
            }
            return;
        }
        if deleted(self.narration_slide) {
            let slide = self.narration_slide;
            // What the microphone holds now was captured for the deleted slide: drain it there.
            if self.record && self.mic_ok {
                take_narration(mic.as_deref_mut(), self, slide);
            }
            // Silence that arrived before the first samples is the deleted slide's padding.
            if let Some((pending, secs)) = self.mic_first_samples.take()
                && pending == slide
            {
                self.pad_narration(pending, secs);
            }
        }
        if deleted(self.timing_slide) {
            // The departing slide's ink belongs to it: stash it under its own identity before the
            // visit closes, then add the visit to the offset later visits to the same slide use
            // (an Undo restores the slide with its identity intact).
            self.stash_ink_size(self.document_size, true, now);
            let elapsed = match self.record_paused_at {
                Some(paused_at) => (paused_at - self.slide_start).max(0.0),
                None => (now - self.slide_start).max(0.0),
            };
            self.close_ink_visit(self.timing_slide, elapsed);
            // The deleted slide's elapsed time is stored against it before the owner moves.
            self.record_timing_segment(now);
        }
    }

    /// Add a completed slide visit to the ink offset later visits to that identity use.
    fn close_ink_visit(&mut self, slide: usize, elapsed: f64) {
        if elapsed <= 0.0 {
            return;
        }
        if let Some((_, total)) = self.ink_visits.iter_mut().find(|(s, _)| *s == slide) {
            *total += elapsed;
        } else {
            self.ink_visits.push((slide, elapsed));
        }
    }

    /// Remap captured take content and live show indices after slide mutations, keying captured
    /// entries by their identity snapshot and live indices by the displayed deck order.
    pub(crate) fn remap_slide_order(&mut self, old_ids: &[SlideId], new_ids: &[SlideId], doc: &Presentation, now: f64) {
        if old_ids == new_ids {
            return;
        }
        let dmap: Vec<Option<usize>> = old_ids.iter().map(|id| new_ids.iter().position(|new| new == id)).collect();
        let dm = |i: usize| dmap.get(i).copied().flatten().unwrap_or_else(|| i.min(new_ids.len().saturating_sub(1)));
        let snapshot = self.take_slide_ids.clone();
        let mut slots = new_ids.to_vec();
        let mut cmap = Vec::with_capacity(snapshot.len());
        for id in &snapshot {
            if let Some(pos) = slots.iter().position(|x| x == id) {
                cmap.push(pos);
            } else {
                slots.push(*id);
                cmap.push(slots.len() - 1);
            }
        }
        let cm = |i: usize| cmap.get(i).copied().unwrap_or_else(|| dm(i));
        for (slide, _) in &mut self.timings {
            *slide = cm(*slide);
        }
        for (slide, _) in &mut self.ink_visits {
            *slide = cm(*slide);
        }
        for (slide, ..) in &mut self.recorded {
            *slide = cm(*slide);
        }
        for (slide, ..) in &mut self.narration {
            *slide = cm(*slide);
        }
        for (slide, _) in &mut self.laser_saved {
            *slide = cm(*slide);
        }
        for stroke in &mut self.ink_strokes {
            stroke.slide = cm(stroke.slide);
        }
        // Display ink follows the same identity-preserving mapping as the recorded buffer: a
        // deleted slide's ink stays with its own slot (hidden until an Undo restores it) instead
        // of being handed to whichever slide shifts into its index.
        for stroke in &mut self.ink_display {
            stroke.slide = cm(stroke.slide);
        }
        // The slide on screen follows its identity: a deleted slide hands the show to the
        // surviving one, whose own animation state applies, not the deleted slide's.
        let old_slide = old_ids.get(self.state.slide).copied();
        let slide = dm(self.state.slide);
        self.state.slide = slide;
        self.state.remap_runs(&dmap);
        if old_slide != new_ids.get(slide).copied() {
            // The slide that was shown is gone: its animation state does not apply to the
            // survivor, which is entered as a fresh slide. Its step clock and media cues start
            // at the replacement boundary, not at the deleted slide's step clock, so an
            // automatic entrance plays instead of being overdue at once.
            self.state.enter_replacement(doc, slide);
            self.timeline = None;
            self.trans = None;
            self.step_start = now;
            self.step_end = now;
            self.media_clock = None;
            self.media_cues.clear();
            self.pending_media.clear();
            if self.ended {
                // The end screen is still up: the survivor is the slide the show returns to on
                // Back, but its automatic entrance and Play media must not start behind it.
                self.state.end();
            } else {
                self.after_enter(doc, now);
            }
        }
        self.media_slide = self.media_slide.and_then(|i| dmap.get(i).copied().flatten());
        self.last_viewed = self.last_viewed.and_then(|i| dmap.get(i).copied().flatten());
        self.links = self.links.take().map(|(slide, a, b)| (dm(slide), a, b));
        // The capture owners follow the displayed deck: a deleted slide's pending capture was
        // finalized before this remap, so the capture that follows the deletion belongs to the
        // slide on screen. The pending buffers themselves stay in the take's identity space, so
        // a deleted slide's silence is never handed to the survivor.
        self.narration_slide = dm(self.narration_slide);
        // Visit timing is keyed by slide identity, not index: a reordered slide keeps its visit
        // clock and its stored prefix, while a deletion that moves the visit to another slide
        // starts the survivor's visit (and its leading-silence clock) at the deletion moment.
        // A muted slide that is deleted keeps its muted seconds as silence in its own take
        // content: the silence belongs to the slide that was on screen, stays with it if an undo
        // restores it, and travels in the recovery payload if it does not. The microphone is
        // still off on the survivor, whose interval reopens at 0 s on its own visit clock so its
        // narration, timing, ink and laser keep one offset. A plain reorder keeps the current
        // remap.
        if let Some((muted_slide, start)) = self.narration_muted
            && old_ids.get(muted_slide).is_some_and(|id| !new_ids.contains(id))
        {
            if self.keeps_recording() {
                let elapsed = (now - self.slide_start).max(0.0);
                self.pad_narration(cm(muted_slide), (elapsed - start).max(0.0));
                self.narration_muted = Some((dm(muted_slide), 0.0));
            } else {
                self.narration_muted = None;
            }
        } else if let Some((slide, _)) = &mut self.narration_muted {
            *slide = cm(*slide);
        }
        let old_timing = old_ids.get(self.timing_slide).copied();
        let timing_slide = dm(self.timing_slide);
        self.timing_slide = timing_slide;
        if old_timing != new_ids.get(timing_slide).copied() {
            self.timing_base = 0.0;
            self.slide_start = self.record_paused_at.unwrap_or(now);
        }
        if let Some((slide, _)) = &mut self.mic_first_samples {
            *slide = cm(*slide);
        }
        if let Some(slide) = &mut self.pause_slide {
            *slide = dm(*slide);
        }
        self.take_slide_ids = slots;
        if self.detached_recovery.is_some() {
            // Cached recovery commands are paired with the old snapshot; rebuild from the
            // remapped retained take on the next retry instead of writing stale indices.
            self.invalidate_detached_recovery();
            self.take_saved = false;
        }
    }

    pub(crate) fn end_take_timing(&mut self, now: f64) {
        self.record_timing_segment(now);
    }

    /// Store the current slide visit's elapsed time as a disjoint segment. `slide_start` is the
    /// cumulative visit clock (ink timestamps depend on it) and `timing_base` is how much of it
    /// has already been stored, so Pause, Resume and Stop sum to the active recording time and
    /// separate visits to the same slide still aggregate.
    fn record_timing_segment(&mut self, now: f64) {
        let elapsed = now - self.slide_start;
        if !elapsed.is_finite() {
            return;
        }
        let elapsed = elapsed.max(0.0);
        if elapsed <= self.timing_base {
            return;
        }
        let secs = elapsed - self.timing_base;
        self.timing_base = elapsed;
        self.timings.push((self.timing_slide, secs));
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
    fn stash_ink(&mut self, doc: &Presentation, _slide: usize, keep: bool, now: f64) {
        self.stash_ink_size((doc.slide_size.width, doc.slide_size.height), keep, now);
    }

    fn stash_ink_size(&mut self, (w, h): (f64, f64), keep: bool, now: f64) {
        let at_ms = ((now - self.slide_start).max(0.0) * 1000.0) as u32;
        let strokes = std::mem::take(&mut self.ink_strokes);
        if !keep || !(w > 0.0 && h > 0.0) {
            return;
        }
        for stroke in strokes {
            if !stroke.in_take {
                continue;
            }
            let slide = stroke.slide;
            let mut pts = Vec::new();
            for q in &stroke.points {
                let (x, y) = (q.x as f64 * w, q.y as f64 * h);
                if x.is_finite() && y.is_finite() {
                    pts.push((x, y));
                }
            }
            if pts.len() > 4096 {
                // Keep the complete gesture within the saved sample limit: uniformly resample
                // rather than dropping the tail.
                let last = pts.len() - 1;
                let step = last as f64 / 4095.0;
                pts = (0..4096)
                    .map(|i| {
                        let at = (i as f64 * step).round() as usize;
                        pts[at.min(last)]
                    })
                    .collect();
            }
            if pts.len() >= 2 {
                let offset_ms = self.ink_visits.iter().filter(|(i, _)| *i == slide).map(|(_, secs)| *secs).sum::<f64>().max(0.0);
                let offset_ms = (offset_ms * 1000.0).round().min(f64::from(u32::MAX)) as u32;
                let saved_at = stroke.at_ms.unwrap_or(at_ms).saturating_add(offset_ms);
                self.recorded.push((slide, pts, stroke.mode, stroke.color, stroke.width, saved_at));
            }
        }
    }

    fn stash_laser(&mut self, slide: usize, keep: bool) {
        let pts = std::mem::take(&mut self.laser_live);
        if keep && !pts.is_empty() {
            self.laser_saved.push((slide, pts));
        }
    }

    #[allow(dead_code)]
    fn note_laser(&mut self, x: f64, y: f64, t_ms: u32) {
        if !x.is_finite() || !y.is_finite() || self.laser_live.len() >= 4096 {
            return;
        }
        if let Some((px, py, pt)) = self.laser_live.last() {
            let moved = (x - px).hypot(y - py) >= 1.5;
            if t_ms.saturating_sub(*pt) < 40 && !moved {
                return;
            }
        }
        self.laser_live.push((x, y, t_ms));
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

    fn apply(&mut self, a: ShowAction, doc: &Presentation, now: f64) -> bool {
        let now = self.clock(now);
        match a {
            ShowAction::PlayStep(k) => {
                self.step_start = now;
                self.media_clock = Some((k, f64::NEG_INFINITY));
            }
            ShowAction::FinishStep(n) => {
                // A step cut short by a click still sets off the media it holds, in its scheduled
                // order and immediately: a cue due at 5 s must not wait for the clock to reach it.
                let before = self.media_cues.len();
                self.cue_media(doc, n, f64::INFINITY);
                for cue in &mut self.media_cues[before..] {
                    cue.2 = now;
                }
                self.step_end = now;
            }
            ShowAction::StepBack(_) => {
                self.media_clock = None;
                self.step_end = now;
            }
            ShowAction::Slide(i) => {
                self.invalidate_detached_recovery();
                self.ended = false;
                let departing = self.timing_slide;
                // The next canvas pass has the current room and restores fit before painting.
                self.zoomed = false;
                self.zoom_arm = false;
                if self.keeps_recording() {
                    // A live take records the departed slide's duration too, not only rehearsals.
                    // Track the departing identity explicitly: two queued changes in one frame
                    // share the rendering timeline cache.
                    self.record_timing_segment(now);
                    self.finalize_mute_for_slide_change(now, self.timing_slide, i);
                }
                // Even a paused navigation moves the departing identity, so Resume records the
                // landing slide rather than the earlier one.
                self.timing_slide = i;
                self.timing_base = 0.0;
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
                self.trans = if kind != "none" && dur > 0.0 && !doc.show.without_animation {
                    Some(Transition {
                        from,
                        start: now,
                        clock: None,
                        primed: false,
                        kind,
                        option,
                        dur,
                        reverse,
                        old_ink_until_ms: self.recording_preview.then(|| ((now - self.slide_start).max(0.0) * 1000.0) as u32),
                    })
                } else {
                    None
                };
                // The old slide's structured ink belongs to the old slide: stash it before the
                // index changes, or it would be painted and saved on the new slide.
                if self.keeps_recording() {
                    self.stash_ink(doc, self.state.slide, true, now);
                }
                // Close the departing visit after stashing its ink: a later visit to the same
                // slide offsets its strokes by this visit's active duration.
                if !self.recording_preview && (self.rehearse || (self.record && (self.capturing || self.record_paused_at.is_some()))) {
                    let elapsed = match self.record_paused_at {
                        Some(paused_at) => (paused_at - self.slide_start).max(0.0),
                        None => (now - self.slide_start).max(0.0),
                    };
                    if elapsed > 0.0 {
                        if let Some((_, total)) = self.ink_visits.iter_mut().find(|(slide, _)| *slide == departing) {
                            *total += elapsed;
                        } else {
                            self.ink_visits.push((departing, elapsed));
                        }
                    }
                }
                self.slide_start = now;
                self.step_start = now;
                self.step_end = now;
                self.media_clock = None;
                self.strokes.clear();
                if self.preview_only {
                    return false;
                }
                self.after_enter(doc, now);
            }
            ShowAction::End => {
                self.ended = true;
                // The end screen is not a slide: media deferred while paused must not start behind it.
                self.held_media = false;
                self.held_transition_sound = None;
                self.deferred_media.clear();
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
        if let Some(k) = started {
            // The slide's transition plays first; its animations start when it has finished, as
            // in PowerPoint (#2089).
            self.step_start = self.trans.as_ref().map_or(now, |t| now.max(t.start + t.dur));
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
        // Absolute step time: a delayed hidden pass can dispatch overdue starts and cues in the
        // order they were due, not in the order this pass happened to observe them.
        let effects: Vec<(ShapeId, String, f64)> = cues
            .iter()
            .filter_map(|e| {
                doc.slides.get(slide).and_then(|s| s.animations.get(e.anim)).map(|a| (e.shape, a.effect.clone(), self.step_start + e.start))
            })
            .collect();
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

/// The show's animation state for a layer the UI paints itself (a live Cameo's camera) rather
/// than the renderer, so both treat the shape the same way.
pub(crate) fn live_state<'a>(
    tl: &'a Timeline,
    step: usize,
    t: f64,
    plays: &'a [TriggerPlay],
    stamps: &'a [StepStamp],
) -> impl Fn(ShapeId) -> ShapeState + 'a {
    move |id| state_for(tl, id, step, t, plays, stamps)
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
    /// The next recorded-ink timestamp on the current slide that a recording preview has not
    /// revealed yet, as a show wake time. `None` outside a recording preview or when every
    /// stroke is already due.
    pub(crate) fn next_ink_wake(&self, doc: &Presentation, now: f64) -> Option<f64> {
        if !self.recording_preview {
            return None;
        }
        let slide = doc.slides.get(self.state.slide)?;
        let until = ((now - self.slide_start).max(0.0) * 1000.0) as u32;
        let mut next: Option<u32> = None;
        deckcraft_model::walk(&slide.shapes, &mut |shape, _| {
            if let deckcraft_model::ShapeKind::Ink { strokes } = &shape.kind {
                for stroke in strokes {
                    if let Some(at) = stroke.at_ms
                        && at > until
                        && next.is_none_or(|n| at < n)
                    {
                        next = Some(at);
                    }
                }
            }
        });
        next.map(|ms| self.slide_start + f64::from(ms) / 1000.0)
    }

    /// The next show wake deadline.
    pub(crate) fn next_wake(&self, doc: &Presentation, now: f64) -> Option<f64> {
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
            consider((now + 1.0 / 60.0).min(trans.start + trans.dur.max(0.01)));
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
            let idle_from = self.step_end.max(self.slide_start);
            if !self.clock_navigation_held() {
                if self.autoplay && self.state.step < timeline.steps() {
                    consider(idle_from + AUTOPLAY_DELAY);
                }
                if !self.rehearse
                    && !self.ended
                    && let Some(after) = self.state.advance_after(doc)
                {
                    consider(idle_from + after);
                }
            }
            if self.preview_only && self.state.step >= timeline.steps() {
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
        if let Some(ink) = self.next_ink_wake(doc, now) {
            consider(ink);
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
        wake
    }

    fn clock_navigation_held(&self) -> bool {
        self.grid || self.presenter_grid || self.zoomed || self.zoom_arm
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

    /// Whether the show clock is held by the control channel.
    pub(crate) fn is_held(&self) -> bool {
        self.hold.is_some() && self.started
    }

    /// A time anchor for closing the show outside a paint pass.
    pub(crate) fn close_time(&self) -> f64 {
        if self.last_now > self.slide_start { self.last_now } else { self.slide_start }
    }

    /// Close time for a command that runs before the next visible paint (for example the generic
    /// `show.end` in the input pass): a hidden show advances from its last visible anchor to
    /// `instant`, and the saved take includes the hidden interval up to the close.
    pub(crate) fn close_time_at(&self, instant: web_time::Instant) -> f64 {
        let hidden = self.hidden_anchor.map(|(base, at)| base + instant.saturating_duration_since(at).as_secs_f64());
        let now = hidden.map_or(self.last_now, |hidden| hidden.max(self.last_now));
        let now = if now > self.slide_start { now } else { self.slide_start };
        // A held show's clocks do not run: the take ends at the held time, not at wall time.
        self.clock(now)
    }

    /// The time the show's clocks read for a frame at `now`: the held time, once the show has started.
    pub(crate) fn clock(&self, now: f64) -> f64 {
        match self.hold {
            Some(t) if self.started => self.show_start + t,
            // Pausing capture holds the show's time-driven progression at the boundary, so an
            // animation or automatic advance cannot finish while the recorder says Paused.
            _ => self.record_paused_at.unwrap_or(now),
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

fn narration_room(rate: u32, kept: usize) -> usize {
    (rate as usize).saturating_mul(600).saturating_sub(kept).min(narration_sample_cap().saturating_sub(kept))
}

struct NarrationWav {
    wav: Vec<u8>,
    cut: bool,
}

/// Linear resampling for a take whose microphone rate changed between segments.
fn resample_linear(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if samples.is_empty() || from == to || from == 0 {
        return samples.to_vec();
    }
    let n = ((samples.len() as u64 * u64::from(to)) / u64::from(from)) as usize;
    let n = n.min(narration_sample_cap());
    (0..n)
        .map(|i| {
            let src = i as f64 * f64::from(from) / f64::from(to);
            let i0 = src.floor() as usize;
            let frac = (src - i0 as f64) as f32;
            let a = samples.get(i0).copied().unwrap_or(0.0);
            let b = samples.get(i0 + 1).copied().unwrap_or(a);
            a + (b - a) * frac
        })
        .collect()
}

fn narration_wav(rate: u32, samples: &[f32]) -> Option<NarrationWav> {
    if !(8_000..=192_000).contains(&rate) {
        return None;
    }
    let min_n = (rate as u64).saturating_mul(200) / 1000 + (rate as u64) / 100;
    let max = MAX_NARRATION_BYTES.saturating_sub(44) / 2;
    let cut = samples.len() > max;
    let samples = &samples[..samples.len().min(max)];
    let mut sum = 0.0f64;
    let mut n = 0u64;
    let mut speech = 0u64;
    for s in samples {
        if s.is_finite() {
            let v = *s as f64;
            sum += v * v;
            n += 1;
            // Synthetic mute padding is exactly zero; counting it in the denominator would let a
            // long muted interval hide real speech from the presence check.
            if *s != 0.0 {
                speech += 1;
            }
        }
    }
    if n < min_n.max(1) {
        return None;
    }
    let rms = (sum / speech.max(1) as f64).sqrt();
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

/// Queue the clip a slide starts with on a hidden logic pass.
#[allow(dead_code)]
pub(crate) fn queue_entry_media(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    media::show_media(app, show, doc_uid, doc, now);
}

/// The same navigation hook for a section that holds the microphone rather than the app.
/// Advance delayed media without a paint pass (a hidden window still plays its show).
pub(crate) fn run_pending_media_hidden(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    media::run_ordered_media(app, show, doc_uid, doc, now);
}

pub(crate) fn before_slide_change_with(mic: &mut MicSlot, show: &mut Show, action: &ShowAction) {
    if show.keeps_recording() && matches!(action, ShowAction::Slide(_)) {
        take_narration(mic.as_deref_mut(), show, show.narration_slide);
    }
}

#[allow(dead_code)]
pub(crate) fn before_slide_change(app: &mut SlideApp, show: &mut Show, action: &ShowAction) {
    before_slide_change_with(&mut app.services.mic, show, action);
}

/// Hand the microphone's buffer to the show's current slide.
pub(crate) fn take_narration(mic: Option<&mut (dyn MicIn + 'static)>, show: &mut Show, slide: usize) {
    if !show.mic_ok {
        return;
    }
    let Some(mic) = mic else { return };
    if mic.dropped() {
        show.narration_cut = true;
    }
    let (rate, samples) = mic.take();
    if samples.is_empty() || !(8_000..=192_000).contains(&rate) {
        return;
    }
    show.invalidate_detached_recovery();
    // The device may open long after `start()` returned; preserve the active time before the
    // first captured samples as leading silence so speech stays aligned with the take clock.
    let leading = match show.mic_first_samples.take() {
        Some((pending_slide, secs)) if pending_slide == slide => ((secs.max(0.0) * f64::from(rate)) as usize).min(narration_sample_cap()),
        _ => 0,
    };
    show.mic_silence_done = true;
    let samples: Vec<f32> = if leading > 0 {
        let mut head = vec![0.0; leading];
        head.extend(samples);
        head
    } else {
        samples
    };
    let dur_cap = (600.0 * f64::from(rate)) as usize;
    match show.narration.iter_mut().find(|(i, _, _)| *i == slide) {
        Some((_, take_rate, kept)) if *take_rate == rate => {
            let room = narration_room(rate, kept.len()).min(dur_cap.saturating_sub(kept.len()));
            if samples.len() > room {
                show.narration_cut = true;
            }
            kept.extend(samples.into_iter().take(room));
        }
        Some(entry) => {
            // A take that started muted created its padding before the device's rate was known.
            // Preserve the muted duration by converting that synthetic silence to this rate.
            let synthetic = entry.2.iter().all(|v| *v == 0.0);
            let mut head = Vec::new();
            if entry.1 != rate {
                let secs = entry.2.len() as f64 / f64::from(entry.1.max(1));
                if synthetic {
                    let want = ((secs * f64::from(rate)) as usize).min(narration_sample_cap());
                    head.resize(want, 0.0);
                } else {
                    // Retained speech must play at the same speed under the incoming rate.
                    head = resample_linear(&entry.2, entry.1, rate);
                }
            } else {
                head = std::mem::take(&mut entry.2);
            }
            let room = narration_room(rate, head.len()).min(dur_cap.saturating_sub(head.len()));
            if samples.len() > room {
                show.narration_cut = true;
            }
            head.extend(samples.into_iter().take(room));
            *entry = (slide, rate, head);
        }
        None => {
            let cap = narration_sample_cap().min(dur_cap);
            if samples.len() > cap {
                show.narration_cut = true;
            }
            show.narration.push((slide, rate, samples.into_iter().take(cap).collect()));
        }
    }
}

/// Current indices for the captured slides, by identity. `None` when the slide no longer exists.
pub(crate) fn resolve_take_slides(ids: &[SlideId], doc: &Presentation) -> Vec<Option<usize>> {
    ids.iter().map(|id| doc.slides.iter().position(|s| s.id == *id)).collect()
}

/// Takes whose recovery file could not be written: retained in memory for this process, so the
/// show teardown never leaves the presenter with neither a file nor an in-memory copy.
static PENDING_TAKES: std::sync::Mutex<Vec<Vec<serde_json::Value>>> = std::sync::Mutex::new(Vec::new());
/// Monotonic suffix so a refused take never reuses an earlier recovery filename.
static RECOVERY_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Preserve a take the deck refused, so the only copy of the recording is not lost with the Show.
fn stage_take_recovery(
    dir: &std::path::Path,
    doc_uid: u64,
    slide_ids: &[SlideId],
    commands: &[serde_json::Value],
) -> std::io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let seq = RECOVERY_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let body = serde_json::to_vec_pretty(&json!({
        "docUid": doc_uid,
        "slideIds": slide_ids.iter().map(|id| id.0).collect::<Vec<_>>(),
        "commands": commands,
    }))
    .unwrap_or_default();
    let path = dir.join(format!("take-recovery-{doc_uid}-{}-{seq}.json", std::process::id()));
    let part = dir.join(format!("take-recovery-{doc_uid}-{}-{seq}.part", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(&part)?;
    use std::io::Write as _;
    if let Err(e) = file.write_all(&body).and_then(|()| file.flush()).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    drop(file);
    if let Err(e) = std::fs::rename(&part, &path) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    #[cfg(unix)]
    {
        // The rename is durable only after the parent directory entry is synced. If that fails,
        // remove the just-published file so a failed location does not leave an unreported copy.
        if let Err(e) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
    }
    Ok(path)
}

/// Stage a take that cannot be written into the active deck (the show's document is gone), so
/// its timings, ink, narration and laser remain recoverable instead of being dropped with `Show`.
pub(crate) fn flush_record_notes(app: &mut SlideApp, show: &mut Show, slide: usize) {
    record::flush_notes(app, &mut show.record_view, slide);
}

/// Where a take that cannot be written into the deck may be kept: the session's recovery folder,
/// where the app finds recovery files, or the system's temporary directory when the app has none.
/// A file outside the app's recovery folder cannot be listed again, so the folder is the one
/// durable place a take is kept.
fn recovery_roots(app: &SlideApp) -> Vec<std::path::PathBuf> {
    match app.session.recovery_dir.clone() {
        Some(dir) => vec![dir],
        // `std::env::temp_dir` panics on the web build: there is no durable place for the take
        // there, and the in-memory copy keeps it.
        #[cfg(target_arch = "wasm32")]
        None => Vec::new(),
        #[cfg(not(target_arch = "wasm32"))]
        None => vec![std::env::temp_dir()],
    }
}

/// Write the take into a copy of its deck as its own recovery presentation, so the next start (or
/// File › Recover Unsaved Presentations) restores it with the take applied by slide identity.
/// Returns the written document path; `None` when the deck is not open or the batch cannot apply.
fn stage_take_presentation(app: &mut SlideApp, show: &mut Show, commands: &[serde_json::Value], dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let (doc, path, title) = {
        let st = app.session.documents().iter().find(|d| d.uid == show.doc_uid)?;
        (st.doc.clone(), st.path.clone(), st.title())
    };
    let remap = resolve_take_slides(&show.take_slide_ids, &doc);
    let mut mapped: Vec<serde_json::Value> = Vec::with_capacity(commands.len() + 4);
    let mut touched: Vec<usize> = Vec::new();
    for command in commands {
        let mut command = command.clone();
        if let Some(orig) =
            command.get("params").and_then(|p| p.get("index")).and_then(serde_json::Value::as_u64).and_then(|i| usize::try_from(i).ok())
        {
            let index = remap.get(orig).copied().flatten()?;
            if let Some(params) = command.get_mut("params").and_then(serde_json::Value::as_object_mut) {
                params.insert("index".into(), json!(index));
            }
            if !touched.contains(&index) {
                touched.push(index);
            }
        }
        mapped.push(command);
    }
    // A take replaces the recording on the slides it touched, as `save_take` clears them first.
    if show.record {
        let mut all = Vec::with_capacity(touched.len() + mapped.len());
        for index in touched {
            all.push(json!({"id": "show.clearRecording", "params": {"scope": "current", "index": index, "cameo": false}}));
        }
        all.extend(mapped);
        mapped = all;
    }
    let mut scratch = deckcraft_engine::Session::new();
    scratch.add_document(deckcraft_engine::DocState::new((*doc).clone(), None, "take".into()));
    let result = scratch.execute("edit.batch", &json!({"commands": mapped})).ok()?;
    if result.get("failed").and_then(serde_json::Value::as_array).is_some_and(|failed| !failed.is_empty()) {
        return None;
    }
    let taken = scratch.doc().ok()?.doc.clone();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&taken, "deckcraft").ok()?;
    let uid = deckcraft_engine::next_document_uid();
    deckcraft_engine::recovery::stage_presentation(dir, uid, &bytes, path.as_deref(), &format!("{title} (Recorded Take)")).ok()
}

pub(crate) fn stage_detached_take(app: &mut SlideApp, show: &mut Show, now: f64) -> String {
    if let Some((commands, kept)) = show.detached_recovery.take() {
        if !kept.contains("no recovery file was written") {
            show.detached_recovery = Some((commands, kept.clone()));
            return kept;
        }
        // Retry only the durable write of the already-built payload; never rebuild or append a
        // second in-memory copy.
        for dir in recovery_roots(app) {
            if let Some(path) = stage_take_presentation(app, show, &commands, &dir) {
                let msg = format!("; the take was kept at {}", path.display());
                clear_pending_slot(&mut show.detached_pending);
                return msg;
            }
            if let Ok(path) = stage_take_recovery(&dir, show.doc_uid, &show.take_slide_ids, &commands) {
                let msg = format!("; the take was kept at {}", path.display());
                clear_pending_slot(&mut show.detached_pending);
                return msg;
            }
        }
        show.detached_recovery = Some((commands, kept.clone()));
        return kept;
    }
    if show.take_saved || !(show.rehearse || (show.record && show.record_view.captured)) {
        return String::new();
    }
    show.take_saved = true;
    if show.mic_tried
        && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
    {
        show.mic_error = Some(e);
    }
    // Finalize ink and laser still live on the presenter layers with the original dimensions.
    let size = show.document_size;
    show.stash_ink_size(size, true, now);
    show.stash_laser(show.timing_slide, true);
    if show.record {
        if show.mic_tried {
            app.stop_mic();
        }
        take_narration(app.services.mic.as_deref_mut(), show, show.narration_slide);
    }
    let mut commands: Vec<serde_json::Value> = Vec::new();
    if show.rehearse || (show.record && show.capturing) {
        // Keep the finalized timing on Show too: a normal later finish must not save an
        // incomplete take after a failed close retry restored Show.
        show.record_timing_segment(now);
    }
    let mut totals: Vec<(usize, f64)> = Vec::new();
    for (orig, secs) in show.timings.clone() {
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        if let Some((_, total)) = totals.iter_mut().find(|(i, _)| *i == orig) {
            *total += secs;
        } else {
            totals.push((orig, secs));
        }
    }
    for (orig, secs) in totals {
        let ms = (secs * 1000.0).round() as u64;
        commands.push(json!({"id": "transition.timing", "params": {"index": orig, "after": ms}}));
    }
    if show.record {
        for (orig, pts, mode, color, width, at_ms) in &show.recorded {
            let points: Vec<_> = pts.iter().map(|(x, y)| json!([x, y, 0.5])).collect();
            commands.push(json!({"id": "ink.stroke", "params": {
                "index": orig, "points": points, "width": width,
                "color": [color.r, color.g, color.b], "highlighter": *mode == InkMode::Highlighter, "at": at_ms,
            }}));
        }
        for (orig, rate, samples) in &show.narration {
            let Some(wav) = narration_wav(*rate, samples) else { continue };
            commands.push(json!({"id": "show.narration", "params": {
                "index": orig, "name": "narration.wav", "data": deckcraft_engine::cmd::base64_encode(&wav.wav)
            }}));
        }
        let lc = show.laser_color;
        for (orig, pts) in &show.laser_saved {
            let points: Vec<_> = pts.iter().map(|(x, y, t)| json!([x, y, t])).collect();
            commands.push(json!({"id": "show.laser", "params": {"index": orig, "points": points, "color": [lc.r, lc.g, lc.b]}}));
        }
    }
    if commands.is_empty() {
        return String::new();
    }
    for dir in recovery_roots(app) {
        if let Some(path) = stage_take_presentation(app, show, &commands, &dir) {
            clear_pending_slot(&mut show.detached_pending);
            return format!("; the take was kept at {}", path.display());
        }
        if let Ok(path) = stage_take_recovery(&dir, show.doc_uid, &show.take_slide_ids, &commands) {
            clear_pending_slot(&mut show.detached_pending);
            return format!("; the take was kept at {}", path.display());
        }
    }
    let mut pending = PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(slot) = show.detached_pending.filter(|i| *i < pending.len()) {
        pending[slot] = commands.clone();
    } else {
        pending.push(commands.clone());
        show.detached_pending = Some(pending.len() - 1);
    }
    // No durable place for the take (the web build has none): the memory-only copy is all there
    // is, and the callers keep the show open because of this marker.
    let kept = format!("; no recovery file was written: the take is held only in memory ({} pending)", pending.len());
    drop(pending);
    show.detached_recovery = Some((commands, kept.clone()));
    kept
}

fn clear_pending_slot(slot: &mut Option<usize>) {
    if let Some(idx) = slot.take() {
        let mut pending = PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = pending.get_mut(idx) {
            entry.clear();
        }
    }
}

/// Observe the first captured microphone samples and record the uncovered startup interval.
pub(crate) fn observe_mic_start(show: &mut Show, mic: Option<&(dyn MicIn + 'static)>, now: f64) {
    if !show.mic_ok || show.mic_first_samples.is_some() || show.mic_silence_done {
        return;
    }
    let Some(pending) = mic.filter(|m| m.captured() > 0) else { return };
    let elapsed = (now - show.slide_start).max(0.0);
    // The narration owner lags `state.slide` across a navigation: startup silence belongs to the
    // departing slide whose buffer `take_narration` will drain, not to the destination.
    let slide = show.narration_slide;
    let retained = show.narration.iter().find(|(i, _, _)| *i == slide);
    let retained_secs = retained.map_or(0.0, |(_, rate, samples)| samples.len() as f64 / f64::from((*rate).max(1)));
    let pending_rate = pending.sample_rate().max(1);
    let pending_secs = pending.captured() as f64 / f64::from(pending_rate);
    show.mic_first_samples = Some((slide, (elapsed - retained_secs - pending_secs).max(0.0)));
}

/// The notice a refused show close carries: the take could not be stored, so the close is held
/// until recovery storage is available.
pub(crate) const HELD_CLOSE: &str = "Could not save the take to disk; close is held until recovery storage is available.";

/// Hold Show-owned media with a failed close: the take's clock stops, so the Show's media stops
/// with it. A Record view that can resume the take keeps the paused voices and their playback
/// generations, so Resume continues exactly those; without one the media is stopped.
pub(crate) fn hold_recording_media(app: &mut SlideApp, show: &mut Show, now: f64) {
    let resumable = show.record && matches!(show.record_view.status, record::RecordStatus::Recording | record::RecordStatus::Paused);
    if resumable {
        let held = app.media.pause_show_playing();
        show.record_view.paused_media.extend(held);
        show.held_media = true;
    } else {
        app.media.stop_owned(crate::media::Owner::Show);
    }
    show.hold_after_failed_close(now);
}

/// Complete an open show through the normal close path: save its captured take into its deck (or
/// stage it as a recovery file), close the presenter view and stop show-owned media. Returns
/// `false` and puts the show back on the app when recovery storage is unavailable, so the take is
/// not lost.
pub(crate) fn complete_show(app: &mut SlideApp, mut show: Show, now: f64) -> bool {
    // Closing the Record view (Edit, Escape) saves the captured take before the Show drops,
    // but only into the deck the show started in: a control-channel `file.new` can make a
    // different deck active without ending the show.
    let same_doc = app.session.active().is_some_and(|d| d.uid == show.doc_uid);
    let mut recorded = same_doc;
    if same_doc {
        if let Some(doc) = app.session.active().map(|d| d.doc.clone()) {
            recorded = save_take(app, &mut show, &doc, now);
            if !recorded && show.save_memory_only {
                // Memory-only recovery: keep the paused Show alive so storage can be retried
                // instead of dropping the take with the view. Durable recovery files still
                // allow close even when the command batch was refused.
                show.take_saved = false;
                show.capturing = false;
                app.stop_mic();
                hold_recording_media(app, &mut show, now);
                let msg = HELD_CLOSE.to_string();
                show.set_record_notice(&msg);
                app.show = Some(show);
                app.set_status(msg);
                return false;
            }
            if show.rehearse && recorded {
                app.set_status("Slide timings recorded.");
            }
        }
    } else {
        // Keep the take recoverable even though its deck is no longer active; never leave the
        // app-owned microphone capturing after the show closes.
        let kept = stage_detached_take(app, &mut show, now);
        if kept.contains("no recovery file was written") {
            show.take_saved = false;
            show.capturing = false;
            app.stop_mic();
            hold_recording_media(app, &mut show, now);
            let msg = HELD_CLOSE.to_string();
            show.set_record_notice(&msg);
            app.show = Some(show);
            app.set_status(msg);
            return false;
        }
        app.stop_mic();
        app.set_status(format!("The recording was not saved into the active deck: its presentation is no longer active{kept}"));
    }
    if let Some(host) = app.services.presenter.as_mut() {
        host.close();
    }
    app.media.stop_owned(crate::media::Owner::Show);
    if same_doc && recorded {
        let last = show.state.slide;
        let _ = app.run("slide.go", json!({"index": last}));
    }
    true
}

/// Run the take's commands as one undo step. Returns the commands that failed.
fn run_take_batch(app: &mut SlideApp, show: &mut Show, commands: &[serde_json::Value]) -> Vec<String> {
    // The batch clears the existing recording before the replacement commands, and a later
    // failure keeps that cleanup applied. The batch is therefore validated on a copy of the
    // deck first: only a batch that succeeds there is applied to the real one, so a failed
    // replacement leaves the original recording intact. The live batch is atomic too, so a
    // failure that only appears on the real deck rolls every change back.
    if let Err(failed) = validate_take_batch(app, commands) {
        return failed;
    }
    let result = app.run("edit.batch", json!({"commands": commands, "atomic": true}));
    take_batch_result(show, result)
}

/// Handle the live batch result: the pending recovery slot is cleared only when every command
/// committed; a failed or partial batch keeps the take recoverable.
fn take_batch_result(show: &mut Show, result: Result<serde_json::Value, String>) -> Vec<String> {
    match result {
        Ok(v) => {
            let failed: Vec<String> = v
                .get("failed")
                .and_then(|f| f.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            if failed.is_empty() {
                clear_pending_slot(&mut show.detached_pending);
            }
            failed
        }
        Err(e) => vec![e],
    }
}

/// The failures a take batch causes on a copy of the deck: `Ok(())` when the whole batch succeeds
/// there, `Err(failures)` when the batch cannot run or any entry fails.
fn validate_take_batch(app: &SlideApp, commands: &[serde_json::Value]) -> Result<(), Vec<String>> {
    let Some(st) = app.session.active() else { return Err(vec!["no presentation is open".into()]) };
    let mut state = deckcraft_engine::DocState::new((*st.doc).clone(), None, "take".into());
    state.selection = st.selection.clone();
    let mut scratch = deckcraft_engine::Session::new();
    scratch.add_document(state);
    let result = scratch.execute("edit.batch", &json!({"commands": commands, "atomic": true})).map_err(|e| vec![e.to_string()])?;
    let failed: Vec<String> =
        result.get("failed").and_then(|f| f.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if failed.is_empty() { Ok(()) } else { Err(failed) }
}

/// Keep a take that could not be written: as a recovery file in the session or temp directory if
/// possible, otherwise in the in-memory pending list. Returns the clause appended to the status.
fn preserve_take(app: &mut SlideApp, show: &mut Show, commands: &[serde_json::Value], memory_note: impl FnOnce(usize) -> String) -> String {
    // The payload is preserved, but the app cannot restore it from the file: the show keeps the
    // take until it is saved into a deck or explicitly discarded.
    show.save_memory_only = true;
    for dir in recovery_roots(app) {
        if let Ok(path) = stage_take_recovery(&dir, show.doc_uid, &show.take_slide_ids, commands) {
            clear_pending_slot(&mut show.detached_pending);
            return format!("; the take was kept at {}", path.display());
        }
    }
    let mut pending = PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(slot) = show.detached_pending.filter(|i| *i < pending.len()) {
        pending[slot] = commands.to_vec();
    } else {
        pending.push(commands.to_vec());
        show.detached_pending = Some(pending.len() - 1);
    }
    show.save_memory_only = true;
    memory_note(pending.len())
}

/// Write the take's timings, narration, ink and laser into the deck as one undo step.
pub(crate) fn save_take(app: &mut SlideApp, show: &mut Show, doc: &Presentation, now: f64) -> bool {
    show.save_memory_only = false;
    if show.take_saved || !(show.rehearse || (show.record && show.record_view.captured)) {
        return true;
    }
    // Save only into the deck the show started in; an index-based command would otherwise
    // clear another deck's recordings when a control client switched documents mid-show.
    if show.doc_uid != 0 && app.session.active().is_none_or(|d| d.uid != show.doc_uid) {
        return false;
    }
    show.take_saved = true;
    let remap = resolve_take_slides(&show.take_slide_ids, doc);
    // An index whose slide disappeared cannot be written anywhere: preserve the whole take.
    let mapped = |i: usize| remap.get(i).copied().flatten();
    // `captured` only makes a stopped take save-eligible; active capture decides whether the
    // final timing and live buffers are still collected.
    let live = show.rehearse || (show.record && show.capturing);
    if show.mic_tried
        && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
    {
        show.mic_error = Some(e);
    }
    if show.record {
        if show.mic_tried {
            app.stop_mic();
        }
        take_narration(app.services.mic.as_deref_mut(), show, show.narration_slide);
    } else if show.mic_tried {
        app.stop_mic();
    }
    show.stash_ink(doc, show.state.slide, live, now);
    show.stash_laser(show.timing_slide, live);
    if live {
        show.record_timing_segment(now);
    }
    let mut commands: Vec<serde_json::Value> = Vec::new();
    if show.record {
        let mut touched: Vec<usize> = show.timings.iter().map(|(i, _)| *i).collect();
        touched.extend(show.recorded.iter().map(|(i, ..)| *i));
        touched.extend(show.narration.iter().map(|(i, ..)| *i));
        touched.extend(show.laser_saved.iter().map(|(i, _)| *i));
        touched.sort_unstable();
        touched.dedup();
        for i in touched {
            let target = mapped(i).unwrap_or(i);
            commands.push(json!({"id": "show.clearRecording", "params": {"scope": "current", "index": target, "cameo": false}, "takeSlide": show.take_slide_ids.get(i).map(|id| id.0)}));
        }
    }
    let mut totals: Vec<(usize, f64)> = Vec::new();
    for (orig, secs) in show.timings.clone() {
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        if let Some((_, total)) = totals.iter_mut().find(|(i, _)| *i == orig) {
            *total += secs;
        } else {
            totals.push((orig, secs));
        }
    }
    for (orig, secs) in totals {
        let i = mapped(orig).unwrap_or(orig);
        let ms = (secs * 1000.0).round() as u64;
        commands
            .push(json!({"id": "transition.timing", "params": {"index": i, "after": ms}, "takeSlide": show.take_slide_ids.get(orig).map(|id| id.0)}));
    }
    let mut cut = 0usize;
    let mut recorded_narration = 0usize;
    if show.record {
        for (orig, pts, mode, color, width, at_ms) in &show.recorded {
            let i = mapped(*orig).unwrap_or(*orig);
            let points: Vec<_> = pts.iter().map(|(x, y)| json!([x, y, 0.5])).collect();
            commands.push(json!({"id": "ink.stroke", "takeSlide": show.take_slide_ids.get(*orig).map(|id| id.0), "params": {
                "index": i,
                "points": points,
                "width": width,
                "color": [color.r, color.g, color.b],
                "highlighter": *mode == InkMode::Highlighter,
                "at": at_ms,
            }}));
        }
        for (orig, rate, samples) in &show.narration {
            let i = mapped(*orig).unwrap_or(*orig);
            let Some(wav) = narration_wav(*rate, samples) else { continue };
            cut += usize::from(wav.cut);
            recorded_narration = recorded_narration.saturating_add(1);
            commands.push(json!({"id": "show.narration", "takeSlide": show.take_slide_ids.get(*orig).map(|id| id.0), "params": {
                "index": i, "name": "narration.wav", "data": deckcraft_engine::cmd::base64_encode(&wav.wav)
            }}));
        }
        let lc = doc.show.laser_color;
        for (orig, pts) in &show.laser_saved {
            let i = mapped(*orig).unwrap_or(*orig);
            let points: Vec<_> = pts.iter().map(|(x, y, t)| json!([x, y, t])).collect();
            commands.push(json!({"id": "show.laser", "takeSlide": show.take_slide_ids.get(*orig).map(|id| id.0), "params": {"index": i, "points": points, "color": [lc.r, lc.g, lc.b]}}));
        }
        commands.push(json!({"id": "show.setup", "params": {"useTimings": true}}));
    }
    let mut failed: Vec<String> = Vec::new();
    let mut batch_refused = false;
    // The slides that were deleted cannot take their recording: the whole take waits for them.
    // The show keeps it (see `preserve_take`), so undoing the deletion writes the take in full.
    let referenced: Vec<usize> = show
        .timings
        .iter()
        .map(|(i, _)| *i)
        .chain(show.recorded.iter().map(|(i, ..)| *i))
        .chain(show.narration.iter().map(|(i, ..)| *i))
        .chain(show.laser_saved.iter().map(|(i, _)| *i))
        .collect();
    let unresolved = referenced.iter().any(|i| mapped(*i).is_none());
    if !commands.is_empty() {
        if commands.len() > 10_000 || unresolved {
            batch_refused = true;
            let kept = preserve_take(app, show, &commands, |n| {
                format!(
                    "; no recovery file was written: the take is held only in memory ({n} pending), cannot currently be retrieved, and is lost when the app exits"
                )
            });
            failed.push(format!("the take could not be written{kept}"));
        } else {
            // The batch's own failures join the ones already collected: a recording that could
            // not be written keeps the take open.
            failed.extend(run_take_batch(app, show, &commands));
        }
    }
    if !batch_refused && !failed.is_empty() {
        // The deck did not own the take (a command failed), so retain the payload as well.
        let kept = preserve_take(app, show, &commands, |n| format!("; the take is retained in memory ({n} pending), not retrievable"));
        if let Some(first) = failed.first_mut() {
            first.push_str(&format!("; the take was preserved after a failed batch{kept}"));
        } else {
            failed.push(format!("the take was preserved after a failed batch{kept}"));
        }
    }
    if show.record {
        let limit = if cut == 0 && !show.narration_cut {
            None
        } else {
            let slides = cut.max(usize::from(show.narration_cut));
            Some(format!(
                "the narration on {slides} slide{} was cut at the {:.0} MB limit",
                if slides == 1 { "" } else { "s" },
                MAX_NARRATION_BYTES as f64 / 1_000_000.0
            ))
        };
        let parts = if failed.is_empty() {
            None
        } else if batch_refused {
            Some(format!("the recording could not be saved ({})", failed[0]))
        } else {
            Some(format!("{} part{} of the take could not be saved ({})", failed.len(), if failed.len() == 1 { "" } else { "s" }, failed[0]))
        };
        let status = match (&parts, &show.mic_error, &limit) {
            (Some(p), _, _) => format!("Recording saved, but {p}"),
            (None, Some(e), Some(l)) => format!("Recording saved, but the microphone stopped: {e}, and {l}"),
            (None, Some(e), None) => format!("Recording saved, but the microphone stopped: {e}"),
            (None, None, Some(l)) => format!("Recording saved, but {l}"),
            (None, None, None) => saved_status(recorded_narration > 0, !show.recorded.is_empty(), !show.laser_saved.is_empty()).to_string(),
        };
        app.set_status(status);
    } else if failed.is_empty() {
        app.set_status("Slide timings recorded.");
    } else {
        app.set_status(format!("The timings could not be saved ({})", failed[0]));
    }
    failed.is_empty()
}

/// Whether a clip's autoplay applies with the show's narration policy.
pub(crate) fn play_on_enter(clip: &deckcraft_model::MediaClip, without_narration: bool) -> bool {
    clip.autoplay && !(clip.narration && without_narration)
}
