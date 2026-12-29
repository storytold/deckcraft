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

/// The colour box's text for the engine's colour value: a scheme, preset or system name, or an RGB string.
fn color_label(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(object) => {
            ["scheme", "rgb", "preset", "last"].iter().find_map(|key| object.get(*key)).and_then(Value::as_str).unwrap_or("").to_owned()
        }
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
            Param::custom("family", tl!("Font"), move |ui, fields, custom| {
                let mut family = fields.text("family").unwrap_or_default().to_owned();
                let groups = [HostFontGroup::new(None, theme_rows.as_slice())];
                let output = FontPicker::new("Font", Bind::bound(&mut family), crate::ribbon::fonts::catalog()).host(&groups).show(ui);
                if let Some(picked) = output.host_picked {
                    family = picked;
                }
                if let Some(style) = &output.picked_style {
                    // The style row's weight is not in the family the picker commits (#3367): a
                    // standard style sets the Bold/Italic fields, another weight names its
                    // legacy family instead.
                    let font = crate::ribbon::fonts::picked_font(&family, Some(style));
                    family = font.family;
                    if let Some(bold) = font.bold {
                        fields.set("bold", bold);
                    }
                    if let Some(italic) = font.italic {
                        fields.set("italic", italic);
                    }
                }
                custom.gesture(&output.edit.events);
                custom.unparsed(output.edit.unparsed);
                if fields.text("family") != Some(family.as_str()) {
                    fields.set("family", family);
                }
                output.edit.response
            }),
            Param::number("size", tl!("Size"), 18.0, 1.0, 2).unit(UnitKind::Points),
            Param::new("bold", tl!("Bold"), ParamKind::bool(false)),
            Param::new("italic", tl!("Italic"), ParamKind::bool(false)),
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
                crate::i18n::t(label),
                ParamKind::choice(options.iter().map(|(id, name)| ((*id).into(), crate::i18n::t(name).into())).collect(), Some("none".into())),
            ));
        }
        rows.push(Param::new("color", tl!("Color"), ParamKind::text("")));
        rows.push(Param::custom("spacing", tl!("Spacing"), |ui, fields, custom| {
            let presets = [
                Entry::new(NumberPick::Number(-3.0), tl!("Very tight")),
                Entry::new(NumberPick::Number(-1.5), tl!("Tight")),
                Entry::new(NumberPick::Number(0.0), tl!("Normal")),
                Entry::new(NumberPick::Number(3.0), tl!("Loose")),
                Entry::new(NumberPick::Number(6.0), tl!("Very loose")),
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
        ParamDialog::new("font", tl!("Font"), rows)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_enabled(ready)
            .ok_reason("Choose a font".into())
            .below(|ui, fields| {
                let size = fields.number("size").unwrap_or(18.0).clamp(*SAMPLE_PT.start() as f64, *SAMPLE_PT.end() as f64) as f32;
                // PLAN: plan error: DocRun takes a data colour and the framework offers no text ink for a document-size run
                let mut sample = DocRun::new(tl!("AaBbCcDd"), FontRef::proportional(), size, DataColor::new(ui.visuals().text_color()));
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
    // An untouched Color field sends no `color`, so the text keeps its color reference as stored.
    if color != color_label(original) && !color.trim().is_empty() {
        params["color"] = json!(color.trim());
    }
    app.run("format.fontDialog", params).map(|_| ())
}
