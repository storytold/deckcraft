use craft::text::ui::character::{LineSpacing, ParagraphAlign, ParagraphDialog, ParagraphFormat, SpacingKind, SpecialIndent};
use craft::ui::dialog::{DialogHost, DialogId};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens the paragraph format supplied by the engine, whose lengths are points.
pub(crate) fn open(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, params: &Value) -> Result<Option<DialogId>, String> {
    Ok(Some(reopen(app, ctx, host, format_of(params))))
}

/// Restores an unapplied paragraph draft after the Tabs dialog finishes.
pub(crate) fn reopen(_app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, draft: ParagraphFormat) -> DialogId {
    host.open(ParagraphDialog::new(draft).key("paragraph".to_owned()).held_ok())
}

/// Applies paragraph formatting or opens Tabs with the unapplied draft.
pub(crate) fn pump(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost) {
    let _ = host.take::<ParagraphDialog>();
    let Some(answer) = host.get_mut::<ParagraphDialog>().and_then(ParagraphDialog::take_ok) else { return };
    let result = if answer.open_tabs {
        super::tabs::open_from_paragraph(app, ctx, host, answer.format).map(|_| ())
    } else {
        params_of(&answer.format).and_then(|params| app.run("format.paragraphDialog", params).map(|_| ()))
    };
    if let Some(dialog) = host.get_mut::<ParagraphDialog>() {
        dialog.answer_ok(result.map_err(Into::into));
    }
}

fn format_of(params: &Value) -> ParagraphFormat {
    let number = |key: &str, default| params[key].as_f64().filter(|n| n.is_finite()).unwrap_or(default) as f32;
    let mut format = ParagraphFormat::default();
    format.align = Some(match params["align"].as_str() {
        Some("center" | "ctr") => ParagraphAlign::Center,
        Some("right" | "r") => ParagraphAlign::Right,
        Some("justify" | "just") => ParagraphAlign::Justify,
        Some("justLow") => ParagraphAlign::JustifyLow,
        Some("distributed" | "dist") => ParagraphAlign::Distributed,
        _ => ParagraphAlign::Left,
    });
    format.before_text = Some(number("indentLeft", 0.0));
    format.after_text = Some(Some(number("indentRight", 0.0)));
    format.special = Some(match params["special"].as_str() {
        Some("first") => SpecialIndent::FirstLine,
        Some("hanging") => SpecialIndent::Hanging,
        _ => SpecialIndent::None,
    });
    format.by = Some(number("specialBy", 0.0));
    format.space_before = Some(number("spaceBefore", 0.0));
    format.space_after = Some(number("spaceAfter", 0.0));
    format.space_before_kind = spacing_kind(&params["spaceBeforeKind"]);
    format.space_after_kind = spacing_kind(&params["spaceAfterKind"]);
    format.line_spacing = Some(if params["lineKind"] == "exactly" {
        LineSpacing::Exactly(number("lineValue", 18.0))
    } else {
        LineSpacing::Multiple(number("lineValue", 1.0))
    });
<<<<<<< HEAD
    format
}

fn spacing_kind(value: &Value) -> SpacingKind {
    if value == "pct" { SpacingKind::Lines } else { SpacingKind::Points }
}

fn params_of(format: &ParagraphFormat) -> Result<Value, String> {
    let mut params = json!({});
    if let Some(align) = format.align {
        params["align"] = json!(match align {
            ParagraphAlign::Center => "center",
            ParagraphAlign::Right => "right",
            ParagraphAlign::Justify => "justify",
            ParagraphAlign::JustifyLow => "justLow",
            ParagraphAlign::Distributed => "distributed",
            _ => "left",
        });
    }
    for (key, value) in [
        ("indentLeft", format.before_text),
        ("indentRight", format.after_text.flatten()),
        ("specialBy", format.by),
        ("spaceBefore", format.space_before),
        ("spaceAfter", format.space_after),
    ] {
        if let Some(value) = value {
            params[key] = json!(value);
=======
    ui.label(egui::RichText::new("Spacing").strong());
    ui.horizontal(|ui| {
        let _ = labeled_text(ui, d, "Spacing before", "spaceBefore", 64.0);
        ui.label("pt");
        ui.add_space(12.0);
        let _ = labeled_text(ui, d, "Spacing after", "spaceAfter", 64.0);
        ui.label("pt");
    });
    let mut picked: Option<(&'static str, Option<&'static str>)> = None;
    ui.horizontal(|ui| {
        let field = ui.add_sized(vec2(110.0, 20.0), egui::Label::new("Line spacing"));
        let kind = d.get("lineKind", "multiple");
        let value = d.get("lineValue", "1");
        let combo = egui::ComboBox::from_id_salt("paragraph_line").selected_text(line_preset_label(&kind, &value)).width(140.0).show_ui(ui, |ui| {
            for (label, k, v) in [
                ("Single", "multiple", Some("1")),
                ("1.5 lines", "multiple", Some("1.5")),
                ("Double", "multiple", Some("2")),
                ("Multiple", "multiple", None),
                ("Exactly", "exactly", None),
            ] {
                if ui.selectable_label(line_preset_label(&kind, &value) == label, label).clicked() {
                    picked = Some((k, v));
                }
            }
        });
        let _ = combo.response.labelled_by(field.id);
        ui.add_space(8.0);
        let _ = labeled_text(ui, d, "At", "lineValue", 64.0);
    });
    if let Some((kind, value)) = picked {
        d.fields.insert("lineKind".into(), kind.into());
        if let Some(v) = value {
            d.fields.insert("lineValue".into(), v.into());
        } else if kind == "exactly" && finite_pt(&d.get("lineValue", "1")).is_some_and(|n| n <= 9.99) {
            d.fields.insert("lineValue".into(), "18".into());
        } else if kind == "multiple" && finite_pt(&d.get("lineValue", "1")).is_some_and(|n| n > 9.99) {
            d.fields.insert("lineValue".into(), "1".into());
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
        }
    }
    if let Some(special) = format.special {
        params["special"] = json!(match special {
            SpecialIndent::FirstLine => "first",
            SpecialIndent::Hanging => "hanging",
            _ => "none",
        });
    }
    for (key, kind) in [("spaceBeforeKind", format.space_before_kind), ("spaceAfterKind", format.space_after_kind)] {
        params[key] = json!(if matches!(kind, SpacingKind::Lines) { "pct" } else { "pts" });
    }
    match format.line_spacing {
        Some(LineSpacing::Exactly(value)) => params["lineSpacingPt"] = json!(value),
        Some(LineSpacing::Multiple(value)) => params["lineSpacing"] = json!(value),
        Some(_) => return Err("Only multiple or exact line spacing is supported".to_owned()),
        None => {}
    }
    Ok(params)
}
