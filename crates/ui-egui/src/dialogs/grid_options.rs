use super::{Color32, Dialog, SlideApp, Ui, buttons, check, field, json, num, theme};

fn format_spacing(v: f64) -> String {
    if !v.is_finite() {
        return "6".into();
    }
    if (v - v.round()).abs() < 1e-6 && v.abs() < 1.0e6 { format!("{}", v.round() as i64) } else { format!("{v:.2}") }
}

/// Grid Options: spacing, snap and whether the grid and guides are drawn. OK applies one
/// `view.gridOptions` call; Cancel leaves the presentation as it was.
pub(super) fn grid_options(app: &mut SlideApp, ui: &mut Ui, d: &mut Dialog) -> bool {
    ui.label(egui::RichText::new("Snap").font(theme::bold(13.0)));
    let snap = check(ui, d, "Snap objects to grid", "snap", app.session.prefs.snap_to_grid);
    let smart = check(ui, d, "Snap objects to other objects", "smart", app.session.prefs.smart_guides);
    let spacing_default = format_spacing(app.session.prefs.grid_spacing);
    field(ui, d, "Spacing (pt):", "spacing", &spacing_default);
    ui.add_space(6.0);
    ui.label(egui::RichText::new("Display").font(theme::bold(13.0)));
    let gridlines = check(ui, d, "Display grid on screen", "gridlines", app.ui.gridlines);
    let guides = check(ui, d, "Display drawing guides on screen", "guides", app.ui.guides);
    if let Some(err) = d.fields.get("error").cloned().filter(|s| !s.is_empty()) {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(err).color(Color32::from_rgb(0xB0, 0x30, 0x30)));
    }
    let (ok, cancel) = buttons(ui, "OK");
    if ok {
        let spacing = num(d, "spacing", app.session.prefs.grid_spacing);
        match app.run("view.gridOptions", json!({"spacing": spacing, "snap": snap, "smartGuides": smart, "gridlines": gridlines, "guides": guides})) {
            Ok(_) => return true,
            Err(e) => {
                d.fields.insert("error".into(), e);
                return false;
            }
        }
    }
    cancel
}

use craft::ui::patterns::form_dialogs::{HostedParamDialog, ParamResult};

/// Opens this hosted form with the supplied parameters.
#[allow(dead_code)] // P3(dialogs-w8): dl.A9
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, params: &serde_json::Value) -> HostedParamDialog {
    let _ = (app, ctx, params);
    todo!("dl.A9")
}

/// Applies an accepted form result.
#[allow(dead_code)] // P3(dialogs-w8): dl.A9
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    // P3(dialogs-w8): dl.A9
    let _ = host;
    let _ = (app, result);
    todo!("dl.A9")
}

/// The supported grid spacing in points.
#[allow(dead_code)] // P3(dialogs-w7): dl.A15
pub(crate) const GRID_SPACING_RANGE: std::ops::RangeInclusive<f64> = 1.0..=288.0;
