//! One background check at start-up (and on demand from Help) for a newer release, and the modal
//! prompt that offers to update and restart. The flow itself is `craft::update::updater::Updater`.

use craft::ui::dialog::{DialogHost, DialogResult};
use craft::ui::runtime::windows::{WindowAction, WindowHost};

use craft::update::stack_dialogs::{CheckChoice, UpdateCheckDialog};
use craft::update::updater::{self, Action, Status, Updater};

use crate::SlideApp;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What Help > Check for Updates… answers in Nightly, which ArtCraft Launcher updates.
pub(crate) const NIGHTLY_UPDATES: &str = "DeckCraft Nightly is updated by ArtCraft Launcher";

pub(crate) struct Runtime {
    updater: Updater,
    /// The desktop host turns the check at start on; tests and the web build leave it off.
    enabled: bool,
    check_requested: bool,
    /// The stable self-updater (its feed, cache and records under Stable's folders) is a stable
    /// service only. The launch identity is read once, when the UI state is built, so every entry
    /// point below agrees and no test can reselect the process-wide identity.
    stable_services: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            updater: Updater::new(&crate::UPDATE_APP, VERSION),
            enabled: false,
            check_requested: false,
            stable_services: crate::os_window::stable_services_allowed(),
        }
    }
}

pub(crate) fn enable(app: &mut SlideApp) {
    app.updates_rt.enabled = true;
}

/// Help > Check for Updates…: runs a check and reports the outcome either way. Nightly has no
/// update check of its own (the Launcher owns the install) and never touches Stable's updater.
pub(crate) fn request_check(app: &mut SlideApp) -> Result<(), String> {
    if !app.updates_rt.stable_services {
        return Err(NIGHTLY_UPDATES.into());
    }
    if !matches!(app.updates_rt.updater.status(), Status::Checking) {
        app.updates_rt.check_requested = true;
    }
    Ok(())
}

/// Starts the helper of an update that is ready, so that it installs once the process has exited.
/// Later calls do nothing; Nightly has no ready stable update to start.
pub(crate) fn start_pending_update(app: &mut SlideApp) {
    if app.updates_rt.stable_services {
        app.updates_rt.updater.start_pending_update();
    }
}

pub(crate) fn tick(app: &mut SlideApp, ctx: &egui::Context) {
    let rt = &mut app.updates_rt;
    if !rt.stable_services {
        return;
    }
    if std::mem::take(&mut rt.check_requested) {
        rt.updater.check_now();
    } else if rt.enabled {
        rt.updater.check_at_start();
    }
    rt.updater.tick(ctx);
}

/// Advances the update dialogs using the pump's already-locked host.
pub(crate) fn run(app: &mut SlideApp, ctx: &egui::Context, host: &mut DialogHost) {
    if !app.updates_rt.stable_services {
        return;
    }
    // Installation and closing wait until every document is saved.
    let clean = !app.session.documents().iter().any(|document| document.is_dirty());
    let action = app.updates_rt.updater.run(host, clean);
    apply_action(app, ctx, action);

    // Answered before the dialog is kept open below, so a dismissed result does not open again.
    match host.take::<UpdateCheckDialog>() {
        Some(DialogResult::Ok(CheckChoice::CheckNow | CheckChoice::CheckAgain)) => app.updates_rt.check_requested = true,
        Some(DialogResult::Ok(CheckChoice::RestartToUpdate)) => app.updates_rt.updater.restart_to_update(),
        Some(DialogResult::Ok(CheckChoice::Update)) => {
            app.updates_rt.updater.request_install(clean);
        }
        Some(DialogResult::Ok(CheckChoice::Download)) => {
            if let Some(release) = app.updates_rt.updater.available() {
                let action = updater::download_action(&crate::UPDATE_APP, release);
                apply_action(app, ctx, action);
            }
        }
        // OK, Esc, the close box and a release prompt that took its place dismiss the outcome it showed.
        Some(_) => app.updates_rt.updater.dismiss_status(),
        None => {}
    }
    let updater = &app.updates_rt.updater;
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

/// Offers an update or returns the Nightly update notice.
pub(crate) fn offer(app: &mut SlideApp, tag: &str) -> Result<(), String> {
    if !app.updates_rt.stable_services {
        return Err(NIGHTLY_UPDATES.into());
    }
    // The release's page is the app's release on GitHub, which the prompt's What's new link opens.
    let html_url = format!("https://github.com/{}/releases/tag/{tag}", crate::UPDATE_APP.repo);
    app.updates_rt.updater.offer(craft::update::Release { tag: tag.into(), html_url, ..Default::default() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nightly's launcher owns updates, so stable services stay idle through every entry point.
    #[test]
    fn a_nightly_launch_never_starts_the_stable_updater() {
        let mut h = crate::test_harness::harness(deckcraft_engine::Session::new(), crate::Services::default());
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        assert!(app.updates_rt.stable_services, "the test binary is a stable launch");
        app.updates_rt.stable_services = false;
        assert_eq!(request_check(app), Err(NIGHTLY_UPDATES.to_string()));
        assert!(!app.updates_rt.check_requested, "a refused check must not be queued");
        assert_eq!(offer(app, "v99.0.0"), Err(NIGHTLY_UPDATES.to_string()));
        start_pending_update(app);
        let mut host = DialogHost::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            tick(app, ui.ctx());
            run(app, ui.ctx(), &mut host);
        })
        .textures_delta
        .clear();
        assert_eq!(app.updates_rt.updater.status(), &Status::Idle, "Nightly never drives the updater");
    }

    /// The identity is sampled when the UI state is built, so the answer cannot drift later.
    #[test]
    fn the_updater_reads_the_launch_identity_once() {
        assert_eq!(Runtime::default().stable_services, crate::os_window::stable_services_allowed());
        assert_eq!(crate::os_window::identity(), crate::os_window::LaunchIdentity::Stable);
    }
}
