use std::sync::Arc;

use craft::font_manager::picker::{FontPicker, HostFontGroup};
use craft::ui::contract::{Bind, Entry, Show as _};
use craft::ui::dialog::DialogHost;
use craft::ui::display::Text;
use craft::ui::fonts::FontRef;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::primitives::DocRun;
use craft::ui::runtime::env::UnitKind;
use craft::ui::style::DataColor;
use craft::ui::text::{NumberField, NumberPick};
use serde_json::{Value, json};

use crate::SlideApp;

/// The colour box's text for the engine's colour value: a scheme name or an RGB string.
fn color_label(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(object) => object.get("scheme").or_else(|| object.get("rgb")).and_then(Value::as_str).unwrap_or("").to_owned(),
        _ => String::new(),
    }
}

/// The sizes the sample shows at: small enough to fit the form, large enough to read.
const SAMPLE_PT: std::ops::RangeInclusive<f32> = 12.0..=28.0;

/// Opens the font form over the engine's resolved selection formatting.
pub(crate) fn open(app: &SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let mut fields = DialogFields::new();
    fields.set("family", params["family"].as_str().unwrap_or(""));
    fields.set("size", params["size"].as_f64().unwrap_or(18.0));
    fields.set("spacing", params["spacing"].as_f64().unwrap_or(0.0));
    for key in ["bold", "italic"] {
        fields.set(key, params[key].as_bool().unwrap_or(false));
    }
<<<<<<< HEAD
    for key in ["underline", "strike", "baseline", "caps"] {
        fields.set(key, params[key].as_str().unwrap_or("none"));
    }
    let color = params.get("color").cloned().unwrap_or(Value::Null);
    fields.set("color", color_label(&color));
    fields.set("colorWas", FieldValue::Json(color));
    let theme_rows = Arc::new(crate::ribbon::fonts::theme_font_rows(app));
    HostedParamDialog::new(ctx, "font", fields, move |fields| {
        let theme_rows = Arc::clone(&theme_rows);
        let mut rows = vec![
            Param::custom("family", "Font", move |ui, fields, custom| {
                let mut family = fields.text("family").unwrap_or_default().to_owned();
                let groups = [HostFontGroup::new(None, theme_rows.as_slice())];
                let output = FontPicker::new("Font", Bind::bound(&mut family), crate::ribbon::fonts::catalog()).host(&groups).show(ui);
                if let Some(picked) = output.host_picked {
                    family = picked;
=======
    ui.horizontal(|ui| {
        let field = ui.add_sized(vec2(88.0, 20.0), egui::Label::new("Font"));
        let combo = egui::ComboBox::from_id_salt("font_dialog_family")
            .selected_text(if family.is_empty() { " " } else { family.as_str() })
            .width(300.0)
            .show_ui(ui, |ui| {
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    for f in &fams {
                        if ui.selectable_label(family == *f, f).clicked() {
                            d.fields.insert("family".into(), f.clone());
                        }
                    }
                });
            });
        let _ = combo.response.labelled_by(field.id);
    });
    ui.horizontal(|ui| {
        let _ = labeled_text(ui, d, "Size", "size", 64.0);
        ui.add_space(16.0);
        check(ui, d, "Bold", "bold", false);
        check(ui, d, "Italic", "italic", false);
    });
    ui.horizontal(|ui| {
        ui.add_sized(vec2(88.0, 20.0), egui::Label::new("Underline"));
        choice(
            ui,
            d,
            "font_dialog_underline",
            "Underline",
            "underline",
            &[("none", "None"), ("sng", "Single"), ("dbl", "Double"), ("heavy", "Heavy"), ("dotted", "Dotted"), ("dash", "Dash"), ("wavy", "Wavy")],
        );
        ui.add_space(8.0);
        let _ = labeled_text(ui, d, "Color", "color", 110.0);
    });
    ui.horizontal(|ui| {
        ui.add_sized(vec2(88.0, 20.0), egui::Label::new("Strikethrough"));
        choice(ui, d, "font_dialog_strike", "Strikethrough", "strike", &[("none", "None"), ("sng", "Single"), ("dbl", "Double")]);
    });
    ui.horizontal(|ui| {
        ui.add_sized(vec2(88.0, 20.0), egui::Label::new("Baseline"));
        choice(ui, d, "font_dialog_baseline", "Baseline", "baseline", &[("none", "None"), ("super", "Superscript"), ("sub", "Subscript")]);
        ui.add_space(8.0);
        ui.label("Caps");
        choice(ui, d, "font_dialog_caps", "Caps", "caps", &[("none", "None"), ("small", "Small caps"), ("all", "All caps")]);
    });
    ui.horizontal(|ui| {
        ui.add_sized(vec2(88.0, 20.0), egui::Label::new("Spacing"));
        let mut spacing = d.get("spacing", "0");
        let edited = ui.add(egui::TextEdit::singleline(&mut spacing).desired_width(64.0).hint_text("pt"));
        let mut picked = None;
        let combo = egui::ComboBox::from_id_salt("font_dialog_spacing")
            .selected_text(match spacing.as_str() {
                "-3" => "Very tight",
                "-1.5" => "Tight",
                "0" => "Normal",
                "3" => "Loose",
                "6" => "Very loose",
                other => other,
            })
            .width(120.0)
            .show_ui(ui, |ui| {
                for (v, l) in [("-3", "Very tight"), ("-1.5", "Tight"), ("0", "Normal"), ("3", "Loose"), ("6", "Very loose")] {
                    if ui.selectable_label(spacing == v, l).clicked() {
                        picked = Some(v.to_string());
                    }
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                }
                custom.gesture(&output.edit.events);
                custom.unparsed(output.edit.unparsed);
                if fields.text("family") != Some(family.as_str()) {
                    fields.set("family", family);
                }
                output.edit.response
            }),
            Param::number("size", "Size", 18.0, 1.0, 2).unit(UnitKind::Points),
            Param::new("bold", "Bold", ParamKind::bool(false)),
            Param::new("italic", "Italic", ParamKind::bool(false)),
        ];
        for (key, label, options) in [
            (
                "underline",
                "Underline",
                &[
                    ("none", "None"),
                    ("sng", "Single"),
                    ("dbl", "Double"),
                    ("heavy", "Heavy"),
                    ("dotted", "Dotted"),
                    ("dash", "Dash"),
                    ("wavy", "Wavy"),
                ][..],
            ),
            ("strike", "Strikethrough", &[("none", "None"), ("sng", "Single"), ("dbl", "Double")][..]),
            ("baseline", "Baseline", &[("none", "None"), ("super", "Superscript"), ("sub", "Subscript")][..]),
            ("caps", "Caps", &[("none", "None"), ("small", "Small caps"), ("all", "All caps")][..]),
        ] {
            rows.push(Param::new(
                key,
                label,
                ParamKind::choice(options.iter().map(|(id, name)| ((*id).into(), (*name).into())).collect(), Some("none".into())),
            ));
        }
        rows.push(Param::new("color", "Color", ParamKind::text("")));
        rows.push(Param::custom("spacing", "Spacing", |ui, fields, custom| {
            let presets = [
                Entry::new(NumberPick::Number(-3.0), "Very tight"),
                Entry::new(NumberPick::Number(-1.5), "Tight"),
                Entry::new(NumberPick::Number(0.0), "Normal"),
                Entry::new(NumberPick::Number(3.0), "Loose"),
                Entry::new(NumberPick::Number(6.0), "Very loose"),
            ];
            let mut spacing = fields.number("spacing");
            let output = NumberField::new("Spacing", Bind::bound(&mut spacing)).unit_kind(UnitKind::Points).presets(&presets).show(ui);
            custom.gesture(&output.edit.events);
            custom.unparsed(output.edit.unparsed || spacing.is_none());
            if spacing != fields.number("spacing") {
                if let Some(spacing) = spacing {
                    fields.set("spacing", spacing);
                } else {
                    fields.remove("spacing");
                }
            }
            output.edit.response
        }));
        // PLAN: plan error: no hidden Json row kind in Param; the hidden custom row needs a response without a raw egui allocation
        rows.push(Param::custom("colorWas", "", |ui, _, _| ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover())).shown(false));
        let ready = !fields.text("family").unwrap_or_default().trim().is_empty();
        ParamDialog::new("font", "Font", rows)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_enabled(ready)
            .ok_reason("Choose a font".into())
            .below(|ui, fields| {
                let size = fields.number("size").unwrap_or(18.0).clamp(*SAMPLE_PT.start() as f64, *SAMPLE_PT.end() as f64) as f32;
                // PLAN: plan error: DocRun takes a data colour and the framework offers no text ink for a document-size run
                let mut sample = DocRun::new("AaBbCcDd", FontRef::proportional(), size, DataColor::new(ui.visuals().text_color()));
                if fields.bool("bold").unwrap_or(false) {
                    sample = sample.bold();
                }
                if fields.bool("italic").unwrap_or(false) {
                    sample = sample.italic();
                }
                if fields.text("underline").unwrap_or("none") != "none" {
                    sample = sample.underline();
                }
                if fields.text("strike").unwrap_or("none") != "none" {
                    sample = sample.strikethrough();
                }
                Text::spans(&[sample]).show(ui);
            })
            .values(Bind::bound(fields))
    })
}

/// Applies every font field as one formatting command, preserving an unchanged colour's source.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let mut params = json!({
        "family": fields.text("family").unwrap_or_default().trim(),
        "size": fields.number("size"),
        "bold": fields.bool("bold").unwrap_or(false),
        "italic": fields.bool("italic").unwrap_or(false),
        "underline": fields.text("underline").unwrap_or("none"),
        "strike": fields.text("strike").unwrap_or("none"),
        "baseline": fields.text("baseline").unwrap_or("none"),
        "caps": fields.text("caps").unwrap_or("none"),
        "spacing": fields.number("spacing"),
    });
    let color = fields.text("color").unwrap_or_default();
    let original = match fields.get("colorWas") {
        Some(FieldValue::Json(value)) => value,
        _ => &Value::Null,
    };
    if color == color_label(original) {
        if !original.is_null() {
            params["color"] = original.clone();
        }
    } else if !color.trim().is_empty() {
        params["color"] = json!(color.trim());
    }
    app.run("format.fontDialog", params).map(|_| ())
}
