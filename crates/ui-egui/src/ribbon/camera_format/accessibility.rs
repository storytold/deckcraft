//! Camera Format ▸ Accessibility.

use super::super::Icon;
use super::super::SlideApp;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{Props as _, Show as _};
use craft::ui::runtime::commands::CommandRef;
use serde_json::json;

pub(super) fn accessibility_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    // Alt Text edits the selected Cameos only: the dialog must not reach an ordinary shape that
    // happens to share the selection.
    let ids = super::cameo_ids(app);
    row.group(RibbonGroup::new("camera.accessibility", "Accessibility", Icon::AltText.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "altText", "ids": ids})))
            .icon(Icon::AltText.id())
            .label(tl!("Alt\nText"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}
