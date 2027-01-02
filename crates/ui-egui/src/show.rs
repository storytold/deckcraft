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
    /// Identity shared with the visible stroke and its staged copy in the take.
    pub id: Option<u64>,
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
    /// The slide the show last applied or started on; navigation mutates `state` before the
    /// action is applied, so this preserves the departing slide for narration and timing.
    current_slide: usize,
    /// The departing slide whose microphone buffer still needs to be drained into narration.
    pending_departure: Option<usize>,
    /// A departure whose buffer was already drained synchronously before `apply` ran.
    drained_departure: Option<usize>,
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
    /// The document this show belongs to: a take is saved into the deck it was made in, never
    /// into whichever presentation happens to be active when the show ends.
    pub(crate) doc_uid: u64,
    /// Slide identities when the take opened: recorded data is indexed by place, so a structure
    /// change during the take must never write it onto different slides.
    take_slides: Vec<SlideId>,
    take_slide_ids: std::collections::HashMap<usize, SlideId>,
    take_slide_instances: std::collections::HashMap<usize, u64>,
    take_slide_mismatch: bool,
    /// The current slide's timing, ink and narration have been moved into the take's buffers.
    take_sealed: bool,
    /// The last save of this take failed; a close request holds instead of retrying every pass.
    take_save_failed: bool,
    /// When a recording pause started; the show clock is shifted by the pause length.
    record_paused_at: Option<f64>,
    /// Total length of the recording's finished pauses, subtracted from the trigger clock so it
    /// stands still while held and resumes continuously instead of jumping by the pause length.
    pause_clock_offset: f64,
    /// The slide the take was held on, so a slide opened while held starts its clock at resume.
    pause_slide: Option<usize>,
    /// A slide entry happened while the take was paused; resuming restarts the slide clocks.
    pause_entered: bool,
    /// The frame clock of the last drawn pass, used to date the take's last slide.
    pub(crate) last_now: f64,
    /// Why the microphone stopped on its own during the take.
    pub(crate) mic_error: Option<String>,
    /// Set Up Slide Show ▸ Keep mouse cursor visible: a still pointer is not hidden (#1445).
    pub keep_cursor: bool,
    timeline: Option<(usize, Timeline)>,
    step_start: f64,
    slide_start: f64,
    step_end: f64,
    trans: Option<Transition>,
    /// Recording-preview ink cutoff of the slide being departed, kept for transitions.
    trans_ink: Option<u32>,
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
    /// Identity of each visible stroke, aligned with `strokes`.
    stroke_ids: Vec<Option<u64>>,
    /// The style each visible stroke was drawn with, aligned with `strokes`.
    stroke_styles: Vec<(InkMode, Rgba, f32)>,
    /// Allocator for stroke identities across takes.
    next_ink_id: u64,
    /// The ink tool selected for the show or the recording toolbar.
    ink_mode: InkMode,
    /// The colour the pen and highlighter draw with.
    ink_color: Rgba,
    /// The pen's width in slide points; the highlighter scales this by three.
    #[allow(dead_code)]
    ink_width: f64,
    /// Ink with tool, colour and timestamp, kept for a recorded take.
    ink_strokes: Vec<InkStroke>,
    /// Pen strokes kept while recording, in slide points with the time drawn and their identity.
    recorded: Vec<(usize, Vec<(f64, f64)>, InkMode, Rgba, f64, u32, Option<u64>)>,
    /// Laser samples on the current slide, and the traces saved with a take.
    laser_live: Vec<(f64, f64, u32)>,
    laser_saved: Vec<(usize, Vec<(f64, f64, u32)>)>,
    /// Raw narration samples by slide, encoded once when the take is saved.
    narration: Vec<(usize, u32, Vec<f32>)>,
    narration_cut: bool,
    pub(crate) mic_tried: bool,
    pub(crate) mic_ok: bool,
    /// Slide and capture-clock millisecond where the current microphone buffer began.
    mic_started_ms: Option<(usize, u32)>,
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
    /// Media effects set off and not yet carried out: (shape, effect id, scheduled slide id).
    media_cues: Vec<(ShapeId, String, SlideId)>,
    /// The slide each playing media voice was started on, so a stale stop cue cannot stop a
    /// same-id successor clip.
    pub(crate) media_origin: std::collections::HashMap<ShapeId, SlideId>,
    /// The slide the camera logic last observed for this show, to detect injected navigation.
    pub(crate) camera_slide: usize,
    /// Automatic clips waiting for their slide-start delay: (shape, due time, slide id, media id,
    /// the time the start was scheduled).
    pub(crate) pending_media: Vec<(ShapeId, f64, SlideId, deckcraft_model::MediaId, f64)>,
    /// A show started through the external control channel (agent/automation) must not open the
    /// local camera or start recording without a local user action.
    pub(crate) agent_started: bool,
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
    /// Shapes left out of the base frame because they stack above the lowest live layer; they are
    /// painted in a band texture at their own stack position instead.
    skip: Vec<ShapeId>,
    /// Live Cameo shapes whose poster fill the base and band renders leave out: the live camera
    /// frame paints their picture, so a fading frame must show the slide beneath it instead of
    /// the poster left stuck behind it.
    fill: Vec<ShapeId>,
    /// Clicks played of each triggered animation (what the shapes look like when none is running).
    plays: Vec<(ShapeId, usize)>,
    /// The frames animated GIFs show.
    gif: u64,
    /// Recording preview ink cutoff key: the number of timed strokes visible at the cutoff.
    ink: Option<usize>,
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

    /// Whether the drawn transition has reached its end at `now`: the same completion state as
    /// [`Transition::progress`], without advancing its clock. Before the first frame is primed or
    /// its clock starts, the transition has drawn nothing and is not finished, however long the
    /// first frame took since `start`.
    fn finished(&self, now: f64) -> bool {
        self.primed && self.clock.is_some_and(|clock| now - clock >= self.dur.max(0.01))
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
        let state = ShowState::start_at(doc, from);
        let state_slide = state.slide;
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
            current_slide: state.slide,
            pending_departure: None,
            drained_departure: None,
            state,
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
            doc_uid: 0,
            take_slides: doc.slides.iter().map(|slide| slide.id).collect(),
            take_slide_ids: std::collections::HashMap::new(),
            take_slide_instances: std::collections::HashMap::new(),
            take_slide_mismatch: false,
            take_sealed: false,
            take_save_failed: false,
            record_paused_at: None,
            pause_clock_offset: 0.0,
            pause_slide: None,
            pause_entered: false,
            last_now: 0.0,
            mic_error: None,
            timeline: None,
            step_start: 0.0,
            slide_start: 0.0,
            step_end: 0.0,
            trans: None,
            trans_ink: None,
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
            stroke_ids: vec![],
            stroke_styles: vec![],
            next_ink_id: 1,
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
            mic_started_ms: None,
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
            media_origin: std::collections::HashMap::new(),
            camera_slide: state_slide,
            pending_media: vec![],
            agent_started: false,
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
            Some(Transition { from, start: now, clock: None, primed: false, kind, option, dur, reverse: false })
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
    pub(crate) fn advance_hidden(&mut self, doc: &Presentation, now: f64, mic: Option<&mut (dyn MicIn + 'static)>) -> bool {
        let now = self.clock(now);
        self.last_now = self.last_now.max(now);
        self.tick_triggers(doc, self.trigger_now(now));
        self.expire_goto(now);
        if self.trans.as_ref().is_some_and(|trans| now - trans.start >= trans.dur.max(0.01)) {
            self.trans = None;
            self.trans_ink = None;
        }
        let paused = self.record_paused_at.is_some();
        let mut actions = Vec::new();
        let mut keep = if paused { true } else { self.queue_clock_actions(doc, now, &mut actions) };
        for action in actions {
            if !self.apply(action, doc, now) {
                keep = false;
            }
        }
        self.drain_pending_narration(mic);
        if !paused && self.state.playing {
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
            if !holding && (step_due || (!self.rehearse && self.state.auto_advance_due(doc, idle, self.recording_preview) && !self.ended)) {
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
            self.trans_ink = None;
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
                || self.state.advance_after(doc, self.recording_preview).is_some()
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
    pub(crate) fn has_unsaved_take(&self) -> bool {
        if self.recording_preview {
            return false;
        }
        self.rehearse || (self.record && (self.capturing || self.record_view.captured))
    }

    /// The slides carrying staged take data: the slides the take-settlement batch replaces.
    pub(crate) fn take_touched_slides(&self) -> Vec<usize> {
        let mut touched: Vec<usize> = self
            .timings
            .iter()
            .map(|(i, _)| *i)
            .chain(self.recorded.iter().map(|(i, ..)| *i))
            .chain(self.narration.iter().map(|(i, ..)| *i))
            .chain(self.laser_saved.iter().map(|(i, _)| *i))
            .collect();
        // An unsealed live take also stores the current slide's timing, so the settlement clones
        // that slide as well.
        if !self.take_sealed && self.take_is_live() {
            touched.push(self.state.slide);
        }
        touched.sort_unstable();
        touched.dedup();
        touched
    }

    /// Whether the take still captures: a rehearsal or a running recording.
    pub(crate) fn take_is_live(&self) -> bool {
        self.rehearse || self.record_view.status == record::RecordStatus::Recording
    }

    /// Whether a recording take is still actively capturing.
    pub(crate) fn capture_active(&self) -> bool {
        self.record_view.status == record::RecordStatus::Recording
    }

    /// Whether the last save of this take failed; a close request holds instead of retrying.
    pub(crate) fn take_save_failed(&self) -> bool {
        self.take_save_failed
    }

    /// The clock a close-time save uses: the last drawn or hidden-logic pass, never before the
    /// current slide started.
    pub(crate) fn take_close_time(&self) -> f64 {
        self.last_now.max(self.slide_start)
    }

    /// Re-read the deck this take belongs to before capture starts.
    pub(crate) fn refresh_take_slides(&mut self, doc: &Presentation) {
        self.take_slides = doc.slides.iter().map(|slide| slide.id).collect();
        self.take_slide_ids.clear();
        self.take_slide_instances.clear();
        self.take_slide_mismatch = false;
        self.bind_take_slide(doc, self.current_slide);
        self.take_sealed = false;
        self.take_save_failed = false;
    }

    /// Detect a slide reorder/replacement while a take is staged, not only at final save, so a
    /// temporary order change cannot be hidden by restoring the deck before Stop.
    pub(crate) fn check_take_slide_identity(&mut self, doc: &Presentation) {
        if self.recording_preview || !(self.rehearse || (self.record && (self.capturing || self.record_view.captured))) {
            return;
        }
        if self.take_slide_ids.iter().any(|(i, id)| doc.slides.get(*i).map(|s| s.id) != Some(*id)) {
            self.take_slide_mismatch = true;
        }
        if self.take_slide_instances.iter().any(|(i, instance)| doc.slides.get(*i).map(|s| s.instance) != Some(*instance)) {
            self.take_slide_mismatch = true;
        }
    }

    /// Bind a captured slide index to the slide identity current when it was captured.
    pub(crate) fn bind_take_slide(&mut self, doc: &Presentation, slide: usize) {
        if let Some(current) = doc.slides.get(slide) {
            let id = current.id;
            let id_changed = self.take_slide_ids.insert(slide, id).is_some_and(|old| old != id);
            let instance_changed = self.take_slide_instances.insert(slide, current.instance).is_some_and(|old| old != current.instance);
            if id_changed || instance_changed {
                self.take_slide_mismatch = true;
            }
        }
    }

    /// Cancel a delayed automatic start for one shape on the given slide.
    pub(crate) fn cancel_pending_media(&mut self, id: ShapeId, slide_id: Option<SlideId>) {
        self.pending_media.retain(|(pending, _, scheduled, _, _)| *pending != id || slide_id != Some(*scheduled));
    }

    /// Open the microphone for a take. A failed start is remembered for the status line and
    /// does not retry every frame until the user asks for it again.
    pub(crate) fn open_mic(&mut self, mic: Option<&mut (dyn MicIn + 'static)>, now: f64) {
        if self.mic_tried {
            return;
        }
        self.mic_tried = true;
        self.mic_ok = false;
        let Some(mic) = mic else { return };
        mic.stop();
        match mic.start() {
            Ok(()) => {
                self.mic_ok = true;
                let ms = ((now - self.slide_start).max(0.0) * 1000.0).min(f64::from(u32::MAX)) as u32;
                self.mic_started_ms = Some((self.state.slide, ms));
                self.mic_error = None;
            }
            Err(e) => self.mic_error = Some(e),
        }
    }

    /// Stop the microphone and mark the take's narration capture closed.
    pub(crate) fn close_mic(&mut self, mic: Option<&mut (dyn MicIn + 'static)>) {
        if let Some(mic) = mic {
            mic.stop();
        }
        self.mic_ok = false;
        self.mic_started_ms = None;
    }

    /// Drain the microphone buffer into the slide the show departed from. Navigation mutates
    /// `ShowState` before the action is applied, so the departure is recorded when `apply` runs.
    pub(crate) fn drain_pending_narration(&mut self, mic: Option<&mut (dyn MicIn + 'static)>) {
        if let Some(slide) = self.pending_departure.take() {
            take_narration(mic, self, slide);
        }
    }

    /// Whether the Record view's chrome is on screen: its clicks are not clicks on the slide.
    #[allow(dead_code)]
    fn record_chrome(&self) -> bool {
        self.record && !self.recording_preview
    }

    /// The red Record button starts capture: restart the clocks and empty the take's buffers.
    pub(crate) fn begin_recording(&mut self, now: f64) {
        self.current_slide = self.state.slide;
        self.pending_departure = None;
        self.drained_departure = None;
        self.take_slide_ids.clear();
        self.take_slide_instances.clear();
        self.take_slide_mismatch = false;
        self.step_start = now;
        self.slide_start = now;
        self.step_end = now;
        self.show_start = now;
        self.last_move = now;
        self.record_paused_at = None;
        self.mic_tried = false;
        self.mic_error = None;
        self.capturing = true;
        self.take_sealed = false;
        self.take_save_failed = false;
        self.timings.clear();
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.mic_started_ms = None;
        self.ink_strokes.clear();
        self.laser_live.clear();
        // Delayed automatic starts count from the Record start, not from the slide entry.
        for (_, due, _, _, scheduled_at) in &mut self.pending_media {
            let delay = *due - *scheduled_at;
            *scheduled_at = now;
            *due = now + delay;
        }
    }

    /// Hold the slide clocks while the recording is paused, shifting them on resume.
    pub(crate) fn pause_recording(&mut self, now: f64) {
        self.capturing = false;
        if self.record_paused_at.is_none() {
            self.record_paused_at = Some(now);
            self.pause_slide = Some(self.state.slide);
            self.pause_entered = false;
        }
    }

    pub(crate) fn resume_recording(&mut self, now: f64) {
        let Some(at) = self.record_paused_at.take() else { return };
        self.capturing = true;
        let dt = (now - at).max(0.0);
        let moved = self.pause_entered || self.pause_slide.take().is_some_and(|held| held != self.state.slide);
        self.pause_entered = false;
        if moved {
            // Resuming on a revisited slide starts a new visit: earlier laser samples, ink and
            // narration belong to the previous visit and must not sit beside this visit's timing.
            self.laser_saved.retain(|(s, _)| *s != self.state.slide);
            self.recorded.retain(|(s, ..)| *s != self.state.slide);
            self.narration.retain(|(s, _, _)| *s != self.state.slide);
            self.step_start = now;
            self.slide_start = now;
        } else if dt.is_finite() {
            self.step_start += dt;
            self.slide_start += dt;
            self.step_end += dt;
        }
        if dt.is_finite() {
            self.pause_clock_offset += dt;
            self.show_start += dt;
            self.last_move += dt;
            // Pending automatic starts keep their remaining slide-start delay across the pause: a
            // start scheduled before the pause shifts by the whole pause, while one scheduled
            // during a paused navigation runs from the resumed slide's clock.
            let paused_at = at;
            for (_, due, _, _, scheduled_at) in &mut self.pending_media {
                if *scheduled_at <= paused_at {
                    *due += dt;
                } else {
                    *due = now + (*due - *scheduled_at);
                }
            }
        }
    }

    pub(crate) fn end_recording(&mut self) {
        self.capturing = false;
        self.record_paused_at = None;
        self.pause_slide = None;
        self.pause_entered = false;
    }

    pub(crate) fn clear_mic_start(&mut self) {
        self.mic_started_ms = None;
    }

    /// Leave a failed save's take stopped for retry: no live capture may resume until the
    /// presenter explicitly resumes recording.
    pub(crate) fn stop_take_capture(&mut self, now: f64) {
        let mut rec = std::mem::take(&mut self.record_view);
        rec.stop(self, now);
        self.record_view = rec;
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

    pub(crate) fn set_ink_color(&mut self, color: Rgba) {
        self.ink_color = color;
    }

    pub(crate) fn ink_color(&self) -> Rgba {
        self.ink_color
    }

    pub(crate) fn ink_active(&self) -> bool {
        self.ink_mode.draws()
    }

    /// Whether a stroke is visible on the slide (and so erasable): the recording buffer is
    /// emptied when a take is stashed on pause, but the stroke stays on screen until the next
    /// slide or a new take starts.
    pub(crate) fn has_ink(&self) -> bool {
        !self.strokes.is_empty()
    }

    pub(crate) fn stroke_count(&self) -> usize {
        self.strokes.len()
    }

    /// Remove the stroke under `at` (slide points) from the visible and recorded buffers.
    pub(crate) fn erase_stroke(&mut self, at: (f64, f64), _width: f64, _height: f64) -> bool {
        const RADIUS: f64 = 12.0;
        let segment_distance = |p: (f64, f64), a: (f64, f64), b: (f64, f64)| {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
            (p.0 - qx).hypot(p.1 - qy)
        };
        let hit = self.strokes.iter().position(|stroke| {
            let pts: Vec<(f64, f64)> = stroke.iter().map(|p| (p.x, p.y)).collect();
            pts.windows(2).any(|w| segment_distance(at, w[0], w[1]) <= RADIUS)
                || (pts.len() == 1 && (pts[0].0 - at.0).hypot(pts[0].1 - at.1) <= RADIUS)
        });
        let Some(index) = hit else { return false };
        self.strokes.remove(index);
        if index < self.stroke_styles.len() {
            self.stroke_styles.remove(index);
        }
        let id = if index < self.stroke_ids.len() { self.stroke_ids.remove(index) } else { None };
        if let Some(id) = id {
            self.ink_strokes.retain(|ink| ink.id != Some(id));
            self.recorded.retain(|(_, _, _, _, _, _, stroke_id)| *stroke_id != Some(id));
        }
        true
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
            let mut pts = Vec::new();
            for q in stroke.points.iter().take(4096) {
                let (x, y) = (q.x as f64 * w, q.y as f64 * h);
                if x.is_finite() && y.is_finite() {
                    pts.push((x, y));
                }
            }
            if pts.len() >= 2 {
                self.recorded.push((slide, pts, stroke.mode, stroke.color, stroke.width, stroke.at_ms.unwrap_or(at_ms), stroke.id));
            }
        }
    }

    fn stash_laser(&mut self, slide: usize, keep: bool) {
        let pts = std::mem::take(&mut self.laser_live);
        if keep && !pts.is_empty() {
            self.laser_saved.push((slide, pts));
        }
    }

    /// Sample live laser movement into the take while a recording is capturing.
    pub(crate) fn record_laser(&mut self, x: f64, y: f64, now: f64) {
        if !self.laser || !self.keeps_recording() || self.blank.is_some() || self.ended {
            return;
        }
        let t_ms = ((now - self.slide_start).max(0.0) * 1000.0) as u32;
        self.note_laser(x, y, t_ms);
    }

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
                // A step cut short by a click still sets off the media it holds.
                self.cue_media(doc, n, f64::INFINITY);
                self.step_end = now;
            }
            ShowAction::StepBack(_) => {
                self.media_clock = None;
                self.step_end = now;
            }
            ShowAction::Slide(i) => {
                let departing_ink = self.recording_preview.then_some(((now - self.slide_start).max(0.0) * 1000.0).min(f64::from(u32::MAX)) as u32);
                self.ended = false;
                if self.record_paused_at.is_some() {
                    self.pause_entered = true;
                }
                self.pending_media.clear();
                self.media_slide = None;
                let departing = self.current_slide;
                self.current_slide = i;
                let already_drained = self.drained_departure.take() == Some(departing);
                if self.keeps_recording() {
                    self.bind_take_slide(doc, i);
                }
                let same_slide_take = self.keeps_recording() && departing == i;
                if self.keeps_recording() && !same_slide_take {
                    // Entering a slide while recording starts a new visit: drop any earlier
                    // visit's laser trace, ink and narration so a final visit without new samples
                    // does not retain the old one. Stopped/paused navigation keeps the staged take.
                    self.laser_saved.retain(|(s, _)| *s != i);
                    self.recorded.retain(|(s, ..)| *s != i);
                    self.narration.retain(|(s, _, _)| *s != i);
                    self.timings.push((departing, now - self.slide_start));
                    if !already_drained {
                        self.pending_departure.get_or_insert(departing);
                    }
                    self.stash_ink(doc, departing, true, now);
                    self.stash_laser(departing, true);
                }
                // The next canvas pass has the current room and restores fit before painting.
                self.zoomed = false;
                self.zoom_arm = false;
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
                    Some(Transition { from, start: now, clock: None, primed: false, kind, option, dur, reverse })
                } else {
                    None
                };
                self.trans_ink = self.trans.as_ref().and(departing_ink);
                if !same_slide_take {
                    self.slide_start = now;
                    self.mic_started_ms = None;
                }
                self.step_start = now;
                self.step_end = now;
                self.media_clock = None;
                if !same_slide_take {
                    self.strokes.clear();
                    self.stroke_ids.clear();
                    self.stroke_styles.clear();
                }
                if self.preview_only {
                    return false;
                }
                self.after_enter(doc, now);
            }
            ShowAction::End => {
                self.ended = true;
                self.media_cues.clear();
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
        let Some(slide_id) = doc.slides.get(slide).map(|s| s.id) else { return };
        let cues = self.timeline(doc).media_cues(step, from, t);
        let effects: Vec<(ShapeId, String, SlideId)> = cues
            .iter()
            .filter_map(|e| doc.slides.get(slide).and_then(|s| s.animations.get(e.anim)).map(|a| (e.shape, a.effect.clone(), slide_id)))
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
        // A paused take holds its pending starts: their deadlines must not wake the show, or the
        // expired entry asks for a repaint on every pass until Resume.
        if self.record_paused_at.is_none() {
            for (_, due, ..) in &self.pending_media {
                consider(*due);
            }
        }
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
        // A paused take holds the animation clock too: an expired animation deadline cannot
        // advance the show while the recording is paused, so it must not keep waking it.
        if self.record_paused_at.is_none() {
            if self.state.playing {
                consider((now + 1.0 / 60.0).min(self.step_start + timeline.step_duration(self.state.step)));
            }
            if self.state.trigger_playing() {
                consider(now + 1.0 / 60.0);
            }
        }
        if !self.state.playing && self.trans.is_none() && self.record_paused_at.is_none() {
            let idle_from = self.step_end.max(self.slide_start);
            if !self.clock_navigation_held() {
                if self.autoplay && self.state.step < timeline.steps() {
                    consider(idle_from + AUTOPLAY_DELAY);
                }
                if !self.rehearse
                    && !self.ended
                    && let Some(after) = self.state.advance_after(doc, self.recording_preview)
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
        match self.hold {
            Some(t) if self.started => self.show_start + t,
            _ => now,
        }
    }

    /// The clock animation poses read at `now`: a paused recording holds the pose it paused on,
    /// and `resume_recording` shifts `step_start` by the pause length so it picks up from there.
    pub(crate) fn animation_now(&self, now: f64) -> f64 {
        self.record_paused_at.unwrap_or(now)
    }

    /// The clock triggered animations advance on: held while a recording is paused, and offset by
    /// every finished pause so triggers resume where they stopped instead of jumping ahead.
    pub(crate) fn trigger_now(&self, now: f64) -> f64 {
        self.animation_now(now) - self.pause_clock_offset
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

/// The most narration samples one take stages across all slides: twice the per-slide sample cap
/// (about 192 MB as f32, plus at most 128 MB of base64 while the take is saved). The per-slide cap
/// alone leaves a multi-slide take's sum unbounded, so saving it could exhaust process memory and
/// lose the only copy of the take; samples past this budget are cut like a per-slide overflow.
const MAX_TAKE_NARRATION_SAMPLES: usize = 2 * ((MAX_NARRATION_BYTES - 44) / 2);

fn narration_sample_cap() -> usize {
    (MAX_NARRATION_BYTES - 44) / 2
}

fn narration_room(rate: u32, kept: usize) -> usize {
    (rate as usize).saturating_mul(600).saturating_sub(kept).min(narration_sample_cap().saturating_sub(kept))
}

/// Samples a slide may hold: its own cap, limited to what the rest of the take leaves it.
fn narration_slide_cap(other_slides: usize) -> usize {
    narration_sample_cap().min(MAX_TAKE_NARRATION_SAMPLES.saturating_sub(other_slides))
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
    let max = max.min((rate as usize).saturating_mul(600));
    let cut = samples.len() > max;
    let samples = &samples[..samples.len().min(max)];
    let mut sum = 0.0f64;
    let mut n = 0u64;
    for s in samples {
        if s.is_finite() && *s != 0.0 {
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

/// Queue the clip a slide starts with on a hidden logic pass.
#[allow(dead_code)]
pub(crate) fn queue_entry_media(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    media::show_media(app, show, doc_uid, doc, now);
}

/// The same navigation hook for a section that holds the microphone rather than the app.
pub(crate) fn before_slide_change_with(mic: &mut MicSlot, show: &mut Show, action: &ShowAction) {
    if show.keeps_recording() && matches!(action, ShowAction::Slide(_)) {
        show.drain_pending_narration(mic.as_deref_mut());
        take_narration(mic.as_deref_mut(), show, show.current_slide);
        show.drained_departure = Some(show.current_slide);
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
    let latency_ms = mic.start_latency_ms();
    let (rate, samples) = mic.take();
    if samples.is_empty() || !(8_000..=192_000).contains(&rate) {
        return;
    }
    let started_ms = show.mic_started_ms.filter(|(s, _)| *s == slide).map(|(_, ms)| ms.saturating_add(latency_ms));
    let prefix = started_ms.map_or(0, |ms| (u64::from(rate) * u64::from(ms) / 1000) as usize);
    let other: usize = show.narration.iter().filter(|(i, _, _)| *i != slide).map(|(_, _, kept)| kept.len()).sum();
    let slide_cap = narration_slide_cap(other);
    match show.narration.iter_mut().find(|(i, _, _)| *i == slide) {
        Some((_, take_rate, kept)) if *take_rate == rate => {
            if let Some(prefix) = started_ms.map(|ms| (u64::from(rate) * u64::from(ms) / 1000) as usize)
                && kept.len() < prefix
            {
                let gap = prefix - kept.len();
                kept.extend(std::iter::repeat_n(0.0, gap.min(slide_cap.saturating_sub(kept.len()))));
            }
            let room = narration_room(rate, kept.len()).min(slide_cap.saturating_sub(kept.len()));
            if samples.len() > room {
                show.narration_cut = true;
            }
            kept.extend(samples.into_iter().take(room));
        }
        Some(entry) => {
            let mut next = vec![0.0; prefix.min(slide_cap)];
            if !entry.2.is_empty() || prefix + samples.len() > slide_cap {
                show.narration_cut = true;
            }
            next.extend(samples.into_iter().take(slide_cap.saturating_sub(next.len())));
            *entry = (slide, rate, next);
        }
        None => {
            let mut next = vec![0.0; prefix.min(slide_cap)];
            if prefix + samples.len() > slide_cap {
                show.narration_cut = true;
            }
            next.extend(samples.into_iter().take(slide_cap.saturating_sub(next.len())));
            show.narration.push((slide, rate, next));
        }
    }
}

/// Drain delayed automatic clips during hidden show playback.
pub(crate) fn run_pending_media_hidden(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    media::run_pending_media(app, show, doc_uid, doc, now);
    media::run_media_cues(app, show, doc_uid, doc);
}

/// Whether every slide the staged take writes to still holds the identity it was recorded on.
fn take_slides_match(show: &Show, doc: &Presentation) -> bool {
    if show.take_slide_mismatch {
        return false;
    }
    if show.take_slide_ids.iter().any(|(i, id)| doc.slides.get(*i).map(|s| s.id) != Some(*id)) {
        return false;
    }
    if show.take_slide_instances.iter().any(|(i, instance)| doc.slides.get(*i).map(|current| current.instance) != Some(*instance)) {
        return false;
    }
    let validate_current = show.rehearse || show.record_view.status == record::RecordStatus::Recording;
    let recorded = show
        .timings
        .iter()
        .map(|(i, _)| *i)
        .chain(show.recorded.iter().map(|(i, ..)| *i))
        .chain(show.narration.iter().map(|(i, ..)| *i))
        .chain(show.laser_saved.iter().map(|(i, _)| *i))
        .chain(validate_current.then_some(show.current_slide));
    recorded.into_iter().all(|i| {
        let expected = show.take_slide_ids.get(&i).copied().or(show.take_slides.get(i).copied());
        doc.slides.get(i).map(|s| s.id) == expected
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TakeSave {
    Saved,
    Failed,
    Discarded,
}

/// Run the take's commands against the deck it belongs to, switching the active view only for
/// the batch and restoring it afterwards. Returns the per-command failures.
fn run_take_commands(app: &mut SlideApp, owner_idx: usize, commands: Vec<serde_json::Value>) -> Vec<String> {
    if commands.is_empty() {
        return vec![];
    }
    if commands.len() > 10_000 {
        return vec!["the take is larger than the 10,000-command batch limit".to_string()];
    }
    let previous_active = app.session.active_index();
    if previous_active != Some(owner_idx) {
        app.session.set_active(owner_idx);
    }
    // Close a live pointer interaction into its own undo step first, so the batch pushes its
    // own undo entry and a failed batch can be rolled back without touching the earlier edit.
    app.session.finalize_interaction();
    let before = app.session.documents().get(owner_idx).map(|d| d.doc.clone());
    let failed = match app.run("edit.batch", json!({"commands": commands})) {
        Ok(v) => {
            v.get("failed").and_then(|f| f.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
        }
        Err(e) => vec![e],
    };
    if !failed.is_empty()
        && let Some(before) = before
        && app.session.documents().get(owner_idx).is_some_and(|d| !std::sync::Arc::ptr_eq(&before, &d.doc))
        && app.session.active().and_then(|d| d.history.undo.last()).is_some_and(|e| std::sync::Arc::ptr_eq(&e.doc, &before))
    {
        // The batch pushed its own undo entry: revert the partial replacement and drop the
        // redo copy so the uncommitted partial take cannot be replayed by Redo.
        let _ = app.run("edit.undo", json!({}));
        if let Some(st) = app.session.active_mut() {
            st.history.redo.clear();
        }
    }
    if let Some(prev) = previous_active.filter(|i| *i < app.session.documents().len() && Some(*i) != Some(owner_idx)) {
        app.session.set_active(prev);
    }
    failed
}

/// Merge a slide's saved laser segments into one trace: a pause/resume continues the same
/// clock and appends, while a revisit restarts the clock and keeps only the final visit (matching
/// the final-visit timing policy), capped at the engine's 4096 samples.
fn merged_lasers(show: &Show) -> std::collections::BTreeMap<usize, Vec<(f64, f64, u32)>> {
    let mut lasers: std::collections::BTreeMap<usize, Vec<(f64, f64, u32)>> = std::collections::BTreeMap::new();
    for (i, pts) in &show.laser_saved {
        let entry = lasers.entry(*i).or_default();
        for point in pts {
            if entry.len() < 4096 {
                entry.push(*point);
            }
        }
    }
    lasers
}

/// Write the take's timings, narration, ink and laser into the deck it was recorded in as one
/// undo step. A take belongs to the document the show started on: a closed document rejects it
/// instead of writing into whichever presentation is active now.
pub(crate) fn save_take(app: &mut SlideApp, show: &mut Show, now: f64) -> TakeSave {
    if !(show.rehearse || (show.record && show.record_view.captured)) {
        return TakeSave::Saved;
    }
    let owner_idx = if show.doc_uid != 0 { app.session.documents().iter().position(|d| d.uid == show.doc_uid) } else { app.session.active_index() };
    let Some(owner_idx) = owner_idx else {
        if show.mic_tried {
            app.stop_mic();
        }
        show.take_save_failed = true;
        app.set_status("Recording not saved: the presentation it was recorded in is closed.");
        return TakeSave::Failed;
    };
    let doc = app.session.documents()[owner_idx].doc.clone();
    if !take_slides_match(show, &doc) {
        if show.mic_tried {
            app.stop_mic();
        }
        show.record_view.captured = false;
        show.take_sealed = false;
        show.take_save_failed = false;
        show.mic_ok = false;
        app.set_status("Recording discarded: the slides changed during the take.");
        return TakeSave::Discarded;
    }
    if !show.take_sealed {
        show.drain_pending_narration(app.services.mic.as_deref_mut());
        let live = show.rehearse || show.record_view.status == record::RecordStatus::Recording;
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
        show.mic_ok = false;
        show.stash_ink(&doc, show.state.slide, live, now);
        show.stash_laser(show.state.slide, live);
        if live {
            show.timings.push((show.state.slide, now - show.slide_start));
        }
        show.take_sealed = true;
    }
    let mut commands: Vec<serde_json::Value> = Vec::new();
    let narration_ready: std::collections::HashSet<usize> =
        show.narration.iter().filter_map(|(i, rate, samples)| narration_wav(*rate, samples).map(|_| *i)).collect();
    if show.record {
        let mut touched: Vec<usize> = show.timings.iter().map(|(i, _)| *i).collect();
        touched.extend(show.recorded.iter().map(|(i, ..)| *i));
        touched.extend(show.narration.iter().map(|(i, ..)| *i));
        touched.extend(show.laser_saved.iter().map(|(i, _)| *i));
        touched.sort_unstable();
        touched.dedup();
        for i in touched {
            commands.push(json!({"id": "show.clearRecording", "params": {
                "scope": "current", "index": i, "cameo": false, "narration": narration_ready.contains(&i)
            }}));
        }
    }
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
        for (i, pts, mode, color, width, at_ms, _) in &show.recorded {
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
        let lc = doc.show.laser_color;
        for (i, pts) in merged_lasers(show) {
            let points: Vec<_> = pts.iter().map(|(x, y, t)| json!([x, y, t])).collect();
            commands.push(json!({"id": "show.laser", "params": {"index": i, "points": points, "color": [lc.r, lc.g, lc.b]}}));
        }
        commands.push(json!({"id": "show.setup", "params": {"useTimings": true}}));
    }
    let failed = run_take_commands(app, owner_idx, commands);
    if !failed.is_empty() {
        show.take_save_failed = true;
        show.take_sealed = false;
        show.mic_ok = false;
        show.mic_tried = false;
    } else {
        show.take_sealed = false;
        show.take_save_failed = false;
    }
    if show.record {
        if !failed.is_empty() {
            app.set_status(format!("Recording not saved; the take is still open ({})", failed[0]));
        } else {
            let limit = if cut == 0 && !show.narration_cut {
                None
            } else {
                let slides = cut.max(usize::from(show.narration_cut));
                Some(format!("the narration on {slides} slide{} was cut short", if slides == 1 { "" } else { "s" }))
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
        app.set_status(format!("Slide timings not saved; the take is still open ({})", failed[0]));
    }
    if failed.is_empty() { TakeSave::Saved } else { TakeSave::Failed }
}

/// Whether a clip's autoplay applies with the show's narration policy.
pub(crate) fn play_on_enter(clip: &deckcraft_model::MediaClip, without_narration: bool) -> bool {
    clip.autoplay && !(clip.narration && without_narration)
}
