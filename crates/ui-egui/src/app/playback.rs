use super::{AnimPreview, SlideApp, Value, ViewMode, json, media, preview, show};
use craft::host::target::WindowState;
use craft::ui::runtime::{
    frame,
    windows::{WindowAction, WindowHost},
};
use craft::web_host::link::LinkState;

/// The longest a hidden show waits between logic passes, in seconds: a hidden event loop has no
/// draw to piggyback on, so a delayed repaint is the only thing that keeps its clock ticking.
const HIDDEN_WAKE_CAP_SECS: f64 = 0.1;

/// Whether a second display can take Presenter View. Like PowerPoint, one display shows only
/// the slides: the presenter window would open on the same screen, and whichever of the two
/// windows ends up behind the other stalls the show (the compositor stops pacing a hidden
/// window). Hosts that can't count displays keep Presenter View.
pub(crate) fn second_display(ctx: &egui::Context) -> bool {
    let n = WindowHost::of(ctx).monitors().len();
    n == 0 || n >= 2
}

impl SlideApp {
    /// Disable Presenter View for an embedded app. Set before starting the first slide show.
    pub fn disable_presenter_view(&mut self) {
        self.presenter_disabled = true;
    }

    /// First slide Play from Start should open: the custom show or range, skipping hidden slides.
    pub fn show_start_index(&self) -> usize {
        self.session.active().and_then(|d| deckcraft_anim::show_order(&d.doc).first().copied()).unwrap_or(0)
    }

    /// The slide `show.start {from}` names: `Ok(None)` when absent, `Err` when it is not a slide of
    /// the open deck (negative, non-integer, past the end), so a bad index never plays slide 0 or
    /// opens on the end screen. Hidden slides are allowed, as in "from current slide".
    pub(crate) fn show_from(&self, p: &Value) -> Result<Option<usize>, String> {
        let from = match p.get("from") {
            None | Some(Value::Null) => return Ok(None),
            Some(v) => v.as_u64().and_then(|v| usize::try_from(v).ok()).ok_or_else(|| format!("`from` is not a valid index: {v}"))?,
        };
        let count = self.session.active().map_or(0, |d| d.doc.slides.len());
        if from >= count {
            return Err(format!("no slide {from}"));
        }
        Ok(Some(from))
    }

    /// Leave animation preview, stop editor-owned media, and create a show at the requested slide
    /// with the current reading/presenter configuration; an out-of-range slide starts an ended show.
    pub fn start_show(&mut self, from: usize, reading: bool) {
        self.start_show_with(from, reading, if self.ui.presenter_view { show::PresenterStart::Setting } else { show::PresenterStart::Off });
    }

    /// Play custom show `name` from its first slide. Set Up Slide Show is left as it was.
    pub fn start_custom_show(&mut self, name: &str, reading: bool) {
        let state = self.session.active().and_then(|d| deckcraft_anim::ShowState::play_custom(&d.doc, name));
        let Some(state) = state else { return };
        let from = state.slide;
        self.start_show(from, reading);
        if let Some(show) = self.show.as_mut() {
            show.state = state;
        }
    }

    /// The current slide's animations are playing on the editor canvas.
    pub fn anim_preview_active(&self) -> bool {
        self.anim_preview.is_some()
    }

    /// `(slide, seconds played, sequence length)` while a preview is running.
    pub fn anim_preview_report(&self) -> Option<(usize, f64, f64)> {
        self.anim_preview.as_ref().map(|p| (p.slide, p.elapsed, p.timeline.total_duration()))
    }

    pub fn stop_anim_preview(&mut self) {
        self.anim_preview = None;
    }

    /// Timeline and playhead for this frame's canvas raster. `None` when the editor should draw the slide at rest.
    pub fn anim_preview_draw(&self) -> Option<(deckcraft_anim::Timeline, f64)> {
        self.anim_preview.as_ref().map(|p| (p.timeline.clone(), p.elapsed))
    }

    /// Advance the preview clock. Stops when the slide changes, the slide is edited, or the sequence
    /// (plus a short hold) has finished.
    pub fn tick_anim_preview(&mut self, now: f64) -> bool {
        let Some(p) = self.anim_preview.as_ref() else { return false };
        let (uid, slide, ptr) = (p.uid, p.slide, p.slide_ptr);
        let alive = self.show.is_none()
            && self.session.active().is_some_and(|d| {
                d.uid == uid
                    && d.selection.target == deckcraft_engine::Target::Slides
                    && d.selection.slide == slide
                    && d.doc.slides.get(slide).is_some_and(|s| std::sync::Arc::as_ptr(s) as usize == ptr)
            });
        if !alive {
            self.anim_preview = None;
            return false;
        }
        let Some(p) = self.anim_preview.as_mut() else { return false };
        if let Some(t) = p.held {
            p.elapsed = t;
            return true;
        }
        let now = if now.is_finite() { now } else { p.started.unwrap_or(0.0) };
        let start = *p.started.get_or_insert(now);
        let elapsed = p.from + (now - start).max(0.0);
        if !elapsed.is_finite() || elapsed > p.timeline.total_duration() + preview::HOLD_SECS {
            self.anim_preview = None;
            return false;
        }
        p.elapsed = elapsed;
        true
    }

    /// Play the current slide's animations on the canvas, from effect `from` (index into the slide's
    /// animations) or from the start.
    pub(super) fn start_anim_preview(&mut self, from: Option<usize>) -> Result<Value, String> {
        let (uid, slide, ptr, timeline) = {
            let Some(d) = self.session.active() else {
                return Err("no presentation is open".into());
            };
            if d.selection.target != deckcraft_engine::Target::Slides {
                return Err("animation preview plays the current slide".into());
            }
            let slide = d.selection.slide;
            let Some(slide_arc) = d.doc.slides.get(slide) else {
                return Err("no slide to preview".into());
            };
            let ptr = std::sync::Arc::as_ptr(slide_arc) as usize;
            let timeline = deckcraft_anim::ShowState::timeline(&d.doc, slide);
            (d.uid, slide, ptr, timeline)
        };
        if timeline.is_empty() {
            self.anim_preview = None;
            self.set_status("This slide has no animations");
            return Ok(json!({"playing": false}));
        }
        let from_secs = match from {
            Some(i) => timeline.start_of(i).ok_or_else(|| format!("no effect {i} in this slide's click sequence"))?,
            None => 0.0,
        };
        if matches!(self.ui.view, ViewMode::Sorter | ViewMode::NotesPage) {
            self.ui.view = ViewMode::Normal;
        }
        self.close_backstage();
        let duration = timeline.total_duration();
        self.anim_preview =
            Some(AnimPreview { held: None, uid, slide, slide_ptr: ptr, started: None, from: from_secs, elapsed: from_secs, timeline });
        self.set_status("Previewing animations");
        Ok(json!({"playing": true, "slide": slide, "duration": duration, "from": from_secs}))
    }

    /// Keep a hidden show playing from logic alone. `run_logic` does not refresh
    /// `InputState::time`, so the show anchors its last visible time to this monotonic instant
    /// and advances from there. A forced hidden paint draws the current state but does not
    /// advance it a second time, and no paused-show product policy is invented.
    pub(crate) fn tick_hidden_show(&mut self, ctx: &egui::Context, now: web_time::Instant) {
        let visible = WindowHost::of(ctx).visible();
        let Some((doc_uid, doc)) = self.session.active().map(|d| (d.uid, d.doc.clone())) else { return };
        let Some(show) = self.show.as_mut() else { return };
        if show.presenter_grid && self.services.presenter.as_ref().is_some_and(|host| !matches!(host.state(), LinkState::Open | LinkState::Opening)) {
            // A web popup closed with its grid open must not hold auto-advance while this tab is hidden (#1866).
            show.presenter_grid = false;
        }
        if visible {
            // A visible logic-only pass (`run_logic`) carries the last full frame's input time.
            // Anchoring that stale time to `now` would move the hidden clock backwards if the
            // window hides before the next full pass. The show page body calls
            // `observe_visible_frame` on every visible full pass with the current pass time.
            return;
        }
        if !show.hidden_started() {
            return;
        }
        let input_time = frame::clock(ctx);
        let show_time = show.hidden_logic_time(input_time, now);
        let keep = show.advance_hidden(&doc, &self.media, show_time);
        if !keep {
            self.show = None;
            self.media.stop_owned(media::Owner::Show);
            return;
        }
        show.sync_media(&mut self.media, doc_uid, &doc);
        if let Some(deadline) = show.next_wake(&doc, &self.media, show_time) {
            // A delayed repaint keeps the logic clock ticking; with no paint request pending
            // eframe services it as a logic-only pass, not a visible frame.
            frame::request_repaint_after(ctx, (deadline - show_time).clamp(0.0, HIDDEN_WAKE_CAP_SECS));
        }
    }

    /// Places the audience show on a second display before full screen and restores the editor on exit.
    pub(crate) fn sync_show_displays(&mut self, ctx: &egui::Context) {
        let host = WindowHost::of(ctx);
        let root = egui::ViewportId::ROOT;
        let Some(doc) = self.session.active().map(|d| d.doc.clone()) else {
            self.restore_editor(&host, root, ctx);
            return;
        };
        let remote = self.services.presenter.is_some();
        let Some(show) = self.show.as_mut() else {
            self.restore_editor(&host, root, ctx);
            return;
        };
        match show.display_move.clone() {
            show::DisplayMove::Done => {}
            show::DisplayMove::Pending => {
                if !show.wants_dual_display(&doc, remote) {
                    show.presenter_placement = show::PresenterPlacement::Unplaced;
                    show.display_move = show::DisplayMove::Done;
                    return;
                }
                let monitors = host.monitors();
                if monitors.len() < 2 {
                    show.presenter_placement = show::PresenterPlacement::Unplaced;
                    show.display_move = show::DisplayMove::Done;
                    return;
                }
                if !host.positions_reported() {
                    show.presenter_plan = None;
                    show.presenter_placement =
                        show::PresenterPlacement::Failed("Display positions are unavailable, so separate screens could not be confirmed.");
                    show.display_move = show::DisplayMove::Done;
                    return;
                }
                let editor_monitor = host.monitor_of(root);
                let Some(plan) = show::choose_displays(&monitors, editor_monitor.as_ref()) else {
                    show.presenter_plan = None;
                    show.presenter_placement =
                        show::PresenterPlacement::Failed("Displays share one desktop, so separate screens could not be confirmed.");
                    show.display_move = show::DisplayMove::Done;
                    return;
                };
                let facts = host.facts(root);
                let already_there = editor_monitor.as_ref().is_some_and(|m| show::same_monitor(m, &plan.audience));
                let already_fullscreen = facts.is_some_and(|f| f.state == WindowState::Fullscreen);
                show.presenter_plan = Some(plan.clone());
                show.presenter_placement = show::PresenterPlacement::Pending;
                // Reset any earlier restore progress so a subsequent show always re-sends geometry on exit.
                if let Some(saved) = self.editor_restore.as_mut() {
                    saved.sent = false;
                    saved.wait_frames = 0;
                } else if let Some(f) = facts
                    && !already_fullscreen
                {
                    self.editor_restore = Some(show::SavedEditor {
                        outer: f.outer.unwrap_or(f.inner),
                        inner_size: f.inner.size(),
                        maximized: f.state == WindowState::Maximized,
                        sent: false,
                        wait_frames: 0,
                    });
                }
                if already_there {
                    show.display_move = show::DisplayMove::Done;
                    return;
                }
                if already_fullscreen {
                    // Exit full screen before moving: macOS ignores moves once a window is in a full-screen Space.
                    host.act(root, WindowAction::SetFullscreen(false));
                    show.display_move = show::DisplayMove::ExitingFullscreen { target: plan.audience, wait_frames: 0 };
                    ctx.request_repaint();
                    return;
                }
                if let Some(f) = facts
                    && f.state == WindowState::Maximized
                {
                    host.act(root, WindowAction::SetMaximized(false));
                }
                // Move while still a plain window: macOS ignores moves once a window is in a full-screen Space.
                host.act(root, WindowAction::SetOuterPosition(show::audience_target_pos(&plan.audience)));
                show.display_move = show::DisplayMove::Moving { target: plan.audience, wait_frames: 0 };
                ctx.request_repaint();
            }
            show::DisplayMove::ExitingFullscreen { target, wait_frames } => {
                if wait_frames == 0
                    && let Some(saved) = self.editor_restore.as_mut()
                {
                    saved.sent = false;
                    saved.wait_frames = 0;
                }
                let facts = host.facts(root);
                let exited = facts.is_some_and(|f| f.state != WindowState::Fullscreen);
                if exited {
                    if facts.is_some_and(|f| f.state == WindowState::Maximized) {
                        host.act(root, WindowAction::SetMaximized(false));
                    }
                    host.act(root, WindowAction::SetOuterPosition(show::audience_target_pos(&target)));
                    show.display_move = show::DisplayMove::Moving { target, wait_frames: 0 };
                    ctx.request_repaint();
                } else if wait_frames >= show::MAX_FULLSCREEN_EXIT_FRAMES {
                    // Fail conservatively: do not move a stuck fullscreen window or expose Presenter View notes over it.
                    show.presenter_plan = None;
                    show.presenter_placement =
                        show::PresenterPlacement::Failed("Could not exit full screen to move the slide show to the audience display.");
                    show.display_move = show::DisplayMove::Done;
                } else {
                    show.display_move = show::DisplayMove::ExitingFullscreen { target, wait_frames: wait_frames + 1 };
                    ctx.request_repaint();
                }
            }
            show::DisplayMove::Moving { target, wait_frames } => {
                let arrived = host.monitor_of(root).is_some_and(|m| show::same_monitor(&m, &target));
                if arrived {
                    show.display_move = show::DisplayMove::Done;
                } else if wait_frames >= show::MAX_DISPLAY_WAIT_FRAMES {
                    // Fail conservatively: do not expose Presenter View notes when the root window never separated.
                    show.presenter_plan = None;
                    show.presenter_placement = show::PresenterPlacement::Failed("Could not move the slide show to the audience display.");
                    show.display_move = show::DisplayMove::Done;
                } else {
                    show.display_move = show::DisplayMove::Moving { target, wait_frames: wait_frames + 1 };
                    ctx.request_repaint();
                }
            }
        }
    }

    fn restore_editor(&mut self, host: &WindowHost, root: egui::ViewportId, ctx: &egui::Context) {
        let Some(mut saved) = self.editor_restore.take() else { return };
        if !host.positions_reported() {
            return;
        }
        let Some(facts) = host.facts(root) else {
            if saved.wait_frames < show::MAX_DISPLAY_WAIT_FRAMES {
                saved.wait_frames += 1;
                self.editor_restore = Some(saved);
                ctx.request_repaint();
            }
            return;
        };
        if facts.state == WindowState::Fullscreen {
            if saved.wait_frames < show::MAX_FULLSCREEN_EXIT_FRAMES {
                saved.wait_frames += 1;
                ctx.request_repaint();
            }
            // Retain saved geometry even after active polling stops so a later fullscreen exit still restores it.
            self.editor_restore = Some(saved);
            return;
        }
        if !saved.sent {
            host.act(root, WindowAction::SetOuterPosition(saved.outer.min));
            host.act(root, WindowAction::SetInnerSize(saved.inner_size));
            saved.sent = true;
            saved.wait_frames = 0;
            self.editor_restore = Some(saved);
            ctx.request_repaint();
            return;
        }
        let current = facts.outer.unwrap_or(facts.inner).min;
        if (current - saved.outer.min).length() <= 4.0 {
            if saved.maximized {
                host.act(root, WindowAction::SetMaximized(true));
            }
        } else if saved.wait_frames >= show::MAX_DISPLAY_WAIT_FRAMES {
            // Stop retrying conservatively without maximizing on the wrong display.
        } else {
            saved.wait_frames += 1;
            self.editor_restore = Some(saved);
            ctx.request_repaint();
        }
    }
}

impl crate::SlideApp {
    /// Holds animation preview at a requested time; `None` resumes from the playhead.
    pub fn hold_anim_preview(&mut self, time: Option<f64>) -> Result<Value, String> {
        if time.is_some() && self.anim_preview.is_none() {
            self.start_anim_preview(None)?;
        }
        let Some(p) = self.anim_preview.as_mut() else { return Ok(json!({"held": false})) };
        if let Some(t) = time {
            let t = t.clamp(0.0, p.timeline.total_duration());
            p.held = Some(t);
            p.elapsed = t;
        } else {
            p.from = p.elapsed;
            p.started = None;
            p.held = None;
        }
        Ok(json!({"held": p.held.is_some(), "time": p.elapsed}))
    }
}

impl crate::SlideApp {
    /// Starts a show with an explicit presenter mode.
    pub(crate) fn start_show_with(&mut self, from: usize, reading: bool, presenter: crate::show::PresenterStart) {
        self.anim_preview = None;
        self.media.stop_owned(media::Owner::Editor);
        if let Some(d) = self.session.active() {
            self.show_instance = self.show_instance.wrapping_add(1).max(1);
            let mut show = show::Show::new(&d.doc, from, reading, false);
            show.presenter_start = if self.presenter_disabled || (presenter == show::PresenterStart::Setting && reading) {
                show::PresenterStart::Off
            } else {
                presenter
            };
            show.instance = self.show_instance;
            show.keep_cursor = self.ui.show_keep_cursor;
            self.show = Some(show);
        }
    }
}
