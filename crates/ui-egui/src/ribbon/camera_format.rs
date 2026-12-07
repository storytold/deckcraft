//! Camera Format: the contextual tab of a Cameo (a picture with [`deckcraft_model::Shape::cameo`]
//! set). The shell owns the tab's sections; each section lives in its own module so the capture,
//! style, accessibility, arrange and size work can land independently.

mod accessibility;
mod arrange;
mod background;
mod camera;
mod size;
mod styles;
use super::SlideApp;

/// The Cameos in the selection, in selection order. The tab also shows for a mixed selection.
pub(super) fn cameo_ids(app: &SlideApp) -> Vec<u32> {
    app.session.active().map(|st| st.selected_shapes().iter().filter(|s| s.is_cameo()).map(|s| s.id.0).collect()).unwrap_or_default()
}
use craft::menu::ribbon::RibbonRow;

/// The Camera Format tab, in PowerPoint's group order.
pub(super) fn camera_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    background::background_section(app, row);
    camera::camera_section(app, row);
    styles::styles_section(app, row);
    accessibility::accessibility_section(app, row);
    arrange::arrange_section(app, row);
    size::size_section(app, row);
}
