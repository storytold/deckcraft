use craft::behavior::kurbo::Point;
use craft::behavior::{EditEvent, RulerUnits, TickLabels, Ticks};
use craft::text::ui::DocUnit;
use craft::text::ui::ruler::{ParagraphModel, RulerNumbers, RulerValues, TabAlign, TabLeader, TabStop, TextRuler};
use craft::ui::canvas::{CENTIMETRE_LABEL_STEP_MIN, CanvasSpace, RulerText, Rulers};
use craft::ui::contract::{Bind, Show as _};
use craft::ui::runtime::env::UnitKind;
use deckcraft_geom::Unit;
use serde_json::json;

use crate::SlideApp;

/// The document's unit scale and tick rule for both canvas rulers, numbered from the slide's edge with a minus sign
/// before it.
// PLAN: plan error: canvas-w6 must supply ruler_text(prefs.units) to Canvas::rulers; Rulers owns no unit prop.
pub(super) fn ruler_text(unit: Unit) -> RulerText {
    let (kind, ticks) = match unit {
        Unit::Inches => (UnitKind::Inches, Ticks::Custom(inch_steps)),
        Unit::Centimeters => (UnitKind::Centimetres, Ticks::Custom(centimetre_steps)),
        Unit::Points => (UnitKind::Points, Ticks::decimal(false)),
        Unit::Pixels => (UnitKind::Pixels, Ticks::decimal(true)),
    };
    RulerText::new(RulerUnits::new(1.0 / unit.points_per_unit(), ticks).with_labels(TickLabels::Signed), kind)
}

/// The stencil ruler's tick scale: a labelled tick every inch with quarter-inch ticks, or every
/// centimetre with half-centimetre ticks; points and pixels use the inch rule.
pub(super) fn tick_steps(unit: Unit) -> (f64, u32) {
    match unit {
        Unit::Centimeters => (unit.points_per_unit(), 2),
        _ => (72.0, 4),
    }
}

/// A label every inch with quarter-inch ticks.
fn inch_steps(points_per_inch: f64) -> (f64, u32) {
    whole_steps(points_per_inch, 4)
}

/// A label every centimetre with half-centimetre ticks.
fn centimetre_steps(points_per_cm: f64) -> (f64, u32) {
    whole_steps(points_per_cm, 2)
}

/// Every whole unit labelled with `subdivisions` ticks to it; where a unit is too narrow for its label, every 2, 5, 10
/// and so on units, halved.
fn whole_steps(points_per_unit: f64, subdivisions: u32) -> (f64, u32) {
    const STEPS: [f64; 7] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0];
    let room = f64::from(CENTIMETRE_LABEL_STEP_MIN);
    let step = STEPS.into_iter().find(|step| step * points_per_unit >= room).unwrap_or(1000.0);
    (step, if step > 1.0 { 2 } else { subdivisions })
}

/// The document's unit as the text controls take it: the ruler's, and the Tabs dialog it opens.
pub(crate) fn doc_unit(unit: Unit) -> DocUnit {
    DocUnit::new(ruler_text(unit).kind, UnitKind::POINTS_PER_INCH / Unit::Pixels.points_per_unit())
}

/// Builds display-only rulers whose origin stays at the slide origin.
pub(crate) fn rulers(app: &SlideApp) -> Option<Rulers<'static>> {
    app.ui.ruler.then(|| Rulers::new(tl!("Rulers"), Bind::given(Point::ZERO)).origin_locked(true).interactive(false))
}

/// Hosts the paragraph ruler over the full canvas's top strip. The body is clipped to the view inside the strips, so
/// the ruler shows with the clip opened over the canvas again (`strips_clip`), where it takes its own presses.
pub(crate) fn show_text_ruler(app: &mut SlideApp, ui: &mut egui::Ui, space: &CanvasSpace, full: egui::Rect, strips_clip: egui::Rect) {
    if !app.ui.ruler || app.session.active().is_none_or(|st| st.selection.text.is_none()) {
        return;
    }
    let Ok(info) = app.session.execute("format.ruler", &json!({})) else { return };
    if info["rotated"].as_bool().unwrap_or(true) {
        return;
    }
    let number = |key: &str| info[key].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
    let mut values = RulerValues::default();
    values.left_indent = number("marginLeft") as f32;
    values.first_line_indent = number("indent") as f32;
    values.stops = info["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|stop| {
            let position = stop["pos"].as_f64()? as f32;
            Some(TabStop::new(position, tab_align(stop["align"].as_str().unwrap_or("l")), TabLeader::None))
        })
        .collect();
    let (top, _, corner) = Rulers::strips(ui, full);
    let unit = app.session.prefs.units;
    let body_clip = ui.clip_rect();
    ui.set_clip_rect(strips_clip);
    let output = TextRuler::new(tl!("Text ruler"), Bind::given(values.clone()), number("width") as f32)
        .model(ParagraphModel::TextBox)
        .corner(corner)
        .scale(space.view.zoom as f32)
        .origin(space.view.to_screen(Point::new(number("x"), 0.0)).x)
        .numbers(RulerNumbers::document(number("x") as f32))
        .unit(doc_unit(unit))
        .kind(app.ruler_tab_kind)
        .show_at(ui, top.union(corner));
    ui.set_clip_rect(body_clip);
    if let Some(kind) = output.kind {
        app.ruler_tab_kind = kind;
    }
    if output.open_tabs_dialog {
        app.open_dialog("tabs", json!({}));
    }
    for event in &output.edit.events {
        if let EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } = event
            && let Err(error) = commit_values(app, &values, after)
        {
            app.set_status(error);
        }
    }
}

fn commit_values(app: &mut SlideApp, before: &RulerValues, after: &RulerValues) -> Result<(), String> {
    let left = after.left_indent != before.left_indent;
    let first = after.first_line_indent != before.first_line_indent;
    if left || first {
        let mut params = json!({});
        if left {
            params["indentLeft"] = json!(after.left_indent);
        }
        if first {
            // First is relative to Left: hanging from ml to q keeps ml + ind fixed.
            params["indentFirst"] = json!(after.first_line_indent);
        }
        app.run("format.paragraph", params)?;
    }
    if after.stops != before.stops {
        let stops: Vec<_> = after.stops.iter().map(|stop| json!({"pos": stop.position, "align": align_code(stop.align)})).collect();
        app.run("format.tabs", json!({"set": stops}))?;
    }
    Ok(())
}

const TAB_ALIGNS: [(&str, TabAlign); 4] = [("l", TabAlign::Left), ("ctr", TabAlign::Center), ("r", TabAlign::Right), ("dec", TabAlign::Decimal)];

fn tab_align(code: &str) -> TabAlign {
    TAB_ALIGNS.iter().find(|(name, _)| *name == code).map_or(TabAlign::Left, |(_, align)| *align)
}

fn align_code(align: TabAlign) -> &'static str {
    TAB_ALIGNS.iter().find(|(_, kind)| *kind == align).map_or("l", |(code, _)| *code)
}
