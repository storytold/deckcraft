/// The cached slide picture, its bounds and render statistics.
#[allow(dead_code)] // P3(canvas-w7): cv.A5
#[derive(Default)]
pub struct SlidePicture {
    pub canvas_renders: u64,
    pub region: Option<egui::Rect>,
    pub last_render_ms: f64,
}

/// Shows the slide picture through the raster display.
#[allow(dead_code)] // P3(canvas-w7): cv.A5
pub(crate) fn show(app: &mut crate::SlideApp, ui: &mut egui::Ui, space: &craft::ui::canvas::CanvasSpace) {
    let _ = (app, ui, space);
    todo!("cv.A5")
}
