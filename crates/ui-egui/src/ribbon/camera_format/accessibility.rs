//! Camera Format ▸ Accessibility.

use super::super::Icon;
use super::super::SlideApp;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{Props as _, Show as _};
use craft::ui::runtime::commands::CommandRef;
use serde_json::json;

pub(super) fn accessibility_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let _ = app;
    row.group(RibbonGroup::new("camera.accessibility", tl!("Accessibility"), Icon::AltText.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "altText"})))
            .icon(Icon::AltText.id())
            .label(tl!("Alt\nText"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}
