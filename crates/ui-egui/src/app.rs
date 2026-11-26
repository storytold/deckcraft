use super::clock::{monotonic_secs, now_ms};
pub(crate) mod catalog;
pub(crate) mod scheme;
use super::ime_hooks::ime_in_ui_pass_key;
use super::services::{InboxEvent, Services};
use super::state::{FilePlace, FilePurpose, ImeDescriptorKey, ImeDestination, ImeTerminalStamp, LocatedPlace, RECENT_MAX, UiState, ViewMode};
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{
    AnimPreview,
    ControlRequest,
    FileTarget,
    HashMap,
    ImeCancelled,
    ImeComposition,
    ImeResetPhase,
    ImeTerminalPending,
    InputTarget,
    Mods,
    // P3(shell-w11): sh.A8
    PendingFileBase,
    Perf,
    Receiver,
    Session,
    SlideApp,
    Target,
    UI_COMMANDS,
    UiRequest,
    Value,
    backstage,
    canvas,
    capture,
    dialogs,
    doc_window,
    eyedropper,
    json,
    media,
    menus,
    notes,
    panes,
    preview,
    qat,
    ribbon,
    selpane,
    show,
    sorter,
    status,
    textures,
    theme,
    thumbs,
    toast,
    uifonts,
};

mod clipboard;
mod commands;
mod control;
pub(crate) mod files;
mod frame;
mod ime;
mod input;
mod keys;
mod playback;

#[cfg(test)]
pub(crate) use clipboard::{OBJECTS_MARKER, system_clipboard_text};
#[cfg(test)]
pub(crate) use files::web_image_files;
pub use keys::key_name;

/// How long a transient status message stays visible.
const STATUS_LINGER_MS: f64 = 6000.0;

impl SlideApp {
    /// Remove temporary PDFs created for printing.
    pub fn cleanup_print_previews(&mut self) {
        self.print_previews.cleanup();
        // P3(shell-w11): sh.A8
        self.print_previews_base.cleanup();
    }

    /// Build application UI state, taking ownership of audio output and initialising media, dialogs,
    /// synthetic input, and timing fields.
    // P3(shell-w11): sh.A2
    pub fn new_base(session: Session, mut services: Services) -> Self {
        let audio_out = services.audio_out.take();
        // P3(shell-w11): sh.A8
        let catalog = match craft::ui::runtime::commands::AppCatalog::new(Vec::new(), 0) {
            Ok(catalog) => catalog,
            Err(_) => todo!("sh.A8"),
        };
        SlideApp {
            // P3(shell-w11): sh.A8
            host: craft::host::Host::builder(craft::host::AppInfo {
                id: "deckcraft",
                name: "DeckCraft".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            })
            .build(),
            // P3(shell-w11): sh.A8
            control: Default::default(),
            // P3(shell-w11): sh.A8
            autosave: Default::default(),
            // P3(shell-w11): sh.A8
            notices: Default::default(),
            // P3(shell-w11): sh.A8
            palette_open: Default::default(),
            // P3(shell-w11): sh.A8
            palette_recents: Default::default(),
            // P3(shell-w11): sh.A8
            palette_state: Default::default(),
            // P3(shell-w11): cv.A14
            guide_selection: Default::default(),
            // P3(shell-w11): sh.A8
            catalog: catalog,
            // P3(shell-w11): sh.A8
            catalog_generation: Default::default(),
            // P3(shell-w11): sh.A8
            injected_target: Default::default(),
            // P3(shell-w11): sh.A8
            clock: Default::default(),
            // P3(shell-w11): sh.A8
            #[cfg(not(target_arch = "wasm32"))]
            opening_jobs: Default::default(),
            // P3(shell-w11): dl.A1
            dialogs: Default::default(),
            // P3(shell-w11): pn.A12
            format_pane: Default::default(),
            // P3(shell-w11): pn.A12
            anim_pane: Default::default(),
            // P3(shell-w11): pn.A12
            fill_editor: Default::default(),
            // P3(shell-w11): pn.A12
            comments_pane: Default::default(),
            // P3(shell-w11): pn.A12
            pane_menu: Default::default(),
            // P3(shell-w11): pn.A12
            smartart_focus: Default::default(),
            // P3(shell-w11): pn.A12
            slide_reveal: Default::default(),
            // P3(shell-w11): rb.A15
            insert_zoom: Default::default(),
            // P3(shell-w11): rb.A15
            smooth_corners: Default::default(),
            // P3(shell-w11): wg.A3
            host_answers: Default::default(),
            // P3(shell-w11): wg.A4
            icon_sheet: Default::default(),
            // P3(shell-w11): cv.A1
            canvas_view: craft::behavior::CanvasView::new(egui::Rect::NOTHING, craft::behavior::kurbo::Point::ZERO, 1.0),
            // P3(shell-w11): cv.A1
            picture: Default::default(),
            // P3(shell-w11): cv.A1
            ruler_tab_kind: Default::default(),
            // P3(shell-w11): cv.A1
            canvas_menu: Default::default(),

            last_fill: serde_json::json!("accent1"),
            last_outline: serde_json::json!("tx1"),
            table_pen: serde_json::json!({"width": 1.0}),
            session,
            services,
            ui: UiState::default(),
            textures: textures::Textures::default(),
            control_rx: None,
            squiggles: Default::default(),
            dialog: None,
            thesaurus_query: String::new(),
            show: None,
            anim_preview: None,
            reuse_target: None,
            media: media::MediaHost::new(audio_out),
            status: None,
            opening: None,
            toast: None,
            fonts_noted: Default::default(),
            perf: Perf { frame_ms: 0.0, render_ms: 0.0, fps: 0.0 },
            synthetic: vec![],
            synthetic_pending: false,
            synthetic_next: vec![],
            synthetic_next_target: None,
            synthetic_injected: vec![],
            synthetic_injected_at: None,
            synthetic_generation: 0,
            synthetic_target: None,
            synthetic_focus: None,
            synthetic_injected_time: None,
            ribbon_scroll: HashMap::new(),
            show_instance: 0,
            #[cfg(not(target_arch = "wasm32"))]
            opening_generation: 0,
            canvas_rect: None,
            eyedropper: None,
            // P3(shell-w11): cv.A1
            eyedropper_base: None,
            canvas_scale: 1.0,
            slide_rect: None,
            canvas_region: None,
            palette: None,
            integrated_titlebar: false,
            backstage: None,
            pending_urls: vec![],
            print_previews: Default::default(),
            // P3(shell-w11): sh.A8
            print_previews_base: files::PrintPreviews::default(),
            #[cfg(not(target_arch = "wasm32"))]
            updates_rt: updates_ui::Runtime::default(),
            pending_copy: None,
            capture: capture::Capture::default(),
            styled: false,
            restyle: true,
            fonts_ready: false,
            last_time: 0.0,
            last_recovery: 0.0,
            quit_confirmed: false,
            notes_buf: (0, usize::MAX, notes::Draft::default()),
            ui_fonts: uifonts::UiFonts::default(),
            thumb_drag: None,
            selpane: selpane::State::default(),
            align_to: None,
            doc_window: None,
            sorter: sorter::State::default(),
            slides_focused: false,
            v_seen: false,
            recent_checked: HashMap::new(),
            twisting: false,
            next_file_id: 1,
            pending_files: Vec::new(),
            // P3(shell-w11): sh.A8
            pending_files_base: Vec::new(),
            host_start: None,
            ime_tracker: egui::ime_context::ImeContextTracker::new(),
            ime_pending: None,
            ime_frame_viewport: None,
            ime_viewport: None,
            ime_composition: None,
            ime_terminal_pending: None,
            ime_cancelled: None,
            ime_generation: 0,
            ime_settles_seen: 0,
            ime_interrupt_pending: false,
            ime_reset: HashMap::new(),
        }
    }

    pub fn with_control(mut self, rx: Receiver<ControlRequest>) -> Self {
        self.control_rx = Some(rx);
        self
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), now_ms()));
    }

    /// Turn on the automatic check for a newer release at start-up (desktop shell only; tests and
    /// the web build never touch the network on their own).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn enable_update_checks(&mut self) {
        updates_ui::enable(self);
    }

    /// Start the helper of an update that is ready, so that it installs once the process has
    /// exited. The desktop shell calls it in `on_exit`, which ends the process on macOS before the
    /// app is dropped. Later calls do nothing, and a Nightly launch never starts a stable update.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_pending_update(&mut self) {
        updates_ui::start_pending_update(self);
    }

    /// A message that must be seen wherever the user is: a toast, which also shows over the start
    /// screen and the File tab, where there is no status bar.
    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some(toast::Toast { text: msg.into(), at: now_ms() });
    }

    /// The transient status message while it is fresh; clears it once stale. Both the status bar
    /// and the start screen draw it — the start screen has no status bar, and errors raised there
    /// (a missing recent file, a failed sample) used to vanish (issue #172).
    pub(crate) fn fresh_status(&self) -> Option<&str> {
        // P3(shell-w11): sh.A12
        let (msg, at) = self.status.as_ref()?;
        if now_ms() - at < STATUS_LINGER_MS {
            Some(msg.as_str())
        } else {
            // P3(shell-w11): sh.A12
            let _ = &self.status;
            None
        }
    }

    /// Return the current document count plus the active document uid, so callers can detect a
    /// replacement document rather than only an index change.
    pub(crate) fn docs_key(&self) -> (usize, Option<u64>) {
        // The document uid, not just its index: closing one presentation and opening another
        // must not look like the same document to the Backstage view or a queued input batch.
        (self.session.documents().len(), self.session.active().map(|d| d.uid))
    }

    /// The File tab's view is open over a presentation (not just the start screen with nothing
    /// open).
    pub fn backstage_open(&self) -> bool {
        self.backstage.is_some() && self.session.active().is_some()
    }

    /// Opens the File tab's view on `page` (keeping its state when it is already open).
    pub fn open_backstage(&mut self, page: backstage::Page) {
        let key = self.docs_key();
        match &mut self.backstage {
            Some(b) => b.go(page),
            None => self.backstage = Some(backstage::Backstage::new(page, key)),
        }
    }

    /// Back to the presentation (no effect on the start screen, where nothing is open).
    pub fn close_backstage(&mut self) {
        if self.session.active().is_some() {
            self.backstage = None;
        }
    }

    /// Keeps the File tab's view in step with the open presentations: it closes when one is
    /// opened, created or closed (the result shows), and it is the start screen when none is open.
    fn sync_backstage(&mut self) {
        let key = self.docs_key();
        let has_doc = self.session.active().is_some();
        let stale = self.backstage.as_ref().is_some_and(|b| b.docs != key);
        if has_doc && stale {
            self.backstage = None;
        } else if !has_doc && (stale || self.backstage.is_none()) {
            self.backstage = Some(backstage::Backstage::new(backstage::Page::Home, key));
        }
    }

    /// Background work, run on every logic call (visible, hidden or `run_logic`).
    ///
    /// Only consumed queues and monotonic deadlines live here: control requests, asynchronous
    /// opening/inbox results, screenshot completions/deadlines, AutoRecover pacing and media
    /// clocks. UI events are handled in [`Self::ui`], where a forced hidden paint also arrives.
    pub fn logic(&mut self, ctx: &egui::Context) {
        if !Self::root_viewport_admitted(ctx) {
            log::debug!("ignoring SlideApp::logic for render-only viewport {:?}", ctx.viewport_id());
            return;
        }
        self.tick_hidden_show(ctx, web_time::Instant::now());
        // `raw_input_hook` runs before `App::logic`. In a full pass egui has already built
        // `PointerState` and `keys_down` from every injected event, so retracting the events after
        // this pass would not stop the derived click or key from reaching the UI. Defer instead:
        // a control request, background-open result or inbox file that changes the document,
        // target or modal owner waits until the admitted batch has been consumed by the old
        // target's UI pass. A logic-only callback carries the RawInput into the next full pass
        // (no live `InputState` here), so that pass still drains normally and the next
        // `raw_input_hook` retracts a batch that went stale.
        if !self.synthetic_batch_is_live(ctx) {
            self.drain_control(ctx);
            self.poll_opening();
            #[cfg(not(target_arch = "wasm32"))]
            updates_ui::tick(self, ctx);
            // Inbox results are host file bytes and do not need fonts or a painted frame. A
            // window that starts hidden must still apply a file picked before its first UI pass.
            self.drain_inbox();
        }
        self.drain_screenshots();
        // `raw_input_hook` ran before this logic pass. This is normally a no-op now that
        // target-changing work is deferred for a live batch; it still covers a target change
        // made by other logic, and keeps a logic-only batch pending for the next hook.
        self.retract_synthetic_after_logic(ctx);
        // Queued/settling screenshots force the bounded hidden paints they need; issued ones
        // rely on the screenshot command and the completion callback, with only a deadline wake.
        self.capture.request_paint_if_needed(ctx, web_time::Instant::now());
        if !self.synthetic.is_empty() || !self.synthetic_next.is_empty() || self.synthetic_pending {
            ctx.request_repaint();
        }
        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit_confirmed && self.session.documents().iter().any(|d| d.is_dirty()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.show = None;
            if self.dialog.as_ref().is_none_or(|d| d.id != "quit") {
                self.dialog = Some(dialogs::Dialog::new("quit"));
            }
        }
        self.autosave_if_due(ctx);
        self.tick_media_clock(ctx);
        self.note_settled_composition(ctx);
        // In a full run_ui pass the UI callback after this logic half still owns the pass's final
        // IME descriptor. Only a standalone run_logic callback proves that no custom editor was
        // painted for this tick. Do not infer this from cumulative frame counters or stale
        // geometry.
        if !self.ime_in_ui_pass(ctx) {
            self.finalize_ime_logic(ctx);
        }
    }

    /// Lay out the whole window.
    ///
    /// Every return route, including fonts/layout discards, show mode, modal/Backstage and the
    /// no-document paths, reaches the same outer reset observation and finalizer below. No early
    /// route may publish or inspect IME output on its own.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !Self::root_viewport_admitted(&ctx) {
            log::debug!("ignoring SlideApp::ui for render-only viewport {:?}", ctx.viewport_id());
            return;
        }
        self.ui_inner(ui);
        // The last writer (all panels, dialogs, the custom producer and deferred child windows)
        // has run. Observe the actual custom descriptor for this pass, then reconcile the reset
        // lifetime against the actual committed output. This also runs for discarded passes.
        self.ime_frame_viewport = Some(ctx.viewport_id());
        let custom = self.observe_ime(&ctx);
        self.finalize_ime_reset(&ctx, custom);
    }

    /// Run the admitted root UI pass, including setup gating, panels, canvas, dialogs, overlays, and
    /// show mode.
    fn ui_inner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.ime_frame_viewport = Some(ctx.viewport_id());
        self.ime_pending = None;
        if !self.ui_setup(&ctx) {
            // This pass is discarded for the new fonts. The input events were already consumed
            // by egui, so keep them queued for the next frame instead of silently losing them.
            self.requeue_injected_synthetic();
            return;
        }
        let t0 = now_ms();
        let t = theme::Tokens::get(&ctx);
        self.note_ui_text(&ctx);
        self.media.sync_video_textures(&ctx);
        canvas::trackpad_twist(self, &ctx);
        eyedropper::tick(self, &ctx);
        self.opening_ui(&ctx);
        if self.show.is_some() {
            self.anim_preview = None;
            // P3(shell-w11): ss.A9
            craft::ui::contract::ShowContainer::show(craft::ui::layout_components::Stack::new(), ui, |ui, cx| show::ui(self, ui, cx));
            doc_window::show(self, &ctx);
            self.perf.frame_ms = now_ms() - t0;
            self.ui_end(&ctx);
            return;
        }
        self.sync_backstage();
        self.keyboard(&ctx);
        self.sync_backstage();
        // P3(shell-w11): rb.A2
        craft::ui::contract::ShowContainer::show(craft::ui::layout_components::Stack::new(), ui, |ui, cx| ribbon::title_bar(self, ui, cx));
        if self.backstage.is_none() && self.session.active().is_some() {
            ribbon::show(self, ui);
            status::status_bar(self, ui);
        }
        let now = ui.input(|i| i.time);
        if self.tick_anim_preview(now) {
            ctx.request_repaint();
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.chrome)).show(ui, |ui| {
            if self.backstage.is_some() {
                // File tab: the Backstage view replaces everything below the title bar.
                backstage::show(self, ui);
                return;
            }
            if self.session.active().is_none() {
                return;
            }
            match self.ui.view {
                ViewMode::Sorter => sorter::show(self, ui),
                ViewMode::NotesPage => sorter::notes_page(self, ui),
                ViewMode::Outline | ViewMode::Normal | ViewMode::Reading => {
                    if self.ui.pane.is_some() {
                        panes::show(self, ui);
                    }
                    if self.ui.view == ViewMode::Outline {
                        sorter::outline_pane(self, ui);
                    } else {
                        thumbs::show(self, ui);
                    }
                    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
                        if self.ui.notes {
                            status::notes_pane(self, ui);
                        }
                        canvas::show(self, ui);
                    });
                }
            }
        });
        toast::note_missing_fonts(self);
        toast::show(self, &ctx);
        dialogs::show(self, &ctx);
        #[cfg(not(target_arch = "wasm32"))]
        updates_ui::show(self, &ctx);
        menus::palette(self, &ctx);
        for url in std::mem::take(&mut self.pending_urls) {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if let Some(t) = self.pending_copy.take() {
            ctx.copy_text(t);
        }
        self.drain_requests();
        doc_window::show(self, &ctx);
        self.perf.frame_ms = now_ms() - t0;
        self.ui_end(&ctx);
    }

    pub fn open_url(&mut self, url: &str) {
        self.pending_urls.push(url.to_string());
    }
}

impl crate::SlideApp {
    /// Holds closing while a document needs its closing prompt.
    #[allow(dead_code)] // P3(shell-w11): sh.A3
    pub fn close_decision(&mut self) -> craft::ui::shell::embed::CloseDecision {
        todo!("sh.A3")
    }
}

impl crate::SlideApp {
    /// Flushes settings and runs the platform exit work once.
    #[allow(dead_code)] // P3(shell-w11): sh.A4
    pub fn leave(&mut self) {
        todo!("sh.A4")
    }
}

impl crate::SlideApp {
    /// Derives the canvas geometry from the canvas view.
    #[allow(dead_code)] // P3(shell-w11): cv.A1
    pub fn canvas_rect(&self) -> Option<egui::Rect> {
        todo!("cv.A1")
    }
}

impl crate::SlideApp {
    /// Derives the canvas geometry from the canvas view.
    #[allow(dead_code)] // P3(shell-w11): cv.A1
    pub fn slide_rect(&self) -> Option<egui::Rect> {
        todo!("cv.A1")
    }
}

impl crate::SlideApp {
    /// Derives the canvas geometry from the canvas view.
    #[allow(dead_code)] // P3(shell-w11): cv.A1
    pub fn canvas_scale(&self) -> f32 {
        todo!("cv.A1")
    }
}

impl SlideApp {
    /// Installs the runtime, app icons, fonts and looks, and opens the platform settings store.
    /// Keeps the installed host and builds spelling jobs over its shared job service.
    pub fn new(ctx: &egui::Context, platform: crate::Platform) -> Result<SlideApp, AppError> {
        let _ = (ctx, platform);
        todo!("sh.A2")
    }
}

/// A startup failure while installing the runtime or building the command catalogue.
#[derive(Debug)]
#[non_exhaustive]
pub enum AppError {
    /// The runtime could not be installed.
    Install(craft::ui::runtime::InstallError),
    /// The initial command catalogue could not be built.
    Catalog(String),
}

impl From<craft::ui::runtime::InstallError> for AppError {
    fn from(error: craft::ui::runtime::InstallError) -> Self {
        let _ = error;
        todo!("sh.A2")
    }
}
impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let _ = f;
        todo!("sh.A2")
    }
}
impl std::error::Error for AppError {}

pub(crate) use files::FileOperation;

impl SlideApp {
    // P3(shell-w11): sh.A5
    /// Input that belongs to the pass about to run: native dropped files and one synthetic
    /// control-channel batch. The synthetic batch is injected at most once; while it is
    /// unacknowledged, later passes cannot replay it. A document, canvas, focus or modal change
    /// drops the whole queued batch rather than typing into the wrong place.
    ///
    /// The hook always injects into the `RawInput`; it does not try to guess whether eframe will
    /// run this as a full or a logic-only pass. `run_logic` does not consume events but eframe
    /// carries the whole `RawInput` into the next full pass, so an already-injected batch is
    /// retracted at the next hook if a control request changed the target, and otherwise is
    /// delivered exactly once in the next real UI pass. `ViewportInfo::visible()` is not a phase
    /// signal: a hidden root still gets a full pass for a screenshot or `RequestPaintWhileHidden`.
    pub fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(not(target_arch = "wasm32"))]
        for f in std::mem::take(&mut raw.dropped_files) {
            let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "dropped file".into());
            match f.bytes() {
                // P3(shell-w11): sh.A23
                Ok(bytes) => self.open_or_insert_bytes(&name, bytes),
                Err(e) => self.set_status(e),
            }
        }
        let focus = ctx.memory(|m| m.focused());
        if self.synthetic_pending {
            // P3(shell-w11): sh.A21
            let current = self.input_target_base();
            if self.synthetic_target != Some(current) || focus != self.synthetic_focus {
                // eframe keeps the whole RawInput from a logic-only pass in `pending_raw_input`
                // and appends the next host input to it. The events are already in `raw.events`;
                // clearing only the unsent queue would still deliver the stale click or key into
                // the new document on the next full pass. Retract exactly the batch we appended.
                // P3(shell-w11): sh.A5
                let _ = self.drain_synthetic_from(&mut raw.events);
                // P3(shell-w11): sh.A5
                self.clear_synthetic_batch();
                // New control input queued for the current target while the stale batch was in
                // flight is a separate batch; keep it instead of clearing it with the old one.
                self.promote_next_synthetic();
            } else {
                // This RawInput is the carrier for the next pass, and eframe refreshes its time
                // on every call. Record the current time so `retract_synthetic_after_logic` can
                // tell this full pass's live `InputState` from a logic-only callback's stale one.
                self.synthetic_injected_time = raw.time;
            }
        }
        if self.synthetic_pending || self.synthetic.is_empty() {
            return;
        }
        // P3(shell-w11): sh.A21
        let current = self.input_target_base();
        if self.synthetic_target != Some(current) {
            // The batch was queued for a document/slide/canvas that has since changed.
            self.synthetic.clear();
            self.synthetic_target = None;
            self.promote_next_synthetic();
            if self.synthetic.is_empty() {
                return;
            }
            if self.synthetic_target != Some(current) {
                // The newer batch is stale too: drop it rather than delivering it to this target.
                self.synthetic.clear();
                self.synthetic_target = None;
                self.synthetic_next.clear();
                self.synthetic_next_target = None;
                return;
            }
        }
        self.synthetic_generation = self.synthetic_generation.wrapping_add(1).max(1);
        log::debug!("injecting synthetic input batch {}", self.synthetic_generation);
        let n = match self.synthetic.first() {
            Some(egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }) => 1,
            _ => self.synthetic.iter().position(|e| matches!(e, egui::Event::Key { pressed: false, .. })).map_or(self.synthetic.len(), |i| i + 1),
        };
        let n = n.min(self.synthetic.len());
        let batch: Vec<egui::Event> = self.synthetic.drain(..n).collect();
        let at = raw.events.len();
        raw.events.extend(batch.iter().cloned());
        self.synthetic_injected = batch;
        self.synthetic_injected_at = Some(at);
        self.synthetic_injected_time = raw.time;
        self.synthetic_pending = true;
        self.synthetic_focus = focus;
    }
}
