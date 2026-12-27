use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout};
use craft::ui::runtime::env::Label;
use deckcraft_engine::gif_export::{DEFAULT_SECONDS, DEFAULT_WIDTH, MAX_SECONDS, MAX_WIDTH, MIN_SECONDS, MIN_WIDTH, SIZE_PRESETS, check_seconds};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;
use crate::app::files::{pdf_resolution, smaller_pdf_label};

fn options<const N: usize>(values: [(&'static str, &'static str); N]) -> Vec<(String, Label)> {
    values.into_iter().map(|(key, label)| (key.into(), crate::i18n::t(label).into())).collect()
}

/// Opens export format and format-specific options on the document form.
pub(crate) fn open(app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    let n = app.session.active().map_or(0, |state| state.doc.slides.len()) as i64;
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "export", DialogFields::new(), move |fields| {
        ParamDialog::new("export", tl!("Export"), rows(n))
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
            .radios(RadioLayout::Column)
            .ok_label(Label::from(tl!("Export")))
    })
}

/// The export form's rows for a deck of `n` slides.
fn rows(n: i64) -> Vec<Param> {
    let mut sizes: Vec<_> = SIZE_PRESETS
        .into_iter()
        .map(|(key, _)| {
            let label = match key {
                "small" => "Small (640 px wide)",
                "large" => "Large (1280 px wide)",
                "extraLarge" => "Extra Large (1920 px wide)",
                _ => "Medium (960 px wide)",
            };
            (key.to_owned(), Label::from(crate::i18n::t(label)))
        })
        .collect();
    sizes.push(("custom".into(), tl!("Custom width").into()));
    vec![
        Param::new(
            "fmt",
            tl!("Export the presentation as:"),
            ParamKind::radio(
                options([
                    ("pdf", "PDF document (.pdf)"),
                    ("png", "PNG images (current slide)"),
                    ("pngAll", "PNG images (all slides)"),
                    ("jpeg", "JPEG image (current slide)"),
                    ("jpegAll", "JPEG images (all slides)"),
                    ("pptx", "PowerPoint Presentation (.pptx)"),
                    ("outline", "Outline (.txt)"),
                    ("gif", "Animated GIF (.gif)"),
                    ("rtf", "Outline/RTF (.rtf)"),
                ]),
                Some("pdf".into()),
            ),
        ),
        Param::new(
            "layout",
            tl!("Print layout:"),
            ParamKind::choice(
                options([
                    ("slides", "Full Page Slides"),
                    ("notes", "Notes Pages"),
                    ("h1", "Handouts (1 slide per page)"),
                    ("h2", "Handouts (2 slides per page)"),
                    ("h3", "Handouts (3 slides per page)"),
                    ("h4", "Handouts (4 slides per page)"),
                    ("h6", "Handouts (6 slides per page)"),
                    ("h9", "Handouts (9 slides per page)"),
                ]),
                Some("slides".into()),
            ),
        )
        .visible_when("fmt", "pdf"),
        Param::new("hidden", tl!("Include hidden slides"), ParamKind::bool(false)).visible_when("fmt", "pdf"),
        Param::new("smallerPdf", smaller_pdf_label(), ParamKind::bool(false)).visible_when("fmt", "pdf"),
        Param::new("pngTransparent", tl!("Transparent background"), ParamKind::bool(false))
            .visible_when_in("fmt", ["png", "pngAll"])
            .tooltip(tl!("Leave the slide background out: only what is on the slide is drawn")),
        Param::new("gifSize", tl!("Size:"), ParamKind::choice(sizes, Some("medium".into()))).visible_when("fmt", "gif"),
        Param::new(
            "gifWidth",
            tl!("Width (pixels):"),
            ParamKind::int(Some(i64::from(MIN_WIDTH)), Some(i64::from(MAX_WIDTH)), i64::from(DEFAULT_WIDTH)),
        )
        .visible_when("fmt", "gif")
        .visible_when("gifSize", "custom"),
        Param::number("gifSeconds", tl!("Seconds per slide:"), DEFAULT_SECONDS, 0.1, 1)
            .bounds(Some(MIN_SECONDS), Some(MAX_SECONDS))
            .visible_when("fmt", "gif"),
        Param::new("gifFrom", tl!("From slide:"), ParamKind::int(Some(1), Some(n), 1)).visible_when("fmt", "gif"),
        Param::new("gifTo", tl!("To slide:"), ParamKind::int(Some(1), Some(n), n)).visible_when("fmt", "gif"),
        Param::new("gifLoop", tl!("Loop forever"), ParamKind::bool(true)).visible_when("fmt", "gif"),
        Param::new("gifHidden", tl!("Include hidden slides"), ParamKind::bool(false)).visible_when("fmt", "gif"),
    ]
}

/// Validates the slide range and exports with the accepted format's options.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let fmt = fields.text("fmt").unwrap_or("pdf");
    let extra = match fmt {
        "pdf" => {
            let (layout, per_page) = match fields.text("layout").unwrap_or("slides") {
                "notes" => ("notes", 0),
                "h1" => ("handouts", 1),
                "h2" => ("handouts", 2),
                "h3" => ("handouts", 3),
                "h4" => ("handouts", 4),
                "h6" => ("handouts", 6),
                "h9" => ("handouts", 9),
                _ => ("slides", 0),
            };
            let mut params = json!({"layout": layout, "includeHidden": fields.bool("hidden").unwrap_or(false)});
            // `perPage` is a handouts setting; `file.export` refuses it with the other layouts.
            if layout == "handouts" {
                params["perPage"] = json!(per_page);
            }
            pdf_resolution(params, fields.bool("smallerPdf").unwrap_or(false))
        }
        "png" | "pngAll" => {
            json!({"transparentBackground": fields.bool("pngTransparent").unwrap_or(false)})
        }
        "gif" => {
            let n = app.session.active().map_or(0, |state| state.doc.slides.len()) as i64;
            let (from, to) = (fields.int("gifFrom").unwrap_or(1), fields.int("gifTo").unwrap_or(n));
            if !(1 <= from && from <= to && to <= n) {
                return Err(crate::i18n::fmt(tl!("Slides: choose a range from 1 to {n}"), &[("n", &n.to_string())]));
            }
            let size = fields.text("gifSize").unwrap_or("medium");
            let width = if size == "custom" { json!(fields.int("gifWidth").unwrap_or(i64::from(DEFAULT_WIDTH))) } else { json!(size) };
            let seconds = check_seconds(fields.number("gifSeconds").unwrap_or(DEFAULT_SECONDS)).map_err(|error| error.to_string())?;
            let mut params = json!({
                "width": width, "secondsPerSlide": seconds,
                "loop": fields.bool("gifLoop").unwrap_or(true), "includeHidden": fields.bool("gifHidden").unwrap_or(false),
            });
            // The UI's inclusive 1..2 is the engine's indices [0, 1]; a full range uses its all-slides default.
            if from != 1 || to != n {
                params["slides"] = json!(((from - 1)..to).collect::<Vec<_>>());
            }
            params
        }
        _ => json!({}),
    };
    app.export_as(fmt, extra);
    Ok(())
}
