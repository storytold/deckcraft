//! Size and Position dialog: the Shape Format launcher opens it, and OK applies one undo step.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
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

/// A queued Size and Position request belongs to the deck that resolved its ids: if another deck
/// becomes active before the pump opens it, confirming must not resize that deck's shape.
#[test]
fn a_queued_dialog_keeps_the_deck_that_resolved_its_ids() {
    let mut h = harness();
    let id = h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 50.0, 200.0, 100.0]})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let deck_a = h.state().session.active().unwrap().uid;
    // The request is queued for deck A, and deck B becomes active before the pump opens it.
    h.state_mut().run("shape.sizePosition", json!({"ids": [id], "lockAspect": true})).unwrap();
    h.state_mut().session.execute("file.new", &json!({})).unwrap();
    // Different geometry from deck A's shape, so a wrong-deck write would be visible.
    let other =
        h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 20.0, 60.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": []})).unwrap();
    h.run_steps(2);
    assert_ne!(h.state().session.active().unwrap().uid, deck_a, "deck B is active when the dialog opens");
    let dialogs = super::inspect(&h.ctx);
    let dlg = dialogs.as_array().unwrap().iter().find(|dialog| dialog["key"] == "sizePosition").expect("the queued dialog opened");
    assert_eq!(dlg["fields"]["docUid"].as_i64(), Some(deck_a as i64), "the dialog keeps the deck that resolved its ids");
    let before = box_of(h.state(), other);
    dialog(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert_eq!(box_of(h.state(), other), before, "confirming does not resize the other deck's shape");
}

fn dialog(h: &mut Harness<'_, SlideApp>, method: &str, params: serde_json::Value) {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, method, &params).unwrap().unwrap();
    h.run_steps(4);
}
