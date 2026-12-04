//! Camera Format ▸ Size: Crop (with Crop to Shape), Height, Width and Size and Position.

use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::display::Divider;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::commands;
use serde_json::json;

use super::super::arrange::size_group;
use super::super::galleries::mask_gallery;
use super::super::{Icon, SlideApp};

pub(super) fn size_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("cameraFormat.crop", "Crop", Icon::Crop.id().into()), |ui| {
        let opener = Button::new("Crop")
            .icon(Icon::Crop.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new("Crop").opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            MenuItem::heading("Crop to Shape").show(ui);
            // A mask applies to the selection: only offer it while the Cameo is the selection, and
            // only presets that enclose an area (a picture masked to a line would vanish).
            if commands::resolve(ui.ctx(), "camera.style").enabled {
                if let Some(preset) = mask_gallery(ui, cx) {
                    let _ = app.run("shape.change", json!({"preset": preset}));
                    cx.request_close();
                }
            }
            Divider::horizontal().show(ui);
            for (label, value) in [("Crop 10% each side", 0.1), ("Crop 20% each side", 0.2), ("Reset Crop", 0.0)] {
                if MenuItem::command(CommandRef::with_params("picture.crop", json!({"left": value, "top": value, "right": value, "bottom": value})))
                    .label(label)
                    .show(ui)
                    .ran
                {
                    cx.request_close();
                }
            }
        });
    });
    size_group(app, row);
}
