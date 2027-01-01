//! The Alt Text pane: a typed description is committed when the pane stops drawing, and a
//! save writes the description the pane holds.

use deckcraft_engine::{Selection, Session, Target};
use deckcraft_model::ShapeId;
use egui_kittest::Harness;
use serde_json::json;

use crate::state::AltTextDraft;
use crate::{Services, SlideApp};

/// A slide with one selected Cameo and the Alt Text pane open.
fn pane() -> (Harness<'static, SlideApp>, ShapeId) {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    h.state_mut().ui.pane = Some("altText".into());
    h.run_steps(3);
    (h, ShapeId(u32::try_from(id).unwrap()))
}

fn descr(h: &Harness<'_, SlideApp>, id: ShapeId) -> String {
    h.state().session.active().unwrap().shape(id).unwrap().descr.clone()
}

#[test]
fn a_pane_that_is_not_drawn_commits_its_draft() {
    let (mut h, id) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    // The user typed a description; the pane still holds it and the document does not.
    h.state_mut().ui.alt_text_draft = Some(AltTextDraft {
        uid,
        shape: id.0,
        target: Target::Slides,
        slide: 0,
        base: original.clone(),
        text: "A webcam view of the speaker".into(),
    });
    assert_eq!(descr(&h, id), original);
    // The pane stops drawing: the frame commits what it held.
    h.state_mut().ui.pane = None;
    h.run_steps(3);
    assert_eq!(descr(&h, id), "A webcam view of the speaker", "closing the pane keeps what was typed");
    assert!(h.state().ui.alt_text_draft.is_none());
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(descr(&h, id), original, "and the commit is one undo step");
}

#[test]
fn a_save_writes_the_description_the_pane_holds() {
    let (mut h, id) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    h.state_mut().ui.alt_text_draft =
        Some(AltTextDraft { uid, shape: id.0, target: Target::Slides, slide: 0, base: original.clone(), text: "Kept on save".into() });
    // The save snapshots the document, so the draft must be written before it.
    h.state_mut().save();
    assert_eq!(descr(&h, id), "Kept on save", "the save writes what the pane holds");
}

/// A layout shape's draft is resolved in its layout, written on save/flush, and Undo restores
/// it while leaving the user's current selection alone.
#[test]
fn a_layout_draft_is_written_and_its_undo_keeps_the_selection() {
    let mut s = Session::with_new();
    s.execute("view.slideMaster", &json!({"layout": 0})).expect("layout view");
    let layout_shape = ShapeId(s.execute("master.insertPlaceholder", &json!({"kind": "text"})).expect("placeholder")["id"].as_u64().unwrap() as u32);
    let layout_target = Target::Layout { master: 0, layout: 0 };
    let layout_descr = |s: &Session| {
        let sel = Selection { target: layout_target, ..Default::default() };
        deckcraft_model::find_shape(deckcraft_engine::shapes_of(&s.doc().unwrap().doc, &sel), layout_shape).unwrap().descr.clone()
    };
    let original = layout_descr(&s);
    s.execute("view.closeMaster", &json!({})).unwrap();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let other =
        ShapeId(s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})).unwrap()["id"].as_u64().unwrap() as u32);
    s.execute("edit.select", &json!({"ids": [other]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    let uid = h.state().session.active().unwrap().uid;
    h.state_mut().ui.alt_text_draft =
        Some(AltTextDraft { uid, shape: layout_shape.0, target: layout_target, slide: 0, base: original.clone(), text: "Layout label".into() });
    h.state_mut().ui.pane = None;
    h.run_steps(3);
    assert_eq!(layout_descr(&h.state().session), "Layout label", "the layout draft was written");
    assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![other], "flushing did not change the selection");
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layout_descr(&h.state().session), original, "undo restores the layout description");
    assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![other], "undo keeps the selected shape");
}

/// The Description editor keeps its undo history per object: Undo in one object's field cannot
/// bring back the text typed for the object selected before it.
#[test]
fn undo_in_the_description_field_does_not_restore_another_objects_text() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let a = s.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    h.state_mut().ui.pane = Some("altText".into());
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Description").type_text("Camera on the left");
    h.run_steps(2);
    // Select the other object: its description is empty.
    h.state_mut().session.execute("edit.select", &json!({"ids": [b]})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Description").focus();
    h.run_steps(1);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(2);
    let draft = h.state().ui.alt_text_draft.clone().expect("a draft for the second object");
    assert_eq!(draft.shape, b as u32);
    assert_ne!(draft.text, "Camera on the left", "Undo cannot restore the first object's text");
}
