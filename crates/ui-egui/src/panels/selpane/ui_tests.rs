//! App selection filtering, sibling order and command routing through the Selection pane.

use deckcraft_engine::Session;
use egui::{Modifiers, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// A blank slide with A, B, C (back to front) and the group G = [D, E] in front; the pane open.
fn harness() -> (Harness<'static, SlideApp>, Vec<u32>) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut ids = vec![];
    for (i, n) in ["A", "B", "C", "D", "E"].iter().enumerate() {
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [20.0 + 110.0 * i as f64, 50, 100, 80]})).unwrap();
        let id = r["id"].as_u64().unwrap() as u32;
        s.execute("shape.rename", &json!({"id": id, "name": n})).unwrap();
        ids.push(id);
    }
    let g = s.execute("arrange.group", &json!({"ids": [ids[3], ids[4]]})).unwrap()["id"].as_u64().unwrap() as u32;
    s.execute("shape.rename", &json!({"id": g, "name": "G"})).unwrap();
    s.execute("edit.select", &json!({"ids": []})).unwrap();
    ids.push(g);
    let mut h = crate::test_harness::harness(s, Services::default());
    h.state_mut().run("view.pane", json!({"pane": "selection"})).unwrap();
    h.run_steps(3);
    (h, ids)
}

fn names(h: &Harness<'_, SlideApp>) -> String {
    fn rec(v: &[deckcraft_model::Shape]) -> String {
        v.iter().map(|x| if x.is_group() { format!("{}[{}]", x.name, rec(x.children())) } else { x.name.clone() }).collect::<Vec<_>>().join(" ")
    }
    rec(h.state().session.active().unwrap().shapes())
}

fn selected(h: &Harness<'_, SlideApp>) -> Vec<String> {
    let st = h.state().session.active().unwrap();
    st.selection.shapes.iter().filter_map(|i| st.shape(*i)).map(|s| s.name.clone()).collect()
}

fn row(h: &Harness<'_, SlideApp>, name: &str) -> egui::Rect {
    fn label(shapes: &[egui::epaint::ClippedShape], name: &str, within: egui::Rect) -> Option<egui::Rect> {
        fn in_shape(shape: &egui::Shape, name: &str, within: egui::Rect) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == name && within.contains(text.pos) => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| in_shape(shape, name, within)),
                _ => None,
            }
        }
        shapes.iter().find_map(|shape| in_shape(&shape.shape, name, within))
    }
    let bounds = h.get_by_role_and_label(egui::accesskit::Role::TreeItem, name).rect();
    label(&h.output().shapes, name, bounds).expect("the tree row paints its label inside its bounds")
}

fn shape<'a>(h: &'a Harness<'_, SlideApp>, name: &str) -> &'a deckcraft_model::Shape {
    let st = h.state().session.active().unwrap();
    let mut found = None;
    deckcraft_model::walk(st.shapes(), &mut |s, _| {
        if found.is_none() && s.name == name {
            found = Some(s);
        }
    });
    found.unwrap()
}

#[test]
fn lists_front_most_first_with_groups_expanded() {
    let (h, _) = harness();
    let displayed: Vec<_> = ["G", "E", "D", "C", "B", "A"].iter().map(|name| row(&h, name)).collect();
    assert!(displayed.windows(2).all(|pair| pair[0].center().y < pair[1].center().y));
    assert!(row(&h, "D").left() > row(&h, "G").left());
    assert!(row(&h, "E").left() > row(&h, "G").left());
    assert!(h.query_by_label("Hide A").is_some() && h.query_by_label("Lock A").is_some());
}

/// Whether something is painted inside the node named `label`.
fn paints_inside(h: &Harness<'_, SlideApp>, label: &str) -> bool {
    fn any(shape: &egui::Shape, within: egui::Rect) -> bool {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| any(shape, within)),
            shape => {
                let bounds = shape.visual_bounding_rect();
                bounds.is_positive() && within.expand(0.5).contains_rect(bounds)
            }
        }
    }
    let cell = h.get_by_label(label).rect();
    h.output().shapes.iter().any(|shape| any(&shape.shape, cell))
}

#[test]
fn an_unlocked_row_and_a_hidden_group_show_their_toggles_without_the_pointer() {
    let (mut h, ids) = harness();
    h.state_mut().run("shape.visible", json!({"id": ids[5], "visible": false})).unwrap();
    h.run_steps(3);
    h.hover_at(Pos2::new(1.0, 1.0));
    h.run_steps(2);
    assert!(paints_inside(&h, "Lock A"), "an unlocked shape shows the padlock it is locked with");
    assert!(paints_inside(&h, "Show G"), "a hidden group shows its struck eye");
}

#[test]
fn click_ctrl_click_and_shift_click_select() {
    let (mut h, _) = harness();
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "A").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "G").click_modifiers(Modifiers::SHIFT);
    h.run_steps(2);
    let mut actual = selected(&h);
    let mut top: Vec<_> = ["A", "B", "C", "G"].iter().map(|name| shape(&h, name).name.clone()).collect();
    actual.sort();
    top.sort();
    assert_eq!(actual, top, "a top-level run passes over the group's children");

    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "D").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "E").click_modifiers(Modifiers::SHIFT);
    h.run_steps(2);
    let mut actual = selected(&h);
    let mut children: Vec<_> = shape(&h, "G").children().iter().map(|child| child.name.clone()).collect();
    actual.sort();
    children.sort();
    assert_eq!(actual, children, "a child run selects the children only");
}

/// Drag a row with the mouse: press, move in steps, release.
fn drag(h: &mut Harness<'_, SlideApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        h.hover_at(from + (to - from) * t);
        h.run_steps(1);
    }
    h.drop_at(to);
    h.run_steps(3);
}

#[test]
fn drag_and_drop_restacks_among_siblings() {
    let (mut h, ids) = harness();
    let original = names(&h);
    let mut before = Vec::new();
    before.push(names(&h));
    let (a, g) = (row(&h, "A"), row(&h, "G"));
    drag(&mut h, a.center(), Pos2::new(g.center().x, g.top() + 2.0));
    assert_eq!(h.state().session.active().unwrap().shapes().last().unwrap().id.0, ids[0]);
    assert_eq!(selected(&h), [shape(&h, "A").name.clone()], "an unselected dragged object becomes selected");

    before.push(names(&h));
    let (d, a) = (row(&h, "D"), row(&h, "A"));
    drag(&mut h, d.center(), Pos2::new(d.center().x, a.top() + 2.0));
    assert_eq!(shape(&h, "G").children().last().unwrap().id.0, ids[3]);
    assert!(h.state().session.active().unwrap().shapes().iter().all(|shape| shape.id.0 != ids[3]));

    before.push(names(&h));
    let children: Vec<_> = shape(&h, "G").children().iter().map(|shape| shape.id).collect();
    let (b, g) = (row(&h, "B"), row(&h, "G"));
    drag(&mut h, b.center(), g.center());
    let top: Vec<_> = h.state().session.active().unwrap().shapes().iter().map(|shape| shape.id.0).collect();
    assert!(top.iter().position(|id| *id == ids[1]).unwrap() > top.iter().position(|id| *id == ids[5]).unwrap());
    assert_eq!(shape(&h, "G").children().iter().map(|shape| shape.id).collect::<Vec<_>>(), children);

    for snapshot in before.into_iter().rev() {
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(2);
        assert_eq!(names(&h), snapshot, "each drop is one undo step");
    }
    assert_eq!(names(&h), original);
}

// @rcmola 2026-12-03 (#2453): dragging one of several selected rows moves the whole selection
// among its siblings, keeping their order, in one undo step; before the fix only the row under
// the pointer moved.
#[test]
fn dragging_a_multi_selection_moves_every_selected_sibling() {
    let (mut h, _) = harness();
    let original = names(&h);
    assert_eq!(original, "A B C G[D E]");
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "A").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "B").click_modifiers(Modifiers::COMMAND);
    h.run_steps(2);
    let (b, g) = (row(&h, "B"), row(&h, "G"));
    drag(&mut h, b.center(), Pos2::new(g.center().x, g.top() + 2.0));
    assert_eq!(names(&h), "C G[D E] A B", "A and B both move to the front, A still behind B");
    let mut sel = selected(&h);
    sel.sort();
    assert_eq!(sel, ["A", "B"], "the selection survives the drop");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(names(&h), original, "one undo step puts both back");
}

// @rcmola 2026-12-03 (#2453): the list's stacking key (Cmd+]) on a multi-selection reports every
// selected row, like a drag; the pane must send them all as one block, in one undo step.
#[test]
fn the_stacking_key_in_the_list_moves_every_selected_sibling() {
    let (mut h, _) = harness();
    let original = names(&h);
    assert_eq!(original, "A B C G[D E]");
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "A").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "B").click_modifiers(Modifiers::COMMAND);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, egui::Key::CloseBracket);
    h.run_steps(3);
    assert_eq!(names(&h), "C A B G[D E]", "A and B both step in front of C, A still behind B");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(names(&h), original, "one undo step puts both back");
}

// @rcmola 2026-12-03 (#2453): with a group and its own child selected, dragging the child still
// restacks it inside the group (the list refuses drops inside a dragged group, so this selection
// keeps the one-row drag). Only nested groups allow it: G[C H[D E]] with H and E selected.
#[test]
fn a_child_dragged_with_its_group_selected_still_moves_inside_it() {
    let (mut h, ids) = harness();
    // Groups form at the top level, so build G[C H[D E]] from the outside in.
    let group = |h: &mut Harness<'_, SlideApp>, members: [u32; 2], name: &str| {
        let id = h.state_mut().run("arrange.group", json!({"ids": members})).unwrap()["id"].as_u64().unwrap() as u32;
        h.state_mut().run("shape.rename", json!({"id": id, "name": name})).unwrap();
        id
    };
    h.state_mut().run("arrange.ungroup", json!({"ids": [ids[5]]})).unwrap();
    let inner = group(&mut h, [ids[3], ids[4]], "H");
    group(&mut h, [ids[2], inner], "G");
    h.run_steps(3);
    assert_eq!(names(&h), "A B G[C H[D E]]");
    h.state_mut().run("selection.select", json!({"ids": [inner, ids[4]]})).unwrap();
    h.run_steps(3);
    let mut sel = selected(&h);
    sel.sort();
    assert_eq!(sel, ["E", "H"], "the group and its child are both selected");
    let (e, d) = (row(&h, "E"), row(&h, "D"));
    drag(&mut h, e.center(), Pos2::new(d.center().x, d.bottom() + 2.0));
    assert_eq!(names(&h), "A B G[C H[E D]]", "E goes behind D inside H");
}

#[test]
fn arrow_keys_move_through_the_list_and_collapse_hides_children() {
    let (mut h, _) = harness();
    let before = shape(&h, "C").xfrm.map(|x| x.x);
    h.get_by_role_and_label(egui::accesskit::Role::TreeItem, "G").click();
    h.run_steps(2);
    for _ in 0..3 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
    }
    assert_eq!(selected(&h), [shape(&h, "C").name.clone()]);
    assert_eq!(shape(&h, "C").xfrm.map(|x| x.x), before, "list arrows do not nudge the selected shape");
}
