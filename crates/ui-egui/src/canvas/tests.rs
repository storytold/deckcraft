#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use craft::behavior::CursorIcon;
use deckcraft_engine::Session;
use deckcraft_geom::Point;
use egui::accesskit::Role;
use egui::{Event, Modifiers, MouseWheelUnit, Pos2, TouchPhase, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use super::tool::resize_cursor;
use crate::{Services, SlideApp};

/// #745: the resize cursor follows the handle's on-screen diagonal.
#[test]
fn resize_cursor_tracks_rotation() {
    let mut s = Session::with_new();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap() as u32;
    let sid = deckcraft_model::ShapeId(id);
    assert_eq!(resize_cursor(&s, sid, 0), CursorIcon::ResizeNwSe);
    assert_eq!(resize_cursor(&s, sid, 4), CursorIcon::ResizeNwSe);
    assert_eq!(resize_cursor(&s, sid, 2), CursorIcon::ResizeNeSw);
    assert_eq!(resize_cursor(&s, sid, 6), CursorIcon::ResizeNeSw);
    assert_eq!(resize_cursor(&s, sid, 1), CursorIcon::ResizeVertical);
    assert_eq!(resize_cursor(&s, sid, 3), CursorIcon::ResizeHorizontal);
    {
        let doc = s.doc_mut().unwrap();
        let pres = Arc::make_mut(&mut doc.doc);
        let slide = Arc::make_mut(&mut pres.slides[0]);
        if let Some(sh) = slide.shapes.iter_mut().find(|x| x.id == sid)
            && let Some(x) = sh.xfrm.as_mut()
        {
            x.rot = 45.0;
        }
    }
    assert_eq!(resize_cursor(&s, sid, 0), CursorIcon::ResizeVertical, "45°: NW handle drags vertically");
    assert_eq!(resize_cursor(&s, sid, 2), CursorIcon::ResizeHorizontal, "45°: NE handle drags horizontally");
    {
        let doc = s.doc_mut().unwrap();
        let pres = Arc::make_mut(&mut doc.doc);
        let slide = Arc::make_mut(&mut pres.slides[0]);
        if let Some(sh) = slide.shapes.iter_mut().find(|x| x.id == sid)
            && let Some(x) = sh.xfrm.as_mut()
        {
            x.rot = 90.0;
        }
    }
    assert_eq!(resize_cursor(&s, sid, 0), CursorIcon::ResizeNeSw, "90°: the diagonal is NE-SW");
    assert_eq!(resize_cursor(&s, sid, 2), CursorIcon::ResizeNwSe, "90°: NE diagonal is NW-SE");
    assert_eq!(resize_cursor(&s, sid, 1), CursorIcon::ResizeHorizontal, "90°: the top edge is horizontal");
}

/// #745: a wide shape's corner follows the diagonal rather than the line to its centre.
#[test]
fn a_wide_shape_keeps_its_corner_cursors_diagonal() {
    let mut s = Session::with_new();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 400.0, 80.0]})).unwrap()["id"].as_u64().unwrap() as u32;
    let sid = deckcraft_model::ShapeId(id);
    assert_eq!(resize_cursor(&s, sid, 0), CursorIcon::ResizeNwSe, "the NW corner drags NW-SE");
    assert_eq!(resize_cursor(&s, sid, 4), CursorIcon::ResizeNwSe, "the SE corner drags NW-SE");
    assert_eq!(resize_cursor(&s, sid, 2), CursorIcon::ResizeNeSw, "the NE corner drags NE-SW");
    assert_eq!(resize_cursor(&s, sid, 6), CursorIcon::ResizeNeSw, "the SW corner drags NE-SW");
    assert_eq!(resize_cursor(&s, sid, 1), CursorIcon::ResizeVertical, "the top edge drags vertically");
    assert_eq!(resize_cursor(&s, sid, 3), CursorIcon::ResizeHorizontal, "the right edge drags horizontally");
}

/// #745: a placeholder's handles follow the box inherited from its layout.
#[test]
fn a_placeholder_that_inherits_its_box_has_a_resize_cursor() {
    let s = Session::with_new();
    let st = s.doc().unwrap();
    let ph = st
        .current_slide()
        .unwrap()
        .shapes
        .iter()
        .find(|sh| sh.xfrm.is_none() && sh.ph.is_some())
        .expect("the new slide has a placeholder without a box of its own")
        .id;
    assert_eq!(resize_cursor(&s, ph, 0), CursorIcon::ResizeNwSe, "the NW corner drags NW-SE");
    assert_eq!(resize_cursor(&s, ph, 2), CursorIcon::ResizeNeSw, "the NE corner drags NE-SW");
    assert_eq!(resize_cursor(&s, ph, 1), CursorIcon::ResizeVertical, "the top edge drags vertically");
}

fn harness() -> Harness<'static, SlideApp> {
    let mut h =
        crate::test_harness::harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(vec2(1200.0, 800.0)), |_| {});
    h.run_steps(3);
    h
}

/// The slide point under screen position `p`.
fn slide_point(h: &Harness<'_, SlideApp>, p: Pos2) -> Pos2 {
    let (rect, scale) = (h.state().slide_rect().unwrap(), h.state().canvas_scale());
    pos2((p.x - rect.min.x) / scale, (p.y - rect.min.y) / scale)
}

/// A platform-command line wheel notch, then enough frames for egui to spread it out.
fn ctrl_wheel(h: &mut Harness<'_, SlideApp>, lines: f32) {
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, lines),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::COMMAND,
    });
    h.run_steps(30);
}

/// Within half a slide point, plus the half device pixel the slide moves to sit on the pixel grid (#184).
fn assert_near(a: Pos2, b: Pos2, what: &str) {
    assert!((a - b).length() < 1.25, "{what}: {a:?} moved to {b:?}");
}

/// #106: wheel and pinch zoom zoomed toward the slide's corner instead of the pointer.
#[test]
fn wheel_and_pinch_zoom_keep_the_point_under_the_pointer() {
    let mut h = harness();
    let fit = h.state().canvas_scale();
    let r = h.state().slide_rect().unwrap();
    let p = r.min + vec2(r.width() * 0.8, r.height() * 0.7);
    h.event(Event::PointerMoved(p));
    h.run_steps(1);
    let under = slide_point(&h, p);

    h.event(Event::Zoom(2.0));
    h.run_steps(2);
    let pinched = h.state().canvas_scale();
    assert!(pinched > fit * 1.5, "a pinch zooms in: {fit} -> {pinched}");
    assert_near(under, slide_point(&h, p), "pinch in");

    ctrl_wheel(&mut h, 1.0);
    assert!(h.state().canvas_scale() > pinched, "Ctrl/Cmd + wheel up zooms in");
    assert_near(under, slide_point(&h, p), "wheel in");

    ctrl_wheel(&mut h, -1.0);
    ctrl_wheel(&mut h, -1.0);
    assert!(h.state().canvas_scale() < pinched, "Ctrl/Cmd + wheel down zooms out");
    assert_near(under, slide_point(&h, p), "wheel out");

    h.event(Event::Zoom(0.8));
    h.run_steps(2);
    assert_near(under, slide_point(&h, p), "pinch out");

    // Zoomed out below the window size, the slide is centred again.
    h.event(Event::Zoom(0.25));
    h.run_steps(2);
    assert!(h.state().canvas_scale() < fit);
    let (canvas, slide) = (h.state().canvas_rect().unwrap(), h.state().slide_rect().unwrap());
    assert!((canvas.center() - slide.center()).length() < 1.0, "{canvas:?} {slide:?}");
}

/// Zoom In/Out (keys, buttons, slider) keeps the middle of the view where it is.
#[test]
fn zoom_commands_keep_the_middle_of_the_view() {
    let mut h = harness();
    let c = h.state().canvas_rect().unwrap().center();
    let mid = slide_point(&h, c);
    for _ in 0..4 {
        let before = h.state().canvas_scale();
        h.state_mut().run("view.zoomIn", json!({})).unwrap();
        h.run_steps(2);
        assert!(h.state().canvas_scale() > before, "zoom in zooms");
        assert_near(mid, slide_point(&h, c), "zoom in");
    }
    let before = h.state().canvas_scale();
    h.state_mut().run("view.zoomOut", json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state().canvas_scale() < before, "zoom out zooms");
    assert_near(mid, slide_point(&h, c), "zoom out");
}

/// #830: when the Format or Animation Painter is armed, the cursor shows the copy icon so the user can see the tool is
/// waiting for a click.
#[test]
fn format_painter_sets_the_cursor() {
    let mut h = harness();
    h.hover_at(pos2(600.0, 400.0));
    h.run_steps(2);
    assert_ne!(h.output().platform_output.cursor_icon, egui::CursorIcon::Copy, "no painter is armed yet");
    h.state_mut().session.painter = Some((Default::default(), false));
    h.run_steps(3);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Copy, "the format painter arms the Copy cursor");
}

/// #830: the Animation Painter arms the same cursor.
#[test]
fn animation_painter_sets_the_cursor() {
    let mut h = harness();
    h.hover_at(pos2(600.0, 400.0));
    h.run_steps(2);
    assert_ne!(h.output().platform_output.cursor_icon, egui::CursorIcon::Copy, "no painter is armed yet");
    h.state_mut().session.anim_painter = Some((vec![], false));
    h.run_steps(3);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Copy, "the animation painter arms the Copy cursor");
}

fn app_with_table() -> (Harness<'static, SlideApp>, deckcraft_model::ShapeId) {
    let mut s = Session::with_new();
    let data = json!([["Hello world", "b"], ["c", ""]]);
    let r = s.execute("insert.table", &json!({"rows": 2, "cols": 2, "rect": [100.0, 100.0, 400.0, 80.0], "data": data})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    s.execute("edit.deselect", &json!({})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(vec2(1200.0, 800.0)), |_| {});
    h.run_steps(2);
    (h, id)
}

/// Screen position of slide point (x, y).
fn screen(app: &SlideApp, x: f64, y: f64) -> Pos2 {
    app.canvas_view.to_screen(Point::new(x, y))
}

/// Press and release at `p`, 50 ms apart; two clicks at one point form a double click.
fn click(harness: &mut Harness<'static, SlideApp>, p: Pos2) {
    for pressed in [true, false] {
        let t = harness.ctx.input(|i| i.time) + 0.05;
        harness.input_mut().time = Some(t);
        harness.event(Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        harness.step();
    }
}

/// The first empty placeholder and the paragraph after Enter keep a list marker and indent.
#[test]
fn empty_bullet_preview_follows_click_type_enter_and_toggle() {
    let mut h = harness();
    h.state_mut().run("slide.new", json!({"layout": "titleAndContent"})).unwrap();
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    let sh =
        st.shapes().iter().find(|s| s.ph_type() == Some(deckcraft_model::PhType::Body) || s.ph_type() == Some(deckcraft_model::PhType::Obj)).unwrap();
    let id = sh.id;
    let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
    let p = screen(h.state(), x.x + 40.0, x.y + 20.0);
    click(&mut h, p);
    h.run_steps(3);
    let caret = |h: &Harness<'_, SlideApp>| {
        let st = h.state().session.active().unwrap();
        let ts = st.selection.text.as_ref().expect("click starts typing");
        assert_eq!(ts.shape, id);
        deckcraft_engine::cmd::text::caret_line(st, ts).unwrap().0
    };
    let first = caret(&h);
    let first_text = "First point";
    h.event(Event::Text(first_text.into()));
    h.run_steps(3);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let second = caret(&h);
    assert!((first.x - second.x).abs() < 0.01, "empty lines retain the bullet indent");
    assert!(second.y > first.y);
    let st = h.state().session.active().unwrap();
    let ts = st.selection.text.as_ref().unwrap();
    let layout = deckcraft_engine::cmd::text::layout_for(st, ts).unwrap();
    assert_eq!(layout.empty_bullets.len(), 1);
    assert_eq!(layout.empty_bullets[0].para, ts.caret.0);
    let renders = h.state().picture.canvas_renders;
    h.state_mut().run("text.exit", json!({})).unwrap();
    h.run_steps(3);
    assert!(h.state().picture.canvas_renders > renders, "leaving text editing refreshes the marker texture");
    h.state_mut().run("text.edit", json!({"id": id, "at": [1, 0]})).unwrap();
    h.run_steps(3);
    let second_text = "Second point";
    h.event(Event::Text(second_text.into()));
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    let ts = st.selection.text.as_ref().unwrap();
    assert_eq!(deckcraft_engine::cmd::text::body_of(st, ts).unwrap().text(), format!("{first_text}\n{second_text}"));
    assert!(deckcraft_engine::cmd::text::layout_for(st, ts).unwrap().empty_bullets.is_empty());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    h.state_mut().run("format.bullets", json!({})).unwrap();
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    assert!(deckcraft_engine::cmd::text::layout_for(st, st.selection.text.as_ref().unwrap()).unwrap().empty_bullets.is_empty());
}

/// Double-clicking a table cell edits it with the caret drawn in that cell, where clicked.
#[test]
fn double_click_in_a_table_cell_shows_the_caret_there() {
    let (mut harness, id) = app_with_table();
    let p = screen(harness.state(), 400.0, 160.0);
    harness.hover_at(p);
    harness.step();
    click(&mut harness, p);
    click(&mut harness, p);
    harness.run_steps(2);
    let st = harness.state().session.active().unwrap();
    let ts = st.selection.text.clone().expect("editing the cell");
    assert_eq!((ts.shape, ts.cell), (id, Some((1, 1))));
    assert!(!ts.is_range(), "no range in the empty cell");
    let (top, bottom) = deckcraft_engine::cmd::text::caret_line(st, &ts).expect("the cell's text has a caret");
    for q in [top, bottom] {
        assert!(q.x > 300.0 && q.x < 500.0 && q.y >= 140.0 && q.y <= 180.0, "caret {q:?} outside cell (1, 1)");
    }
    let p = screen(harness.state(), 110.0, 120.0);
    click(&mut harness, p);
    harness.run_steps(1);
    let st = harness.state().session.active().unwrap();
    let ts = st.selection.text.clone().unwrap();
    assert_eq!((ts.cell, ts.caret), (Some((0, 0)), (0, 0)));
    let (top, _) = deckcraft_engine::cmd::text::caret_line(st, &ts).unwrap();
    assert!(top.x > 100.0 && top.x < 120.0 && top.y >= 100.0 && top.y < 140.0, "caret {top:?} at the start of cell (0, 0)");
}

/// Table borders show a resize cursor and drag to resize columns.
#[test]
fn table_borders_resize_with_the_pointer() {
    let (mut harness, id) = app_with_table();
    let p = screen(harness.state(), 300.0, 120.0);
    harness.hover_at(p);
    harness.step();
    harness.step();
    assert_eq!(harness.output().platform_output.cursor_icon, egui::CursorIcon::ResizeColumn);
    let q = screen(harness.state(), 340.0, 120.0);
    harness.drag_at(p);
    harness.step();
    for k in 1..=4 {
        harness.hover_at(p + (q - p) * k as f32 / 4.0);
        harness.step();
    }
    harness.drop_at(q);
    harness.run_steps(2);
    let st = harness.state().session.active().unwrap();
    let deckcraft_model::ShapeKind::Table(t) = &st.shape(id).unwrap().kind else { panic!("not a table") };
    assert!((t.cols[0] - 240.0).abs() < 0.5 && (t.cols[1] - 160.0).abs() < 0.5, "{:?}", t.cols);
}

/// Escape over a held line press cancels the drag: no line is inserted, then or at the release, and no undo step.
#[test]
fn escape_during_a_line_drag_inserts_no_line() {
    let (mut harness, _) = app_with_table();
    let shapes = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().shapes().len();
    let undo = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().history.undo.len();
    let (before, undone) = (shapes(&harness), undo(&harness));
    harness.state_mut().session.set_tool(deckcraft_engine::ToolKind::Shape { preset: "line".into() });
    let (p, q) = (screen(harness.state(), 450.0, 250.0), screen(harness.state(), 600.0, 330.0));
    harness.hover_at(p);
    harness.step();
    harness.drag_at(p);
    harness.step();
    for k in 1..=4 {
        harness.hover_at(p + (q - p) * k as f32 / 4.0);
        harness.step();
    }
    assert!(harness.state().session.tool.preview.is_some(), "the line shows its preview while drawn");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    harness.drop_at(q);
    harness.run_steps(2);
    assert!(harness.state().session.tool.preview.is_none(), "the cancelled line leaves no preview");
    assert_eq!(shapes(&harness), before, "no line is inserted");
    assert_eq!(undo(&harness), undone, "and no undo step is added");
}

fn right_click(h: &mut Harness<'_, SlideApp>, pos: Pos2) {
    h.event(Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

/// A rectangle in point editing, its outline opened at the first vertex when `open_path`, with canvas menu
/// input confined to one pass.
fn edit_points_harness(open_path: bool) -> Harness<'static, SlideApp> {
    let mut h = harness();
    h.ctx.on_end_pass(
        "canvas menu second pass",
        Arc::new(|ui| {
            if ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("canvas menu input belongs to one pass");
            }
        }),
    );
    h.state_mut().run("slide.layout", json!({"layout": "blank"})).unwrap();
    h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [200, 150, 300, 200]})).unwrap();
    h.state_mut().run("shape.editPoints", json!({"on": true})).unwrap();
    if open_path {
        h.state_mut().run("shape.openPath", json!({"path": 0, "index": 0})).unwrap();
    }
    h.run_steps(3);
    h
}

/// The edited shape's `shape.points` answer and its first path's vertices.
fn path_points(h: &mut Harness<'_, SlideApp>) -> (Value, Vec<Point>) {
    let value = h.state_mut().session.execute("shape.points", &json!({})).unwrap();
    let vertices = value["paths"][0].as_array().unwrap().iter().map(|p| Point::new(p[0].as_f64().unwrap(), p[1].as_f64().unwrap())).collect();
    (value, vertices)
}

/// A point-editing menu command and the geometry it is asked for.
#[derive(Clone, Copy, Debug)]
enum Case {
    Curve,
    Add,
    OpenSegment,
    OpenVertex,
    DeleteSegment,
    DisabledDelete,
    CloseVertex,
    DeleteVertex,
}

impl Case {
    /// The slide point right-clicked on the rectangle with vertices `original`, and the menu row's label and role.
    fn target(self, original: &[Point]) -> (Point, &'static str, Role) {
        match self {
            Case::Curve => (Point::new(500.0, 250.0), "Curved Segment", Role::MenuItemRadio),
            Case::Add => (Point::new(275.0, 150.0), "Add Point", Role::MenuItem),
            Case::OpenSegment => (Point::new(500.0, 250.0), "Open Path", Role::MenuItem),
            Case::OpenVertex => (original[2], "Open Path", Role::MenuItem),
            Case::DeleteSegment | Case::DisabledDelete => (Point::new(500.0, 250.0), "Delete Segment", Role::MenuItem),
            Case::CloseVertex => (original[0], "Close Path", Role::MenuItem),
            Case::DeleteVertex => (original[1], "Delete Point", Role::MenuItem),
        }
    }
}

/// Segment menus use the pointer's parameter and the segment's start, and renumbering drops stale picks.
#[test]
fn edit_points_segment_menu_adds_points_and_deletes_segments() {
    for case in [
        Case::Curve,
        Case::Add,
        Case::OpenSegment,
        Case::OpenVertex,
        Case::DeleteSegment,
        Case::DisabledDelete,
        Case::CloseVertex,
        Case::DeleteVertex,
    ] {
        let mut h = edit_points_harness(matches!(case, Case::DisabledDelete | Case::CloseVertex));
        let (before, original) = path_points(&mut h);
        let (at, label, role) = case.target(&original);
        let p = screen(h.state(), at.x, at.y);
        let asked = slide_point(&h, p);
        right_click(&mut h, p);
        let picks = (h.state().session.tool.edit_segment, h.state().session.tool.edit_vertex);
        assert!(picks.0.is_some() || picks.1.is_some(), "{case:?}: the right click picks geometry");
        if matches!(case, Case::DisabledDelete) {
            assert!(h.get_by_role_and_label(role, label).accesskit_node().is_disabled(), "an open path cannot lose a segment");
            continue;
        }
        assert!(!h.get_by_role_and_label(role, label).accesskit_node().is_disabled(), "{case:?}: the command is available");
        h.get_by_role_and_label(role, label).click();
        h.run_steps(3);
        let (after, result) = path_points(&mut h);
        match case {
            Case::Curve => {
                let (path, index) = picks.0.unwrap();
                assert_ne!(after["segments"][path][index], before["segments"][path][index], "the picked segment becomes curved");
                assert_eq!(result, original, "changing segment type preserves vertices");
                assert_eq!((h.state().session.tool.edit_segment, h.state().session.tool.edit_vertex), picks, "segment type preserves indices");
            }
            Case::Add => {
                assert!(result.len() > original.len());
                let added = result.iter().find(|p| !original.contains(p)).expect("a new vertex");
                assert!(
                    added.distance(Point::new(f64::from(asked.x), f64::from(asked.y))) < 1.0,
                    "the new point follows the pointer, not the midpoint"
                );
            }
            Case::OpenSegment | Case::OpenVertex => {
                // Rectangle vertices run top-left, top-right, bottom-right, bottom-left.
                // Its right edge ends at 2 but opens at 1; a vertex opens at itself.
                let start = if matches!(case, Case::OpenSegment) { original[1] } else { at };
                assert_eq!(result.first(), Some(&start));
                assert_eq!(result.first(), result.last(), "opening duplicates the cut point as the two ends");
                assert!(result.len() > original.len());
                assert!(after["segments"][0][0].is_null(), "the first vertex ends no segment on an open path");
            }
            Case::DeleteSegment | Case::DisabledDelete => {
                assert_eq!(result.first(), Some(&original[2]), "the remaining outline starts at the removed edge's end");
                assert_eq!(result.last(), Some(&original[1]), "and ends at the removed edge's start");
                assert!(after["segments"][0][0].is_null());
            }
            Case::CloseVertex => {
                assert!(result.len() < original.len(), "closing merges coincident ends");
                assert!(!after["segments"][0][0].is_null(), "the closing edge ends at the first vertex");
            }
            Case::DeleteVertex => {
                assert!(result.len() < original.len());
                assert!(!result.contains(&at), "the picked vertex is removed");
            }
        }
        assert_command_settled(&h, case);
    }
}

/// After `case`'s command: a renumbering command cleared both picks, and the menu closed.
fn assert_command_settled(h: &Harness<'_, SlideApp>, case: Case) {
    if !matches!(case, Case::Curve) {
        assert!(
            h.state().session.tool.edit_segment.is_none() && h.state().session.tool.edit_vertex.is_none(),
            "{case:?}: renumbering clears both picks"
        );
    }
    assert!(h.state().canvas_menu.is_none(), "a picked command closes the menu across the second pass");
}

/// The menu follows live selection and text state, including a repeated word's actual character range.
#[test]
fn canvas_menu_rows_follow_the_selection() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        Text,
        Shape,
        Line,
        Picture,
        Several,
        Locked,
        Empty,
        Repeated,
    }
    for case in [Case::Text, Case::Shape, Case::Line, Case::Picture, Case::Several, Case::Locked, Case::Empty, Case::Repeated] {
        let mut h = harness();
        h.state_mut().run("slide.layout", json!({"layout": "blank"})).unwrap();
        let word = "is";
        let text = format!("Heading\n{word}\u{a0}{word} good");
        let id = if matches!(case, Case::Empty) {
            None
        } else {
            let inserted = if matches!(case, Case::Picture) {
                // This fixture's pixels are generated here and belong to this test.
                let png = deckcraft_render::Image { width: 1, height: 1, pixels: vec![80, 120, 160, 255] }.to_png();
                h.state_mut()
                    .run(
                        "insert.picture",
                        json!({"name": "menu.png", "data": deckcraft_engine::cmd::base64_encode(&png), "rect": [200, 150, 300, 200]}),
                    )
                    .unwrap()
            } else if matches!(case, Case::Line) {
                h.state_mut().run("shape.insert", json!({"preset": "line", "rect": [200, 250, 300, 0]})).unwrap()
            } else {
                h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [200, 150, 300, 200]})).unwrap()
            };
            Some(deckcraft_model::ShapeId(inserted["id"].as_u64().unwrap() as u32))
        };
        match case {
            Case::Text => {
                h.state_mut().run("text.set", json!({"id": id.unwrap(), "text": "Selected text"})).unwrap();
                h.state_mut().run("text.edit", json!({"id": id.unwrap()})).unwrap();
            }
            Case::Several => {
                let other = h.state_mut().run("shape.insert", json!({"preset": "ellipse", "rect": [550, 150, 100, 100]})).unwrap()["id"].clone();
                h.state_mut().run("edit.select", json!({"ids": [id.unwrap(), other]})).unwrap();
            }
            Case::Locked => {
                h.state_mut().run("shape.lock", json!({"locked": true})).unwrap();
            }
            Case::Repeated => {
                h.state_mut().run("text.set", json!({"id": id.unwrap(), "text": text})).unwrap();
            }
            _ => {}
        }
        h.run_steps(3);
        let p = if matches!(case, Case::Repeated) {
            let st = h.state().session.active().unwrap().clone();
            h.state_mut().squiggles.disabled = false;
            h.state_mut().squiggles.settle(&st);
            let para = &st.shape(id.unwrap()).unwrap().text.as_ref().unwrap().paragraphs[1];
            let repeated = deckcraft_engine::spell::repeated(para, "en-US").into_iter().next().unwrap();
            let (a, b) = deckcraft_engine::cmd::text::range_underlines(&st, id.unwrap(), &[(1, repeated.start, repeated.end)])[0];
            screen(h.state(), (a.x + b.x) / 2.0, a.y - 2.0)
        } else {
            let at = if matches!(case, Case::Empty) { Point::new(700.0, 420.0) } else { Point::new(350.0, 250.0) };
            screen(h.state(), at.x, at.y)
        };
        right_click(&mut h, p);
        let shape_menu = !matches!(case, Case::Text | Case::Empty);
        for (role, label, present) in [
            (Role::MenuItem, "Edit Text", shape_menu),
            (Role::MenuItem, "Edit Points", shape_menu && !matches!(case, Case::Line | Case::Several)),
            (Role::MenuItem, "Change Picture…", matches!(case, Case::Picture)),
            (Role::MenuItem, "Lock", shape_menu && !matches!(case, Case::Locked)),
            (Role::MenuItem, "Unlock", matches!(case, Case::Locked)),
            (Role::MenuItemCheckBox, "Bullets", matches!(case, Case::Text)),
            (Role::MenuItem, "Layout", matches!(case, Case::Empty)),
            (Role::MenuItem, "Delete Repeated Word", matches!(case, Case::Repeated)),
        ] {
            assert_eq!(h.query_by_role_and_label(role, label).is_some(), present, "{case:?}: {label}");
        }
        if matches!(case, Case::Repeated) {
            let picked = h.state().squiggles.menu_word.as_ref().unwrap();
            let from = picked.delete_from.unwrap();
            let start = picked.start;
            let end = start + picked.word.chars().count();
            let before = h.state().session.active().unwrap().shape(id.unwrap()).unwrap().text.as_ref().unwrap().clone();
            let paragraph = before.paragraphs[1].text();
            assert_eq!(picked.word, paragraph.chars().skip(start).take(end - start).collect::<String>());
            let expected: String = paragraph.chars().take(from).chain(paragraph.chars().skip(end)).collect();
            h.get_by_role_and_label(Role::MenuItem, "Delete Repeated Word").click();
            h.run_steps(3);
            let after = h.state().session.active().unwrap().shape(id.unwrap()).unwrap().text.as_ref().unwrap();
            assert_ne!(after.paragraphs[1].text(), paragraph, "the repeated word and its gap are removed");
            assert_eq!(after.paragraphs[1].text(), expected, "spellingChange uses the original nonbreaking gap");
            assert_eq!(after.paragraphs[0].text(), before.paragraphs[0].text(), "the command addresses the picked paragraph");
            assert!(h.state().squiggles.menu_word.is_none());
        }
    }
}

/// Delete Repeated Word removes only the word the menu opened on: when the paragraph changes under
/// the open menu, the same offsets would cut whatever text now sits there.
#[test]
fn delete_repeated_word_leaves_text_that_changed_under_the_menu() {
    let mut h = harness();
    h.state_mut().run("slide.layout", json!({"layout": "blank"})).unwrap();
    let id = h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [200, 150, 300, 200]})).unwrap()["id"].clone();
    let id = deckcraft_model::ShapeId(id.as_u64().unwrap() as u32);
    h.state_mut().run("text.set", json!({"id": id, "text": "go go now"})).unwrap();
    h.run_steps(3);
    let st = h.state().session.active().unwrap().clone();
    h.state_mut().squiggles.disabled = false;
    h.state_mut().squiggles.settle(&st);
    let para = &st.shape(id).unwrap().text.as_ref().unwrap().paragraphs[0];
    let repeated = deckcraft_engine::spell::repeated(para, "en-US").into_iter().next().unwrap();
    let (a, b) = deckcraft_engine::cmd::text::range_underlines(&st, id, &[(0, repeated.start, repeated.end)])[0];
    let word = screen(h.state(), (a.x + b.x) / 2.0, a.y - 2.0);
    right_click(&mut h, word);
    assert!(h.query_by_role_and_label(Role::MenuItem, "Delete Repeated Word").is_some());
    h.state_mut().run("text.set", json!({"id": id, "text": "go up now"})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(Role::MenuItem, "Delete Repeated Word").click();
    h.run_steps(3);
    let after = h.state().session.active().unwrap().shape(id).unwrap().text.as_ref().unwrap().paragraphs[0].text();
    assert_eq!(after, "go up now", "the changed text is not the repeated word");
}

/// The panes of a deck with no slides each show their egui panel once per pass: egui drew "First/Second use of Panel ID"
/// over the canvas and the notes pane.
#[test]
fn a_deck_with_no_slides_shows_each_pane_once() {
    let mut h = harness();
    h.ctx.options_mut(|options| options.warn_on_id_clash = true);
    h.state_mut().ui.notes = true;
    h.state_mut().run("slide.delete", json!({})).unwrap();
    assert!(h.state().session.active().unwrap().doc.slides.is_empty());
    h.run_steps(4);
    let clashes: Vec<String> = h
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text.contains(" use of ") => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(clashes.is_empty(), "egui reported id clashes: {clashes:?}");
}

/// #1964: Ctrl/Cmd + wheel over the ruler body is a zoom gesture: it must not also turn the ruler.
#[test]
fn a_zoom_gesture_over_the_ruler_does_not_turn_it() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &serde_json::json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    let r = h.state().slide_rect().unwrap();
    let k = h.state().canvas_scale();
    let on_body = r.min + vec2((before.x as f32 - 100.0) * k, before.y as f32 * k);
    h.event(Event::PointerMoved(on_body));
    h.run_steps(1);
    let zoom = h.state().canvas_scale();
    ctrl_wheel(&mut h, 1.0);
    assert!(h.state().canvas_scale() > zoom * 1.01, "the wheel zoomed the canvas");
    assert_eq!(h.state().session.view.ruler.angle, before.angle, "the ruler did not turn as well");
}

/// #1964: a popup over the ruler body takes the hover, so the wheel belongs to the popup and the
/// ruler keeps its angle.
#[test]
fn an_open_menu_over_the_ruler_keeps_the_wheel_away_from_it() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &serde_json::json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    let r = h.state().slide_rect().unwrap();
    let k = h.state().canvas_scale();
    let on_body = r.min + vec2((before.x as f32 - 100.0) * k, before.y as f32 * k);
    h.hover_at(on_body);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: on_body, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(2);
    assert!(h.query_all_by_label("Cut").count() >= 2, "the context menu opened over the ruler body");
    let wheel = Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    };
    h.event(wheel);
    h.run_steps(3);
    assert_eq!(h.state().session.view.ruler.angle, before.angle, "the ruler kept its angle under the menu");
    // Closing the menu gives the wheel back to the ruler.
    h.event(Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    assert!((h.state().session.view.ruler.angle - before.angle).abs() > 1e-6, "the wheel turns it again");
}

/// #1964: the canvas hands Shift+F6 to the engine, so the arrows move the ruler.
#[test]
fn shift_f6_lets_the_arrows_move_the_ruler() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    h.event(Event::Key { key: egui::Key::F6, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT });
    h.run_steps(2);
    assert!(h.state().session.view.ruler.manipulate, "the canvas handed Shift+F6 to the engine");
    h.event(Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.x - before.x - 6.0).abs() < 1e-6, "the arrow moved the ruler: {before:?} -> {after:?}");
}

/// #1964: with the ruler in manipulation mode Alt+Ctrl/Cmd+Left and Right turn it by a degree.
#[test]
fn alt_ctrl_right_turns_the_ruler_by_a_degree() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    h.event(Event::Key { key: egui::Key::F6, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT });
    h.run_steps(2);
    assert!(h.state().session.view.ruler.manipulate, "manipulation mode is on");
    h.event(Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT | Modifiers::CTRL });
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.angle - 1.0).abs() < 1e-6, "the fine turn reached the engine: {after:?}");
}

/// #1964: with the ruler in manipulation mode Alt+Left and Right turn it by 15 degrees.
#[test]
fn alt_right_turns_the_ruler_fifteen_degrees() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    h.event(Event::Key { key: egui::Key::F6, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT });
    h.run_steps(2);
    assert!(h.state().session.view.ruler.manipulate, "manipulation mode is on");
    h.event(Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT });
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.angle - 15.0).abs() < 1e-6, "the Alt arrow turned the ruler: {after:?}");
}

/// #1964: Escape leaves ruler manipulation even with no shapes selected.
#[test]
fn escape_leaves_ruler_manipulation_without_a_selection() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    h.event(Event::Key { key: egui::Key::F6, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT });
    h.run_steps(2);
    assert!(h.state().session.view.ruler.manipulate, "manipulation mode is on");
    assert!(h.state().session.active().unwrap().selection.shapes.is_empty(), "nothing is selected");
    h.event(Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!(!h.state().session.view.ruler.manipulate, "Escape left manipulation: {:?}", h.state().session.view.ruler);
}

/// #1964: a dial click whose press and release arrive in one frame still opens the angle editor.
#[test]
fn a_dial_click_completed_in_one_frame_opens_the_angle_editor() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    let dial = screen(h.state(), 300.0, 200.0);
    h.hover_at(dial);
    h.run_steps(1);
    // Both button events in the same frame: egui reports the click, not a held pointer.
    h.input_mut().events.push(Event::PointerButton { pos: dial, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.input_mut().events.push(Event::PointerButton { pos: dial, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.step();
    h.run_steps(2);
    // The field is open: the typed angle replaces it.
    h.event(Event::Text("30".into()));
    h.run_steps(1);
    h.event(Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 30.0).abs() < 1e-6, "the typed angle: {:?}", h.state().session.view.ruler);
}

/// #1964: a pointer that wobbles on the dial is a click, so the angle is typed rather than turned.
#[test]
fn a_wobbling_click_on_the_dial_types_the_angle() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    let dial = screen(h.state(), 300.0, 200.0);
    h.hover_at(dial);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: dial, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    // A wobble of a pixel is not a turn.
    h.event(Event::PointerMoved(dial + vec2(1.0, 0.0)));
    h.run_steps(1);
    h.event(Event::PointerButton { pos: dial + vec2(1.0, 0.0), button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 45.0).abs() < 1e-6, "the dial did not turn: {:?}", h.state().session.view.ruler);
    // The field is open: the typed angle replaces it.
    h.event(Event::Text("30".into()));
    h.run_steps(1);
    h.event(Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 30.0).abs() < 1e-6, "the typed angle: {:?}", h.state().session.view.ruler);
}

/// #1964: a drag that starts on the degree dial turns the ruler, whether or not the canvas's
/// own press winner saw the press on that raw egui widget.
#[test]
fn dragging_the_dial_turns_the_ruler() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    let press = screen(h.state(), 310.0, 200.0);
    let moved = screen(h.state(), 300.0, 210.0);
    h.hover_at(press);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: press, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerMoved(moved));
    h.run_steps(3);
    h.event(Event::PointerButton { pos: moved, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    // The press and drag are f32 screen points, so the bearing has a small rounding error.
    assert!((after.angle - 135.0).abs() < 1e-3, "a quarter turn around the dial: {after:?}");
}

/// #1964: the dial widget is a square around the round grip; its corners lie on the body, so a
/// press there starts a body drag instead of being lost to the widget.
#[test]
fn a_body_drag_starts_from_the_dial_square_corner() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    // 14,14 from the centre is inside the dial's square (+-15) but outside its circle (radius 15),
    // and still on the body (half width 26).
    let corner = screen(h.state(), 314.0, 214.0);
    let moved = screen(h.state(), 334.0, 214.0);
    h.hover_at(corner);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: corner, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerMoved(moved));
    h.run_steps(2);
    h.event(Event::PointerButton { pos: moved, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.x - 320.0).abs() < 1e-3, "the body moved by the pointer's step: {after:?}");
    assert!((after.y - 200.0).abs() < 1e-3 && after.angle.abs() < 1e-6, "a body drag does not turn it: {after:?}");
}

/// #1964: a control-channel write during a body drag is kept, not overwritten by the held grab.
#[test]
fn an_external_ruler_write_during_a_body_drag_is_kept() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let body = screen(h.state(), 400.0, 200.0);
    let moved = screen(h.state(), 420.0, 200.0);
    h.hover_at(body);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    // A client places the ruler while the button is still down.
    h.state_mut().session.execute("draw.ruler", &json!({"x": 700.0})).unwrap();
    h.run_steps(1);
    assert!((h.state().session.view.ruler.x - 700.0).abs() < 1e-6, "the held grab kept the client's placement: {:?}", h.state().session.view.ruler);
    // The drag continues from the client's placement, by the pointer's step.
    h.event(Event::PointerMoved(moved));
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.x - 720.0).abs() < 1e-3, "the next step applies to the client's placement: {after:?}");
}

/// #1964: a control-channel angle during a dial drag is kept, not overwritten by the held grab.
#[test]
fn an_external_ruler_write_during_a_dial_drag_is_kept() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    let press = screen(h.state(), 310.0, 200.0);
    let quarter = screen(h.state(), 300.0, 210.0);
    h.hover_at(press);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: press, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerMoved(quarter));
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 135.0).abs() < 1e-3, "the dial turned: {:?}", h.state().session.view.ruler);
    // A client turns the ruler while the button is still down.
    h.state_mut().session.execute("draw.ruler", &json!({"angle": 90.0})).unwrap();
    h.run_steps(1);
    assert!((h.state().session.view.ruler.angle - 90.0).abs() < 1e-6, "the held grab kept the client's angle: {:?}", h.state().session.view.ruler);
    // A further pointer step turns from the client's angle.
    h.event(Event::PointerMoved(screen(h.state(), 290.0, 200.0)));
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.angle - 180.0).abs() < 1e-3, "the next step applies to the client's angle: {after:?}");
    // A concurrent placement while the pointer is stationary does not turn it either: both
    // bearings are measured about the ruler's current centre.
    h.state_mut().session.execute("draw.ruler", &json!({"x": 290.0})).unwrap();
    h.run_steps(1);
    assert!(
        (h.state().session.view.ruler.angle - after.angle).abs() < 1e-6,
        "a placement did not turn the held dial: {:?} -> {:?}",
        after,
        h.state().session.view.ruler
    );
}

/// #1964: a grab held when an animation preview starts is dropped with the overlay, so the
/// release during the preview cannot leave a stale grab for the next press.
#[test]
fn a_grab_is_dropped_when_an_animation_preview_takes_over() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [50.0, 50.0, 100.0, 50.0]})).unwrap();
    h.state_mut().session.execute("animation.set", &json!({"effect": "fade", "duration": 4000})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    let body = screen(h.state(), 400.0, 200.0);
    h.hover_at(body);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    // The preview starts while the button is held and takes the overlay away.
    h.state_mut().run("animation.preview", json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state().anim_preview.is_some(), "the preview is running");
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.state_mut().run("animation.preview", json!({"on": false})).unwrap();
    h.run_steps(1);
    // A press away from the ruler must start fresh: the stale grab cannot move the ruler.
    let off = screen(h.state(), 100.0, 400.0);
    h.hover_at(off);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: off, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerMoved(off + vec2(20.0, 20.0)));
    h.run_steps(2);
    h.event(Event::PointerButton { pos: off + vec2(20.0, 20.0), button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(h.state().session.view.ruler.x, before.x, "the stale grab did not move the ruler: {:?}", h.state().session.view.ruler);
}

#[test]
fn the_dial_opens_the_angle_editor_from_the_keyboard() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    // The dial takes the keyboard focus, as any other control does.
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique(super::stencil::DIAL_ID)));
    h.run_steps(2);
    h.event(Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.event(Event::Text("30".into()));
    h.run_steps(1);
    h.event(Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 30.0).abs() < 1e-6, "the keyboard typed the angle: {:?}", h.state().session.view.ruler);
}

/// #1964: the ruler's token-derived colours keep their contrast in both themes: the body stands
/// apart from the white slide, the scale and edge marks read on the body, the readout is text,
/// and the dial's accent marks are controls.
#[test]
fn the_ruler_colours_keep_their_contrast_in_both_themes() {
    for (name, tokens) in [("light", crate::theme::Tokens::light()), ("dark", crate::theme::Tokens::dark())] {
        let c = super::stencil::RulerColours::from_tokens(&tokens);
        // The translucent body sits over whatever slide content is under it: a white slide and a
        // black one are the two extremes the labels must read on.
        for (content, slide) in [("white", egui::Color32::WHITE), ("black", egui::Color32::BLACK)] {
            let body = over(c.body, slide);
            let body_vs_slide = contrast_ratio(body, slide);
            assert!(body_vs_slide >= 1.2, "the {name} theme's ruler body stands apart from {content} content: {body_vs_slide:.2}");
            let scale = contrast_ratio(c.label, body);
            assert!(scale >= 4.5, "the {name} theme's scale text on {content} content is {scale:.2}: {:?} on {body:?}", c.label);
            let edge = contrast_ratio(c.edge, body);
            assert!(edge >= 3.0, "the {name} theme's edge marks on {content} content is {edge:.2}: {:?} on {body:?}", c.edge);
        }
        let readout = contrast_ratio(c.dial_fg, c.dial_bg);
        assert!(readout >= 4.5, "the {name} theme's readout contrast is {readout:.2}: {:?} on {:?}", c.dial_fg, c.dial_bg);
        let marks = contrast_ratio(c.dial_tick, c.dial_bg);
        assert!(marks >= 3.0, "the {name} theme's dial mark contrast is {marks:.2}: {:?} on {:?}", c.dial_tick, c.dial_bg);
        assert!(over(c.shadow, egui::Color32::WHITE).r() < 255, "the {name} theme's shadow darkens the slide");
    }
}

/// `top` composited over the opaque colour `under`.
fn over(top: egui::Color32, under: egui::Color32) -> egui::Color32 {
    let [tr, tg, tb, ta] = top.to_srgba_unmultiplied();
    let [ur, ug, ub, _] = under.to_srgba_unmultiplied();
    let a = u32::from(ta);
    let mix = |t: u8, u: u8| ((u32::from(t) * a + u32::from(u) * (255 - a) + 127) / 255) as u8;
    egui::Color32::from_rgb(mix(tr, ur), mix(tg, ug), mix(tb, ub))
}

/// #1964: the degree dial and the exact-angle editor are labelled controls in the accessibility
/// tree, and the keyboard drives both: focus the dial, open the editor, cancel with Escape,
/// reopen with Space, type an angle and commit it with Return.
#[test]
fn the_dial_and_angle_editor_are_keyboard_and_accessibility_tree_controls() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    {
        let dial = h.get_by_role_and_label(Role::Button, "Ruler angle");
        let node = dial.accesskit_node();
        assert!(!node.is_disabled(), "the dial is an enabled control");
        assert_eq!(node.numeric_value(), Some(45.0), "the dial exposes the current angle");
    }
    // Focus the dial through the accessibility tree and open the editor with the keyboard.
    h.get_by_role_and_label(Role::Button, "Ruler angle").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    {
        let editor = h.get_by_role_and_label(Role::TextInput, "Ruler angle");
        let node = editor.accesskit_node();
        assert!(!node.data().is_read_only(), "the angle field is editable");
        assert_eq!(node.data().placeholder(), Some("0-360"), "the numeric range is its hint");
        assert!(editor.is_focused(), "the editor takes the keyboard focus");
    }
    // Escape closes the editor without changing the angle.
    h.get_by_role_and_label(Role::TextInput, "Ruler angle").type_text("30");
    h.run_steps(1);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 45.0).abs() < 1e-6, "Escape kept the angle: {:?}", h.state().session.view.ruler);
    assert!(h.query_by_role_and_label(Role::TextInput, "Ruler angle").is_none(), "the editor closed");
    // Space opens it again; Return commits the typed angle.
    h.get_by_role_and_label(Role::Button, "Ruler angle").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Ruler angle").type_text("30");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 30.0).abs() < 1e-6, "the keyboard typed the angle: {:?}", h.state().session.view.ruler);
}

/// The WCAG contrast ratio of two opaque colours.
fn contrast_ratio(a: egui::Color32, b: egui::Color32) -> f64 {
    let luminance = |c: egui::Color32| {
        let channel = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// #1964: the grab belongs to the primary button: another button's release does not end it.
#[test]
fn the_ruler_keeps_the_grab_until_the_primary_button_is_released() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    let body = screen(h.state(), before.x + 200.0, before.y);
    h.hover_at(body);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerMoved(body + vec2(20.0, 0.0)));
    h.run_steps(2);
    let dragged = h.state().session.view.ruler;
    assert!(dragged.x > before.x, "the ruler followed the pointer: {before:?} -> {dragged:?}");
    // Another button's release does not end the grab.
    h.event(Event::PointerButton { pos: body + vec2(20.0, 0.0), button: egui::PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerMoved(body + vec2(40.0, 0.0)));
    h.run_steps(2);
    let still = h.state().session.view.ruler;
    assert!(still.x > dragged.x, "the grab is still live: {dragged:?} -> {still:?}");
    // The primary release ends it.
    h.event(Event::PointerButton { pos: body + vec2(40.0, 0.0), button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let ended = h.state().session.view.ruler;
    h.event(Event::PointerMoved(body + vec2(60.0, 0.0)));
    h.run_steps(2);
    assert_eq!(h.state().session.view.ruler.x, ended.x, "the grab ended with the primary button: {ended:?}");
}

/// #1964: with the pen the ruler is a guide, so the stroke starts on the slide; a grab that is
/// still open is dropped, and it does not come back when the pointer tool returns.
#[test]
fn the_pen_draws_over_the_ruler_body_and_drops_an_open_grab() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    let body = screen(h.state(), before.x + 200.0, before.y);
    // A grab on the body with the pointer tool.
    h.hover_at(body);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    // The pen takes over before the button is released: the open grab is dropped.
    h.state_mut().session.set_tool(deckcraft_engine::ToolKind::Ink { mode: "pen".into(), color: deckcraft_color::Rgba::rgb(10, 10, 10), width: 3.0 });
    h.run_steps(2);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    // The pointer tool returns: the dropped grab must not come back and move the ruler.
    h.state_mut().session.set_tool(deckcraft_engine::ToolKind::Select);
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(h.state().session.view.ruler.x, after.x, "the stale grab did not move the ruler: {after:?}");
}

/// #1964: a wheel notch during a ruler body drag belongs to the grab: it neither turns the ruler
/// nor scrolls the canvas out from under the drag.
#[test]
fn a_wheel_during_a_ruler_drag_does_not_turn_it() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    let slide = h.state().slide_rect().unwrap();
    let body = screen(h.state(), before.x + 100.0, before.y);
    h.hover_at(body);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: body, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    let moved = body + vec2(20.0, 0.0);
    h.event(Event::PointerMoved(moved));
    h.run_steps(2);
    let dragged = h.state().session.view.ruler;
    assert!(dragged.x > before.x, "the grab moved the ruler: {before:?} -> {dragged:?}");
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    let after = h.state().session.view.ruler;
    assert_eq!(after.angle, dragged.angle, "the wheel did not turn a ruler being dragged: {dragged:?} -> {after:?}");
    assert!((after.x - dragged.x).abs() < 1e-6, "the wheel did not displace the grab's centre: {dragged:?} -> {after:?}");
    assert_eq!(h.state().slide_rect(), Some(slide), "the claimed wheel did not pan the slide");
}

/// #1964: a wheel notch over the ruler turns the ruler without also paging the slides behind it,
/// even when the whole slide fits and the notch is the one that would turn the page.
#[test]
fn a_wheel_notch_on_the_ruler_turns_it_without_paging_the_slides() {
    let mut h = harness();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("slide.go", json!({"index": 0})).unwrap();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    let before = h.state().session.view.ruler;
    assert_eq!(h.state().session.active().unwrap().selection.slide, 0, "the deck starts on the first slide");
    h.hover_at(screen(h.state(), 400.0, 200.0));
    h.run_steps(1);
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    let after = h.state().session.view.ruler;
    assert!((after.angle - before.angle - 1.0).abs() < 1e-6, "the notch turned the ruler: {before:?} -> {after:?}");
    assert_eq!(h.state().session.active().unwrap().selection.slide, 0, "the ruler's notch did not page the slides");

    // A trackpad sends fractions of a notch: the first shares do not turn the ruler yet, and none
    // of them may page the slides either.
    for (i, points) in [20.0_f32, 20.0, 20.0].into_iter().enumerate() {
        h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -points),
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Trackpad,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(2);
        let now = h.state().session.view.ruler;
        let turned = match i {
            2 => 1.0,
            _ => 0.0,
        };
        assert!((now.angle - after.angle - turned).abs() < 1e-6, "share {i} turned the ruler by {turned}: {after:?} -> {now:?}");
        assert_eq!(h.state().session.active().unwrap().selection.slide, 0, "trackpad share {i} over the ruler did not page the slides");
    }
}

/// #1964: a move and a release in one input frame still turns the dial, and does not open the
/// angle editor as if the press had stayed put.
#[test]
fn a_dial_turn_released_in_the_frame_it_moves_turns_without_opening_the_editor() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    let press = screen(h.state(), 310.0, 200.0);
    let moved = screen(h.state(), 300.0, 210.0);
    h.hover_at(press);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: press, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    // The gesture's last move and the release share one input frame.
    h.input_mut().events.push(Event::PointerMoved(moved));
    h.input_mut().events.push(Event::PointerButton { pos: moved, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.step();
    h.run_steps(2);
    let after = h.state().session.view.ruler;
    assert!((after.angle - 135.0).abs() < 1e-3, "the release frame's move turned the dial: {after:?}");
    assert!(h.query_by_role_and_label(Role::TextInput, "Ruler angle").is_none(), "the turn did not open the angle editor");
    // A plain click on the dial still opens the editor.
    let centre = screen(h.state(), 300.0, 200.0);
    click(&mut h, centre);
    h.run_steps(2);
    assert!(h.query_by_role_and_label(Role::TextInput, "Ruler angle").is_some(), "the plain dial click opens the angle editor");
}

/// #1964: with Ink selected the dial is a hover-only control, so a press at its centre starts a
/// stroke on the slide instead of being withheld by a foreign click widget.
#[test]
fn ink_starts_a_stroke_at_the_dial() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.run_steps(2);
    h.state_mut().session.set_tool(deckcraft_engine::ToolKind::Ink { mode: "pen".into(), color: deckcraft_color::Rgba::rgb(10, 10, 10), width: 3.0 });
    h.run_steps(2);
    let dial = screen(h.state(), 300.0, 200.0);
    h.hover_at(dial);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: dial, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(h.state().session.tool.ink_preview.len(), 1, "the pen received the press: {:?}", h.state().session.tool.ink_preview);
    h.event(Event::PointerMoved(dial + vec2(12.0, 0.0)));
    h.run_steps(2);
    assert!(h.state().session.tool.ink_preview.len() >= 2, "the stroke grew from the dial press");
}

/// #1964: the angle field asks for the keyboard focus until it has it and then stops, so clicking
/// away commits the typed angle and closes the field.
#[test]
fn clicking_away_from_the_angle_field_commits_it() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    let dial = screen(h.state(), 300.0, 200.0);
    click(&mut h, dial);
    h.run_steps(2);
    h.event(Event::Text("30".into()));
    h.run_steps(1);
    // Clicking away from the field leaves it: the angle is committed and the field closes.
    let away = screen(h.state(), 100.0, 100.0);
    click(&mut h, away);
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 30.0).abs() < 1e-6, "the angle was committed: {:?}", h.state().session.view.ruler);
}

/// #1964: an accessibility activation of the dial opens the angle editor with no pointer input.
#[test]
fn an_accessibility_click_on_the_dial_opens_the_angle_editor() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Ruler angle").click_accesskit();
    h.run_steps(2);
    let editor = h.get_by_role_and_label(Role::TextInput, "Ruler angle");
    assert!(editor.is_focused(), "the accessibility click opened the angle editor");
}

/// #1964: an angle editor hidden by an animation preview asks for the keyboard focus again when
/// the overlay returns, so clicking away still commits and closes it.
#[test]
fn the_angle_editor_regains_focus_after_an_animation_preview() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 45.0})).unwrap();
    h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [50.0, 50.0, 100.0, 50.0]})).unwrap();
    h.state_mut().session.execute("animation.set", &json!({"effect": "fade", "duration": 4000})).unwrap();
    h.run_steps(2);
    let dial = screen(h.state(), 300.0, 200.0);
    click(&mut h, dial);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::TextInput, "Ruler angle").is_focused(), "the field takes the focus when it opens");
    // The preview takes the overlay away, so egui drops the field's focus.
    h.state_mut().run("animation.preview", json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state().anim_preview.is_some(), "the preview is running");
    h.state_mut().run("animation.preview", json!({"on": false})).unwrap();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::TextInput, "Ruler angle").is_focused(), "the returned field asked for focus again");
    h.event(Event::Text("30".into()));
    h.run_steps(1);
    let away = screen(h.state(), 600.0, 500.0);
    click(&mut h, away);
    h.run_steps(2);
    assert!((h.state().session.view.ruler.angle - 30.0).abs() < 1e-6, "the click away committed the typed angle: {:?}", h.state().session.view.ruler);
    assert!(h.query_by_role_and_label(Role::TextInput, "Ruler angle").is_none(), "the click away closed the field");
}

/// #1964: a freeform gesture stays pending between clicks, and the dial is hover-only while it
/// is, so a click on the dial adds the next vertex instead of being withheld from the tool.
#[test]
fn a_pending_freeform_adds_its_next_vertex_at_the_dial() {
    let mut h = harness();
    h.state_mut().session.execute("draw.ruler", &json!({"on": true, "x": 300.0, "y": 200.0, "angle": 0.0})).unwrap();
    h.state_mut().session.set_tool(deckcraft_engine::ToolKind::Shape { preset: "freeform".into() });
    h.run_steps(2);
    // Start the path away from the ruler: the release keeps it pending for the next click.
    let first = screen(h.state(), 100.0, 100.0);
    click(&mut h, first);
    h.run_steps(2);
    assert!(h.state().session.tool.drawing_freeform(), "the freeform is pending");
    assert_eq!(h.state().session.tool.path_preview.len(), 1, "the first click started the path");
    // The next click lands on the dial.
    let dial = screen(h.state(), 300.0, 200.0);
    click(&mut h, dial);
    h.run_steps(2);
    assert_eq!(h.state().session.tool.path_preview.len(), 2, "the dial click added the next vertex: {:?}", h.state().session.tool.path_preview);
    assert!(h.state().session.tool.drawing_freeform(), "the freeform is still open");
}
