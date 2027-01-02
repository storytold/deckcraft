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

fn zoom_for_pan(h: &mut Harness<'_, SlideApp>) -> Pos2 {
    let center = h.state().canvas_rect().unwrap().center();
    h.event(Event::PointerMoved(center));
    h.run_steps(1);
    h.event(Event::Zoom(3.0));
    h.run_steps(3);
    center
}

fn middle_button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed, modifiers: Modifiers::NONE }
}

#[test]
fn middle_drag_pans_the_zoomed_slide_without_editing() {
    let mut h = harness();
    let id = h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [200, 150, 300, 200]})).unwrap()["id"].clone();
    h.state_mut().run("edit.select", json!({"ids": [id]})).unwrap();
    h.run_steps(3);
    let start = zoom_for_pan(&mut h);
    let before = h.state().slide_rect().unwrap().min;
    let selection = h.state().session.doc().unwrap().selection.shapes.clone();
    assert!(!selection.is_empty(), "a shape is selected before the pan");
    let undo_steps = h.state().session.doc().unwrap().history.undo.len();
    h.event(middle_button(start, true));
    h.run_steps(1);
    let first = start - vec2(80.0, 60.0);
    h.event(Event::PointerMoved(first));
    h.run_steps(2);
    assert_near(h.state().slide_rect().unwrap().min, before + (first - start), "middle pan");

    h.event(Event::PointerGone);
    h.run_steps(1);
    h.event(Event::PointerMoved(first));
    h.run_steps(1);
    let end = first + vec2(30.0, 20.0);
    h.event(Event::PointerMoved(end));
    h.run_steps(2);
    assert_near(h.state().slide_rect().unwrap().min, before + (end - start), "resumed middle pan");
    h.event(middle_button(end, false));
    h.run_steps(1);
    h.event(Event::PointerMoved(start));
    h.run_steps(2);
    assert_near(h.state().slide_rect().unwrap().min, before + (end - start), "hover after release");
    assert_eq!(h.state().session.doc().unwrap().selection.shapes, selection);
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo_steps);
}

#[test]
fn a_new_middle_press_in_the_release_frame_starts_a_second_pan() {
    let mut h = harness();
    let first = zoom_for_pan(&mut h);
    h.event(middle_button(first, true));
    h.run_steps(1);
    let end = first - vec2(40.0, 30.0);
    h.event(Event::PointerMoved(end));
    h.run_steps(2);
    let before = h.state().slide_rect().unwrap().min;
    let second = first + vec2(40.0, 30.0);
    h.input_mut().events.extend([middle_button(end, false), middle_button(second, true)]);
    h.run_steps(2);
    assert_near(h.state().slide_rect().unwrap().min, before, "release and re-grab");
    let drag = vec2(-20.0, -15.0);
    h.event(Event::PointerMoved(second + drag));
    h.run_steps(2);
    assert_near(h.state().slide_rect().unwrap().min, before + drag, "second pan");
    h.event(middle_button(second + drag, false));
    h.run_steps(1);
}
