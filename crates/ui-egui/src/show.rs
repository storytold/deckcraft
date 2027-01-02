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

pub(crate) type MicSlot = Option<Box<dyn MicIn>>;

use crate::SlideApp;

pub(crate) mod media;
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
    /// Record Slide Show: keep timings, narration, ink and laser when the show ends.
    pub record: bool,
    /// The Record view moves its state out while it draws, so capture paths use this flag.
    pub(crate) capturing: bool,
    /// The Record view shell's own state (clock, layout, sections, device hooks).
    pub(crate) record_view: record::RecordView,
    /// When a recording pause started; the show clock is shifted by the pause length.
    record_paused_at: Option<f64>,
    /// The slide the take was held on, so a slide opened while held starts its clock at resume.
    pause_slide: Option<usize>,
    /// The show clock at the pause, so time-driven steps do not run while the take is held.
    pause_clock: Option<f64>,
    /// The slide clock when paused, so navigation that returns to the same slide is detected.
    pause_slide_start: Option<f64>,
    /// The slide a command-driven navigation left and its visit's entry clock, for the
    /// narration drain that follows it.
    narration_source: Option<(usize, f64)>,
    /// The logical slide the view is on; unlike `frames.shown_slide`, hidden passes advance it.
    logical_slide: usize,
    /// The frame clock of the last drawn pass, used to date the take's last slide.
    pub(crate) last_now: f64,
    /// Why the microphone stopped on its own during the take.
    pub(crate) mic_error: Option<String>,
    /// When the presenter switched the microphone Off, so the next On can pad the narration gap.
    mic_off_at: Option<f64>,
    /// Show-clock time the current microphone start was requested, until its first samples
    /// arrive; an asynchronous device open then pads narration by the delay it took.
    mic_startup_at: Option<f64>,
    /// Muted lead-in waiting for the slide's first narration samples.
    narration_lead_in: Option<(usize, f64)>,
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
    /// Style of each live stroke, parallel to `strokes`.
    stroke_styles: Vec<(InkMode, Rgba, f64)>,
    /// Whether the take was capturing while each point of the parallel stroke was drawn.
    stroke_captured: Vec<Vec<bool>>,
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
    /// Laser samples on the current slide, and the traces saved with a take.
    laser_live: Vec<(f64, f64, u32)>,
    laser_saved: Vec<(usize, Vec<(f64, f64, u32)>)>,
    /// Raw narration samples by slide, encoded once when the take is saved.
    narration: Vec<(usize, u32, Vec<f32>)>,
    narration_cut: bool,
    /// Slide identities when this show opened: recorded data is indexed by place, so a
    /// structure change during the take must never write it onto different slides.
    take_slides: Vec<SlideId>,
    /// Allocation identity of the presentation the take belongs to: switching tabs to another
    /// deck must never commit this take there, even when the slide ids happen to match.
    take_doc: usize,
    /// Stable document identity once the show is bound to a session. An edit swaps the
    /// presentation allocation, so production binds the take to `DocState.uid` instead.
    take_uid: Option<u64>,
    /// The current slide's timing, ink and narration have been moved into the take's buffers.
    /// A failed save keeps the sealed take for a retry without appending them twice.
    take_sealed: bool,
    /// The last save of this take failed; a close request holds instead of retrying every pass.
    take_save_failed: bool,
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
    media_cues: Vec<(ShapeId, String)>,
    /// Automatic clips waiting for their slide-start delay: (shape, due time).
    pub(crate) pending_media: Vec<(ShapeId, f64)>,
    /// The presentation whose media schedule `pending_media` belongs to.
    scheduled_uid: Option<u64>,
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
    /// Master allocation: a theme edit changes the master without replacing the slide.
    master: usize,
    /// Recording preview reveals ink only up to this slide-entry time.
    ink_until_ms: Option<u32>,
    /// Media hidden while not playing.
    hidden: Vec<ShapeId>,
    /// Live Cameos whose poster fill is omitted from the base frame while the UI paints the
    /// camera frame over them.
    skip_picture_fill: Vec<ShapeId>,
    /// Static shapes stacked above the lowest live layer: the base frame leaves them out and
    /// each live layer's bucket overlay paints them once at its own stack position.
    skip_above_live: Vec<ShapeId>,
    /// Clicks played of each triggered animation (what the shapes look like when none is running).
    plays: Vec<(ShapeId, usize)>,
    /// The frames animated GIFs show.
    gif: u64,
}

/// What a slide's backdrop was rendered for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BackKey {
    slide: usize,
    size: (u32, u32),
    doc: usize,
    master: usize,
}

struct Transition {
    /// The slide left behind, whose shapes Morph matches.
    from: Option<usize>,
    /// Recording-preview ink cutoff on the departed slide when this transition started.
    from_ink: Option<u32>,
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
            record_paused_at: None,
            pause_slide: None,
            pause_clock: None,
            pause_slide_start: None,
            narration_source: None,
            logical_slide: from,
            last_now: 0.0,
            mic_error: None,
            mic_off_at: None,
            mic_startup_at: None,
            narration_lead_in: None,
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
            stroke_captured: vec![],
            stroke_styles: vec![],
            ink_mode: InkMode::Arrow,
            ink_color: doc.show.pen_color,
            ink_width: 2.25,
            ink_strokes: vec![],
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
            take_slides: doc.slides.iter().map(|slide| slide.id).collect(),
            take_doc: doc as *const Presentation as usize,
            take_uid: None,
            take_sealed: false,
            take_save_failed: false,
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
            scheduled_uid: None,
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
            Some(Transition { from, from_ink: None, start: now, clock: None, primed: false, kind, option, dur, reverse: false })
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
        doc.show.without_narration && !self.recording_preview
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

    /// Whether the last save of this take failed; a close request holds instead of retrying.
    pub(crate) fn take_save_failed(&self) -> bool {
        self.take_save_failed
    }

    /// The document that owns the staged take, for consent checks.
    pub(crate) fn scheduled_uid(&self) -> Option<u64> {
        self.scheduled_uid
    }

    pub(crate) fn set_scheduled_uid(&mut self, uid: u64) {
        self.scheduled_uid = Some(uid);
    }

    pub(crate) fn clear_pending_media(&mut self) {
        self.pending_media.clear();
    }

    pub(crate) fn take_owner_uid(&self) -> Option<u64> {
        self.take_uid
    }

    /// The clock a close-time save uses: the last drawn pass, never before the current slide
    /// started.
    pub(crate) fn take_close_time(&self) -> f64 {
        self.last_now.max(self.slide_start)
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

    /// The red Record button starts capture: restart the clocks and empty the take's buffers.
    pub(crate) fn begin_recording(&mut self, now: f64) {
        // A transition the slide entered with still has time to run: the capture clock starts
        // with it, so the recorded timings match what the audience saw.
        self.step_start = self.trans.as_ref().map_or(now, |t| now.max(t.start + t.dur));
        self.slide_start = now;
        self.step_end = now;
        self.show_start = now;
        self.last_move = now;
        self.record_paused_at = None;
        self.pause_clock = None;
        self.mic_tried = false;
        self.mic_error = None;
        self.mic_off_at = None;
        self.mic_startup_at = None;
        self.narration_lead_in = None;
        self.capturing = true;
        self.take_sealed = false;
        self.take_save_failed = false;
        self.timings.clear();
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.ink_strokes.clear();
        self.laser_live.clear();
    }

    /// Pad the current slide's narration with the time the microphone was switched off, so the
    /// next captured segment plays at the slide time it was actually spoken.
    pub(crate) fn pad_narration_gap(&mut self, slide: usize, secs: f64) {
        if !secs.is_finite() || secs <= 0.0 {
            return;
        }
        let Some((_, rate, samples)) = self.narration.iter_mut().find(|(index, _, _)| *index == slide) else {
            let pending = self.narration_lead_in.get_or_insert((slide, 0.0));
            if pending.0 == slide {
                pending.1 += secs;
            } else {
                *pending = (slide, secs);
            }
            return;
        };
        let room = narration_room(*rate, samples.len());
        let n = ((*rate as f64 * secs).round() as usize).min(room);
        samples.extend(std::iter::repeat_n(0.0, n));
    }

    /// Open the microphone for the take when the host supplies one and the control is on.
    /// A failed start is kept for the status line; a missing or disabled device leaves a
    /// timing-only take, so no samples reach `take_narration` and none are reported as lost.
    pub(crate) fn start_mic(&mut self, mic: &mut MicSlot, enabled: bool, now: f64) {
        // A failed save keeps its take staged; do not reopen input for a resume that the retry
        // path cannot drain or stop.
        if self.take_save_failed {
            return;
        }
        self.mic_tried = false;
        self.mic_ok = false;
        self.mic_startup_at = None;
        let Some(mic) = mic.as_deref_mut() else { return };
        if !enabled {
            return;
        }
        self.mic_tried = true;
        match mic.start() {
            Ok(()) => {
                self.mic_ok = true;
                // The device may open asynchronously; its first samples are aligned when they
                // arrive. Every restart (record, resume, unmute) starts a new segment here.
                self.mic_startup_at = Some(now);
                self.record_view.devices.mic.failed = false;
                self.record_view.devices.mic.status = record::devices::DeviceStatus::On;
            }
            Err(e) => {
                self.mic_error = Some(e);
                // The switch must not claim a capture that never opened; a click retries.
                self.record_view.devices.mic.failed = true;
                self.record_view.devices.mic.status = record::devices::DeviceStatus::Off;
            }
        }
    }
    /// A control-only take has no shell frame to connect the device control first: treat an
    /// unavailable control as on, and only an explicit Off as permission not to capture.
    pub(crate) fn begin_recording_with_mic(&mut self, mic: &mut MicSlot, enabled: bool, now: f64) {
        self.begin_recording(now);
        self.record_view.mark_capturing(now);
        self.start_mic(mic, enabled, now);
    }

    /// Take the slide index recorded by the last navigation action, for a caller that owns the mic.
    pub(crate) fn take_narration_source(&mut self) -> Option<usize> {
        self.narration_source.take().map(|(index, _)| index)
    }

    /// Take the outgoing slide of the last navigation action together with the entry clock of
    /// that visit, so the drain after `apply` still aligns its startup delay to the source.
    pub(crate) fn take_narration_drain(&mut self) -> Option<(usize, f64)> {
        self.narration_source.take()
    }

    pub(crate) fn stash_annotations(&mut self, doc: &Presentation, now: f64) {
        if self.capturing {
            let slide = self.logical_slide;
            self.stash_ink(doc, slide, true, now);
            self.stash_laser(slide, true);
        }
    }

    /// Snapshot the slide identities as capture starts, not as the show opens: edits made while
    /// the view is idle are fine, edits after Record are not.
    pub(crate) fn bind_take_doc(&mut self, uid: u64) {
        self.take_uid = Some(uid);
    }

    pub(crate) fn refresh_take_slides(&mut self, doc: &Presentation, uid: u64) {
        self.take_slides = doc.slides.iter().map(|slide| slide.id).collect();
        self.take_doc = doc as *const Presentation as usize;
        self.take_uid = Some(uid);
        self.take_sealed = false;
        self.take_save_failed = false;
    }

    /// Hold the slide clocks while the recording is paused, shifting them on resume.
    pub(crate) fn pause_recording(&mut self, now: f64) {
        self.capturing = false;
        if self.record_paused_at.is_none() {
            self.record_paused_at = Some(now);
            self.pause_slide = Some(self.state.slide);
            self.pause_clock = Some(self.clock(now));
            self.pause_slide_start = Some(self.slide_start);
        }
    }

    pub(crate) fn resume_recording(&mut self, now: f64) {
        let Some(at) = self.record_paused_at.take() else { return };
        let held = self.clock(at);
        self.capturing = true;
        self.pause_clock = None;
        let dt = (now - at).max(0.0);
        // A triggered animation measures elapsed time from its own last tick; without
        // reanchoring, the next tick after Resume adds the whole pause interval.
        self.state.reanchor_triggers(now);
        let moved = self.pause_slide.take().is_some_and(|held| held != self.state.slide);
        // Returning to the paused slide is still a fresh visit: navigation reset its clock.
        let moved = moved || self.pause_slide_start.take().is_some_and(|start| (self.slide_start - start).abs() > f64::EPSILON);
        if moved {
            // A replacement visit starts that slide over, including its narration and ink.
            let slide = self.state.slide;
            self.narration.retain(|(index, _, _)| *index != slide);
            self.recorded.retain(|(index, ..)| *index != slide);
            self.laser_saved.retain(|(index, _)| *index != slide);
            if self.narration_lead_in.is_some_and(|(index, _)| index == slide) {
                self.narration_lead_in = None;
            }
            // Preserve a delay the incoming transition gave the slide's first animation
            // (`after_enter` sets `step_start` past the transition): rebase the visit on `now`
            // without dropping the remaining wait.
            let delay = (self.step_start - held).max(0.0);
            self.step_start = if delay.is_finite() { now + delay } else { now };
            self.slide_start = now;
            for (_, due) in &mut self.pending_media {
                *due = now + (*due - held).max(0.0);
            }
        } else if dt.is_finite() {
            self.step_start += dt;
            self.slide_start += dt;
            self.step_end += dt;
        }
        if dt.is_finite() {
            self.show_start += dt;
            self.last_move += dt;
            // A running transition keeps its remaining time: both timestamps move with the
            // show clock so the pause interval never completes it.
            if let Some(trans) = self.trans.as_mut() {
                trans.start += dt;
                if let Some(clock) = trans.clock.as_mut() {
                    *clock += dt;
                }
            }
            if moved {
                // The off interval belongs to the slide left at Pause; a new slide starts fresh.
                if self.mic_off_at.is_some() {
                    self.mic_off_at = Some(now);
                }
            } else {
                if let Some(at) = self.mic_off_at.as_mut() {
                    *at += dt;
                }
                for (_, due) in &mut self.pending_media {
                    *due += dt;
                }
            }
        }
    }

    pub(crate) fn end_recording(&mut self) {
        self.capturing = false;
        self.record_paused_at = None;
        self.pause_slide = None;
        self.pause_slide_start = None;
        self.pause_clock = None;
    }

    /// Throw away the staged take, keeping the document's own edits. This is the explicit
    /// discard for a failed or unwanted recording, independent of closing the presentation.
    pub(crate) fn discard_take(&mut self) {
        self.record = false;
        self.rehearse = false;
        self.record_view.finish_capture();
        self.end_recording();
        self.take_sealed = false;
        self.take_save_failed = false;
        self.take_uid = None;
        self.timings.clear();
        self.recorded.clear();
        self.ink_strokes.clear();
        self.laser_saved.clear();
        self.laser_live.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.narration_lead_in = None;
        self.mic_error = None;
        self.mic_off_at = None;
        self.mic_tried = false;
        self.mic_ok = false;
        self.pending_media.clear();
        self.strokes.clear();
        self.stroke_styles.clear();
        self.stroke_captured.clear();
    }

    pub(crate) fn end_take_timing(&mut self, now: f64) {
        let secs = now - self.slide_start;
        if secs.is_finite() && secs >= 0.0 {
            self.timings.push((self.state.slide, secs));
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

    /// Erase whole strokes touched by the Eraser pointer, live and staged copies together.
    pub(crate) fn erase_ink_at(&mut self, at: Point, w: f64, h: f64) {
        fn segment_near(p: Point, a: Point, b: Point) -> bool {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            ((p.x - (a.x + t * dx)).powi(2) + (p.y - (a.y + t * dy)).powi(2)).sqrt() <= 8.0
        }
        let stroke_near = |points: &[Point]| {
            points.windows(2).any(|pair| segment_near(at, pair[0], pair[1])) || points.first().is_some_and(|p| segment_near(at, *p, *p))
        };
        let mut i = 0;
        while i < self.strokes.len() {
            if stroke_near(&self.strokes[i]) {
                self.strokes.remove(i);
                if i < self.stroke_styles.len() {
                    self.stroke_styles.remove(i);
                }
            } else {
                i += 1;
            }
        }
        let slide = self.state.slide;
        let near_pts = |points: &[(f64, f64)]| {
            points.windows(2).any(|pair| segment_near(at, Point::new(pair[0].0, pair[0].1), Point::new(pair[1].0, pair[1].1)))
                || points.first().is_some_and(|(x, y)| segment_near(at, Point::new(*x, *y), Point::new(*x, *y)))
        };
        self.recorded.retain(|(index, points, ..)| *index != slide || !near_pts(points));
        if w > 0.0 && h > 0.0 {
            self.ink_strokes.retain(|stroke| {
                if !stroke.in_take {
                    return true;
                }
                let points: Vec<Point> = stroke.points.iter().map(|p| Point::new(p.x as f64 * w, p.y as f64 * h)).collect();
                !stroke_near(&points)
            });
        }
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
        let at_ms = ((now - self.slide_start).max(0.0) * 1000.0) as u32;
        let strokes = std::mem::take(&mut self.ink_strokes);
        let (w, h) = (doc.slide_size.width, doc.slide_size.height);
        if !keep || !(w > 0.0 && h > 0.0) {
            return;
        }
        for stroke in strokes {
            if !stroke.in_take {
                continue;
            }
            let mut pts: Vec<(f64, f64)> =
                stroke.points.iter().map(|q| (q.x as f64 * w, q.y as f64 * h)).filter(|(x, y)| x.is_finite() && y.is_finite()).collect();
            // Downsample the whole stroke to the recorded point limit, keeping both endpoints,
            // as the laser save path does, instead of cutting off the tail.
            if pts.len() > 4096 {
                let last = pts.len() - 1;
                pts = (0..4096).map(|k| pts[k * last / 4095]).collect();
            }
            if pts.len() >= 2 {
                self.recorded.push((slide, pts, stroke.mode, stroke.color, stroke.width, stroke.at_ms.unwrap_or(at_ms)));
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
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        // Keep accepting new samples: when the buffer is full, halve the old trace so the whole
        // movement span stays represented instead of discarding the rest of the take.
        if self.laser_live.len() >= 4096 {
            let old = std::mem::take(&mut self.laser_live);
            self.laser_live = old.into_iter().step_by(2).collect();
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

    /// The recording-preview ink cutoff for `slide` at `now`: the slide's elapsed visit time
    /// when it carries timed ink; `None` for ordinary shows or slides without timed ink.
    pub(crate) fn ink_until_ms(&self, doc: &Presentation, slide: usize, now: f64) -> Option<u32> {
        ((self.preview_only || self.recording_preview)
            && (self.recorded.iter().any(|(index, ..)| *index == slide) || frames::slide_has_timed_ink(doc, slide)))
        .then_some(((now - self.slide_start).max(0.0) * 1000.0) as u32)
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
                // A step cut short by a click still sets off the media it holds.
                self.cue_media(doc, n, f64::INFINITY);
                self.step_end = now;
            }
            ShowAction::StepBack(_) => {
                self.media_clock = None;
                self.step_end = now;
            }
            ShowAction::Slide(i) => {
                self.ended = false;
                // The next canvas pass has the current room and restores fit before painting.
                self.zoomed = false;
                self.zoom_arm = false;
                let from = self.frames.shown_slide();
                // A continuous take records the outing slide's duration too, not only the last
                // slide's; `save_take` adds the final one. Rehearsal timings keep one entry.
                let source = self.logical_slide;
                // Every slide change, queued or command-driven, stores the outgoing slide's
                // ink and laser under its own index before the destination replaces it.
                self.stash_annotations(doc, now);
                if self.rehearse || (self.record && self.capturing) {
                    self.timings.push((source, now - self.slide_start));
                }
                // A new visit to a slide replaces that slide's earlier narration; Pause/Resume
                // within one visit keeps appending because no Slide action occurs.
                if self.record && self.capturing && i != source {
                    // A replacement visit also replaces the earlier visit's annotations.
                    self.narration.retain(|(index, _, _)| *index != i);
                    self.recorded.retain(|(index, ..)| *index != i);
                    self.laser_saved.retain(|(index, _)| *index != i);
                    // A pending lead-in from the earlier visit belongs to that visit.
                    if self.narration_lead_in.is_some_and(|(index, _)| index == i) {
                        self.narration_lead_in = None;
                    }
                    // A mute opened on the outgoing slide belongs to that visit; the destination
                    // starts its own interval at entry.
                    if self.mic_off_at.is_some() {
                        self.mic_off_at = Some(now);
                    }
                }
                self.narration_source = Some((source, self.slide_start));
                self.logical_slide = i;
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
                // The departed slide stays frozen at the ink it had shown up to now.
                let from_ink = self.ink_until_ms(doc, source, now);
                self.trans = if kind != "none" && dur > 0.0 && !doc.show.without_animation {
                    Some(Transition { from, from_ink, start: now, clock: None, primed: false, kind, option, dur, reverse })
                } else {
                    None
                };
                // A typed jump back to the same slide keeps the visit's clock; only a real
                // slide change starts a new visit.
                if !(self.record && self.capturing && i == source) {
                    self.slide_start = now;
                }
                self.step_start = now;
                self.step_end = now;
                self.media_clock = None;
                self.strokes.clear();
                self.stroke_styles.clear();
                self.stroke_captured.clear();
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
        if self.media_slide == Some(self.state.slide) {
            for (_, due) in &self.pending_media {
                consider(*due);
            }
        }
        // The rehearsal readout counts in tenths of a second.
        if self.rehearse && !self.ended {
            consider(now + 0.1);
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

    /// The time the show's clocks read for a frame at `now`: the held time, once the show has started.
    pub(crate) fn clock(&self, now: f64) -> f64 {
        if let Some(t) = self.pause_clock {
            return t;
        }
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

/// The bytes one slide's narration may hold at `rate`: the file's own cap and the ten minutes a
/// slide may hold, whichever binds first.
fn narration_byte_limit(rate: u32) -> usize {
    let per_slide = (rate as usize).saturating_mul(600).saturating_mul(2);
    per_slide.min(MAX_NARRATION_BYTES)
}

/// The bytes one slide's narration may hold at `rate`, keeping `kept` of them.
fn narration_room(rate: u32, kept: usize) -> usize {
    (rate as usize).saturating_mul(600).saturating_sub(kept).min(narration_sample_cap().saturating_sub(kept))
}

struct NarrationWav {
    wav: Vec<u8>,
    cut: bool,
}

fn narration_wav(rate: u32, samples: &[f32]) -> Option<NarrationWav> {
    if !(8_000..=192_000).contains(&rate) {
        return None;
    }
    let min_n = (rate as u64).saturating_mul(200) / 1000 + (rate as u64) / 100;
    let max = MAX_NARRATION_BYTES.saturating_sub(44) / 2;
    let cut = samples.len() > max;
    let samples = &samples[..samples.len().min(max)];
    let mut n = 0u64;
    let mut active_sum = 0.0f64;
    let mut active_n = 0u64;
    for s in samples {
        if s.is_finite() {
            let v = *s as f64;
            n += 1;
            if v.abs() > 1e-4 {
                active_sum += v * v;
                active_n += 1;
            }
        }
    }
    if n < min_n.max(1) {
        return None;
    }
    // Audibility is measured on captured non-silent samples: synthetic mute padding must not
    // make real speech look inaudible.
    let rms = if active_n == 0 { 0.0 } else { (active_sum / active_n as f64).sqrt() };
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
pub(crate) fn before_slide_change_with(mic: &mut MicSlot, show: &mut Show, action: &ShowAction) {
    if show.keeps_recording() && matches!(action, ShowAction::Slide(_)) {
        // The pre-navigation buffer belongs to the slide being left, not a stale notification
        // from an earlier chevron.
        let source = show.logical_slide;
        take_narration(mic.as_deref_mut(), show, source);
    }
}

#[allow(dead_code)]
pub(crate) fn before_slide_change(app: &mut SlideApp, show: &mut Show, action: &ShowAction) {
    before_slide_change_with(&mut app.services.mic, show, action);
}

/// Hand the microphone's buffer to the show's current slide.
pub(crate) fn take_narration(mic: Option<&mut (dyn MicIn + 'static)>, show: &mut Show, slide: usize) {
    let entry = show.slide_start;
    take_narration_from(mic, show, slide, entry);
}

/// Hand the microphone's buffer to `slide`, whose visit started at `entry`: a drain that runs
/// after a slide change still aligns its startup delay to the outgoing visit's clock.
pub(crate) fn take_narration_from(mic: Option<&mut (dyn MicIn + 'static)>, show: &mut Show, slide: usize, entry: f64) {
    if !show.mic_ok {
        return;
    }
    let Some(mic) = mic else { return };
    if mic.dropped() {
        show.narration_cut = true;
    }
    let (rate, mut samples) = mic.take();
    if samples.is_empty() || !(8_000..=192_000).contains(&rate) {
        return;
    }
    // A device that opened asynchronously started delivering after the slide clock moved on:
    // pad the silence before its first samples so speech lands at the slide time it was
    // spoken. A pause shifts the visit's entry forward, so the retained narration and mute
    // padding already occupy the start of the visit's timeline.
    let first_pos = show.mic_startup_at.take().and_then(|requested| {
        let delay = mic.startup_delay()?;
        Some((requested + delay - entry).max(0.0))
    });
    let retained_secs =
        show.narration.iter().find(|(index, ..)| *index == slide).map_or(0.0, |(_, take_rate, kept)| kept.len() as f64 / f64::from(*take_rate));
    let pending_lead = match show.narration_lead_in.take() {
        Some((index, secs)) if index == slide => secs.max(0.0),
        Some(pending) => {
            show.narration_lead_in = Some(pending);
            0.0
        }
        None => 0.0,
    };
    let lead_secs = match first_pos {
        Some(pos) => (pos - retained_secs).max(0.0).max(pending_lead),
        None => pending_lead,
    };
    if lead_secs > 0.0 && lead_secs.is_finite() {
        let requested = (rate as f64 * lead_secs).round() as usize;
        let allowance = narration_room(rate, 0);
        let n = requested.min(allowance);
        if requested > allowance {
            show.narration_cut = true;
        }
        if n > 0 {
            let mut lead = Vec::with_capacity(n + samples.len());
            lead.resize(n, 0.0);
            lead.extend(samples);
            samples = lead;
        }
    }
    let room = narration_room(rate, 0);
    if samples.len() > room {
        show.narration_cut = true;
        samples.truncate(room);
    }
    match show.narration.iter_mut().find(|(i, _, _)| *i == slide) {
        Some((_, take_rate, kept)) if *take_rate == rate => {
            let room = narration_room(rate, kept.len());
            if samples.len() > room {
                show.narration_cut = true;
            }
            kept.extend(samples.into_iter().take(room));
        }
        Some((_, take_rate, kept)) if *take_rate != rate => {
            // The device changed its rate mid-slide: both segments belong to the take, so
            // the earlier one is resampled to the new rate instead of being dropped. Cap the
            // resampler's output before allocating so a fresh 192 kHz buffer cannot dwarf the
            // slide's narration limit.
            let room = narration_room(rate, 0);
            let (mut merged, capped) = resample_limited(kept, *take_rate, rate, room);
            if capped {
                show.narration_cut = true;
            }
            let fit = room.saturating_sub(merged.len());
            if samples.len() > fit {
                show.narration_cut = true;
            }
            merged.extend(samples.into_iter().take(fit));
            *take_rate = rate;
            *kept = merged;
        }
        Some(entry) => {
            *entry = (slide, rate, samples);
        }
        None => {
            show.narration.push((slide, rate, samples));
        }
    }
}

/// Resample mono samples from one rate to another, linearly, keeping at most `limit` outputs.
/// Returns the kept samples and whether the output was cut short.
fn resample_limited(samples: &[f32], from: u32, to: u32, limit: usize) -> (Vec<f32>, bool) {
    if from == to || samples.is_empty() {
        let capped = samples.len() > limit;
        return (samples.iter().copied().take(limit).collect(), capped);
    }
    let full = ((samples.len() as u64 * to as u64) / from as u64) as usize;
    let capped = full > limit;
    let n = full.min(limit);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let pos = i as f64 * from as f64 / to as f64;
        let i0 = pos.floor() as usize;
        let frac = (pos - i0 as f64) as f32;
        let a = samples[i0.min(samples.len() - 1)];
        let b = samples[(i0 + 1).min(samples.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    (out, capped)
}

/// Whether the staged take still belongs to the active session (or, for a test-built show,
/// to the very presentation allocation).
fn take_belongs_to_session(app: &SlideApp, show: &Show, doc: &Presentation) -> bool {
    match show.take_uid {
        Some(uid) => app.session.active().is_some_and(|d| d.uid == uid),
        None => show.take_doc == doc as *const Presentation as usize,
    }
}

/// One replacement laser command per slide, with Pause/Stop segments merged in time order.
fn laser_commands(show: &Show, doc: &Presentation) -> Vec<serde_json::Value> {
    let lc = doc.show.laser_color;
    let mut by_slide: std::collections::BTreeMap<usize, Vec<(f64, f64, u32)>> = std::collections::BTreeMap::new();
    for (i, pts) in &show.laser_saved {
        by_slide.entry(*i).or_default().extend_from_slice(pts);
    }
    let mut out = Vec::new();
    for (i, mut pts) in by_slide {
        pts.sort_by_key(|(_, _, t)| *t);
        if pts.len() > 4096 {
            let last = pts.len() - 1;
            pts = (0..4096).map(|k| pts[k * last / 4095]).collect();
        }
        let points: Vec<_> = pts.iter().map(|(x, y, t)| json!([x, y, t])).collect();
        out.push(json!({"id": "show.laser", "params": {"index": i, "points": points, "color": [lc.r, lc.g, lc.b]}}));
    }
    out
}
/// The commands that write a take into the deck: the timings of every visited slide, the
/// recorded ink, narration and laser, and the setup that turns the timings on. Returns the
/// commands with the number of narration slides that were cut and the number of narrations
/// that were written.
fn take_commands(show: &Show, doc: &Presentation) -> (Vec<serde_json::Value>, usize, usize) {
    let mut commands: Vec<serde_json::Value> = Vec::new();
    if show.record {
        let mut touched: Vec<usize> = show.timings.iter().map(|(i, _)| *i).collect();
        touched.extend(show.recorded.iter().map(|(i, ..)| *i));
        touched.extend(show.narration.iter().map(|(i, ..)| *i));
        touched.extend(show.laser_saved.iter().map(|(i, _)| *i));
        touched.sort_unstable();
        touched.dedup();
        for i in touched {
            commands.push(json!({"id": "show.clearRecording", "params": {"scope": "current", "index": i}}));
        }
    }
    // A slide revisited during rehearsal has several timing entries; only the last one is
    // meaningful, and one command per revisit would blow the 10,000-command batch limit.
    let mut timings = std::collections::BTreeMap::new();
    for (i, secs) in &show.timings {
        timings.insert(*i, *secs);
    }
    for (i, secs) in timings {
        let ms = if secs.is_finite() { (secs.max(0.0) * 1000.0).round() as u64 } else { 0 };
        commands.push(json!({"id": "transition.timing", "params": {"index": i, "after": ms}}));
    }
    let mut cut = 0usize;
    let mut recorded_narration = 0usize;
    if show.record {
        for (i, pts, mode, color, width, at_ms) in &show.recorded {
            let points: Vec<_> = pts.iter().map(|(x, y)| json!([x, y, 0.5])).collect();
            commands.push(json!({"id": "ink.stroke", "params": {
                "index": i,
                "points": points,
                "width": width,
                "color": [color.r, color.g, color.b],
                "highlighter": *mode == InkMode::Highlighter,
                "at": at_ms,
            }}));
        }
        for (i, rate, samples) in &show.narration {
            let Some(wav) = narration_wav(*rate, samples) else { continue };
            cut += usize::from(wav.cut);
            recorded_narration = recorded_narration.saturating_add(1);
            commands.push(json!({"id": "show.narration", "params": {
                "index": i, "name": "narration.wav", "data": deckcraft_engine::cmd::base64_encode(&wav.wav)
            }}));
        }
        commands.extend(laser_commands(show, doc));
        commands.push(json!({"id": "show.setup", "params": {"useTimings": true}}));
    }
    (commands, cut, recorded_narration)
}

/// Write the take's timings, narration, ink and laser into the deck as one undo step.
pub(crate) fn save_take(app: &mut SlideApp, show: &mut Show, doc: &Presentation, now: f64) -> bool {
    if !(show.rehearse || (show.record && show.record_view.captured)) {
        return true;
    }
    // The take belongs to the presentation it was captured in, not merely to a slide-id sequence:
    // an authorized client can open another deck with the same ids while the show stays up.
    if !take_belongs_to_session(app, show, doc) {
        // Stop clears the microphone buffer; drain the current slide's narration first.
        if show.record {
            take_narration(app.services.mic.as_deref_mut(), show, show.state.slide);
            if show.capturing && !show.timings.iter().any(|(index, _)| *index == show.state.slide) {
                show.timings.push((show.state.slide, now - show.slide_start));
            }
        }
        if show.mic_tried {
            app.stop_mic();
        }
        // Keep pending annotations tied to their captured slide instead of letting them be
        // assigned to whatever slide is current after the mismatch.
        show.stash_ink(doc, show.state.slide, false, now);
        show.stash_laser(show.state.slide, false);
        show.take_save_failed = true;
        app.set_status("Recording not saved: return to the presentation it was recorded in and try again.");
        return false;
    }
    // The take's timings, ink and narration are keyed by slide index. If the deck's slide
    // identities changed while it was captured, those indices now name different slides.
    if doc.slides.iter().map(|slide| slide.id).collect::<Vec<_>>() != show.take_slides {
        if show.mic_tried {
            app.stop_mic();
        }
        show.record_view.captured = false;
        show.take_sealed = false;
        show.take_save_failed = false;
        app.set_status("Recording discarded: the slides changed during the take.");
        return true;
    }
    if !show.take_sealed {
        // A failed finalization stops the UI but must not discard components that were pending
        // at that moment: the retry seals them against the take's own document.
        let live = show.rehearse || show.record_view.status == record::RecordStatus::Recording || show.take_save_failed;
        if show.mic_tried
            && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
        {
            show.mic_error = Some(e);
        }
        if show.record {
            take_narration(app.services.mic.as_deref_mut(), show, show.state.slide);
        }
        if show.mic_tried {
            app.stop_mic();
        }
        show.stash_ink(doc, show.state.slide, live, now);
        show.stash_laser(show.state.slide, live);
        // A stopped take's final timing was captured at Stop; an active finalization may have
        // left an earlier visit/partial timing and must still append this visit's duration.
        let stopped_timing = show.take_save_failed && show.timings.iter().any(|(index, _)| *index == show.state.slide);
        if show.capturing || (live && !stopped_timing) {
            show.timings.push((show.state.slide, now - show.slide_start));
        }
        show.take_sealed = true;
    }
    let (commands, cut, recorded_narration) = take_commands(show, doc);
    let mut failed: Vec<String> = Vec::new();
    // `edit.batch` keeps the entries that ran when a later entry fails; replacing a recording
    // clears the old one first, so a failed save must restore the pre-save document as a whole.
    let before_save = app.session.active().map(|d| (d.uid, d.doc.clone(), d.selection.clone(), d.history.clone()));
    if !commands.is_empty() {
        if commands.len() > 10_000 {
            failed.push("the take is larger than the 10,000-command batch limit".to_string());
        } else {
            match app.run("edit.batch", json!({"commands": commands})) {
                Ok(v) => {
                    failed = v
                        .get("failed")
                        .and_then(|f| f.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                        .unwrap_or_default()
                }
                Err(e) => failed.push(e),
            }
        }
    }
    if !failed.is_empty()
        && let Some((uid, old_doc, old_selection, old_history)) = before_save
        && let Some(st) = app.session.active_mut()
        && st.uid == uid
    {
        st.doc = old_doc;
        st.selection = old_selection;
        st.history = old_history;
        st.revision += 1;
    }
    if !failed.is_empty() {
        show.take_save_failed = true;
    } else {
        show.take_sealed = false;
        show.take_save_failed = false;
        // A finished rehearsal must not be saved a second time by the Escape that closes the view.
        show.rehearse = false;
    }
    if show.record {
        if !failed.is_empty() {
            app.set_status(format!("Recording not saved; the take is still open ({})", failed[0]));
        } else {
            let limit = if cut == 0 && !show.narration_cut {
                None
            } else {
                let slides = cut.max(usize::from(show.narration_cut));
                // The limit that truncated the narration is the smaller of the two the recorder
                // applies: the file's own size cap and the ten minutes a slide may hold.
                let limit = narration_byte_limit(show.narration.iter().map(|(_, rate, _)| *rate).min().unwrap_or(8_000));
                Some(format!(
                    "the narration on {slides} slide{} was cut at the {:.0} MB limit",
                    if slides == 1 { "" } else { "s" },
                    limit as f64 / 1_000_000.0
                ))
            };
            let status = match (&show.mic_error, &limit) {
                (Some(e), Some(l)) => format!("Recording saved, but the microphone stopped: {e}, and {l}"),
                (Some(e), None) => format!("Recording saved, but the microphone stopped: {e}"),
                (None, Some(l)) => format!("Recording saved, but {l}"),
                (None, None) => saved_status(recorded_narration > 0, !show.recorded.is_empty(), !show.laser_saved.is_empty()).to_string(),
            };
            app.set_status(status);
        }
    } else if failed.is_empty() {
        app.set_status("Slide timings recorded.");
    } else {
        app.set_status(format!(
            "Slide timings not saved; {} could not be written ({})",
            if failed.len() == 1 { "1 part".to_string() } else { format!("{} parts", failed.len()) },
            failed[0]
        ));
    }
    failed.is_empty()
}

/// Whether a clip's autoplay applies with the show's narration policy.
pub(crate) fn play_on_enter(clip: &deckcraft_model::MediaClip, without_narration: bool) -> bool {
    clip.autoplay && !(clip.narration && without_narration)
}
