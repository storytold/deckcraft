//! Camera Format: the contextual tab of a Cameo (a picture with [`deckcraft_model::Shape::cameo`]
//! set). The shell owns the tab's sections; each section lives in its own module so the capture,
//! style, accessibility, arrange and size work can land independently.

use craft::menu::ribbon::RibbonRow;

mod accessibility;
mod arrange;
mod camera;
mod size;
mod styles;
use super::SlideApp;

/// The Camera Format tab, in PowerPoint's group order.
pub(super) fn camera_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    camera::camera_section(app, row);
    styles::styles_section(app, row);
    accessibility::accessibility_section(app, row);
    arrange::arrange_section(app, row);
    size::size_section(app, row);
}
