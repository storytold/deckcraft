/// Hosts the text editor over the slide picture, except during animation previews.
#[allow(dead_code)] // P3(canvas-w8): cv.A3
pub(crate) fn show_editor(
    app: &mut crate::SlideApp,
    ui: &mut egui::Ui,
    space: &craft::ui::canvas::CanvasSpace,
) -> Option<craft::text::ui::editor::TextEditorOutput> {
    let _ = (app, ui, space);
    todo!("cv.A3")
}
