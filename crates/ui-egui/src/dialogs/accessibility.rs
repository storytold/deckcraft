/// Opens this typed dialog in the host.
#[allow(dead_code)] // P3(dialogs-w16): dl.A10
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
#[allow(dead_code)] // P3(dialogs-w16): dl.A10
pub(crate) fn pump(app: &mut crate::SlideApp, ctx: &egui::Context, host: &mut craft::ui::dialog::DialogHost) {
    let _ = (app, ctx, host);
    todo!("dl.A10")
}
