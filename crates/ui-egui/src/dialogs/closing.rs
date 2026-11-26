/// Opens this typed dialog in the host.
#[allow(dead_code)] // P3(dialogs-w5): dl.A10
pub(crate) fn open(
    app: &mut crate::SlideApp,
    ctx: &egui::Context,
    host: &mut craft::ui::dialog::DialogHost,
    params: &serde_json::Value,
) -> Result<Option<craft::ui::dialog::DialogId>, String> {
    let _ = (app, ctx, host, params);
    todo!("dl.A10")
}

/// Advances this typed dialog in the host.
#[allow(dead_code)] // P3(dialogs-w5): dl.A10
pub(crate) fn pump(app: &mut crate::SlideApp, ctx: &egui::Context, host: &mut craft::ui::dialog::DialogHost) {
    let _ = (app, ctx, host);
    todo!("dl.A10")
}

/// The closing guard, its scope and prompt state.
#[allow(dead_code)] // P3(dialogs-w5): dl.A11
pub(crate) struct Closing {
    guard: craft::quit::CloseGuard<u64>,
    scope: craft::quit::CloseScope,
    asked: bool,
    pending_uid: Option<u64>,
    completion: Option<(u64, super::super::app::files::SaveOutcome)>,
    reason: Option<String>,
}

impl crate::SlideApp {
    /// Starts the closing prompt for the named documents.
    #[allow(dead_code)] // P3(dialogs-w5): dl.A11
    pub(crate) fn start_closing(&mut self, scope: craft::quit::CloseScope, uids: Vec<u64>) {
        let _ = (scope, uids);
        todo!("dl.A11")
    }
}

impl crate::SlideApp {
    /// Whether the closing guard allows quitting.
    #[allow(dead_code)] // P3(dialogs-w5): dl.A11
    pub(crate) fn quit_allowed(&self) -> bool {
        todo!("dl.A11")
    }
}

impl Closing {
    /// Records a terminal save outcome for the closing pump.
    /// Pending outcomes do not settle a close.
    #[allow(dead_code)] // P3(dialogs-w5): dl.A11
    pub(crate) fn settle(&mut self, uid: u64, outcome: crate::app::files::SaveOutcome) {
        let _ = (uid, outcome);
        todo!("dl.A11")
    }
}
