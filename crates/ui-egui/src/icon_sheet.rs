/// Lists icons matching a filter.
#[allow(dead_code)] // P3(widgets-w5): wg.A6
pub(crate) fn matching(filter: &str) -> impl Iterator<Item = crate::icons::Icon> {
    let _ = filter;
    std::iter::from_fn(|| todo!("wg.A6"))
}

/// Shows the icon sheet window.
#[allow(dead_code)] // P3(widgets-w5): wg.A6
pub(crate) fn window(ui: &mut egui::Ui, filter: &str) -> bool {
    let _ = (ui, filter);
    todo!("wg.A6")
}
