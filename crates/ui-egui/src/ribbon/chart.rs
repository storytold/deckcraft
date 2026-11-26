// P3(ribbon-w11): rb.A16
use super::arrange::arrange_group_base;
use super::insert::chart_menu_types;
use super::{Icon, SlideApp, Ui, big, big_button, group, json};

// P3(ribbon-w11): rb.A4
pub(super) fn chart_design_base(app: &mut SlideApp, ui: &mut Ui) {
    group(ui, |ui| {
        let r = big_button(ui, Icon::ChangeChartType, "Change\nChart Type", true);
        egui::Popup::menu(&r).show(|ui| {
            for k in chart_menu_types() {
                let Some(k) = k else {
                    ui.separator();
                    continue;
                };
                if ui.button(k.label()).clicked() {
                    // Replace the chart's type keeping its data.
                    if let Some(id) = app.session.active().and_then(|d| d.selection.shapes.first().copied()) {
                        let _ = app.run("chart.type", json!({"id": id.0, "type": format!("{k:?}")}));
                    }
                }
            }
        });
        big(app, ui, Icon::EditData, "Edit\nData", "app.dialog", json!({"id": "chartData"}));
    });
    // P3(ribbon-w11): rb.A16
    arrange_group_base(app, ui);
}

/// Opens this tab's ribbon groups.
#[allow(dead_code)] // P3(ribbon-w11): rb.A4
pub(crate) fn chart_design(app: &mut SlideApp, row: &mut craft::menu::ribbon::RibbonRow<'_>) {
    let _ = (app, row);
    todo!("rb.A4")
}
