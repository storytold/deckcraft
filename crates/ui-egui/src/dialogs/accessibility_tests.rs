//! The checker reveals the location of each finding without editing the deck.

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, test_harness::harness};

#[test]
fn go_to_actions_reveal_slide_and_shape_without_an_undo() {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let first = session.active().unwrap().selection.slide;
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let second = session.active().unwrap().selection.slide;
    session.execute("insert.chart", &json!({})).unwrap();
    session.execute("slide.go", &json!({"index": first})).unwrap();

    let mut h = harness(session, Services::default());
    h.run_steps(3);
    let (findings, targets) = super::findings(h.state_mut());
    let slide_row = targets.iter().position(|&(slide, shape)| slide == first as u64 && shape.is_none()).unwrap();
    let shape_row = targets.iter().position(|&(slide, shape)| slide == second as u64 && shape.is_some()).unwrap();
    let shape = targets[shape_row].1.unwrap();
    let slide_action = format!("Go to: {}", findings[slide_row].text);
    let shape_action = format!("Go to: {}", findings[shape_row].text);
    let undo = h.state().session.active().unwrap().history.undo.len();

    h.state_mut().open_dialog("accessibility", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, &shape_action).click();
    h.run_steps(3);
    let state = h.state().session.active().unwrap();
    assert_eq!(state.selection.slide, second);
    assert_eq!(state.selection.shapes, [deckcraft_model::ShapeId(shape as u32)]);
    assert_eq!(state.history.undo.len(), undo);
    assert!(super::super::open_keys(&h.ctx).iter().any(|key| key == "accessibility"));

    h.get_by_role_and_label(Role::Button, &slide_action).focus();
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let state = h.state().session.active().unwrap();
    assert_eq!(state.selection.slide, first);
    assert!(state.selection.shapes.is_empty());
    assert_eq!(state.history.undo.len(), undo);
    assert!(super::super::open_keys(&h.ctx).iter().any(|key| key == "accessibility"));
}
