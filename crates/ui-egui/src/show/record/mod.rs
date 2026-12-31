//! The Record Slide Show view: a dark, full-screen shell drawn around a show that is being
//! recorded. The top command bar carries the recorder (Edit, clock, Reset/Undo, Record, Pause,
//! camera, microphone, screen, More and Export), the notes pane shows the current slide's
//! speaker notes, the slide canvas is the show's own render, and the bottom strip holds slide
//! navigation and the ink tools.
//!
//! The shell is a child of [`super`] so it can drive the show's clocks and navigation directly.
//! Its sections live next to this file; a section owns its own widgets and leaves the state on
//! [`RecordView`] for the next frame and for the control channel.

mod bottom;
mod canvas;
pub(super) mod devices;
pub(crate) mod notes;
mod top;
mod views;

use std::sync::Arc;

use deckcraft_model::Presentation;
use egui::{Color32, CornerRadius, Pos2, Rect, Ui, pos2, vec2};

use super::presenter::PresenterTimer;
use super::render::fit;
use super::{Show, SlideApp, take_narration};

/// Where the recorder is in its capture cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RecordStatus {
    /// The view is open and the slides can be inspected; nothing is captured.
    #[default]
    Idle,
    /// Timings, ink and narration are being captured.
    Recording,
    /// Capture is held; the elapsed clock and the slide clocks stay where they were.
    Paused,
}

/// An explicit request for a section that is not wired yet. A section consumes it and must not
/// report success unless it actually did the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordCommand {
    /// Export the recorded show as a video (no renderer is wired in this shell).
    Export,
}

/// Ink tool selected in the bottom bar. `Arrow` leaves the pointer alone; the three ink tools are
/// mapped onto the show's pen by [`bottom`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum InkTool {
    #[default]
    Arrow,
    Pen,
    Highlighter,
    Eraser,
}

/// Bottom-bar ink choices, kept apart from the show so the controls survive a slide change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InkState {
    pub tool: InkTool,
    /// Index into [`bottom::INK_COLORS`].
    pub color: usize,
    /// A stroke is being drawn this frame.
    pub active: bool,
}

impl Default for InkState {
    fn default() -> Self {
        InkState { tool: InkTool::Arrow, color: 0, active: false }
    }
}

/// Everything the Record view owns. `Show::record` is the mode flag; this is the shell's own
/// state, and it is kept on the show so it travels with the recording instance.
pub(crate) struct RecordView {
    pub(super) status: RecordStatus,
    pub(super) timer: PresenterTimer,
    /// The deck's timed length in seconds: the sum of the slides' recorded advance times.
    pub(super) total: f64,
    /// Notes text size in points and the scroll offset the pane last showed.
    pub(super) notes_px: f32,
    pub(super) notes_scroll: f32,
    /// The notes editor's per-slide draft, focus and saving state.
    pub(super) notes_edit: notes::EditState,
    /// The Teleprompter overlay's scroll, speed and visibility.
    pub(super) teleprompter: notes::TeleprompterState,
    /// The notes pane is part of the view.
    pub(super) notes_open: bool,
    /// Selected record view. Defined in [`views`] so the dropdown and the shell share it.
    pub(super) view: views::ViewKind,
    pub(super) more_open: bool,
    /// The open More menu's rectangle last frame, so a wheel over it is not the slide's.
    pub(super) more_rect: Option<Rect>,
    /// The open Views menu's rectangle last frame, so a wheel over it is not the slide's.
    pub(super) views_menu_rect: Option<Rect>,
    /// Show-owned media voices Pause stopped with their playback generations, so Resume
    /// restarts exactly those neither the presenter nor automatic playback changed since.
    pub(super) paused_media: Vec<(deckcraft_model::ShapeId, u64)>,
    pub(super) ink: InkState,
    pub(in crate::show) devices: devices::Devices,
    /// The teleprompter overlay drawn last frame, so a click or wheel over it is not the slide's.
    pub(super) overlay: Option<Rect>,
    /// The cameo bubble on the slide canvas is shown.
    pub(super) camera_bubble: bool,
    /// The separate camera preview window is shown.
    pub(super) camera_preview: bool,
    /// A shell button asked for work that only a section can do.
    pub(super) pending: Option<RecordCommand>,
    /// A take has started in this view, so leaving it should save the recording.
    pub(crate) captured: bool,
    /// Leaving the view while a take is running asks for a confirmation first.
    pub(super) close_confirm: bool,
    /// The clock value replaced by the last Reset, so Undo can put it back.
    /// The elapsed value a Reset replaced, and when it was taken: Undo adds the time since.
    undo_elapsed: Option<(f64, f64)>,
    /// A one-line notice drawn inside the Record view (the editor status bar is hidden).
    pub(super) notice: Option<String>,
}

impl Default for RecordView {
    fn default() -> Self {
        RecordView {
            status: RecordStatus::Idle,
            // A paused clock reads zero until the first take starts it.
            timer: PresenterTimer::paused_at_zero(),
            total: 0.0,
            notes_px: notes::NOTES_DEFAULT,
            notes_scroll: 0.0,
            notes_edit: notes::EditState::default(),
            teleprompter: notes::TeleprompterState::default(),
            notes_open: true,
            view: views::ViewKind::default(),
            more_open: false,
            more_rect: None,
            views_menu_rect: None,
            paused_media: Vec::new(),
            ink: InkState::default(),
            devices: devices::Devices::default(),
            overlay: None,
            camera_bubble: true,
            camera_preview: false,
            pending: None,
            captured: false,
            close_confirm: false,
            undo_elapsed: None,
            notice: None,
        }
    }
}

impl RecordView {
    /// Seconds recorded so far. A paused view keeps the value it had when it was paused.
    /// Capture time so far. A view opens with a paused clock, so nothing is counted until Record.
    pub(super) fn elapsed(&self, now: f64) -> f64 {
        self.timer.elapsed(now)
    }

    /// The deck's timed length, or zero when no slide carries a recorded advance.
    pub(super) fn total_seconds(&self) -> f64 {
        if self.total.is_finite() && self.total >= 0.0 { self.total } else { 0.0 }
    }

    /// Set the timed length from the deck: the sum of each slide's recorded advance.
    pub(super) fn read_total(&mut self, doc: &Presentation) {
        let secs: f64 = doc
            .slides
            .iter()
            .filter_map(|s| s.transition.as_ref().and_then(|t| t.advance_after_ms))
            .map(|ms| f64::from(ms) / 1000.0)
            .filter(|s| s.is_finite() && *s >= 0.0)
            .sum();
        self.total = if secs.is_finite() { secs.min(359_999.0) } else { 0.0 };
    }

    /// Start capturing from `now`. The slide clocks restart so the first recorded timing does not
    /// include the time spent looking at the view before Record was pressed.
    pub(super) fn start(&mut self, show: &mut Show, now: f64) {
        if self.captured && !show.take_saved {
            // Starting another take would clear the stopped take's buffers before closing the
            // view saves them. Require closing (save/discard) first.
            self.notice = Some("Close Record view to save or discard the stopped take before starting another".into());
            return;
        }
        self.status = RecordStatus::Recording;
        self.timer = PresenterTimer::start(now);
        self.undo_elapsed = None;
        self.captured = true;
        self.ink.active = false;
        // A fresh take starts at the top of the script; Resume deliberately does not.
        self.teleprompter.rewind();
        self.notes_scroll = 0.0;
        show.begin_recording(now);
        // A take that starts with the microphone off is muted from its first active second.
        if !self.devices.mic.is_on() {
            show.mute_narration(0.0);
        }
    }

    /// Mark a taken capture paused without touching the cached recovery payload (used when a
    /// failed close holds Show with capture disabled).
    pub(super) fn hold_paused(&mut self, now: f64) {
        if self.status == RecordStatus::Recording {
            self.timer.toggle(now);
            self.status = RecordStatus::Paused;
        }
    }

    /// Hold the capture clock. The slide clock is held by the show's pause bookkeeping.
    pub(super) fn pause(&mut self, show: &mut Show, now: f64) {
        if self.status == RecordStatus::Recording {
            // Close the muted interval on the pause boundary: the take is not recording while
            // held, so that time must not become silence when the microphone returns.
            if !self.devices.mic.is_on() {
                show.unmute_narration(show.state.slide, now - show.slide_start);
            }
            self.timer.toggle(now);
            self.status = RecordStatus::Paused;
            show.pause_recording(now);
        }
    }

    /// Continue a paused capture from `now`. The microphone starts a fresh buffer, so nothing
    /// spoken while the take was held reaches this slide's narration.
    pub(super) fn resume(&mut self, show: &mut Show, now: f64) {
        if self.status == RecordStatus::Paused {
            self.timer.toggle(now);
            self.status = RecordStatus::Recording;
            show.mic_tried = false;
            show.resume_recording(now);
            if !self.devices.mic.is_on() {
                // The interval starts at the active elapsed slide time, so pre-pause time is not
                // counted again (ten muted seconds before Pause plus five after = 15, not 25).
                show.mute_narration(now - show.slide_start);
            }
        }
    }

    /// Stop capturing and leave the view open on the frozen clock. Record starts a new take.
    pub(super) fn stop(&mut self, show: &mut Show, now: f64) {
        match self.status {
            RecordStatus::Recording => {
                self.timer.toggle(now);
                self.status = RecordStatus::Idle;
            }
            RecordStatus::Paused => self.status = RecordStatus::Idle,
            RecordStatus::Idle => {}
        }
        show.end_recording();
        self.ink.active = false;
    }

    /// Record or stop, the red button's one action.
    pub(super) fn toggle_record(&mut self, show: &mut Show, now: f64) {
        match self.status {
            RecordStatus::Idle => self.start(show, now),
            RecordStatus::Recording | RecordStatus::Paused => self.stop(show, now),
        }
    }

    /// Zero the capture clock. The previous value is kept for one Undo; a paused clock stays
    /// paused at zero.
    pub(super) fn reset(&mut self, now: f64) {
        // Keep when the reset happened, so Undo can add the time the run has gone on for since.
        self.undo_elapsed = Some((self.elapsed(now), now));
        self.timer.reset(now);
    }

    /// Put back the clock value the last Reset replaced. Returns whether anything was undone.
    pub(super) fn undo(&mut self, now: f64) -> bool {
        let Some((secs, _at)) = self.undo_elapsed.take() else { return false };
        // `reset` zeroes the timer, so its own elapsed value is already the time recorded
        // since Reset, excluding paused stretches. Adding the pre-Reset value restores the run.
        let since = self.timer.elapsed(now).max(0.0);
        self.timer = PresenterTimer::start(now - (secs + since).max(0.0));
        if self.status != RecordStatus::Recording {
            self.timer.toggle(now);
        }
        true
    }

    /// A-/A+ in the notes pane.
    pub(super) fn set_notes_size(&mut self, delta: f32) {
        self.notes_px = notes::clamp_size(self.notes_px + delta);
    }

    /// Whether `pos` is over shell chrome rather than the live slide. Chrome must not advance the
    /// show or take an ink stroke.
    pub(super) fn chrome_contains(&self, full: Rect, pos: Pos2) -> bool {
        let top = top_rect(full);
        top.contains(pos)
            || notes_rect(full, top, self).contains(pos)
            || bottom_rect(full, top).contains(pos)
            || self.overlay.is_some_and(|r| r.contains(pos))
            || self.more_rect.is_some_and(|r| r.contains(pos))
            || self.views_menu_rect.is_some_and(|r| r.contains(pos))
    }
}

/// Where every section lives on screen this frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub full: Rect,
    pub top: Rect,
    pub notes: Rect,
    pub slide: Rect,
    pub bottom: Rect,
    /// The cameo bubble's circular safe area (bottom-right of the slide).
    pub camera: Rect,
    /// Bottom-right Views dropdown.
    pub views: Rect,
    /// Camera-preview icon, left of the Views dropdown.
    pub camera_preview: Rect,
    /// Presenter view's next-slide strip, below the notes pane. None in the other views. The
    /// shell does not paint in it yet; the tests pin the geometry its section will use.
    #[allow(dead_code)]
    pub next: Option<Rect>,
}

/// Horizontal margin shared by the chrome.
const EDGE: f32 = 40.0;

/// The shell's fixed geometry. `slide` is fitted into the canvas area so the show's own renderer
/// can draw it; a zero area (a view with no room) still yields a valid empty rect.
pub(super) fn layout(full: Rect, doc: &Presentation, rec: &RecordView) -> Layout {
    let top = top_rect(full);
    let bottom = bottom_rect(full, top);
    let notes = notes_rect(full, top, rec);
    let notes_below = if rec.view == views::ViewKind::Presenter && notes.height() > 1.0 {
        // The presenter view keeps a next-slide strip under the notes.
        let h = (notes.height() * 0.34).clamp(56.0, 120.0);
        Rect::from_min_max(pos2(notes.min.x, notes.max.y - h), notes.max)
    } else {
        Rect::NOTHING
    };
    let canvas =
        Rect::from_min_max(pos2(full.min.x + EDGE, notes.max.y + 12.0), pos2(full.max.x - EDGE, (bottom.min.y - 14.0).max(notes.max.y + 12.0)));
    let slide = if canvas.width() > 1.0 && canvas.height() > 1.0 { fit(canvas, doc) } else { Rect::from_min_size(canvas.min, vec2(0.0, 0.0)) };
    let radius = (slide.height() * 0.14).clamp(48.0, 120.0).min((slide.height() * 0.5 - 16.0).max(8.0));
    let camera = Rect::from_center_size(pos2(slide.max.x - radius - 16.0, slide.max.y - radius - 16.0), vec2(radius * 2.0, radius * 2.0));
    let views = views_rect(bottom);
    let camera_preview = Rect::from_min_size(pos2(views.min.x - 44.0, views.min.y), vec2(30.0, 30.0));
    let next = (rec.view == views::ViewKind::Presenter).then_some(notes_below);
    Layout { full, top, notes, slide, bottom, views, camera, camera_preview, next }
}

fn top_rect(full: Rect) -> Rect {
    let top_h = 48.0;
    // 0.9 leaves the right-hand control group (eight right-to-left controls) enough room at
    // 1280 px; at 0.82 the leftmost controls crossed the group's left edge over the clock.
    let top_w = (full.width() * 0.9).clamp(520.0, 1440.0).min(full.width().max(1.0));
    Rect::from_center_size(pos2(full.center().x, full.min.y + 10.0 + top_h / 2.0), vec2(top_w, top_h))
}

fn bottom_rect(full: Rect, top: Rect) -> Rect {
    Rect::from_min_max(pos2(full.min.x, (full.max.y - 96.0).max(top.max.y)), full.max)
}

fn notes_rect(full: Rect, top: Rect, rec: &RecordView) -> Rect {
    let notes_h = if rec.notes_open && rec.view != views::ViewKind::Slide {
        match rec.view {
            views::ViewKind::Teleprompter => (full.height() * 0.34).clamp(120.0, 420.0),
            views::ViewKind::Presenter => (full.height() * 0.22).clamp(100.0, 300.0),
            views::ViewKind::Slide => 0.0,
        }
    } else {
        0.0
    };
    let notes_top = top.max.y + 12.0;
    Rect::from_min_max(pos2(full.min.x + EDGE, notes_top), pos2(full.max.x - EDGE, notes_top + notes_h))
}

fn views_rect(bottom: Rect) -> Rect {
    Rect::from_min_size(pos2(bottom.max.x - EDGE - 118.0, bottom.min.y + 58.0), vec2(118.0, 30.0))
}

/// Finalize an edited notes draft outside the shell's normal close path.
pub(crate) fn flush_notes(app: &mut SlideApp, rec: &mut RecordView, slide: usize) {
    notes::save(app, rec, slide);
}

/// Draw the shell. Returns false when Edit asked to leave the Record view (the show's normal
/// finish path then saves the recording and returns to the editor).
pub(super) fn ui(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, doc: &Arc<Presentation>, now: f64, layout: &Layout) -> bool {
    // Take the state out of the show so its sections can borrow both `show` and the shell state.
    let mut rec = std::mem::take(&mut show.record_view);
    devices::connect(&mut rec, &app.services);
    rec.read_total(doc);
    let was_recording = rec.status == RecordStatus::Recording;
    let mut keep = true;
    // The slide is already painted when this shell runs: fill only the chrome around it, or the
    // backdrop would cover the very content the Record view is for.
    let full = layout.full;
    let slide = layout.slide;
    let backdrop = Color32::from_rgb(16, 16, 18);
    // The slide grid lays itself out over the whole room; opaque chrome bands outside the slide
    // rect would cover it. The grid owns the surface while it is open.
    if !show.grid {
        for band in [
            Rect::from_min_max(full.min, pos2(full.max.x, slide.min.y)),
            Rect::from_min_max(pos2(full.min.x, slide.max.y), full.max),
            Rect::from_min_max(pos2(full.min.x, slide.min.y), pos2(slide.min.x, slide.max.y)),
            Rect::from_min_max(pos2(slide.max.x, slide.min.y), pos2(full.max.x, slide.max.y)),
        ] {
            if band.width() > 0.0 && band.height() > 0.0 {
                ui.painter().rect_filled(band, CornerRadius::ZERO, backdrop);
            }
        }
    }
    notes::ui(app, ui, show, &mut rec, doc, layout);
    canvas::bubble(ui, &rec, layout);
    notes::overlay(ui, &mut rec, doc, show, layout);
    if rec.status == RecordStatus::Recording {
        crate::show::observe_mic_start(show, app.services.mic.as_deref(), now);
    }
    let top = top::ui(app, ui, show, &mut rec, now, layout);
    keep &= !top.close;
    // Pausing the take holds the Show's own media with the clock: a clip must not run ahead of
    // the held take. Resume restarts only the voices Pause stopped; a voice the presenter paused
    // by hand stays paused.
    if was_recording && rec.status == RecordStatus::Paused {
        rec.paused_media = app.media.pause_show_playing();
    } else if rec.status != RecordStatus::Paused && !rec.paused_media.is_empty() {
        let ids = std::mem::take(&mut rec.paused_media);
        let uid = app.session.active().map(|d| d.uid).unwrap_or(show.doc_uid);
        app.media.resume_voices(uid, doc, &ids);
    }
    // The script scrolls with the take, so it follows this frame's Record/Pause click.
    notes::tick(ui.ctx(), &mut rec);
    bottom::ui(&mut app.services.mic, ui, show, &mut rec, doc, now, layout);
    // Resume starts a fresh capture buffer: pause drained the old one and stopped the device.
    // A failed open is reflected in the control instead of claiming "Microphone on".
    if rec.status == RecordStatus::Recording && rec.devices.mic.is_on() && !show.mic_tried {
        // Automatic startup after devices reconnect closes the initial mute interval opened by
        // `start_take`, so spoken audio is not recorded as silence.
        if show.narration_muted.is_some() {
            show.unmute_narration(show.state.slide, now - show.slide_start);
        }
        show.start_mic_capture(&mut app.services.mic);
    }
    // The native start is asynchronous: an open can fail after `mic_ok` was set for the take.
    if rec.status == RecordStatus::Recording
        && show.mic_ok
        && let Some(error) = app.services.mic.as_ref().and_then(|mic| mic.failure())
    {
        // Queued samples belong to the take even though the device just failed.
        crate::show::take_narration(app.services.mic.as_deref_mut(), show, show.narration_slide);
        show.mic_ok = false;
        show.mic_error = Some(error);
        show.mute_narration(now - show.slide_start);
        rec.devices.mic.status = super::record::devices::DeviceStatus::Unavailable;
        rec.devices.mic.failed = true;
    }
    if rec.status == RecordStatus::Recording && rec.devices.mic.is_on() && show.mic_tried && !show.mic_ok {
        // A failed open starts its silence now: a later successful retry must preserve it.
        show.mute_narration(now - show.slide_start);
        rec.devices.mic.status = super::record::devices::DeviceStatus::Unavailable;
        rec.devices.mic.failed = true;
    }
    if show.held_media && !show.ended && rec.status == RecordStatus::Recording {
        // A held close or a slide opened while paused stopped/deferred show-owned media;
        // resuming capture restarts the deferred clips and transition sound without
        // overriding a clip the presenter already played or paused by hand.
        show.held_media = false;
        let uid = show.doc_uid;
        if let Some((media, sound_loop)) = show.held_transition_sound.take() {
            let clip = deckcraft_model::MediaClip { media, volume: 1.0, loop_play: sound_loop, ..Default::default() };
            app.media.play(uid, doc, super::media::TRANSITION_SOUND, &clip, None, crate::media::Owner::Show);
        }
        let pending: std::collections::HashSet<_> = show.pending_media.iter().map(|(id, _)| *id).collect();
        for id in std::mem::take(&mut show.deferred_media) {
            if pending.contains(&id) || app.media.status(id).is_some() {
                continue;
            }
            let Some((_, _, clip)) = crate::media::slide_media(doc, show.state.slide).into_iter().find(|(sid, _, _)| *sid == id) else {
                continue;
            };
            app.media.play(uid, doc, id, &clip, Some(0.0), crate::media::Owner::Show);
        }
    }
    views::ui(ui, &mut rec, layout);
    // Pause or Stop ends capture. Everything the take gathered on the slide it stopped on — its
    // narration, its ink, its laser trace and its time — moves into the take now, and nothing
    // gathered afterwards may join it. Resume starts a fresh microphone buffer.
    if was_recording && rec.status != RecordStatus::Recording {
        // A microphone this take never started cannot have failed for it.
        if show.mic_tried
            && let Some(e) = app.services.mic.as_ref().and_then(|mic| mic.failure())
        {
            show.mic_error = Some(e);
        }
        app.stop_mic();
        take_narration(app.services.mic.as_deref_mut(), show, show.narration_slide);
        show.paused_recorded_len = show.recorded.len();
        let current_gesture_recorded = show.ink_strokes.last().is_some_and(|s| s.in_take && s.points.len() >= 2);
        show.paused_gesture_prefix = show.gesture_down && !show.ink_strokes.is_empty() && current_gesture_recorded;
        show.stash_ink(doc, show.state.slide, true, now);
        if !current_gesture_recorded || show.recorded.len() <= show.paused_recorded_len {
            show.paused_gesture_prefix = false;
        }
        show.stash_laser(show.timing_slide, true);
        show.end_take_timing(now);
    }
    if !keep {
        notes::flush(app, &mut rec, doc, show.state.slide);
    }
    if keep {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    show.record_view = rec;
    keep
}

/// Whether a section's text field owns the keyboard, so the shell must not navigate slides.
#[allow(dead_code)]
pub(super) fn notes_has_focus(ctx: &egui::Context) -> bool {
    notes::has_focus(ctx)
}

fn clock(secs: f64) -> String {
    // The record view uses a two-part clock; hours are folded into the minutes for very long takes.
    let s = secs.max(0.0).round() as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// `00:00 / 12:30` for the top bar.
fn clock_total(elapsed: f64, total: f64) -> String {
    format!("{} / {}", clock(elapsed), clock(total))
}

#[cfg(test)]
mod tests;
