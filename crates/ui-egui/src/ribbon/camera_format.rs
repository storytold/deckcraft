//! Camera Format: the contextual tab of a Cameo (a picture with [`deckcraft_model::Shape::cameo`]
//! set). The shell owns the tab's sections; each section lives in its own module so the capture,
//! style, accessibility, arrange and size work can land independently.

mod accessibility;
mod arrange;
mod camera;
mod size;
mod styles;
use super::SlideApp;
use craft::menu::ribbon::RibbonRow;

pub(super) fn selected_cameo_ids(app: &SlideApp) -> Vec<u32> {
    app.session.active().map(|d| d.selected_shapes().iter().filter(|s| s.is_cameo()).map(|s| s.id.0).collect()).unwrap_or_default()
}

pub(super) fn all_selected_cameos(app: &SlideApp) -> bool {
    app.session.active().is_some_and(|d| {
        let selected = d.selected_shapes();
        !selected.is_empty() && selected.iter().all(|s| s.is_cameo())
    })
}

/// The Camera Format tab, in PowerPoint's group order.
pub(super) fn camera_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    camera::camera_section(app, row);
    styles::styles_section(app, row);
    accessibility::accessibility_section(app, row);
    arrange::arrange_section(app, row);
    size::size_section(app, row);
}
