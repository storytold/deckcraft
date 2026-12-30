//! One background check at start-up (and on demand from Help) for a newer release, and the modal
//! prompt that offers to update and restart. The flow itself is `craft::update::updater::Updater`.

use craft::ui::dialog::{DialogHost, DialogResult};
use craft::ui::runtime::windows::{WindowAction, WindowHost};

use craft::update::stack_dialogs::{CheckChoice, UpdateCheckDialog};
use craft::update::updater::{self, Action, Status, Updater};

use crate::SlideApp;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const NIGHTLY_UPDATES: &str = "DeckCraft Nightly is updated by ArtCraft Launcher";
const FLATPAK_UPDATES: &str = "Update DeckCraft using your software manager or run flatpak update outside the sandbox. For a standalone .flatpak bundle without an update remote, download the newer bundle and install it outside the sandbox with flatpak install --user --reinstall <new-file.flatpak>.";

pub(crate) struct Runtime {
    /// Managed installs keep only their notice, without even the constructor's version-override
    /// lookup. No check, install worker or restart helper can be created for them.
    updater: Result<Updater, &'static str>,
    /// The desktop host turns the check at start on; tests and the web build leave it off.
    enabled: bool,
    check_requested: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new(crate::os_window::stable_services_allowed(), craft::update::process::in_sandbox())
    }
}

impl Runtime {
    /// Sample the install policy once, before constructing any self-update services.
    fn new(stable_services: bool, flatpak: bool) -> Self {
        let updater = if flatpak {
            Err(FLATPAK_UPDATES)
        } else if !stable_services {
            Err(NIGHTLY_UPDATES)
        } else {
            Ok(Updater::new(&crate::UPDATE_APP, VERSION))
        };
        Self { updater, enabled: false, check_requested: false }
    }
}

pub(crate) fn enable(app: &mut SlideApp) {
    app.updates_rt.enabled = true;
}

/// Help > Check for Updates…: checks native Stable, or explains how a managed install is updated.
pub(crate) fn request_check(app: &mut SlideApp) -> Result<(), String> {
    let updater = app.updates_rt.updater.as_ref().map_err(|notice| (*notice).to_owned())?;
    if !matches!(updater.status(), Status::Checking) {
        app.updates_rt.check_requested = true;
    }
    Ok(())
}

/// Starts the helper of an update that is ready, so that it installs once the process has exited.
/// Later calls do nothing; managed installs have no self-update helper.
pub(crate) fn start_pending_update(app: &mut SlideApp) {
    if let Ok(updater) = &mut app.updates_rt.updater {
        updater.start_pending_update();
    }
}

pub(crate) fn tick(app: &mut SlideApp, ctx: &egui::Context) {
    let rt = &mut app.updates_rt;
    let Ok(updater) = &mut rt.updater else { return };
    if std::mem::take(&mut rt.check_requested) {
        updater.check_now();
    } else if rt.enabled {
        updater.check_at_start();
    }
    updater.tick(ctx);
}

/// Advances the update dialogs using the pump's already-locked host.
pub(crate) fn run(app: &mut SlideApp, ctx: &egui::Context, host: &mut DialogHost) {
    let Ok(updater) = &mut app.updates_rt.updater else { return };
    // Installation and closing wait until every document is saved.
    let clean = !app.session.documents().iter().any(|document| document.is_dirty());
    let action = updater.run(host, clean);
    apply_action(app, ctx, action);
    let Ok(updater) = &mut app.updates_rt.updater else { return };

    // Answered before the dialog is kept open below, so a dismissed result does not open again.
    match host.take::<UpdateCheckDialog>() {
        Some(DialogResult::Ok(CheckChoice::CheckNow | CheckChoice::CheckAgain)) => app.updates_rt.check_requested = true,
        Some(DialogResult::Ok(CheckChoice::RestartToUpdate)) => updater.restart_to_update(),
        Some(DialogResult::Ok(CheckChoice::Update)) => {
            updater.request_install(clean);
        }
        Some(DialogResult::Ok(CheckChoice::Download)) => {
            if let Some(release) = updater.available() {
                let action = updater::download_action(&crate::UPDATE_APP, release);
                apply_action(app, ctx, action);
            }
        }
        // OK, Esc, the close box and a release prompt that took its place dismiss the outcome it showed.
        Some(_) => updater.dismiss_status(),
        None => {}
    }
    let Ok(updater) = &app.updates_rt.updater else { return };
    let reports = !matches!(updater.status(), Status::Idle);
    let open = host.is_open::<UpdateCheckDialog>();
    if reports && !open {
        let _ = host.open_unless_open(UpdateCheckDialog::new(VERSION));
    } else if !reports && open {
        host.cancel::<UpdateCheckDialog>(ctx);
    }
    if let Some(dialog) = host.get_mut::<UpdateCheckDialog>() {
        dialog.set_status(updater.status().clone());
        dialog.set_installing(updater.is_installing());
        dialog.set_message(updater.status_message());
    }
}

fn apply_action(app: &mut SlideApp, ctx: &egui::Context, action: Action) {
    match action {
        Action::OpenUrl(url) => app.open_url(&url),
        // The close path asks about unsaved work; the exit starts the restart helper.
        Action::Close => {
            WindowHost::of(ctx).act(egui::ViewportId::ROOT, WindowAction::Close);
        }
        _ => {}
    }
}

/// Offers a native Stable update or returns the managed install's update instruction.
pub(crate) fn offer(app: &mut SlideApp, tag: &str) -> Result<(), String> {
    let updater = app.updates_rt.updater.as_mut().map_err(|notice| (*notice).to_owned())?;
    // The release's page is the app's release on GitHub, which the prompt's What's new link opens.
    let html_url = format!("https://github.com/{}/releases/tag/{tag}", crate::UPDATE_APP.repo);
    updater.offer(craft::update::Release { tag: tag.into(), html_url, ..Default::default() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neither launch identity may self-update in Flatpak; native Nightly stays launcher-managed.
    #[test]
    fn managed_installs_never_start_the_self_updater() {
        let mut h = crate::test_harness::harness(deckcraft_engine::Session::new(), crate::Services::default());
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        for (stable_services, flatpak, notice) in [(true, true, FLATPAK_UPDATES), (false, true, FLATPAK_UPDATES), (false, false, NIGHTLY_UPDATES)] {
            app.updates_rt = Runtime::new(stable_services, flatpak);
            enable(app);
            assert_eq!(app.run("app.checkUpdates", serde_json::json!({})).unwrap_err(), notice);
            assert!(!app.updates_rt.check_requested, "a refused check must not be queued");
            assert_eq!(offer(app, "v99.0.0").unwrap_err(), notice);
            start_pending_update(app);
            let mut host = DialogHost::new();
            ctx.run_ui(egui::RawInput::default(), |ui| {
                tick(app, ui.ctx());
                run(app, ui.ctx(), &mut host);
            })
            .textures_delta
            .clear();
            assert_eq!(app.updates_rt.updater.as_ref().err(), Some(&notice), "managed installs have no self-updater");
            assert!(!host.is_open::<UpdateCheckDialog>());
        }
    }
}
