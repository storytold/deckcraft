use craft::ui::runtime::env::Env;
use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui::{Color32, Event, Key, Rect, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp, test_harness::harness};

fn painted_matches(h: &Harness<'_, SlideApp>) -> Vec<Rect> {
    fn collect(shape: &Shape, fill: Color32, out: &mut Vec<Rect>) {
        match shape {
            Shape::Mesh(mesh) if mesh.vertices.iter().any(|vertex| vertex.color == fill) => out.push(shape.visual_bounding_rect()),
            Shape::Vec(nested) => nested.iter().for_each(|shape| collect(shape, fill, out)),
            _ => {}
        }
    }
    let [r, g, b, a] = Env::of_root(&h.ctx).tokens.color.state.text_selection.0;
    #[expect(clippy::disallowed_methods, reason = "the test rebuilds the token colour to compare painted shapes")]
    let fill = Color32::from_rgba_unmultiplied(r, g, b, a);
    let mut matches = Vec::new();
    for clipped in &h.output().shapes {
        collect(&clipped.shape, fill, &mut matches);
    }
    matches
}

fn find_next(h: &mut Harness<'_, SlideApp>, slide: usize, start: usize) -> Rect {
    h.key_press(Key::Enter);
    h.run_steps(4);

    let state = h.state().session.active().unwrap();
    assert_eq!(state.selection.slide, slide);
    assert!(state.selection.text.is_none(), "finding must not start editing the shape");
    assert!(h.get_by_role_and_label(Role::TextInput, "Find what:").is_focused(), "Find keeps keyboard focus");
    let target = h.state().dialogs.find.highlighted_target(&h.state().session).unwrap();
    assert_eq!(state.selection.shapes, [target.shape]);
    assert_eq!((target.anchor, target.caret), ((0, start), (0, start + 7)));

    let painted = painted_matches(h);
    assert_eq!(painted.len(), 1, "only the current match is painted");
    painted[0]
}

#[test]
fn find_moves_the_canvas_highlight_and_close_removes_it() {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let first_slide = session.active().unwrap().selection.slide;
    session.execute("insert.textBox", &json!({"rect": [90, 90, 480, 95], "text": "é Juniper beta Juniper"})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let second_slide = session.active().unwrap().selection.slide;
    session.execute("insert.textBox", &json!({"rect": [90, 90, 480, 95], "text": "Juniper"})).unwrap();
    session.execute("slide.go", &json!({"index": first_slide})).unwrap();

    let mut h = harness(session, Services::default());
    h.state_mut().run("app.find", json!({})).unwrap();
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Find what:").click();
    h.run_steps(2);
    h.event(Event::Text("Juniper".into()));
    h.run_steps(2);
    assert!(painted_matches(&h).is_empty());

    let first = find_next(&mut h, first_slide, 2);
    let second = find_next(&mut h, first_slide, 15);
    assert!(second.left() > first.right(), "the marker moves to the second word in the same shape");
    find_next(&mut h, second_slide, 0);

    {
        let dialog = h.get_by_role_and_label(Role::Dialog, "Find and Replace");
        let next = dialog.get_by_role_and_label(Role::Button, "Find Next").rect();
        // The dialog's action buttons start at Find Next, below the title-bar Close.
        let mut close_actions =
            dialog.query_all_by_role_and_label(Role::Button, "Close").filter(|button| button.rect().center().y >= next.center().y);
        let close = close_actions.next().expect("Find has a Close action");
        assert!(close_actions.next().is_none(), "Find has one Close action in its button area");
        close.click();
    }
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::Dialog, "Find and Replace").is_none());
    assert!(painted_matches(&h).is_empty());
    let state = h.state().session.active().unwrap();
    assert_eq!(state.selection.slide, second_slide);
    assert!(state.selection.text.is_none());
}

#[test]
fn find_uses_wrapped_geometry_and_abstains_for_displayed_fields() {
    use deckcraft_geom::Xfrm;
    use deckcraft_model::text::{Run, RunKind, TextBody};
    use deckcraft_model::{Shape, ShapeId};
    use deckcraft_text::Pos;

    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let state = session.active_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut state.doc);
    let id = ShapeId(doc.alloc_id().unwrap());
    let slide = std::sync::Arc::make_mut(&mut doc.slides[state.selection.slide]);
    let mut body = TextBody::from_text("Juniper Juniper Juniper");
    body.body.wrap = Some(true);
    slide.shapes.push(Shape { id, xfrm: Some(Xfrm { w: 85.0, h: 180.0, ..Default::default() }), text: Some(body), ..Default::default() });
    let mut target = deckcraft_engine::TextSel { shape: id, anchor: (0, 0), caret: (0, 23), cell: None, notes: false, line_end: None };
    let (layout, _) = super::find_frame(state, &target).unwrap();
    let rects = layout.selection_rects(Pos { para: 0, ch: 0 }, Pos { para: 0, ch: 23 });
    assert!(rects.len() > 1 && rects.last().unwrap().y0 > rects[0].y0);

    let doc = std::sync::Arc::make_mut(&mut state.doc);
    let slide = std::sync::Arc::make_mut(&mut doc.slides[state.selection.slide]);
    let mut field = Run::with("‹#›", Default::default());
    field.kind = RunKind::Field { field: "slidenum".into() };
    let runs = &mut slide.shapes.last_mut().unwrap().text.as_mut().unwrap().paragraphs[0].runs;
    runs.insert(0, field);
    target.anchor = (0, 3);
    target.caret = (0, 10);
    assert!(super::find_frame(state, &target).is_none(), "stored field text is not a displayed character range");
}
