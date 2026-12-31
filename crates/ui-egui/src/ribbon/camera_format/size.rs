//! Camera Format ▸ Size: Crop (with Crop to Shape), Height, Width and Size and Position.

use super::super::Icon;
use super::super::SlideApp;
use super::super::arrange::size_group;
use super::super::galleries::shapes_gallery_presets;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::CommandRef;
use egui::Ui;
use serde_json::json;

pub(super) fn size_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("camera.crop", "Camera Size", Icon::Crop.id().into()), |ui| {
        let opener = Button::new("Crop").icon(Icon::Crop.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
        Menu::new("Crop").opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| crop_menu(app, ui, cx));
    });
    // The Size controls act on the Cameos of the selection, not on every selected shape. The
    // dialog resolves them when it runs, so a saved toolbar button carries no shape ids.
    let ids = super::cameo_ids(app);
    size_group(app, row, Some(&ids), "camera.sizePosition");
}

fn crop_menu(app: &mut SlideApp, ui: &mut Ui, cx: &mut craft::ui::contract::BodyCx<'_>) {
    MenuItem::heading("Crop to Shape").show(ui);
    if let Some(preset) = shapes_gallery_presets(ui, cx) {
        let ids = super::cameo_ids(app);
        if !ids.is_empty() {
            let _ = app.run("shape.change", json!({"preset": preset, "ids": ids}));
        }
        cx.request_close();
    }
    let ids = super::cameo_ids(app);
    if !ids.is_empty() {
        for (label, v) in [("Crop 10% each side", 0.1), ("Crop 20% each side", 0.2), ("Reset Crop", 0.0)] {
            if MenuItem::command(CommandRef::with_params("picture.crop", json!({"left": v, "top": v, "right": v, "bottom": v, "ids": ids})))
                .label(label)
                .show(ui)
                .ran
            {
                cx.request_close();
            }
        }
    }
}
