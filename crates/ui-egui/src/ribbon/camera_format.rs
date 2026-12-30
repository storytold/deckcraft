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
use serde_json::{Value, json};

/// The selected Cameos' ids: Camera Format commands in a mixed selection change only these.
pub(super) fn cameo_ids(app: &SlideApp) -> Vec<u32> {
    app.session
        .active()
        .map(|st| st.selected_shapes().into_iter().filter(|sh| sh.is_cameo()).map(|sh| sh.id.0).collect())
        .unwrap_or_default()
}

/// Add the selected Cameo ids to `params` unless none is selected (an empty list would fall
/// back to the full selection in the engine).
pub(super) fn with_cameo_ids(mut params: Value, ids: &[u32]) -> Value {
    if !ids.is_empty() {
        params["ids"] = json!(ids);
    }
    params
}

/// The Camera Format tab, in PowerPoint's group order.
pub(super) fn camera_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    camera::camera_section(app, row);
    styles::styles_section(app, row);
    accessibility::accessibility_section(app, row);
    arrange::arrange_section(app, row);
    size::size_section(app, row);
}
