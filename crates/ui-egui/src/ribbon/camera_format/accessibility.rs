//! Camera Format ▸ Accessibility.

use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{Props as _, Show as _};
use serde_json::json;

use super::super::{Icon, SlideApp};

pub(super) fn accessibility_section(_app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("cameraFormat.accessibility", "Accessibility", Icon::AltText.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "altText"})))
            .icon(Icon::AltText.id())
            .label("Alt Text")
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}
