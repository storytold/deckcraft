use crate::SlideApp;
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

/// Opens Fit, preset percents and a bounded percent field over the current canvas scale.
pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
    let shown = app.ui.zoom.unwrap_or(app.canvas_scale());
    let percent = if shown.is_finite() { f64::from((shown * 100.0).round().clamp(10.0, 400.0)) } else { 100.0 };
    let mut fields = DialogFields::from_pairs([("percent", percent)]);
    percent_changed(&mut fields);
    if app.ui.zoom.is_none() {
        fields.set("zoom", "fit");
    }
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "zoom", fields, move |fields| {
        let mut options = vec![("fit".into(), tl!("Fit").into())];
        options.extend(ZOOM_PRESETS.iter().map(|percent| (percent.to_string(), format!("{percent}%").into())));
        let rows = vec![
            Param::new("zoom", tl!("Zoom to"), ParamKind::radio(options, None)).on_change(zoom_changed),
            Param::number("percent", tl!("Percent:"), 100.0, 1.0, 0)
                .bounds(Some(10.0), Some(400.0))
                .unit(UnitKind::Percent)
                .on_change(percent_changed),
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
    if result.fields.text("zoom") == Some("fit") {
        app.run("view.fit", json!({}))
    } else {
        app.run("view.zoom", json!({"percent": result.fields.number("percent")}))
    }
    .map(|_| ())
}
