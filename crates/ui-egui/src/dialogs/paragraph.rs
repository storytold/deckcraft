use craft::text::ui::character::{AsianTypography, LineSpacing, ParagraphAlign, ParagraphDialog, ParagraphFormat, SpacingKind, SpecialIndent};
use craft::ui::dialog::{DialogHost, DialogId};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens the paragraph format supplied by the engine, whose lengths are points.
pub(crate) fn open(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, params: &Value) -> Result<Option<DialogId>, String> {
    Ok(Some(reopen(app, ctx, host, format_of(params))))
}

/// Restores an unapplied paragraph draft after the Tabs dialog finishes.
pub(crate) fn reopen(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, draft: ParagraphFormat) -> DialogId {
    host.open(ParagraphDialog::new(draft).unit(crate::canvas::doc_unit(app.session.prefs.units)).key("paragraph".to_owned()).word(true).held_ok())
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
    // The Asian Typography page shows only in Word's paged form, which also needs the
    // Line and Page Breaks page; the three options below are that page's DeckCraft fields.
    format.breaks = Some(format.breaks.unwrap_or_default());
    format.asian = Some(AsianTypography {
        kinsoku: Some(params["eastAsianLineBreak"].as_bool().unwrap_or(true)),
        word_wrap: Some(params["latinLineBreak"].as_bool().unwrap_or(false)),
        overflow_punct: Some(params["hangingPunctuation"].as_bool().unwrap_or(false)),
        ..AsianTypography::default()
    });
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
    if let Some(asian) = &format.asian {
        if let Some(on) = asian.kinsoku {
            params["eastAsianLineBreak"] = json!(on);
        }
        if let Some(on) = asian.overflow_punct {
            params["hangingPunctuation"] = json!(on);
        }
        if let Some(on) = asian.word_wrap {
            params["latinLineBreak"] = json!(on);
        }
    }
    Ok(params)
}
