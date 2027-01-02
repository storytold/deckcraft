//! DeckCraft desktop app.
//!
//! Usage: `deckcraft [--control <port>] [--control-token <token> | --control-token-file <path>] [--sample] [--show] [files…]`
//! A PowerPoint Show (`.ppsx`) given last starts its slide show, as a double-click does in PowerPoint.
//! `deckcraft --help` prints the flags and exits. `deckcraft --version` prints the version and exits.
//!
//! `--control <port>` (or `DECKCRAFT_CONTROL_PORT`) starts an authenticated localhost JSON-lines server.
//! Supply `--control-token` or `--control-token-file`, or use the per-launch token printed to stderr.
//! After authentication, a request and reply look like:
//! `{"id":1,"method":"ui.inspect","params":{}}` → `{"id":1,"ok":true,"result":…}`.
//! See `deckcraft_ui_egui::control` for the methods.
//!
//! `log` records go to standard error and `<settings dir>/logs/deckcraft.log` (`RUST_LOG` sets the
//! levels); see [`craft::platform::logs`].
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod agent_settings;
mod app_dirs;
mod audio;
#[cfg(test)]
mod build_channel;
mod build_flavor;
#[cfg(all(unix, not(target_os = "macos")))]
mod display;
#[cfg(any(target_os = "macos", test))]
mod install_location;
mod launch_profile;
mod nightly_session;
mod platform_dir;
mod process_identity;
mod profile_root;
mod start_failure;

use std::sync::{Arc, OnceLock};

use craft::automation::args::{ControlOptions, EnvNames, FlagNames, OptionsError, Source, USAGE_EXIT_CODE, control_port};
use craft::automation::control::ControlChannel;
use craft::automation::server::{Listening, ServerLimits, listen_with};
use craft::behavior::placement::Defaults;
use craft::dialogs::service::{FilePanels, FileService};
use craft::host::target::{Backend, ShellInfo};
use craft::host::{AppInfo, Host, Wake};
use craft::platform::clipboard::{Clipboard, ClipboardImage, SystemClipboard};
use craft::platform::logs::{self, LogNames};
use craft::platform::open::FileIntake;
use craft::settings::Location;
use craft::ui::runtime::InstallSpec;
use craft::ui::runtime::env::SystemReader;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::app::{AppSpec, native_options};
use craft::ui::shell::embed;
use craft::window::Prefix;
use craft::window::policy::{Frame, TitleBarPref, decide_for};
use deckcraft_ui_egui::{Platform, SlideApp};

const NAMES: LogNames = LogNames::new("deckcraft");
const PREFIX: Prefix = Prefix::new("DECKCRAFT");
const ICON_128: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.deckcraft.png");

struct App {
    app: SlideApp,
    panels: FilePanels,
    _control: Option<Listening>,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.logic(ctx);
    }
    /// Forward native raw input to the wrapped application once per frame, then hand the framework
    /// runtime this frame's root values.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // egui-winit's WindowEvent::Focused arm emits WindowFocused. Only this pass's events
        // trigger a refresh; a second pass with no input cannot repeat the activation.
        if raw.events.iter().any(|event| matches!(event, egui::Event::WindowFocused(true))) {
            craft::font_catalog::app::on_activated();
        }
        self.app.raw_input_hook(ctx, raw);
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        embed::before_ui(ui.ctx(), frame);
        self.app.ui(ui);
        self.panels.pump(Some(frame));
    }
    fn on_exit(&mut self) {
        self.app.leave();
    }
}

fn desktop_platform(install: InstallSpec, settings: Location, wake: Wake, at_exit: Option<Box<dyn FnOnce()>>) -> (Platform, FilePanels) {
    let (service, panels) = FileService::new(wake);
    let host = Host::builder(AppInfo {
        id: "deckcraft",
        name: deckcraft_ui_egui::os_window::name_for(deckcraft_ui_egui::os_window::identity()),
        version: env!("CARGO_PKG_VERSION"),
    })
    .icon_png(ICON_128)
    // An agent's request in the open window reaches only the agent folders, also through the window's own reads and writes.
    .files(Arc::new(deckcraft_ui_egui::confined_files::ConfinedFiles::new(Arc::new(service))))
    .i18n(deckcraft_ui_egui::i18n::host_i18n())
    .build();
    let frame = install.frame.as_ref().map_or(Frame::Native, |decision| decision.frame.clone());
    (Platform { install, host, settings, intake: None, audio_out: None, control: None, frame, at_exit }, panels)
}

/// Saves the agent settings in `dir` (created when missing), replacing the file in one step, so a
/// `deckcraft-cli mcp` reading it at the same time sees the old or the new settings, never half.
fn write_agent_settings(dir: &std::path::Path, settings: &craft::automation::agents::AgentSettings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    let partial = dir.join(format!("{}.{}.tmp", agent_settings::SETTINGS_FILE, std::process::id()));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, dir.join(agent_settings::SETTINGS_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

/// Agents in the open window (`deckcraft_ui_egui::agents`): while the ArtCraft Launcher's switch
/// names DeckCraft, the window serves agents on loopback and publishes the connection in its
/// settings folder `dir`, where `deckcraft-cli mcp` finds it. A connection file a crashed run left
/// is removed first. With `--control` (`launched`, the server it started, or `None` when it
/// couldn't listen) that channel serves the whole run and the link stays off.
fn agents_link(ctx: &egui::Context, dir: std::path::PathBuf, control: bool, launched: Option<&Listening>) -> deckcraft_ui_egui::agents::Agents {
    use craft::automation::agents::{AgentSwitch, remove_stale_connection};
    use deckcraft_ui_egui::agents::{Agents, LAUNCHER_APP_ID, SaveFn};
    remove_stale_connection(&dir);
    let switch = AgentSwitch::watch(LAUNCHER_APP_ID, {
        let ctx = ctx.clone();
        move || ctx.request_repaint()
    });
    let save_dir = dir.clone();
    let save: SaveFn = Box::new(move |settings| {
        write_agent_settings(&save_dir, settings).map_err(|e| format!("couldn't save the agent settings in {}: {e}", save_dir.display()))
    });
    let version = format!("DeckCraft {}", deckcraft_ui_egui::flavor::version());
    let agents = Agents::new(Some(dir.clone()), version, switch, agent_settings::read_settings(&dir), save);
    if control { agents.launched_with_control(launched.map(|l| l.addr.port())) } else { agents }
}

fn decode_png(bytes: &[u8]) -> Option<ClipboardImage> {
    let rgba = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?.into_rgba8();
    Some(ClipboardImage { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
}

const USAGE: &str = "\
Usage: deckcraft [--control PORT] [--control-token TOKEN | --control-token-file PATH] [--sample] [--show] [FILE...]

  --control PORT           JSON control server on 127.0.0.1:PORT
  --control-token TOKEN    authenticate with a 64-character hexadecimal token
  --control-token-file PATH  read the control token from a file
  --sample                 open the sample presentation
  --show                   start the slide show
  --help, -h               print this help and exit
  --version, -V            print the version and exit

A PowerPoint Show (.ppsx) given last starts its slide show.
";

enum Startup {
    Help,
    Version,
    Run { control: ControlOptions, files: Vec<String>, sample: bool, show: bool },
}

/// `--help` and `--version` leave before the window and the log file.
fn startup(nightly: bool, args: impl IntoIterator<Item = String>) -> Result<Startup, String> {
    let mut flags = ControlOptions::default();
    let mut files = Vec::new();
    let mut sample = false;
    let mut show = false;
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            // The Nightly Launcher form: everything after the delimiter is a file.
            "--" => {
                files.extend(args.by_ref());
                break;
            }
            "--control" | "--control-token" | "--control-token-file" => {
                let value = args.next().ok_or_else(|| format!("a value is required for '{a}'"))?;
                match a.as_str() {
                    "--control" => {
                        let port =
                            control_port(&value).map_err(|_| OptionsError::NotAPort { value, shown: "--control <PORT>".into() }.to_string())?;
                        flags.port = Some(port);
                        flags.sources.port = Some(Source::Flag);
                    }
                    "--control-token" => {
                        flags.token = Some(value);
                        flags.sources.token = Some(Source::Flag);
                    }
                    _ => {
                        flags.token_file = Some(value.into());
                        flags.sources.token_file = Some(Source::Flag);
                    }
                }
            }
            "--sample" => sample = true,
            "--show" => show = true,
            "--version" | "-V" => return Ok(Startup::Version),
            "--help" | "-h" => return Ok(Startup::Help),
            // The process serial number older macOS adds when Finder launches the app.
            a if a.starts_with("-psn_") => {}
            _ => files.push(a),
        }
    }
    let names = EnvNames::for_app("DECKCRAFT");
    let control = if nightly {
        ControlOptions::merged(flags, ControlOptions::default())
    } else {
        ControlOptions::resolve(flags, &names).map_err(|e| e.to_string())?
    };
    control.check(&FlagNames::default(), &names).map_err(|e| e.to_string())?;
    Ok(Startup::Run { control, files, sample, show })
}

fn app_icon() -> Option<egui::IconData> {
    // The window icon follows the compiled channel, so a Nightly window is not the stable icon.
    #[cfg(deckcraft_nightly_v1)]
    let png: &[u8] = include_bytes!("../../../assets/app-icon/deckcraft-nightly.png");
    #[cfg(not(deckcraft_nightly_v1))]
    let png: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/ai.storyteller.deckcraft.png");
    eframe::icon_data::from_png_bytes(png).map_err(|e| log::warn!("app icon: {e}")).ok()
}

/// Select the immutable launch profile before any startup service or side effect.
fn prepare_launch() -> Option<Vec<std::ffi::OsString>> {
    // The trusted Launcher protocol (or direct nightly self-isolation) is decided before
    // logger/crash/update/font/prefs access.
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    // Preserve standalone version probes in environments without a resolvable profile directory.
    if build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1
        && argv.len() == 1
        && argv.first().is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), "DeckCraft {}", build_flavor::version(build_flavor::COMPILED, deckcraft_ui_egui::flavor::version()));
        return None;
    }
    let early = launch_profile::prepare(build_flavor::COMPILED, argv).unwrap_or_else(|error| {
        report_launch_profile_error(&error.to_string());
        std::process::exit(2)
    });
    // Plain `--version`, or the Launcher's `--launch-profile nightly-v1 --profile-root <dir>
    // [--] --version`: answered before process identity, IPC or any window.
    if build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1 && early.is_version_query() {
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), "DeckCraft {}", build_flavor::version(build_flavor::COMPILED, deckcraft_ui_egui::flavor::version()));
        return None;
    }
    if let Err(error) = initialize_nightly_process_identity() {
        report_launch_profile_error(&error.to_string());
        std::process::exit(2);
    }
    let identity = if early.profile.is_nightly() {
        deckcraft_ui_egui::os_window::LaunchIdentity::NightlyV1
    } else {
        deckcraft_ui_egui::os_window::LaunchIdentity::Stable
    };
    if let Err(error) = deckcraft_ui_egui::os_window::select_identity(identity) {
        report_launch_profile_error(&error);
        std::process::exit(2);
    }

    Some(early.passthrough_args)
}

fn initialize_nightly_process_identity() -> Result<(), process_identity::IdentityError> {
    process_identity::initialize(
        build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1,
        deckcraft_ui_egui::os_window::id_for(deckcraft_ui_egui::os_window::LaunchIdentity::NightlyV1),
    )
}

/// Whether a refusal may also open a native message box. Standard error always carries the reason;
/// this only adds a box where one renders without the app's event loop. Never on macOS: rfd's alert
/// there needs the AppKit run loop this start has not reached, so a refused nightly launch hung in
/// an invisible modal instead of exiting (GridCraft Mac smoke, 2026-11-26).
fn refusal_dialog(flavor: build_flavor::BuildFlavor, desktop_session: bool, macos: bool) -> bool {
    build_flavor::needs_native_error(flavor, desktop_session) && !macos
}

fn report_launch_profile_error(error: &str) {
    eprintln!("DeckCraft launch profile: {error}");
    let desktop_session = cfg!(windows)
        || cfg!(target_os = "macos")
        || (cfg!(target_os = "linux") && ["DISPLAY", "WAYLAND_DISPLAY"].into_iter().any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty())));
    if refusal_dialog(build_flavor::COMPILED, desktop_session, cfg!(target_os = "macos")) {
        if let Err(error) = initialize_nightly_process_identity() {
            eprintln!("DeckCraft launch profile: {error}");
            return;
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let _ = rfd::MessageDialog::new()
            .set_title("DeckCraft Nightly")
            .set_description(error)
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
    }
}

/// Install logging, parse startup arguments and environment, launch the native app, and
/// propagate an eframe startup failure.
/// The log folder's name in the profile (and the config folder), which the profile check expects.
pub(crate) const LOG_DIR: &str = "logs";

fn main() -> eframe::Result {
    let Some(arguments) = prepare_launch() else { return Ok(()) };
    let nightly = launch_profile::current().is_nightly();
    // Nightly session health: the record names this window's owner and survives an abnormal end.
    let (watch, session_unavailable) = nightly_session::Session::begin_with_health(
        launch_profile::current().root(),
        deckcraft_ui_egui::flavor::version(),
        option_env!("DECKCRAFT_BUILD_SHA"),
    )
    .unwrap_or_else(|error| {
        eprintln!("DeckCraft Nightly session state: {error}");
        (None, false)
    });
    let previous_unclean = watch.as_ref().is_some_and(nightly_session::Session::previous_unclean);
    let session: nightly_session::Shared = std::sync::Arc::new(std::sync::Mutex::new(watch));
    let notice_shown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exit_session = session.clone();
    let exit_notice = notice_shown.clone();
    // The engine's first Session chains its panic hook to the platform crash hook.
    let logger = logs::install(NAMES);
    logs::crash::install("DeckCraft", env!("CARGO_PKG_VERSION"), None);
    // Nightly is managed by ArtCraft Launcher: no stable self-update helper runs in it.
    if !nightly
        && let Some(done) = craft_update::self_update::finish(&deckcraft_ui_egui::UPDATE_APP, &std::env::args_os().skip(1).collect::<Vec<_>>())
    {
        if let Err(e) = done {
            eprintln!("DeckCraft update helper failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let launch = startup(nightly, arguments.into_iter().map(|a| a.to_string_lossy().into_owned())).unwrap_or_else(|error| {
        eprintln!("error: {error}\nFor more information, try '--help'.");
        std::process::exit(USAGE_EXIT_CODE);
    });
    let (control, files, sample, show) = match launch {
        Startup::Help => {
            print!("{USAGE}");
            return Ok(());
        }
        Startup::Version => {
            println!("deckcraft {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Startup::Run { control, files, sample, show } => (control, files, sample, show),
    };
    log::info!("DeckCraft {} ({} {})", deckcraft_ui_egui::flavor::version(), std::env::consts::OS, std::env::consts::ARCH);

    // The log file lives under the settings directory; opened after the arguments, so `--help` and
    // `--version` leave no file behind. Records logged until now are written to it first.
    let log_dir = app_dirs::config_dir().map(|dir| dir.join(LOG_DIR));
    if let Some(logger) = logger {
        match log_dir.as_deref().map(|dir| logger.attach_dir(dir)) {
            Some(Ok(path)) => log::info!("log file {}", path.display()),
            Some(Err(e)) => log::warn!("no log file: {e}"),
            None => {
                logger.stderr_only();
                log::warn!("no log file: no settings directory (HOME, XDG_CONFIG_HOME or APPDATA is not set)");
            }
        }
    }
    logs::crash::install("DeckCraft", env!("CARGO_PKG_VERSION"), log_dir);
    #[cfg(all(unix, not(target_os = "macos")))]
    let backend = match display::choose_from_env() {
        display::Choice::X11 => Backend::X11,
        display::Choice::Default => Backend::from_env(),
        display::Choice::None => {
            // winit's own error says little to someone who started DeckCraft from a console.
            log::error!("no display: DISPLAY and WAYLAND_DISPLAY are not set");
            eprintln!("DeckCraft needs a graphical session: neither DISPLAY nor WAYLAND_DISPLAY is set.");
            Backend::from_env()
        }
    };
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let backend = Backend::from_env();
    let decision = decide_for(PREFIX, backend, if cfg!(target_os = "macos") { TitleBarPref::Integrated } else { TitleBarPref::System });
    let spec = AppSpec::new(
        deckcraft_ui_egui::os_window::app_id(),
        deckcraft_ui_egui::os_window::name_for(deckcraft_ui_egui::os_window::identity()),
        Defaults::new([1440.0, 900.0], [900.0, 560.0]),
    )
    .shell_info(ShellInfo::default().backend(backend))
    .frame(decision.clone());
    let mut options = native_options(&spec);
    options.viewport = options.viewport.with_drag_and_drop(true);
    if let Some(icon) = app_icon() {
        options.viewport = options.viewport.with_icon(icon);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if backend == Backend::X11 {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            b.with_x11();
        }));
    }
    // eframe supplies the display handle when the event loop exists.
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    craft::gpu::configure(&mut setup);
    options.wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(setup);
    let context = Arc::new(OnceLock::<egui::Context>::new());
    let wake_context = context.clone();
    let wake = Wake::new(move || {
        if let Some(ctx) = wake_context.get() {
            ctx.request_repaint();
        }
    });
    let font_wake = wake.clone();
    craft::font_catalog::app::start(craft::font_catalog::app::AppFonts {
        dirs: craft::font_catalog::office_font_dirs(&craft::font_catalog::FontEnv::from_process()),
        on_change: Some(Arc::new(move |_| font_wake.wake())),
        ..Default::default()
    });
    // Installation precedes the event loop so Finder's launch event reaches the same intake.
    let (intake, _sender) = FileIntake::new(wake.clone());
    #[cfg(target_os = "macos")]
    let _apple = craft::platform::open::apple_events::install(_sender.clone());
    let creator_notice = notice_shown.clone();
    let at_exit: Option<Box<dyn FnOnce()>> = Some(Box::new(move || {
        nightly_session::finish_once(&exit_session, exit_notice.load(std::sync::atomic::Ordering::Relaxed));
    }));
    let result = eframe::run_native(
        deckcraft_ui_egui::os_window::name_for(deckcraft_ui_egui::os_window::identity()),
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            let _ = context.set(ctx.clone());
            // List connected monitors on every desktop platform so dual-display Presenter View can place windows.
            let window_system = embed::listed_monitors(cc);
            #[cfg(target_os = "macos")]
            let window_system = tag_builtin_monitors(window_system);
            let appearance_wake = wake.clone();
            let install = InstallSpec::new(spec.shell_info, window_system)
                .placement(spec.placement)
                .system(SystemReader::start(move || appearance_wake.wake()))
                .app_id(spec.app_id)
                .frame(decision)
                .clipboard(Clipboard::new(SystemClipboard::new().decoder(decode_png)));
            let settings = if std::env::var_os("DECKCRAFT_NO_PREFS").is_some() {
                Location::Memory
            } else {
                app_dirs::config_dir().map_or(Location::Memory, Location::Dir)
            };
            let settings_location = settings.clone();
            let (mut platform, panels) = desktop_platform(install, settings, wake, at_exit);
            platform.intake = Some(intake);
            // The output device clocks media; disabling audio leaves playback silent.
            platform.audio_out =
                std::env::var_os("DECKCRAFT_NO_AUDIO").is_none().then(|| Box::new(audio::CpalOut::default()) as Box<dyn deckcraft_media::AudioOut>);
            let mut listening = None;
            if let Some(port) = control.port {
                let token = control.server_token().unwrap_or_else(|error| {
                    eprintln!("error: {error}\nFor more information, try '--help'.");
                    std::process::exit(USAGE_EXIT_CODE);
                });
                eprintln!("deckcraft: {}", control.token_notice(&token));
                let limits = ServerLimits::default().max_request(256 << 20).max_response(256 << 20);
                match listen_with(port, token, WindowHost::of(ctx), limits) {
                    Ok((rx, server)) => {
                        log::info!("control server listening on {}", server.addr);
                        platform.control = Some(ControlChannel::new(rx));
                        listening = Some(server);
                    }
                    Err(error) => log::error!("control server: {error}"),
                }
            }
            let mut app = SlideApp::new(ctx, platform)?;
            // A nightly and a run without preferences let no agents into the window.
            if !nightly && let Location::Dir(dir) = &settings_location {
                app.with_agents(agents_link(ctx, dir.clone(), control.port.is_some(), listening.as_ref()));
            }
            if !nightly {
                // Nightly is managed by ArtCraft Launcher: no self-update prompt or stable feed.
                app.enable_update_checks();
            }
            // Finder can't make an app the default for a file type while it runs from a disk image
            // or a quarantine location (#1305). A standing notice, not a status message: opening
            // the file Finder launched us with clears the status.
            #[cfg(target_os = "macos")]
            if let Some(m) = std::env::current_exe().ok().and_then(|exe| install_location::check(&exe)) {
                app.set_standing_status(m.message());
            }

            // AutoRecover: reopen what a previous run left unsaved, then keep it current.
            if std::env::var_os("DECKCRAFT_NO_RECOVERY").is_none() {
                app.session.recovery_dir = app_dirs::recovery_dir();
                if let Ok(v) = app.session.execute("file.recovery.open", &serde_json::json!({}))
                    && let Some(n) = v.get("opened").and_then(|o| o.as_array()).map(Vec::len).filter(|n| *n > 0)
                {
                    app.set_status(format!("Recovered {n} unsaved presentation{} from the last session", if n == 1 { "" } else { "s" }));
                }
            }
            if let Some(dictionary) = app_dirs::user_dictionary() {
                deckcraft_engine::spell::set_user_dictionary_path(dictionary);
            }
            if session_unavailable {
                app.set_status("Another DeckCraft Nightly window owns this profile: its session health is unavailable here.");
            } else if previous_unclean {
                app.set_status("DeckCraft Nightly closed unexpectedly last time.");
                creator_notice.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if sample && let Err(e) = deckcraft_engine::sample::open_sample(&mut app.session) {
                log::error!("sample: {e}");
            }
            // A .ppsx opened last starts its slide show (#862).
            for (f, e) in app.open_from_system(&files) {
                log::error!("{f}: {e}");
            }
            if show {
                app.start_show(0, false);
            }
            Ok(Box::new(App { app, panels, _control: listening }))
        }),
    );
    // The exit hook normally finished it already; this covers a start that never created a window.
    nightly_session::finish_once(&session, notice_shown.load(std::sync::atomic::Ordering::Relaxed));
    // Say why instead of exiting silently (`start_failure`).
    if let Err(e) = &result {
        start_failure::report(e);
    }
    result
}

/// Built-in display identifiers parsed from `system_profiler SPDisplaysDataType -json`.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Default, PartialEq, Eq)]
struct BuiltinDisplays {
    product_ids: Vec<u32>,
    sizes_px: Vec<[u32; 2]>,
}

#[cfg(any(target_os = "macos", test))]
impl BuiltinDisplays {
    #[cfg(target_os = "macos")]
    fn is_empty(&self) -> bool {
        self.product_ids.is_empty() && self.sizes_px.is_empty()
    }

    fn matches(&self, monitor: &craft::behavior::Monitor) -> bool {
        if let Some(model) = monitor.key.name.strip_prefix("Monitor #").and_then(|n| n.parse::<u32>().ok())
            && !self.product_ids.is_empty()
        {
            return self.product_ids.contains(&model);
        }
        self.sizes_px.contains(&monitor.size_px)
    }
}

#[cfg(any(target_os = "macos", test))]
fn parse_builtin_displays(json: &[u8]) -> BuiltinDisplays {
    let mut out = BuiltinDisplays::default();
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(json) else { return out };
    let Some(gpus) = root.get("SPDisplaysDataType").and_then(serde_json::Value::as_array) else { return out };
    for gpu in gpus {
        let Some(displays) = gpu.get("spdisplays_ndrvs").and_then(serde_json::Value::as_array) else { continue };
        for d in displays {
            let internal = d.get("spdisplays_connection_type").and_then(serde_json::Value::as_str) == Some("spdisplays_internal")
                || d.get("spdisplays_display_type")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|t| t.to_ascii_lowercase().starts_with("spdisplays_built-in"))
                || d.get("_name").and_then(serde_json::Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case("color lcd"));
            if !internal {
                continue;
            }
            if let Some(pid) = d.get("_spdisplays_display-product-id").and_then(serde_json::Value::as_str)
                && let Ok(model) = u32::from_str_radix(pid.trim(), 16)
            {
                out.product_ids.push(model);
            }
            if let Some((w, h)) = d
                .get("_spdisplays_pixels")
                .and_then(serde_json::Value::as_str)
                .and_then(|p| p.split_once('x'))
                .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
            {
                out.sizes_px.push([w, h]);
            }
        }
    }
    out
}

/// Runs a short-lived display-detection helper and returns its stdout if it exits cleanly before `timeout`.
#[cfg(any(target_os = "macos", test))]
fn run_display_helper(mut cmd: std::process::Command, timeout: std::time::Duration) -> Option<Vec<u8>> {
    let deadline = std::time::Instant::now() + timeout;
    let mut child = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if std::io::Read::read_to_end(&mut stdout, &mut bytes).is_ok() {
                let _ = tx.send(bytes);
            }
        });
    }
    let bytes = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).ok();
    let status = wait_child_until(&mut child, deadline);
    match (bytes, status) {
        (Some(bytes), Some(status)) if status.success() => Some(bytes),
        _ => None,
    }
}

/// Polls `child` until exit or `deadline`, killing it (with a brief reap grace) once the deadline passes.
#[cfg(any(target_os = "macos", test))]
fn wait_child_until(child: &mut std::process::Child, deadline: std::time::Instant) -> Option<std::process::ExitStatus> {
    let mut killed = false;
    let mut stop = deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (!killed).then_some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        let now = std::time::Instant::now();
        if now >= stop {
            if killed {
                return None;
            }
            let _ = child.kill();
            killed = true;
            stop = now + std::time::Duration::from_millis(200);
            continue;
        }
        std::thread::sleep(std::time::Duration::from_millis(10).min(stop.saturating_duration_since(now)));
    }
}

/// On macOS, winit names every display `Monitor #<model_number>`, so tag built-in panels via
/// `system_profiler` (workspace forbids `unsafe_code`).
#[cfg(target_os = "macos")]
fn tag_builtin_monitors(system: Arc<dyn craft::window::system::WindowSystem>) -> Arc<dyn craft::window::system::WindowSystem> {
    use craft::behavior::Monitor;
    use craft::window::system::{HeldButtons, WindowSystem};

    struct TaggedMonitors {
        inner: Arc<dyn WindowSystem>,
        builtins: BuiltinDisplays,
    }

    impl WindowSystem for TaggedMonitors {
        fn desktop_pointer(&self) -> Option<[f32; 2]> {
            self.inner.desktop_pointer()
        }
        fn buttons_held(&self) -> Option<HeldButtons> {
            self.inner.buttons_held()
        }
        fn discard_marked_text(&self) -> bool {
            self.inner.discard_marked_text()
        }
        fn command_held(&self) -> Option<bool> {
            self.inner.command_held()
        }
        fn warp_pointer(&self, to: [f32; 2]) -> bool {
            self.inner.warp_pointer(to)
        }
        fn monitors(&self) -> Vec<Monitor> {
            self.inner
                .monitors()
                .into_iter()
                .map(|mut m| {
                    if self.builtins.matches(&m) && !m.key.name.to_ascii_lowercase().contains("built-in") {
                        m.key.name = format!("Built-in Display ({})", m.key.name);
                    }
                    m
                })
                .collect()
        }
    }

    if system.monitors().len() < 2 {
        return system;
    }
    let mut cmd = std::process::Command::new("/usr/sbin/system_profiler");
    cmd.args(["SPDisplaysDataType", "-json"]);
    let builtins = run_display_helper(cmd, std::time::Duration::from_secs(2)).map(|bytes| parse_builtin_displays(&bytes)).unwrap_or_default();
    if builtins.is_empty() {
        return system;
    }
    Arc::new(TaggedMonitors { inner: system, builtins })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The egui 0.37 migration (#1350) left `clipboard` out of eframe's features. egui then
    /// simulated a clipboard inside the app: nothing pasted from other apps, and Ctrl+C/Ctrl+V
    /// lost text that went out as HTML. Keep the OS clipboard on.
    #[test]
    fn eframe_uses_the_os_clipboard() {
        let manifest = include_str!("../Cargo.toml");
        let eframe = manifest.lines().find(|l| l.starts_with("eframe = ")).unwrap_or_default();
        assert!(eframe.contains("\"clipboard\""), "eframe must enable the OS clipboard: {eframe}");
    }

    /// The delimiter is the Nightly Launcher's file list, never a file name of its own.
    #[test]
    fn the_delimiter_ends_the_flags_and_leaves_only_files() {
        let launch = startup(true, ["--", "--control", "deck.pptx"].map(str::to_string)).unwrap();
        assert!(matches!(&launch, Startup::Run { control, .. } if control.port.is_none()));
        if let Startup::Run { files, .. } = launch {
            assert_eq!(files, ["--control".to_string(), "deck.pptx".to_string()]);
        }
    }

    /// The desktop crate's build script and the UI crate's read the same channel switch.
    #[test]
    fn both_crates_agree_on_the_compiled_channel() {
        assert_eq!(build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1, deckcraft_ui_egui::flavor::is_nightly());
        assert_eq!(deckcraft_ui_egui::os_window::name_for(deckcraft_ui_egui::os_window::LaunchIdentity::NightlyV1), "DeckCraft Nightly");
    }

    #[test]
    fn parses_macos_builtin_displays_from_system_profiler_json() {
        let sample = br#"{
            "SPDisplaysDataType": [{
                "spdisplays_ndrvs": [
                    {
                        "_name": "LG FULL HD",
                        "_spdisplays_display-product-id": "5b55",
                        "_spdisplays_pixels": "1920 x 1080"
                    },
                    {
                        "_name": "Color LCD",
                        "_spdisplays_display-product-id": "a052",
                        "_spdisplays_pixels": "2940 x 1912",
                        "spdisplays_connection_type": "spdisplays_internal",
                        "spdisplays_display_type": "spdisplays_built-in-liquid-retina"
                    }
                ]
            }]
        }"#;
        let parsed = parse_builtin_displays(sample);
        assert_eq!(parsed.product_ids, vec![0xa052]);
        assert_eq!(parsed.sizes_px, vec![[2940, 1912]]);

        let lg = craft::behavior::Monitor::new(craft::behavior::MonitorKey::new("Monitor #23381", [1920, 1080]), [0, 0], [1920, 1080], 1.0);
        let retina = craft::behavior::Monitor::new(craft::behavior::MonitorKey::new("Monitor #41042", [2940, 1912]), [446, 2160], [2940, 1912], 2.0);
        assert!(!parsed.matches(&lg));
        assert!(parsed.matches(&retina));
    }

    #[cfg(unix)]
    #[test]
    fn display_helper_bounds_wait_and_kills_hung_child() {
        let mut silent = std::process::Command::new("/bin/sh");
        silent.args(["-c", "sleep 30"]);
        let started = std::time::Instant::now();
        assert_eq!(run_display_helper(silent, std::time::Duration::from_millis(100)), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "silent hung helper blocked too long");

        // Closing stdout sends EOF before exit; wait_child_until must still kill the child at the deadline.
        let mut eof_hang = std::process::Command::new("/bin/sh");
        eof_hang.args(["-c", "printf ok; exec >&-; sleep 30"]);
        let started = std::time::Instant::now();
        assert_eq!(run_display_helper(eof_hang, std::time::Duration::from_millis(150)), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "helper that closed stdout then hung blocked too long");
    }

    /// Repeated exit paths must not finish a successor's Nightly record or start an update twice.
    #[test]
    fn leaving_runs_the_exit_hook_once() {
        let ctx = egui::Context::default();
        let runs = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = runs.clone();
        let install = InstallSpec::new(ShellInfo::default(), Arc::new(craft::window::system::SystemWindows));
        let (platform, panels) = desktop_platform(install, Location::Memory, Wake::none(), Some(Box::new(move || counted.set(counted.get() + 1))));
        let mut app = App { app: SlideApp::new(&ctx, platform).unwrap(), panels, _control: None };
        assert_eq!(runs.get(), 0);
        app.app.leave();
        assert_eq!(runs.get(), 1);
        app.app.leave();
        eframe::App::on_exit(&mut app);
        assert_eq!(runs.get(), 1, "repeating the exit path must not repeat its hook");
    }

    #[test]
    fn finder_process_serial_number_is_not_a_file() {
        let launch = startup(true, ["-psn_0_1234567".to_string(), "talk.pptx".to_string()]).unwrap();
        assert!(matches!(launch, Startup::Run { .. }));
        if let Startup::Run { files, .. } = launch {
            assert_eq!(files, ["talk.pptx".to_string()]);
        }
    }

    /// The `<string>` values of every `<array>` that follows a `<key>{key}</key>` line.
    fn plist_strings(plist: &str, key: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut in_array = false;
        for line in plist.lines() {
            let line = line.trim();
            if line == format!("<key>{key}</key>") {
                in_array = true;
                continue;
            }
            if in_array {
                for part in line.split("<string>").skip(1) {
                    if let Some((s, _)) = part.split_once("</string>") {
                        out.push(s.to_string());
                    }
                }
                if line.ends_with("</array>") {
                    in_array = false;
                }
            }
        }
        out
    }

    /// Every desktop offers the same file types: macOS (`CFBundleTypeExtensions` and the native
    /// type's extension in `Info.plist.in`), Windows (`SupportedTypes` in `deckcraft.wxs`) and
    /// Linux (`MimeType` in the desktop file). A format added to one installer must reach the
    /// others, and each must be one Finder, Explorer or the file manager can hand to DeckCraft.
    #[test]
    fn every_desktop_offers_the_same_file_types() {
        let plist = include_str!("../../../packaging/macos/Info.plist.in");
        let wxs = include_str!("../../../packaging/windows/deckcraft.wxs");
        let desktop = include_str!("../../../packaging/linux/ai.storyteller.deckcraft.desktop");

        let mut mac = plist_strings(plist, "CFBundleTypeExtensions");
        // The native type is declared by its UTI; its extension is in the exported type.
        mac.extend(plist_strings(plist, "public.filename-extension").into_iter().filter(|e| e == "deckcraft"));
        mac.sort();
        mac.dedup();
        assert!(mac.iter().any(|e| e == "pptx") && mac.iter().any(|e| e == "deckcraft"), "Info.plist.in: {mac:?}");
        // Every document type names a content type too, so "Change All" in Finder's Get Info works.
        let names = plist.matches("<key>CFBundleTypeName</key>").count();
        let content_types = plist.matches("<key>LSItemContentTypes</key>").count();
        assert!(names > 0 && names == content_types, "{names} document types, {content_types} with LSItemContentTypes");

        let mut win: Vec<String> = wxs
            .lines()
            .filter(|l| l.contains("SupportedTypes\" Name=\"."))
            .filter_map(|l| l.split("Name=\".").nth(1)?.split('"').next().map(str::to_string))
            .collect();
        win.sort();

        // One MIME type covers all three PowerPoint 97-2003 extensions.
        let mime_exts = |m: &str| -> Option<&[&str]> {
            Some(match m {
                "application/x-deckcraft" => &["deckcraft"],
                "application/vnd.openxmlformats-officedocument.presentationml.presentation" => &["pptx"],
                "application/vnd.openxmlformats-officedocument.presentationml.template" => &["potx"],
                "application/vnd.openxmlformats-officedocument.presentationml.slideshow" => &["ppsx"],
                "application/vnd.ms-powerpoint" => &["ppt", "pot", "pps"],
                _ => return None,
            })
        };
        let mut linux: Vec<String> = desktop
            .lines()
            .find_map(|l| l.strip_prefix("MimeType="))
            .unwrap_or_default()
            .split(';')
            .filter(|m| !m.is_empty())
            // An unknown MIME type shows up in the diff.
            .flat_map(|m| mime_exts(m).map_or_else(|| vec![m.to_string()], |e| e.iter().map(|x| x.to_string()).collect()))
            .collect();
        linux.sort();

        assert_eq!(mac, win, "macOS and Windows offer different file types");
        assert_eq!(mac, linux, "macOS and Linux offer different file types");
    }

    /// #1114: a shortcut that names an MSI `<Icon>` shows a blank icon once an update deletes the
    /// cached copy of it, and a taskbar pin (a copy of the shortcut) is never repaired. Shortcuts
    /// take the icon embedded in `deckcraft.exe`; only `ARPPRODUCTICON` uses the MSI `<Icon>`.
    #[test]
    fn windows_shortcuts_use_the_icon_embedded_in_the_exe() {
        let wxs = include_str!("../../../packaging/windows/deckcraft.wxs");
        let shortcuts: Vec<&str> = wxs.split("<Shortcut").skip(1).filter_map(|s| s.split("/>").next()).collect();
        assert!(!shortcuts.is_empty(), "deckcraft.wxs has no shortcut");
        for shortcut in shortcuts {
            assert!(!shortcut.contains("Icon="), "a shortcut names an MSI <Icon>:{shortcut}");
        }
        assert!(wxs.contains("<Property Id=\"ARPPRODUCTICON\""), "Apps and features keeps its icon");
    }

    /// The shortcuts take the exe's own icon, and `package.ps1 -SkipBuild` packages an existing
    /// exe without `DECKCRAFT_REQUIRE_WINRES`, so the script has to refuse one with no icon.
    #[test]
    fn the_windows_package_script_rejects_an_exe_without_an_icon() {
        let script = include_str!("../../../packaging/windows/package.ps1");
        assert!(script.contains("ExtractIconEx"), "package.ps1 does not count the exe's icons");
        assert!(script.contains("has no embedded icon"), "package.ps1 does not reject an iconless exe");
    }
}

#[cfg(test)]
mod refusal_dialog_tests {
    use super::refusal_dialog;
    use crate::build_flavor::BuildFlavor;

    #[test]
    fn a_refusal_never_blocks_on_a_modal_before_the_event_loop_on_macos() {
        assert!(refusal_dialog(BuildFlavor::NightlyV1, true, false), "a desktop refusal still shows the box where one renders");
        assert!(!refusal_dialog(BuildFlavor::NightlyV1, true, true), "macOS has no run loop yet: the modal would hang");
        assert!(!refusal_dialog(BuildFlavor::NightlyV1, false, false), "a headless session has no box");
        assert!(!refusal_dialog(BuildFlavor::Stable, true, false), "only a nightly refusal explains itself in a box");
    }
}
