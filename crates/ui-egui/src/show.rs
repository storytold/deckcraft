//! Slide Show: full-screen playback with transitions and animations (`deckcraft-anim`),
//! keyboard/mouse navigation, pen, black/white screens, See All Slides, zoom, presenter view
//! and rehearsed timings.

use craft::behavior::canvas::zoom as view_zoom;
use craft::behavior::kurbo::{Point, Size};
use deckcraft_anim::{Click, HitShape, Layer, LinkJump, ShowAction, ShowState, Source, StepStamp, Timeline, TriggerPlay};
use deckcraft_color::Rgba;
use deckcraft_media::MicIn;
use deckcraft_model::text::Hyperlink;
use deckcraft_model::{Presentation, ShapeId, Slide, SlideId};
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

/// A live pen stroke: the points drawn and whether a take was capturing when each was collected.
#[derive(Clone, Debug)]
pub(crate) struct LiveStroke {
    pub points: Vec<Point>,
    pub in_take: Vec<bool>,
    /// Slide-relative milliseconds at which each point was collected.
    pub at_ms: Vec<u32>,
    /// How many points have already been converted into the take's ink buffer by a flush before
    /// a slide change or save, so a later release cannot save the same run twice.
    pub recorded: usize,
    /// The ink tool, colour and width (in slide points) selected when the stroke began.
    pub mode: InkMode,
    pub color: Rgba,
    pub width: f64,
}

/// The ink tool, colour and width (in slide points) a stroke is rendered and saved with.
#[derive(Clone, Copy, Debug)]
struct InkStyle {
    mode: InkMode,
    color: Rgba,
    width: f64,
}

/// A slide a take recorded into: its id and the in-memory instance that tells the slide it was
/// drawn on from a replacement that later reuses the same id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecordedSlide {
    pub id: SlideId,
    pub instance: u64,
}

impl RecordedSlide {
    pub(crate) fn of(slide: &std::sync::Arc<Slide>) -> Self {
        RecordedSlide { id: slide.id, instance: slide.instance_id() }
    }

    /// Resolve a slide id in `doc` to the slide it currently names.
    #[cfg(test)]
    pub(crate) fn from_id(doc: &Presentation, id: SlideId) -> Option<Self> {
        doc.slide_index(id).map(|i| RecordedSlide::of(&doc.slides[i]))
    }

    /// The slide's index in `doc`, only while it is still the same instance that was recorded.
    fn index_in(self, doc: &Presentation) -> Option<usize> {
        let index = doc.slide_index(self.id)?;
        (doc.slides[index].instance_id() == self.instance).then_some(index)
    }
}

/// One captured pen stroke for a recorded take.
#[derive(Clone, Debug)]
struct RecordedStroke {
    slide: RecordedSlide,
    /// The slide visit that produced the stroke. A later visit of the same slide replaces the
    /// earlier one, so the saved ink layer holds a single visit's strokes.
    visit: u64,
    points: Vec<(f64, f64)>,
    mode: InkMode,
    color: Rgba,
    width: f64,
    at_ms: u32,
}

/// A slide's laser trace recorded in one visit.
#[derive(Clone, Debug)]
struct RecordedLaser {
    slide: RecordedSlide,
    visit: u64,
    points: Vec<(f64, f64, u32)>,
}

pub(crate) type MicSlot = Option<Box<dyn MicIn>>;

use crate::SlideApp;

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
    /// Whether `presenter` has been resolved from `presenter_start` on a visible pass.
    presenter_resolved: bool,
    /// Native presenter identity for capture requests while its body is open.
    pub(crate) presenter_viewport: Option<egui::ViewportId>,
    remote_images: crate::presenter::DeltaCache,
    /// A control-requested logical time; wall-clock wakeups cannot advance it.
    hold: Option<f64>,

    /// Monotonic identity of this show instance. Starting a show again (even at the same slide
    /// and step) is a new instance, so a queued click cannot cross an ABA transition.
    pub(crate) instance: u64,
    /// The document this show belongs to: a recording is saved into the deck it was made in,
    /// never into whichever presentation happens to be active when the show ends.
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
    /// The take's capture has already been finalized (last timing sampled, mic drained, ink and
    /// laser stashed) even when saving was refused and the buffers await a retry.
    capture_finalized: bool,
    /// When a recording pause started; the show clock is shifted by the pause length.
    record_paused_at: Option<f64>,
    /// The slide the take was held on, so a slide opened while held starts its clock at resume.
    pause_slide: Option<usize>,
    /// The slide visit the take was held on, so returning to the same slide during a pause still
    /// counts as a new visit on resume.
    pause_visit: Option<u64>,
    /// The frame clock of the last drawn pass, used to date the take's last slide.
    pub(crate) last_now: f64,
    /// Why the microphone stopped on its own during the take: the current device error, cleared by
    /// a successful retry.
    pub(crate) mic_error: Option<String>,
    /// The first microphone failure of the take, kept across retries so saving reports that speech
    /// during the interruption was not captured. Cleared only when a new take starts.
    pub(crate) mic_take_error: Option<String>,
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
    strokes: Vec<LiveStroke>,
    /// The ink tool selected for the show or the recording toolbar.
    ink_mode: InkMode,
    /// The colour the pen and highlighter draw with.
    ink_color: Rgba,
    /// The pen's width in slide points; the highlighter scales this by three.
    #[allow(dead_code)]
    ink_width: f64,
    /// Ink with tool, colour and timestamp, kept for a recorded take.
    ink_strokes: Vec<InkStroke>,
    /// The slide the show is displaying, by identity. Captured material is stored against it and
    /// resolved to the writer's current order when the take is saved: a slide moved during the
    /// show keeps its own recording instead of lending it to the new occupant of its index.
    slide: Option<RecordedSlide>,
    /// Pen strokes kept while recording, in slide points with the time drawn.
    recorded: Vec<RecordedStroke>,
    /// Laser samples on the current slide, and the traces saved with a take: slide identity, the
    /// slide visit that produced the trace, and its samples.
    laser_live: Vec<(f64, f64, u32)>,
    laser_saved: Vec<RecordedLaser>,
    /// Raw narration samples by slide visit, encoded once when the take is saved.
    narration: Vec<NarrationTake>,
    narration_cut: bool,
    /// Increments whenever the show enters a slide, so a later visit replaces that slide's earlier
    /// narration instead of appending to it at the wrong offset.
    slide_visit: u64,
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
    timings: Vec<(RecordedSlide, f64)>,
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
    /// Whether the take's pause is holding the show's own media, and the show-owned voices it
    /// stopped. The resume restarts exactly those, so a clip the presenter had paused stays
    /// paused.
    take_media_held: bool,
    take_media_paused: Vec<ShapeId>,
    pub(crate) pending_media: Vec<(ShapeId, f64)>,
    /// Hidden-logic time anchor: the last visible egui time and the monotonic instant of that
    /// visible frame. `run_logic` does not refresh `InputState::time`, so this lets a hidden show
    /// keep playing from wall time without a draw.
    hidden_anchor: Option<(f64, web_time::Instant)>,
    /// Whether the show has been advancing on hidden logic since its last visible frame.
    hidden: bool,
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
    /// Recorded-ink reveal cutoff in a recording preview (None keeps every stroke, as thumbnails do).
    ink_until_ms: Option<u32>,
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
    /// The departing slide's recorded-ink reveal cutoff when the transition began (None outside
    /// a recording preview): its outgoing image keeps the strokes that were visible before leaving.
    from_ink_until_ms: Option<u32>,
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
            presenter_resolved: false,
            presenter_viewport: None,
            remote_images: Default::default(),
            hold: None,
            instance: 0,
            slide: doc.slides.get(from).map(RecordedSlide::of),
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
            capture_finalized: false,
            doc_uid: None,
            record_paused_at: None,
            pause_slide: None,
            pause_visit: None,
            last_now: 0.0,
            mic_error: None,
            mic_take_error: None,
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
            ink_color: doc.show.pen_color,
            ink_width: 2.25,
            ink_strokes: vec![],
            recorded: vec![],
            laser_live: vec![],
            laser_saved: vec![],
            narration: vec![],
            narration_cut: false,
            slide_visit: 0,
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
            take_media_held: false,
            take_media_paused: vec![],
            hidden_anchor: None,
            hidden: false,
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
            Some(Transition { from, from_ink_until_ms: None, start: now, clock: None, primed: false, kind, option, dur, reverse: false })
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
        self.hidden = false;
    }

    /// The time a take ends at: the last drawn frame while the show is visible, or the advanced
    /// hidden clock when hidden logic has been driving it. Both `show.end` paths share this rule.
    pub(crate) fn end_time_at(&self, now: web_time::Instant) -> f64 {
        if self.hold.is_some() {
            self.clock(self.last_now)
        } else if self.hidden {
            self.hidden_logic_time(self.last_now, now)
        } else {
            self.last_now
        }
    }

    pub(crate) fn end_time(&self) -> f64 {
        self.end_time_at(web_time::Instant::now())
    }

    /// Whether hidden logic is running a show that has already passed its first visible frame.
    pub(crate) fn hidden_started(&self) -> bool {
        self.started
    }

    /// Advance the show's own clocks and automatic steps on a hidden logic pass. Drawing is a
    /// separate concern, so a minimized show keeps playing instead of inventing a pause policy.
    /// Returns false when the show should close (preview ended).
    pub(crate) fn advance_hidden(&mut self, doc: &Presentation, now: f64, mic: &mut MicSlot) -> bool {
        self.hidden = true;
        let now = self.clock(now);
        let playback = self.playback_time(now);
        self.tick_triggers(doc, playback);
        self.expire_goto(now);
        if self.trans.is_some() && !self.transition_active(playback) {
            self.trans = None;
        }
        let mut actions = Vec::new();
        let mut keep = self.queue_clock_actions(doc, now, &mut actions);
        for action in actions {
            if !self.apply_with_mic(action, doc, now, mic) {
                keep = false;
            }
        }
        if self.state.playing {
            let step = self.state.step;
            self.cue_media(doc, step, playback - self.step_start);
        }
        keep
    }

    /// The time animation and auto-advance clocks read: a recording pause holds them where they
    /// were when the take was paused, while the pause length is still measured from real time.
    fn playback_time(&self, now: f64) -> f64 {
        let now = self.clock(now);
        match self.record_paused_at {
            Some(at) => now.min(at),
            None => now,
        }
    }

    /// Queue the step/auto-advance actions for `now`. Shared by the visible UI pass and the
    /// hidden logic tick so both read the same clock. Returns false when a preview should close.
    fn queue_clock_actions(&mut self, doc: &Presentation, now: f64, actions: &mut Vec<ShowAction>) -> bool {
        let now = self.playback_time(now);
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
        let playing = self.transition_active(now);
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
    /// Whether this show keeps timings, narration, ink and laser: a rehearsal or a live take,
    /// until its capture has been finalized for saving (including a refused take awaiting retry).
    fn keeps_recording(&self) -> bool {
        if self.recording_preview || self.capture_finalized {
            return false;
        }

        self.rehearse || (self.record && self.capturing)
    }

    /// Whether a point collected now belongs to the take's ink.
    pub(crate) fn captures_ink(&self) -> bool {
        self.record && self.capturing && !self.recording_preview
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
        self.step_start = now;
        self.slide_start = now;
        self.step_end = now;
        self.show_start = now;
        self.last_move = now;
        self.record_paused_at = None;
        self.mic_tried = false;
        self.mic_ok = false;
        self.mic_error = None;
        self.mic_take_error = None;
        self.capturing = true;
        self.capture_finalized = false;
        self.timings.clear();
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.slide_visit = self.slide_visit.wrapping_add(1);
        self.ink_strokes.clear();
        self.laser_live.clear();
        self.take_media_held = false;
        self.take_media_paused.clear();
        // A pen drag that spans a stop and a restart belongs to the old take up to the stop: clear
        // the captured flags so only points collected after the restart join the new take.
        for stroke in &mut self.strokes {
            stroke.in_take.fill(false);
        }
    }

    /// Drop a retained take's buffers on an explicit discard, leaving nothing to save or retry.
    pub(crate) fn discard_take(&mut self) {
        self.end_recording();
        self.rehearse = false;
        self.capture_finalized = false;
        self.mic_tried = false;
        self.mic_ok = false;
        self.mic_error = None;
        self.mic_take_error = None;
        self.timings.clear();
        self.recorded.clear();
        self.laser_saved.clear();
        self.narration.clear();
        self.narration_cut = false;
        self.ink_strokes.clear();
        self.laser_live.clear();
    }

    /// Open the microphone for a take through the shared recording lifecycle. `mic_tried` keeps
    /// a failed start from retrying every frame; the user's toggle resets it.
    pub(crate) fn open_mic(&mut self, mic: Option<&mut (dyn MicIn + 'static)>) {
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
                self.mic_error = None;
            }
            Err(e) => self.note_mic_failure(e),
        }
    }

    /// Record a microphone failure during the take: `mic_error` is the current device error, while
    /// `mic_take_error` keeps the take's first failure across retries so saving warns that speech
    /// during the interruption was not captured.
    pub(crate) fn note_mic_failure(&mut self, error: String) {
        if self.mic_take_error.is_none() {
            self.mic_take_error = Some(error.clone());
        }
        self.mic_error = Some(error);
    }

    /// Stop the microphone and mark it not recording; a pause, stop or user toggle ends the take's
    /// narration capture without discarding the samples already taken.
    pub(crate) fn close_mic(&mut self, mic: Option<&mut (dyn MicIn + 'static)>) {
        if let Some(mic) = mic {
            mic.stop();
        }
        self.mic_ok = false;
    }

    /// Close the current capture segment: drain the microphone into the take, stash ink and
    /// laser, and record the slide timing. Shared by the visible Record shell and the control
    /// channel so a hidden window finalizes the take at the same instant.
    pub(crate) fn finalize_take_segment(&mut self, app: &mut SlideApp, doc: &Presentation, now: f64) {
        if self.mic_tried
            && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
        {
            self.note_mic_failure(e);
        }
        take_narration(app.services.mic.as_deref_mut(), self, now);
        app.stop_mic();
        self.mic_ok = false;
        self.stash_ink(doc, now);
        self.stash_laser(doc, true);
        self.end_take_timing(now);
    }

    /// Hold the slide clocks while the recording is paused, shifting them on resume.
    pub(crate) fn pause_recording(&mut self, now: f64) {
        self.capturing = false;
        if self.record_paused_at.is_none() {
            self.record_paused_at = Some(now);
            self.pause_slide = Some(self.state.slide);
            self.pause_visit = Some(self.slide_visit);
        }
    }

    /// Whether the transition is still active at `at`, using its rendered clock once initialized.
    fn transition_active(&self, at: f64) -> bool {
        self.trans.as_ref().is_some_and(|trans| at < trans.clock.unwrap_or(trans.start) + trans.dur.max(0.01))
    }

    /// The transition's elapsed time at `playback`, or `None` when it no longer needs time.
    fn transition_elapsed(&self, playback: f64) -> Option<f64> {
        if !self.transition_active(playback) {
            return None;
        }
        let trans = self.trans.as_ref()?;
        let dur = trans.dur.max(0.01);
        Some(trans.clock.map_or(0.0, |clock| (playback - clock).clamp(0.0, dur)))
    }

    /// If the entry animation was waiting for the transition's scheduled end, move it to the
    /// rendered clock's end once the first visible frame has started that clock.
    fn sync_entry_after_transition(&mut self, previous_end: Option<f64>) {
        let Some(previous_end) = previous_end else { return };
        let Some(new_end) = self.trans.as_ref().and_then(|trans| trans.clock.map(|clock| clock + trans.dur)) else { return };
        if (self.step_start - previous_end).abs() < 1e-9 && (self.step_start - new_end).abs() > 1e-9 {
            self.step_start = new_end;
        }
    }

    /// Advance a visible transition frame: sync the entry animation when the render clock starts,
    /// and clear the retained transition once its rendered duration is complete.
    fn advance_transition_frame(&mut self, now: f64) -> Option<f64> {
        let previous_end = self.trans.as_ref().map(|trans| trans.start + trans.dur);
        let p = self.trans.as_mut()?.progress(now);
        if p >= 1.0 {
            self.trans = None;
            return None;
        }
        self.sync_entry_after_transition(previous_end);
        Some(p)
    }

    /// Shift the transition's scheduling origin and initialized rendering clock together.
    fn shift_transition(&mut self, shift: f64) {
        if let Some(trans) = self.trans.as_mut() {
            trans.start += shift;
            if let Some(clock) = trans.clock.as_mut() {
                *clock += shift;
            }
        }
    }

    /// Rebase a transition on a new slide clock at `now`, preserving its held elapsed progress.
    fn rebase_moved_transition(&mut self, now: f64, elapsed: f64) {
        if let Some(trans) = self.trans.as_mut() {
            let base = now - elapsed;
            trans.start = base;
            if trans.clock.is_some() {
                trans.clock = Some(base);
            }
        }
    }

    pub(crate) fn resume_recording(&mut self, now: f64) {
        let held = self.playback_time(now);
        let Some(at) = self.record_paused_at.take() else { return };
        self.capturing = true;
        let dt = (now - at).max(0.0);
        let moved_slide = self.pause_slide.take().is_some_and(|held| held != self.state.slide);
        let moved_visit = self.pause_visit.take().is_some_and(|visit| visit != self.slide_visit);
        let moved = moved_slide || moved_visit;
        if moved {
            let delay = (self.step_start - self.slide_start).max(0.0);
            if let Some(elapsed) = self.transition_elapsed(held) {
                self.rebase_moved_transition(now, elapsed);
                self.step_start = now + (delay - elapsed).max(0.0);
            } else {
                self.trans = None;
                self.step_start = now;
            }
            self.slide_start = now;
            // The slide entered while paused starts its entry media and delayed starts fresh on
            // resume: clearing `media_slide` makes the next dispatch re-run `show_media` against
            // the resumed clock instead of deleting the new slide's pending starts.
            self.media_slide = None;
            // Moving while paused entered a fresh visit; its capture resumes now, so any earlier
            // visit's pending narration must not be saved under this visit's timing.
            if self.record
                && let Some(slide) = self.slide
            {
                let visit = self.slide_visit;
                self.narration.retain(|n| n.slide.id != slide.id || n.visit == visit);
                // The ink of the visit the pause superseded is replaced, not duplicated.
                self.recorded.retain(|s| s.slide.id != slide.id || s.visit == visit);
            }
        } else if dt.is_finite() {
            if self.transition_elapsed(held).is_some() {
                self.shift_transition(dt);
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
        if dt.is_finite() {
            self.show_start += dt;
            self.last_move += dt;
        }
        self.state.reset_trigger_clock(now);
    }

    /// Stop after a paused take: rebase the trigger clock so the held pause is not added to a
    /// running triggered animation on the next tick, preserving its elapsed time.
    pub(crate) fn stop_recording_at(&mut self, now: f64) {
        let held = self.playback_time(now);
        if let Some(at) = self.record_paused_at.take() {
            let dt = (now - at).max(0.0);
            let moved_slide = self.pause_slide.take().is_some_and(|held| held != self.state.slide);
            let moved_visit = self.pause_visit.take().is_some_and(|visit| visit != self.slide_visit);
            if moved_slide || moved_visit {
                // A slide entered during the pause already has its origins on the new slide:
                // rebase them to the Stop instant and rebuild its delayed media instead of
                // shifting them by the whole pause as well. A transition still active in the
                // held playback keeps its progress and animation alignment; a skipped or
                // finished transition no longer delays the animation.
                let delay = (self.step_start - self.slide_start).max(0.0);
                if let Some(elapsed) = self.transition_elapsed(held) {
                    self.rebase_moved_transition(now, elapsed);
                    self.step_start = now + (delay - elapsed).max(0.0);
                } else {
                    self.trans = None;
                    self.step_start = now;
                }
                self.slide_start = now;
                self.step_end = now;
                self.media_slide = None;
                self.pending_media.clear();
            } else if dt.is_finite() {
                // Stop leaves the release holding the held clock: shift playback origins past the
                // pause so the next tick does not complete running animations or overdue media.
                if self.transition_elapsed(held).is_some() {
                    self.shift_transition(dt);
                } else {
                    self.trans = None;
                }
                self.step_start += dt;
                self.slide_start += dt;
                self.step_end += dt;
                for (_, due) in &mut self.pending_media {
                    *due += dt;
                }
            }
            if dt.is_finite() {
                self.show_start += dt;
                self.last_move += dt;
            }
            self.state.reset_trigger_clock(now);
            self.record_paused_at = None;
        }
        self.end_recording();
    }

    pub(crate) fn end_recording(&mut self) {
        self.capturing = false;
        self.record_paused_at = None;
        self.pause_slide = None;
        self.pause_visit = None;
    }

    pub(crate) fn end_take_timing(&mut self, now: f64) {
        let secs = now - self.slide_start;
        if let Some(slide) = self.slide
            && secs.is_finite()
            && secs >= 0.0
        {
            self.timings.push((slide, secs));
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

    /// Apply an action after draining the microphone when it moves to another slide. A step
    /// advance that stays on the same slide keeps the slide's microphone buffer and its mark.
    pub(crate) fn apply_with_mic(&mut self, action: ShowAction, doc: &Presentation, now: f64, mic: &mut MicSlot) -> bool {
        if self.keeps_recording() && matches!(action, ShowAction::Slide(_)) {
            take_narration(mic.as_deref_mut(), self, now);
        }
        self.apply(action, doc, now)
    }

    /// The slide the show is displaying, by id.
    pub(crate) fn slide_id(&self) -> Option<SlideId> {
        self.slide.map(|slide| slide.id)
    }

    /// The slide the show is on, including the in-memory instance that a take records against.
    pub(crate) fn current_slide(&self, doc: &Presentation) -> Option<RecordedSlide> {
        self.slide.or_else(|| doc.slides.get(self.state.slide).map(RecordedSlide::of))
    }

    /// Remember a completed pen stroke for the recording: normalized slide coordinates, the live
    /// tool/colour/width and its slide time. Paused strokes stay out of the take.
    #[cfg(test)]
    pub(crate) fn record_ink(&mut self, doc: &Presentation, points: &[Point], now: f64) {
        let in_take = self.captures_ink();
        let at_ms = self.ink_at_ms(now);
        let style = InkStyle { mode: self.ink_mode, color: self.ink_color, width: self.ink_width * self.ink_mode.width_scale() };
        self.push_ink_stroke(doc, points, in_take, at_ms, style);
    }

    /// Slide-relative milliseconds at `now` for a freshly collected ink point.
    pub(crate) fn ink_at_ms(&self, now: f64) -> u32 {
        (((self.clock(now) - self.slide_start).max(0.0)) * 1000.0) as u32
    }

    fn push_ink_stroke(&mut self, doc: &Presentation, points: &[Point], in_take: bool, at_ms: u32, style: InkStyle) {
        let (w, h) = (doc.slide_size.width, doc.slide_size.height);
        if !style.mode.draws() || !(w > 0.0 && h > 0.0) || points.len() < 2 {
            return;
        }
        let mut norm = Vec::with_capacity(points.len());
        for p in points {
            let (x, y) = (p.x / w, p.y / h);
            if x.is_finite() && y.is_finite() {
                norm.push(pos2(x as f32, y as f32));
            }
        }
        if norm.len() < 2 {
            return;
        }
        self.ink_strokes.push(InkStroke { points: norm, mode: style.mode, color: style.color, width: style.width, at_ms: Some(at_ms), in_take });
    }

    /// Anchor the show's clocks and slide entry now, before capture starts without a rendered
    /// pass (a synchronous control start). Ordinary playback still enters on its first frame.
    pub(crate) fn start_now(&mut self, doc: &Presentation, now: f64) {
        if self.started {
            return;
        }
        self.started = true;
        self.slide = doc.slides.get(self.state.slide).map(RecordedSlide::of);
        self.slide_start = now;
        self.step_start = now;
        self.step_end = now;
        self.show_start = now;
        self.timer = PresenterTimer::start(now);
        self.last_move = now;
        // Anchor the hidden logical clock to the startup instant, and let end_time() advance
        // from it until the first visible pass re-anchors.
        self.last_now = now;
        self.hidden_anchor = Some((now, web_time::Instant::now()));
        self.hidden = true;
        self.after_enter(doc, now);
    }

    /// Record the captured runs of `stroke` starting at point `from` and return how many points
    /// are now consumed. Runs already flushed are skipped, so a later release or flush only
    /// picks up points added since and never saves the same run twice.
    fn record_live_stroke_from(&mut self, doc: &Presentation, stroke: &LiveStroke, from: usize, now: f64) -> usize {
        let n = stroke.points.len();
        let mut start = None;
        for i in from.min(n)..=n {
            let captured = stroke.in_take.get(i).copied().unwrap_or(false);
            match (start, captured) {
                (None, true) => start = Some(i),
                (Some(at), false) => {
                    if i - at >= 2 {
                        let at_ms = stroke.at_ms.get(at).copied().unwrap_or_else(|| self.ink_at_ms(now));
                        let style = InkStyle { mode: stroke.mode, color: stroke.color, width: stroke.width };
                        self.push_ink_stroke(doc, &stroke.points[at..i], true, at_ms, style);
                    }
                    start = None;
                }
                _ => {}
            }
        }
        n
    }

    /// Record the parts of a live stroke collected while a take was capturing, splitting at
    /// capture changes so points drawn while paused stay out and captured points survive a later
    /// pause before release. Points already flushed are skipped.
    pub(crate) fn record_live_stroke(&mut self, doc: &Presentation, stroke: &LiveStroke, now: f64) {
        let from = stroke.recorded;
        self.record_live_stroke_from(doc, stroke, from, now);
    }

    /// Convert the captured part of a pen drag still in progress into the take's ink buffer
    /// before navigation or saving clears or consumes it, marking those points consumed so a
    /// later release cannot save them twice. Uncaptured points stay out.
    fn flush_live_ink(&mut self, doc: &Presentation, now: f64) {
        for i in 0..self.strokes.len() {
            let Some(stroke) = self.strokes.get(i).cloned() else { continue };
            let from = stroke.recorded.min(stroke.points.len());
            if from >= stroke.points.len() {
                continue;
            }
            let consumed = self.record_live_stroke_from(doc, &stroke, from, now);
            if let Some(current) = self.strokes.get_mut(i) {
                current.recorded = consumed;
            }
        }
    }

    /// Move the pen's strokes into the recording, in slide points. Always clears live ink. Whether
    /// a stroke joined the take is its recorded membership, not the current capture status, so a
    /// stroke captured before a pause is saved even if released while paused.
    fn stash_ink(&mut self, doc: &Presentation, now: f64) {
        let at_ms = ((now - self.slide_start).max(0.0) * 1000.0) as u32;
        let strokes = std::mem::take(&mut self.ink_strokes);
        let (w, h) = (doc.slide_size.width, doc.slide_size.height);
        let Some(slide) = self.slide.or_else(|| doc.slides.get(self.state.slide).map(RecordedSlide::of)) else { return };
        if !(w > 0.0 && h > 0.0) {
            return;
        }
        const POINT_LIMIT: usize = 4096;
        for stroke in strokes {
            if !stroke.in_take {
                continue;
            }
            // `ink.stroke` reads at most 4096 points: a longer stroke is downsampled across the
            // whole run, keeping both endpoints and the capture timestamp, rather than truncated.
            let mut pts: Vec<(f64, f64)> = stroke
                .points
                .iter()
                .filter_map(|q| {
                    let (x, y) = (q.x as f64 * w, q.y as f64 * h);
                    (x.is_finite() && y.is_finite()).then_some((x, y))
                })
                .collect();
            if pts.len() > POINT_LIMIT {
                let n = pts.len();
                let mut out = Vec::with_capacity(POINT_LIMIT);
                for i in 0..POINT_LIMIT {
                    out.push(pts[(i * (n - 1)) / (POINT_LIMIT - 1)]);
                }
                pts = out;
            }
            if pts.len() >= 2 {
                self.recorded.push(RecordedStroke {
                    slide,
                    visit: self.slide_visit,
                    points: pts,
                    mode: stroke.mode,
                    color: stroke.color,
                    width: stroke.width,
                    at_ms: stroke.at_ms.unwrap_or(at_ms),
                });
            }
        }
    }

    fn stash_laser(&mut self, doc: &Presentation, keep: bool) {
        let pts = std::mem::take(&mut self.laser_live);
        let Some(slide) = self.slide.or_else(|| doc.slides.get(self.state.slide).map(RecordedSlide::of)) else { return };
        if keep && !pts.is_empty() {
            let visit = self.slide_visit;
            // Pause and Stop segments of one slide visit are one continuous trace: `show.laser`
            // replaces the slide's trace, so separate entries would drop the earlier segments.
            if let Some(last) = self.laser_saved.last_mut()
                && last.slide == slide
                && last.visit == visit
            {
                last.points.extend(pts);
                cap_laser_trace(&mut last.points);
            } else {
                let mut points = pts;
                cap_laser_trace(&mut points);
                self.laser_saved.push(RecordedLaser { slide, visit, points });
            }
        }
    }

    /// Sample the live laser pointer while a take or rehearsal is capturing. Called from the
    /// show's per-pass tool so movement is recorded independently of drags and the pen.
    pub(crate) fn record_laser(&mut self, x: f64, y: f64, now: f64) {
        if !self.laser || !self.keeps_recording() || self.blank.is_some() || self.ended {
            return;
        }
        let t_ms = ((now - self.slide_start).max(0.0) * 1000.0) as u32;
        self.note_laser(x, y, t_ms);
    }

    fn note_laser(&mut self, x: f64, y: f64, t_ms: u32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        if self.laser_live.len() >= 4096 {
            // Compact the live buffer (keeping the latest sample) so later movement is still
            // recorded instead of silently dropping the rest of the visit's trace.
            let mut out = Vec::with_capacity(2050);
            for i in (0..self.laser_live.len()).step_by(2) {
                out.push(self.laser_live[i]);
            }
            if let Some(last) = self.laser_live.last()
                && out.last() != Some(last)
            {
                out.push(*last);
            }
            self.laser_live = out;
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
                self.ended = false;
                // The next canvas pass has the current room and restores fit before painting.
                self.zoomed = false;
                self.zoom_arm = false;
                let live = self.keeps_recording();
                if live {
                    let left = self.slide.or_else(|| {
                        let index = self.timeline.as_ref().map(|t| t.0).unwrap_or(i);
                        doc.slides.get(index).map(RecordedSlide::of)
                    });
                    if let Some(slide) = left {
                        self.timings.push((slide, now - self.slide_start));
                    }
                }
                // Material gathered on the outgoing slide belongs to that slide, not the one the
                // new slide ID would name after the assignment below. A pen drag still held when
                // the slide changes is flushed first so its captured run is not lost when live
                // strokes are cleared.
                self.flush_live_ink(doc, now);
                self.stash_ink(doc, now);
                self.stash_laser(doc, live);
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
                let from_ink_until_ms = if self.recording_preview {
                    from.and_then(|f| doc.slides.get(f)).and_then(|sl| {
                        let ms = ((self.playback_time(now) - self.slide_start).max(0.0) * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32;
                        frames::ink_reveal(sl, ms).0
                    })
                } else {
                    None
                };
                self.trans = if kind != "none" && dur > 0.0 && !doc.show.without_animation {
                    Some(Transition { from, from_ink_until_ms, start: now, clock: None, primed: false, kind, option, dur, reverse })
                } else {
                    None
                };
                self.slide_start = now;
                self.step_start = now;
                self.step_end = now;
                self.media_clock = None;
                self.strokes.clear();
                self.slide = doc.slides.get(i).map(RecordedSlide::of);
                let visit = self.slide_visit.wrapping_add(1);
                // A new captured visit supersedes the earlier visit's pending narration even if
                // it has no microphone samples; the deck's own narration stays unless supplied.
                if live && let Some(slide) = self.slide {
                    self.narration.retain(|n| n.slide.id != slide.id || n.visit == visit);
                    // The ink of the superseded visit is replaced, not duplicated: the saved
                    // ink layer of this slide holds the current visit's strokes only.
                    self.recorded.retain(|s| s.slide.id != slide.id || s.visit == visit);
                }
                self.slide_visit = visit;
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
            self.step_start = self.trans.as_ref().map_or(now, |t| now.max(t.clock.unwrap_or(t.start) + t.dur));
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
        if self.record_paused_at.is_none() {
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
        }
        if self.record_paused_at.is_none()
            && self.media_slide == Some(self.state.slide)
            && let Some(due) = self.pending_media.iter().map(|(_, due)| *due).min_by(f64::total_cmp)
        {
            consider(due);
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

/// The narration of one slide visit: the aligned samples including silence padding, plus the
/// ranges of real captured audio so the silence check ignores the padding.
struct NarrationTake {
    slide: RecordedSlide,
    visit: u64,
    rate: u32,
    samples: Vec<f32>,
    captured: Vec<(usize, usize)>,
}

impl NarrationTake {
    fn new(slide: RecordedSlide, visit: u64, rate: u32) -> Self {
        NarrationTake { slide, visit, rate, samples: Vec::new(), captured: Vec::new() }
    }
}

struct NarrationWav {
    wav: Vec<u8>,
    cut: bool,
}

fn narration_wav(entry: &NarrationTake) -> Option<NarrationWav> {
    let rate = entry.rate;
    if !(8_000..=192_000).contains(&rate) {
        return None;
    }
    let min_n = (rate as u64).saturating_mul(200) / 1000 + (rate as u64) / 100;
    let max = MAX_NARRATION_BYTES.saturating_sub(44) / 2;
    let cut = entry.samples.len() > max;
    let len = entry.samples.len().min(max);
    // Audible content is judged in short windows: a long captured silence after quiet speech must
    // not dilute the RMS of the speech below the threshold.
    const WINDOW_SECS: f64 = 0.1;
    const AUDIBLE_RMS: f64 = 0.008;
    let window = ((f64::from(rate) * WINDOW_SECS).round() as usize).max(1);
    let mut n = 0u64;
    let mut audible = false;
    for &(start, count) in &entry.captured {
        if start >= len {
            break;
        }
        let end = start.saturating_add(count).min(len);
        let range = &entry.samples[start..end];
        n = n.saturating_add(range.iter().filter(|s| s.is_finite()).count() as u64);
        // Keep counting every captured sample even after a window proves audibility: the minimum
        // duration check needs the whole captured length, not the prefix up to the first window.
        if !audible {
            let mut at = 0;
            while at < range.len() {
                let stop = (at + window).min(range.len());
                let mut sum = 0.0f64;
                let mut wn = 0u64;
                for s in &range[at..stop] {
                    if s.is_finite() {
                        let v = *s as f64;
                        sum += v * v;
                        wn += 1;
                    }
                }
                if wn > 0 {
                    let rms = (sum / wn as f64).sqrt();
                    if rms.is_finite() && rms >= AUDIBLE_RMS {
                        audible = true;
                        break;
                    }
                }
                at = stop;
            }
        }
    }
    if n < min_n.max(1) || !audible {
        return None;
    }
    Some(NarrationWav { wav: deckcraft_media::wav_mono(rate, &entry.samples[..len]).ok()?, cut })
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

/// Start the slide-entry media and run media cues and due automatic clips on a hidden logic
/// pass, matching the visible playback path.
pub(crate) fn dispatch_media(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64) {
    media::show_media(app, show, doc_uid, doc, now);
    media::run_pending_media(app, show, doc_uid, doc, now);
    media::run_media_cues(app, show, doc_uid, doc);
    // A held take holds the show's own media: a clip that plays during the hold does not run
    // ahead of the recorded narration and ink.
    media::reconcile_take_media(app, show);
}

/// Hand the microphone's buffer to the slide it was spoken on. The buffer's start is derived from
/// the duration the device captured (including any samples its cap dropped) and the drain time,
/// so a device that opens late still lands at its real slide offset and a capped buffer keeps its
/// retained audio at the right offset; a later visit to the same slide replaces that slide's
/// earlier narration.
pub(crate) fn take_narration(mic: Option<&mut (dyn MicIn + 'static)>, show: &mut Show, now: f64) {
    if !show.mic_ok {
        return;
    }
    let Some(mic) = mic else { return };
    let drained = mic.drain();
    if drained.dropped {
        show.narration_cut = true;
    }
    let (rate, samples) = (drained.rate, drained.samples);
    if samples.is_empty() || !(8_000..=192_000).contains(&rate) {
        return;
    }
    let Some(slide) = show.slide else { return };
    let elapsed = (show.clock(now) - show.slide_start).max(0.0);
    let captured_secs = drained.seconds.filter(|secs| secs.is_finite() && *secs >= 0.0).unwrap_or_else(|| samples.len() as f64 / f64::from(rate));
    let ended_ago = drained.ended_ago.filter(|age| age.is_finite() && *age >= 0.0).unwrap_or(0.0);
    let start = (elapsed - captured_secs - ended_ago).max(0.0);
    let pad = (start * f64::from(rate)).round() as usize;
    let visit = show.slide_visit;
    let pos = match show.narration.iter().position(|n| n.slide.id == slide.id) {
        Some(pos) => pos,
        None => {
            show.narration.push(NarrationTake::new(slide, visit, rate));
            show.narration.len() - 1
        }
    };
    let mut cut = false;
    let entry = &mut show.narration[pos];
    if entry.visit != visit {
        *entry = NarrationTake::new(slide, visit, rate);
    } else if entry.rate != rate {
        if !entry.samples.is_empty() {
            cut = true;
        }
        *entry = NarrationTake::new(slide, visit, rate);
    }
    push_narration(entry, pad, samples, &mut cut);
    show.narration_cut |= cut;
}

/// Append `samples` to a slide's narration, first padding with silence up to the sample offset
/// where this microphone buffer began. Both the 600 s per-slide budget and the WAV size cap set
/// `cut` when material has to be dropped.
fn push_narration(entry: &mut NarrationTake, pad: usize, samples: Vec<f32>, cut: &mut bool) {
    let rate = entry.rate;
    if pad > entry.samples.len() {
        let missing = pad - entry.samples.len();
        let room = narration_room(rate, entry.samples.len());
        if missing > room {
            *cut = true;
        }
        entry.samples.extend(std::iter::repeat_n(0.0f32, missing.min(room)));
    }
    if samples.len() > narration_sample_cap() {
        *cut = true;
    }
    let room = narration_room(rate, entry.samples.len());
    if samples.len() > room {
        *cut = true;
    }
    let take = samples.len().min(room);
    if take > 0 {
        let start = entry.samples.len();
        entry.samples.extend(samples.into_iter().take(take));
        entry.captured.push((start, take));
    }
}

/// How saving a take ended.
pub(crate) enum SaveOutcome {
    /// The take was written (or there was nothing to write), and its buffers are consumed.
    Saved,
    /// Part of the take was refused or its destination slide is missing: the buffers are kept in
    /// the show, which stays open so ending it again retries.
    Retry(String),
    /// The take's document is closed: nothing could be saved and there is nothing to retry.
    Failed(String),
}

/// `show.laser` reads at most 4096 samples, so a merged visit is downsampled to that bound
/// preserving the first and last sample and their order in time.
fn cap_laser_trace(points: &mut Vec<(f64, f64, u32)>) {
    const LIMIT: usize = 4096;
    if points.len() <= LIMIT {
        return;
    }
    let n = points.len();
    let mut out = Vec::with_capacity(LIMIT);
    for i in 0..LIMIT {
        out.push(points[(i * (n - 1)) / (LIMIT - 1)]);
    }
    *points = out;
}

fn failed_save_message(ran: usize, failed: &[String], mic_error: Option<&str>, record: bool) -> String {
    let parts = if ran == 0 {
        format!("The recording could not be saved ({})", failed[0])
    } else {
        format!(
            "{} part{} of the take could not be saved ({}); the applied parts were undone",
            failed.len(),
            if failed.len() == 1 { "" } else { "s" },
            failed[0]
        )
    };
    match mic_error {
        Some(e) if record => format!("{parts}; the microphone had stopped: {e}. End the show again to retry."),
        _ => format!("{parts}. End the show again to retry."),
    }
}

/// Write the take's timings, narration, ink and laser into the deck it was recorded in.
/// A take belongs to the document the show started on: a closed document rejects it instead of
/// writing into whichever presentation is active now.
pub(crate) fn save_take(app: &mut SlideApp, show: &mut Show, now: f64) -> SaveOutcome {
    let has_take = show.rehearse || (show.record && show.record_view.captured);
    if !has_take {
        return SaveOutcome::Saved;
    }
    // A synthetic-input or automation caller cannot turn a stopped take into deck content;
    // only the window that owns the take may commit it. Check here before finalizing buffers or
    // modifying the owning document, so every visual and command exit shares the boundary.
    if !app.session.ui_caller() {
        let message = "End the show from the DeckCraft window to save its recording".to_string();
        app.set_status(message.clone());
        return SaveOutcome::Retry(message);
    }
    app.session.clear_staged_media();
    let owner = show.doc_uid.or_else(|| app.session.active().map(|d| d.uid));
    let owner_idx = owner.and_then(|uid| app.session.documents().iter().position(|d| d.uid == uid));
    let Some((owner_idx, doc)) = owner_idx.map(|i| (i, app.session.documents()[i].doc.clone())) else {
        let message = "The presentation this recording was made in is closed; the take was not saved".to_string();
        app.set_status(message.clone());
        if show.mic_tried {
            app.stop_mic();
        }
        show.mic_ok = false;
        show.mic_error = None;
        show.mic_take_error = None;
        show.end_recording();
        show.record = false;
        show.rehearse = false;
        show.capture_finalized = false;
        show.record_view.captured = false;
        show.record_view.awaiting_retry = false;
        show.record_view.status = record::RecordStatus::Idle;
        return SaveOutcome::Failed(message);
    };
    // Finalize the live capture exactly once. A refused save keeps these buffers for a retry;
    // the retry must replay them without sampling the clock or draining the microphone again.
    if !show.capture_finalized {
        let live = show.rehearse || show.record_view.status == record::RecordStatus::Recording;
        if show.mic_tried
            && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
        {
            show.note_mic_failure(e);
        }
        if show.record {
            take_narration(app.services.mic.as_deref_mut(), show, now);
        }
        if show.mic_tried {
            app.stop_mic();
        }
        show.mic_ok = false;
        // A pen drag still held when the show ends is part of the take; flush it before consuming
        // the ink buffer. Its flush mark keeps a later release from saving the run again.
        show.flush_live_ink(&doc, now);
        show.stash_ink(&doc, now);
        show.stash_laser(&doc, live);
        if live {
            let slide = show.slide.or_else(|| doc.slides.get(show.state.slide).map(RecordedSlide::of));
            if let Some(slide) = slide {
                show.timings.push((slide, now - show.slide_start));
            }
        }
        show.capture_finalized = true;
    }
    // A deleted or replaced slide must be reported before any of its material is consumed: the
    // buffers stay in the show so restoring the slide (Undo) and ending again can still save them.
    let mut missing = 0usize;
    let mut replaced = 0usize;
    let mut note = |slide: RecordedSlide| match doc.slide_index(slide.id) {
        None => missing += 1,
        Some(i) if doc.slides[i].instance_id() != slide.instance => replaced += 1,
        Some(_) => {}
    };
    for (slide, _) in &show.timings {
        note(*slide);
    }
    for stroke in &show.recorded {
        note(stroke.slide);
    }
    for entry in &show.narration {
        note(entry.slide);
    }
    for trace in &show.laser_saved {
        note(trace.slide);
    }
    if missing > 0 || replaced > 0 {
        let mut causes = Vec::new();
        if missing > 0 {
            causes.push(format!("{missing} recorded item{} on a slide that is no longer in the presentation", if missing == 1 { "" } else { "s" }));
        }
        if replaced > 0 {
            causes.push(format!("{replaced} recorded item{} on a slide that was replaced", if replaced == 1 { "" } else { "s" }));
        }
        let message = format!("The recording cannot be saved: {}. Restore the slide and end the show again to retry.", causes.join("; "));
        app.set_status(message.clone());
        show.end_recording();
        show.mic_ok = false;
        show.record_view.awaiting_retry = true;
        show.record_view.status = record::RecordStatus::Idle;
        return SaveOutcome::Retry(message);
    }
    let mut commands: Vec<serde_json::Value> = Vec::new();
    for (slide, secs) in &show.timings {
        let Some(index) = slide.index_in(&doc) else { continue };
        let ms = if secs.is_finite() { (secs.max(0.0) * 1000.0).round() as u64 } else { 0 };
        commands.push(json!({"id": "transition.timing", "params": {"index": index, "after": ms}}));
    }
    let mut cut = 0usize;
    let mut recorded_narration = 0usize;
    if show.record {
        // Only the material this take replaces is cleaned up: each `ink.stroke` clears the old
        // recorded ink layer in the same edit as the new stroke, `show.narration`, `show.laser`
        // and `transition.timing` replace their own slide data, and recorded camera/screen media
        // the take did not supply is left untouched.
        let mut replaced_ink: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for stroke in &show.recorded {
            let Some(index) = stroke.slide.index_in(&doc) else { continue };
            let points: Vec<_> = stroke.points.iter().map(|(x, y)| json!([x, y, 0.5])).collect();
            let replace = replaced_ink.insert(index);
            commands.push(json!({"id": "ink.stroke", "params": {
                "index": index,
                "points": points,
                "width": stroke.width,
                "color": [stroke.color.r, stroke.color.g, stroke.color.b],
                "highlighter": stroke.mode == InkMode::Highlighter,
                "at": stroke.at_ms,
                "replace": replace,
            }}));
        }
        for entry in &show.narration {
            let Some(wav) = narration_wav(entry) else { continue };
            let Some(index) = entry.slide.index_in(&doc) else { continue };
            cut += usize::from(wav.cut);
            recorded_narration = recorded_narration.saturating_add(1);
            // The bytes are staged so the command journal keeps a small token, not the WAV.
            let token = app.session.stage_media(wav.wav);
            commands.push(json!({"id": "show.narration", "params": {
                "index": index, "name": "narration.wav", "token": token
            }}));
        }
        let lc = doc.show.laser_color;
        for trace in &show.laser_saved {
            let Some(index) = trace.slide.index_in(&doc) else { continue };
            let points: Vec<_> = trace.points.iter().map(|(x, y, t)| json!([x, y, t])).collect();
            commands.push(json!({"id": "show.laser", "params": {"index": index, "points": points, "color": [lc.r, lc.g, lc.b]}}));
        }
        commands.push(json!({"id": "show.setup", "params": {"useTimings": true}}));
    }
    // A rejected save must not leave some parts of the take in the presentation while keeping the
    // rest for retry: snapshot the document, selection and history so a partial batch is undone.
    let before_doc = app.session.documents()[owner_idx].doc.clone();
    let before_selection = app.session.documents()[owner_idx].selection.clone();
    let before_history = app.session.documents()[owner_idx].history.clone();
    let before_revision = app.session.documents()[owner_idx].revision;
    const MAX_BATCH: usize = 10_000;
    // `with_active` runs the take's edits on its owning document and restores the user's active
    // document and open text-edit session afterwards, so saving a take from another tab never
    // drops that document's Cancel baseline.
    let (ran, failed) = app.session.with_active(owner_idx, |session| {
        let mut failed: Vec<String> = Vec::new();
        let mut ran = 0usize;
        for chunk in commands.chunks(MAX_BATCH) {
            match session.execute("edit.batch", &json!({"commands": chunk})).map_err(|e| e.to_string()) {
                Ok(v) => {
                    ran = ran.saturating_add(v.get("ran").and_then(|x| x.as_u64()).unwrap_or(0) as usize);
                    if let Some(list) = v.get("failed").and_then(|x| x.as_array()) {
                        failed.extend(list.iter().filter_map(|x| x.as_str().map(String::from)));
                    }
                }
                Err(e) => {
                    failed.push(e);
                    break;
                }
            }
        }
        if !failed.is_empty()
            && let Some(state) = session.active_mut()
        {
            // Roll back the parts the document accepted while the owning document is active:
            // keeping some edits in the deck while the take stays retained would leave Discard
            // unable to revert them and a later save/export seeing material the user abandoned.
            // The whole take is replayed on retry.
            state.doc = before_doc;
            state.selection = before_selection;
            state.history = before_history;
            state.revision = before_revision.saturating_add(1);
        }
        (ran, failed)
    });
    let record = show.record;
    if !failed.is_empty() {
        // Nothing the document rejected is dropped: every take command replaces its part of
        // the slide, so ending the show again replays the whole take safely after the cause is
        // corrected. Keep the take marked captured so that retry has something to save.
        let message = failed_save_message(ran, &failed, show.mic_take_error.as_deref(), record);
        app.set_status(message.clone());
        app.session.clear_staged_media();
        show.end_recording();
        show.mic_ok = false;
        show.record_view.awaiting_retry = true;
        show.record_view.status = record::RecordStatus::Idle;
        return SaveOutcome::Retry(message);
    }
    if record {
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
        let status = match (&show.mic_take_error, &limit) {
            (Some(e), Some(l)) => format!("Recording saved, but the microphone stopped: {e}, and {l}"),
            (Some(e), None) => format!("Recording saved, but the microphone stopped: {e}"),
            (None, Some(l)) => format!("Recording saved, but {l}"),
            (None, None) => saved_status(recorded_narration > 0, !show.recorded.is_empty(), !show.laser_saved.is_empty()).to_string(),
        };
        app.set_status(status);
    } else {
        app.set_status("Slide timings recorded.");
    }
    // The take is consumed: a second exit path (`show.end` followed by Escape, or the show's
    // finish) must not save it again, and the buffers can be released.
    show.end_recording();
    show.mic_ok = false;
    show.mic_error = None;
    show.mic_take_error = None;
    show.record = false;
    show.rehearse = false;
    show.capture_finalized = false;
    show.record_view.captured = false;
    show.record_view.awaiting_retry = false;
    show.record_view.status = record::RecordStatus::Idle;
    show.timings.clear();
    show.recorded.clear();
    show.laser_saved.clear();
    show.narration.clear();
    show.narration_cut = false;
    SaveOutcome::Saved
}

/// Whether a clip's autoplay applies with the show's narration policy.
pub(crate) fn play_on_enter(clip: &deckcraft_model::MediaClip, without_narration: bool) -> bool {
    clip.autoplay && !(clip.narration && without_narration)
}
