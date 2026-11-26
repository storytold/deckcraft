use craft::ui::patterns::form_dialogs::{HostedParamDialog, ParamResult};

/// Opens this hosted form with the supplied parameters.
#[allow(dead_code)] // P3(dialogs-w10): dl.A9
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, params: &serde_json::Value) -> HostedParamDialog {
    let _ = (app, ctx, params);
    todo!("dl.A9")
}

/// Applies an accepted form result.
#[allow(dead_code)] // P3(dialogs-w10): dl.A9
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    // P3(dialogs-w10): dl.A9
    let _ = host;
    let _ = (app, result);
    todo!("dl.A9")
}

/// Runs an action delivered by the Symbol form.
#[allow(dead_code)] // P3(dialogs-w12): dl.A9
pub(crate) fn action(app: &mut crate::SlideApp, id: &str) -> Result<(), String> {
    let _ = (app, id);
    todo!("dl.A9")
}
