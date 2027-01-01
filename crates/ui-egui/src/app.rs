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
use craft::ui::contract::{Bind, CommandSet as _, Tracked};
use craft::ui::runtime::commands::{CommandGate, CommandInput};
use craft::ui::runtime::env::{Scale, WindowKey};
use craft::ui::runtime::frame::FrameInput;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::{AppShell, PageKind, Slot, SlotSize, embed};

mod clipboard;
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

impl SlideApp {
    /// Installs one window's runtime, fonts, host services and persisted preferences.
    pub fn new(ctx: &egui::Context, platform: Platform) -> Result<Self, AppError> {
        crate::icons::register();
        let Platform { mut install, host, settings: location, intake, audio_out, mut services, matte, control, frame, at_exit } = platform;
        let camera_in = services.camera_in.take();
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
            table_pen: json!({"width": 1.0}),
            session,
            services,
            ui: saved.ui,
            squiggles,
            thesaurus_query: String::new(),
            show: None,
            take_notice: None,
            take_close: false,
            anim_preview: None,
            reuse_target: None,
            media: media::MediaHost::new(audio_out),
            camera: camera::CameraHost::new(camera_in),
            matte,
            camera_background_checked: None,
            camera_background_ready: None,
            camera_background_generation: None,
            record: crate::record::Recorder::default(),
            status: None,
            toast: None,
            toast_queue: Vec::new(),
            opening: None,
            fonts_noted: Default::default(),
            perf: Perf { frame_ms: 0.0, render_ms: 0.0 },
            show_instance: 0,
            eyedropper: None,
            integrated_titlebar: !matches!(frame, craft::window::policy::Frame::Native),
            backstage: None,
            pending_urls: Vec::new(),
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

    /// Removes temporary PDFs created for printing.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cleanup_print_previews(&mut self) {
        self.print_previews.cleanup();
    }

    /// Stage an open show's unsaved take before the app exits. Returns `false` when recovery
    /// storage is unavailable (the show stays open and the exit is held). When the take was kept,
    /// records its location in `take_notice` so the presenter sees it before the window closes.
    fn stage_show_take_for_exit(&mut self) -> bool {
        let Some(mut show) = self.show.take() else { return true };
        let now = show.close_time();
        // The take belongs to its deck: write it there first, so the save guard that follows keeps
        // it (Save) or leaves it applied (Cancel).
        let owned = self.session.active().filter(|d| d.uid == show.doc_uid).map(|d| d.doc.clone());
        let mut kept = String::new();
        match owned {
            Some(doc) if crate::show::save_take(self, &mut show, &doc, now) => {}
            owned => {
                // The deck cannot take it (it is no longer the active presentation, or the batch was
                // refused): keep the take as its own recovery presentation and name its location.
                if owned.is_some() {
                    // `save_take` marked the take saved before it failed: let the staging rebuild it.
                    show.take_saved = false;
                }
                kept = crate::show::stage_detached_take(self, &mut show, now);
            }
        }
        if kept.contains("no recovery file was written") {
            show.take_saved = false;
            show.capturing = false;
            if show.mic_tried {
                self.stop_mic();
            }
            self.media.stop_owned(crate::media::Owner::Show);
            show.held_media = true;
            show.hold_after_failed_close(show.close_time());
            let msg = "Could not save the take to disk; exit is held until recovery storage is available.";
            show.set_record_notice(msg);
            self.show = Some(show);
            self.notify(msg);
            self.set_status(msg);
            return false;
        }
        if show.mic_tried {
            self.stop_mic();
        }
        self.media.stop_owned(crate::media::Owner::Show);
        if let Some(path) = kept.rsplit_once("the take was kept at ").map(|(_, path)| path.trim().to_string()) {
            // The saved format and automatic discoverability are separate: a presentation staged
            // outside the recovery folder (the temporary-directory fallback) is not scanned on the
            // next start, and the command-file fallback is not a presentation at all.
            let presentation = path.ends_with(".deckcraft");
            let recovery = presentation
                && self.session.recovery_dir.as_deref().is_some_and(|dir| std::path::Path::new(&path).starts_with(dir));
            self.take_notice = Some(crate::TakeNotice { path, presentation, recovery });
            self.take_close = true;
        }
        true
    }

    /// Holds the close request until dirty presentations have passed the closing guard and any
    /// saved take's location notice has been acknowledged.
    pub fn close_decision(&mut self) -> embed::CloseDecision {
        self.flush_record_notes();
        if self.take_notice.is_some() {
            // The location of the saved take is on screen: exit only once it is acknowledged.
            return embed::CloseDecision::Hold;
        }
        // The take is finalized into its deck before the window closes. A recording can start
        // while the quit prompt is open, so this runs on every decision, not only before the
        // prompt: a take that cannot be staged holds the exit.
        if !self.stage_show_take_for_exit() {
            return embed::CloseDecision::Hold;
        }
        if self.take_notice.is_some() {
            return embed::CloseDecision::Hold;
        }
        let dirty: Vec<_> = self.session.documents().iter().filter(|doc| doc.is_dirty()).map(|doc| doc.uid).collect();
        if !dirty.is_empty() && !self.quit_allowed() {
            if self.dialogs.closing.is_none() {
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
        self.notices.enqueue(craft::ui::notices::PostedNotice::new(msg));
    }

    /// Returns a status message only while its six-second linger is active.
    pub(crate) fn fresh_status(&self) -> Option<&str> {
        let (msg, at) = self.status.as_ref()?;
        (self.clock.now() * 1000.0 - at < STATUS_LINGER_MS).then_some(msg.as_str())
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

    /// Pumps background work even while the window is hidden, then runs its one close path.
    /// Apply a `cameo.preview` request from the engine to the live camera host. `device` is
    /// ignored when the resolved request turns the preview off (the engine contract).
    pub(crate) fn apply_camera_request(&mut self, on: Option<bool>, device: Option<String>) {
        let on = on.unwrap_or_else(|| !self.camera.preview_on());
        if on && device.is_some() {
            self.camera.set_device(device);
        }
        self.camera.set_preview(on);
    }

    pub fn logic(&mut self, ctx: &egui::Context) {
        let roots = self.agent_scope();
        deckcraft_engine::file_access::confine(roots.as_ref(), || self.logic_pass(ctx));
    }

    fn logic_pass(&mut self, ctx: &egui::Context) {
        if !Self::root_viewport_admitted(ctx) {
            return;
        }
        self.tick_hidden_show(ctx, web_time::Instant::now());
        if WindowHost::of(ctx).injected_idle() {
            self.drain_intake(ctx);
            self.poll_opening();
            #[cfg(not(target_arch = "wasm32"))]
            updates_ui::tick(self, ctx);
            self.take_file_answers();
        }
        // AutoRecover writes the app's own folder, also while an agent's input is handled.
        deckcraft_engine::file_access::unconfined(|| self.autosave_if_due(ctx));
        self.tick_media_clock(ctx);
        self.tick_camera(ctx);
        self.tick_audio_recording();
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
        let roots = self.agent_scope();
        deckcraft_engine::file_access::confine(roots.as_ref(), || self.ui_pass(ui));
        self.settle_agent_input(ui.ctx());
    }

    fn ui_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !Self::root_viewport_admitted(&ctx) {
            return;
        }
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
        self.media.sync_video_textures(&ctx);
        self.sync_backstage();
        self.keyboard(&ctx);
        self.sync_backstage();
        // The preview clock reads the frame's time once, in the pass that receives the frame's input; a rerun pass of
        // the same frame shows the same moment.
        if self.show.is_some() {
            self.anim_preview = None;
        } else if ctx.current_pass_index() == 0 && self.tick_anim_preview(ctx.input(|i| i.time)) {
            ctx.request_repaint();
        }
        let show_page = self.show.is_some();
        let page_kind = match (self.show.as_ref(), self.session.active()) {
            (Some(show), Some(doc)) => show.page_kind(&doc.doc, self.services.presenter.is_some()),
            _ => PageKind::BelowTitle,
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
            self.set_status(format!("Could not save settings: {error}"));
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
                Intake::OpenFor { action, .. } => self.set_status(format!("Unsupported system file action: {action}")),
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
