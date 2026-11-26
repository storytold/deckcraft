/// Shows a colour row and reports the selected colour.
#[allow(dead_code)] // P3(panels-w8): pn.A7
pub(crate) fn color_row(
    app: &mut crate::SlideApp,
    ui: &mut egui::Ui,
    label: &str,
    none: Option<&str>,
    on_pick: impl FnOnce(&mut crate::SlideApp, Option<deckcraft_model::ColorRef>),
) {
    let _ = (app, ui, label, none, on_pick);
    todo!("pn.A7")
}

/// Reports the colour menu or eyedropper answer.
#[allow(dead_code)] // P3(panels-w8): pn.A15
pub(crate) fn color_menu(
    app: &mut crate::SlideApp,
    ui: &mut egui::Ui,
    cx: &mut craft::ui::contract::BodyCx<'_>,
    key: &str,
    none: Option<&str>,
) -> Option<Option<deckcraft_model::ColorRef>> {
    let _ = (app, ui, cx, key, none);
    todo!("pn.A15")
}

/// Reports the colour menu or eyedropper answer.
#[allow(dead_code)] // P3(panels-w8): pn.A15
pub(crate) fn take_color_answer(app: &mut crate::SlideApp, key: &str) -> Option<Option<deckcraft_model::ColorRef>> {
    let _ = (app, key);
    todo!("pn.A15")
}
