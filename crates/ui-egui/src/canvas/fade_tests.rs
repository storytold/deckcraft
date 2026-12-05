//! @rcmola 2026-12-02 (#2455): Isolate behaviour through the app: the `view.isolate` command, the
//! canvas fade it produces and its redraws, Esc, the Selection Pane toggle, and that the document
//! never changes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui_kittest::Harness;
use serde_json::{Value, json};

use super::canvas_fade;
use crate::{Services, SlideApp};

// @rcmola 2026-12-02 (#2455): a slide crowded enough to tell selected from unselected.
/// A session with three rectangles on the first slide, the second one selected.
fn three_shapes() -> (Session, [ShapeId; 3]) {
    let mut s = Session::with_new();
    let mut ids = [ShapeId(0); 3];
    for (k, x) in [40.0, 200.0, 360.0].into_iter().enumerate() {
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100.0, 120.0, 80.0]})).unwrap();
        ids[k] = ShapeId(r["id"].as_u64().unwrap() as u32);
    }
    s.execute("selection.select", &json!({"id": ids[1].0})).unwrap();
    (s, ids)
}

// @rcmola 2026-12-02 (#2455): the app in its production window, for keys and the pane.
fn harness_with_three_shapes() -> (Harness<'static, SlideApp>, [ShapeId; 3]) {
    let (s, ids) = three_shapes();
    let mut h = crate::test_harness::harness(s, Services::default());
    h.run_steps(3);
    (h, ids)
}

// @rcmola 2026-12-02 (#2455): what must not change while Isolate is used: revision, dirty, undo.
fn doc_fingerprint(app: &SlideApp) -> (u64, bool, usize) {
    let d = app.session.active().unwrap();
    (d.revision, d.is_dirty(), d.history.undo.len())
}

// @rcmola 2026-12-02 (#2455): on fades the unselected objects only; off restores them; the
// document, its dirty flag and the undo history never change.
#[test]
fn isolate_fades_unselected_objects_and_leaves_the_document_alone() {
    let (mut h, [a, b, c]) = harness_with_three_shapes();
    let app = h.state_mut();
    let before = doc_fingerprint(app);
    assert!(canvas_fade(app).is_empty(), "Isolate starts off");

    let r = app.run("view.isolate", json!({"on": true})).unwrap();
    assert_eq!(r["on"], Value::Bool(true));
    let f = canvas_fade(app);
    assert!(f.opacity_of(a) < 1.0 && f.opacity_of(c) < 1.0, "unselected objects fade");
    assert!(f.opacity_of(b) > f.opacity_of(a), "the selected object stays more opaque than the others");
    assert_eq!(doc_fingerprint(app), before, "Isolate is view only");

    app.run("view.isolate", json!({"on": false})).unwrap();
    assert!(canvas_fade(app).is_empty(), "off draws everything as before");
    assert_eq!(doc_fingerprint(app), before);
}

// @rcmola 2026-12-02 (#2455): while on, the fade follows a new selection.
#[test]
fn isolate_follows_the_selection() {
    let (mut h, [a, b, _]) = harness_with_three_shapes();
    let app = h.state_mut();
    app.run("view.isolate", json!({"on": true})).unwrap();
    let first = canvas_fade(app);
    app.session.execute("selection.select", &json!({"id": a.0})).unwrap();
    let second = canvas_fade(app);
    assert!(second.opacity_of(a) > first.opacity_of(a), "the newly selected object comes back");
    assert!(second.opacity_of(b) < first.opacity_of(b), "the one no longer selected fades");
}

// @rcmola 2026-12-02 (#2455): `query` reads the state without toggling it; a bare call toggles.
#[test]
fn view_isolate_query_reads_without_toggling() {
    let (mut h, _) = harness_with_three_shapes();
    let app = h.state_mut();
    assert_eq!(app.run("view.isolate", json!({"query": true})).unwrap()["on"], Value::Bool(false));
    assert_eq!(app.run("view.isolate", json!({})).unwrap()["on"], Value::Bool(true));
    assert_eq!(app.run("view.isolate", json!({"query": true})).unwrap()["on"], Value::Bool(true));
}

// @rcmola 2026-12-02 (#2455): how far a pixel is from white (the slide background).
fn ink(img: &deckcraft_render::Image, scale: f64, (x, y): (f64, f64)) -> u32 {
    let (px, py) = ((x * scale) as usize, (y * scale) as usize);
    let i = (py * img.width as usize + px) * 4;
    img.pixels[i..i + 3].iter().map(|v| 255 - u32::from(*v)).sum()
}

// @rcmola 2026-12-02 (#2455): the fade as the canvas passes it to the renderer: an unselected
// filled shape is drawn closer to the background, the selected one exactly as before.
#[test]
fn isolate_draws_unselected_shapes_lighter_and_the_selection_unchanged() {
    let (mut h, _) = harness_with_three_shapes();
    let app = h.state_mut();
    let doc = app.session.active().unwrap().doc.clone();
    let render = |fade: &super::fade::Fade| {
        let state_of = |id: ShapeId| deckcraft_render::ShapeState { opacity: fade.opacity_of(id), ..Default::default() };
        let opts = deckcraft_render::RenderOpts { scale: 0.5, edit: true, state: Some(&state_of), ..Default::default() };
        deckcraft_render::render_slide(&doc, 0, &opts)
    };
    let plain = render(&canvas_fade(app));
    app.run("view.isolate", json!({"on": true})).unwrap();
    let faded = render(&canvas_fade(app));
    // Centres of the three rectangles; the second is selected.
    let (a, b, c) = ((100.0, 140.0), (260.0, 140.0), (420.0, 140.0));
    for p in [a, c] {
        assert!(ink(&plain, 0.5, p) > 0, "the shape is drawn");
        assert!(ink(&faded, 0.5, p) < ink(&plain, 0.5, p), "an unselected shape is lighter under Isolate");
    }
    assert_eq!(ink(&faded, 0.5, b), ink(&plain, 0.5, b), "the selected shape is unchanged");
}

// @rcmola 2026-12-02 (#2455): the canvas picture is redrawn when Isolate or the isolated
// selection changes, and only then: off, a new selection reuses the cached picture.
#[test]
fn the_canvas_redraws_for_isolate_and_its_selection_only() {
    let (mut h, [a, _, c]) = harness_with_three_shapes();
    let renders = |h: &Harness<'_, SlideApp>| h.state().picture.canvas_renders;
    h.state_mut().run("selection.select", json!({"id": c.0})).unwrap();
    h.run_steps(2);
    let before = renders(&h);
    h.state_mut().run("selection.select", json!({"id": a.0})).unwrap();
    h.run_steps(2);
    assert_eq!(renders(&h), before, "without Isolate a selection change keeps the picture");
    h.state_mut().run("view.isolate", json!({"on": true})).unwrap();
    h.run_steps(2);
    let on = renders(&h);
    assert!(on > before, "turning Isolate on redraws");
    h.run_steps(2);
    assert_eq!(renders(&h), on, "and then settles");
    h.state_mut().run("selection.select", json!({"id": c.0})).unwrap();
    h.run_steps(2);
    assert!(renders(&h) > on, "a new selection under Isolate redraws");
}

// @rcmola 2026-12-02 (#2455): Esc on the canvas turns Isolate off, keeps the selection, and the
// change is put in the status bar.
#[test]
fn escape_turns_isolate_off_and_keeps_the_selection() {
    let (mut h, [_, b, _]) = harness_with_three_shapes();
    h.state_mut().run("view.isolate", json!({"on": true})).unwrap();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().ui.isolate, "Esc turns Isolate off");
    assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![b], "the first Esc leaves the selection alone");
    assert!(h.state_mut().fresh_status().is_some_and(|m| m.contains("Isolate off")), "the change is shown");
}

// @rcmola 2026-12-02 (#2455): Esc that finishes a freeform belongs to the engine; the Isolate
// guard must not swallow it, and Isolate stays on.
#[test]
fn escape_while_drawing_a_freeform_ends_the_drawing_and_keeps_isolate() {
    use deckcraft_engine::{PointerEvent, PointerKind, ToolKind};
    let (mut h, _) = harness_with_three_shapes();
    {
        let app = h.state_mut();
        app.run("view.isolate", json!({"on": true})).unwrap();
        app.session.set_tool(ToolKind::Shape { preset: "freeform".into() });
        for (x, y) in [(500.0, 300.0), (600.0, 300.0), (600.0, 400.0)] {
            for kind in [PointerKind::Down, PointerKind::Up] {
                app.session.pointer(PointerEvent { kind, x, y, tol: 3.0, ..Default::default() }).unwrap();
            }
        }
    }
    h.run_steps(2);
    assert!(h.state().session.tool.drawing_freeform(), "the freeform is being drawn");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().session.tool.drawing_freeform(), "Esc reaches the engine and ends the freeform");
    assert!(h.state().ui.isolate, "Isolate stays on");
}

// @rcmola 2026-12-02 (#2455): Esc that leaves Edit Points belongs to the engine; Isolate stays
// on until the next Esc.
#[test]
fn escape_in_edit_points_leaves_edit_points_and_keeps_isolate() {
    let (mut h, _) = harness_with_three_shapes();
    h.state_mut().run("view.isolate", json!({"on": true})).unwrap();
    h.state_mut().run("shape.editPoints", json!({"on": true})).unwrap();
    h.run_steps(2);
    assert!(h.state().session.tool.edit_points.is_some(), "Edit Points is on");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().session.tool.edit_points.is_none(), "Esc leaves Edit Points");
    assert!(h.state().ui.isolate, "Isolate stays on");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().ui.isolate, "the next Esc turns Isolate off");
}

// @rcmola 2026-12-02 (#2455): the Selection Pane's Isolate toggle is a named button that reports
// its pressed state, and the change reaches a live region.
#[test]
fn the_selection_pane_isolate_button_reports_its_state_and_announces_it() {
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::kittest::{NodeT, Queryable};
    let (mut h, _) = harness_with_three_shapes();
    h.state_mut().run("view.pane", json!({"pane": "selection"})).unwrap();
    h.run_steps(3);
    let state = |h: &Harness<'_, SlideApp>| h.get_by_role_and_label(Role::Button, "Isolate").accesskit_node().toggled();
    // @rcmola 2026-12-02 (#2455): the status bar is the live region and the message one of its
    // children, so look for the text in a node that is, or sits inside, a live region.
    fn announced(n: egui_kittest::kittest::AccessKitNode<'_>, text: &str, live: bool) -> bool {
        let live = live || n.live() != egui::accesskit::Live::Off;
        let hit = n.label().is_some_and(|l| l.contains(text)) || n.value().is_some_and(|v| v.contains(text));
        (hit && live) || n.children().any(|c| announced(c, text, live))
    }
    let live = |h: &Harness<'_, SlideApp>, text: &str| announced(h.root().accesskit_node(), text, false);
    assert_eq!(state(&h), Some(Toggled::False));
    // @rcmola 2026-12-02 (#2455): the toggle must not sit under another control (it once ran under
    // the order buttons), or its clicks go there.
    {
        let rect = |label: &str| h.get_by_role_and_label(Role::Button, label).accesskit_node().bounding_box().unwrap();
        let isolate = rect("Isolate");
        for other in ["Show All", "Hide All", "Bring Forward", "Send Backward"] {
            assert!(isolate.intersect(rect(other)).is_empty(), "Isolate overlaps {other}");
        }
    }
    h.get_by_role_and_label(Role::Button, "Isolate").click();
    h.run_steps(2);
    assert!(h.state().ui.isolate, "the button turns Isolate on");
    assert_eq!(state(&h), Some(Toggled::True), "and reports it pressed");
    assert!(live(&h, "Isolate on"), "a live region announces it");
    h.get_by_role_and_label(Role::Button, "Isolate").click();
    h.run_steps(2);
    assert_eq!(state(&h), Some(Toggled::False));
    assert!(live(&h, "Isolate off"), "a live region announces it");
}

// @rcmola 2026-12-02 (#2455): Esc that leaves text editing belongs to the text; Isolate stays on.
#[test]
fn escape_while_editing_text_leaves_the_text_and_keeps_isolate() {
    let (mut h, [_, b, _]) = harness_with_three_shapes();
    h.state_mut().run("view.isolate", json!({"on": true})).unwrap();
    h.state_mut().run("text.edit", json!({"id": b.0})).unwrap();
    h.run_steps(2);
    assert!(h.state().session.active().unwrap().selection.text.is_some(), "editing the text");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().session.active().unwrap().selection.text.is_none(), "Esc leaves the text");
    assert!(h.state().ui.isolate, "Isolate stays on");
}

// @rcmola 2026-12-02 (#2455): Esc in the slide show ends the show; Isolate does not take it.
#[test]
fn escape_in_the_slide_show_ends_the_show_and_keeps_isolate() {
    let (mut h, _) = harness_with_three_shapes();
    h.state_mut().run("view.isolate", json!({"on": true})).unwrap();
    h.state_mut().run("show.start", json!({"from": 0})).unwrap();
    h.run_steps(3);
    assert!(h.state().show.is_some(), "the show is running");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().show.is_none(), "Esc ends the show");
    assert!(h.state().ui.isolate, "Isolate stays on");
    // @rcmola 2026-12-03 (#2455): the show ended on the edited slide, so the selection and the
    // fade come back as they were (the operator found the slide coming back unselected).
    let app = h.state();
    assert!(!app.session.active().unwrap().selection.shapes.is_empty(), "the selection survives the show");
    assert!(!canvas_fade(app).is_empty(), "Isolate still fades after the show");
}

// @rcmola 2026-12-03 (#2455): a show that ends on another slide still takes the editor there.
#[test]
fn a_show_ending_on_another_slide_goes_there() {
    let (mut h, _) = harness_with_three_shapes();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("slide.go", json!({"index": 0})).unwrap();
    h.state_mut().run("show.start", json!({"from": 0})).unwrap();
    h.run_steps(3);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(3);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().show.is_none(), "Esc ends the show");
    assert!(h.state().session.active().unwrap().selection.slide > 0, "the editor follows the show to its last slide");
}

// @rcmola 2026-12-02 (#2455): Esc on the File page goes back; Isolate does not take it.
#[test]
fn escape_on_the_file_page_goes_back_and_keeps_isolate() {
    let (mut h, _) = harness_with_three_shapes();
    h.state_mut().run("view.isolate", json!({"on": true})).unwrap();
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    assert!(h.state().backstage_open(), "the File page is open");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!h.state().backstage_open(), "Esc goes back to the slides");
    assert!(h.state().ui.isolate, "Isolate stays on");
}
