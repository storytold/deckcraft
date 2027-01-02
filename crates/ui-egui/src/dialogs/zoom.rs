use crate::{SlideApp, ViewMode};
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout};
use craft::ui::runtime::env::UnitKind;
use egui::Context;
use serde_json::{Value, json};

/// Preset percents in the Zoom dialog, largest first.
const ZOOM_PRESETS: &[u32] = &[400, 200, 150, 100, 75, 66, 50, 33];

fn preset(percent: f64) -> Option<String> {
    ZOOM_PRESETS.iter().find(|&&value| f64::from(value) == percent).map(u32::to_string)
}

fn zoom_changed(fields: &mut DialogFields) {
    if let Some(percent) = fields.text("zoom").and_then(|value| value.parse::<f64>().ok()) {
        fields.set("percent", percent);
    }
}

fn percent_changed(fields: &mut DialogFields) {
    if let Some(value) = fields.number("percent").and_then(preset) {
        fields.set("zoom", value);
    } else {
        fields.set_mixed("zoom");
    }
}

/// Opens Fit, preset percents and a bounded percent field over the current canvas scale. In the Slide Sorter the dialog
/// works on the thumbnail zoom, which is limited to 50%-300% (#1753).
pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
    let sorter = app.ui.view == ViewMode::Sorter;
    let (low, high) = if sorter { (50.0, 300.0) } else { (10.0, 400.0) };
    let shown = if sorter { app.ui.sorter_zoom } else { app.ui.zoom.unwrap_or(app.canvas_scale()) };
    let percent = if shown.is_finite() { f64::from((shown * 100.0).round()).clamp(low, high) } else { 100.0 };
    let mut fields = DialogFields::from_pairs([("percent", percent)]);
    percent_changed(&mut fields);
    // The view the dialog opened in stays its target, whatever view is current when it is confirmed.
    fields.set("target", if sorter { "sorter" } else { "editor" });
    if !sorter && app.ui.zoom.is_none() {
        fields.set("zoom", "fit");
    }
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "zoom", fields, move |fields| {
        let mut options = vec![("fit".into(), tl!("Fit").into())];
        options.extend(
            ZOOM_PRESETS
                .iter()
                .filter(|percent| !sorter || (50..=300).contains(*percent))
                .map(|percent| (percent.to_string(), format!("{percent}%").into())),
        );
        let rows = vec![
            Param::new("zoom", tl!("Zoom to"), ParamKind::radio(options, None)).on_change(zoom_changed),
            Param::number("percent", tl!("Percent:"), 100.0, 1.0, 0).bounds(Some(low), Some(high)).unit(UnitKind::Percent).on_change(percent_changed),
        ];
        ParamDialog::new("zoom", tl!("Zoom"), rows)
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
            .radios(RadioLayout::Column)
            .ok_label(tl!("OK").into())
    })
}

/// Applies the accepted zoom through the registered view commands.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
    let sorter = result.fields.text("target") == Some("sorter");
    if sorter != (app.ui.view == ViewMode::Sorter) {
        // The view changed while the dialog was open (a command sent by automation): the zoom still goes to the view
        // the dialog showed, as `view.zoom` and `view.fit` would set it there.
        let fit = result.fields.text("zoom") == Some("fit");
        let percent = result.fields.number("percent").filter(|percent| percent.is_finite());
        if sorter {
            app.ui.sorter_zoom = if fit { 1.0 } else { percent.map_or(app.ui.sorter_zoom, |percent| (percent as f32 / 100.0).clamp(0.5, 3.0)) };
        } else {
            app.ui.zoom = if fit { None } else { percent.map(|percent| (percent as f32 / 100.0).clamp(0.1, 4.0)).or(app.ui.zoom) };
        }
        return Ok(());
    }
    if result.fields.text("zoom") == Some("fit") {
        app.run("view.fit", json!({}))
    } else {
        app.run("view.zoom", json!({"percent": result.fields.number("percent")}))
    }
    .map(|_| ())
}
