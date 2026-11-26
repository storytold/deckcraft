/// Opens this typed dialog in the host.
#[allow(dead_code)] // P3(dialogs-w15): dl.A10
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
#[allow(dead_code)] // P3(dialogs-w15): dl.A10
pub(crate) fn pump(app: &mut crate::SlideApp, ctx: &egui::Context, host: &mut craft::ui::dialog::DialogHost) {
    let _ = (app, ctx, host);
    todo!("dl.A10")
}

/// The locations in the spelling review.
#[allow(dead_code)] // P3(dialogs-w15): dl.A12
#[derive(Default)]
pub(crate) struct SpellingRun {
    pub(crate) locations: Vec<serde_json::Value>,
}
