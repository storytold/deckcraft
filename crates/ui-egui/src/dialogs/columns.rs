use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::{Value, json};

// PLAN: assumed deckcraft_engine::cmd::format::{COLUMN_COUNT_RANGE, PARAGRAPH_PT_RANGE} re-exports (ribbon-w3)
use deckcraft_engine::cmd::format::{COLUMN_COUNT_RANGE, PARAGRAPH_PT_RANGE};

/// Opens Columns with hidden opening values so untouched fields preserve mixed selections.
pub(crate) fn open(_app: &crate::SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let count = params.get("count").and_then(Value::as_i64).unwrap_or(1);
    let spacing = params.get("spacing").and_then(Value::as_f64).unwrap_or(0.0);
    let count_kind = ParamKind::int(Some(i64::from(*COLUMN_COUNT_RANGE.start())), Some(i64::from(*COLUMN_COUNT_RANGE.end())), count);
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "columns", DialogFields::new(), move |fields| {
        let rows = vec![
            Param::new("count", crate::i18n::kept_colon(tl!("Number:")), count_kind.clone()),
            Param::number("spacing", crate::i18n::kept_colon(tl!("Spacing (in):")), spacing, 0.01, 2)
                .length(LengthUnits::new(UnitKind::Points, UnitKind::Inches, 72.0))
                .bounds(Some(*PARAGRAPH_PT_RANGE.start()), Some(*PARAGRAPH_PT_RANGE.end())),
            Param::new("shownCount", "", count_kind.clone()).shown(false),
            Param::number("shownSpacing", "", spacing, 0.01, 2).shown(false),
        ];
        ParamDialog::new("columns", tl!("Columns"), rows).layout(ParamLayout::Document).caption_column(true).values(Bind::bound(fields))
    })
    .held_ok()
}

/// Applies only edited column properties in one command, leaving untouched boxes' values intact.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let mut params = serde_json::Map::new();
    if fields.int("count") != fields.int("shownCount") {
        params.insert("count".into(), json!(fields.int("count")));
    }
    if fields.number("spacing") != fields.number("shownSpacing") {
        params.insert("spacing".into(), json!(fields.number("spacing")));
    }
    if params.is_empty() { Ok(()) } else { app.run("format.columns", Value::Object(params)).map(|_| ()) }
}
