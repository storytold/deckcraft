//! Camera Format ▸ Size: Crop (with Crop to Shape), Height, Width and Size and Position.

use super::super::Icon;
use super::super::SlideApp;
use super::super::arrange::size_group;
use super::super::galleries::mask_gallery;
use super::selected_cameo_ids;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::CommandRef;
use egui::Ui;
use serde_json::json;

pub(super) fn size_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("camera.crop", tl!("Camera Size"), Icon::Crop.id().into()), |ui| {
        let opener = Button::new(tl!("Crop")).icon(Icon::Crop.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
        Menu::new(tl!("Crop")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| crop_menu(app, ui, cx));
    });
    size_group(app, row);
}

fn crop_menu(app: &mut SlideApp, ui: &mut Ui, cx: &mut craft::ui::contract::BodyCx<'_>) {
    let ids = selected_cameo_ids(app);
    MenuItem::heading(tl!("Crop to Shape")).show(ui);
    if let Some(preset) = mask_gallery(ui, cx) {
        let _ = app.run("shape.change", json!({"preset": preset, "ids": ids.clone()}));
        cx.request_close();
    }
    for (label, v) in [("Crop 10% each side", 0.1), ("Crop 20% each side", 0.2), ("Reset Crop", 0.0)] {
        if MenuItem::command(CommandRef::with_params("picture.crop", json!({"left": v, "top": v, "right": v, "bottom": v, "ids": ids.clone()})))
            .label(tl!(label))
            .show(ui)
            .ran
        {
            cx.request_close();
        }
    }
}
