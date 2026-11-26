/// Shows a preset grid and returns the selected key.
#[allow(dead_code)] // P3(panels-w9): pn.A9
pub(crate) fn preset_grid<K: Clone + Eq + std::hash::Hash + Send + Sync + 'static>(
    ui: &mut egui::Ui,
    label: &str,
    presets: &[(K, craft::ui::runtime::env::Label)],
    current: Option<K>,
    aspect: craft::ui::list::ThumbAspect,
    paint: impl Fn(&craft::ui::primitives::ContentPainterCx<'_>, egui::Rect, &K),
) -> Option<K> {
    let _ = (ui, label, presets, current, aspect, paint);
    todo!("pn.A9")
}
