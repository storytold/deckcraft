//! The Columns dialog preserves untouched properties and groups both edits in one undo step.

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 320.0, 160.0], "text": "Hello"})).unwrap();
    let _ = s.execute("text.exit", &json!({}));
    harness_of(s)
}

/// Two text boxes with different columns, both selected: 2 columns 9 pt apart, and 3 columns
/// 36 pt apart.
fn two_boxes() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    let mut ids = Vec::new();
    for (y, count, spacing) in [(80.0, 2, 9.0), (300.0, 3, 36.0)] {
        ids.push(s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, y, 320.0, 160.0], "text": "Hello"})).unwrap()["id"].clone());
        let _ = s.execute("text.exit", &json!({}));
        s.execute("format.columns", &json!({"count": count, "spacing": spacing})).unwrap();
    }
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    harness_of(s)
}

fn harness_of(s: Session) -> Harness<'static, SlideApp> {
<<<<<<< HEAD
    let mut h: Harness<'static, SlideApp> = crate::test_harness::harness(s, Services::default());
=======
    let app = SlideApp::new(s, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(4);
    h
}

fn columns_of(h: &Harness<'_, SlideApp>) -> (Option<u32>, Option<f64>) {
    let st = h.state().session.active().unwrap();
    let body = st.selected_shapes().first().and_then(|sh| sh.text.as_ref()).map(|t| t.body.clone()).unwrap_or_default();
    (body.columns, body.col_spacing)
}

fn columns_of_each(h: &Harness<'_, SlideApp>) -> Vec<(Option<u32>, Option<f64>)> {
    let st = h.state().session.active().unwrap();
    st.selected_shapes().iter().map(|sh| sh.text.as_ref().map(|t| (t.body.columns, t.body.col_spacing)).unwrap_or_default()).collect()
}

fn dialog_method(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, method, &params).unwrap().unwrap();
}

fn confirm(h: &mut Harness<'_, SlideApp>) {
    dialog_method(h, "ui.dialog.confirm", json!({"dialog": "top"}));
    for _ in 0..8 {
        h.run_steps(1);
        if !super::open_keys(&h.ctx).iter().any(|key| key == "columns") {
            break;
        }
    }
    assert!(!super::open_keys(&h.ctx).iter().any(|key| key == "columns"), "status {:?}", h.state().status);
}

/// Opens Columns on the selection and accepts edits through the hosted dialog's input path.
fn ok_with(h: &mut Harness<'_, SlideApp>, fields: &[(&str, Value)]) {
    h.state_mut().run("format.columns", json!({})).unwrap();
    h.run_steps(2);
    for (key, value) in fields {
        dialog_method(h, "ui.dialog.set", json!({"dialog": "top", "field": key, "value": value}));
    }
    confirm(h);
}

/// A field left as shown preserves each selected text box's own property.
#[test]
fn a_field_left_as_shown_keeps_each_text_box_s_own_value() {
    let mut h = two_boxes();
    let before = columns_of_each(&h);
    let count = 4;
    ok_with(&mut h, &[("count", json!(count))]);
    assert_eq!(columns_of_each(&h), before.iter().map(|(_, spacing)| (Some(count), *spacing)).collect::<Vec<_>>(), "Number only");

    let mut h = two_boxes();
    let before = columns_of_each(&h);
    let spacing = 36.0;
    ok_with(&mut h, &[("spacing", json!(spacing))]);
    assert_eq!(columns_of_each(&h), before.iter().map(|(count, _)| (*count, Some(spacing))).collect::<Vec<_>>(), "Spacing only");

    let mut h = two_boxes();
    let before = columns_of_each(&h);
    let n = h.state().session.active().unwrap().history.undo.len();
    ok_with(&mut h, &[]);
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), n);
    assert_eq!(columns_of_each(&h), before);
}

fn field(h: &Harness<'_, SlideApp>, key: &str) -> Option<Value> {
    super::inspect(&h.ctx).as_array()?.iter().find(|dialog| dialog["key"] == "columns")?.get("fields")?.get(key).cloned()
}

#[test]
fn more_columns_sets_the_number_and_spacing_in_one_undo() {
    let mut h = harness();
    h.state_mut().session.execute("format.columns", &json!({"count": 3, "spacing": 9.0})).unwrap();
    let before = columns_of(&h);
    let label = h.state().session.commands().into_iter().find(|command| command.id == "format.columns").unwrap().label;
    h.run_steps(2);
    h.get_by_label("Columns").click();
    h.run_steps(2);
    h.get_by_label("More Columns…").click();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "columns"), "status {:?}", h.state().status);
    assert_eq!(field(&h, "count").and_then(|value| value.as_u64()), before.0.map(u64::from));
    assert_eq!(field(&h, "spacing").and_then(|value| value.as_f64()), before.1);
    let (count, spacing) = (2, 36.0);
    for (key, value) in [("count", json!(count)), ("spacing", json!(spacing))] {
        dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": key, "value": value}));
    }
    let n = h.state().session.active().unwrap().history.undo.len();
    confirm(&mut h);
    assert_eq!(columns_of(&h), (Some(count), Some(spacing)));
    let undo = &h.state().session.active().unwrap().history.undo;
    assert_eq!(undo.len(), n + 1);
    assert_eq!(undo.last().unwrap().label, label);
}
