use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::{UnitKind, Word};
use serde_json::json;

// PLAN: assumed pub(crate) const GRID_SPACING_RANGE: RangeInclusive<f64> (shell-w4, re-exported by shell-w11)
use crate::app::GRID_SPACING_RANGE;

/// Opens Grid Options with the current snapping and display preferences.
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, _params: &serde_json::Value) -> HostedParamDialog {
    let prefs = &app.session.prefs;
    let (snap, smart, spacing) = (prefs.snap_to_grid, prefs.smart_guides, prefs.grid_spacing);
    let (gridlines, guides) = (app.ui.gridlines, app.ui.guides);
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "gridOptions", DialogFields::new(), move |fields| {
        let rows = vec![
            Param::section(Word::plain(tl!("Snap"))),
            Param::new("snap", Word::plain(tl!("Snap objects to grid")), ParamKind::bool(snap)),
            Param::new("smart", Word::plain(tl!("Snap objects to other objects")), ParamKind::bool(smart)),
            Param::number("spacing", Word::plain(tl!("Spacing (pt):")), spacing, 1.0, 2)
                .unit(UnitKind::Points)
                .bounds(Some(*GRID_SPACING_RANGE.start()), Some(*GRID_SPACING_RANGE.end())),
            Param::section(Word::plain(tl!("Display"))),
            Param::new("gridlines", Word::plain(tl!("Display grid on screen")), ParamKind::bool(gridlines)),
            Param::new("guides", Word::plain(tl!("Display drawing guides on screen")), ParamKind::bool(guides)),
        ];
        ParamDialog::new("gridOptions", Word::plain(tl!("Grid Options")), rows)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .values(Bind::bound(fields))
    })
    .held_ok()
}

/// Applies grid preferences, returning a command refusal to the held form.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    app.run(
        "view.gridOptions",
        json!({
            "spacing": fields.number("spacing"), "snap": fields.bool("snap"), "smartGuides": fields.bool("smart"),
            "gridlines": fields.bool("gridlines"), "guides": fields.bool("guides"),
        }),
    )
    .map(|_| ())
}
