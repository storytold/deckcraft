//! Arrange ▸ Align: Align to Slide and Align Selected Objects, as in PowerPoint. One object aligns
//! to the slide and several to each other, until the other choice is picked for that selection.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui::accesskit::Toggled;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

/// A blank slide with three rectangles at different places; `select` picks which are selected.
fn harness(select: &[usize]) -> (Harness<'static, SlideApp>, Vec<ShapeId>) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let ids: Vec<ShapeId> = [[100.0, 100.0], [300.0, 200.0], [500.0, 250.0]]
        .iter()
        .map(|[x, y]| {
            let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 80.0, 60.0]})).unwrap();
            ShapeId(r["id"].as_u64().unwrap() as u32)
        })
        .collect();
    let picked: Vec<u32> = select.iter().map(|&i| ids[i].0).collect();
    s.execute("selection.select", &json!({"ids": picked})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Shape Format".into();
    h.run_steps(3);
    (h, ids)
}

fn pick(h: &mut Harness<'_, SlideApp>, item: &str) {
    h.get_by_label("Align").click();
    h.run_steps(2);
    h.get_by_label(item).click();
    h.run_steps(2);
}

fn marked(h: &mut Harness<'_, SlideApp>) -> (bool, bool) {
    h.get_by_label("Align").click();
    h.run_steps(2);
    let m = (
        h.get_by_label("Align to Slide").accesskit_node().toggled() == Some(Toggled::True),
        h.get_by_label("Align Selected Objects").accesskit_node().toggled() == Some(Toggled::True),
    );
    // Esc would also clear the selection: a second click on Align closes the menu.
    h.get_by_label("Align").click();
    h.run_steps(2);
    m
}

fn pos(h: &Harness<'_, SlideApp>, id: ShapeId) -> (f64, f64) {
    let x = h.state().session.active().unwrap().shape(id).unwrap().xfrm.unwrap();
    (x.x, x.y)
}

#[test]
fn distribute_uses_its_default_until_a_scope_is_explicitly_chosen() {
    for (label, horizontal) in [("Distribute Horizontally", true), ("Distribute Vertically", false)] {
        let (mut h, ids) = harness(&[0, 1]);
        let before = [pos(&h, ids[0]), pos(&h, ids[1])];
        pick(&mut h, label);
        let after = [pos(&h, ids[0]), pos(&h, ids[1])];
        assert!(if horizontal { after[0].0 < before[0].0 && after[1].0 > before[1].0 } else { after[0].1 < before[0].1 && after[1].1 > before[1].1 });
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(2);
        pick(&mut h, "Align Selected Objects");
        pick(&mut h, label);
        assert_eq!([pos(&h, ids[0]), pos(&h, ids[1])], before);
        pick(&mut h, "Align to Slide");
        pick(&mut h, label);
        assert_eq!([pos(&h, ids[0]), pos(&h, ids[1])], after);
    }
}

#[test]
fn an_explicit_scope_does_not_follow_matching_shape_ids_into_another_document() {
    for label in ["Distribute Horizontally", "Distribute Vertically"] {
        let (mut h, ids) = harness(&[0, 1]);
        let original = h.state().session.active().unwrap().uid;
        let original_index = h.state().session.active_index().unwrap();
        let before = [pos(&h, ids[0]), pos(&h, ids[1])];
        pick(&mut h, "Align Selected Objects");
        h.state_mut().run("file.new", json!({})).unwrap();
        h.state_mut().run("slide.new", json!({"layout": "blank"})).unwrap();
        let other: Vec<u32> = [[100, 100], [300, 200], [500, 250]]
            .into_iter()
            .map(|[x, y]| {
                h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [x, y, 80, 60]})).unwrap()["id"].as_u64().unwrap() as u32
            })
            .collect();
        h.state_mut().run("selection.select", json!({"ids": &other[..2]})).unwrap();
        assert_ne!(h.state().session.active().unwrap().uid, original);
        assert_eq!(h.state().session.active().unwrap().selection.shapes, ids[..2]);
        h.run_steps(3);
        pick(&mut h, label);
        assert_ne!([pos(&h, ids[0]), pos(&h, ids[1])], before, "the new document must use its default distribution scope");
        h.state_mut().session.set_active(original_index);
        h.run_steps(3);
        pick(&mut h, label);
        assert_eq!([pos(&h, ids[0]), pos(&h, ids[1])], before, "the original document retains its explicit selection scope");
    }
}

#[test]
fn the_choice_stays_until_the_selection_changes() {
    let (mut h, ids) = harness(&[0, 1]);
    let initial = marked(&mut h);
    assert!(!initial.0 && initial.1);
    let before = pos(&h, ids[0]);
    pick(&mut h, "Align to Slide");
    let chosen = marked(&mut h);
    assert_eq!(chosen, (initial.1, initial.0));
    pick(&mut h, "Align Left");
    pick(&mut h, "Align Top");
    assert_eq!(pos(&h, ids[0]), pos(&h, ids[1]));
    assert!(pos(&h, ids[0]).0 < before.0 && pos(&h, ids[0]).1 < before.1);
    assert_eq!(marked(&mut h), chosen);

    h.state_mut().run("selection.select", json!({"ids": [ids[1].0, ids[2].0]})).unwrap();
    h.run_steps(2);
    assert_eq!(marked(&mut h), initial);
    let selection_bottom = pos(&h, ids[2]).1;
    pick(&mut h, "Align Bottom");
    assert_eq!(pos(&h, ids[1]).1, selection_bottom);
}
