pub(crate) mod catalog;
pub(crate) mod scheme;

use super::camera;
use super::state::{FilePlace, FilePurpose, LocatedPlace, RECENT_MAX, ViewMode};
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{
    AnimPreview, FileTarget, HashMap, InputTarget, Perf, Platform, Session, SlideApp, Target, UiRequest, Value, backstage, dialogs, doc_window, json,
    media, menus, preview, qat, ribbon, show, sorter, status, toast,
};
use crate::screen;
use craft::ui::contract::{Bind, CommandSet as _, Tracked};
use craft::ui::runtime::commands::{CommandGate, CommandInput};
use craft::ui::runtime::env::{Scale, WindowKey};
use craft::ui::runtime::frame::FrameInput;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::{AppShell, PageKind, Slot, SlotSize, embed};

pub(crate) mod clipboard;
mod commands;
mod control;
pub(crate) mod files;
mod frame;
mod input;
mod keys;
mod playback;

pub(crate) use commands::GRID_SPACING_RANGE;
pub(crate) use control::AgentInput;
pub(crate) use files::FileOperation;
#[cfg(test)]
pub(crate) use files::web_image_files;
pub(crate) use keys::QAT_CLAIMS;
pub use keys::key_name;
pub(crate) use playback::second_display;

/// How long a transient status message stays visible.
const STATUS_LINGER_MS: f64 = 6000.0;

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
        Self::Install(error)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Install(error) => write!(f, "{error}"),
            Self::Catalog(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for AppError {}

/// The app's font stack: the embedded craft-fonts faces, egui's monochrome emoji face as the fallback for every
/// family (the comment reactions and other emoji text) and Hack for symbols such as ◀. Every window that draws the
/// app's text installs this one.
pub(crate) fn ui_fonts() -> craft::ui::fonts::UiFonts<'static> {
    let faces: Vec<_> = deckcraft_fonts::CRAFT_FONTS
        .iter()
        .map(|face| craft::ui::fonts::EmbeddedFace {
            family: face.family,
            style: face.style,
            scripts: face.scripts,
            index: 0,
            bytes: face.bytes,
            role: None,
        })
        .collect();
    // craft-fonts has no emoji face.
    let mut emoji = craft::ui::fonts::Emoji::default();
    emoji.monochrome = craft::ui::fonts::noto_emoji();
    craft::ui::fonts::UiFonts::new(&craft::ui::fonts::I18nScripts)
        .craft_faces(&faces)
        .emoji(emoji)
        .egui_face("Hack", &[craft::ui::fonts::FontRef::proportional()])
}

/// The context key holding whether a close request waits for a screen take.
fn pending_close_key() -> egui::Id {
    egui::Id::unique("deckcraft-pending-close")
}

impl SlideApp {
    /// Installs one window's runtime, fonts, host services and persisted preferences.
    pub fn new(ctx: &egui::Context, platform: Platform) -> Result<Self, AppError> {
        crate::icons::register();
        let Platform { mut install, host, settings: location, intake, audio_out, mut services, control, frame, at_exit } = platform;
        let camera = services.camera.take().unwrap_or_else(|| Box::new(deckcraft_media::camera::NoCamera));
        install.jobs = Some(host.jobs_shared().clone());
        let fonts = ui_fonts().ui_language(host.language_code());
        embed::install(ctx, install, &fonts)?;
        host.clone().install(ctx);

        let mut options = craft::settings::OpenOptions::<crate::settings::DeckSettings>::new(location);
        #[cfg(not(target_arch = "wasm32"))]
        {
            use craft::settings::Settings as _;
            let portable = craft::settings::Portable {
                markers: crate::settings::DeckSettings::PORTABLE_MARKERS,
                dir: crate::settings::DeckSettings::PORTABLE_DIR,
            };
            let resolved = craft::settings::paths::resolve_named(
                crate::settings::DeckSettings::APP_ID,
                crate::settings::DeckSettings::FOLDER_NAME,
                &portable,
                &options.location,
                &options.probe,
            );
            if let Some(dir) = resolved.dir {
                options.location = craft::settings::Location::Dir(dir.clone());
                options.legacy = crate::settings::legacy(&dir);
            } else {
                options.location = craft::settings::Location::Memory;
            }
        }
        #[cfg(target_arch = "wasm32")]
        if options.location != craft::settings::Location::Memory {
            options.legacy = crate::settings::legacy(std::path::Path::new(""));
        }
        let (store, report) = craft::settings::SettingsStore::open_with(options);
        // PLAN: assumed DeckSettings { ui: UiState, prefs: Prefs } (shell-w12)
        let saved = store.get().clone().sanitized();
        let mut session = Session::default();
        session.prefs = saved.prefs;
        // The screen-capture device belongs to the engine: the session owns the take.
        session.set_screen_host(services.screen_in.take());
        // Commands that come from this window may capture the screen; an automation caller may not.
        session.set_ui_caller(true);
        let catalog = catalog::build(&session, 1).map_err(AppError::Catalog)?;
        let wake_ctx = ctx.clone();
        let wake = craft::host::Wake::new(move || wake_ctx.request_repaint());
        let intake = intake.or_else(|| Some(craft::platform::open::FileIntake::new(wake.clone()).0));
        let notices = craft::ui::notices::NoticeCenter::new().wake(wake.clone());
        let squiggles = crate::squiggles::Squiggles::new(host.jobs_shared().clone(), wake.clone());
        #[cfg(not(target_arch = "wasm32"))]
        // PLAN: assumed OpeningJobs::new(Arc<dyn Jobs>, Wake) -> OpeningJobs (shell-w3)
        let opening_jobs = crate::opening::OpeningJobs::new(host.jobs_shared().clone(), wake);
        let mut app = Self {
            host,
            control,
            control_roots: None,
            agent_input: None,
            #[cfg(not(target_arch = "wasm32"))]
            agents: None,
            autosave: None,
            notices,
            palette_open: false,
            palette_recents: Vec::new(),
            palette_state: Default::default(),
            guide_selection: Default::default(),
            catalog,
            injected_target: None,
            twist_frame: None,
            clock: Default::default(),
            frame_now: 0.0,
            frame_at: None,
            close_take_refused: false,
            frame_time: 0.0,
            root: crate::theme::root_env(),
            #[cfg(not(target_arch = "wasm32"))]
            opening_jobs,
            dialogs: Default::default(),
            format_pane: Default::default(),
            anim_pane: Default::default(),
            fill_editor: Default::default(),
            comments_pane: Default::default(),
            pane_menu: None,
            smartart_focus: None,
            smartart_button_focus: None,
            slide_reveal: None,
            insert_zoom: Default::default(),
            smooth_corners: Default::default(),
            host_answers: Vec::new(),
            icon_sheet: None,
            canvas_view: craft::behavior::CanvasView::new(egui::Rect::NOTHING, craft::behavior::kurbo::Point::ZERO, 1.0),
            picture: Default::default(),
            ruler_tab_kind: Default::default(),
            canvas_menu: None,
            caret_blink: None,
            selection_ime: Default::default(),
            last_fill: json!("accent1"),
            last_outline: json!("tx1"),
            last_font_color: None,
            table_pen: json!({"width": 1.0}),
            session,
            services,
            ui: saved.ui,
            squiggles,
            thesaurus_query: String::new(),
            presenter_disabled: false,
            hide_about_community_link: false,
            show: None,
            anim_preview: None,
            reuse_target: None,
            media: media::MediaHost::new(audio_out),
            camera_preview: camera::Preview::new(camera),
            record: crate::record::Recorder::default(),
            screen: Default::default(),
            status: None,
            status_message: None,
            standing_status: None,
            toast: None,
            toast_queue: Vec::new(),
            opening: None,
            fonts_noted: Default::default(),
            perf: Perf { frame_ms: 0.0, render_ms: 0.0 },
            show_instance: 0,
            eyedropper: None,
            integrated_titlebar: !matches!(frame, craft::window::policy::Frame::Native),
            inset_titlebar: matches!(frame, craft::window::policy::Frame::Inset(_)),
            backstage: None,
            pending_urls: Vec::new(),
            media_seen: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            print_previews: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            updates_rt: Default::default(),
            selpane: Default::default(),
            align_to: None,
            doc_window: None,
            sorter: Default::default(),
            recent_checked: HashMap::new(),
            pending_files: Vec::new(),
            host_start: None,
            store,
            intake,
            at_exit,
            left: false,
        };
        for error in report.section_errors {
            app.notify(format!("{}: {}", error.section, error.message));
        }
        Ok(app)
    }

    /// Hide the community link in About for an embedding Web page.
    pub fn hide_about_community_link(&mut self) {
        self.hide_about_community_link = true;
    }

    /// Removes temporary PDFs created for printing.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cleanup_print_previews(&mut self) {
        self.print_previews.cleanup();
    }

    /// Holds the close request until dirty presentations have passed the closing guard.
    pub fn close_decision(&mut self) -> embed::CloseDecision {
        crate::panels::flush_alt_text(self);
        // A focused Record script is in-memory unsaved work: write the owning draft before the
        // dirty check so the Quit question covers it. A failed write keeps the window open and is
        // answered by the owner's prompt rather than dropped.
        let active = self.session.active().map(|doc| doc.uid);
        let notes_uid = self
            .show
            .as_ref()
            .and_then(|show| show.doc_uid.or(active))
            .filter(|uid| crate::show::has_unsaved_notes(self.show.as_ref(), active, *uid));
        let mut notes_failed = false;
        if let Some(uid) = notes_uid
            && let Err(reason) = crate::show::flush_record_notes(self, Some(uid))
        {
            self.set_status(reason);
            notes_failed = true;
        }
        // A recorded take belongs to the presentation the show was opened over. Other clean
        // presentations need no question just because that one has unsaved recording work.
        let take_uid = self
            .show
            .as_ref()
            .filter(|show| show.has_unsaved_take())
            .and_then(|show| show.doc_uid.or_else(|| self.session.active().map(|doc| doc.uid)));
        // A recording whose presentation or slide is gone gets its own Save/Discard/Cancel prompt
        // instead of being attributed to whichever presentation happens to be active.
        let audio_uid = if self.audio_recording() { self.audio_owner_uid() } else { None };
        // An orphaned recording is answered first: its Save inserts the recording on the active
        // presentation, so that presentation's own Save must come after it, not before it.
        let mut dirty = Vec::new();
        if self.audio_orphaned() {
            dirty.push(crate::record::ORPHAN_AUDIO_UID);
        }
        dirty.extend(
            self.session
                .documents()
                .iter()
                .filter(|doc| {
                    doc.is_dirty() || take_uid == Some(doc.uid) || audio_uid == Some(doc.uid) || (notes_failed && notes_uid == Some(doc.uid))
                })
                .map(|doc| doc.uid),
        );
        if (!dirty.is_empty() || self.audio_recording()) && !self.quit_allowed() {
            if self.dialogs.closing.is_none() && !dirty.is_empty() {
                self.start_closing(craft::quit::CloseScope::Quit, dirty);
            }
            embed::CloseDecision::Hold
        } else {
            embed::CloseDecision::Close
        }
    }

    /// Completes the platform exit record, settings, update and preview cleanup once.
    pub fn leave(&mut self) {
        if std::mem::replace(&mut self.left, true) {
            return;
        }
        if let Some(at_exit) = self.at_exit.take() {
            at_exit();
        }
        self.sync_settings();
        if let Err(error) = self.store.flush() {
            log::error!("Could not save settings: {error}");
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.start_pending_update();
            self.cleanup_print_previews();
        }
    }

    /// Displays a transient message in the status bar.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), self.clock.now() * 1000.0));
        self.status_message = None;
    }

    /// A status message built from a template: `status` holds its English text, and the status
    /// bar shows it in the interface language (#2110).
    pub fn set_status_message(&mut self, msg: crate::i18n::Message) {
        self.status = Some((msg.english(), self.clock.now() * 1000.0));
        self.status_message = Some(msg);
    }

    /// Set the notice shown whenever there is no fresh status message (see [`Self::shown_status`]).
    pub fn set_standing_status(&mut self, msg: impl Into<String>) {
        self.standing_status = Some(msg.into());
    }

    /// What the status bar and the start screen show: the fresh status message, or else the
    /// standing notice.
    pub fn shown_status(&mut self) -> Option<String> {
        self.shown_fresh_status().or_else(|| self.standing_status.clone())
    }

    /// Enables the desktop's automatic release check.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn enable_update_checks(&mut self) {
        updates_ui::enable(self);
    }

    /// Starts the prepared update helper after settings have been saved.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_pending_update(&mut self) {
        updates_ui::start_pending_update(self);
    }

    /// Posts a notice through the next shell pass, including over the File and show pages.
    pub fn notify(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if self.toast.as_ref().is_some_and(|t| t.sticky) {
            // A failure the user must read stays up; this notice waits behind it.
            if !crate::toast::note(self, msg.clone()) {
                // The waiting queue is bounded; hand the overflow to the notice center rather
                // than dropping a message such as a later file-opening error.
                self.notices.enqueue(craft::ui::notices::PostedNotice::new(msg));
            }
        } else {
            self.notices.enqueue(craft::ui::notices::PostedNotice::new(msg));
        }
    }

    /// Returns a status message only while its six-second linger is active.
    pub(crate) fn fresh_status(&self) -> Option<&str> {
        let (msg, at) = self.status.as_ref()?;
        (self.clock.now() * 1000.0 - at < STATUS_LINGER_MS).then_some(msg.as_str())
    }

    /// [`Self::fresh_status`] in the interface language, for drawing (#2110). A message set from a
    /// template is filled in now; any other is looked up as it is, so the UI's fixed messages and
    /// the engine's follow the language too. The control channel reads the English `status`.
    pub(crate) fn shown_fresh_status(&self) -> Option<String> {
        let msg = self.fresh_status()?;
        Some(match &self.status_message {
            Some(m) if m.english() == msg => m.shown(),
            _ => crate::i18n::tc("@msg", msg).to_string(),
        })
    }

    /// The document count and active uid distinguish document replacement from index changes.
    pub(crate) fn docs_key(&self) -> (usize, Option<u64>) {
        (self.session.documents().len(), self.session.active().map(|d| d.uid))
    }

    /// Whether the File view is open over a presentation.
    pub fn backstage_open(&self) -> bool {
        self.backstage.is_some() && self.session.active().is_some()
    }

    /// Opens the File view on `page`, retaining its state across page navigation.
    pub fn open_backstage(&mut self, page: backstage::Page) {
        let key = self.docs_key();
        match &mut self.backstage {
            Some(b) => b.go(page),
            None => self.backstage = Some(backstage::Backstage::new(page, key)),
        }
    }

    /// Returns to the presentation; the start page stays when nothing is open.
    pub fn close_backstage(&mut self) {
        if self.session.active().is_some() {
            self.backstage = None;
        }
    }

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

    /// Supplies commands and root values once before the frame's first input pass.
    /// Additional layout passes read that input and apply only their own events.
    pub fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Commands the keys and clicks an agent queued fire here, held to its folders.
        let roots = self.agent_scope();
        deckcraft_engine::file_access::confine(roots.as_ref(), || self.input_pass(ctx, raw));
    }

    fn input_pass(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.withdraw_if_retargeted(ctx);
        if !Self::root_viewport_admitted(ctx) {
            return;
        }
        if let Some(time) = raw.time.filter(|time| time.is_finite()) {
            self.frame_time = time;
        }
        if WindowHost::of(ctx).injected_idle() {
            self.drain_control(ctx);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(intake) = &self.intake {
            let dropped = std::mem::take(&mut raw.dropped_files)
                .into_iter()
                .map(|file| craft::platform::open::DroppedFile {
                    path: Some(file.path().to_owned()),
                    name: file.path().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                    bytes: None,
                })
                .collect();
            intake.sender().dropped(dropped);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = raw;
        embed::before_input(ctx, |output| {
            for fired in &output.fired {
                self.fire(ctx, fired);
            }
            let states = Tracked::new(catalog::command_states(self));
            let commands = CommandInput::new()
                .catalog(self.catalog.clone())
                .states(&states)
                .gate(CommandGate::new(self.session.active().is_some(), |has_doc, command| {
                    *has_doc
                        || *command == craft::ui::runtime::commands::CommandRef::from(craft::menu::ribbon::BackstageCommands::Back)
                        || catalog::START_SCREEN.contains(&command.id.as_str())
                }))
                .paste_reads_clipboard(true);
            // PLAN: plan error: InterfaceScale::apply is absent; runtime::frame::set_input applies this root Scale.
            let mut root = self.root.clone().scale(Scale::new(self.ui.ui_scale));
            root.mode = match self.ui.brightness {
                crate::Brightness::Light => craft::theme::ModeChoice::Light,
                crate::Brightness::Dark => craft::theme::ModeChoice::Dark,
            };
            root.values.set(craft::ui::primitives::FlagMark::Wave);
            root.values.set(super::state::editor_zoom_scheme(ctx.pixels_per_point()));
            let mut input = FrameInput::new(root).commands(commands);
            input.host = craft::host::Host::try_of_ctx(ctx);
            input
        });
    }

    /// A screen take is still on the encoder: recording, or having its file written after Stop.
    /// Either state needs [`Session::screen_tick`], since the finished take is only inserted there.
    pub(crate) fn screen_take_busy(&self) -> bool {
        self.session.screen.is_recording() || self.session.screen.is_finishing()
    }

    /// A close request is waiting for a screen take to land (see [`Self::logic_pass`]).
    fn pending_close(&self, ctx: &egui::Context) -> bool {
        ctx.data(|d| d.get_temp::<bool>(pending_close_key()).unwrap_or(false))
    }

    fn set_pending_close(&self, ctx: &egui::Context, pending: bool) {
        ctx.data_mut(|d| d.insert_temp(pending_close_key(), pending));
    }

    /// Whether the commands this pass runs come from the window: input the control channel
    /// injected (a synthetic click's or key's command) is automation, so it may not start screen
    /// capture while the window host still has that batch queued.
    fn sync_ui_caller(&mut self, ctx: &egui::Context) {
        self.session.set_ui_caller(WindowHost::of(ctx).injected_idle());
    }

    /// Record a pass's frame clock, keeping the wall anchor from the last pass so a start
    /// between passes maps the elapsed wall time onto the same clock.
    pub(crate) fn observe_frame_clock(&mut self, now: f64) {
        if now.is_finite() && now > self.frame_now {
            self.frame_now = now;
            self.frame_at = Some(web_time::Instant::now());
        } else if self.frame_at.is_none() {
            self.frame_at = Some(web_time::Instant::now());
        }
    }

    /// The UI clock in seconds, the take's own time base.
    pub(crate) fn monotonic_secs() -> f64 {
        craft::platform::clock::monotonic_ms() as f64 / 1000.0
    }

    /// Pumps background work even while the window is hidden, then runs its one close path.
    pub fn logic(&mut self, ctx: &egui::Context) {
        let roots = self.agent_scope();
        deckcraft_engine::file_access::confine(roots.as_ref(), || self.logic_pass(ctx));
    }

    fn logic_pass(&mut self, ctx: &egui::Context) {
        if !Self::root_viewport_admitted(ctx) {
            return;
        }
        self.observe_frame_clock(craft::ui::runtime::frame::clock(ctx));
        self.sync_ui_caller(ctx);
        if WindowHost::of(ctx).injected_idle() {
            self.drain_intake(ctx);
            self.poll_opening();
            #[cfg(not(target_arch = "wasm32"))]
            updates_ui::tick(self, ctx);
            self.take_file_answers();
        }
        // AutoRecover writes the app's own folder, also while an agent's input is handled.
        deckcraft_engine::file_access::unconfined(|| self.autosave_if_due(ctx));
        self.tick_media_clock();
        // A new close request is a fresh attempt: clear stale screen-take failures BEFORE this
        // pass's tick can produce a new failure that the close handler must still consume, and
        // retry a retained take that a previous close refused.
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing {
            self.close_take_refused = false;
            self.session.screen_insert_failed = false;
            self.session.screen_finish_failed = false;
        }
        // A take keeps the encoder busy until its file is written: tick it while it records or
        // finishes, so a stopped take is collected and inserted instead of being left behind in
        // the worker. The repaint keeps the UI live while the worker writes the file.
        if self.screen_take_busy() {
            self.session.screen_tick(Self::monotonic_secs());
            // While a take captures, wake at its own interval instead of a fixed 60 fps: the
            // encoder has nothing new to give faster than that. Finishing is a short wait for the
            // worker's file, so it keeps the quick repaint.
            let ms = if self.session.screen.is_recording() { u64::from(1000 / self.session.screen.fps().max(1)).max(16) } else { 16 };
            ctx.request_repaint_after(std::time::Duration::from_millis(ms));
        }
        // A screen recording is not part of the document until it is inserted: on a close request
        // stop it here, so closing the window keeps the take and the insert makes the deck dirty
        // (which then asks the user), instead of dropping the worker with an unfinished MP4 in the
        // temp folder. An ordinary take keeps recording: nothing here stops it without a close.
        if closing {
            self.set_pending_close(ctx, true);
        }
        let pending = self.pending_close(ctx);
        let continued = pending && !closing;
        if (closing || pending) && self.screen_take_busy() {
            if self.session.screen.is_recording() {
                let _ = self.session.execute("show.screenRecord", &serde_json::json!({"action": "stop"}));
            }
            self.session.screen_tick(Self::monotonic_secs());
            if self.screen_take_busy() {
                // The take has not landed yet: cancel this close and wait for the next pass, or the
                // platform closes the window before the take is inserted.
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
                return;
            }
        }
        if closing || pending {
            self.set_pending_close(ctx, false);
            if std::mem::take(&mut self.session.screen_insert_failed) {
                // The take landed but could not be inserted: keep the window up over the kept file
                // for this close request only; the next close asks the normal question.
                self.set_status("The screen recording could not be inserted; the take is kept on disk");
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }
            if std::mem::take(&mut self.session.screen_finish_failed) {
                // The encoder could not write the take's file: keep the window up for this close
                // request so the failure message is on screen, and let the next close ask again.
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }
            if continued {
                // The close was deferred while the take finished; carry it through the normal
                // close guard in this same pass (the insert made the deck dirty, so this opens
                // the save prompt instead of forgetting the close).
                if self.close_decision() == embed::CloseDecision::Close {
                    self.leave();
                    WindowHost::of(ctx).act(egui::ViewportId::ROOT, craft::ui::runtime::windows::WindowAction::Close);
                }
                return;
            }
        }
        self.poll_camera(ctx);
        self.tick_audio_recording();
        self.tick_hidden_show(ctx, web_time::Instant::now());
        // Hidden authored cues can start a voice after the media clock was ticked.
        if self.media.publish_status(&mut self.session) {
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
        // Exit work must finish before the platform quits inside this callback.
        embed::logic(ctx, || {
            let decision = self.close_decision();
            if decision == embed::CloseDecision::Close {
                self.leave();
            }
            decision
        });
    }

    /// Lays out the title, ribbon, status and document, or the one active full-window page.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.observe_frame_clock(craft::ui::runtime::frame::clock(ui.ctx()));
        let roots = self.agent_scope();
        deckcraft_engine::file_access::confine(roots.as_ref(), || self.ui_pass(ui));
        self.settle_agent_input(ui.ctx());
    }

    fn ui_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !Self::root_viewport_admitted(&ctx) {
            return;
        }
        self.sync_ui_caller(&ctx);
        self.frame_time = ctx.input(|input| input.time);
        // The language every label this pass draws is looked up in (Preferences › Language).
        let lang = crate::i18n::Lang::from_pref(&self.ui.language);
        crate::i18n::set_current(lang);
        // craft-ui draws its own words and `Word` labels in the host's language: a new host on a switch.
        let host_lang = crate::i18n::host_lang(lang);
        if self.host.i18n().is_some() && self.host.lang() != host_lang {
            self.host = self.host.with_lang(host_lang);
            self.host.clone().install(&ctx);
        }
        let started = craft::platform::clock::monotonic_ms();
        // The Alt Text pane commits its draft when it is not drawn: a closed pane, a view that
        // hides it or a pane that took another object must not drop a typed description.
        self.ui.alt_text_shown = false;
        self.media.sync_video_textures(&ctx);
        self.sync_backstage();
        self.keyboard(&ctx);
        // The screen recorder's own window (the capture controls) rides on the app's pass.
        screen::window(self, &ctx);
        self.sync_backstage();
        // The preview clock reads the frame's time once, in the pass that receives the frame's input; a rerun pass of
        // the same frame shows the same moment.
        if self.show.is_some() {
            self.anim_preview = None;
        } else if ctx.current_pass_index() == 0 && self.tick_anim_preview(ctx.input(|i| i.time)) {
            ctx.request_repaint();
        }
        let show_page = self.show.is_some();
        let page_kind = match self.show.as_ref() {
            Some(show) => {
                let doc = show.doc_uid.and_then(|uid| self.session.documents().iter().find(|d| d.uid == uid)).or_else(|| self.session.active());
                doc.map_or(PageKind::BelowTitle, |doc| show.page_kind(&doc.doc, self.services.presenter.is_some()))
            }
            None => PageKind::BelowTitle,
        };
        let page_scope = if show_page { show::SHOW_SCOPE } else { craft::menu::ribbon::BackstageCommands::SCOPE };
        let editor = !show_page && self.backstage.is_none() && self.session.active().is_some();
        AppShell::new(WindowKey::main())
            .title_bar(|_| None, |ui, cx, app| ribbon::title_bar(app, ui, cx))
            .top(Slot::new("ribbon").label("Ribbon").visible(editor).size(SlotSize::Content), |_| None, |ui, _, app| ribbon::show(app, ui))
            .status(editor, |_| None, |ui, _, app| status::status_bar(app, ui))
            .page(
                show_page || self.backstage.is_some(),
                page_scope,
                |_| None,
                |ui, cx, app| {
                    if app.show.is_some() {
                        show::ui(app, ui, cx);
                    } else {
                        backstage::page(app, ui, cx);
                    }
                    app.shell_body_end(ui);
                },
            )
            .page_kind(page_kind)
            .body(|ui, _, app| {
                if app.session.active().is_some() {
                    match app.ui.view {
                        ViewMode::Sorter => sorter::show(app, ui),
                        ViewMode::NotesPage => sorter::notes_page(app, ui),
                        _ => crate::panels::show_editor(app, ui),
                    }
                }
                app.shell_body_end(ui);
            })
            .show(ui, self);
        if !self.ui.alt_text_shown {
            crate::panels::flush_alt_text(self);
        }
        self.perf.frame_ms = craft::platform::clock::monotonic_ms() - started;
        self.issue_captures(ui);
    }

    fn shell_body_end(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.opening_ui(ui);
        // PLAN: assumed doc_window::show(&mut SlideApp, &mut Ui) (shell-w3)
        doc_window::show(self, ui);
        toast::note_missing_fonts(self);
        toast::show(self, &ctx);
        crate::record::bar(self, &ctx);
        if self.palette_open {
            let entries = menus::palette_entries(&self.session);
            let env = craft::ui::runtime::env::Env::of(ui);
            let view = env.view();
            let index = craft::ui::menu::search::SearchIndex::new(
                &view,
                &entries,
                &craft::ui::menu::search::Synonyms::of(&view.words::<craft::ui::menu::search::SearchWords>()),
            );
            let out = craft::ui::patterns::panels::CommandPalette::new(tl!("Command Palette"), &entries, &index, Bind::bound(&mut self.palette_open))
                .state(Bind::bound(&mut self.palette_state))
                .recents(Bind::bound(&mut self.palette_recents))
                .show(ui);
            if let Some(command) = out.refused {
                self.palette_open = false;
                self.set_status(craft::ui::runtime::commands::resolve(&ctx, command).hint.as_deref().unwrap_or("Command unavailable"));
            }
        }
        if let Some(filter) = self.icon_sheet.clone()
            && !crate::icon_sheet::window(ui, &filter)
        {
            self.icon_sheet = None;
        }
        self.drain_requests();
        dialogs::pump(self, &ctx);
        self.sync_settings();
        let now = web_time::Instant::now();
        let saved = self.store.tick(now);
        if let Some(deadline) = saved.next_deadline {
            ctx.request_repaint_after(deadline.saturating_duration_since(now));
        }
        if let craft::settings::SaveStatus::Failed(error) = saved.status {
            self.set_status_message(crate::i18n::Message::Fmt("Could not save settings: {error}", vec![("error", error.to_string())]));
        }
        self.notices.clone().show(ui);
        for url in std::mem::take(&mut self.pending_urls) {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
    }

    fn sync_settings(&mut self) {
        self.store.update(|saved| {
            saved.ui.clone_from(&self.ui);
            saved.prefs.clone_from(&self.session.prefs);
        });
    }

    /// OS arrivals wait for injected input to finish so a late file cannot retarget its events. Taking the queue
    /// empties it once; additional layout passes neither poll this queue nor replay its arrivals.
    fn drain_intake(&mut self, ctx: &egui::Context) {
        use craft::platform::open::Intake;
        let arrivals = self.intake.as_ref().map(|intake| intake.take()).unwrap_or_default();
        for arrival in arrivals {
            match arrival {
                Intake::Open(paths) => {
                    let mut names = Vec::new();
                    for path in paths {
                        if let Some(path) = path.to_str() {
                            names.push(path.to_owned());
                        } else {
                            self.set_status("The file path is not valid Unicode; rename the file and open it again.");
                        }
                    }
                    self.open_from_system(&names);
                }
                Intake::Dropped { files, .. } => {
                    for file in files {
                        let bytes = match (file.bytes, file.path) {
                            (Some(bytes), _) => Ok(bytes.to_vec()),
                            (None, Some(path)) => match path.to_str() {
                                Some(path) => deckcraft_engine::io::read_file_with(
                                    path,
                                    |path| self.host.files().read_metadata(std::path::Path::new(path)).map_err(|error| error.to_string()),
                                    |path| self.host.files().read(std::path::Path::new(path)).map_err(|error| error.to_string()),
                                ),
                                None => Err("The dropped file path is not valid Unicode".into()),
                            },
                            (None, None) => Err("The dropped file has no readable content".into()),
                        };
                        match bytes {
                            Ok(bytes) => self.open_or_insert_bytes(&file.name, bytes),
                            Err(error) => self.set_status(error),
                        }
                    }
                }
                Intake::Bytes { name, bytes, .. } => self.open_or_insert_bytes(&name, bytes.to_vec()),
                Intake::Quit => {
                    WindowHost::of(ctx).act(egui::ViewportId::ROOT, craft::ui::runtime::windows::WindowAction::Close);
                }
                Intake::OpenFor { action, .. } => self
                    .set_status_message(crate::i18n::Message::Fmt("Unsupported system file action: {action}", vec![("action", action.to_string())])),
            }
        }
    }

    /// The canvas region in screen points, absent before its first layout.
    pub fn canvas_rect(&self) -> Option<egui::Rect> {
        let rect = self.canvas_view.rect;
        (rect.is_finite() && rect.is_positive()).then_some(rect)
    }

    /// The slide's screen bounds derived from the active document and canvas transform.
    pub fn slide_rect(&self) -> Option<egui::Rect> {
        self.canvas_rect()?;
        let doc = &self.session.active()?.doc;
        let size = doc.slide_size;
        let corners = self.canvas_view.quad(craft::behavior::kurbo::Rect::new(0.0, 0.0, size.width, size.height));
        Some(egui::Rect::from_points(&corners))
    }

    /// Screen points per slide point, from the canvas's authoritative view.
    pub fn canvas_scale(&self) -> f32 {
        self.canvas_view.zoom as f32
    }

    fn root_viewport_admitted(ctx: &egui::Context) -> bool {
        ctx.viewport_id() == egui::ViewportId::ROOT
    }

    /// Reveals a file without blocking layout; a failure uses the window's notice policy and wake.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reveal_file(&mut self, path: std::path::PathBuf) {
        let notices = self.notices.clone();
        self.host.jobs_shared().spawn(
            "reveal file",
            Box::new(move || {
                if let Err(error) = craft::platform::open::reveal(&path) {
                    notices.enqueue(craft::ui::notices::PostedNotice::new(error));
                }
            }),
        );
    }

    /// Opens a URL after the shell's controls have finished the pass.
    pub fn open_url(&mut self, url: &str) {
        self.pending_urls.push(url.to_owned());
    }
}

#[cfg(test)]
mod tests {
    /// A close request that waits for a screen take is recorded in the context and read again on a
    /// later pass, when the take lands: the value has to survive the end of the frame that set it.
    #[test]
    fn a_pending_close_survives_the_next_frame() {
        let app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let ctx = egui::Context::default();
        app.set_pending_close(&ctx, true);
        let mut pending = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ctx| pending = app.pending_close(ctx));
        out.textures_delta.clear();
        assert!(pending, "the close request is still pending on the next frame");
    }
}
