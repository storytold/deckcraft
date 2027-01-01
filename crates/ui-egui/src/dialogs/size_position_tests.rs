//! Size and Position dialog: the Shape Format launcher opens it, and OK applies one undo step.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(
        deckcraft_engine::Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    h.run_steps(2);
    h
}

fn box_of(app: &SlideApp, id: u64) -> (f64, f64, f64, f64, f64) {
    let st = app.session.active().unwrap();
    let x = st.shape(deckcraft_model::ShapeId(id as u32)).and_then(|s| s.xfrm).unwrap();
    (x.x, x.y, x.w, x.h, x.rot)
}

#[test]
fn size_button_sets_width_in_one_undo() {
    let mut h = harness();
    let id = h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 50.0, 200.0, 100.0]})).unwrap()["id"]
        .as_u64()
        .unwrap();
    h.state_mut().ui.tab = "Shape Format".into();
    h.run_steps(2);
    let before = box_of(h.state(), id);
    let before_undo = h.state().session.active().unwrap().history.undo.len();
    let label = h.state().session.commands().into_iter().find(|cmd| cmd.id == "shape.sizePosition").unwrap().label;
    h.get_by_label("Size and Position…").click();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "sizePosition"));
    let dialogs = super::inspect(&h.ctx);
    let dlg = dialogs.as_array().unwrap().iter().find(|dialog| dialog["key"] == "sizePosition").unwrap();
    assert_eq!(dlg["fields"]["w"].as_f64(), Some(before.2));
    assert_eq!(dlg["fields"]["h"].as_f64(), Some(before.3));
    assert_eq!(dlg["fields"]["lock"].as_bool(), Some(false));
    let width = 4.0 * 72.0;
    dialog(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "w", "value": width}));
    dialog(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert!(super::open_keys(&h.ctx).is_empty());
    assert_eq!(box_of(h.state(), id), (before.0, before.1, width, before.3, before.4));
    let undo = &h.state().session.active().unwrap().history.undo;
    assert_eq!(undo.last().unwrap().label, label);
    assert_eq!(undo.len(), before_undo + 1);
    let n = undo.len();
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(box_of(h.state(), id), before);
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), n - 1);
}

#[test]
fn lock_aspect_from_the_dialog_scales_height() {
    let mut h = harness();
    let id = h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 50.0, 200.0, 100.0]})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let before = box_of(h.state(), id);
    h.state_mut().run("shape.sizePosition", json!({})).unwrap();
    h.run_steps(2);
    dialog(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "lock", "value": true}));
    h.get_by_label("Width").click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(1);
    h.get_by_label("Width").type_text("4 in");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).is_empty(), "Enter in the width field is OK");
    let after = box_of(h.state(), id);
    let width = 4.0 * 72.0;
    assert_eq!(after, (before.0, before.1, width, before.3 * width / before.2, before.4));
    assert!(after.3 > before.3, "typing the width scales the height through the linked gesture");
}

fn dialog(h: &mut Harness<'_, SlideApp>, method: &str, params: serde_json::Value) {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, method, &params).unwrap().unwrap();
    h.run_steps(4);
}

/// A horizontal line first has zero opening height. With a second object the height fields
/// cannot scale from zero, so they are disabled with a reason instead of failing on OK; width
/// stays available and relative.
#[test]
fn a_zero_opening_height_disables_height_before_ok() {
    let mut h = harness();
    let line =
        h.state_mut().session.execute("shape.insert", &json!({"preset": "line", "rect": [10.0, 20.0, 100.0, 0.0]})).unwrap()["id"].as_u64().unwrap();
    let rect = h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 50.0, 200.0, 100.0]})).unwrap()["id"]
        .as_u64()
        .unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [line, rect]})).unwrap();
    h.state_mut().run("shape.sizePosition", json!({})).unwrap();
    h.run_steps(2);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "sizePosition"), "the dialog opened");
    assert!(h.get_by_label("Height").accesskit_node().is_disabled(), "Height is disabled for a zero opening height");
    assert!(h.get_by_label("Scale Height").accesskit_node().is_disabled(), "Scale Height is disabled too");
    assert!(!h.get_by_label("Width").accesskit_node().is_disabled(), "a positive opening width keeps Width");
    assert!(h.query_by_label_contains("zero height").is_some(), "the dialog explains why");
    let ctx = h.ctx.clone();
    let refused = super::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "h", "value": 60.0}))
        .expect("a dialog method")
        .expect_err("a disabled field cannot be set");
    assert!(refused.contains("inactive") || refused.contains("disabled"), "{refused}");
    // Width is still editable by its percentage and OK applies it to the selection.
    dialog(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "scaleW", "value": 150.0}));
    dialog(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert!(super::open_keys(&h.ctx).is_empty(), "OK closes the dialog");
    let line_xfrm = h.state().session.active().unwrap().shape(deckcraft_model::ShapeId(line as u32)).unwrap().xfrm.unwrap();
    assert!((line_xfrm.w - 150.0).abs() < 1e-6, "the line scaled to 150 points wide: {}", line_xfrm.w);
    assert_eq!(line_xfrm.h, 0.0, "the unedited zero height is preserved: {}", line_xfrm.h);
}
