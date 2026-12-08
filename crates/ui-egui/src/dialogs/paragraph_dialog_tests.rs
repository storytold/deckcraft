//! The Paragraph dialog: Home › Paragraph › Paragraph… opens it, OK applies one undo step,
//! and Tabs… edits stops then returns to Paragraph.

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 320.0, 80.0], "text": "Hello"})).unwrap();
    let _ = s.execute("text.exit", &json!({}));
    let mut h = crate::test_harness::harness(s, Services::default());
    h.run_steps(4);
    h
}

fn align_of(h: &Harness<'_, SlideApp>) -> Option<String> {
    let st = h.state().session.active().unwrap();
    st.selected_shapes()
        .first()
        .and_then(|sh| sh.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .and_then(|p| p.props.align.map(|a| a.xml().to_string()))
}

fn tabs_of(h: &Harness<'_, SlideApp>) -> Vec<(f64, String)> {
    let st = h.state().session.active().unwrap();
    st.selected_shapes()
        .first()
        .and_then(|sh| sh.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .and_then(|p| p.props.tabs.clone())
        .unwrap_or_default()
        .into_iter()
        .map(|t| (t.pos, t.align))
        .collect()
}

fn para_props(h: &Harness<'_, SlideApp>) -> deckcraft_model::text::ParaProps {
    h.state()
        .session
        .active()
        .unwrap()
        .selected_shapes()
        .first()
        .and_then(|sh| sh.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .map(|p| p.props.clone())
        .unwrap()
}

#[test]
fn paragraph_button_aligns_text_in_one_undo() {
    let mut h = harness();
    let before = align_of(&h);
    let undo = h.state().session.active().unwrap().history.undo.len();
    let label = h.state().session.commands().into_iter().find(|cmd| cmd.id == "format.paragraphDialog").unwrap().label;
    h.get_by_label("Paragraph…").click();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "paragraph"));
    let indent = 0.5 * 72.0;
    dialog(
        &mut h,
        "ui.dialog.set",
        json!({"dialog": "top", "fields": [
            {"field": "align", "value": "Right"}, {"field": "before_text", "value": indent}
        ]}),
    );
    dialog(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert!(super::open_keys(&h.ctx).is_empty(), "status {:?}", h.state().status);
    assert_eq!(align_of(&h).as_deref(), Some(deckcraft_model::text::Align::Right.xml()));
    let st = h.state().session.active().unwrap();
    let paragraph = &st.selected_shapes()[0].text.as_ref().unwrap().paragraphs[0];
    assert_eq!(paragraph.props.margin_left, Some(indent));
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, label);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(align_of(&h), before);
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), undo);
}

/// The bug this prevents: opening Paragraph with the fields the earlier dialog took (`before` in inches, `align:
/// right`) was refused or set the indent in points.
#[test]
fn opening_fields_as_the_earlier_dialog_took_them_apply() {
    let mut h = harness();
    dialog(&mut h, "ui.dialog.open", json!({"id": "paragraph", "fields": {"before": "0.5", "align": "right"}}));
    dialog(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert!(super::open_keys(&h.ctx).is_empty(), "status {:?}", h.state().status);
    assert_eq!(align_of(&h).as_deref(), Some(deckcraft_model::text::Align::Right.xml()));
    let st = h.state().session.active().unwrap();
    assert_eq!(st.selected_shapes()[0].text.as_ref().unwrap().paragraphs[0].props.margin_left, Some(0.5 * 72.0));
}

/// Paragraph-dialog tab settings apply the chosen stop and return to the paragraph controls.
#[test]
fn tabs_from_paragraph_applies_a_stop_and_returns() {
    let mut h = harness();
    h.get_by_label("Paragraph…").click();
    h.run_steps(2);
    let before = align_of(&h);
    let undo = h.state().session.active().unwrap().history.undo.len();
    let label = h.state().session.commands().into_iter().find(|cmd| cmd.id == "format.tabs").unwrap().label;
    let draft = json!("Right");
    dialog(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "align", "value": draft}));
    h.get_by_label("Tabs…").click();
    h.run_steps(4);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "tabs"), "status {:?}", h.state().status);
    assert_eq!(align_of(&h), before, "Tabs leaves the paragraph draft unapplied");
    let position = 2.0 * 72.0;
    let stop =
        craft::text::ui::ruler::TabStop::new(position as f32, craft::text::ui::ruler::TabAlign::Center, craft::text::ui::ruler::TabLeader::None);
    dialog(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "stops", "value": [stop]}));
    dialog(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "paragraph"), "status {:?}", h.state().status);
    let dialogs = super::inspect(&h.ctx);
    let id = craft::ui::dialog::dialog_id("paragraph").value().to_string();
    let paragraph = dialogs.as_array().unwrap().iter().find(|dialog| dialog["id"] == id).unwrap();
    assert_eq!(paragraph["fields"]["align"], draft);
    assert_eq!(tabs_of(&h), vec![(position, "ctr".into())]);
    let st = h.state().session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, label);
    dialog(&mut h, "ui.dialog.cancel", json!({"dialog": "top"}));
    assert!(super::open_keys(&h.ctx).is_empty());
    assert_eq!(align_of(&h), before, "cancelling Paragraph leaves the document's alignment");
}

/// The Tabs dialog shows its lengths in the document's unit, as the ruler that opens it does.
#[test]
fn tabs_shows_lengths_in_the_document_unit() {
    use deckcraft_geom::Unit;
    for unit in [Unit::Inches, Unit::Centimeters] {
        let mut h = harness();
        h.state_mut().session.prefs.units = unit;
        h.state_mut().open_dialog("tabs", json!({"tabs": [], "defaultTab": 72.0}));
        h.run_steps(4);
        let shown = h.get_by_label("Default tab stops:").value().unwrap_or_default();
        let number: f64 = shown.trim_matches(|c: char| !c.is_ascii_digit() && c != '.').parse().unwrap_or(f64::NAN);
        assert!((number * unit.points_per_unit() - 72.0).abs() < 0.5, "{unit:?}: the default spacing {shown:?} is 72 pt in the unit");
    }
}

fn dialog(h: &mut Harness<'_, SlideApp>, method: &str, params: serde_json::Value) {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, method, &params).unwrap().unwrap();
    h.run_steps(4);
}

#[test]
fn paragraph_dialog_sets_asian_typography_in_one_undo() {
    let mut h = harness();
    assert_eq!(para_props(&h).hanging_punct, None);
    let before = h.state().session.active().unwrap().history.undo.len();
    h.get_by_label("Paragraph…").click();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "paragraph"));
    h.get_by_label("Asian Typography").click();
    h.run_steps(2);
    h.get_by_label("Allow hanging punctuation").click();
    h.run_steps(1);
    h.get_by_label("Allow Latin text to wrap in the middle of a word").click();
    h.run_steps(1);
    h.get_by_label("OK").click();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).is_empty(), "status {:?}", h.state().status);
    let p = para_props(&h);
    assert_eq!(p.hanging_punct, Some(true));
    assert_eq!(p.latin_line_break, Some(true));
    // The box opens checked: an absent `eaLnBrk` means on in the layout, so OK writes the
    // effective value rather than turning Japanese wrapping off as a side effect.
    assert_eq!(p.east_asian_line_break, Some(true), "the effective default is written");
    let undo = &h.state().session.active().unwrap().history.undo;
    assert_eq!(undo.len(), before + 1, "the whole dialog is one undo step");
}

#[test]
fn cancelling_the_paragraph_dialog_leaves_asian_typography_alone() {
    let mut h = harness();
    let before = h.state().session.active().unwrap().history.undo.len();
    h.get_by_label("Paragraph…").click();
    h.run_steps(2);
    h.get_by_label("Asian Typography").click();
    h.run_steps(2);
    h.get_by_label("Allow hanging punctuation").click();
    h.run_steps(1);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).is_empty());
    let p = para_props(&h);
    assert_eq!(p.east_asian_line_break, None);
    assert_eq!(p.hanging_punct, None);
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), before, "nothing was applied");
}
