use serde_json::json;

use crate::tools::{Mods, PointerEvent, PointerKind};
use crate::{
    DocState, History, Presentation, Session, Target, TextSel, ToolKind, Value, cmd, command_specs, connect, find_command, model, sample, tools,
};
use deckcraft_model::{Shape, ShapeId};

fn session() -> Session {
    Session::with_new()
}

#[test]
fn id_targeted_shape_commands_can_edit_an_offscreen_slide_without_changing_the_view() {
    let mut s = session();
    let target = s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 30, 80, 40], "text": "Target"})).unwrap()["id"].as_u64().unwrap();
    let source = s.execute("shape.insert", &json!({"preset": "rect", "rect": [180, 30, 80, 40], "text": "Source"})).unwrap()["id"].as_u64().unwrap();
    s.execute("shape.fill", &json!({"ids": [source], "color": "#0000ff"})).unwrap();
    s.execute("edit.select", &json!({"ids": [target, source]})).unwrap();
    let group = s.execute("arrange.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let _ = group;
    let target_id = deckcraft_model::ShapeId(target as u32);

    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let duplicate =
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 50, 80, 40], "text": "Visible"})).unwrap()["id"].as_u64().unwrap();
    {
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let slide = std::sync::Arc::make_mut(&mut doc.slides[1]);
        deckcraft_model::find_shape_mut(&mut slide.shapes, deckcraft_model::ShapeId(duplicate as u32)).unwrap().id = target_id;
        st.selection.shapes = vec![target_id];
    }
    let visible_before = s.doc().unwrap().selection.clone();
    let x_before = s.doc().unwrap().doc.slides[1].shapes[0].xfrm.unwrap().x;
    let target_x_before = deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap().xfrm.unwrap().x;

    s.execute("shape.move", &json!({"ids": [target], "slide": 0, "dx": 10})).unwrap();
    assert_eq!(deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap().xfrm.unwrap().x, target_x_before + 10.0);
    assert_eq!(s.doc().unwrap().doc.slides[1].shapes[0].xfrm.unwrap().x, x_before);
    s.execute("shape.move", &json!({"dx": 5})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides[1].shapes[0].xfrm.unwrap().x, x_before + 5.0, "omitting slide retains current-slide behavior");
    assert_eq!(deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap().xfrm.unwrap().x, target_x_before + 10.0);
    s.execute("shape.setBounds", &json!({"ids": [target], "slide": 0, "x": 70, "y": 80, "w": 120, "h": 60})).unwrap();
    s.execute("text.set", &json!({"id": target, "slide": 0, "text": "Edited offscreen"})).unwrap();
    s.execute("shape.fill", &json!({"ids": [target], "slide": 0, "color": "#ff0000"})).unwrap();

    assert_eq!(s.doc().unwrap().selection, visible_before, "explicit targets do not change slide, selection, or target mode");
    assert_eq!(s.doc().unwrap().doc.slides[1].shapes[0].xfrm.unwrap().x, x_before + 5.0);
    let slide_zero = &s.doc().unwrap().doc.slides[0];
    let target_shape = deckcraft_model::find_shape(&slide_zero.shapes, target_id).unwrap();
    assert_eq!(target_shape.xfrm.unwrap().x, 70.0);
    assert_eq!(target_shape.text.as_ref().unwrap().text(), "Edited offscreen");
    assert_eq!(deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[1].shapes, target_id).unwrap().text.as_ref().unwrap().text(), "Visible");

    s.execute("format.painter", &json!({})).unwrap();
    let before_paint_fill = deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap().fill.clone();
    s.execute("format.painterApply", &json!({"ids": [target], "slide": 0})).unwrap();
    assert_eq!(s.doc().unwrap().selection, visible_before);
    assert_eq!(
        deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap().fill,
        deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[1].shapes, target_id).unwrap().fill
    );
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(
        deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap().fill,
        before_paint_fill,
        "one Undo restores only the painter operation"
    );
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection, visible_before);

    {
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        deckcraft_model::find_shape_mut(&mut std::sync::Arc::make_mut(&mut doc.slides[0]).shapes, target_id).unwrap().locked = true;
    }
    let locked_before = serde_json::to_value(&s.doc().unwrap().doc).unwrap();
    assert!(s.execute("shape.move", &json!({"ids": [target], "slide": 0, "dx": 1})).is_err(), "locked off-screen geometry remains refused");
    assert_eq!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), locked_before);
    assert_eq!(s.doc().unwrap().selection, visible_before);

    let before_bad_target = serde_json::to_value(&s.doc().unwrap().doc).unwrap();
    assert!(s.execute("shape.move", &json!({"ids": [target], "slide": 9, "dx": 1})).is_err());
    assert!(s.execute("shape.move", &json!({"slide": 0, "dx": 1})).is_err());
    assert!(s.execute("shape.move", &json!({"ids": [999999], "slide": 0, "dx": 1})).is_err());
    assert_eq!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), before_bad_target);
    assert_eq!(s.doc().unwrap().selection, visible_before);

    s.execute("slide.notes", &json!({"index": 0, "text": "Notes remain explicitly indexed"})).unwrap();
    assert_eq!(s.doc().unwrap().selection, visible_before, "indexed notes do not switch the visible slide");
    let reopened = deckcraft_pptx::import(&deckcraft_pptx::export(s.doc().unwrap().doc.as_ref()).unwrap()).unwrap();
    let texts = |shapes: &[deckcraft_model::Shape]| {
        let mut found = Vec::new();
        deckcraft_model::walk(shapes, &mut |shape, _| {
            if let Some(text) = &shape.text {
                found.push(text.text());
            }
        });
        found
    };
    assert!(texts(&reopened.slides[0].shapes).iter().any(|text| text == "Edited offscreen"));
    assert!(texts(&reopened.slides[1].shapes).iter().any(|text| text == "Visible"));
    assert_eq!(reopened.slides[0].notes.text(), "Notes remain explicitly indexed");
}

#[test]
fn offscreen_placeholder_geometry_uses_its_slide_layout() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Agenda", "body": "First point"})).unwrap();
    let body_id = s.doc().unwrap().doc.slides[1].shapes.iter().find(|shape| shape.ph_type().is_some_and(|k| !k.is_title())).unwrap().id;
    assert!(deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[1].shapes, body_id).unwrap().xfrm.is_none());
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let selection = crate::Selection { slide: 1, ..s.doc().unwrap().selection.clone() };
    let original = {
        let st = s.doc().unwrap();
        let shape = deckcraft_model::find_shape(&st.doc.slides[1].shapes, body_id).unwrap();
        cmd::xfrm_of(&st.doc, &selection, shape)
    };
    let visible = s.doc().unwrap().selection.clone();
    s.execute("shape.move", &json!({"id": body_id.0, "slide": 1, "dx": 12})).unwrap();
    let st = s.doc().unwrap();
    let moved = deckcraft_model::find_shape(&st.doc.slides[1].shapes, body_id).unwrap().xfrm.unwrap();
    assert_eq!(moved.x, original.x + 12.0, "an inherited placeholder box is materialized from its own layout");
    assert_eq!(moved.y, original.y);
    assert_eq!(st.selection, visible, "editing an offscreen placeholder leaves the displayed slide and selection intact");
}

#[test]
fn offscreen_geometry_edits_reroute_glued_connectors_without_changing_the_view() {
    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let target = rect(&mut s, [100, 100, 100, 50]);
    let other = rect(&mut s, [400, 300, 100, 50]);
    let unrelated_a = rect(&mut s, [100, 500, 100, 50]);
    let unrelated_b = rect(&mut s, [400, 500, 100, 50]);
    let connector = s.execute("shape.connect", &json!({"from": target, "to": other})).unwrap()["id"].as_u64().unwrap();
    let unrelated = s.execute("shape.connect", &json!({"from": unrelated_a, "to": unrelated_b})).unwrap()["id"].as_u64().unwrap();
    let target_id = ShapeId(target as u32);
    let connector_shape = deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, ShapeId(connector as u32)).unwrap();
    let target_endpoint = match &connector_shape.kind {
        deckcraft_model::ShapeKind::Connector { start: Some((id, site)), .. } if *id == target_id => (0, *site),
        deckcraft_model::ShapeKind::Connector { end: Some((id, site)), .. } if *id == target_id => (1, *site),
        _ => panic!("connector is not glued to the target"),
    };
    let point_at = |ends: (deckcraft_geom::Point, deckcraft_geom::Point), index| if index == 0 { ends.0 } else { ends.1 };
    let endpoints_on = |s: &Session, id: u64, slide: usize| {
        let st = s.doc().unwrap();
        let selection = crate::Selection { slide, ..st.selection.clone() };
        let shape = deckcraft_model::find_shape(&st.doc.slides[slide].shapes, ShapeId(id as u32)).unwrap();
        connect::endpoints(&cmd::xfrm_of(&st.doc, &selection, shape))
    };
    let sites_on = |s: &Session, id: ShapeId, slide: usize| {
        let st = s.doc().unwrap();
        let selection = crate::Selection { slide, ..st.selection.clone() };
        connect::sites_of(&st.doc, &selection, &st.doc.slides[slide].shapes, id).unwrap()
    };
    let original_endpoints = endpoints_on(&s, connector, 0);
    let unrelated_endpoints = endpoints_on(&s, unrelated, 0);

    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let duplicate = rect(&mut s, [40, 40, 80, 40]);
    {
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let visible = std::sync::Arc::make_mut(&mut doc.slides[1]);
        deckcraft_model::find_shape_mut(&mut visible.shapes, ShapeId(duplicate as u32)).unwrap().id = target_id;
        st.selection.shapes = vec![target_id];
    }
    let visible_selection = s.doc().unwrap().selection.clone();
    let visible_x = deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[1].shapes, target_id).unwrap().xfrm.unwrap().x;

    s.execute("shape.move", &json!({"id": target, "slide": 0, "dx": 20, "dy": 30})).unwrap();
    assert_eq!(s.doc().unwrap().selection, visible_selection);
    assert_eq!(deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[1].shapes, target_id).unwrap().xfrm.unwrap().x, visible_x);
    let moved_endpoints = endpoints_on(&s, connector, 0);
    assert!(
        ((point_at(moved_endpoints, target_endpoint.0) - point_at(original_endpoints, target_endpoint.0)) - deckcraft_geom::Vec2::new(20.0, 30.0))
            .hypot()
            < 1e-6
    );
    assert!((point_at(moved_endpoints, 1 - target_endpoint.0) - point_at(original_endpoints, 1 - target_endpoint.0)).hypot() < 1e-6);
    assert_eq!(endpoints_on(&s, unrelated, 0), unrelated_endpoints);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(endpoints_on(&s, connector, 0), original_endpoints);
    assert_eq!(s.doc().unwrap().selection, visible_selection);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(endpoints_on(&s, connector, 0), moved_endpoints);
    assert_eq!(s.doc().unwrap().selection, visible_selection);

    let target_shape = deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[0].shapes, target_id).unwrap();
    let bounds = target_shape.xfrm.unwrap();
    s.execute(
        "shape.setBounds",
        &json!({"id": target, "slide": 0, "x": bounds.x + 15.0, "y": bounds.y + 10.0, "w": bounds.w + 20.0, "h": bounds.h + 10.0}),
    )
    .unwrap();
    assert_eq!(s.doc().unwrap().selection, visible_selection);
    assert_eq!(deckcraft_model::find_shape(&s.doc().unwrap().doc.slides[1].shapes, target_id).unwrap().xfrm.unwrap().x, visible_x);
    let bounded_endpoints = endpoints_on(&s, connector, 0);
    let expected_site = sites_on(&s, target_id, 0)[target_endpoint.1 as usize];
    assert!((point_at(bounded_endpoints, target_endpoint.0) - expected_site).hypot() < 1e-6);
    assert!((point_at(bounded_endpoints, 1 - target_endpoint.0) - point_at(moved_endpoints, 1 - target_endpoint.0)).hypot() < 1e-6);
    assert_eq!(endpoints_on(&s, unrelated, 0), unrelated_endpoints);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(endpoints_on(&s, connector, 0), moved_endpoints);
    assert_eq!(s.doc().unwrap().selection, visible_selection);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(endpoints_on(&s, connector, 0), bounded_endpoints);
    assert_eq!(s.doc().unwrap().selection, visible_selection);
}

#[test]
fn new_presentation_and_slides() {
    let mut s = session();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 1);
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 3);
    assert_eq!(s.doc().unwrap().selection.slide, 2);
    s.execute("slide.duplicate", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 4);
    s.execute("slide.move", &json!({"from": 3, "to": 0})).unwrap();
    s.execute("slide.delete", &json!({"index": 0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 3);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 4);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 3);
}

#[test]
fn text_transform_sets_and_clears_a_warp() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 420.0, 160.0], "text": "ARCH"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let body = |s: &mut Session| s.execute("shape.inspect", &json!({"id": id})).unwrap()["shape"]["text"]["body"].clone();
    assert!(s.execute("format.textWarp", &json!({})).is_err());
    assert!(s.execute("format.textWarp", &json!({"preset": "notAWarp"})).is_err());
    assert!(s.execute("format.textWarp", &json!({"preset": "textArchUp", "adj": "wide"})).is_err());
    assert!(s.execute("format.textWarp", &json!({"preset": "textArchUp", "adj": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]})).is_err());
    assert!(s.execute("format.textWarp", &json!({"preset": "textArchUp", "adj": [null]})).is_err());
    assert!(body(&mut s)["warp"].is_null());
    s.execute("format.textWarp", &json!({"preset": "textArchUp"})).unwrap();
    assert_eq!(body(&mut s)["warp"], "textArchUp");
    assert!(body(&mut s).get("warpAdj").is_none());
    s.execute("format.textWarp", &json!({"preset": "textInflate", "adj": [20_000.0]})).unwrap();
    let b = body(&mut s);
    assert_eq!(b["warp"], "textInflate");
    assert_eq!(b["warpAdj"], json!([20_000.0]));
    s.execute("format.textWarp", &json!({"preset": "none"})).unwrap();
    assert!(body(&mut s)["warp"].is_null());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(body(&mut s)["warp"], "textInflate");
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("format.textWarp", &json!({"preset": "textCircle"})).unwrap();
    assert_eq!(body(&mut s)["warp"], "textCircle");
}

#[test]
fn insert_shape_and_format() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "roundRect", "rect": [100, 100, 200, 100], "text": "Hi"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("shape.fill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.line", &json!({"width": 3, "color": "accent2", "dash": "dash"})).unwrap();
    s.execute("shape.rotate", &json!({"deg": 30})).unwrap();
    s.execute("shape.move", &json!({"dx": 10, "dy": -5})).unwrap();
    s.execute("format.bold", &json!({})).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert_eq!(v["box"]["x"], 110.0);
    assert_eq!(v["box"]["rot"], 30.0);
    let runs = &v["shape"]["text"]["paragraphs"][0]["runs"][0]["props"];
    assert_eq!(runs["bold"], true);
    // Undo restores step by step.
    for _ in 0..5 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert!(v["shape"]["fill"].is_null());
}

#[test]
fn text_editing_flow() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "Hello world"})).unwrap();
    s.execute("text.move", &json!({"to": "wordLeft", "extend": true})).unwrap();
    s.execute("format.italic", &json!({})).unwrap();
    s.execute("text.move", &json!({"to": "end"})).unwrap();
    s.execute("text.delete", &json!({"dir": "backward"})).unwrap();
    s.execute("text.insert", &json!({"text": "D\nSecond"})).unwrap();
    let t = s.execute("text.get", &json!({"id": title})).unwrap();
    assert_eq!(t["text"], "Hello worlD\nSecond");
    s.execute("text.exit", &json!({})).unwrap();
    assert!(s.doc().unwrap().selection.text.is_none());
    assert_eq!(s.doc().unwrap().selection.shapes.len(), 1);
}

/// Forward Delete removes a whole grapheme cluster, not just its first scalar.
#[test]
fn forward_delete_removes_whole_grapheme_cluster() {
    for (input, rest) in [("\u{1F44D}\u{1F3FD}y", "y"), ("e\u{301}x", "x")] {
        let mut s = session();
        let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
        s.execute("text.edit", &json!({"id": title})).unwrap();
        s.execute("text.selectAll", &json!({})).unwrap();
        s.execute("text.insert", &json!({"text": input})).unwrap();
        s.execute("text.move", &json!({"to": "start"})).unwrap();
        s.execute("text.delete", &json!({"dir": "forward"})).unwrap();
        let t = s.execute("text.get", &json!({"id": title})).unwrap();
        assert_eq!(t["text"], rest);
    }
    // Inside a cluster, Delete stops at that cluster's end and leaves the next flag intact.
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("text.insert", &json!({"text": "\u{1F1FA}\u{1F1F8}\u{1F1E8}\u{1F1E6}"})).unwrap();
    s.execute("text.move", &json!({"to": "start"})).unwrap();
    s.execute("text.move", &json!({"to": "right"})).unwrap();
    s.execute("text.delete", &json!({"dir": "forward"})).unwrap();
    let t = s.execute("text.get", &json!({"id": title})).unwrap();
    assert_eq!(t["text"], "\u{1F1FA}\u{1F1E8}\u{1F1E6}");
}

/// `text.set` treats CRLF (or a lone CR) as one paragraph break and keeps no `\r` in the text.
#[test]
fn text_set_crlf_makes_clean_paragraphs() {
    let mut s = session();
    let r = s.execute("insert.textBox", &json!({"text": "x"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("text.set", &json!({"id": id, "text": "one\r\ntwo"})).unwrap();
    let t = s.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(t["paragraphs"][0]["text"], "one");
    assert_eq!(t["paragraphs"][1]["text"], "two");
    assert_eq!(t["text"], "one\ntwo");
    // A lone CR (old Mac line ends) is a paragraph break too, as `edit::insert` treats it.
    s.execute("text.set", &json!({"id": id, "text": "a\rb"})).unwrap();
    let t = s.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(t["text"], "a\nb");
}

/// Cut with only a caret copies nothing, so it must not delete the character after the caret.
#[test]
fn cut_with_only_a_caret_changes_nothing() {
    let mut s = session();
    let r = s.execute("insert.textBox", &json!({"text": "Hello"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("text.move", &json!({"to": "start"})).unwrap();
    let out = s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(out["text"], "");
    let t = s.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(t["text"], "Hello", "cut with only a caret changed the text");
    // A real selection is still cut.
    s.execute("text.move", &json!({"to": "end", "extend": true})).unwrap();
    let out = s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(out["text"], "Hello");
    let t = s.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(t["text"], "");
}

#[test]
fn editing_text_refits_a_saved_shrink() {
    use deckcraft_model::text::AutoFit;
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id;
    s.execute("text.edit", &json!({"id": title.0})).unwrap();
    s.execute("text.insert", &json!({"text": "Hi"})).unwrap();
    // As if opened from a file PowerPoint saved shrunk.
    s.edit(|doc, sel| {
        let shapes = crate::shapes_mut(doc, sel).unwrap();
        let sh = deckcraft_model::find_shape_mut(shapes, title).unwrap();
        sh.text.as_mut().unwrap().body.autofit = Some(AutoFit::Shrink { font_scale: Some(0.5), line_reduction: 0.2 });
        Ok(())
    })
    .unwrap();
    s.execute("text.insert", &json!({"text": "!"})).unwrap();
    let sh = s.doc().unwrap().shape(title).cloned().unwrap();
    assert_eq!(sh.text.unwrap().body.autofit, Some(AutoFit::Shrink { font_scale: Some(1.0), line_reduction: 0.0 }));
}

/// After an edit, the shrink-on-overflow scale the layout computes is stored, so the saved file
/// carries the scale DeckCraft draws instead of a bare normAutofit (#724).
#[test]
fn editing_shrink_text_stores_the_layout_scale() {
    use deckcraft_model::text::AutoFit;
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 40.0]})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    s.execute("format.autofit", &json!({"mode": "shrink"})).unwrap();
    let text = (0..12).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n");
    s.execute("text.set", &json!({"id": id.0, "text": text})).unwrap();
    let sh = s.doc().unwrap().shape(id).cloned().unwrap();
    let Some(AutoFit::Shrink { font_scale, line_reduction }) = sh.text.unwrap().body.autofit else { panic!("shrink") };
    assert!(font_scale.is_some_and(|s| s < 1.0), "the computed fit is stored: {font_scale:?} / {line_reduction}");
    // The saved file must carry the scale DeckCraft draws, so PowerPoint opens it the same way.
    let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut z.by_name("ppt/slides/slide1.xml").unwrap(), &mut xml).unwrap();
    let scales: Vec<i64> = xml.split("fontScale=\"").skip(1).filter_map(|s| s.split('"').next()?.parse().ok()).collect();
    assert!(scales.iter().any(|v| *v < 100_000), "the fitted scale is saved: {scales:?}");
    // Undo restores the state before the edit, and redo brings the stored fit back.
    s.execute("edit.undo", &json!({})).unwrap();
    let sh = s.doc().unwrap().shape(id).cloned().unwrap();
    let Some(AutoFit::Shrink { font_scale, .. }) = sh.text.unwrap().body.autofit else { panic!("shrink") };
    assert_eq!(font_scale, Some(1.0), "undo restores the scale the edit started from");
    s.execute("edit.redo", &json!({})).unwrap();
    let sh = s.doc().unwrap().shape(id).cloned().unwrap();
    let Some(AutoFit::Shrink { font_scale, .. }) = sh.text.unwrap().body.autofit else { panic!("shrink") };
    assert!(font_scale.is_some_and(|v| v < 1.0), "redo brings the stored fit back: {font_scale:?}");
}

/// A text box whose file sets no autofit keeps its size when typed in, and the save adds no
/// setting; one with "resize shape to fit text", which a new text box has, still fits (#3349).
#[test]
fn typing_resizes_only_text_boxes_set_to_fit_their_text() {
    let reopen = |s: &mut Session| {
        let data = s.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap()["data"].clone();
        s.execute("file.openBytes", &json!({"name": "boxes.pptx", "data": data})).unwrap();
    };
    for unset in [true, false] {
        let mut s = session();
        let id = s.execute("insert.textBox", &json!({"rect": [100, 100, 240, 200], "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        s.execute("shape.setBounds", &json!({"id": id, "h": 200})).unwrap();
        if unset {
            s.edit(|doc, sel| {
                let shapes = crate::shapes_mut(doc, sel).unwrap();
                deckcraft_model::find_shape_mut(shapes, ShapeId(id as u32)).unwrap().text.as_mut().unwrap().body.autofit = None;
                Ok(())
            })
            .unwrap();
        }
        reopen(&mut s);
        let before = s.doc().unwrap().shapes().last().unwrap().clone();
        s.execute("text.edit", &json!({"id": before.id.0})).unwrap();
        s.execute("text.insert", &json!({"text": "!"})).unwrap();
        reopen(&mut s);
        let after = s.doc().unwrap().shapes().last().unwrap().clone();
        let (old, new) = (before.xfrm.unwrap(), after.xfrm.unwrap());
        let text = after.text.unwrap();
        assert!(text.text().contains('!'), "the edit was saved");
        assert_eq!(text.body.autofit, before.text.unwrap().body.autofit, "the save keeps the setting as it was");
        if unset {
            assert_eq!(text.body.autofit, None);
            assert_eq!(new, old, "a box with no autofit setting keeps its size");
        } else {
            assert!(new.h < old.h, "a tall box set to fit its text shrinks to it: {} -> {}", old.h, new.h);
        }
    }
}

#[test]
fn smart_quotes_and_autocorrect() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    for c in ["\"", "h", "i", "\"", " ", "t", "e", "h", " "] {
        s.execute("text.insert", &json!({"text": c})).unwrap();
    }
    let t = s.execute("text.get", &json!({"id": title})).unwrap();
    assert_eq!(t["text"], "“hi” the ");
}

#[test]
fn clipboard_copy_paste_shapes_and_slides() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10, 10, 50, 50]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let n = s.doc().unwrap().current_slide().unwrap().shapes.len();
    assert_eq!(n, 2 + 3);
    s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
    s.execute("edit.paste", &json!({"scope": "slides"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 2);
    assert!(s.doc().unwrap().doc.validate().is_empty());
}

/// A shape copied or cut from inside a group pastes where it was drawn: on another slide in the
/// same place, on its own slide offset as any paste there is. Its box is mapped out through each
/// group around it, however the groups were moved, stretched, turned or flipped. Before, the
/// clipboard kept the box inside the group, so the shape pasted where it had been before the group
/// was moved or stretched.
#[test]
fn a_shape_copied_from_a_group_pastes_where_it_was_drawn() {
    fn rect(s: &mut Session, x: f64, y: f64) -> u64 {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 100, 100]})).unwrap()["id"].as_u64().unwrap()
    }
    let sid = |id: u64| ShapeId(u32::try_from(id).unwrap());
    let sites = |s: &Session, id: ShapeId| {
        let st = s.doc().unwrap();
        connect::sites_of(&st.doc, &st.selection, st.shapes(), id).unwrap()
    };
    type Edits<'a> = &'a [(&'a str, Value)];
    let edit = |s: &mut Session, id: u64, edits: Edits<'_>| {
        for (cmd, p) in edits {
            let mut p = p.clone();
            p["ids"] = json!([id]);
            s.execute(cmd, &p).unwrap();
        }
    };
    // Edits to the shape's group, then to a group around that one (none: no outer group).
    let cases: [(Edits<'_>, Edits<'_>); 4] = [
        (&[("shape.move", json!({"dx": 200}))], &[]),
        (&[("shape.resize", json!({"w": 600}))], &[]),
        (&[("shape.rotate", json!({"deg": 30})), ("shape.flip", json!({"axis": "vertical"})), ("shape.move", json!({"dx": 50, "dy": 20}))], &[]),
        (&[("shape.move", json!({"dx": 200}))], &[("shape.resize", json!({"w": 450})), ("shape.move", json!({"dy": 60}))]),
    ];
    let off = session().prefs.duplicate_offset;
    for (n, (inner_edits, outer_edits)) in cases.into_iter().enumerate() {
        for (cmd, same_slide) in [("edit.copy", false), ("edit.cut", false), ("edit.copy", true)] {
            let mut s = session();
            s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
            let (a, b) = (rect(&mut s, 100.0, 100.0), rect(&mut s, 300.0, 100.0));
            let g = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
            edit(&mut s, g, inner_edits);
            if !outer_edits.is_empty() {
                let c = rect(&mut s, 100.0, 300.0);
                let outer = s.execute("arrange.group", &json!({"ids": [g, c]})).unwrap()["id"].as_u64().unwrap();
                edit(&mut s, outer, outer_edits);
            }
            let was = sites(&s, sid(a));
            s.doc_mut().unwrap().selection.shapes = vec![sid(a)];
            s.execute(cmd, &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().shape(sid(a)).is_some(), cmd == "edit.copy", "case {n}: {cmd}");
            if !same_slide {
                s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
            }
            let r = s.execute("edit.paste", &json!({})).unwrap();
            let pasted = sid(r["ids"][0].as_u64().unwrap());
            assert!(s.doc().unwrap().shapes().iter().any(|x| x.id == pasted), "case {n}: {cmd} pastes on the top level");
            let d = if same_slide { off } else { 0.0 };
            let now = sites(&s, pasted);
            assert_eq!(was.len(), now.len(), "case {n}: {cmd}");
            assert!(
                was.iter().zip(&now).all(|(p, q)| (q.x - p.x - d).hypot(q.y - p.y - d) < 1e-6),
                "case {n}: {cmd} on the same slide {same_slide}: drawn at {was:?}, pasted at {now:?}"
            );
            assert_eq!(s.doc().unwrap().doc.validate(), Vec::<String>::new());
        }
    }
}

/// The resolved look of every paragraph and run of shape `id` on the current slide: size, font,
/// colour, bold, bullet, indent, alignment, and the box's insets and anchor.
fn resolved_look(s: &Session, id: ShapeId) -> String {
    use deckcraft_model::resolve;
    let st = s.doc().unwrap();
    let slide = st.current_slide().unwrap();
    let ctx = resolve::Ctx::for_slide(&st.doc, slide).unwrap();
    let sh = st.shape(id).unwrap();
    let t = sh.text.as_ref().unwrap();
    let b = resolve::body(&ctx, sh);
    let mut out = format!("body {:?} {:?} {:?}\n", b.anchor, b.inset_l, b.autofit);
    for p in &t.paragraphs {
        let pp = resolve::para(&ctx, sh, p);
        out += &format!("para {:?} {:?} {:?} {:?}\n", pp.align, pp.margin_left, pp.indent, pp.bullet);
        for r in &p.runs {
            let rp = resolve::run(&ctx, sh, p, &r.props);
            out += &format!("  run {:?} {:?} {:?} {:?}\n", rp.size, rp.font, rp.bold, rp.fill);
        }
    }
    out
}

fn check_grouped_text(s: &mut Session, id: ShapeId) {
    let before = resolved_look(s, id);
    let rect = s.execute("shape.insert", &json!({"preset": "rect"})).unwrap();
    s.execute("edit.select", &json!({"ids": [id.0, rect["id"]]})).unwrap();
    s.execute("arrange.group", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let group = st.shape(st.selection.shapes[0]).unwrap();
    let member = group.children().iter().find(|sh| sh.id == id).unwrap();
    assert!(member.ph.is_none());
    assert_eq!(resolved_look(s, id), before, "grouped");
    s.execute("arrange.ungroup", &json!({})).unwrap();
    assert!(s.doc().unwrap().shapes().iter().any(|sh| sh.id == id));
    assert_eq!(resolved_look(s, id), before, "ungrouped");
}

#[test]
fn grouping_preserves_inherited_placeholder_text() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let ids: Vec<_> = s.doc().unwrap().shapes().iter().filter(|sh| sh.ph.is_some()).map(|sh| sh.id).collect();
    assert!(ids.len() >= 2, "a title and a body placeholder");
    for id in ids {
        s.execute("text.set", &json!({"id": id.0, "text": "First line\nSecond line"})).unwrap();
        check_grouped_text(&mut s, id);
    }
}

#[test]
fn grouping_preserves_explicit_text_box_formatting() {
    let mut s = session();
    s.execute("insert.textBox", &json!({"text": "Caption"})).unwrap();
    let id = s.doc().unwrap().selection.shapes[0];
    let plain = resolved_look(&s, id);
    s.execute("format.fontDialog", &json!({"family": "Liberation Serif", "size": 28, "bold": true, "color": "#112233"})).unwrap();
    s.execute("format.alignRight", &json!({})).unwrap();
    assert_ne!(resolved_look(&s, id), plain);
    check_grouped_text(&mut s, id);
}

/// A placeholder pasted or duplicated on a slide becomes a regular shape, and keeps the look its
/// layout and master gave it: the title's size and font, the body's bullets and indents. Before,
/// the copy fell back to the master's other-text style (18 pt, no bullets).
#[test]
fn a_pasted_or_duplicated_placeholder_keeps_its_inherited_look() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let phs: Vec<ShapeId> = s.doc().unwrap().current_slide().unwrap().shapes.iter().filter(|x| x.ph.is_some()).map(|x| x.id).collect();
    assert!(phs.len() >= 2, "a title and a body placeholder");
    for (k, id) in phs.iter().enumerate() {
        s.execute("text.set", &json!({"id": id.0, "text": format!("Placeholder {k}\nSecond line")})).unwrap();
    }
    for id in phs {
        let want = resolved_look(&s, id);
        for cmd in ["paste", "duplicate"] {
            s.execute("selection.select", &json!({"id": id.0})).unwrap();
            if cmd == "paste" {
                s.execute("edit.copy", &json!({})).unwrap();
                s.execute("edit.paste", &json!({})).unwrap();
            } else {
                s.execute("edit.duplicate", &json!({})).unwrap();
            }
            let copy = s.doc().unwrap().selection.shapes[0];
            assert_ne!(copy, id);
            assert!(s.doc().unwrap().shape(copy).unwrap().ph.is_none(), "{cmd}: the copy is a regular shape");
            assert_eq!(resolved_look(&s, copy), want, "{cmd} of placeholder {}", id.0);
        }
    }
    assert!(s.doc().unwrap().doc.validate().is_empty());
}

/// Dragging a copy of a placeholder off it keeps the look too: the title's size and font, the
/// body's bullets. `edit.duplicate` is not the only way to duplicate.
#[test]
fn a_placeholder_duplicated_by_dragging_keeps_its_look() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let phs: Vec<ShapeId> = s.doc().unwrap().current_slide().unwrap().shapes.iter().filter(|x| x.ph.is_some()).map(|x| x.id).collect();
    assert!(phs.len() >= 2, "a title and a body placeholder");
    for id in phs {
        s.execute("text.set", &json!({"id": id.0, "text": "First\nSecond"})).unwrap();
        let want = resolved_look(&s, id);
        s.execute("selection.select", &json!({"id": id.0})).unwrap();
        let st = s.doc().unwrap();
        let x = crate::cmd::xfrm_of(&st.doc, &st.selection, st.shape(id).unwrap());
        let (cx, cy) = (x.x + x.w / 2.0, x.y + x.h / 2.0);
        let alt = |kind, x, y| PointerEvent { mods: Mods { alt: true, ..Default::default() }, ..tev(kind, x, y) };
        s.pointer(alt(PointerKind::Down, cx, cy)).unwrap();
        s.pointer(alt(PointerKind::Drag, cx + 30.0, cy + 30.0)).unwrap();
        s.pointer(alt(PointerKind::Up, cx + 30.0, cy + 30.0)).unwrap();
        let copy = s.doc().unwrap().selection.shapes[0];
        assert_ne!(copy, id, "the drag made a copy");
        assert!(s.doc().unwrap().shape(id).unwrap().ph.is_some(), "the original stays a placeholder");
        assert!(s.doc().unwrap().shape(copy).unwrap().ph.is_none(), "the copy is a regular shape");
        assert_eq!(resolved_look(&s, copy), want, "placeholder {}", id.0);
    }
}

/// Keep Source Formatting fixes a copy's theme colours as the source drew them: through the colour
/// map of its slide or layout, not the master's. A title's inherited `tx1` stays the light colour
/// an override gave it.
#[test]
fn keep_source_formatting_uses_the_slides_colour_map() {
    use deckcraft_model::resolve;
    let first_run_colour = |s: &Session, id: ShapeId| {
        let st = s.doc().unwrap();
        let ctx = resolve::Ctx::for_slide(&st.doc, st.current_slide().unwrap()).unwrap();
        let sh = st.shape(id).unwrap();
        let p = &sh.text.as_ref().unwrap().paragraphs[0];
        resolve::text_color(&ctx, &resolve::run(&ctx, sh, p, &p.runs[0].props))
    };
    for on_layout in [false, true] {
        let mut s = session();
        s.execute("slide.new", &json!({})).unwrap();
        let title = s.doc().unwrap().current_slide().unwrap().shapes.iter().find(|x| x.ph.is_some()).unwrap().id;
        s.execute("text.set", &json!({"id": title.0, "text": "Title"})).unwrap();
        let plain = first_run_colour(&s, title);
        let st = s.doc_mut().unwrap();
        let at = st.selection.slide;
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        if on_layout {
            let layout = doc.slides[at].layout;
            let m = std::sync::Arc::make_mut(&mut doc.masters[0]);
            m.layouts.iter_mut().find(|l| l.id == layout).unwrap().color_map = swapped_colour_map();
        } else {
            std::sync::Arc::make_mut(&mut doc.slides[at]).color_map = swapped_colour_map();
        }
        let want = first_run_colour(&s, title);
        assert_ne!(want, plain, "the override changes how the title draws");

        s.execute("selection.select", &json!({"id": title.0})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("edit.pasteSpecial", &json!({"as": "keepSource"})).unwrap();
        let copy = s.doc().unwrap().selection.shapes[0];
        assert_ne!(copy, title);
        assert_eq!(first_run_colour(&s, copy), want, "override on the layout: {on_layout}");
    }
}

/// A colour map that swaps text and background, as a dark slide or layout has.
fn swapped_colour_map() -> Option<Vec<(String, String)>> {
    Some([("bg1", "dk1"), ("tx1", "lt1"), ("bg2", "dk2"), ("tx2", "lt2")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec())
}

/// A new rectangle in the edited tree, filled with theme colour `slot`.
fn rect_filled_with(s: &mut Session, slot: deckcraft_color::SchemeSlot) -> ShapeId {
    use deckcraft_model::{ColorRef, Fill};
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    let id = ShapeId(u32::try_from(id).unwrap());
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).unwrap();
        list.iter_mut().find(|x| x.id == id).unwrap().fill = Some(Fill::solid(ColorRef::scheme(slot)));
        Ok(())
    })
    .unwrap();
    id
}

/// How shape `id`'s fill draws in the edited tree.
fn drawn_fill(s: &Session, id: ShapeId) -> deckcraft_color::Rgba {
    use deckcraft_model::{Fill, resolve};
    let st = s.doc().unwrap();
    let ctx = crate::cmd::text::ctx_for(&st.doc, &st.selection).unwrap();
    match resolve::fill(&ctx, st.shape(id).unwrap()).0 {
        Some(Fill::Solid { color }) => ctx.color(&color, None),
        other => panic!("not a solid fill: {other:?}"),
    }
}

/// Copy the selected shape and paste it with Keep Source Formatting; the copy's id.
fn keep_source_copy(s: &mut Session, id: ShapeId) -> ShapeId {
    s.execute("selection.select", &json!({"id": id.0})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.pasteSpecial", &json!({"as": "keepSource"})).unwrap();
    let copy = s.doc().unwrap().selection.shapes[0];
    assert_ne!(copy, id);
    copy
}

/// A colour map renames only `tx1`, `bg1`, `tx2` and `bg2`. Keep Source Formatting fixes every slot
/// as it draws: `tx1` follows the map, while a direct `dk1` stays the theme's dark colour.
#[test]
fn keep_source_formatting_maps_only_the_alias_colours() {
    use deckcraft_color::SchemeSlot::{self, *};
    let mut s = session();
    let st = s.doc_mut().unwrap();
    let at = st.selection.slide;
    std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut st.doc).slides[at]).color_map = swapped_colour_map();
    let slots: [SchemeSlot; 9] = [Dk1, Lt1, Dk2, Lt2, Tx1, Bg1, Tx2, Bg2, Accent1];
    let mut drawn = vec![];
    for slot in slots {
        let id = rect_filled_with(&mut s, slot);
        let want = drawn_fill(&s, id);
        let copy = keep_source_copy(&mut s, id);
        assert_eq!(drawn_fill(&s, copy), want, "{slot:?}");
        drawn.push(want);
    }
    assert_ne!(drawn[0], drawn[4], "the map sets `tx1` apart from `dk1`");
}

/// In Slide Master view a copy draws through the edited master's map, not an override on the slide
/// that happens to be current.
#[test]
fn keep_source_formatting_in_slide_master_view_ignores_the_slides_colour_map() {
    use deckcraft_color::SchemeSlot::Tx1;
    for master in [false, true] {
        let mut s = session();
        let st = s.doc_mut().unwrap();
        let at = st.selection.slide;
        std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut st.doc).slides[at]).color_map = swapped_colour_map();
        s.execute("view.slideMaster", &if master { json!({"master": 0}) } else { json!({}) }).unwrap();
        let id = rect_filled_with(&mut s, Tx1);
        let want = drawn_fill(&s, id);
        let copy = keep_source_copy(&mut s, id);
        assert_eq!(drawn_fill(&s, copy), want, "editing the master: {master}");
    }
}

/// A slide's placeholder pasted in Slide Master view stays a placeholder that inherits from where
/// it lands; only a paste on a slide turns it into a regular shape with the look it had.
#[test]
fn a_slide_placeholder_pasted_in_slide_master_view_stays_a_placeholder() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let title = s.doc().unwrap().current_slide().unwrap().shapes.iter().find(|x| x.ph.is_some()).unwrap().id;
    s.execute("text.set", &json!({"id": title.0, "text": "Title"})).unwrap();
    let want = resolved_look(&s, title);
    let source = s.doc().unwrap().shape(title).unwrap().clone();
    s.execute("selection.select", &json!({"id": title.0})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();

    s.execute("view.slideMaster", &json!({})).unwrap();
    for paste in ["edit.paste", "edit.pasteSpecial"] {
        s.execute(paste, &json!({"as": "keepSource"})).unwrap();
        let st = s.doc().unwrap();
        let copy = st.shape(st.selection.shapes[0]).unwrap();
        assert_eq!(copy.ph.as_ref().map(|p| p.kind), source.ph.as_ref().map(|p| p.kind), "{paste} keeps the placeholder");
        let list = copy.text.as_ref().map(|t| t.list_style.clone());
        assert_eq!(list, source.text.as_ref().map(|t| t.list_style.clone()), "{paste} adds no baked styles");
    }
    s.execute("view.closeMaster", &json!({})).unwrap();

    s.execute("edit.paste", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.shapes[0];
    assert!(s.doc().unwrap().shape(copy).unwrap().ph.is_none(), "on a slide the copy is a regular shape");
    assert_eq!(resolved_look(&s, copy), want);
}

/// The resolved fill, line and effects of shape `id` on the current slide, with their style colours.
fn resolved_box(s: &Session, id: ShapeId) -> String {
    use deckcraft_model::resolve;
    let st = s.doc().unwrap();
    let ctx = resolve::Ctx::for_slide(&st.doc, st.current_slide().unwrap()).unwrap();
    let sh = st.shape(id).unwrap();
    format!("{:?}\n{:?}\n{:?}", resolve::fill(&ctx, sh), resolve::line(&ctx, sh), resolve::effects(&ctx, sh))
}

/// Edit the title placeholders the current slide's title inherits from: its layout's and its
/// master's. Returns the slide title's id.
fn edit_title_parents(
    s: &mut Session,
    layout: impl FnOnce(&mut deckcraft_model::Shape),
    master: impl FnOnce(&mut deckcraft_model::Shape),
) -> ShapeId {
    let st = s.doc_mut().unwrap();
    let slide = st.current_slide().unwrap().clone();
    let title = slide.shapes.iter().find(|x| x.ph_type().is_some_and(|k| k.is_title())).unwrap().id;
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let m = std::sync::Arc::make_mut(&mut doc.masters[0]);
    let lay = m.layouts.iter_mut().find(|l| l.id == slide.layout).unwrap();
    layout(lay.shapes.iter_mut().find(|x| x.ph_type().is_some_and(|k| k.is_title())).unwrap());
    master(m.shapes.iter_mut().find(|x| x.ph_type().is_some_and(|k| k.is_title())).unwrap());
    title
}

/// A copied placeholder takes each of fill, line and effects from where the original does: a
/// style on the layout's placeholder (or on the slide's own) wins over an explicit value on the
/// master's, as `resolve::fill`, `resolve::line` and `resolve::effects` decide.
#[test]
fn a_pasted_placeholder_keeps_the_style_precedence_of_its_box() {
    use deckcraft_color::SchemeSlot;
    use deckcraft_model::{ColorRef, Effects, Fill, Line, ShapeStyle};
    for style_on_slide in [false, true] {
        let mut s = session();
        s.execute("slide.new", &json!({})).unwrap();
        let style = ShapeStyle {
            line_ref: (1, ColorRef::scheme(SchemeSlot::Accent2)),
            fill_ref: (1, ColorRef::scheme(SchemeSlot::Accent1)),
            effect_ref: (0, ColorRef::scheme(SchemeSlot::Accent3)),
            font_ref: ("minor".into(), None),
        };
        let layout_style = (!style_on_slide).then(|| style.clone());
        let title = edit_title_parents(
            &mut s,
            |l| l.style = layout_style,
            |m| {
                m.fill = Some(Fill::solid(ColorRef::scheme(SchemeSlot::Accent4)));
                m.line = Some(Line::solid(ColorRef::scheme(SchemeSlot::Accent5), 20.0));
                m.effects = Some(Effects { soft_edge: Some(5.0), ..Default::default() });
            },
        );
        if style_on_slide {
            s.edit(|doc, sel| {
                let list = crate::shapes_mut(doc, sel).unwrap();
                list.iter_mut().find(|x| x.id == title).unwrap().style = Some(style.clone());
                Ok(())
            })
            .unwrap();
        }
        s.execute("text.set", &json!({"id": title.0, "text": "Styled title"})).unwrap();
        let want = (resolved_box(&s, title), resolved_look(&s, title));
        s.execute("selection.select", &json!({"id": title.0})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("edit.paste", &json!({})).unwrap();
        let copy = s.doc().unwrap().selection.shapes[0];
        assert_eq!((resolved_box(&s, copy), resolved_look(&s, copy)), want, "style on the slide: {style_on_slide}");
    }
}

/// The master's placeholder style never reaches the copy's text: the original's text ignores it
/// (only the shape's or the layout's font reference counts), so the copy must too.
#[test]
fn a_pasted_placeholder_ignores_the_masters_font_reference() {
    use deckcraft_color::SchemeSlot;
    use deckcraft_model::{ColorRef, ShapeStyle};
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let title = edit_title_parents(
        &mut s,
        |l| l.style = None,
        |m| {
            m.style = Some(ShapeStyle {
                line_ref: (0, ColorRef::scheme(SchemeSlot::Accent2)),
                fill_ref: (0, ColorRef::scheme(SchemeSlot::Accent1)),
                effect_ref: (0, ColorRef::scheme(SchemeSlot::Accent3)),
                font_ref: ("minor".into(), Some(ColorRef::scheme(SchemeSlot::Accent6))),
            })
        },
    );
    s.execute("text.set", &json!({"id": title.0, "text": "Title"})).unwrap();
    let want = (resolved_box(&s, title), resolved_look(&s, title));
    assert!(want.1.contains("+mj-lt"), "the title draws in the heading font: {}", want.1);
    s.execute("selection.select", &json!({"id": title.0})).unwrap();
    s.execute("edit.duplicate", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.shapes[0];
    assert_eq!((resolved_box(&s, copy), resolved_look(&s, copy)), want);
}

/// The same on every text placeholder of the sample deck (titles, bulleted bodies, subtitles).
#[test]
fn sample_placeholders_paste_with_their_look() {
    let mut s = Session::new();
    crate::sample::open_sample(&mut s).unwrap();
    let slides = s.doc().unwrap().doc.slides.len();
    let mut checked = 0;
    for i in 0..slides {
        s.execute("slide.go", &json!({"index": i})).unwrap();
        let phs: Vec<ShapeId> = s
            .doc()
            .unwrap()
            .current_slide()
            .unwrap()
            .shapes
            .iter()
            .filter(|x| x.ph.is_some() && x.text.as_ref().is_some_and(|t| !t.is_empty()))
            .map(|x| x.id)
            .collect();
        for id in phs {
            let want = resolved_look(&s, id);
            s.execute("selection.select", &json!({"id": id.0})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            s.execute("edit.paste", &json!({})).unwrap();
            let copy = s.doc().unwrap().selection.shapes[0];
            assert_eq!(resolved_look(&s, copy), want, "slide {i}, placeholder {}", id.0);
            checked += 1;
        }
    }
    assert!(checked >= 3, "the sample has text placeholders ({checked})");
}

#[test]
fn copied_shapes_paste_as_shapes_while_a_text_box_is_being_edited() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10, 10, 50, 50]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let r = s.execute("insert.textBox", &json!({"text": "Hello"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    let before = s.doc().unwrap().current_slide().unwrap().shapes.len();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().current_slide().unwrap().shapes.len(), before + 1);
    assert!(s.doc().unwrap().selection.text.is_none());
}

#[test]
fn copied_shapes_are_not_pasted_while_the_notes_are_being_edited() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10, 10, 50, 50]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("text.edit", &json!({"notes": true})).unwrap();
    let before = s.doc().unwrap().current_slide().unwrap().shapes.len();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().current_slide().unwrap().shapes.len(), before);
    assert!(s.doc().unwrap().selection.text.as_ref().is_some_and(|t| t.notes));
}

#[test]
fn pasted_shapes_get_the_next_automatic_name() {
    let mut s = session();
    let names = |s: &Session| s.doc().unwrap().current_slide().unwrap().shapes.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    let before = names(&s).len();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap();
    let auto = names(&s)[before].clone();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let all = names(&s);
    let base = auto.rsplit_once(' ').unwrap().0;
    assert_eq!(all[before + 1], format!("{base} {}", before + 2));
    assert_eq!(all[before + 2], format!("{base} {}", before + 3));

    // A name the user chose is not an automatic one and stays on the copy.
    let id = s.doc().unwrap().selection.shapes[0].0;
    s.execute("shape.rename", &json!({"id": id, "name": "Hero"})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(names(&s).last().unwrap(), "Hero");
}

/// PowerPoint 16.0 (Windows): on "Rectangle 1, Oval 2, TextBox 3, Hero" Duplicate gives
/// "Rectangle 5" and then "Rectangle 6", "TextBox 7"; the copy of "Hero" (and of its copy) is
/// "Hero". Never "Hero copy".
#[test]
fn duplicate_gives_the_next_automatic_name_and_keeps_a_chosen_one() {
    let mut s = session();
    let names = |s: &Session| s.doc().unwrap().current_slide().unwrap().shapes.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    let add = |s: &mut Session, cmd: &str, p: serde_json::Value| {
        s.execute(cmd, &p).unwrap();
        s.doc().unwrap().selection.shapes[0].0
    };
    let rect = add(&mut s, "shape.insert", json!({"preset": "rect", "rect": [10, 10, 50, 50]}));
    let tb = add(&mut s, "shape.insert", json!({"preset": "rect", "rect": [100, 10, 50, 50]}));
    s.execute("shape.rename", &json!({"id": tb, "name": "Hero"})).unwrap();
    let n = names(&s).len();
    let auto = names(&s)[n - 2].clone();
    let (base, _) = auto.rsplit_once(' ').unwrap();

    s.execute("edit.duplicate", &json!({"ids": [rect]})).unwrap();
    s.execute("edit.duplicate", &json!({"ids": [rect]})).unwrap();
    let all = names(&s);
    assert_eq!(all[n], format!("{base} {}", n + 1), "{all:?}");
    assert_eq!(all[n + 1], format!("{base} {}", n + 2), "{all:?}");

    s.execute("edit.duplicate", &json!({"ids": [tb]})).unwrap();
    let copy = s.doc().unwrap().selection.shapes[0].0;
    s.execute("edit.duplicate", &json!({"ids": [copy]})).unwrap();
    let all = names(&s);
    assert_eq!(&all[n + 2..], ["Hero", "Hero"], "{all:?}");
}

/// Two shapes sharing a chosen name are still two shapes: the next number follows the count.
#[test]
fn duplicate_numbers_from_the_shape_count_when_names_repeat() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap();
    let rect = s.doc().unwrap().selection.shapes[0].0;
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 10, 50, 50]})).unwrap();
    let hero = s.doc().unwrap().selection.shapes[0].0;
    s.execute("shape.rename", &json!({"id": hero, "name": "Hero"})).unwrap();
    s.execute("edit.duplicate", &json!({"ids": [hero]})).unwrap();
    let before = s.doc().unwrap().current_slide().unwrap().shapes.len();
    s.execute("edit.duplicate", &json!({"ids": [rect]})).unwrap();
    let doc = s.doc().unwrap();
    let shapes = &doc.current_slide().unwrap().shapes;
    let source = shapes.iter().find(|x| x.id.0 == rect).unwrap();
    let base = source.name.rsplit_once(' ').unwrap().0;
    let names: Vec<_> = shapes.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(shapes[before].name, format!("{base} {}", before + 1), "{names:?}");
}

/// The next automatic name looks at the names inside groups too.
#[test]
fn duplicating_a_group_does_not_repeat_the_names_of_its_members() {
    let mut s = session();
    let mut ids = vec![];
    for x in [10, 70, 130, 190] {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 10, 50, 50]})).unwrap();
        ids.push(s.doc().unwrap().selection.shapes[0].0);
    }
    s.execute("arrange.group", &json!({"ids": [ids[2], ids[3]]})).unwrap();
    let group = s.doc().unwrap().selection.shapes[0].0;
    // Fewer top-level shapes than names in use: the next number is one a member already has.
    s.execute("edit.delete", &json!({"ids": [ids[0], ids[1]]})).unwrap();
    s.execute("edit.duplicate", &json!({"ids": [group]})).unwrap();
    let doc = s.doc().unwrap();
    let mut all = vec![];
    deckcraft_model::walk(&doc.current_slide().unwrap().shapes, &mut |sh, _| all.push(sh.name.clone()));
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

/// A shape inserted or pasted after a group was duplicated takes none of its members' names.
#[test]
fn inserting_after_duplicating_a_group_does_not_repeat_a_member_name() {
    let mut s = session();
    let mut ids = vec![];
    for x in [10, 70] {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 10, 50, 50]})).unwrap();
        ids.push(s.doc().unwrap().selection.shapes[0].0);
    }
    s.execute("arrange.group", &json!({"ids": ids})).unwrap();
    let group = s.doc().unwrap().selection.shapes[0].0;
    s.execute("edit.duplicate", &json!({"ids": [group]})).unwrap();
    // Fewer top-level shapes than shapes: counting only the top level reaches a member's number.
    for x in [130, 190, 250] {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 10, 50, 50]})).unwrap();
    }
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let doc = s.doc().unwrap();
    let mut all = vec![];
    deckcraft_model::walk(&doc.current_slide().unwrap().shapes, &mut |sh, _| all.push(sh.name.clone()));
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

/// Group members are renamed like any other copied shape.
#[test]
fn duplicating_a_group_renames_its_automatic_children() {
    let mut s = session();
    let mut ids = vec![];
    for x in [10, 100] {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 10, 50, 50]})).unwrap();
        ids.push(s.doc().unwrap().selection.shapes[0].0);
    }
    s.execute("arrange.group", &json!({"ids": ids})).unwrap();
    let group = s.doc().unwrap().selection.shapes[0].0;
    s.execute("edit.duplicate", &json!({"ids": [group]})).unwrap();
    let doc = s.doc().unwrap();
    let shapes = &doc.current_slide().unwrap().shapes;
    let (orig, copy) = (&shapes[shapes.len() - 2], &shapes[shapes.len() - 1]);
    assert!(orig.is_group() && copy.is_group());
    assert_ne!(orig.name, copy.name);
    assert!(copy.name.starts_with("Group "), "{}", copy.name);
    let all: Vec<_> = orig.children().iter().chain(copy.children()).map(|c| c.name.as_str()).collect();
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

#[test]
fn pasting_after_a_deleted_shape_does_not_repeat_a_name() {
    let mut s = session();
    let names = |s: &Session| s.doc().unwrap().current_slide().unwrap().shapes.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    let mut ids = vec![];
    for _ in 0..3 {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap();
        ids.push(s.doc().unwrap().selection.shapes[0].0);
    }
    s.execute("edit.delete", &json!({"ids": [ids[1]]})).unwrap();
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    s.doc_mut().unwrap().selection.shapes = vec![deckcraft_model::ShapeId(ids[2])];
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let all = names(&s);
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

#[test]
fn pasting_on_another_slide_keeps_names_so_morph_still_pairs_them() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 20, 20]})).unwrap();
    let first = s.doc().unwrap().selection.shapes[0].0;
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [200, 200, 80, 80]})).unwrap();
    s.execute("edit.delete", &json!({"ids": [first]})).unwrap();
    s.execute("edit.selectAll", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let (a, b) = (&st.doc.slides[1], &st.doc.slides[2]);
    let an: Vec<_> = a.shapes.iter().map(|x| x.name.clone()).collect();
    let bn: Vec<_> = b.shapes.iter().map(|x| x.name.clone()).collect();
    assert_eq!(an, bn);
    let pairs = deckcraft_anim::morph_pairs(a, b);
    assert_eq!(pairs.len(), 2);
    for (ia, ib) in pairs {
        let na = &a.shapes.iter().find(|x| x.id == ia).unwrap().name;
        let nb = &b.shapes.iter().find(|x| x.id == ib).unwrap().name;
        assert_eq!(na, nb);
    }
}

#[test]
fn bold_copy_is_html_and_pages_html_pastes_bold() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "Hello"})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("format.bold", &json!({"on": true})).unwrap();
    let v = s.execute("edit.copy", &json!({})).unwrap();
    let html = v["html"].as_str().unwrap();
    assert!(html.contains("<b>"), "{html}");
    assert_eq!(v["text"], "Hello");
    // The same plain words are our own clipboard, so a plainer HTML fragment is not reparsed.
    s.execute("text.select", &json!({"anchor": [0, 5], "caret": [0, 5]})).unwrap();
    s.execute("edit.paste", &json!({"text": "Hello", "html": "<p>Hello</p>"})).unwrap();
    let body = s.doc().unwrap().shape(deckcraft_model::ShapeId(title)).unwrap().text.clone().unwrap();
    assert_eq!(body.text(), "HelloHello");
    assert!(body.paragraphs.iter().flat_map(|p| p.runs.iter()).all(|r| r.props.bold == Some(true)), "{body:?}");
    s.execute("text.select", &json!({"anchor": [0, 10], "caret": [0, 10]})).unwrap();
    let caret = s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(caret["text"], "");
    assert_eq!(caret["html"], "");

    let mut ext = session();
    ext.execute("edit.paste", &json!({"text": "Hello", "html": "<p style=\"font-weight: bold\">Hello</p>"})).unwrap();
    let pasted = ext
        .doc()
        .unwrap()
        .current_slide()
        .unwrap()
        .shapes
        .iter()
        .find(|sh| sh.text.as_ref().is_some_and(|t| t.text() == "Hello"))
        .unwrap()
        .text
        .clone()
        .unwrap();
    assert_eq!(pasted.paragraphs[0].runs[0].props.bold, Some(true), "{pasted:?}");

    let mut mismatched = session();
    mismatched.execute("edit.paste", &json!({"text": "Hi", "html": "<b>Nope</b>"})).unwrap();
    let plain = mismatched
        .doc()
        .unwrap()
        .current_slide()
        .unwrap()
        .shapes
        .iter()
        .find(|sh| sh.text.as_ref().is_some_and(|t| t.text() == "Hi"))
        .unwrap()
        .text
        .clone()
        .unwrap();
    assert_ne!(plain.paragraphs[0].runs[0].props.bold, Some(true));
}

#[test]
fn html_paste_with_a_source_newline_keeps_its_bold() {
    let mut s = session();
    s.execute("edit.paste", &json!({"text": "Hello world", "html": "<p><b>Hello</b>\nworld</p>"})).unwrap();
    let body = s
        .doc()
        .unwrap()
        .current_slide()
        .unwrap()
        .shapes
        .iter()
        .find(|sh| sh.text.as_ref().is_some_and(|t| t.text() == "Hello world"))
        .unwrap()
        .text
        .clone()
        .unwrap();
    assert_eq!(body.paragraphs[0].runs[0].props.bold, Some(true), "{body:?}");
}

#[test]
fn html_paste_keeps_a_blank_nbsp_paragraph_and_the_rich_path() {
    for blank in ["<p>&nbsp;</p>", "<p><o:p>&nbsp;</o:p></p>"] {
        let mut s = session();
        let html = format!("<p><b>A</b></p>{blank}<p>B</p>");
        s.execute("edit.paste", &json!({"text": "A\n\u{a0}\nB", "html": html})).unwrap();
        let body = s
            .doc()
            .unwrap()
            .current_slide()
            .unwrap()
            .shapes
            .iter()
            .find(|sh| sh.text.as_ref().is_some_and(|t| t.paragraphs.len() == 3))
            .unwrap()
            .text
            .clone()
            .unwrap();
        assert_eq!(body.paragraphs[0].runs[0].text, "A", "{html}: {body:?}");
        assert_eq!(body.paragraphs[0].runs[0].props.bold, Some(true), "{html}: {body:?}");
        assert_eq!(body.paragraphs[2].runs[0].text, "B", "{html}: {body:?}");
    }
}

#[test]
fn group_ungroup_roundtrip_positions() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [300, 200, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
    let g = s.execute("arrange.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("shape.move", &json!({"id": g, "dx": 10})).unwrap();
    s.execute("arrange.ungroup", &json!({"ids": [g]})).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": b})).unwrap();
    assert!((v["box"]["x"].as_f64().unwrap() - 310.0).abs() < 1e-6, "{v}");
}

/// A group's own animations go with it when it is ungrouped, as when it is deleted, and effects it
/// triggered join the main sequence. Before, they stayed on the slide for a shape that no longer
/// existed: the slide show still waited for clicks that played nothing.
#[test]
fn ungrouping_drops_the_groups_animations() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [300, 200, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("shape.insert", &json!({"preset": "rect", "rect": [500, 200, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
    let g = s.execute("arrange.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("animation.add", &json!({"effect": "spin", "ids": [g]})).unwrap();
    s.execute("animation.add", &json!({"effect": "fade", "ids": [c]})).unwrap();
    s.execute("animation.timing", &json!({"index": 1, "trigger": g})).unwrap();
    let before = s.execute("animation.get", &json!({})).unwrap();
    s.execute("arrange.ungroup", &json!({"ids": [g]})).unwrap();
    let after = s.execute("animation.get", &json!({})).unwrap();
    let after = after.as_array().unwrap();
    assert!(after.iter().all(|x| x["shape"] != json!(g)), "{after:?}");
    assert!(after.iter().any(|x| x["shape"] == json!(c) && x["trigger"].is_null()), "{after:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("animation.get", &json!({})).unwrap(), before);
}

/// Ungrouping a group inside another group frees its shapes into the outer group, in its place
/// in the outer group's order, drawn where they were, and selects them. Before, arrange.ungroup
/// looked only at the slide's top level: it answered `{ids: []}` and changed nothing.
#[test]
fn ungrouping_a_nested_group_frees_its_shapes_into_the_outer_group() {
    fn rect(s: &mut Session, x: f64, y: f64) -> u64 {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 100, 100]})).unwrap()["id"].as_u64().unwrap()
    }
    let sid = |id: u64| ShapeId(u32::try_from(id).unwrap());
    let sites = |s: &Session, id: u64| {
        let st = s.doc().unwrap();
        connect::sites_of(&st.doc, &st.selection, st.shapes(), sid(id)).unwrap()
    };
    // The outer group moved and stretched; then an inner group turned and flipped, inside an outer
    // group that is turned and moved.
    type Edits<'a> = &'a [(&'a str, Value)];
    let cases: [(Edits<'_>, Edits<'_>); 2] = [
        (&[], &[("shape.move", json!({"dx": 200})), ("shape.resize", json!({"w": 450}))]),
        (
            &[("shape.rotate", json!({"deg": 30})), ("shape.flip", json!({"axis": "horizontal"}))],
            &[("shape.rotate", json!({"deg": 45})), ("shape.move", json!({"dx": 120, "dy": 40}))],
        ),
    ];
    let edit = |s: &mut Session, id: u64, edits: Edits<'_>| {
        for (cmd, p) in edits {
            let mut p = p.clone();
            p["ids"] = json!([id]);
            s.execute(cmd, &p).unwrap();
        }
    };
    for (n, (inner_edits, outer_edits)) in cases.into_iter().enumerate() {
        let mut s = session();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let (a, b, c) = (rect(&mut s, 100.0, 100.0), rect(&mut s, 300.0, 100.0), rect(&mut s, 100.0, 300.0));
        let inner = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
        edit(&mut s, inner, inner_edits);
        let outer = s.execute("arrange.group", &json!({"ids": [inner, c]})).unwrap()["id"].as_u64().unwrap();
        edit(&mut s, outer, outer_edits);
        let before = [sites(&s, a), sites(&s, b), sites(&s, c)];
        let r = s.execute("arrange.ungroup", &json!({"ids": [inner]})).unwrap();
        assert_eq!(r["ids"], json!([a, b]), "case {n}");
        assert_eq!(s.doc().unwrap().selection.shapes, [sid(a), sid(b)]);
        let st = s.doc().unwrap();
        let order: Vec<ShapeId> = deckcraft_model::find_shape(st.shapes(), sid(outer)).unwrap().children().iter().map(|x| x.id).collect();
        assert_eq!(order, [sid(a), sid(b), sid(c)], "case {n}");
        for (id, was) in [a, b, c].into_iter().zip(before) {
            let now = sites(&s, id);
            assert_eq!(was.len(), now.len(), "case {n}: shape {id}");
            assert!(was.iter().zip(&now).all(|(p, q)| (*p - *q).hypot() < 1e-6), "case {n}: shape {id} moved from {was:?} to {now:?}");
        }
    }
    // Two named groups, one inside the other, inside a third: the shapes of both go to the third,
    // each listed once.
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let (a, b, c, d) = (rect(&mut s, 100.0, 100.0), rect(&mut s, 300.0, 100.0), rect(&mut s, 100.0, 300.0), rect(&mut s, 300.0, 300.0));
    let inner = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
    let middle = s.execute("arrange.group", &json!({"ids": [inner, c]})).unwrap()["id"].as_u64().unwrap();
    let outer = s.execute("arrange.group", &json!({"ids": [middle, d]})).unwrap()["id"].as_u64().unwrap();
    s.execute("shape.resize", &json!({"ids": [outer], "w": 600})).unwrap();
    let before = [a, b, c, d].map(|id| sites(&s, id));
    let r = s.execute("arrange.ungroup", &json!({"ids": [inner, middle]})).unwrap();
    assert_eq!(r["ids"], json!([a, b, c]));
    assert_eq!(s.doc().unwrap().selection.shapes, [sid(a), sid(b), sid(c)]);
    let st = s.doc().unwrap();
    let order: Vec<ShapeId> = deckcraft_model::find_shape(st.shapes(), sid(outer)).unwrap().children().iter().map(|x| x.id).collect();
    assert_eq!(order, [sid(a), sid(b), sid(c), sid(d)]);
    for (id, was) in [a, b, c, d].into_iter().zip(before) {
        let now = sites(&s, id);
        assert_eq!(was.len(), now.len(), "shape {id}");
        assert!(was.iter().zip(&now).all(|(p, q)| (*p - *q).hypot() < 1e-6), "shape {id} moved from {was:?} to {now:?}");
    }
}

/// Ungrouping nested groups in one call returns each freed shape once, whatever order the groups
/// are named in. Before, a group freed into a group that the same call freed next was listed twice
/// and replaced once, so the call returned the id of a group that no longer existed.
#[test]
fn ungrouping_nested_groups_in_any_order_returns_only_freed_shapes() {
    fn rect(s: &mut Session, x: f64, y: f64) -> u64 {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 100, 100]})).unwrap()["id"].as_u64().unwrap()
    }
    fn group(s: &mut Session, ids: [u64; 2]) -> u64 {
        s.execute("arrange.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap()
    }
    let sid = |id: u64| ShapeId(u32::try_from(id).unwrap());
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let [a, b, c, d, e] = [(100.0, 100.0), (300.0, 100.0), (100.0, 300.0), (300.0, 300.0), (500.0, 300.0)].map(|(x, y)| rect(&mut s, x, y));
    let inner = group(&mut s, [a, b]);
    let middle = group(&mut s, [inner, c]);
    let upper = group(&mut s, [middle, d]);
    let outer = group(&mut s, [upper, e]);
    let r = s.execute("arrange.ungroup", &json!({"ids": [middle, upper, inner]})).unwrap();
    assert_eq!(r["ids"], json!([a, b, c, d]));
    assert_eq!(s.doc().unwrap().selection.shapes, [sid(a), sid(b), sid(c), sid(d)]);
    let st = s.doc().unwrap();
    let order: Vec<ShapeId> = deckcraft_model::find_shape(st.shapes(), sid(outer)).unwrap().children().iter().map(|x| x.id).collect();
    assert_eq!(order, [sid(a), sid(b), sid(c), sid(d), sid(e)]);
}

/// Ungrouping a top-level group and a group inside it in one call frees the shapes of both onto
/// the slide, in the top-level group's place and drawn where they were, whichever is named first.
#[test]
fn ungrouping_a_top_level_group_with_a_group_inside_it_frees_both() {
    fn rect(s: &mut Session, x: f64, y: f64) -> u64 {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 100, 100]})).unwrap()["id"].as_u64().unwrap()
    }
    fn group(s: &mut Session, ids: [u64; 2]) -> u64 {
        s.execute("arrange.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap()
    }
    let sid = |id: u64| ShapeId(u32::try_from(id).unwrap());
    let sites = |s: &Session, id: u64| {
        let st = s.doc().unwrap();
        connect::sites_of(&st.doc, &st.selection, st.shapes(), sid(id)).unwrap()
    };
    let roots = |s: &Session| -> Vec<ShapeId> { s.doc().unwrap().shapes().iter().map(|x| x.id).collect() };
    for outer_first in [true, false] {
        let mut s = session();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let [a, b, c, z] = [(100.0, 100.0), (300.0, 100.0), (100.0, 300.0), (500.0, 500.0)].map(|(x, y)| rect(&mut s, x, y));
        let inner = group(&mut s, [a, b]);
        let outer = group(&mut s, [inner, c]);
        s.execute("shape.resize", &json!({"ids": [outer], "w": 600})).unwrap();
        let before = [a, b, c].map(|id| sites(&s, id));
        let freed = [sid(a), sid(b), sid(c)];
        let mut expected = vec![];
        for x in roots(&s) {
            if x == sid(outer) {
                expected.extend(freed);
            } else {
                expected.push(x);
            }
        }
        assert!(expected.contains(&sid(z)));
        let ids = if outer_first { [outer, inner] } else { [inner, outer] };
        let r = s.execute("arrange.ungroup", &json!({"ids": ids})).unwrap();
        assert_eq!(r["ids"], json!([a, b, c]), "{ids:?}");
        assert_eq!(s.doc().unwrap().selection.shapes, freed, "{ids:?}");
        assert_eq!(roots(&s), expected, "{ids:?}");
        for (id, was) in [a, b, c].into_iter().zip(before) {
            let now = sites(&s, id);
            assert_eq!(was.len(), now.len(), "{ids:?}: shape {id}");
            assert!(was.iter().zip(&now).all(|(p, q)| (*p - *q).hypot() < 1e-6), "{ids:?}: shape {id} moved from {was:?} to {now:?}");
        }
    }
}

/// Grouping a group again and again stops at `MAX_GROUP_DEPTH`: past about 39 levels a saved
/// .deckcraft file no longer opens, and past 64 commands such as format.languageAll miss the text.
#[test]
fn groups_nest_only_as_deep_as_a_saved_file_reopens() {
    std::thread::Builder::new()
        .name("groups_nest_only_as_deep_as_a_saved_file_reopens".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(groups_nest_only_as_deep_as_a_saved_file_reopens_on_large_stack)
        .expect("spawn the deep nesting regression with enough stack")
        .join()
        .expect("the deep nesting regression passes");
}

fn groups_nest_only_as_deep_as_a_saved_file_reopens_on_large_stack() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    // A table (deeper in the file than a text box) at the bottom of the nesting.
    let mut g = s.execute("insert.table", &json!({"rows": 2, "cols": 2})).unwrap()["id"].as_u64().unwrap();
    for _ in 0..cmd::arrange::MAX_GROUP_DEPTH {
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 20, 20], "text": "deep"})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [g, r]})).unwrap();
        g = s.execute("arrange.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    }
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 20, 20]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [g, r]})).unwrap();
    let before = s.doc().unwrap().revision;
    let err = s.execute("arrange.group", &json!({})).unwrap_err().to_string();
    assert!(err.contains(&format!("nested at most {}", cmd::arrange::MAX_GROUP_DEPTH)), "{err}");
    assert_eq!(s.doc().unwrap().revision, before, "a refused group leaves the slide as it was");
    // The deepest deck the command allows saves and opens again.
    let bytes = deckcraft_format::save(&s.doc().unwrap().doc).unwrap();
    let back = deckcraft_format::load(&bytes).unwrap();
    let depth = |shapes: &[deckcraft_model::Shape]| {
        let mut d = 0;
        deckcraft_model::walk(shapes, &mut |sh, depth| d = d.max(depth + usize::from(sh.is_group())));
        d
    };
    assert_eq!(depth(&back.slides.last().unwrap().shapes), cmd::arrange::MAX_GROUP_DEPTH);
}

#[test]
fn align_and_distribute() {
    let mut s = session();
    let mut ids = vec![];
    for (x, y) in [(10.0, 10.0), (200.0, 50.0), (500.0, 90.0)] {
        ids.push(s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 40, 40]})).unwrap()["id"].as_u64().unwrap());
    }
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    s.execute("arrange.align", &json!({"edge": "top"})).unwrap();
    s.execute("arrange.distribute", &json!({"dir": "horizontal"})).unwrap();
    let ys: Vec<f64> = ids.iter().map(|i| s.execute("shape.inspect", &json!({"id": i})).unwrap()["box"]["y"].as_f64().unwrap()).collect();
    assert!(ys.iter().all(|y| (*y - 10.0).abs() < 1e-6));
    let x1 = s.execute("shape.inspect", &json!({"id": ids[1]})).unwrap()["box"]["x"].as_f64().unwrap();
    assert!((x1 - 255.0).abs() < 1e-6, "{x1}");
}

#[test]
fn distribute_wide_middle_stays_in_selection_bounds() {
    let mut s = session();
    let mut ids = vec![];
    for (x, w) in [(0.0, 10.0), (20.0, 100.0), (30.0, 10.0)] {
        ids.push(s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 10, w, 10]})).unwrap()["id"].as_u64().unwrap());
    }
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    s.execute("arrange.distribute", &json!({"dir": "horizontal", "to": "selection"})).unwrap();
    let xs: Vec<f64> = ids.iter().map(|i| s.execute("shape.inspect", &json!({"id": i})).unwrap()["box"]["x"].as_f64().unwrap()).collect();
    assert!(xs.iter().all(|x| (*x - [0.0, 10.0, 110.0][xs.iter().position(|y| y == x).unwrap()]).abs() < 1e-6), "{xs:?}");
}

/// An `edge`, `dir` or `to` that the commands do not name, or no `edge` at all, is refused with
/// the accepted values. Before, such a call reported its shapes as edited and moved nothing,
/// aligned to the selection, or fell back to the left edge or to horizontal.
#[test]
fn align_and_distribute_refuse_values_they_do_not_name() {
    let mut s = session();
    let mut ids = vec![];
    for (x, y) in [(10.0, 10.0), (200.0, 50.0), (500.0, 200.0)] {
        ids.push(s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 40, 40]})).unwrap()["id"].as_u64().unwrap());
    }
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    let before = s.doc().unwrap().revision;
    let edges = "`edge` must be left, center, right, top, middle or bottom";
    let dirs = "`dir` must be horizontal or vertical";
    let tos = "`to` must be slide or selection";
    for (cmd, params, want) in [
        ("arrange.align", json!({"edge": "centre"}), edges),
        ("arrange.align", json!({"edge": "Left"}), edges),
        ("arrange.align", json!({"edge": "hcenter"}), edges),
        ("arrange.align", json!({}), edges),
        ("arrange.align", json!({"ids": [ids[0]], "edge": "left", "to": "Slide"}), tos),
        ("arrange.distribute", json!({"dir": "Vertical"}), dirs),
        ("arrange.distribute", json!({"dir": "columns"}), dirs),
        ("arrange.distribute", json!({"dir": "v"}), dirs),
        ("arrange.distribute", json!({"dir": "vertical", "to": "page"}), tos),
    ] {
        let err = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(err.contains(want), "{cmd} {params}: {err}");
    }
    assert_eq!(s.doc().unwrap().revision, before, "a refused call leaves the slide as it was");
    let pos = |s: &mut Session, id: u64, k: &str| s.execute("shape.inspect", &json!({"id": id})).unwrap()["box"][k].as_f64().unwrap();
    s.execute("arrange.align", &json!({"ids": [ids[1]], "edge": "left", "to": "slide"})).unwrap();
    assert!(pos(&mut s, ids[1], "x").abs() < 1e-6);
    // Within the selection's span, 10..240: 120 pt of shapes leaves two 55 pt gaps.
    s.execute("arrange.distribute", &json!({"ids": ids, "dir": "vertical", "to": "selection"})).unwrap();
    assert!((pos(&mut s, ids[1], "y") - 105.0).abs() < 1e-6);
}

/// A `dir` or `to` that is present but is not a string (null, a number, a bool, an object or an
/// array) is refused with the accepted values, and the shapes and the revision stay as they were.
/// Before, such a value counted as left out: `dir` meant horizontal and `to` each command's
/// default, so the call moved the selected shapes.
#[test]
fn align_and_distribute_refuse_dir_and_to_that_are_not_strings() {
    let dirs = "`dir` must be horizontal or vertical";
    let tos = "`to` must be slide or selection";
    let mut failures = vec![];
    for v in [json!(null), json!(123), json!(false), json!({}), json!([])] {
        for (cmd, params, want) in [
            ("arrange.distribute", json!({"dir": v.clone()}), dirs),
            ("arrange.distribute", json!({"dir": "horizontal", "to": v.clone()}), tos),
            ("arrange.align", json!({"edge": "left", "to": v.clone()}), tos),
        ] {
            let mut s = session();
            let mut ids = vec![];
            for (x, y) in [(10.0, 10.0), (200.0, 50.0), (500.0, 200.0)] {
                ids.push(s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, y, 40, 40]})).unwrap()["id"].as_u64().unwrap());
            }
            s.execute("edit.select", &json!({"ids": ids})).unwrap();
            let boxes = |s: &mut Session| -> Vec<Value> {
                ids.iter().map(|id| s.execute("shape.inspect", &json!({"id": id})).unwrap()["box"].clone()).collect()
            };
            let (rev, before) = (s.doc().unwrap().revision, boxes(&mut s));
            match s.execute(cmd, &params) {
                Ok(_) => failures.push(format!("{cmd} {params}: accepted")),
                Err(e) if !e.to_string().contains(want) => failures.push(format!("{cmd} {params}: {e}")),
                Err(_) => {}
            }
            if s.doc().unwrap().revision != rev || boxes(&mut s) != before {
                failures.push(format!("{cmd} {params}: moved the shapes"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn pointer_draw_move_resize() {
    let mut s = session();
    s.set_tool(ToolKind::Shape { preset: "rect".into() });
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    s.pointer(ev(PointerKind::Down, 100.0, 100.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 200.0, 180.0)).unwrap();
    let r = s.pointer(ev(PointerKind::Up, 200.0, 180.0)).unwrap();
    let id = r["id"].as_u64().unwrap();
    assert_eq!(s.tool.kind, ToolKind::Select);
    // Move by dragging the middle.
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    s.pointer(ev(PointerKind::Down, 150.0, 140.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 170.0, 150.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 170.0, 150.0)).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert_eq!(v["box"]["x"], 120.0);
    assert_eq!(v["box"]["y"], 110.0);
    // One undo step per gesture.
    s.execute("edit.undo", &json!({})).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert_eq!(v["box"]["x"], 100.0);
    // Resize from the SE handle.
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.pointer(ev(PointerKind::Down, 200.0, 180.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 250.0, 200.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 250.0, 200.0)).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert_eq!(v["box"]["w"], 150.0);
}

/// A cancelled press (Escape over it, a lost capture) abandons its drag: a line being drawn is not inserted and leaves
/// no preview, and a resize is put back, neither adding an undo step.
#[test]
fn a_cancelled_drag_inserts_nothing_and_puts_a_resize_back() {
    let mut s = session();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    let shapes = |s: &Session| s.doc().unwrap().shapes().len();
    let (before, undo) = (shapes(&s), s.doc().unwrap().history.undo.len());
    s.set_tool(ToolKind::Shape { preset: "line".into() });
    s.pointer(ev(PointerKind::Down, 100.0, 100.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 300.0, 200.0)).unwrap();
    assert!(s.tool.preview.is_some(), "the line shows its preview while drawn");
    s.cancel_drag();
    assert!(s.tool.preview.is_none() && !s.tool.dragging(), "the cancelled line leaves no preview");
    assert_eq!(shapes(&s), before, "the cancelled line is not inserted");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "and adds no undo step");

    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 100.0, 80.0]})).unwrap()["id"].as_u64().unwrap();
    s.set_tool(ToolKind::Select);
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.pointer(ev(PointerKind::Down, 200.0, 180.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 250.0, 200.0)).unwrap();
    let width = |s: &mut Session| s.execute("shape.inspect", &json!({"id": id})).unwrap()["box"]["w"].as_f64().unwrap();
    let resized = width(&mut s);
    s.cancel_drag();
    assert!(width(&mut s) < resized, "the cancelled resize is put back");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "and adds no undo step");
}

/// Escape cancels a live shape move, even if more pointer events arrive before the next press.
#[test]
fn escape_cancels_shape_move_without_committing_or_deselecting() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 80]})).unwrap()["id"].as_u64().unwrap();
    s.set_tool(ToolKind::Select);
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    let bounds = |s: &mut Session| s.execute("shape.inspect", &json!({"id": id})).unwrap()["box"].clone();
    let (before, selection, undo) = (bounds(&mut s), s.doc().unwrap().selection.shapes.clone(), s.doc().unwrap().history.undo.len());

    s.pointer(ev(PointerKind::Down, 150.0, 140.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 180.0, 155.0)).unwrap();
    assert_ne!(bounds(&mut s), before, "the move is live");
    assert_eq!(s.key("Escape", Mods::default()).unwrap()["handled"], true);
    assert_eq!(bounds(&mut s), before);
    assert_eq!(s.doc().unwrap().selection.shapes, selection);
    assert!(!s.tool.dragging());
    s.pointer(ev(PointerKind::Drag, 200.0, 165.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 200.0, 165.0)).unwrap();
    assert_eq!(bounds(&mut s), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    s.pointer(ev(PointerKind::Down, 150.0, 140.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 180.0, 155.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 180.0, 155.0)).unwrap();
    assert_ne!(bounds(&mut s), before, "the next move commits normally");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(bounds(&mut s), before);
}

/// Cancelling a connector endpoint also clears its live connection-site previews.
#[test]
fn escape_clears_line_end_sites_without_changing_attachments() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("shape.insert", &json!({"preset": "rect", "rect": [700, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let line = s.execute("shape.connect", &json!({"from": a, "to": b, "preset": "straightConnector1"})).unwrap()["id"].as_u64().unwrap();
    s.set_tool(ToolKind::Select);
    s.execute("edit.select", &json!({"ids": [line]})).unwrap();
    let (_, end) = line_ends(&s, line);
    let (doc, selection, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.shapes.clone(), s.doc().unwrap().history.undo.len());
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 4.0, pressure: None };
    s.pointer(ev(PointerKind::Down, end.x, end.y)).unwrap();
    s.pointer(ev(PointerKind::Drag, 700.0, 150.0)).unwrap();
    assert!(!s.tool.sites.is_empty(), "the target's sites are visible");
    assert!(s.tool.glue.is_some(), "the endpoint snaps to the target");
    assert!(!std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "the endpoint moved");
    assert_eq!(s.key("Escape", Mods::default()).unwrap()["handled"], true);
    assert!(s.tool.sites.is_empty() && s.tool.glue.is_none(), "previews disappear immediately");
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "geometry and attachments are restored");
    assert_eq!(s.doc().unwrap().selection.shapes, selection);
    s.pointer(ev(PointerKind::Drag, 720.0, 150.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 720.0, 150.0)).unwrap();
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "late release does not commit");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    s.pointer(ev(PointerKind::Down, end.x, end.y)).unwrap();
    s.pointer(ev(PointerKind::Drag, 700.0, 150.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 700.0, 150.0)).unwrap();
    let sh = s.doc().unwrap().shape(ShapeId(line as u32)).unwrap();
    assert!(
        matches!(sh.kind, deckcraft_model::ShapeKind::Connector { start: Some((id, _)), end: Some((to, _)) } if id.0 as u64 == a && to.0 as u64 == c)
    );
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert!(s.tool.sites.is_empty() && s.tool.glue.is_none());

    s.set_tool(ToolKind::Shape { preset: "straightConnector1".into() });
    s.pointer(ev(PointerKind::Move, 700.0, 150.0)).unwrap();
    assert!(!s.tool.sites.is_empty() && s.tool.glue.is_some(), "ordinary hover still shows sites");
    s.cancel_drag();
    assert!(!s.tool.sites.is_empty() && s.tool.glue.is_some(), "idle cancellation preserves hover");
}

/// Resize uses the same rollback, while Escape without a drag still leaves the selection.
#[test]
fn escape_cancels_resize_but_keeps_ordinary_escape_behavior() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 80]})).unwrap()["id"].as_u64().unwrap();
    s.set_tool(ToolKind::Select);
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    let bounds = |s: &mut Session| s.execute("shape.inspect", &json!({"id": id})).unwrap()["box"].clone();
    let (before, selection, undo) = (bounds(&mut s), s.doc().unwrap().selection.shapes.clone(), s.doc().unwrap().history.undo.len());
    s.pointer(ev(PointerKind::Down, 200.0, 180.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 250.0, 200.0)).unwrap();
    assert_ne!(bounds(&mut s), before);
    assert_eq!(s.key("Esc", Mods::default()).unwrap()["handled"], true);
    s.pointer(ev(PointerKind::Up, 250.0, 200.0)).unwrap();
    assert_eq!(bounds(&mut s), before);
    assert_eq!(s.doc().unwrap().selection.shapes, selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.key("Escape", Mods::default()).unwrap();
    assert!(s.doc().unwrap().selection.shapes.is_empty());

    s.execute("text.edit", &json!({"id": id})).unwrap();
    assert!(s.doc().unwrap().selection.text.is_some());
    s.key("Escape", Mods::default()).unwrap();
    assert!(s.doc().unwrap().selection.text.is_none(), "Escape still exits text editing");
}

/// Escape cancels a live shape or line creation drag without inserting, deselecting, or adding an undo step.
#[test]
fn escape_cancels_shape_creation_drag_without_inserting_or_deselecting() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 80]})).unwrap()["id"].as_u64().unwrap();
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    let (before, selection, undo) = (s.doc().unwrap().shapes().len(), s.doc().unwrap().selection.shapes.clone(), s.doc().unwrap().history.undo.len());

    let rect_tool = ToolKind::Shape { preset: "rect".into() };
    s.set_tool(rect_tool.clone());
    s.pointer(ev(PointerKind::Down, 260.0, 100.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 380.0, 190.0)).unwrap();
    assert!(s.tool.preview.is_some() && s.tool.dragging(), "the shape shows its preview while drawn");
    assert_eq!(s.key("Escape", Mods::default()).unwrap()["handled"], true);
    assert!(s.tool.preview.is_none() && !s.tool.dragging(), "the cancelled shape leaves no preview");
    assert!(s.tool.guides.is_empty() && s.tool.sites.is_empty() && s.tool.glue.is_none());
    assert_eq!(s.tool.kind, rect_tool, "cancelling keeps the active tool, matching GUI cancel");
    assert_eq!(s.doc().unwrap().shapes().len(), before);
    assert_eq!(s.doc().unwrap().selection.shapes, selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.pointer(ev(PointerKind::Drag, 420.0, 210.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 420.0, 210.0)).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before, "late release inserts nothing");
    assert_eq!(s.doc().unwrap().selection.shapes, selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    s.pointer(ev(PointerKind::Down, 260.0, 100.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 380.0, 190.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 380.0, 190.0)).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before + 1, "the next draw inserts normally");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    let (before, undo) = (s.doc().unwrap().shapes().len(), s.doc().unwrap().history.undo.len());
    s.set_tool(ToolKind::Shape { preset: "line".into() });
    s.pointer(ev(PointerKind::Down, 400.0, 100.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 520.0, 160.0)).unwrap();
    assert!(s.tool.preview.is_some());
    assert_eq!(s.key("Esc", Mods::default()).unwrap()["handled"], true);
    assert!(s.tool.preview.is_none() && !s.tool.dragging());
    s.pointer(ev(PointerKind::Up, 520.0, 160.0)).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before, "a cancelled line drag inserts no line");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    s.pointer(ev(PointerKind::Down, 400.0, 200.0)).unwrap();
    assert!(s.tool.dragging());
    assert_eq!(s.key("Escape", Mods::default()).unwrap()["handled"], true);
    assert!(!s.tool.dragging());
    s.pointer(ev(PointerKind::Up, 400.0, 200.0)).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before, "cancelling before moving inserts no default shape");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A cancelled move takes its smart guides with it: none is left on the slide for the next tool's gesture.
#[test]
fn a_cancelled_move_leaves_no_smart_guide() {
    let mut s = session();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 100.0, 80.0]})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [400.0, 300.0, 100.0, 80.0]})).unwrap()["id"].as_u64().unwrap();
    s.set_tool(ToolKind::Select);
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.pointer(ev(PointerKind::Down, 450.0, 340.0)).unwrap();
    // Level with the first rectangle's top.
    s.pointer(ev(PointerKind::Drag, 450.0, 142.0)).unwrap();
    assert!(!s.tool.guides.is_empty(), "the moved shape shows a smart guide");
    s.cancel_drag();
    assert!(s.tool.guides.is_empty(), "the cancelled move leaves no guide");
}

#[test]
fn click_into_placeholder_starts_editing() {
    let mut s = session();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    s.pointer(ev(PointerKind::Down, 480.0, 200.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 480.0, 200.0)).unwrap();
    assert!(s.doc().unwrap().selection.text.is_some());
    s.execute("text.insert", &json!({"text": "Typed"})).unwrap();
    assert_eq!(s.doc().unwrap().current_slide().unwrap().title(), "Typed");
}

#[test]
fn sample_deck_builds_and_renders() {
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.slides.len() >= 8);
    assert!(st.doc.validate().is_empty());
    assert!(!st.is_dirty());
    for i in 0..st.doc.slides.len() {
        let img = deckcraft_render::render_slide(&st.doc, i, &deckcraft_render::RenderOpts { scale: 0.2, ..Default::default() });
        assert_eq!(img.width, 192);
    }
    let v = s.execute("document.inspect", &json!({})).unwrap();
    assert!(v["slides"].as_array().unwrap().len() >= 8);
}

#[test]
fn writable_format_for_path_rejects_formats_deckcraft_does_not_write() {
    use crate::cmd::file::writable_format_for_path as f;
    assert_eq!(f("a.deckcraft"), Some("deckcraft"));
    assert_eq!(f("dir/A.PPTX"), Some("pptx"));
    assert_eq!(f("a.pdf"), Some("pdf"));
    assert_eq!(f("a.jpg"), Some("jpeg"));
    assert_eq!(f("a.txt"), Some("txt"));
    assert_eq!(f("a.md"), Some("outline"));
    assert_eq!(f("a.gif"), Some("gif"));
    for path in ["a.odp", "a.bmp", "a.svg", "a.outline", "a", "dir.v2/a"] {
        assert_eq!(f(path), None, "{path}");
    }
}

#[test]
fn txt_export_uses_crlf_even_with_explicit_outline() {
    let dir = std::env::temp_dir().join(format!("deckcraft-txt-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("outline.txt").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path, "format": "outline"})).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("\r\n"), "TXT must use CRLF: {text:?}");
    assert!(!text.replace("\r\n", "").contains('\n'), "no bare LF: {text:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn md_export_keeps_lf() {
    let dir = std::env::temp_dir().join(format!("deckcraft-md-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("outline.md").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path, "format": "outline"})).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(2).any(|w| w == b"\r\n"), "Markdown must stay LF");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn txt_outline_export_round_trips_two_slides() {
    let mut p = deckcraft_model::defaults::new_presentation(None);
    p.slides.clear();
    let n = deckcraft_format::outline_to_slides(&mut p, "Alpha heading\n\tFirst body\nBeta heading\n\tSecond body\n");
    assert_eq!(n, 2);
    let bytes = crate::cmd::file::save_bytes(&p, "txt").unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("\r\n"), "{text:?}");
    assert!(!text.contains("\r\r\n"), "a CRLF input must not double the CR: {text:?}");

    let mut q = deckcraft_model::defaults::new_presentation(None);
    q.slides.clear();
    assert_eq!(deckcraft_format::outline_to_slides(&mut q, &text), 2);
    assert_eq!(q.slides[0].title(), "Alpha heading");
    assert_eq!(q.slides[1].title(), "Beta heading");
    let bodies: Vec<String> =
        q.slides.iter().map(|s| s.shapes.iter().filter_map(|sh| sh.text.as_ref()).map(|t| t.text()).collect::<Vec<_>>().join(" ")).collect();
    assert!(bodies[0].contains("First body"), "{:?}", bodies[0]);
    assert!(bodies[1].contains("Second body"), "{:?}", bodies[1]);
}

#[test]
fn txt_export_does_not_double_existing_crlf() {
    let text = String::from_utf8(crate::cmd::file::outline_txt_bytes("Alpha\r\nBeta\r\n")).unwrap();
    assert_eq!(text, "Alpha\r\nBeta\r\n");
    assert!(!text.contains("\r\r\n"), "{text:?}");
}

#[test]
fn txt_export_replaces_a_lone_cr_with_a_space() {
    // A `.txt` import can leave a lone CR inside a body paragraph (`str::lines` splits on LF only).
    let mut p = deckcraft_model::defaults::new_presentation(None);
    p.slides.clear();
    assert_eq!(deckcraft_format::outline_to_slides(&mut p, "Title\n\tGamma\rDelta\n"), 1);
    let text = String::from_utf8(crate::cmd::file::save_bytes(&p, "txt").unwrap()).unwrap();
    assert!(!text.replace("\r\n", "").contains('\r'), "a bare CR is a line terminator: {text:?}");
    assert!(text.contains("\tGamma Delta\r\n"), "{text:?}");

    // The paragraph must stay one line: the CR is not turned into a second outline line.
    let mut q = deckcraft_model::defaults::new_presentation(None);
    q.slides.clear();
    assert_eq!(deckcraft_format::outline_to_slides(&mut q, &text), 1);
    assert_eq!(q.slides[0].title(), "Title");
    let body: String = q.slides[0].shapes.iter().filter_map(|sh| sh.text.as_ref()).map(|t| t.text()).collect::<Vec<_>>().join(" ");
    assert!(body.contains("Gamma Delta"), "{body:?}");
}

#[test]
fn txt_export_with_inferred_format_uses_crlf() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-txt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("outline.txt").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path})).unwrap();
    let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
    assert!(text.contains("\r\n"), "TXT must use CRLF");
    assert!(!text.replace("\r\n", "").contains('\n'), "no bare LF");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_and_reopen_native() {
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let bytes = s.execute("file.saveBytes", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
    let n = s.doc().unwrap().doc.slides.len();
    s.execute("file.openBytes", &json!({"name": "x.deckcraft", "data": bytes})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), n);
    assert_eq!(s.documents().len(), 2);
}

#[test]
fn every_command_survives_empty_and_hostile_params() {
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    s.execute("edit.select", &json!({"ids": [s.doc().unwrap().current_slide().unwrap().shapes[0].id.0]})).unwrap();
    let ids: Vec<&str> = command_specs()
        .iter()
        .map(|c| c.id)
        .filter(|id| !matches!(*id, "file.close" | "file.open" | "file.save" | "file.saveAs" | "file.export" | "file.saveTemplate"))
        .collect();
    for p in [
        json!({}),
        json!(null),
        json!([1, 2]),
        json!({"index": 99999, "ids": [999999], "id": -1, "text": "x", "rect": "bad", "color": 5, "size": 1e308}),
    ] {
        for id in &ids {
            let _ = s.execute(id, &p);
        }
    }
    assert!(s.active().is_some());
    for d in s.documents() {
        assert!(d.doc.validate().is_empty(), "{:?}", d.doc.validate());
    }
}

#[test]
fn base64_roundtrip() {
    for data in [vec![], vec![0u8], vec![1, 2], vec![1, 2, 3], (0..=255u8).collect::<Vec<_>>()] {
        assert_eq!(cmd::base64_decode(&cmd::base64_encode(&data)).unwrap(), data);
    }
    assert!(cmd::base64_decode("!!").is_none());
}

#[test]
fn new_slide_body_tabs_match_text_set() {
    let body = "Install from DMG\nLaunch app\n\tCheck signing\n\t\tDeep\nBuild a deck";
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Test Plan", "body": body})).unwrap();
    let levels = |s: &Session| {
        let slide = s.doc().unwrap().current_slide().unwrap();
        let sh = slide.shapes.iter().find(|x| x.ph_type() == Some(deckcraft_model::PhType::Obj)).unwrap();
        let rows: Vec<(u8, String)> = sh.text.as_ref().unwrap().paragraphs.iter().map(|p| (p.level, p.text())).collect();
        (sh.id.0, rows)
    };
    let (id, from_new) = levels(&s);
    assert_eq!(
        from_new,
        vec![
            (0, "Install from DMG".to_string()),
            (0, "Launch app".to_string()),
            (1, "Check signing".to_string()),
            (2, "Deep".to_string()),
            (0, "Build a deck".to_string()),
        ]
    );
    s.execute("text.set", &json!({"id": id, "text": body})).unwrap();
    assert_eq!(levels(&s).1, from_new);
    s.execute("text.set", &json!({"id": id, "text": "\t\t\t\t\t\t\t\t\tCapped"})).unwrap();
    assert_eq!(levels(&s).1, vec![(8, "Capped".to_string())]);
}

#[test]
fn layout_change_keeps_text() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "T", "body": "B"})).unwrap();
    s.execute("slide.layout", &json!({"layout": "twoContent"})).unwrap();
    let v = s.execute("slide.inspect", &json!({})).unwrap();
    let texts: Vec<String> = v["shapes"].as_array().unwrap().iter().filter_map(|x| x["text"].as_str().map(String::from)).collect();
    assert!(texts.contains(&"T".to_string()) && texts.contains(&"B".to_string()), "{v}");
    assert_eq!(v["layout"], "Two Content");
}

#[test]
fn themes_and_slide_size() {
    let mut s = session();
    s.execute("design.theme", &json!({"name": "Ember"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.masters[0].theme.name, "Ember");
    s.execute("design.slideSize", &json!({"preset": "standard"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slide_size.width, 720.0);
    s.execute("design.slideSize", &json!({"preset": "widescreen", "orientation": "portrait"})).unwrap();
    assert_eq!((s.doc().unwrap().doc.slide_size.width, s.doc().unwrap().doc.slide_size.height), (540.0, 960.0));
    s.execute("design.slideSize", &json!({"w": 540.0, "h": 960.0, "orientation": "landscape"})).unwrap();
    assert_eq!((s.doc().unwrap().doc.slide_size.width, s.doc().unwrap().doc.slide_size.height), (960.0, 540.0));
    assert!(s.execute("design.slideSize", &json!({"preset": "standard", "orientation": "sideways"})).is_err());
    s.execute("design.headerFooter", &json!({"slideNumber": true, "footer": true, "footerText": "Hello"})).unwrap();
    let v = s.execute("slide.inspect", &json!({})).unwrap();
    assert!(v["shapes"].as_array().unwrap().iter().any(|x| x["placeholder"] == "sldNum"));
}

fn line_ends(s: &Session, id: u64) -> (deckcraft_geom::Point, deckcraft_geom::Point) {
    let st = s.doc().unwrap();
    let sh = st.shape(deckcraft_model::ShapeId(id as u32)).unwrap();
    connect::endpoints(&cmd::xfrm_of(&st.doc, &st.selection, sh))
}

#[test]
fn connectors_follow_glued_shapes() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 300, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("shape.connect", &json!({"from": a, "to": b, "preset": "bentConnector3"})).unwrap();
    let c = r["id"].as_u64().unwrap();
    let (p0, p1) = line_ends(&s, c);
    // Closest pair: right side of A → left side of B... or bottom/top; either way on the boxes.
    let sites_a: Vec<Vec<f64>> = serde_json::from_value(s.execute("shape.sites", &json!({"id": a})).unwrap()).unwrap();
    assert!(sites_a.iter().any(|q| (q[0] - p0.x).abs() < 1e-6 && (q[1] - p0.y).abs() < 1e-6));
    // Move B: the connector's end follows, its start stays.
    s.execute("edit.select", &json!({"ids": [b]})).unwrap();
    s.execute("shape.move", &json!({"dx": 50, "dy": 20})).unwrap();
    let (q0, q1) = line_ends(&s, c);
    assert!((q0 - p0).hypot() < 1e-6);
    assert!(((q1 - p1) - deckcraft_geom::Vec2::new(50.0, 20.0)).hypot() < 1e-6, "{p1:?} → {q1:?}");
    // Undo puts both back in one step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((line_ends(&s, c).1 - p1).hypot() < 1e-6);
    // Deleting a glued shape unglues that end and leaves the line where it was.
    s.execute("edit.select", &json!({"ids": [a]})).unwrap();
    s.execute("edit.delete", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let sh = st.shape(deckcraft_model::ShapeId(c as u32)).unwrap();
    assert!(matches!(sh.kind, deckcraft_model::ShapeKind::Connector { start: None, end: Some(_) }));
}

#[test]
fn glued_bent_connector_turns_off_vertical_sites_and_survives_pptx_reopen() {
    use deckcraft_geom::{PathEl, Point};
    use deckcraft_model::{Shape, ShapeKind};

    let close = |point: Point, expected: Point| assert!((point - expected).hypot() < 1e-6, "{point:?} versus {expected:?}");
    let route = |shape: &Shape, start: Point, end: Point, vertical: bool| {
        let x = shape.xfrm.unwrap();
        let affine = x.affine();
        let geo = deckcraft_render::shape_geometry(shape, x.w, x.h);
        let points: Vec<_> = geo.paths[0]
            .path
            .elements()
            .iter()
            .map(|el| match el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => affine * *p,
                other => panic!("unexpected elbow path: {other:?}"),
            })
            .collect();
        let [first, bend1, bend2, last] = points.as_slice() else { panic!("expected a three-leg elbow: {points:?}") };
        close(*first, start);
        close(*last, end);
        let mid = start + (end - start) * 0.5;
        if vertical {
            close(*bend1, Point::new(start.x, mid.y));
            close(*bend2, Point::new(end.x, mid.y));
        } else {
            close(*bend1, Point::new(mid.x, start.y));
            close(*bend2, Point::new(mid.x, end.y));
        }
    };

    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let connect = |s: &mut Session, from, to, from_site, to_site, preset: &str| {
        s.execute("shape.connect", &json!({"from": from, "to": to, "fromSite": from_site, "toSite": to_site, "preset": preset})).unwrap()["id"]
            .as_u64()
            .unwrap()
    };
    let a = rect(&mut s, [200, 80, 200, 80]);
    let b = rect(&mut s, [520, 300, 200, 80]);
    let c = rect(&mut s, [40, 400, 100, 80]);
    let forward = connect(&mut s, a, b, 2, 0, "bentConnector3");
    let reverse = connect(&mut s, b, a, 0, 2, "bentConnector3");
    let horizontal = connect(&mut s, a, b, 3, 1, "bentConnector3");
    let curved = connect(&mut s, a, b, 2, 0, "curvedConnector3");

    let top = Point::new(300.0, 160.0);
    let bottom = Point::new(620.0, 300.0);
    let st = s.doc().unwrap();
    route(st.shape(ShapeId(forward as u32)).unwrap(), top, bottom, true);
    route(st.shape(ShapeId(reverse as u32)).unwrap(), bottom, top, true);
    route(st.shape(ShapeId(horizontal as u32)).unwrap(), Point::new(400.0, 120.0), Point::new(520.0, 340.0), false);
    assert_eq!(st.shape(ShapeId(curved as u32)).unwrap().xfrm.unwrap().rot, 0.0);
    let (curved_start, curved_end) = line_ends(&s, curved);
    close(curved_start, top);
    close(curved_end, bottom);

    // Drag the selected end across the source to the top of a different box.
    s.execute("edit.select", &json!({"ids": [forward]})).unwrap();
    let left = Point::new(90.0, 400.0);
    for (kind, p) in [(PointerKind::Down, bottom), (PointerKind::Drag, left), (PointerKind::Up, left)] {
        s.pointer(PointerEvent { kind, x: p.x, y: p.y, mods: Default::default(), tol: 4.0, pressure: None }).unwrap();
    }
    let st = s.doc().unwrap();
    let dragged = st.shape(ShapeId(forward as u32)).unwrap();
    assert!(matches!(&dragged.kind, ShapeKind::Connector { end: Some((id, 0)), .. } if id.0 as u64 == c));
    route(dragged, top, left, true);

    s.execute("edit.select", &json!({"ids": [c]})).unwrap();
    s.execute("shape.move", &json!({"dx": 30, "dy": 20})).unwrap();
    let moved_end = Point::new(120.0, 420.0);
    let st = s.doc().unwrap();
    route(st.shape(ShapeId(forward as u32)).unwrap(), top, moved_end, true);

    let bytes = cmd::file::save_bytes(&st.doc, "pptx").unwrap();
    let mut reopened = session();
    reopened.execute("file.openBytes", &json!({"name": "connectors.pptx", "data": cmd::base64_encode(&bytes)})).unwrap();
    let st = reopened.doc().unwrap();
    let imported = st
        .shapes()
        .iter()
        .find(|shape| {
            shape.geom.preset_name() == Some("bentConnector3") && shape.xfrm.is_some_and(|x| (connect::endpoints(&x).1 - moved_end).hypot() < 1e-6)
        })
        .unwrap();
    route(imported, top, moved_end, true);
    let ShapeKind::Connector { start: Some((a, 2)), end: Some((c, 0)) } = &imported.kind else {
        panic!("PPTX reopen did not preserve the connector's glued sites");
    };
    close(connect::sites(&st.doc, &st.selection, st.shape(*a).unwrap())[2], top);
    close(connect::sites(&st.doc, &st.selection, st.shape(*c).unwrap())[0], moved_end);
}

#[test]
fn rotating_glued_rectangles_reroutes_an_elbow_with_the_same_box_and_flips() {
    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let a = rect(&mut s, [90, 100, 20, 20]);
    let b = rect(&mut s, [190, 40, 20, 20]);
    let elbow = s.execute("shape.connect", &json!({"from": a, "to": b, "fromSite": 0, "toSite": 2, "preset": "bentConnector3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let before = s.doc().unwrap().shape(ShapeId(elbow as u32)).unwrap().xfrm.unwrap();
    assert!((before.rot - 90.0).abs() < 1e-6);

    let group = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
    s.execute("arrange.rotateLeft", &json!({"ids": [group]})).unwrap();

    let st = s.doc().unwrap();
    let shape = st.shape(ShapeId(elbow as u32)).unwrap();
    let after = shape.xfrm.unwrap();
    for (was, now) in [(before.x, after.x), (before.y, after.y), (before.w, after.w), (before.h, after.h)] {
        assert!((was - now).abs() < 1e-6);
    }
    assert_eq!((before.flip_h, before.flip_v), (after.flip_h, after.flip_v));
    assert!(after.rot.abs() < 1e-6);

    let site = |id: u64, index: usize| connect::sites_of(&st.doc, &st.selection, st.shapes(), ShapeId(id as u32)).unwrap()[index];
    let (start, end) = line_ends(&s, elbow);
    assert!((start - site(a, 0)).hypot() < 1e-6);
    assert!((end - site(b, 2)).hypot() < 1e-6);
    let deckcraft_model::ShapeKind::Connector { start, end } = &shape.kind else { panic!("expected a glued elbow") };
    assert_eq!(*start, Some((ShapeId(a as u32), 0)));
    assert_eq!(*end, Some((ShapeId(b as u32), 2)));
}

#[test]
fn a_vertical_elbow_keeps_its_frame_when_its_middle_leg_passes_an_end() {
    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let a = rect(&mut s, [200, 80, 200, 80]);
    let b = rect(&mut s, [520, 300, 200, 80]);
    let elbow = s.execute("shape.connect", &json!({"from": a, "to": b, "fromSite": 2, "toSite": 0, "preset": "bentConnector3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let id = ShapeId(elbow as u32);
    let before = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
    assert!((before.rot - 90.0).abs() < 1e-6);

    for value in [-25_000, 125_000] {
        s.execute("shape.adjust", &json!({"ids": [elbow], "value": value})).unwrap();
        assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm, Some(before));
    }

    s.execute("shape.move", &json!({"ids": [b], "dx": 30, "dy": 20})).unwrap();
    assert!((s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().rot - 90.0).abs() < 1e-6);
    let (start, end) = line_ends(&s, elbow);
    assert!((start - deckcraft_geom::Point::new(300.0, 160.0)).hypot() < 1e-6);
    assert!((end - deckcraft_geom::Point::new(650.0, 320.0)).hypot() < 1e-6);
}

#[test]
fn regluing_a_vertical_elbow_with_its_middle_leg_past_an_end_keeps_it_vertical() {
    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let a = rect(&mut s, [200, 80, 200, 80]);
    let b = rect(&mut s, [520, 300, 200, 80]);
    let c = rect(&mut s, [100, 400, 200, 80]);
    let elbow = s.execute("shape.connect", &json!({"from": a, "to": b, "fromSite": 2, "toSite": 0, "preset": "bentConnector3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("shape.adjust", &json!({"ids": [elbow], "value": 125_000})).unwrap();
    s.execute("shape.connect", &json!({"id": elbow, "from": a, "to": c, "fromSite": 2, "toSite": 0})).unwrap();
    let x = s.doc().unwrap().shape(ShapeId(elbow as u32)).unwrap().xfrm.unwrap();
    assert!((x.rot - 90.0).abs() < 1e-6);
    let (start, end) = line_ends(&s, elbow);
    assert!((start - deckcraft_geom::Point::new(300.0, 160.0)).hypot() < 1e-6);
    assert!((end - deckcraft_geom::Point::new(200.0, 400.0)).hypot() < 1e-6);
}

#[test]
fn a_half_glued_vertical_elbow_stays_put_after_pptx_reopen_with_fractional_positions() {
    for k in 0..12 {
        let f = f64::from(k) * 0.137;
        let mut s = session();
        let rect = |s: &mut Session, bounds: [f64; 4]| {
            s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap()
        };
        let a = rect(&mut s, [200.3 + f, 80.7 + f, 200.1 + f, 80.9 - f]);
        let b = rect(&mut s, [520.7 - f, 300.3 + f, 200.9 + f, 80.1 + f]);
        s.execute("shape.connect", &json!({"from": a, "to": b, "fromSite": 2, "toSite": 0, "preset": "bentConnector3"})).unwrap();
        s.execute("edit.select", &json!({"ids": [a]})).unwrap();
        s.execute("edit.delete", &json!({})).unwrap();
        let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap();
        let mut reopened = session();
        reopened.execute("file.openBytes", &json!({"name": "connectors.pptx", "data": cmd::base64_encode(&bytes)})).unwrap();
        let find = |s: &Session| s.doc().unwrap().shapes().iter().find(|sh| sh.geom.preset_name() == Some("bentConnector3")).unwrap().xfrm.unwrap();
        let before = find(&reopened);
        assert!((before.rot - 90.0).abs() < 1e-6);
        rect(&mut reopened, [40.0, 400.0, 100.0, 80.0]);
        assert_eq!(find(&reopened), before, "offset {f}");
    }
}

#[test]
fn deleting_one_glued_target_keeps_a_stationary_elbow_until_the_other_moves() {
    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let a = rect(&mut s, [200, 80, 200, 80]);
    let b = rect(&mut s, [520, 300, 200, 80]);
    let elbow = s.execute("shape.connect", &json!({"from": a, "to": b, "fromSite": 2, "toSite": 0, "preset": "bentConnector3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let id = ShapeId(elbow as u32);
    let before = s.doc().unwrap().shape(id).unwrap().clone();
    let (start, end) = line_ends(&s, elbow);
    assert!((before.xfrm.unwrap().rot - 90.0).abs() < 1e-6);

    s.execute("edit.select", &json!({"ids": [a]})).unwrap();
    s.execute("edit.delete", &json!({})).unwrap();
    let check_stationary = |s: &Session| {
        let shape = s.doc().unwrap().shape(id).unwrap();
        assert_eq!(shape.xfrm, before.xfrm);
        assert_eq!(shape.geom, before.geom);
        let deckcraft_model::ShapeKind::Connector { start, end } = &shape.kind else { panic!("expected a glued elbow") };
        assert_eq!(*start, None);
        assert_eq!(*end, Some((ShapeId(b as u32), 0)));
    };
    check_stationary(&s);
    rect(&mut s, [40, 400, 100, 80]);
    check_stationary(&s);

    s.execute("shape.move", &json!({"ids": [b], "dx": 30, "dy": 20})).unwrap();
    let (now_start, now_end) = line_ends(&s, elbow);
    assert!((now_start - start).hypot() < 1e-6);
    assert!(((now_end - end) - deckcraft_geom::Vec2::new(30.0, 20.0)).hypot() < 1e-6);
}

#[test]
fn drawing_a_line_between_shapes_glues_it() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    s.tool.kind = tools::ToolKind::Shape { preset: "straightConnector1".into() };
    let ev = |kind, x: f64, y: f64| tools::PointerEvent { kind, x, y, mods: Default::default(), tol: 4.0, pressure: None };
    // Right site of the ellipse (200,150) → left site of the rect (400,150), a little off.
    s.pointer(ev(tools::PointerKind::Down, 202.0, 151.0)).unwrap();
    s.pointer(ev(tools::PointerKind::Drag, 300.0, 150.0)).unwrap();
    assert!(!s.tool.sites.is_empty() || s.tool.glue.is_none());
    s.pointer(ev(tools::PointerKind::Drag, 398.0, 149.0)).unwrap();
    assert!(s.tool.glue.is_some());
    s.pointer(ev(tools::PointerKind::Up, 398.0, 149.0)).unwrap();
    let st = s.doc().unwrap();
    let line = st.shapes().iter().find(|x| x.is_line()).unwrap();
    match line.kind {
        deckcraft_model::ShapeKind::Connector { start: Some((x, _)), end: Some((y, _)) } => {
            assert_eq!((x.0 as u64, y.0 as u64), (a, b));
        }
        ref k => panic!("not glued: {k:?}"),
    }
    let id = line.id.0 as u64;
    let (p0, p1) = line_ends(&s, id);
    assert!((p0.x - 200.0).abs() < 1e-6 && (p1.x - 400.0).abs() < 1e-6, "{p0:?} {p1:?}");
}

#[test]
fn freeform_tools_and_command() {
    let mut s = session();
    let before = s.doc().unwrap().shapes().len();
    // Composite command: one undo step.
    let r = s.execute("shape.freeform", &json!({"points": [[100, 100], [200, 120], [150, 220]], "closed": true})).unwrap();
    assert!(r["id"].as_u64().is_some());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before + 1);

    let ev = |kind, x: f64, y: f64| tools::PointerEvent { kind, x, y, mods: Default::default(), tol: 3.0, pressure: None };
    // Polygon: click, click, click, click on the start → closed, filled.
    s.set_tool(tools::ToolKind::Shape { preset: "freeform".into() });
    for (x, y) in [(300.0, 300.0), (400.0, 300.0), (400.0, 400.0)] {
        s.pointer(ev(tools::PointerKind::Down, x, y)).unwrap();
        s.pointer(ev(tools::PointerKind::Up, x, y)).unwrap();
    }
    assert!(s.tool.drawing_freeform());
    s.pointer(ev(tools::PointerKind::Down, 301.0, 301.0)).unwrap();
    assert!(!s.tool.drawing_freeform());
    let st = s.doc().unwrap();
    let sh = st.shapes().last().unwrap();
    match &sh.geom {
        deckcraft_model::Geom::Custom { paths } => assert!(paths[0].d.ends_with('Z') && paths[0].d.matches(" L ").count() == 2, "{}", paths[0].d),
        g => panic!("{g:?}"),
    }
    let x = sh.xfrm.unwrap();
    assert_eq!((x.x, x.y, x.w, x.h), (300.0, 300.0, 100.0, 100.0));

    // Scribble: one drag, open path.
    s.set_tool(tools::ToolKind::Shape { preset: "scribble".into() });
    s.pointer(ev(tools::PointerKind::Down, 10.0, 10.0)).unwrap();
    for i in 1..20 {
        s.pointer(ev(tools::PointerKind::Drag, 10.0 + i as f64 * 5.0, 10.0 + (i as f64).sin() * 10.0)).unwrap();
    }
    let r = s.pointer(ev(tools::PointerKind::Up, 110.0, 10.0)).unwrap();
    assert!(r["id"].as_u64().is_some());
    assert_eq!(s.tool.kind, tools::ToolKind::Select);

    // Curve: clicks then Enter → smooth open path.
    s.set_tool(tools::ToolKind::Shape { preset: "curve".into() });
    for (x, y) in [(500.0, 100.0), (550.0, 50.0), (600.0, 100.0), (650.0, 50.0)] {
        s.pointer(ev(tools::PointerKind::Down, x, y)).unwrap();
        s.pointer(ev(tools::PointerKind::Up, x, y)).unwrap();
    }
    let r = s.key("Enter", Default::default()).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    let st = s.doc().unwrap();
    match &st.shape(id).unwrap().geom {
        deckcraft_model::Geom::Custom { paths } => assert_eq!(paths[0].d.matches(" C ").count(), 3),
        g => panic!("{g:?}"),
    }
}

#[test]
fn double_click_in_table_uses_grown_row_heights() {
    // Rows stored 4 pt tall are drawn tall enough for their text, so 6 pt down is still row 0.
    let mut s = session();
    let data = json!([["a", "b"], ["c", "d"], ["e", "f"]]);
    let id = s.execute("insert.table", &json!({"rows": 3, "cols": 2, "rect": [100.0, 100.0, 400.0, 120.0], "data": data})).unwrap()["id"].clone();
    for row in 0..3 {
        s.execute("table.rowHeight", &json!({"id": id, "row": row, "height": 4.0})).unwrap();
    }
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    s.pointer(ev(PointerKind::DoubleClick, 120.0, 106.0)).unwrap();
    assert_eq!(s.doc().unwrap().selection.text.as_ref().and_then(|t| t.cell), Some((0, 0)));
}

#[test]
fn double_click_edits_text_inside_group() {
    // A text member of a group is still editable: double-click reaches it through the group
    // (regression: it used to be a no-op, so grouped text boxes could not be edited).
    let mut s = session();
    let a =
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 120.0, 50.0], "text": "Hello"})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [300.0, 200.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
    s.execute("arrange.group", &json!({})).unwrap();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    // Double-click the grouped text box: it becomes editable and targets that member.
    s.pointer(ev(PointerKind::DoubleClick, 160.0, 125.0)).unwrap();
    assert_eq!(s.doc().unwrap().selection.text.as_ref().map(|t| t.shape.0 as u64), Some(a));
}

/// A member whose rendered bounds coincide with its containing groups' bounds.
fn grouped_snap_scene(scale: f64, reflected: bool, nested: bool) -> (Session, ShapeId) {
    use deckcraft_geom::Xfrm;
    let mut s = session();
    s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
    s.prefs.smart_guides = true;
    s.prefs.snap_to_grid = false;
    let id = ShapeId(s.execute("shape.insert", &json!({"preset":"rect", "rect":[0,0,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
    wrap_test_member_in_group(
        &mut s,
        id,
        Xfrm {
            flip_h: reflected,
            flip_v: reflected,
            ..if scale == 1.0 { Xfrm::new(0.0, 2.0, 100.0, 80.0) } else { Xfrm::new(300.0, 102.0, 100.0 * scale, 120.0) }
        },
        false,
    );
    if nested {
        s.edit(|doc, sel| {
            let outer_id = ShapeId(doc.alloc_id().unwrap());
            let list = crate::shapes_mut(doc, sel).unwrap();
            let inner = list.pop().unwrap();
            let child = inner.xfrm.unwrap();
            list.push(Shape {
                id: outer_id,
                xfrm: Some(Xfrm { x: child.x + 25.0, y: child.y + 20.0, ..child }),
                kind: deckcraft_model::ShapeKind::Group { children: vec![inner], child },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    }
    s.execute("edit.select", &json!({"ids":[id]})).unwrap();
    (s, id)
}

#[test]
fn grouped_resize_snaps_dragged_edges_in_slide_space() {
    use deckcraft_geom::{Point, Vec2};
    for (scale, reflected, nested) in [(1.0, false, false), (2.0, false, false), (1.5, true, false), (2.0, true, true)] {
        for handle in [1, 3, 5, 7] {
            let (mut s, id) = grouped_snap_scene(scale, reflected, nested);
            let st = s.doc().unwrap();
            let orig = st.shape(id).unwrap().xfrm.unwrap();
            let parent = cmd::parent_transform(st, id);
            let start = parent * tools::box_handles(&orig).0[handle];
            let center = cmd::shape_to_slide(st, st.shape(id).unwrap()) * Point::new(orig.w / 2.0, orig.h / 2.0);
            let horizontal = matches!(handle, 3 | 7);
            let direction = if horizontal { (start.x - center.x).signum() } else { (start.y - center.y).signum() };
            let target = if horizontal { start.x } else { start.y } + direction * 20.0;
            let rect = if horizontal { [target, 650.0, 70.0, 50.0] } else { [850.0, target, 70.0, 50.0] };
            let fixed = ShapeId(s.execute("shape.insert", &json!({"preset":"rect", "rect":rect})).unwrap()["id"].as_u64().unwrap() as u32);
            s.execute("edit.select", &json!({"ids":[id]})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let to = start + if horizontal { Vec2::new(direction * 19.0, 0.0) } else { Vec2::new(0.0, direction * 19.0) };
            let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, mods: Mods::default(), tol: 1.0, pressure: None };
            s.pointer(ev(PointerKind::Down, start)).unwrap();
            s.pointer(ev(PointerKind::Drag, to)).unwrap();
            assert!(s.tool.guides.iter().any(|g| g.vertical == horizontal && (g.pos - target).abs() < 1e-8), "missing slide-space resize guide");
            s.pointer(ev(PointerKind::Up, to)).unwrap();
            let st = s.doc().unwrap();
            let world = cmd::shape_to_slide(st, st.shape(id).unwrap());
            let x = st.shape(id).unwrap().xfrm.unwrap();
            let edge = world
                * match handle {
                    1 => Point::new(x.w / 2.0, 0.0),
                    3 => Point::new(x.w, x.h / 2.0),
                    5 => Point::new(x.w / 2.0, x.h),
                    _ => Point::new(0.0, x.h / 2.0),
                };
            assert!(
                (if horizontal { edge.x } else { edge.y } - target).abs() < 1e-8,
                "{scale}/{reflected}/{nested}/{handle}: {edge:?} expected {target}"
            );
            let after_center = world * Point::new(x.w / 2.0, x.h / 2.0);
            let opposite = after_center + (after_center - edge);
            assert!((opposite - (center + (center - start))).hypot() < 1e-8, "fixed edge moved");
            assert_eq!(st.shape(fixed), deckcraft_model::find_shape(&before.slides[st.selection.slide].shapes, fixed));
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn grouped_move_does_not_snap_to_ancestors_but_keeps_other_targets() {
    use deckcraft_geom::{Point, Vec2};
    for nested in [false, true] {
        for external in [false, true] {
            let (mut s, id) = grouped_snap_scene(2.0, false, nested);
            let st = s.doc().unwrap();
            let world = cmd::shape_to_slide(st, st.shape(id).unwrap());
            let start = world * Point::new(25.0, -1.0);
            let left = world * Point::ZERO;
            if external {
                s.execute("shape.insert", &json!({"preset":"rect", "rect":[left.x + 5.0,650.0,70.0,50.0]})).unwrap();
            }
            s.execute("edit.select", &json!({"ids":[id]})).unwrap();
            s.execute("text.edit", &json!({"id":id, "at":[0,0]})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let ev = |kind, dx| PointerEvent { kind, x: start.x + dx, y: start.y, mods: Mods::default(), tol: 3.0, pressure: None };
            let down = s.pointer(ev(PointerKind::Down, 0.0)).unwrap();
            assert_eq!(down["hit"], json!({"kind":"frame", "id":id}));
            for dx in [4.0, 8.0] {
                s.pointer(ev(PointerKind::Drag, dx)).unwrap();
                let st = s.doc().unwrap();
                let actual = cmd::shape_to_slide(st, st.shape(id).unwrap()) * Point::ZERO;
                let expected = left + Vec2::new(if external { 5.0 } else { dx }, 0.0);
                assert!((actual - expected).hypot() < 1e-8, "nested={nested}, external={external}, dx={dx}: {actual:?} != {expected:?}");
            }
            s.pointer(ev(PointerKind::Up, 8.0)).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

/// Reuse the moved/scaled child-space fixture for text, tables and line-end gestures.
fn wrap_test_member_in_group(s: &mut Session, id: ShapeId, xfrm: deckcraft_geom::Xfrm, nested: bool) {
    use deckcraft_geom::Xfrm;
    use deckcraft_model::ShapeKind;
    s.edit(|doc, sel| {
        let group_id = ShapeId(doc.alloc_id().unwrap());
        let outer_id = ShapeId(doc.alloc_id().unwrap());
        let shapes = crate::shapes_mut(doc, sel).unwrap();
        let member = shapes.remove(shapes.iter().position(|sh| sh.id == id).unwrap());
        let local = member.xfrm.unwrap();
        let group = Shape {
            id: group_id,
            xfrm: Some(xfrm),
            kind: ShapeKind::Group { children: vec![member], child: Xfrm::new(0.0, 0.0, local.w, local.h) },
            ..Default::default()
        };
        shapes.push(if nested {
            Shape {
                id: outer_id,
                xfrm: Some(Xfrm { rot: -12.0, ..Xfrm::new(100.0, 60.0, 450.0, 200.0) }),
                kind: ShapeKind::Group { children: vec![group], child: Xfrm::new(250.0, 80.0, 350.0, 170.0) },
                ..Default::default()
            }
        } else {
            group
        });
        sel.shapes.clear();
        sel.text = None;
        Ok(())
    })
    .unwrap();
}

#[test]
fn rotation_drag_across_groups_uses_a_common_frame() {
    use deckcraft_geom::{Affine, Point, Vec2, Xfrm};
    let quarter_turn = |v: Vec2| Vec2::new(-v.y, v.x);
    for nested in [false, true] {
        for grabbed in [1, 0] {
            let mut s = session();
            s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
            let groups = [Xfrm::new(250.0, 100.0, 160.0, 120.0), Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(600.0, 280.0, 120.0, 60.0) }];
            let ids = groups.map(|x| {
                let id = s.execute("shape.insert", &json!({"preset":"rect", "rect":[0,0,80,60]})).unwrap()["id"].as_u64().unwrap();
                let id = ShapeId(id as u32);
                wrap_test_member_in_group(&mut s, id, x, nested && x.flip_h);
                id
            });
            s.execute("edit.select", &json!({"ids":ids.map(|id| id.0)})).unwrap();
            let snapshot = |s: &Session| ids.map(|id| s.doc().unwrap().shape(id).unwrap().xfrm.unwrap());
            let handles = |s: &Session, xs: [Xfrm; 2]| {
                let st = s.doc().unwrap();
                std::array::from_fn::<_, 2, _>(|i| {
                    let parent = cmd::parent_transform(st, ids[i]);
                    (parent * xs[i].center(), tools::transformed_box_handles(&xs[i], parent).1)
                })
            };
            let orig = snapshot(&s);
            let before = handles(&s, orig);
            let (pivot, start) = before[grabbed];
            assert_eq!(s.hit_test(start, 1.0), Some(tools::Hit::Rotate { id: ids[grabbed] }));
            let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
            s.pointer(ev(PointerKind::Down, start)).unwrap();
            s.pointer(ev(PointerKind::Drag, start)).unwrap();
            assert_eq!(snapshot(&s), orig, "a stationary pointer must not rotate or move either member");
            let target = pivot + quarter_turn(start - pivot);
            s.pointer(ev(PointerKind::Drag, target)).unwrap();
            let turned = handles(&s, snapshot(&s));
            for ((old_center, old_handle), (center, handle)) in before.into_iter().zip(turned) {
                assert!((center - (pivot + quarter_turn(old_center - pivot))).hypot() < 1e-8, "members must orbit the same slide pivot");
                let expected = quarter_turn(old_handle - old_center);
                let actual = handle - center;
                assert!((actual / actual.hypot() - expected / expected.hypot()).hypot() < 1e-8, "visible handle angles must turn together");
            }
            s.pointer(ev(PointerKind::Drag, start)).unwrap();
            assert_eq!(snapshot(&s), orig, "returning to the initial pointer restores the original boxes");
            let offset = Affine::rotate(86_f64.to_radians()) * (Point::ZERO + (start - pivot));
            s.pointer(PointerEvent { mods: Mods { shift: true, ..Default::default() }, ..ev(PointerKind::Drag, pivot + offset.to_vec2()) }).unwrap();
            for ((center, handle), (expected_center, expected_handle)) in handles(&s, snapshot(&s)).into_iter().zip(turned) {
                assert!(
                    (center - expected_center).hypot() < 1e-8 && (handle - expected_handle).hypot() < 1e-8,
                    "Shift must snap the whole mixed selection to one turn"
                );
            }
            s.pointer(ev(PointerKind::Drag, target)).unwrap();
            s.pointer(ev(PointerKind::Up, target)).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(snapshot(&s), orig);
        }
    }
}

/// Each member snaps from the pointer's raw turn, independent of selection order.
#[test]
fn rotation_shift_snap_is_independent_of_selection_order() {
    use deckcraft_geom::{Affine, Point};
    for grouped in [false, true] {
        for reversed in [false, true] {
            for shift in [false, true] {
                let mut s = session();
                s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
                let a = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[100,100,80,60]})).unwrap()["id"].as_u64().unwrap() as u32);
                let b = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[260,140,80,60]})).unwrap()["id"].as_u64().unwrap() as u32);
                s.execute("shape.rotate", &json!({"ids":[b.0],"deg":7})).unwrap();
                if grouped {
                    let group = s.execute("arrange.group", &json!({"ids":[a.0,b.0]})).unwrap()["id"].as_u64().unwrap();
                    s.execute("shape.setBounds", &json!({"ids":[group],"x":300,"y":100,"w":480,"h":200})).unwrap();
                    s.execute("shape.rotate", &json!({"ids":[group],"deg":27})).unwrap();
                }
                let order = if reversed { [b.0, a.0] } else { [a.0, b.0] };
                s.execute("edit.select", &json!({"ids":order})).unwrap();
                let ids = [a, b];
                let origs = ids.map(|id| s.doc().unwrap().shape(id).unwrap().xfrm.unwrap());
                let parent = cmd::parent_transform(s.doc().unwrap(), a);
                assert_eq!(parent, cmd::parent_transform(s.doc().unwrap(), b));
                let center = origs[0].center();
                let handle = parent.inverse() * tools::transformed_box_handles(&origs[0], parent).1;
                let at = parent * handle;
                let turn = Affine::translate(center.to_vec2()) * Affine::rotate(1_f64.to_radians()) * Affine::translate(-center.to_vec2());
                let target = parent * turn * handle;
                assert_eq!(s.hit_test(at, 1.0), Some(tools::Hit::Rotate { id: a }));
                let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, mods: Mods { shift, ..Default::default() }, pressure: None };
                s.pointer(ev(PointerKind::Down, at)).unwrap();
                s.pointer(ev(PointerKind::Drag, target)).unwrap();
                s.pointer(ev(PointerKind::Up, target)).unwrap();
                let expected_rotations = if shift { [0.0_f64, 15.0] } else { [1.0_f64, 8.0] };
                for ((id, orig), expected_rot) in ids.into_iter().zip(origs).zip(expected_rotations) {
                    let actual = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
                    assert!(
                        (actual.rot - expected_rot).abs() < 1e-8,
                        "grouped={grouped}, reversed={reversed}, shift={shift}: {} vs {expected_rot}",
                        actual.rot
                    );
                    // Same-parent Shift snaps each member to an absolute 15-degree angle;
                    // its position follows that member's own snapped turn about the grabbed pivot.
                    let orbit = Affine::translate(center.to_vec2())
                        * Affine::rotate((expected_rot - orig.rot).to_radians())
                        * Affine::translate(-center.to_vec2());
                    assert!((actual.center() - orbit * orig.center()).hypot() < 1e-8);
                }
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(ids.map(|id| s.doc().unwrap().shape(id).unwrap().xfrm.unwrap()), origs);
            }
        }
    }
}

fn check_grouped_box_drag_collapsed_parent(resize: bool) {
    use deckcraft_geom::{Point, Vec2};
    for nested in [false, true] {
        for (w, h) in [(0.0, 120.0), (200.0, 0.0), (0.0, 0.0)] {
            for duplicate in [false, true] {
                let (mut s, id) = grouped_snap_scene(2.0, true, nested);
                s.prefs.smart_guides = false;
                let group = s.doc().unwrap().shapes().last().unwrap().id;
                s.execute("shape.setBounds", &json!({"ids":[group], "w":w, "h":h})).unwrap();
                let other =
                    ShapeId(s.execute("shape.insert", &json!({"preset":"rect", "rect":[700,400,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
                s.execute("edit.select", &json!({"ids":if resize { vec![id] } else { vec![id, other] }})).unwrap();
                let st = s.doc().unwrap();
                let original = st.doc.clone();
                let sh = st.shape(id).unwrap();
                let parent = cmd::parent_transform(st, id);
                assert_eq!(parent.determinant(), 0.0);
                let at = if resize { parent * tools::box_handles(&sh.xfrm.unwrap()).0[0] } else { Point::new(750.0, 440.0) };
                let target = at + Vec2::new(25.0, 35.0);
                let ev = |kind, p: Point| PointerEvent {
                    kind,
                    x: p.x,
                    y: p.y,
                    tol: 1.0,
                    mods: Mods { alt: duplicate, ..Default::default() },
                    ..Default::default()
                };
                if resize {
                    let hit = s.hit_test(at, 1.0);
                    if w == 0.0 && h == 0.0 {
                        // All handles coincide; the existing rotation handle takes precedence.
                        assert!(matches!(hit, Some(tools::Hit::Rotate { id: hit }) if hit==id));
                    } else {
                        assert!(matches!(hit, Some(tools::Hit::Resize { id: hit, .. }) if hit==id));
                    }
                }
                s.pointer(ev(PointerKind::Down, at)).unwrap();
                s.pointer(ev(PointerKind::Drag, target)).unwrap();
                assert_eq!(s.doc().unwrap().doc, original, "after Drag: {w},{h}, nested={nested}, resize={resize}, duplicate={duplicate}");
                s.pointer(ev(PointerKind::Up, target)).unwrap();
                assert_eq!(s.doc().unwrap().doc, original, "after Up: collapsed drag is a no-op");
                let st = s.doc().unwrap();
                let bytes = cmd::file::save_bytes(&st.doc, "deckcraft").unwrap();
                let back = deckcraft_format::load(&bytes).unwrap();
                assert_eq!(back.slides[st.selection.slide].shapes, original.slides[st.selection.slide].shapes);
            }
        }
    }
}

/// Resizing a child of a collapsed parent must preserve its model and native save.
#[test]
fn grouped_resize_ignores_collapsed_parent() {
    check_grouped_box_drag_collapsed_parent(true);
}

/// A mixed selection containing a collapsed member must not move or duplicate shapes.
#[test]
fn grouped_move_ignores_collapsed_parent() {
    check_grouped_box_drag_collapsed_parent(false);
}

/// Tiny invertible parents still admit box gestures, and undo restores both member and parent.
#[test]
fn grouped_box_drags_preserve_invertible_behavior() {
    use deckcraft_geom::{Point, Vec2};
    for nested in [false, true] {
        for (w, h) in [(200.0, 120.0), (1e-6, 8e-7)] {
            for resize in [true, false] {
                let (mut s, id) = grouped_snap_scene(2.0, true, nested);
                s.prefs.smart_guides = false;
                let group = s.doc().unwrap().shapes().last().unwrap().id;
                s.execute("shape.setBounds", &json!({"ids":[group], "w":w, "h":h})).unwrap();
                let other =
                    ShapeId(s.execute("shape.insert", &json!({"preset":"rect", "rect":[700,400,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
                s.execute("edit.select", &json!({"ids":if resize { vec![id] } else { vec![id,other] }})).unwrap();
                let st = s.doc().unwrap();
                let before = st.doc.clone();
                let original = st.shape(id).unwrap().xfrm.unwrap();
                let parent = cmd::parent_transform(st, id);
                assert_ne!(parent.determinant(), 0.0);
                let local = tools::box_handles(&original).0[0];
                let at = if resize { parent * local } else { Point::new(750.0, 440.0) };
                let target = if resize { parent * (local + Vec2::new(-20.0, -15.0)) } else { at + Vec2::new(25.0, 35.0) };
                let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1e-12, ..Default::default() };
                s.pointer(ev(PointerKind::Down, at)).unwrap();
                s.pointer(ev(PointerKind::Drag, target)).unwrap();
                s.pointer(ev(PointerKind::Up, target)).unwrap();
                let st = s.doc().unwrap();
                let changed = st.shape(id).unwrap().xfrm.unwrap();
                assert!([changed.x, changed.y, changed.w, changed.h, changed.rot].iter().all(|v| v.is_finite()));
                assert_ne!(changed, original, "normal/tiny parent must still allow {resize} gestures");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(s.doc().unwrap().doc, before);
            }
        }
    }
}

/// Selected line/Decorative Text handles in reflected and optionally nested groups.
fn grouped_endpoint_handle_fixture(
    warp: bool,
    w: f64,
    h: f64,
    nested: bool,
    end: u8,
) -> (Session, ShapeId, deckcraft_geom::Point, deckcraft_geom::Point) {
    use deckcraft_geom::{Vec2, Xfrm};
    let mut s = session();
    s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
    s.prefs.smart_guides = false;
    s.prefs.snap_to_grid = false;
    let preset = if warp { "rect" } else { "line" };
    let id =
        ShapeId(s.execute("shape.insert", &json!({"preset":preset, "rect":[10,20,120,80], "text":"Handle"})).unwrap()["id"].as_u64().unwrap() as u32);
    if warp {
        s.edit(|doc, sel| {
            let sh = model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), id).unwrap();
            let body = &mut sh.text.as_mut().unwrap().body;
            body.warp = Some("textPlain".into());
            body.warp_adj = vec![50_000.0];
            Ok(())
        })
        .unwrap();
    }
    wrap_test_member_in_group(&mut s, id, Xfrm { flip_h: true, ..Xfrm::new(300.0, 100.0, 240.0, 160.0) }, nested);
    let group = s.doc().unwrap().shapes().last().unwrap().id;
    s.execute("shape.setBounds", &json!({"ids":[group], "w":w, "h":h})).unwrap();
    s.execute("edit.select", &json!({"ids":[id]})).unwrap();
    let st = s.doc().unwrap();
    let sh = st.shape(id).unwrap();
    let x = sh.xfrm.unwrap();
    let local = if warp {
        x.affine() * tools::wordart_handles(&st.doc, &st.selection, sh, x.w, x.h)[0].pos
    } else {
        let (a, b) = connect::endpoints(&x);
        if end == 0 { a } else { b }
    };
    let parent = cmd::parent_transform(st, id);
    (s, id, parent * local, parent * (local + Vec2::new(15.0, 20.0)))
}

fn check_grouped_endpoint_handle_collapsed_parent(warp: bool, collapse_after_down: bool) {
    use deckcraft_geom::{Point, Vec2};
    for nested in [false, true] {
        for (w, h) in [(0.0, 160.0), (240.0, 0.0), (0.0, 0.0)] {
            for end in 0..if warp || (w == 0.0 && h == 0.0) { 1 } else { 2 } {
                let (mut s, id, at, _) = grouped_endpoint_handle_fixture(
                    warp,
                    if collapse_after_down { 240.0 } else { w },
                    if collapse_after_down { 160.0 } else { h },
                    nested,
                    end,
                );
                let hit = s.hit_test(at, 1e-12);
                if warp {
                    assert!(matches!(hit, Some(tools::Hit::Warp { id: hit, .. }) if hit == id), "{hit:?}");
                } else {
                    assert!(matches!(hit, Some(tools::Hit::LineEnd { id: hit, end: e }) if hit == id && e == end), "{hit:?}");
                }
                let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1e-12, ..Default::default() };
                s.pointer(ev(PointerKind::Down, at)).unwrap();
                if collapse_after_down {
                    s.edit(|doc, sel| {
                        let x = crate::shapes_mut(doc, sel).unwrap().last_mut().unwrap().xfrm.as_mut().unwrap();
                        x.w = w;
                        x.h = h;
                        Ok(())
                    })
                    .unwrap();
                }
                let original = s.doc().unwrap().doc.clone();
                let before_shape = s.doc().unwrap().shape(id).unwrap().clone();
                let target = at + Vec2::new(25.0, 35.0);
                s.pointer(ev(PointerKind::Drag, target)).unwrap();
                assert_eq!(s.doc().unwrap().shape(id).unwrap(), &before_shape, "after Drag: warp={warp}, live={collapse_after_down}");
                assert_eq!(
                    s.doc().unwrap().doc,
                    original,
                    "after Drag: warp={warp}, {w},{h}, nested={nested}, end={end}, live={collapse_after_down}"
                );
                s.pointer(ev(PointerKind::Up, target)).unwrap();
                assert_eq!(s.doc().unwrap().doc, original, "after Up");
                let st = s.doc().unwrap();
                let bytes = cmd::file::save_bytes(&st.doc, "deckcraft").unwrap();
                let back = deckcraft_format::load(&bytes).unwrap();
                let expected = deckcraft_format::load(&cmd::file::save_bytes(&original, "deckcraft").unwrap()).unwrap();
                assert_eq!(back.slides[st.selection.slide].shapes, expected.slides[st.selection.slide].shapes);
            }
        }
    }
}

#[test]
fn grouped_line_end_ignores_collapsed_parent() {
    check_grouped_endpoint_handle_collapsed_parent(false, false);
}

#[test]
fn grouped_warp_ignores_collapsed_parent() {
    check_grouped_endpoint_handle_collapsed_parent(true, false);
}

/// Revalidate mappings if the parent collapses between Down and Drag.
#[test]
fn grouped_line_end_rechecks_parent() {
    check_grouped_endpoint_handle_collapsed_parent(false, true);
}

#[test]
fn grouped_warp_rechecks_parent() {
    check_grouped_endpoint_handle_collapsed_parent(true, true);
}

/// Normal and tiny invertible groups retain handle editing and single-step undo.
#[test]
fn grouped_endpoint_handles_preserve_invertible_behavior() {
    for nested in [false, true] {
        for (w, h) in [(240.0, 160.0), (1e-6, 8e-7)] {
            for warp in [false, true] {
                for end in 0..if warp { 1 } else { 2 } {
                    let (mut s, id, at, target) = grouped_endpoint_handle_fixture(warp, w, h, nested, end);
                    let before = s.doc().unwrap().doc.clone();
                    let original = s.doc().unwrap().shape(id).unwrap().clone();
                    let ev = |kind, p: deckcraft_geom::Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1e-12, ..Default::default() };
                    s.pointer(ev(PointerKind::Down, at)).unwrap();
                    s.pointer(ev(PointerKind::Drag, target)).unwrap();
                    s.pointer(ev(PointerKind::Up, target)).unwrap();
                    assert_ne!(s.doc().unwrap().shape(id).unwrap(), &original);
                    s.execute("edit.undo", &json!({})).unwrap();
                    assert_eq!(s.doc().unwrap().doc, before);
                }
            }
        }
    }
}

/// A selected callout inside the same transformed/nested fixture used for grouped text.
fn grouped_callout_adjust_fixture(w: f64, h: f64, nested: bool) -> (Session, ShapeId) {
    use deckcraft_geom::Xfrm;
    let mut s = session();
    s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
    let id = ShapeId(s.execute("shape.insert", &json!({"preset":"wedgeRectCallout", "rect":[10,20,120,80]})).unwrap()["id"].as_u64().unwrap() as u32);
    wrap_test_member_in_group(&mut s, id, Xfrm { flip_h: true, ..Xfrm::new(300.0, 100.0, 240.0, 160.0) }, nested);
    let group = s.doc().unwrap().shapes().last().unwrap().id;
    s.execute("shape.setBounds", &json!({"ids":[group.0], "w":w, "h":h})).unwrap();
    s.execute("selection.select", &json!({"id":id.0})).unwrap();
    (s, id)
}

/// A collapsed group must not introduce non-finite callout adjustments or change its saved geometry.
#[test]
fn grouped_adjust_drag_ignores_collapsed_parent() {
    use deckcraft_geom::{Point, Vec2};
    for nested in [false, true] {
        for (w, h) in [(0.0, 160.0), (240.0, 0.0), (0.0, 0.0)] {
            let (mut s, id) = grouped_callout_adjust_fixture(w, h, nested);
            let st = s.doc().unwrap();
            let sh = st.shape(id).unwrap();
            let original = sh.geom.clone();
            let x = sh.xfrm.unwrap();
            let parent = cmd::parent_transform(st, id);
            assert_eq!(parent.determinant(), 0.0);
            assert_ne!(x.affine().determinant(), 0.0, "the member itself is invertible");
            let geo = deckcraft_render::shape_geometry(sh, x.w, x.h);
            let handle = geo.handles.first().unwrap();
            let at = parent * x.affine() * handle.pos;
            assert!(matches!(s.hit_test(at, 1.0), Some(tools::Hit::Adjust { id: hit, index }) if hit == id && index == handle.index));
            let target = at + Vec2::new(25.0, 35.0);
            let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
            s.pointer(ev(PointerKind::Down, at)).unwrap();
            s.pointer(ev(PointerKind::Drag, target)).unwrap();
            let geom = &s.doc().unwrap().shape(id).unwrap().geom;
            let model::Geom::Preset { adj, .. } = geom else { panic!("callout must stay a preset") };
            assert!(adj.iter().all(|a| a.is_finite()), "collapsed ({w},{h}), nested={nested}: {adj:?}");
            assert_eq!(geom, &original, "a collapsed parent's handle drag must be a no-op");
            s.pointer(ev(PointerKind::Up, target)).unwrap();
            assert_eq!(s.doc().unwrap().shape(id).unwrap().geom, original);
            let st = s.doc().unwrap();
            let bytes = cmd::file::save_bytes(&st.doc, "deckcraft").unwrap();
            let back = deckcraft_format::load(&bytes).unwrap();
            assert_eq!(
                model::find_shape(&back.slides[st.selection.slide].shapes, id).unwrap().geom,
                original,
                "native save/load must preserve the callout"
            );
        }
    }
}

/// Invertible transformed groups still update the callout's two adjustments and undo in one step.
/// Tiny but invertible groups also work; a blanket determinant epsilon would reject them.
#[test]
fn grouped_adjust_drag_preserves_invertible_behavior() {
    use deckcraft_geom::Point;
    for nested in [false, true] {
        for (w, h) in [(240.0, 160.0), (1e-6, 8e-7)] {
            let (mut s, id) = grouped_callout_adjust_fixture(w, h, nested);
            let st = s.doc().unwrap();
            let sh = st.shape(id).unwrap();
            let original = sh.geom.clone();
            let x = sh.xfrm.unwrap();
            let parent = cmd::parent_transform(st, id);
            assert_ne!(parent.determinant(), 0.0);
            let geo = deckcraft_render::shape_geometry(sh, x.w, x.h);
            let handle = geo.handles.first().unwrap();
            let map = parent * x.affine();
            let at = map * handle.pos;
            let target = map * Point::new(x.w * 0.75, x.h * 0.25);
            assert!(matches!(s.hit_test(at, 1e-10), Some(tools::Hit::Adjust { id: hit, index }) if hit == id && index == handle.index));
            let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1e-10, ..Default::default() };
            s.pointer(ev(PointerKind::Down, at)).unwrap();
            s.pointer(ev(PointerKind::Drag, target)).unwrap();
            s.pointer(ev(PointerKind::Up, target)).unwrap();
            let model::Geom::Preset { adj, .. } = &s.doc().unwrap().shape(id).unwrap().geom else { panic!("callout must stay a preset") };
            assert_eq!(adj.len(), 2);
            assert!((adj[0] - 25000.0).abs() <= 2.0 && (adj[1] + 25000.0).abs() <= 2.0, "({w},{h}), nested={nested}: {adj:?}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().shape(id).unwrap().geom, original);
        }
    }
}

/// Compare marked spelling ranges with the renderer's own placed word, independently of the
/// editor's shape-to-slide helper. Nonempty segment and endpoint checks catch offset-only regressions.
fn assert_spelling_underlines_on_rendered_word(st: &DocState, actual: &[(deckcraft_geom::Point, deckcraft_geom::Point)]) {
    use deckcraft_geom::Point;
    let placed = deckcraft_render::place_slide(&st.doc, st.selection.slide);
    let drawn = placed.texts.iter().find(|t| t.body.text() == "A mispelll word").unwrap();
    let expected: Vec<_> = drawn
        .layout
        .composition_underlines(deckcraft_text::Pos { para: 0, ch: 2 }, deckcraft_text::Pos { para: 0, ch: 10 })
        .into_iter()
        .map(|(x0, x1, y)| (drawn.transform * Point::new(x0, y), drawn.transform * Point::new(x1, y)))
        .collect();
    assert!(!expected.is_empty(), "the marked misspelt word must produce an underline");
    assert_eq!(actual.len(), expected.len(), "every rendered word segment is underlined");
    for ((a, b), (from, to)) in actual.iter().zip(expected) {
        assert!((*a - from).hypot() < 1e-8, "underline start {a:?} differs from rendered word {from:?}");
        assert!((*b - to).hypot() < 1e-8, "underline end {b:?} differs from rendered word {to:?}");
    }
}

/// Spelling squiggles follow a marked word through moved, scaled, rotated, reflected and nested
/// groups whose child rectangle is offset from the group's own box.
#[test]
fn grouped_spelling_underlines_follow_rendered_word() {
    use deckcraft_geom::Xfrm;
    for nested in [false, true] {
        for (rot, flip_h, flip_v) in [(0.0, false, false), (27.0, false, false), (15.0, true, false), (0.0, false, true)] {
            let mut s = session();
            let id = ShapeId(
                s.execute("shape.insert", &json!({"preset":"rect", "rect":[10,20,140,60], "text":"A mispelll word"})).unwrap()["id"].as_u64().unwrap()
                    as u32,
            );
            wrap_test_member_in_group(&mut s, id, Xfrm { rot, flip_h, flip_v, ..Xfrm::new(300.0, 100.0, 280.0, 120.0) }, nested);
            let st = s.doc().unwrap();
            assert_spelling_underlines_on_rendered_word(st, &cmd::text::range_underlines(st, id, &[(0, 2, 10)]));
        }
    }
}

/// A non-origin table cell's spelling underline uses the renderer's cell layout and every
/// enclosing group transform, including a second containing group.
#[test]
fn grouped_spelling_underlines_in_table_cell_follow_rendered_word() {
    use deckcraft_geom::Xfrm;
    for nested in [false, true] {
        for (rot, flip_h, flip_v) in [(0.0, false, false), (27.0, false, false), (15.0, true, false), (0.0, false, true)] {
            let mut s = session();
            let id = ShapeId(
                s.execute("insert.table", &json!({"rows":2, "cols":2, "rect":[10,20,280,160], "data":[["one","two"],["three","A mispelll word"]]}))
                    .unwrap()["id"]
                    .as_u64()
                    .unwrap() as u32,
            );
            wrap_test_member_in_group(&mut s, id, Xfrm { rot, flip_h, flip_v, ..Xfrm::new(300.0, 100.0, 280.0, 120.0) }, nested);
            let st = s.doc().unwrap();
            assert_spelling_underlines_on_rendered_word(st, &cmd::text::cell_range_underlines(st, id, 1, 1, &[(0, 2, 10)]));
        }
    }
}

fn grouped_table_cell_scene(group: Option<deckcraft_geom::Xfrm>, nested: bool, grown: bool) -> (Session, ShapeId) {
    let mut s = session();
    s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
    let id = ShapeId(
        s.execute("insert.table", &json!({"rows":2,"cols":2,"rect":[10,20,280,160],"data":[["Cell A","Cell B"],["Cell C","Cell D"]]})).unwrap()["id"]
            .as_u64()
            .unwrap() as u32,
    );
    if grown {
        for row in 0..2 {
            s.execute("table.rowHeight", &json!({"id":id,"row":row,"height":4})).unwrap();
        }
        // Earlier .deckcraft files can contain rotated tables even though the editor now refuses to rotate them.
        s.edit(|doc, sel| {
            let table = deckcraft_model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), id).unwrap();
            table.xfrm.as_mut().unwrap().rot = 17.0;
            Ok(())
        })
        .unwrap();
    }
    if let Some(group) = group {
        wrap_test_member_in_group(&mut s, id, group, nested);
    }
    (s, id)
}

#[test]
fn grouped_table_frame_and_caret_match_rendered_cells() {
    use deckcraft_geom::{Point, Xfrm};
    for nested in [false, true] {
        for group in
            [None, Some(Xfrm::new(300.0, 100.0, 420.0, 120.0)), Some(Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 420.0, 120.0) })]
        {
            for grown in [false, true] {
                let (s, id) = grouped_table_cell_scene(group, nested, grown);
                let st = s.doc().unwrap();
                let frame = cmd::table::table_frame(st, st.shape(id).unwrap()).unwrap();
                let placed = deckcraft_render::place_slide(&st.doc, st.selection.slide);
                for (row, col, label) in [(0, 0, "Cell A"), (0, 1, "Cell B"), (1, 0, "Cell C"), (1, 1, "Cell D")] {
                    let drawn = placed.texts.iter().find(|t| t.body.text() == label).unwrap();
                    let rect = frame.cell_rect(row, col).unwrap();
                    let cell_transform = deckcraft_render::text_transform(frame.affine, rect, drawn.layout.rotation);
                    for p in [Point::new(rect.x0, rect.y0), Point::new(rect.x1, rect.y1)] {
                        assert!(
                            (cell_transform * p - drawn.transform * p).hypot() < 1e-8,
                            "cell frame disagrees with renderer: {group:?}/{nested}/{grown}"
                        );
                    }
                    let ts = TextSel { shape: id, cell: Some((row, col)), caret: (0, 3), ..Default::default() };
                    let (cx, top, bottom) =
                        drawn.layout.caret_drawn(deckcraft_text::Pos { para: 0, ch: 3 }, deckcraft_text::Affinity::Downstream).unwrap();
                    let (a, b) = cmd::text::caret_line(st, &ts).unwrap();
                    assert!(
                        (a - drawn.transform * Point::new(cx, top)).hypot() < 1e-8 && (b - drawn.transform * Point::new(cx, bottom)).hypot() < 1e-8,
                        "caret disagrees with rendered cell"
                    );
                    let expected: Vec<_> = drawn
                        .layout
                        .composition_underlines(deckcraft_text::Pos { para: 0, ch: 0 }, deckcraft_text::Pos { para: 0, ch: 4 })
                        .into_iter()
                        .map(|(x0, x1, y)| (drawn.transform * Point::new(x0, y), drawn.transform * Point::new(x1, y)))
                        .collect();
                    let actual = cmd::text::cell_range_underlines(st, id, row, col, &[(0, 0, 4)]);
                    assert!(!expected.is_empty());
                    assert_eq!(actual.len(), expected.len());
                    for ((a, b), (x, y)) in actual.into_iter().zip(expected) {
                        assert!((a - x).hypot() < 1e-8 && (b - y).hypot() < 1e-8, "cell underline disagrees with renderer");
                    }
                }
            }
        }
    }
}

#[test]
fn grouped_table_clicks_and_cell_selection_use_slide_space() {
    use deckcraft_geom::{Point, Xfrm};
    for nested in [false, true] {
        for group in
            [None, Some(Xfrm::new(300.0, 100.0, 420.0, 120.0)), Some(Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 420.0, 120.0) })]
        {
            let (mut s, id) = grouped_table_cell_scene(group, nested, false);
            let st = s.doc().unwrap();
            let placed = deckcraft_render::place_slide(&st.doc, st.selection.slide);
            let points: [Point; 4] = ["Cell A", "Cell B", "Cell C", "Cell D"].map(|label| {
                let drawn = placed.texts.iter().find(|t| t.body.text() == label).unwrap();
                let (x, y0, y1) = drawn.layout.caret_drawn(deckcraft_text::Pos { para: 0, ch: 3 }, deckcraft_text::Affinity::Downstream).unwrap();
                drawn.transform * Point::new(x, (y0 + y1) / 2.0)
            });
            let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 0.5, ..Default::default() };
            s.execute("text.edit", &json!({"id":id,"cell":[0,0],"at":[0,0]})).unwrap();
            for (i, p) in points.into_iter().enumerate() {
                s.pointer(ev(PointerKind::Down, p)).unwrap();
                s.pointer(ev(PointerKind::Up, p)).unwrap();
                let text = s.doc().unwrap().selection.text.as_ref();
                assert_eq!(text.and_then(|t| t.cell), Some((i / 2, i % 2)), "wrong cell for {group:?}/{nested}/{i}");
                assert_eq!(text.unwrap().caret, (0, 3));
            }
            s.pointer(ev(PointerKind::Down, points[0])).unwrap();
            s.pointer(ev(PointerKind::Drag, points[3])).unwrap();
            assert_eq!(s.doc().unwrap().selection.cells, Some((id, (0, 0), (1, 1))));
            s.pointer(ev(PointerKind::Drag, points[0])).unwrap();
            assert_eq!(s.doc().unwrap().selection.text.as_ref().and_then(|t| t.cell), Some((0, 0)));
            s.pointer(ev(PointerKind::Up, points[0])).unwrap();
            let before = s.doc().unwrap().doc.clone();
            s.execute("text.insert", &json!({"text":"!"})).unwrap();
            assert_eq!(table_of(&s, id).cell(0, 0).unwrap().text.text(), "Cel!l A");
            assert_eq!(table_of(&s, id).cell(1, 1).unwrap().text.text(), "Cell D");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn grouped_context_click_respects_covering_sibling() {
    use deckcraft_geom::Xfrm;
    for nested in [false, true] {
        for (rot, flip_h, flip_v, scale) in [(0.0, false, false, 1.0), (27.0, false, false, 2.0), (15.0, true, false, 0.5), (0.0, false, true, 2.0)] {
            for covered in [false, true] {
                let group = Xfrm { rot, flip_h, flip_v, ..Xfrm::new(300.0, 100.0, 140.0 * scale, 60.0 * scale) };
                let (mut s, id, p) = grouped_text_sibling_case(group, nested, covered);
                let before = s.doc().unwrap().selection.text.clone();
                let reply = s.pointer(PointerEvent { kind: PointerKind::ContextClick, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
                if covered {
                    assert_eq!(reply["editing"], false, "covered text took the context menu: {group:?}/{nested}");
                    assert!(s.doc().unwrap().selection.text.is_none());
                    assert!(!s.doc().unwrap().selection.shapes.contains(&id));
                } else {
                    assert_eq!(reply["hit"], json!({"kind":"text","id":id}));
                    assert_eq!(s.doc().unwrap().selection.text, before, "uncovered context click preserves caret and range");
                }
            }
        }
    }
}

/// Drag an individual grouped line end near a slide-space site. An optional root-level decoy
/// near the parent-local point distinguishes the lookup space from the returned site's space.
fn check_grouped_line_end_snap(nested: bool, end: u8, decoy: bool, rotated: bool) {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    let mut s = session();
    s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
    let id = ShapeId(s.execute("shape.insert", &json!({"preset":"line", "rect":[10,20,80,40]})).unwrap()["id"].as_u64().unwrap() as u32);
    let group = Xfrm { rot: if rotated { 27.0 } else { 0.0 }, flip_h: rotated, ..Xfrm::new(300.0, 100.0, 160.0, 80.0) };
    wrap_test_member_in_group(&mut s, id, group, nested);
    let target_id = ShapeId(s.execute("shape.insert", &json!({"preset":"rect", "rect":[650,250,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
    let st = s.doc().unwrap();
    let parent = cmd::parent_transform(st, id);
    let orig = st.shape(id).unwrap().xfrm.unwrap();
    let (a, b) = connect::endpoints(&orig);
    let (start, fixed) = if end == 0 { (parent * a, parent * b) } else { (parent * b, parent * a) };
    let target = Point::new(650.0, 290.0);
    assert!(connect::sites(&st.doc, &st.selection, st.shape(target_id).unwrap()).contains(&target));
    if decoy {
        let q = parent.inverse() * target + Vec2::new(2.0, 1.0);
        s.execute("shape.insert", &json!({"preset":"rect", "rect":[q.x,q.y-15.0,30,30]})).unwrap();
    }
    s.execute("edit.select", &json!({"ids":[id.0]})).unwrap();
    assert!(matches!(s.hit_test(start, 2.0), Some(tools::Hit::LineEnd { id: hit, end: hit_end }) if hit == id && hit_end == end));
    let event = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 2.0, ..Default::default() };
    let pointer = target + Vec2::new(4.0, 1.0);
    s.pointer(event(PointerKind::Down, start)).unwrap();
    s.pointer(event(PointerKind::Drag, pointer)).unwrap();
    assert_eq!(s.tool.glue, Some(target), "the snapping marker must use the real slide-space site");
    assert!(s.tool.sites.contains(&target), "the real target's sites must be shown");
    s.pointer(event(PointerKind::Up, pointer)).unwrap();
    let st = s.doc().unwrap();
    let parent_after = cmd::parent_transform(st, id);
    let (a, b) = connect::endpoints(&st.shape(id).unwrap().xfrm.unwrap());
    let (moved, stationary) = if end == 0 { (parent_after * a, parent_after * b) } else { (parent_after * b, parent_after * a) };
    assert!((moved - target).hypot() < 1e-8, "line end {moved:?} must land on rendered target {target:?}");
    assert!((stationary - fixed).hypot() < 1e-8, "the other endpoint must stay fixed");
    let model::ShapeKind::Connector { start, end: attached_end } = st.shape(id).unwrap().kind else { panic!("glued line") };
    assert_eq!(if end == 0 { start } else { attached_end }.map(|g| g.0), Some(target_id));
    let glued = st.shape(id).unwrap().clone();
    // A second drag must detach immediately, rather than rerouting through the old glue
    // between separate geometry and attachment edits.
    let free = target + Vec2::new(80.0, 70.0);
    s.pointer(event(PointerKind::Down, target)).unwrap();
    s.pointer(event(PointerKind::Drag, free)).unwrap();
    let st = s.doc().unwrap();
    let parent = cmd::parent_transform(st, id);
    let (a, b) = connect::endpoints(&st.shape(id).unwrap().xfrm.unwrap());
    assert!((parent * if end == 0 { a } else { b } - free).hypot() < 1e-8, "detaching must move during Drag");
    s.pointer(event(PointerKind::Up, free)).unwrap();
    let model::ShapeKind::Connector { start, end: attached_end } = s.doc().unwrap().shape(id).unwrap().kind else { panic!("connector") };
    assert_eq!(if end == 0 { start } else { attached_end }, None);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shape(id).unwrap(), &glued);
    let other_site = Point::new(700.0, 250.0);
    s.pointer(event(PointerKind::Down, target)).unwrap();
    s.pointer(event(PointerKind::Drag, other_site)).unwrap();
    s.pointer(event(PointerKind::Up, other_site)).unwrap();
    let st = s.doc().unwrap();
    let parent = cmd::parent_transform(st, id);
    let (a, b) = connect::endpoints(&st.shape(id).unwrap().xfrm.unwrap());
    assert!((parent * if end == 0 { a } else { b } - other_site).hypot() < 1e-8);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shape(id).unwrap(), &glued);
    s.execute("shape.move", &json!({"ids":[target_id],"dx":40,"dy":25})).unwrap();
    let st = s.doc().unwrap();
    let parent = cmd::parent_transform(st, id);
    let (a, b) = connect::endpoints(&st.shape(id).unwrap().xfrm.unwrap());
    let (moved, stationary) = if end == 0 { (parent * a, parent * b) } else { (parent * b, parent * a) };
    assert!((moved - (target + Vec2::new(40.0, 25.0))).hypot() < 1e-8, "glued end must follow target movement");
    assert!((stationary - fixed).hypot() < 1e-8, "unglued end must stay fixed");
    let bytes = cmd::file::save_bytes(&st.doc, "deckcraft").unwrap();
    let back = deckcraft_format::load(&bytes).unwrap();
    assert_eq!(model::find_shape(&back.slides[st.selection.slide].shapes, id), st.shape(id));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm, Some(orig), "endpoint drag must undo in one step");
}

/// Both endpoints find nearby slide-space sites after group movement, scaling, rotation,
/// reflection and nesting; the pointer deliberately stops short of the exact site.
#[test]
fn grouped_line_end_snaps_to_slide_space_site() {
    for nested in [false, true] {
        for end in [0, 1] {
            for rotated in [false, true] {
                check_grouped_line_end_snap(nested, end, false, rotated);
            }
        }
    }
}

/// A target near the parent-local numeric coordinates must not steal a grouped line-end snap.
#[test]
fn grouped_line_end_ignores_parent_space_decoy_site() {
    for nested in [false, true] {
        for end in [0, 1] {
            for rotated in [false, true] {
                check_grouped_line_end_snap(nested, end, true, rotated);
            }
        }
    }
}

/// A selected line member and its displayed endpoints, ready for an endpoint drag.
fn grouped_shift_line_fixture(
    group: deckcraft_geom::Xfrm,
    nested: bool,
    end: u8,
) -> (Session, ShapeId, deckcraft_geom::Point, deckcraft_geom::Point) {
    let mut s = session();
    s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
    let id = ShapeId(s.execute("shape.insert", &json!({"preset":"line", "rect":[10,20,80,40]})).unwrap()["id"].as_u64().unwrap() as u32);
    wrap_test_member_in_group(&mut s, id, group, nested);
    s.execute("edit.select", &json!({"ids":[id.0]})).unwrap();
    let st = s.doc().unwrap();
    let parent = cmd::parent_transform(st, id);
    let (a, b) = connect::endpoints(&st.shape(id).unwrap().xfrm.unwrap());
    let (grabbed, fixed) = if end == 0 { (parent * a, parent * b) } else { (parent * b, parent * a) };
    assert!(matches!(s.hit_test(grabbed, 1.0), Some(tools::Hit::LineEnd { id: hit, end: hit_end }) if hit == id && hit_end == end));
    (s, id, grabbed, fixed)
}

/// Check displayed geometry rather than the group's local angle, including the stationary end.
fn assert_grouped_line_world_endpoints(st: &DocState, id: ShapeId, end: u8, expected: deckcraft_geom::Point, fixed: deckcraft_geom::Point) {
    let parent = cmd::parent_transform(st, id);
    let (a, b) = connect::endpoints(&st.shape(id).unwrap().xfrm.unwrap());
    let (moved, stationary) = if end == 0 { (parent * a, parent * b) } else { (parent * b, parent * a) };
    let delta = moved - stationary;
    assert!(
        (moved - expected).hypot() < 1e-8,
        "displayed endpoint {moved:?} differs from {expected:?}; visible angle={} degrees",
        delta.y.atan2(delta.x).to_degrees()
    );
    assert!((stationary - fixed).hypot() < 1e-8, "dragging one endpoint moved the other");
}

/// Shift follows slide axes through rotation, reflection, uneven scale and nested groups.
/// The unmodified drag is a control; horizontal, vertical and diagonal cases cover multiple quadrants.
#[test]
fn grouped_line_end_shift_uses_slide_axes() {
    use deckcraft_geom::{Vec2, Xfrm};
    let diagonal = std::f64::consts::FRAC_1_SQRT_2;
    let directions = [
        (Vec2::new(120.0, 80.0), Vec2::new(diagonal, diagonal)),
        (Vec2::new(120.0, 20.0), Vec2::new(1.0, 0.0)),
        (Vec2::new(-80.0, 120.0), Vec2::new(-diagonal, diagonal)),
        (Vec2::new(20.0, -120.0), Vec2::new(0.0, -1.0)),
    ];
    let groups = [
        Xfrm::new(0.0, 0.0, 80.0, 40.0),
        Xfrm::new(300.0, 100.0, 160.0, 80.0),
        Xfrm { rot: 27.0, ..Xfrm::new(300.0, 100.0, 160.0, 80.0) },
        Xfrm::new(300.0, 100.0, 240.0, 40.0),
        Xfrm { rot: -17.0, flip_h: true, flip_v: true, ..Xfrm::new(300.0, 100.0, 160.0, 120.0) },
    ];
    for group in groups {
        for nested in [false, true] {
            for end in [0, 1] {
                for shift in [false, true] {
                    for (offset, axis) in directions {
                        let (mut s, id, grabbed, fixed) = grouped_shift_line_fixture(group, nested, end);
                        let orig = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
                        let pointer = fixed + offset;
                        let expected = fixed + if shift { axis * offset.hypot() } else { offset };
                        let ev = |kind, p: deckcraft_geom::Point| PointerEvent {
                            kind,
                            x: p.x,
                            y: p.y,
                            mods: Mods { shift, ..Default::default() },
                            tol: 1.0,
                            ..Default::default()
                        };
                        s.pointer(ev(PointerKind::Down, grabbed)).unwrap();
                        s.pointer(ev(PointerKind::Drag, pointer)).unwrap();
                        assert!(s.tool.glue.is_none(), "isolate angle constraints from connection-site snapping");
                        assert_grouped_line_world_endpoints(s.doc().unwrap(), id, end, expected, fixed);
                        s.pointer(ev(PointerKind::Up, pointer)).unwrap();
                        assert_grouped_line_world_endpoints(s.doc().unwrap(), id, end, expected, fixed);
                        s.execute("edit.undo", &json!({})).unwrap();
                        assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm, Some(orig));
                    }
                }
            }
        }
    }
}

/// Shift first constrains in slide space, then a nearby slide-space connection site can take
/// the snap. The raw pointer is deliberately too far from the site to snap without the constraint.
#[test]
fn grouped_line_end_shift_can_snap_to_slide_site() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for nested in [false, true] {
        for end in [0, 1] {
            let group = Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 240.0, 80.0) };
            let (mut s, id, grabbed, fixed) = grouped_shift_line_fixture(group, nested, end);
            let target = fixed + Vec2::new(100.0, 100.0);
            s.execute("shape.insert", &json!({"preset":"rect", "rect":[target.x,target.y-15.0,30,30]})).unwrap();
            s.execute("edit.select", &json!({"ids":[id.0]})).unwrap();
            let pointer = fixed + Vec2::new(120.0, 75.0);
            assert!((pointer - target).hypot() > 6.0, "the raw pointer is outside the snap radius");
            let ev = |kind, p: Point| PointerEvent {
                kind,
                x: p.x,
                y: p.y,
                mods: Mods { shift: true, ..Default::default() },
                tol: 1.0,
                ..Default::default()
            };
            s.pointer(ev(PointerKind::Down, grabbed)).unwrap();
            s.pointer(ev(PointerKind::Drag, pointer)).unwrap();
            assert_eq!(s.tool.glue, Some(target), "the constrained slide-space point should find the real site");
            s.pointer(ev(PointerKind::Up, pointer)).unwrap();
            assert_grouped_line_world_endpoints(s.doc().unwrap(), id, end, target, fixed);
        }
    }
}

#[test]
fn grouped_text_editing_matches_rendered_text() {
    use deckcraft_geom::{Point, Xfrm};
    use deckcraft_model::ShapeId;

    for nested in [false, true] {
        for (rotation, flip_h, flip_v) in [(0.0, false, false), (27.0, false, false), (15.0, true, false), (0.0, false, true)] {
            let mut s = session();
            // Assert exact coordinate mapping here; slide-space snapping has its own pointer
            // regression and may intentionally correct the requested resize displacement.
            s.prefs.smart_guides = false;
            let id = ShapeId(
                s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 20.0, 140.0, 60.0], "text": "Hello group"})).unwrap()["id"]
                    .as_u64()
                    .unwrap() as u32,
            );
            wrap_test_member_in_group(&mut s, id, Xfrm { rot: rotation, flip_h, flip_v, ..Xfrm::new(300.0, 100.0, 280.0, 120.0) }, nested);
            let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
            let drawn = placed.texts.iter().find(|t| t.body.text() == "Hello group").unwrap();
            let t = TextSel { shape: id, caret: (0, 3), anchor: (0, 0), ..Default::default() };
            let st = s.doc().unwrap();
            let (_, editing) = cmd::text::text_frame(st, &t).unwrap();
            for q in [Point::ZERO, Point::new(100.0, 40.0)] {
                assert!(
                    (editing * q - drawn.transform * q).hypot() < 1e-8,
                    "editing transform differs from rendering (nested={nested}, rotation={rotation}, flips={flip_h}/{flip_v})"
                );
            }
            let (cx, top, bot) = drawn.layout.caret_drawn(deckcraft_text::Pos { para: 0, ch: 3 }, deckcraft_text::Affinity::Downstream).unwrap();
            let (a, b) = cmd::text::caret_line(st, &t).unwrap();
            assert!((a - drawn.transform * Point::new(cx, top)).hypot() < 1e-8);
            assert!((b - drawn.transform * Point::new(cx, bot)).hypot() < 1e-8);
            let p = drawn.transform * Point::new(cx, (top + bot) / 2.0);
            assert_eq!(cmd::text::text_pos_at(st, &t, p), Some((0, 3)));
            let ev = |kind| PointerEvent { kind, x: p.x, y: p.y, mods: Mods::default(), tol: 1.0, pressure: None };
            s.pointer(ev(PointerKind::DoubleClick)).unwrap();
            assert_eq!(s.doc().unwrap().selection.text.as_ref().unwrap().shape, id);
            s.pointer(ev(PointerKind::Down)).unwrap();
            s.pointer(ev(PointerKind::Up)).unwrap();
            let t = s.doc().unwrap().selection.text.as_ref().unwrap();
            assert_eq!(t.shape, id, "clicking the displayed text keeps editing its group member");
            assert_eq!(t.caret, (0, 3));
            s.pointer(ev(PointerKind::ContextClick)).unwrap();
            assert_eq!(s.doc().unwrap().selection.text.as_ref().unwrap().shape, id);

            // The displayed corner resizes in the member's own coordinates, and grabbing its
            // displayed frame moves it by the pointer's page-space displacement.
            let st = s.doc().unwrap();
            let x = cmd::xfrm_of(&st.doc, &st.selection, st.shape(id).unwrap());
            let parent = cmd::parent_transform(st, id);
            let corner = parent * tools::box_handles(&x).0[4];
            assert!(matches!(s.hit_test(corner, 1.0), Some(tools::Hit::Resize { id: hit, handle: 4 }) if hit == id));
            let end = parent * Point::new(x.x + x.w + 16.0, x.y + x.h + 8.0);
            let event =
                |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, mods: Mods { cmd: true, ..Default::default() }, tol: 1.0, pressure: None };
            s.pointer(event(PointerKind::Down, corner)).unwrap();
            s.pointer(event(PointerKind::Drag, end)).unwrap();
            s.pointer(event(PointerKind::Up, end)).unwrap();
            let resized = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
            assert!((resized.w - x.w - 16.0).abs() < 1e-8);
            assert!((resized.h - x.h - 8.0).abs() < 1e-8);
            s.execute("edit.undo", &json!({})).unwrap();

            let frame = parent * x.affine() * Point::new(20.0, 0.0);
            assert!(matches!(s.hit_test(frame, 1.0), Some(tools::Hit::Frame { id: hit }) if hit == id));
            let end = frame + deckcraft_geom::Vec2::new(30.0, 15.0);
            s.pointer(event(PointerKind::Down, frame)).unwrap();
            s.pointer(event(PointerKind::Drag, end)).unwrap();
            s.pointer(event(PointerKind::Up, end)).unwrap();
            let moved = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
            let displacement = parent * moved.center() - parent * x.center();
            assert!((displacement - deckcraft_geom::Vec2::new(30.0, 15.0)).hypot() < 1e-8);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm, Some(x));
        }
    }
}

/// IME underlines and empty-body carets use the same point-sized layout as grouped rendering.
#[test]
fn grouped_text_composition_and_empty_caret_use_rendered_space() {
    use deckcraft_geom::{Point, Xfrm};
    for nested in [false, true] {
        for scale in [0.1, 0.5, 2.0, 10.0] {
            let mut s = session();
            let id = ShapeId(
                s.execute("shape.insert", &json!({"preset":"rect", "rect":[0,0,140,60], "text":"Hello"})).unwrap()["id"].as_u64().unwrap() as u32,
            );
            wrap_test_member_in_group(&mut s, id, Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 140.0 * scale, 60.0 / scale) }, nested);
            s.execute("text.edit", &json!({"id":id, "at":[0,2]})).unwrap();
            s.compose_text("composition", Some((2, 5))).unwrap();
            let st = s.doc().unwrap();
            let placed = deckcraft_render::place_slide(&st.doc, 0);
            let drawn = placed.texts.iter().find(|t| t.body.text().contains("composition")).unwrap();
            let c = st.composition.as_ref().unwrap();
            let mut expected = Vec::new();
            for (a, b, thick) in [(0, c.len, false), (2, 5, true)] {
                for (x0, x1, y) in drawn.layout.composition_underlines(
                    deckcraft_text::Pos { para: c.start.0, ch: c.start.1 + a },
                    deckcraft_text::Pos { para: c.start.0, ch: c.start.1 + b },
                ) {
                    expected.push((drawn.transform * Point::new(x0, y), drawn.transform * Point::new(x1, y), thick));
                }
            }
            let mut actual = Vec::new();
            for (a, b, thick) in [(0, c.len, false), (2, 5, true)] {
                actual.extend(
                    cmd::text::range_underlines(st, id, &[(c.start.0, c.start.1 + a, c.start.1 + b)]).into_iter().map(|(a, b)| (a, b, thick)),
                );
            }
            assert!(!expected.is_empty());
            assert_eq!(actual.len(), expected.len());
            for ((a, b, thick), (ea, eb, et)) in actual.iter().zip(&expected) {
                assert!((*a - *ea).hypot() < 1e-8 && (*b - *eb).hypot() < 1e-8);
                assert_eq!(thick, et);
            }
            s.commit_text("").unwrap();
            let st = s.doc().unwrap();
            let mut doc = (*st.doc).clone();
            let body = deckcraft_model::find_shape_mut(crate::shapes_mut(&mut doc, &st.selection).unwrap(), id).unwrap().text.as_mut().unwrap();
            body.paragraphs.clear();
            let mut probe = st.clone();
            probe.doc = std::sync::Arc::new(doc.clone());
            let t = TextSel { shape: id, ..Default::default() };
            let empty = cmd::text::caret_line(&probe, &t);
            assert!(empty.is_some());
            let body = deckcraft_model::find_shape_mut(crate::shapes_mut(&mut doc, &st.selection).unwrap(), id).unwrap().text.as_mut().unwrap();
            body.paragraphs.push(deckcraft_model::text::Paragraph::default());
            probe.doc = std::sync::Arc::new(doc);
            assert_eq!(empty, cmd::text::caret_line(&probe, &t));
        }
    }
}

/// Build a two-member transformed group and place its sibling either over the rendered caret
/// or over that point only in the stale, untransformed child coordinates.
fn grouped_text_sibling_case(
    group: deckcraft_geom::Xfrm,
    nested: bool,
    covers_text: bool,
) -> (Session, deckcraft_model::ShapeId, deckcraft_geom::Point) {
    use deckcraft_geom::{Point, Xfrm};
    use deckcraft_model::{ShapeId, ShapeKind};
    let mut s = session();
    let id = ShapeId(
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 20, 140, 60], "text": "Hello group"})).unwrap()["id"].as_u64().unwrap()
            as u32,
    );
    let sibling = ShapeId(s.execute("shape.insert", &json!({"preset": "rect", "rect": [200, 200, 20, 20]})).unwrap()["id"].as_u64().unwrap() as u32);
    s.edit(|doc, sel| {
        let group_id = ShapeId(doc.alloc_id().unwrap());
        let outer_id = ShapeId(doc.alloc_id().unwrap());
        let shapes = crate::shapes_mut(doc, sel).unwrap();
        let children = std::mem::take(shapes).into_iter().filter(|sh| sh.id == id || sh.id == sibling).collect();
        let group = Shape {
            id: group_id,
            xfrm: Some(group),
            kind: ShapeKind::Group { children, child: Xfrm::new(0.0, 0.0, 140.0, 60.0) },
            ..Default::default()
        };
        shapes.push(if nested {
            Shape {
                id: outer_id,
                xfrm: Some(Xfrm { rot: -12.0, ..Xfrm::new(100.0, 60.0, 450.0, 200.0) }),
                kind: ShapeKind::Group { children: vec![group], child: Xfrm::new(250.0, 80.0, 350.0, 170.0) },
                ..Default::default()
            }
        } else {
            group
        });
        sel.shapes.clear();
        sel.text = None;
        Ok(())
    })
    .unwrap();
    let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
    let drawn = placed.texts.iter().find(|t| t.body.text() == "Hello group").unwrap();
    let (cx, top, bot) = drawn.layout.caret_drawn(deckcraft_text::Pos { para: 0, ch: 3 }, deckcraft_text::Affinity::Downstream).unwrap();
    let p = drawn.transform * Point::new(cx, (top + bot) / 2.0);
    let parent = cmd::parent_transform(s.doc().unwrap(), id);
    let q = if covers_text { parent.inverse() * p } else { p };
    let bounds = Xfrm::new(q.x - 5.0, q.y - 5.0, 10.0, 10.0);
    // Assert the fixture distinguishes the rendered sibling from its stale child-space box.
    assert_eq!(bounds.bounds().contains(parent.inverse() * p), covers_text);
    s.edit(|doc, sel| {
        deckcraft_model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), sibling).unwrap().xfrm = Some(bounds);
        Ok(())
    })
    .unwrap();
    s.execute("text.edit", &json!({"id": id.0, "at": [0, 0]})).unwrap();
    (s, id, p)
}

/// An uncovered click must keep editing and place the caret at the rendered character, even
/// when a sibling's old child-space rectangle happens to contain the slide-space click.
#[test]
fn grouped_text_click_ignores_stale_sibling_bounds() {
    use deckcraft_geom::Xfrm;
    for nested in [false, true] {
        for (rot, flip_h, flip_v, scale) in [(0.0, false, false, 1.0), (27.0, false, false, 2.0), (15.0, true, false, 0.5), (0.0, false, true, 2.0)] {
            let group = Xfrm { rot, flip_h, flip_v, ..Xfrm::new(300.0, 100.0, 140.0 * scale, 60.0 * scale) };
            let (mut s, id, p) = grouped_text_sibling_case(group, nested, false);
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
            }
            let t = s.doc().unwrap().selection.text.as_ref();
            assert_eq!(t.map(|t| t.shape), Some(id), "uncovered text stopped editing: nested={nested}, group={group:?}");
            assert_eq!(t.unwrap().caret, (0, 3));
        }
    }
}

/// A sibling actually drawn over the edited text must intercept the click (#931), including
/// after movement, scaling, rotation, reflection and nesting.
#[test]
fn grouped_text_click_respects_covering_sibling() {
    use deckcraft_geom::Xfrm;
    for nested in [false, true] {
        for (rot, flip_h, flip_v, scale) in [(0.0, false, false, 1.0), (27.0, false, false, 2.0), (15.0, true, false, 0.5), (0.0, false, true, 2.0)] {
            let group = Xfrm { rot, flip_h, flip_v, ..Xfrm::new(300.0, 100.0, 140.0 * scale, 60.0 * scale) };
            let (mut s, id, p) = grouped_text_sibling_case(group, nested, true);
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
            }
            assert!(
                s.doc().unwrap().selection.text.as_ref().is_none_or(|t| t.shape != id),
                "covered text kept the caret: nested={nested}, group={group:?}"
            );
        }
    }
}

/// The one-point click tolerance stays in slide units when a group shrinks or grows.
#[test]
fn grouped_text_sibling_hit_tolerance_scales_with_group() {
    use deckcraft_geom::Xfrm;
    for scale in [0.5, 2.0] {
        for (gap, occluded) in [(0.75, true), (1.5, false)] {
            let group = Xfrm::new(300.0, 100.0, 140.0 * scale, 60.0 * scale);
            let (mut s, id, p) = grouped_text_sibling_case(group, false, true);
            let q = cmd::parent_transform(s.doc().unwrap(), id).inverse() * p;
            s.edit(|doc, sel| {
                let shapes = crate::shapes_mut(doc, sel).unwrap();
                let deckcraft_model::ShapeKind::Group { children, .. } = &mut shapes[0].kind else { panic!("expected group") };
                let sibling = children.iter_mut().find(|sh| sh.id != id).unwrap();
                sibling.xfrm = Some(Xfrm::new(q.x + gap / scale, q.y - 5.0, 10.0, 10.0));
                Ok(())
            })
            .unwrap();
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
            }
            let editing = s.doc().unwrap().selection.text.as_ref().is_some_and(|t| t.shape == id);
            assert_eq!(editing, !occluded, "scale={scale}, slide-space gap={gap}");
        }
    }
}

/// Opposing anisotropic scales must cancel before applying the slide-space click tolerance.
#[test]
fn grouped_text_nested_tolerance_uses_combined_transform() {
    use deckcraft_geom::Xfrm;
    for (gap, occluded) in [(0.75, true), (20.0, false)] {
        let mut s = session();
        let id = ShapeId(
            s.execute("shape.insert", &json!({"preset":"rect", "rect":[0,0,100,100], "text":"Hello group"})).unwrap()["id"].as_u64().unwrap() as u32,
        );
        let sibling = ShapeId(s.execute("shape.insert", &json!({"preset":"rect", "rect":[200,0,10,10]})).unwrap()["id"].as_u64().unwrap() as u32);
        s.execute("text.edit", &json!({"id":id,"at":[0,3]})).unwrap();
        let st = s.doc().unwrap();
        let (top, bottom) = cmd::text::caret_line(st, st.selection.text.as_ref().unwrap()).unwrap();
        let p = top.midpoint(bottom);
        // Construct both levels together so automatic refitting of an existing group does not
        // replace the deliberately opposing child-space scales in this imported-deck fixture.
        s.edit(|doc, sel| {
            let inner_id = ShapeId(doc.alloc_id().unwrap());
            let outer_id = ShapeId(doc.alloc_id().unwrap());
            let roots = crate::shapes_mut(doc, sel).unwrap();
            let mut children: Vec<_> = std::mem::take(roots).into_iter().filter(|s| s.id == id || s.id == sibling).collect();
            children.iter_mut().find(|s| s.id == sibling).unwrap().xfrm = Some(Xfrm::new(p.x + gap, p.y - 5.0, 10.0, 10.0));
            let inner = Shape {
                id: inner_id,
                xfrm: Some(Xfrm::new(0.0, 0.0, 10.0, 1000.0)),
                kind: model::ShapeKind::Group { children, child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
                ..Default::default()
            };
            roots.push(Shape {
                id: outer_id,
                xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
                kind: model::ShapeKind::Group { children: vec![inner], child: Xfrm::new(0.0, 0.0, 10.0, 1000.0) },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let parent = cmd::parent_transform(s.doc().unwrap(), id);
        assert!((parent * p - p).hypot() < 1e-8, "combined mapping must be identity: {parent:?}");
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.text.as_ref().is_some_and(|t| t.shape == id), !occluded, "gap={gap}");
    }
}

/// Grouping scales a line's coordinates, while its pen width stays in slide points.
#[test]
fn grouped_text_sibling_line_width_stays_in_slide_units() {
    use deckcraft_geom::Xfrm;
    for scale in [0.1, 10.0] {
        for (gap, covered) in [(3.0, true), (12.0, false)] {
            let (mut s, id, _) = grouped_text_sibling_case(Xfrm::new(300.0, 100.0, 140.0 * scale, 60.0 * scale), false, true);
            // Fonts and insets stay in slide points. Keep the caret inside the frame even
            // at 0.1 scale, so this tests stroke occlusion rather than overflow text clicks.
            s.edit(|doc, sel| {
                let sh = deckcraft_model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), id).unwrap();
                let x = sh.xfrm.as_mut().unwrap();
                x.w = 1400.0;
                x.h = 600.0;
                Ok(())
            })
            .unwrap();
            let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
            let drawn = placed.texts.iter().find(|t| t.body.text() == "Hello group").unwrap();
            let (cx, top, bot) = drawn.layout.caret_drawn(deckcraft_text::Pos { para: 0, ch: 3 }, deckcraft_text::Affinity::Downstream).unwrap();
            let p = drawn.transform * deckcraft_geom::Point::new(cx, (top + bot) / 2.0);
            let q = cmd::parent_transform(s.doc().unwrap(), id).inverse() * p;
            assert!(s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().bounds().inset(-10.0).contains(q));
            s.edit(|doc, sel| {
                let roots = crate::shapes_mut(doc, sel).unwrap();
                let model::ShapeKind::Group { children, .. } = &mut roots[0].kind else { panic!("group") };
                let sibling = children.iter_mut().find(|sh| sh.id != id).unwrap();
                sibling.geom = model::Geom::Preset { name: "line".into(), adj: vec![] };
                sibling.xfrm = Some(Xfrm::new(q.x + gap / scale, q.y - 20.0 / scale, 0.0, 40.0 / scale));
                sibling.line = Some(model::Line { width: Some(8.0), ..Default::default() });
                Ok(())
            })
            .unwrap();
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
            }
            assert_eq!(s.doc().unwrap().selection.text.as_ref().is_some_and(|t| t.shape == id), !covered, "scale={scale}, gap={gap}");
        }
    }
}

/// A click five slide points from every frame edge still places text under uneven scaling.
#[test]
fn grouped_text_frame_band_uses_slide_units() {
    use deckcraft_geom::{Point, Xfrm};
    let mut s = session();
    let id =
        ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[0,0,100,100],"text":"Editable"})).unwrap()["id"].as_u64().unwrap() as u32);
    wrap_test_member_in_group(&mut s, id, Xfrm::new(0.0, 0.0, 1000.0, 10.0), false);
    s.execute("text.edit", &json!({"id":id,"at":[0,0]})).unwrap();
    let p = Point::new(5.0, 5.0);
    assert!(!matches!(s.hit_test(p, 1.0), Some(tools::Hit::Frame { .. })));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.text.as_ref().map(|t| t.shape), Some(id));
}

/// Small displayed groups keep north resize and rotation handles separately selectable.
#[test]
fn grouped_small_rotation_handle_does_not_steal_resize() {
    use deckcraft_geom::{Point, Xfrm};
    let mut s = session();
    let id = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[0,0,720,720]})).unwrap()["id"].as_u64().unwrap() as u32);
    wrap_test_member_in_group(&mut s, id, Xfrm::new(100.0, 100.0, 72.0, 72.0), false);
    s.execute("edit.select", &json!({"ids":[id]})).unwrap();
    assert!(matches!(s.hit_test(Point::new(136.0,100.0),4.0),Some(tools::Hit::Resize{id:hit,handle:1}) if hit==id));
    assert!(matches!(s.hit_test(Point::new(136.0,80.0),4.0),Some(tools::Hit::Rotate{id:hit}) if hit==id));
}

/// Alt-dragging an edited member duplicates it in its own group, preserving slide-space motion.
#[test]
fn grouped_text_alt_drag_duplicates_in_sibling_list() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for nested in [false, true] {
        let mut s = session();
        s.prefs.smart_guides = false;
        s.prefs.snap_to_grid = false;
        let id = ShapeId(
            s.execute("shape.insert", &json!({"preset":"rect","rect":[10,20,120,80],"text":"Original"})).unwrap()["id"].as_u64().unwrap() as u32,
        );
        wrap_test_member_in_group(&mut s, id, Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 240.0, 160.0) }, nested);
        s.execute("text.edit", &json!({"id":id,"at":[0,0]})).unwrap();
        let st = s.doc().unwrap();
        let before = st.doc.clone();
        let original = st.shape(id).unwrap().clone();
        let parent = cmd::parent_transform(st, id);
        let p = parent * Point::new(40.0, 100.0);
        assert!(matches!(s.hit_test(p,1.0),Some(tools::Hit::Frame{id:hit}) if hit==id));
        let delta = Vec2::new(25.0, 35.0);
        for (kind, at) in [(PointerKind::Down, p), (PointerKind::Drag, p + delta), (PointerKind::Up, p + delta)] {
            s.pointer(PointerEvent { kind, x: at.x, y: at.y, tol: 1.0, mods: Mods { alt: true, ..Default::default() }, ..Default::default() })
                .unwrap();
        }
        let st = s.doc().unwrap();
        assert_eq!(st.shape(id).unwrap(), &original);
        assert_eq!(st.selection.shapes.len(), 1);
        let copy = st.selection.shapes[0];
        assert_ne!(copy, id);
        assert_eq!(model::parent_of(st.shapes(), copy), model::parent_of(st.shapes(), id));
        let copied = st.shape(copy).unwrap();
        assert_eq!(copied.text, original.text);
        let a = cmd::shape_to_slide(st, &original) * Point::ZERO;
        let b = cmd::shape_to_slide(st, copied) * Point::ZERO;
        assert!((b - a - delta).hypot() < 1e-8);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// Selection order may differ from draw order; copies preserve both position pairing and stacking.
#[test]
fn grouped_alt_drag_keeps_sibling_stacking_with_reversed_selection() {
    use deckcraft_geom::{Point, Vec2};
    for grouped in [false, true] {
        let mut s = session();
        s.prefs.smart_guides = false;
        s.prefs.snap_to_grid = false;
        let a = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[100,100,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
        let b = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[160,120,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
        if grouped {
            let group = s.execute("arrange.group", &json!({"ids":[a,b]})).unwrap()["id"].clone();
            s.execute("shape.setBounds", &json!({"ids":[group],"x":300,"y":100,"w":320,"h":200})).unwrap();
        }
        // A root member is the grab target: a plain body click on a grouped child selects
        // its container. The mixed selection still duplicates both grouped siblings.
        let grabber = grouped
            .then(|| ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[700,100,100,80]})).unwrap()["id"].as_u64().unwrap() as u32));
        let ids = if let Some(grabber) = grabber { vec![b, a, grabber] } else { vec![b, a] };
        s.execute("edit.select", &json!({"ids":ids})).unwrap();
        let st = s.doc().unwrap();
        let before = st.doc.clone();
        let centers = [a, b].map(|id| cmd::shape_to_slide(st, st.shape(id).unwrap()) * Point::new(50.0, 40.0));
        let at = if grouped { Point::new(750.0, 140.0) } else { centers[1] };
        let delta = Vec2::new(25.0, 35.0);
        for (kind, p) in [(PointerKind::Down, at), (PointerKind::Drag, at + delta), (PointerKind::Up, at + delta)] {
            s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, mods: Mods { alt: true, ..Default::default() }, ..Default::default() }).unwrap();
        }
        let st = s.doc().unwrap();
        let selected = &st.selection.shapes;
        assert_eq!(selected.len(), if grouped { 3 } else { 2 });
        let copies = [selected[1], selected[0]]; // [A', B'] while selection remains [B', A'].
        let mut roots = st.shapes().to_vec();
        let siblings = model::sibling_list_mut(&mut roots, copies[0]).unwrap();
        assert_eq!(siblings.iter().rev().take(2).map(|sh| sh.id).collect::<Vec<_>>(), vec![copies[1], copies[0]]);
        for (id, center) in copies.into_iter().zip(centers) {
            let actual = cmd::shape_to_slide(st, st.shape(id).unwrap()) * Point::new(50.0, 40.0);
            assert!((actual - center - delta).hypot() < 1e-8, "grouped={grouped}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn grown_table_frame_covers_its_drawn_rows() {
    // Rows stored 4 pt tall are drawn taller: the box, its handles and hit tests follow the drawn rows.
    let mut s = session();
    let data = json!([["a", "b"], ["c", "d"], ["e", "f"]]);
    let id = s.execute("insert.table", &json!({"rows": 3, "cols": 2, "rect": [100.0, 100.0, 400.0, 120.0], "data": data})).unwrap()["id"].clone();
    for row in 0..3 {
        s.execute("table.rowHeight", &json!({"id": id, "row": row, "height": 4.0})).unwrap();
    }
    let st = s.doc().unwrap();
    let sh = st.shapes().iter().find(|sh| json!(sh.id) == id).unwrap().clone();
    let deckcraft_model::ShapeKind::Table(t) = &sh.kind else { panic!("not a table") };
    let drawn: f64 = tools::table_rows(st, t).iter().sum();
    assert!(drawn > 12.0, "rows should grow: {drawn}");
    let x = cmd::xfrm_of(&st.doc, &st.selection, &sh);
    assert!((x.h - drawn).abs() < 1e-6, "frame {} vs drawn {drawn}", x.h);
    let below_stored = deckcraft_geom::Point::new(120.0, 100.0 + drawn - 2.0);
    assert!(matches!(s.hit_test(below_stored, 1.0), Some(tools::Hit::Shape { .. })));
}

/// An overlapping selection copies each selected tree once, without changing the original.
#[test]
fn grouped_alt_drag_copies_selected_ancestor_once() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for descendant_first in [false, true] {
        let mut s = session();
        s.prefs.smart_guides = false;
        s.prefs.snap_to_grid = false;
        let child = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[10,20,120,80]})).unwrap()["id"].as_u64().unwrap() as u32);
        wrap_test_member_in_group(&mut s, child, Xfrm::new(300.0, 100.0, 240.0, 160.0), true);
        let ancestor = s.doc().unwrap().shapes().iter().find(|sh| sh.is_group()).unwrap().id;
        let grabber = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[700,100,100,80]})).unwrap()["id"].as_u64().unwrap() as u32);
        let ids = if descendant_first { vec![child, grabber, ancestor] } else { vec![ancestor, grabber, child] };
        s.execute("edit.select", &json!({"ids":ids})).unwrap();
        let st = s.doc().unwrap();
        let before = st.doc.clone();
        let original = st.shape(ancestor).unwrap().clone();
        let child_shape = st.shape(child).unwrap().clone();
        let start = cmd::shape_to_slide(st, &child_shape) * Point::ZERO;
        let at = Point::new(750.0, 140.0);
        let delta = Vec2::new(25.0, 35.0);
        for (kind, p) in [(PointerKind::Down, at), (PointerKind::Drag, at + delta), (PointerKind::Up, at + delta)] {
            s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, mods: Mods { alt: true, ..Default::default() }, ..Default::default() }).unwrap();
        }
        let st = s.doc().unwrap();
        assert_eq!(st.shape(ancestor).unwrap(), &original, "original tree changed");
        assert_eq!(st.selection.shapes.len(), 2, "descendant was copied separately");
        let copied = st.selection.shapes.iter().find_map(|id| st.shape(*id).filter(|sh| sh.is_group())).unwrap();
        let mut copied_child = None;
        model::walk(copied.children(), &mut |sh, _| {
            if sh.name == child_shape.name {
                copied_child = Some(sh.clone());
            }
        });
        let copied_child = copied_child.unwrap();
        assert_eq!(copied_child.xfrm, child_shape.xfrm, "child moved again inside its copied ancestor");
        let end = cmd::shape_to_slide(st, &copied_child) * Point::ZERO;
        assert!((end - start - delta).hypot() < 1e-8, "copy did not follow the slide-space drag");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// A drawn ink segment blocks a caret click between sparse samples; nearby empty space does not.
#[test]
fn grouped_text_click_respects_ink_segments() {
    use deckcraft_geom::{Vec2, Xfrm};
    for nested in [false, true] {
        for covered in [false, true] {
            let (mut s, id, p) = grouped_text_sibling_case(Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 280.0, 30.0) }, nested, true);
            let parent = cmd::parent_transform(s.doc().unwrap(), id);
            let offset = if covered { Vec2::ZERO } else { Vec2::new(0.0, 15.0) };
            let points = [p + offset - Vec2::new(40.0, 0.0), p + offset + Vec2::new(40.0, 0.0)]
                .map(|q| parent.inverse() * q)
                .map(|q| (q.x, q.y, 0.5))
                .to_vec();
            s.edit(|doc, sel| {
                let siblings = model::sibling_list_mut(crate::shapes_mut(doc, sel).unwrap(), id).unwrap();
                let ink = siblings.iter_mut().find(|sh| sh.id != id).unwrap();
                ink.kind = model::ShapeKind::Ink {
                    strokes: vec![model::InkStroke { points, width: 2.0, color: deckcraft_color::Rgba::rgb(0, 0, 0), highlighter: false }],
                };
                Ok(())
            })
            .unwrap();
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
            }
            assert_eq!(s.doc().unwrap().selection.text.as_ref().is_some_and(|t| t.shape == id), !covered, "nested={nested}, covered={covered}");
        }
    }
}

/// A table at (100, 100): columns `cols` wide, rows 40 pt tall, cells holding `data`.
fn table_at(s: &mut Session, cols: &[f64], data: serde_json::Value) -> deckcraft_model::ShapeId {
    let rows = data.as_array().map_or(1, Vec::len);
    let w: f64 = cols.iter().sum();
    let r =
        s.execute("insert.table", &json!({"rows": rows, "cols": cols.len(), "rect": [100.0, 100.0, w, 40.0 * rows as f64], "data": data})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    for (c, cw) in cols.iter().enumerate() {
        s.execute("table.columnWidth", &json!({"id": id, "col": c, "width": cw})).unwrap();
    }
    s.execute("edit.deselect", &json!({})).unwrap();
    id
}

fn table_of(s: &Session, id: deckcraft_model::ShapeId) -> deckcraft_model::Table {
    match &s.doc().unwrap().shape(id).unwrap().kind {
        deckcraft_model::ShapeKind::Table(t) => t.clone(),
        k => panic!("not a table: {k:?}"),
    }
}

fn tev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None }
}

fn text_sel(s: &Session) -> Option<TextSel> {
    s.doc().unwrap().selection.text.clone()
}

/// Slide point of the caret before character `ch` of paragraph `para` in the text being edited.
fn caret_point(s: &Session, para: usize, ch: usize) -> deckcraft_geom::Point {
    let st = s.doc().unwrap();
    text_point(st, st.selection.text.as_ref().unwrap(), para, ch)
}

/// Slide point of the caret before character `ch` of paragraph `para` of text `t`.
fn text_point(st: &DocState, t: &TextSel, para: usize, ch: usize) -> deckcraft_geom::Point {
    let (l, m) = cmd::text::text_frame(st, t).unwrap();
    let (x, top, bot) = l.caret(deckcraft_text::Pos { para, ch }).unwrap();
    m * deckcraft_geom::Point::new(x, (top + bot) / 2.0)
}

#[test]
fn cell_text_is_laid_out_where_the_cell_draws_it() {
    // The caret and hit testing of a cell's text use the cell's rect, not the table's.
    let mut s = session();
    let id = table_at(&mut s, &[200.0, 200.0], json!([["Hello world", "b"], ["c", ""]]));
    s.execute("text.edit", &json!({"id": id, "cell": [0, 1], "at": [0, 0]})).unwrap();
    let c = caret_point(&s, 0, 0);
    assert!(c.x > 300.0 && c.x < 320.0 && c.y > 100.0 && c.y < 140.0, "caret of cell (0, 1) at {c:?}");
    // An empty cell still has a caret.
    s.execute("text.edit", &json!({"id": id, "cell": [1, 1]})).unwrap();
    let c = caret_point(&s, 0, 0);
    assert!(c.x > 300.0 && c.y > 140.0 && c.y < 180.0, "caret of empty cell (1, 1) at {c:?}");
    // Hit testing: the start and the end of "Hello world".
    let st = s.doc().unwrap();
    let t = TextSel { shape: id, cell: Some((0, 0)), ..Default::default() };
    assert_eq!(cmd::text::text_pos_at(st, &t, deckcraft_geom::Point::new(101.0, 115.0)), Some((0, 0)));
    assert_eq!(cmd::text::text_pos_at(st, &t, deckcraft_geom::Point::new(295.0, 115.0)), Some((0, 11)));
}

#[test]
fn double_click_in_a_cell_selects_the_word_clicked() {
    let mut s = session();
    let id = table_at(&mut s, &[200.0, 200.0], json!([["Hello world", "b"], ["c", "d"]]));
    // Where "world" is drawn.
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0]})).unwrap();
    let p = caret_point(&s, 0, 8);
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    // As the UI sends it: press, release, press, double-click (on release), then the release.
    s.pointer(tev(PointerKind::Down, p.x, p.y)).unwrap();
    s.pointer(tev(PointerKind::Up, p.x, p.y)).unwrap();
    assert!(text_sel(&s).is_none(), "a click on an unselected table selects it");
    s.pointer(tev(PointerKind::Down, p.x, p.y)).unwrap();
    s.pointer(tev(PointerKind::DoubleClick, p.x, p.y)).unwrap();
    s.pointer(tev(PointerKind::Up, p.x, p.y)).unwrap();
    let t = text_sel(&s).unwrap();
    assert_eq!((t.cell, t.ordered()), (Some((0, 0)), ((0, 6), (0, 11))), "the word under the double-click");
    // The control channel sends the double-click alone.
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    s.pointer(tev(PointerKind::DoubleClick, p.x, p.y)).unwrap();
    assert_eq!(text_sel(&s).map(|t| t.ordered()), Some(((0, 6), (0, 11))));
}

#[test]
fn clicks_while_editing_a_cell_move_the_caret_between_cells() {
    let mut s = session();
    let id = table_at(&mut s, &[200.0, 200.0], json!([["Hello world", "Second cell"], ["c", "d"]]));
    s.execute("text.edit", &json!({"id": id, "cell": [0, 1], "at": [0, 0]})).unwrap();
    let p6 = caret_point(&s, 0, 6);
    let p11 = caret_point(&s, 0, 11);
    s.execute("text.edit", &json!({"id": id, "cell": [1, 0]})).unwrap();
    // A click in another cell of the table moves the caret there, at the click.
    s.pointer(tev(PointerKind::Down, p6.x, p6.y)).unwrap();
    let t = text_sel(&s).unwrap();
    assert_eq!((t.shape, t.cell, t.caret, t.anchor), (id, Some((0, 1)), (0, 6), (0, 6)));
    // Dragging selects within that cell, even past its edge.
    s.pointer(tev(PointerKind::Drag, p11.x, p11.y)).unwrap();
    s.pointer(tev(PointerKind::Drag, 600.0, p11.y)).unwrap();
    s.pointer(tev(PointerKind::Up, 600.0, p11.y)).unwrap();
    let t = text_sel(&s).unwrap();
    assert_eq!((t.cell, t.ordered()), (Some((0, 1)), ((0, 6), (0, 11))));
    // Shift+click in another cell starts a new caret there instead of extending across cells.
    let shift = Mods { shift: true, ..Default::default() };
    s.pointer(PointerEvent { mods: shift, ..tev(PointerKind::Down, 150.0, 165.0) }).unwrap();
    s.pointer(tev(PointerKind::Up, 150.0, 165.0)).unwrap();
    let t = text_sel(&s).unwrap();
    assert_eq!((t.cell, t.is_range()), (Some((1, 0)), false));
    // Typing goes into the clicked cell.
    s.execute("text.insert", &json!({"text": "X"})).unwrap();
    assert_eq!(table_of(&s, id).cell(1, 0).unwrap().text.text(), "cX");
    // A click outside the table stops editing.
    s.pointer(tev(PointerKind::Down, 50.0, 400.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 50.0, 400.0)).unwrap();
    assert!(text_sel(&s).is_none());
}

/// Editing text in a cell ends a selected cell range, so Delete after leaving the text deletes the
/// table rather than clearing the cells of the old range.
#[test]
fn editing_a_cell_ends_the_selected_cell_range() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    s.execute("table.selectCells", &json!({"id": id, "from": [0, 0], "to": [0, 1]})).unwrap();
    s.execute("text.edit", &json!({"id": id, "cell": [1, 1]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.cells, None);
    s.execute("table.selectCells", &json!({"id": id, "from": [0, 0], "to": [0, 1]})).unwrap();
    s.execute("text.edit", &json!({"notes": true})).unwrap();
    s.execute("text.exit", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.cells, None);
    s.execute("text.edit", &json!({"id": id, "cell": [1, 1]})).unwrap();
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("edit.delete", &json!({})).unwrap();
    assert!(s.doc().unwrap().shape(id).is_none(), "the table is deleted");
}

#[test]
fn table_cell_range_ends_when_its_table_is_no_longer_selected() {
    let mut s = session();
    let first = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let second = table_at(&mut s, &[100.0, 100.0], json!([["e", "f"], ["g", "h"]]));
    s.execute("table.selectCells", &json!({"id": first, "from": [1, 1]})).unwrap();
    s.execute("edit.select", &json!({"ids": [second]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.cells, None);
    s.execute("table.style", &json!({"style": "grid"})).unwrap();
    assert_eq!(table_of(&s, second).style, "grid");
    assert_ne!(table_of(&s, first).style, "grid");

    s.execute("table.selectCells", &json!({"id": first, "from": [1, 1]})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.cells, None);
    let inserted = s.execute("insert.table", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("table.style", &json!({"style": "grid"})).unwrap();
    let id = deckcraft_model::ShapeId(inserted["id"].as_u64().unwrap() as u32);
    assert_eq!(table_of(&s, id).style, "grid");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(table_of(&s, id).style, "grid");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(table_of(&s, id).style, "grid");
}

#[test]
fn named_table_cell_formatting_ignores_another_tables_range_or_caret() {
    use deckcraft_model::text::{Align, Anchor};
    for caret in [false, true] {
        let mut s = session();
        // A real soft wrap gives Line End an upstream affinity; a short final line does not.
        let source = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "source ".repeat(80)]]));
        let target = table_at(&mut s, &[100.0, 100.0], json!([["e", "f"], ["g", "h"]]));
        if caret {
            s.execute("text.edit", &json!({"id": source, "cell": [1, 1], "at": [0, 3]})).unwrap();
            s.execute("text.move", &json!({"to": "lineEnd"})).unwrap();
            assert!(text_sel(&s).unwrap().at_line_end());
        } else {
            s.execute("table.selectCells", &json!({"id": source, "from": [1, 1]})).unwrap();
        }
        let selection = s.doc().unwrap().selection.clone();
        let original = serde_json::to_value(table_of(&s, source)).unwrap();
        for (cmd, params) in [
            ("table.cellFill", json!({"id": target, "none": true})),
            ("table.cellMargins", json!({"id": target, "left": 21})),
            ("table.cellAlign", json!({"id": target, "anchor": "bottom", "align": "center"})),
            ("table.borders", json!({"id": target, "which": "all"})),
        ] {
            s.execute(cmd, &params).unwrap();
        }
        let t = table_of(&s, target);
        for row in &t.rows {
            for cell in &row.cells {
                assert!(matches!(cell.fill, Some(deckcraft_model::Fill::None)));
                assert_eq!(cell.margins.unwrap()[0], 21.0);
                assert_eq!(cell.anchor, Some(Anchor::Bottom));
                assert!(cell.text.paragraphs.iter().all(|p| p.props.align == Some(Align::Center)));
                assert!(cell.borders.iter().all(Option::is_some));
            }
        }
        assert_eq!(serde_json::to_value(table_of(&s, source)).unwrap(), original);
        assert_eq!(s.doc().unwrap().selection, selection);
    }
}

#[test]
fn named_table_indices_ignore_another_tables_range_or_caret() {
    for caret in [false, true] {
        let mut s = session();
        let source = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "source"]]));
        let target = table_at(&mut s, &[100.0, 100.0], json!([["e", "f"], ["g", "h"]]));
        if caret {
            s.execute("text.edit", &json!({"id": source, "cell": [1, 1], "at": [0, 3]})).unwrap();
        } else {
            s.execute("table.selectCells", &json!({"id": source, "from": [1, 1]})).unwrap();
        }
        let selection = s.doc().unwrap().selection.clone();
        let source_before = serde_json::to_value(table_of(&s, source)).unwrap();
        s.execute("table.rowHeight", &json!({"id": target, "height": 55})).unwrap();
        s.execute("table.columnWidth", &json!({"id": target, "width": 77})).unwrap();
        let t = table_of(&s, target);
        assert_eq!((t.rows[0].height, t.rows[1].height), (55.0, 40.0));
        assert_eq!(t.cols, vec![77.0, 100.0]);
        s.execute("table.deleteRow", &json!({"id": target})).unwrap();
        s.execute("table.deleteColumn", &json!({"id": target})).unwrap();
        assert_eq!(table_of(&s, target).cell(0, 0).unwrap().text.text(), "h");
        assert_eq!(s.doc().unwrap().selection, selection, "editing the smaller named table must not clamp the source caret");
        assert_eq!(serde_json::to_value(table_of(&s, source)).unwrap(), source_before);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(table_of(&s, target).n_cols(), 2);
        assert_eq!(s.doc().unwrap().selection, selection);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(table_of(&s, target).cell(0, 0).unwrap().text.text(), "h");
        assert_eq!(s.doc().unwrap().selection, selection);
    }
}

#[test]
fn table_dimension_edits_still_clamp_their_own_caret() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "source"]]));
    s.execute("text.edit", &json!({"id": id, "cell": [1, 1], "at": [0, 3]})).unwrap();
    s.execute("table.deleteRow", &json!({"id": id, "row": 1})).unwrap();
    let caret = text_sel(&s).unwrap();
    assert_eq!((caret.cell, caret.anchor, caret.caret), (Some((0, 1)), (0, 0), (0, 0)));
    s.execute("table.deleteColumn", &json!({"id": id, "col": 1})).unwrap();
    let caret = text_sel(&s).unwrap();
    assert_eq!((caret.cell, caret.anchor, caret.caret), (Some((0, 0)), (0, 0), (0, 0)));
}

#[test]
fn table_merge_and_split_only_use_the_target_tables_selection() {
    let mut s = session();
    let source = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let target = table_at(&mut s, &[100.0, 100.0], json!([["e", "f"], ["g", "h"]]));
    s.execute("table.selectCells", &json!({"id": source, "from": [0, 0], "to": [0, 1]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let history = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    assert!(s.execute("table.merge", &json!({"id": target})).is_err());
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len()), history);
    s.execute("table.merge", &json!({"id": target, "from": [0, 0], "to": [0, 1]})).unwrap();
    s.execute("text.edit", &json!({"id": source, "cell": [1, 1]})).unwrap();
    s.execute("table.split", &json!({"id": target})).unwrap();
    assert_eq!(table_of(&s, target).cell(0, 0).unwrap().grid_span, 1);
    assert_eq!(text_sel(&s).unwrap().cell, Some((1, 1)));
    // A range still formats and merges its own table.
    s.execute("table.selectCells", &json!({"id": source, "from": [0, 0], "to": [0, 1]})).unwrap();
    s.execute("table.cellFill", &json!({"none": true})).unwrap();
    let t = table_of(&s, source);
    assert!(t.cell(0, 0).unwrap().fill.is_some() && t.cell(0, 1).unwrap().fill.is_some());
    assert!(t.cell(1, 0).unwrap().fill.is_none() && t.cell(1, 1).unwrap().fill.is_none());
    s.execute("table.merge", &json!({})).unwrap();
    assert_eq!(table_of(&s, source).cell(0, 0).unwrap().grid_span, 2);
}

#[test]
fn invalid_named_table_edits_keep_other_tables_selection_data_and_history() {
    let mut s = session();
    let source = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "source"]]));
    s.execute("table.rowHeight", &json!({"id": source, "row": 0, "height": 55})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.edit", &json!({"id": source, "cell": [1, 1], "at": [0, 3]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let history = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    for (cmd, params) in [
        ("table.cellFill", json!({"id": u32::MAX, "none": true})),
        ("table.deleteRow", json!({"id": u32::MAX})),
        ("table.rowHeight", json!({"id": u32::MAX, "height": 70})),
        ("table.merge", json!({"id": u32::MAX, "from": [0, 0], "to": [0, 1]})),
    ] {
        assert!(s.execute(cmd, &params).is_err(), "{cmd}");
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "{cmd}");
        assert_eq!(s.doc().unwrap().selection, selection, "{cmd}");
        assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len()), history, "{cmd}");
    }
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(table_of(&s, source).rows[0].height, 55.0);
}

#[test]
fn dragging_across_cells_selects_a_range_of_cells() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0, 100.0], json!([["a", "b", "c"], ["d", "e", "f"], ["g", "h", "i"]]));
    // The middle of cell (r, c): the table's top-left is (100, 100), rows are 40 pt high.
    let mid = |r: usize, c: usize| (150.0 + 100.0 * c as f64, 120.0 + 40.0 * r as f64);
    let cells = |s: &Session| s.doc().unwrap().selection.cells;
    let drag = |s: &mut Session, kind, (x, y): (f64, f64)| s.pointer(tev(kind, x, y)).unwrap();
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0]})).unwrap();
    drag(&mut s, PointerKind::Down, mid(0, 0));
    drag(&mut s, PointerKind::Drag, mid(1, 1));
    assert_eq!(cells(&s), Some((id, (0, 0), (1, 1))), "leaving the cell selects whole cells");
    assert!(text_sel(&s).is_none());
    assert_eq!(s.doc().unwrap().selection.shapes, vec![id]);
    // Back in the cell the drag started in, it selects text there again.
    drag(&mut s, PointerKind::Drag, mid(0, 0));
    assert_eq!((cells(&s), text_sel(&s).and_then(|t| t.cell)), (None, Some((0, 0))));
    drag(&mut s, PointerKind::Drag, mid(2, 1));
    drag(&mut s, PointerKind::Up, mid(2, 1));
    assert_eq!(cells(&s), Some((id, (0, 0), (2, 1))));
    // Shift+arrow moves the range's far corner.
    let shift = Mods { shift: true, ..Default::default() };
    s.key("ArrowRight", shift).unwrap();
    assert_eq!(cells(&s), Some((id, (0, 0), (2, 2))));
    s.key("ArrowUp", shift).unwrap();
    assert_eq!(cells(&s), Some((id, (0, 0), (1, 2))));
    let x = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
    assert_eq!((x.x, x.y), (100.0, 100.0), "Shift+arrow doesn't move the table");
    // Formatting applies to the selected cells only.
    s.execute("format.bold", &json!({})).unwrap();
    s.execute("format.alignCenter", &json!({})).unwrap();
    let t = table_of(&s, id);
    let bold = |r: usize, c: usize| t.cell(r, c).unwrap().text.paragraphs[0].runs[0].props.bold == Some(true);
    assert!(bold(0, 0) && bold(1, 2) && !bold(2, 0) && !bold(2, 2), "{t:?}");
    let centered = |r: usize, c: usize| t.cell(r, c).unwrap().text.paragraphs[0].props.align.is_some();
    assert!(centered(1, 1) && !centered(2, 1));
    // Delete clears their text and keeps the table and the other cells.
    s.key("Delete", Mods::default()).unwrap();
    let t = table_of(&s, id);
    let texts: Vec<String> = (0..3).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| t.cell(r, c).unwrap().text.text()).collect();
    assert_eq!(texts, ["", "", "", "", "", "", "g", "h", "i"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(table_of(&s, id).cell(0, 0).unwrap().text.text(), "a");
    // Cut puts the cells' text on the clipboard, a tab between cells and a line per row, and
    // clears them.
    let r = s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(r["text"], "a\tb\tc\nd\te\tf");
    assert!(s.clipboard.shapes.is_empty());
    assert_eq!(s.clipboard.text.as_ref().map(|b| b.paragraphs.len()), Some(2));
    assert_eq!(table_of(&s, id).cell(1, 1).unwrap().text.text(), "");
    assert_eq!(table_of(&s, id).cell(2, 1).unwrap().text.text(), "h");
    s.execute("edit.undo", &json!({})).unwrap();
    // A click in the table puts the caret in the clicked cell and ends the range.
    drag(&mut s, PointerKind::Down, mid(2, 2));
    drag(&mut s, PointerKind::Up, mid(2, 2));
    assert_eq!((cells(&s), text_sel(&s).and_then(|t| t.cell)), (None, Some((2, 2))));
    // A range that reaches into a merged cell takes all of it.
    s.execute("table.merge", &json!({"id": id, "from": [0, 1], "to": [0, 2]})).unwrap();
    s.execute("text.edit", &json!({"id": id, "cell": [1, 0]})).unwrap();
    drag(&mut s, PointerKind::Down, mid(1, 0));
    drag(&mut s, PointerKind::Drag, mid(0, 1));
    drag(&mut s, PointerKind::Up, mid(0, 1));
    assert_eq!(cells(&s), Some((id, (1, 0), (0, 1))));
    let range = |s: &Session| cmd::table::selected_range(cells(s), id, &table_of(s, id));
    assert_eq!(range(&s), Some(((0, 0), (1, 2))));
    // Shift+arrow keeps the cell the range started from: Shift+Down moves the end to row 1, so the
    // range no longer includes the merged cell in row 0.
    s.key("ArrowDown", shift).unwrap();
    assert_eq!(range(&s), Some(((1, 0), (1, 1))));
    // Cut of a cell a merge covers takes the whole merged cell, and clears what it copied.
    let merged = table_of(&s, id).cell(0, 1).unwrap().text.text();
    assert!(!merged.is_empty());
    s.execute("table.selectCells", &json!({"id": id, "from": [0, 2], "to": [0, 2]})).unwrap();
    let r = s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(r["text"].as_str(), Some(merged.as_str()));
    assert_eq!(table_of(&s, id).cell(0, 1).unwrap().text.text(), "");
    // Delete naming a shape deletes that shape, cells selected or not.
    s.execute("table.selectCells", &json!({"id": id, "from": [1, 1], "to": [2, 2]})).unwrap();
    s.execute("edit.delete", &json!({"id": id})).unwrap();
    assert!(s.doc().unwrap().shape(id).is_none());
    // A span past the table's edge (from a file) stops at the edge.
    let mut t = deckcraft_model::Table::new(3, 3, 300.0, 40.0);
    (t.rows[0].cells[0].row_span, t.rows[0].cells[0].grid_span) = (u32::MAX, u32::MAX);
    assert_eq!(cmd::table::cell_block(&t, (1, 1), (2, 2)), ((0, 0), (2, 2)));
}

#[test]
fn pressing_a_table_outside_its_cells_with_a_range_selected_moves_the_table() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let drag = |s: &mut Session, kind, x: f64, y: f64| s.pointer(tev(kind, x, y)).unwrap();
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0]})).unwrap();
    drag(&mut s, PointerKind::Down, 150.0, 120.0);
    drag(&mut s, PointerKind::Drag, 250.0, 160.0);
    drag(&mut s, PointerKind::Up, 250.0, 160.0);
    assert_eq!(s.doc().unwrap().selection.cells, Some((id, (0, 0), (1, 1))));
    // Just left of the table's edge, where a press still hits the table but no cell.
    drag(&mut s, PointerKind::Down, 98.0, 120.0);
    assert_eq!(s.doc().unwrap().selection.cells, None, "the range ends");
    drag(&mut s, PointerKind::Drag, 148.0, 170.0);
    drag(&mut s, PointerKind::Up, 148.0, 170.0);
    let st = s.doc().unwrap();
    assert!(st.selection.text.is_none());
    assert_eq!(st.selection.shapes, vec![id]);
    let x = st.shape(id).unwrap().xfrm.unwrap();
    assert!((x.x - 150.0).abs() < 10.0 && (x.y - 150.0).abs() < 10.0, "the table moves: {x:?}");
    // A click (no drag) there keeps the table selected and puts no caret in the nearest cell.
    let (x0, y0) = (x.x - 2.0, x.y + 20.0);
    drag(&mut s, PointerKind::Down, x0, y0);
    drag(&mut s, PointerKind::Up, x0, y0);
    let st = s.doc().unwrap();
    assert_eq!((st.selection.shapes.clone(), st.selection.text.is_none()), (vec![id], true));
}

#[test]
fn a_click_in_a_selected_table_enters_the_clicked_cell() {
    let mut s = session();
    let id = table_at(&mut s, &[200.0, 200.0], json!([["a", "b"], ["c", "Hello world"]]));
    s.pointer(tev(PointerKind::Down, 350.0, 160.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 350.0, 160.0)).unwrap();
    assert_eq!((s.doc().unwrap().selection.shapes.clone(), text_sel(&s)), (vec![id], None), "the first click selects the table");
    let st = s.doc().unwrap();
    let p = text_point(st, &TextSel { shape: id, cell: Some((1, 1)), ..Default::default() }, 0, 6);
    s.pointer(tev(PointerKind::Down, p.x, p.y)).unwrap();
    s.pointer(tev(PointerKind::Up, p.x, p.y)).unwrap();
    let t = text_sel(&s).unwrap();
    assert_eq!((t.cell, t.caret), (Some((1, 1)), (0, 6)), "caret at the click");
    // Dragging a selected table still moves it.
    s.execute("text.exit", &json!({})).unwrap();
    s.pointer(tev(PointerKind::Down, 150.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 170.0, 130.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 170.0, 130.0)).unwrap();
    assert!(text_sel(&s).is_none());
    assert_ne!(s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().x, 100.0);
}

#[test]
fn caret_moves_by_line_in_a_wrapped_cell() {
    let mut s = session();
    let id = table_at(&mut s, &[90.0, 200.0], json!([["one two three four five six seven", "b"]]));
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0], "at": [0, 0]})).unwrap();
    s.execute("text.move", &json!({"to": "down"})).unwrap();
    let down = text_sel(&s).unwrap().caret;
    assert!(down.0 == 0 && down.1 > 0, "down goes to the next line of the paragraph: {down:?}");
    s.execute("text.move", &json!({"to": "lineEnd"})).unwrap();
    let end = text_sel(&s).unwrap().caret;
    assert!(end.1 > down.1 && end.1 < 33, "end of the second line: {end:?}");
    s.execute("text.move", &json!({"to": "up"})).unwrap();
    assert!(text_sel(&s).unwrap().caret.1 < down.1);
}

#[test]
fn table_borders_are_hit_where_they_are_drawn() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0, 100.0], json!([["a", "b", "c"], ["d", "e", "f"]]));
    let hit = |s: &Session, x: f64, y: f64| s.hit_test(deckcraft_geom::Point::new(x, y), 3.0);
    assert_eq!(hit(&s, 201.0, 125.0), Some(tools::Hit::TableColumn { id, col: 0 }));
    assert_eq!(hit(&s, 400.0, 125.0), Some(tools::Hit::TableColumn { id, col: 2 }), "the right edge");
    assert_eq!(hit(&s, 150.0, 139.0), Some(tools::Hit::TableRow { id, row: 0 }));
    assert_eq!(hit(&s, 150.0, 181.0), Some(tools::Hit::TableRow { id, row: 1 }), "the bottom edge");
    assert!(matches!(hit(&s, 100.0, 125.0), Some(tools::Hit::Shape { .. })), "the left edge moves the table");
    assert!(matches!(hit(&s, 150.0, 125.0), Some(tools::Hit::Shape { .. })));
    // Hovering a border shows it (the UI picks the resize cursor from the hover).
    s.pointer(tev(PointerKind::Move, 300.0, 170.0)).unwrap();
    assert_eq!(s.tool.hover, Some(tools::Hit::TableColumn { id, col: 1 }));
    // A border inside a merged cell isn't there.
    s.execute("table.merge", &json!({"id": id, "from": [0, 0], "to": [0, 1]})).unwrap();
    assert!(matches!(hit(&s, 200.0, 120.0), Some(tools::Hit::Shape { .. })));
    assert_eq!(hit(&s, 200.0, 160.0), Some(tools::Hit::TableColumn { id, col: 0 }));
}

#[test]
fn dragging_column_borders_resizes_columns() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0, 100.0], json!([["a", "b", "c"], ["d", "e", "f"]]));
    let undo_depth = s.doc().unwrap().history.undo.len();
    // An inner border: the two columns share the change, the table keeps its width.
    s.pointer(tev(PointerKind::Down, 200.0, 125.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 215.0, 125.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 230.0, 128.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 230.0, 128.0)).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![130.0, 70.0, 100.0]);
    assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().w, 300.0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_depth + 1, "one undo step per drag");
    // Columns don't collapse.
    s.pointer(tev(PointerKind::Down, 230.0, 125.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 500.0, 125.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 500.0, 125.0)).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![200.0 - cmd::table::MIN_COLUMN_WIDTH, cmd::table::MIN_COLUMN_WIDTH, 100.0]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![100.0, 100.0, 100.0]);
    // The right edge: the last column and the table get wider.
    s.pointer(tev(PointerKind::Down, 400.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 450.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 450.0, 120.0)).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![100.0, 100.0, 150.0]);
    assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().w, 350.0);
    // A click on a border without dragging changes nothing.
    let before = s.doc().unwrap().doc.clone();
    s.pointer(tev(PointerKind::Down, 200.0, 125.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 200.0, 125.0)).unwrap();
    assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
}

#[test]
fn dragging_a_row_border_sets_the_row_height() {
    let mut s = session();
    let id = table_at(&mut s, &[200.0, 200.0], json!([["a", "b"], ["c", "d"]]));
    let drawn = |s: &Session| {
        let st = s.doc().unwrap();
        tools::table_rows(st, &table_of(s, id))
    };
    s.pointer(tev(PointerKind::Down, 150.0, 140.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 150.0, 170.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 150.0, 170.0)).unwrap();
    assert_eq!(drawn(&s), vec![70.0, 40.0]);
    let st = s.doc().unwrap();
    assert_eq!(cmd::xfrm_of(&st.doc, &st.selection, st.shape(id).unwrap()).h, 110.0, "the table grows");
    // Rows still fit their text: dragging the border up stops at the text.
    s.pointer(tev(PointerKind::Down, 150.0, 170.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 150.0, 60.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 150.0, 60.0)).unwrap();
    let h = drawn(&s)[0];
    assert!(h > 10.0 && h < 40.0, "row 0 shrinks to its text: {h}");
    // The bottom edge sizes the last row.
    let bottom = 100.0 + drawn(&s).iter().sum::<f64>();
    s.pointer(tev(PointerKind::Down, 150.0, bottom)).unwrap();
    s.pointer(tev(PointerKind::Drag, 150.0, bottom + 20.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 150.0, bottom + 20.0)).unwrap();
    assert_eq!(drawn(&s)[1], 60.0);
}

#[test]
fn dragging_a_border_while_editing_a_cell_keeps_editing() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"]]));
    s.execute("text.edit", &json!({"id": id, "cell": [0, 1]})).unwrap();
    s.pointer(tev(PointerKind::Down, 200.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 180.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 180.0, 120.0)).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![80.0, 120.0]);
    assert_eq!(text_sel(&s).and_then(|t| t.cell), Some((0, 1)));
}

#[test]
fn column_width_can_keep_the_table_width() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0, 100.0], json!([["a", "b", "c"]]));
    s.execute("table.columnWidth", &json!({"id": id, "col": 1, "width": 150.0, "keepTotal": true})).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![100.0, 150.0, 50.0]);
    s.execute("table.columnWidth", &json!({"id": id, "col": 1, "width": 1000.0, "keepTotal": true})).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![100.0, 200.0 - cmd::table::MIN_COLUMN_WIDTH, cmd::table::MIN_COLUMN_WIDTH]);
    // The last column has no neighbour: the table changes width.
    s.execute("table.columnWidth", &json!({"id": id, "col": 2, "width": 80.0, "keepTotal": true})).unwrap();
    assert_eq!(s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().w, 100.0 + (200.0 - cmd::table::MIN_COLUMN_WIDTH) + 80.0);
}

#[test]
fn rotated_tables_hit_the_cell_under_the_pointer() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    // `shape.rotate` refuses a table; a .deckcraft file saved earlier may still hold a rotated one.
    s.edit(|doc, _| {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        deckcraft_model::find_shape_mut(&mut slide.shapes, id).unwrap().xfrm.as_mut().unwrap().rot = 90.0;
        Ok(())
    })
    .unwrap();
    let st = s.doc().unwrap();
    let f = cmd::table::table_frame(st, st.shape(id).unwrap()).unwrap();
    let p = f.affine * deckcraft_geom::Point::new(150.0, 60.0);
    s.pointer(tev(PointerKind::DoubleClick, p.x, p.y)).unwrap();
    assert_eq!(text_sel(&s).and_then(|t| t.cell), Some((1, 1)));
}

#[test]
fn tab_moves_between_cells_skipping_merged_ones() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0, 100.0], json!([["a", "b", "c"], ["d", "e", "f"]]));
    s.execute("table.merge", &json!({"id": id, "from": [0, 0], "to": [0, 1]})).unwrap();
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0]})).unwrap();
    let cell = |s: &Session| text_sel(s).and_then(|t| t.cell);
    let shift = Mods { shift: true, ..Default::default() };
    s.key("Tab", Mods::default()).unwrap();
    assert_eq!(cell(&s), Some((0, 2)), "the cell under the merge is skipped");
    s.key("Tab", shift).unwrap();
    assert_eq!(cell(&s), Some((0, 0)));
    s.key("Tab", shift).unwrap();
    assert_eq!(cell(&s), Some((0, 0)), "Shift+Tab in the first cell stays");
    s.execute("text.edit", &json!({"id": id, "cell": [1, 2]})).unwrap();
    s.key("Tab", Mods::default()).unwrap();
    assert_eq!((cell(&s), table_of(&s, id).n_rows()), (Some((2, 0)), 3), "Tab in the last cell adds a row");
}

#[test]
fn format_paragraph_align_names_match_format_align() {
    use deckcraft_model::text::Align;
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    let para = |s: &Session| s.doc().unwrap().current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.align;
    for (name, want) in [
        ("justLow", Align::JustLow),
        ("justifyLow", Align::JustLow),
        ("thaiDist", Align::ThaiDistributed),
        ("ctr", Align::Center),
        ("centre", Align::Center),
        ("r", Align::Right),
        ("just", Align::Justify),
        ("dist", Align::Distributed),
        ("distributed", Align::Distributed),
        ("left", Align::Left),
    ] {
        s.execute("format.paragraph", &json!({"align": name})).unwrap();
        assert_eq!(para(&s), Some(want), "{name}");
    }
    assert!(s.execute("format.paragraph", &json!({"align": "bogus"})).is_err());
}

#[test]
fn right_to_left_paragraphs() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    // Explicitly left-to-right first, so typing Arabic doesn't already turn it right-to-left (#169).
    s.execute("format.rtl", &json!({"on": false})).unwrap();
    s.execute("text.insert", &json!({"text": "سنة 2024 (Retrait) فقط"})).unwrap();
    s.execute("format.rtl", &json!({})).unwrap();
    let para = |s: &Session| s.doc().unwrap().current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.clone();
    assert_eq!(para(&s).rtl, Some(true));
    // Left (the default) becomes right: the text stays at its start edge.
    assert_eq!(para(&s).align, Some(deckcraft_model::text::Align::Right));
    s.execute("format.align", &json!({"align": "justifyLow"})).unwrap();
    assert_eq!(para(&s).align, Some(deckcraft_model::text::Align::JustLow));
    // Toggling back keeps a justified alignment.
    s.execute("format.rtl", &json!({})).unwrap();
    assert_eq!(para(&s).rtl, Some(false));
    assert_eq!(para(&s).align, Some(deckcraft_model::text::Align::JustLow));
    s.execute("format.rtl", &json!({"on": true})).unwrap();
    s.execute("format.alignLeft", &json!({})).unwrap();
    s.execute("format.rtl", &json!({"on": false})).unwrap();
    assert_eq!(para(&s).align, Some(deckcraft_model::text::Align::Right));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(para(&s).rtl, Some(true));
}

#[test]
fn typing_kurdish_or_arabic_auto_detects_rtl_and_advances_caret_smoothly() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();

    let mut first_x = None;
    let mut last_x = 0.0;

    // Type Kurdish sentence character-by-character: "من ناوم هێڤاره"
    for ch in ["م", "ن", " ", "ن", "ا", "و", "م", " ", "ه", "ێ", "ڤ", "ا", "ر", "ه"] {
        s.execute("text.insert", &json!({"text": ch})).unwrap();
        let st = s.doc().unwrap();
        let t = st.selection.text.as_ref().unwrap();
        let l = super::cmd::text::layout_for(st, t).unwrap();
        let (cx, ..) = l.caret(deckcraft_text::Pos { para: t.caret.0, ch: t.caret.1 }).unwrap();

        if first_x.is_none() {
            first_x = Some(cx);
        }
        last_x = cx;

        // The title is centred: the caret must NOT jump back to the left margin (~7.2 pt).
        assert!(cx > 100.0, "caret should not jump to left margin: {cx}");
    }

    // Caret advances leftwards overall as text is appended
    assert!(last_x < first_x.unwrap(), "caret should advance leftwards: last={last_x} first={:?}", first_x);
    let para = s.doc().unwrap().current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.clone();
    assert_eq!(para.rtl, Some(true), "auto-detected as RTL");
    assert_eq!(para.align, None, "the title keeps the alignment it inherits");

    // A text box inherits the deck's default (left) alignment, which it keeps too.
    s.execute("text.exit", &json!({})).ok();
    let id = s.execute("insert.textBox", &json!({"rect": [10, 10, 300, 100], "text": ""})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("text.insert", &json!({"text": "مرحبا"})).unwrap();
    let st = s.doc().unwrap();
    let sh = st.shape(deckcraft_model::ShapeId(id as u32)).unwrap();
    let para = sh.text.as_ref().unwrap().paragraphs[0].props.clone();
    assert_eq!(para.rtl, Some(true));
    assert_eq!(para.align, None, "the text box keeps the alignment it inherits");
}

#[test]
fn explicit_ltr_override_is_preserved_when_typing_rtl() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("format.rtl", &json!({"on": false})).unwrap();
    s.execute("text.insert", &json!({"text": "مرحبا"})).unwrap();
    let para = s.doc().unwrap().current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.clone();
    assert_eq!(para.rtl, Some(false), "user explicit LTR is preserved");
}

#[test]
fn header_footer_fixed_date_is_the_slides_own_text() {
    use deckcraft_model::text::RunKind;
    let mut s = session();
    let date = |s: &Session| {
        let slide = s.doc().unwrap().current_slide().unwrap();
        slide.shapes.iter().find(|x| x.ph_type() == Some(deckcraft_model::PhType::Date)).and_then(|x| x.text.clone()).unwrap()
    };
    let kind = |s: &Session| date(s).paragraphs[0].runs[0].kind.clone();
    // Automatic: a date field, saved with today's date.
    s.execute("design.headerFooter", &json!({"date": true})).unwrap();
    assert_eq!(kind(&s), RunKind::Field { field: "datetime1".into() });
    assert_eq!(date(&s).text().matches('/').count(), 2, "M/D/YYYY");
    // Fixed: plain text in the slide's own placeholder (other slides' fields aren't affected).
    s.execute("design.headerFooter", &json!({"date": true, "dateText": "Launch day"})).unwrap();
    assert_eq!((kind(&s), date(&s).text()), (RunKind::Text, "Launch day".to_string()));
    // Back to automatic.
    s.execute("design.headerFooter", &json!({"date": true, "dateText": ""})).unwrap();
    assert!(matches!(kind(&s), RunKind::Field { .. }));
    // A new date field is saved with the date it shows.
    s.execute("text.edit", &json!({"id": s.doc().unwrap().current_slide().unwrap().shapes[0].id.0})).unwrap();
    s.execute("text.insert", &json!({"text": "Updated "})).unwrap();
    s.execute("insert.dateTime", &json!({"format": "datetime10"})).unwrap();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].text.clone().unwrap();
    let run = title.paragraphs[0].runs.iter().find(|r| matches!(r.kind, RunKind::Field { .. })).cloned().unwrap();
    assert!(run.text.contains(':'), "H:mm {run:?}");
}

/// (text, linked?) of each run in the first paragraph of the current slide's title.
fn title_runs(s: &Session) -> Vec<(String, bool)> {
    let sh = &s.doc().unwrap().current_slide().unwrap().shapes[0];
    let p = &sh.text.as_ref().unwrap().paragraphs[0];
    p.runs.iter().map(|r| (r.text.clone(), r.props.link.is_some())).collect()
}

#[test]
fn hyperlink_with_a_bare_caret_inserts_the_address() {
    // #31: with the caret at the end of the text, Insert Hyperlink used to format an empty range
    // and change nothing.
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "See "})).unwrap();
    s.execute("insert.hyperlink", &json!({"url": "https://example.org"})).unwrap();
    s.execute("text.insert", &json!({"text": " now"})).unwrap();
    assert_eq!(
        title_runs(&s),
        vec![("See ".into(), false), ("https://example.org".into(), true), (" now".into(), false)],
        "the address is inserted as a link, and typing after it doesn't extend it"
    );
}

#[test]
fn hyperlink_display_text_and_targets() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("insert.hyperlink", &json!({"url": "mailto:a@b.org"})).unwrap();
    assert_eq!(title_runs(&s), vec![("a@b.org".into(), true)], "email links show the address without mailto:");
    s.execute("text.insert", &json!({"text": " "})).unwrap();
    s.execute("insert.hyperlink", &json!({"slide": 0, "text": "start"})).unwrap();
    assert_eq!(title_runs(&s), vec![("a@b.org".into(), true), (" ".into(), false), ("start".into(), true)]);
}

#[test]
fn hyperlink_on_a_word_or_shape_links_it() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "Hello world"})).unwrap();
    s.execute("text.move", &json!({"to": "left"})).unwrap();
    s.execute("insert.hyperlink", &json!({"url": "https://example.org"})).unwrap();
    assert_eq!(title_runs(&s), vec![("Hello ".into(), false), ("world".into(), true)], "a caret inside a word links the word");
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("insert.hyperlink", &json!({"url": "https://example.org"})).unwrap();
    assert!(s.doc().unwrap().current_slide().unwrap().shapes[0].click.is_some(), "a selected shape gets the link as its click action");
}

#[test]
fn hyperlink_can_keep_highlight_click() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("insert.hyperlink", &json!({"url": "https://example.org", "tooltip": "tip", "highlightClick": true})).unwrap();
    let click = s.doc().unwrap().current_slide().unwrap().shapes[0].click.clone().unwrap();
    assert_eq!(click.tooltip, "tip");
    assert!(click.highlight_click);
    assert_eq!(click.action, model::text::Action::Url { url: "https://example.org".into() });
    s.execute("insert.hyperlink", &json!({"url": "https://example.org"})).unwrap();
    let click = s.doc().unwrap().current_slide().unwrap().shapes[0].click.clone().unwrap();
    assert!(!click.highlight_click, "omitting the flag still stores false");
}

/// A .pptx (base64) whose first slide's title is set in `font`.
fn deck_in_font(font: &str) -> String {
    let mut p = deckcraft_model::Presentation::default();
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    let mut body = deckcraft_model::text::TextBody::from_text("Hello");
    body.paragraphs[0].runs[0].props.font = Some(font.into());
    slide.shapes[0].text = Some(body);
    crate::cmd::base64_encode(&crate::cmd::file::save_bytes(&p, "pptx").unwrap())
}

#[test]
fn opening_a_file_lists_the_fonts_it_uses_that_are_missing() {
    let mut s = Session::with_new();
    let r = s.execute("file.openBytes", &json!({"name": "a.pptx", "data": deck_in_font("Qqq Nonexistent Sans")})).unwrap();
    assert_eq!(r["missingFonts"], json!(["Qqq Nonexistent Sans"]));
    assert_eq!(s.doc().unwrap().missing_fonts, vec!["Qqq Nonexistent Sans".to_string()]);
    // A font that is there (bundled or installed) isn't listed; new documents list nothing.
    let have = deckcraft_fonts::FontDb::global().face(deckcraft_fonts::FALLBACK_FAMILY, "Regular").family.clone();
    let r = s.execute("file.openBytes", &json!({"name": "b.pptx", "data": deck_in_font(&have)})).unwrap();
    assert_eq!(r["missingFonts"], json!([]));
    s.execute("file.new", &json!({})).unwrap();
    assert!(s.doc().unwrap().missing_fonts.is_empty());
}

#[test]
fn a_macos_hidden_system_font_is_not_reported_missing() {
    let mut s = Session::with_new();
    let r = s.execute("file.openBytes", &json!({"name": "a.pptx", "data": deck_in_font(".SF NS")})).unwrap();
    assert_eq!(r["missingFonts"], json!([]));
    assert!(s.doc().unwrap().missing_fonts.is_empty());
}

#[test]
fn an_embedded_face_is_used_when_the_machine_lacks_it() {
    let mut p = deckcraft_model::Presentation::default();
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    let mut body = deckcraft_model::text::TextBody::from_text("Hello");
    body.paragraphs[0].runs[0].props.font = Some("DeckCraft Colr Squares".into());
    slide.shapes[0].text = Some(body);
    let id = p
        .add_media("font1.fntdata", "application/x-fontdata", include_bytes!("../../render/tests/fixtures/colr-squares.ttf").to_vec())
        .expect("media");
    p.embedded_fonts.push(deckcraft_model::EmbeddedFont { typeface: "DeckCraft Colr Squares".into(), regular: Some(id), ..Default::default() });
    let data = crate::cmd::base64_encode(&crate::cmd::file::save_bytes(&p, "pptx").unwrap());
    let mut s = Session::with_new();
    let r = s.execute("file.openBytes", &json!({"name": "fonts.pptx", "data": data})).unwrap();
    assert_eq!(r["missingFonts"], json!([]));
    let font = s.doc().unwrap().doc.embedded_fonts.first().unwrap();
    assert_eq!(font.typeface, "DeckCraft Colr Squares");
    assert!(font.regular.is_some());
}

#[test]
fn clicks_in_flipped_shapes_hit_the_text_where_it_is_drawn() {
    // Flips don't mirror text, so a click lands on the character drawn under it.
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 400, 100], "text": "Hello flipped world"})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    let pos = |s: &Session, x: f64, y: f64| {
        let st = s.doc().unwrap();
        tools::text_pos(st, st.shape(id).unwrap(), deckcraft_geom::Point::new(x, y))
    };
    let xs = [240.0, 300.0, 360.0];
    let plain = xs.map(|x| pos(&s, x, 150.0));
    assert!(plain[0].1 < plain[1].1 && plain[1].1 < plain[2].1, "{plain:?}");
    s.execute("shape.flip", &json!({"axis": "horizontal"})).unwrap();
    assert_eq!(xs.map(|x| pos(&s, x, 150.0)), plain);
    // flipV turns the text 180° about the box centre (300, 150).
    s.execute("shape.flip", &json!({"axis": "horizontal"})).unwrap();
    s.execute("shape.flip", &json!({"axis": "vertical"})).unwrap();
    assert_eq!(xs.map(|x| pos(&s, 600.0 - x, 150.0)), plain);
}

#[test]
fn inserted_hyperlinks_look_like_links() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "Read the docs"})).unwrap();
    s.execute("text.move", &json!({"to": "wordLeft", "extend": true})).unwrap();
    assert_eq!(s.execute("format.state", &json!({})).unwrap()["underline"], false);
    s.execute("insert.hyperlink", &json!({"url": "https://example.org"})).unwrap();
    // Underlined (and hlink-coloured: same resolution as files) without touching the run's own props.
    assert_eq!(s.execute("format.state", &json!({})).unwrap()["underline"], true);
    let body = s.doc().unwrap().current_slide().unwrap().shapes[0].text.clone().unwrap();
    let run = body.paragraphs[0].runs.iter().find(|r| r.props.link.is_some()).unwrap();
    assert!(run.props.fill.is_none() && run.props.underline.is_none(), "{run:?}");
    // Underline off is the run's own u="none", as in PowerPoint.
    s.execute("format.underline", &json!({})).unwrap();
    assert_eq!(s.execute("format.state", &json!({})).unwrap()["underline"], false);
}

/// #270: shapes off the slide (in the editor's pasteboard) are hit, selected, moved and marqueed
/// like any other; one can be dragged back onto the slide or out of it.
#[test]
fn shapes_off_the_slide_can_be_selected_and_moved() {
    let mut s = session();
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    let off = s.execute("shape.insert", &json!({"preset": "rect", "rect": [1000.0, 100.0, 120.0, 80.0]})).unwrap()["id"].as_u64().unwrap();
    let half = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [-60.0, 300.0, 120.0, 80.0]})).unwrap()["id"].as_u64().unwrap();
    // Inserting off the slide keeps the box where it was asked for.
    assert_eq!(s.execute("shape.inspect", &json!({"id": off})).unwrap()["box"]["x"], 1000.0);
    s.execute("edit.select", &json!({"ids": []})).unwrap();
    let ev = |kind, x, y| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    // Hover and click wholly off the slide.
    assert!(matches!(s.hit_test(deckcraft_geom::Point::new(1060.0, 140.0), 3.0), Some(tools::Hit::Shape { id, .. }) if id.0 as u64 == off));
    s.pointer(ev(PointerKind::Down, 1060.0, 140.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 1060.0, 140.0)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes.iter().map(|i| i.0 as u64).collect::<Vec<_>>(), vec![off]);
    // Drag it further off, then back onto the slide.
    s.pointer(ev(PointerKind::Down, 1060.0, 140.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 1110.0, 160.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 1110.0, 160.0)).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": off})).unwrap();
    assert_eq!((v["box"]["x"].as_f64(), v["box"]["y"].as_f64()), (Some(1050.0), Some(120.0)));
    s.pointer(ev(PointerKind::Down, 1110.0, 160.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 500.0, 160.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 500.0, 160.0)).unwrap();
    assert_eq!(s.execute("shape.inspect", &json!({"id": off})).unwrap()["box"]["x"], 440.0);
    // The off-slide half of a straddling shape is hit too.
    s.pointer(ev(PointerKind::Down, -30.0, 340.0)).unwrap();
    s.pointer(ev(PointerKind::Up, -30.0, 340.0)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes.iter().map(|i| i.0 as u64).collect::<Vec<_>>(), vec![half]);
    // A marquee started on the pasteboard selects what it encloses there.
    s.pointer(ev(PointerKind::Down, -100.0, 250.0)).unwrap();
    s.pointer(ev(PointerKind::Drag, 80.0, 420.0)).unwrap();
    s.pointer(ev(PointerKind::Up, 80.0, 420.0)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes.iter().map(|i| i.0 as u64).collect::<Vec<_>>(), vec![half]);
}

fn title_text(s: &Session) -> String {
    let sh = &s.doc().unwrap().current_slide().unwrap().shapes[0];
    sh.text.as_ref().map(|t| t.paragraphs.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

/// #101: Korean typed through an input method arrives as preedit updates (ㅎ → 하 → 한 → 한ㄱ →
/// 한그 → 한글) and a commit. The preedit is shown in place and replaced on each update; the
/// committed text is one undo step, and nothing on the way is an undo step of its own.
#[test]
fn ime_composition_replaces_its_preedit_and_commits_as_one_undo_step() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "A "})).unwrap();
    let undo0 = s.doc().unwrap().history.undo.len();
    for pre in ["ㅎ", "하", "한", "한ㄱ", "한그", "한글"] {
        s.compose_text(pre, None).unwrap();
        assert_eq!(title_text(&s), format!("A {pre}"), "the preedit is shown in place");
        let c = s.doc().unwrap().composition.clone().unwrap();
        assert_eq!((c.start, c.len), ((0, 2), pre.chars().count()));
        assert_eq!(s.doc().unwrap().selection.text.as_ref().unwrap().caret, (0, 2 + pre.chars().count()), "caret after the preedit");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo0, "no undo step while composing");
    }
    s.commit_text("한글").unwrap();
    assert_eq!(title_text(&s), "A 한글");
    assert!(s.doc().unwrap().composition.is_none());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo0 + 1, "one undo step for the composition");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Type Text");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(title_text(&s), "A ");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(title_text(&s), "A 한글");

    // Windows' Korean IME commits a syllable when the next begins: an empty preedit, the commit,
    // then a new preedit.
    s.compose_text("ㄴ", None).unwrap();
    s.compose_text("", None).unwrap();
    s.commit_text("ㄴ").unwrap();
    s.compose_text("ㅁ", None).unwrap();
    assert_eq!(title_text(&s), "A 한글ㄴㅁ");
    s.commit_text("마").unwrap();
    assert_eq!(title_text(&s), "A 한글ㄴ마");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(title_text(&s), "A 한글ㄴ");
}

/// #101: an empty preedit cancels the composition (Escape, or Backspace over its last jamo):
/// the text and the selection it replaced are as they were, with no undo step.
#[test]
fn ime_cancel_restores_the_text_and_selection() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "Hello world"})).unwrap();
    s.execute("text.select", &json!({"anchor": [0, 6], "caret": [0, 11]})).unwrap();
    let undo0 = s.doc().unwrap().history.undo.len();
    let rev = s.doc().unwrap().revision;
    s.compose_text("せかい", Some((0, 3))).unwrap();
    assert_eq!(title_text(&s), "Hello せかい", "the preedit replaces the selection");
    assert_eq!(s.doc().unwrap().composition.as_ref().unwrap().active, Some((0, 3)));
    s.compose_text("世界", Some((0, 9))).unwrap();
    assert_eq!(s.doc().unwrap().composition.as_ref().unwrap().active, Some((0, 2)), "clamped to the preedit");
    s.compose_text("", None).unwrap();
    assert_eq!(title_text(&s), "Hello world");
    let t = s.doc().unwrap().selection.text.clone().unwrap();
    assert_eq!((t.anchor, t.caret), ((0, 6), (0, 11)), "the selection is back");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo0);
    assert!(s.doc().unwrap().revision > rev, "redrawn");
    // A commit of nothing without a composition is nothing.
    s.commit_text("").unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo0);
    // A commit without a preedit (some input methods send only the result) is one step.
    s.commit_text("世界").unwrap();
    assert_eq!(title_text(&s), "Hello 世界");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo0 + 1);
}

/// #101: anything else settles the composition first: its text stays and is its own undo step.
#[test]
fn ime_composition_is_kept_by_a_key_a_click_or_another_command() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    let undo0 = s.doc().unwrap().history.undo.len();
    s.compose_text("안", None).unwrap();
    s.key("Right", Mods::default()).unwrap();
    assert!(s.doc().unwrap().composition.is_none());
    assert_eq!(title_text(&s), "안");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo0 + 1);

    s.compose_text("녕", None).unwrap();
    s.pointer(PointerEvent { kind: PointerKind::Move, x: 5.0, y: 5.0, mods: Mods::default(), tol: 4.0, pressure: None }).unwrap();
    assert!(s.doc().unwrap().composition.is_some(), "hovering keeps composing");
    s.pointer(PointerEvent { kind: PointerKind::Down, x: 5.0, y: 5.0, mods: Mods::default(), tol: 4.0, pressure: None }).unwrap();
    assert!(s.doc().unwrap().composition.is_none(), "a click settles it");
    assert_eq!(title_text(&s), "안녕");

    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.compose_text("하", None).unwrap();
    s.execute("text.get", &json!({"id": title})).unwrap();
    assert!(s.doc().unwrap().composition.is_some(), "a query doesn't");
    s.execute("text.insert", &json!({"text": "!"})).unwrap();
    assert_eq!(title_text(&s), "안녕하!");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(title_text(&s), "안녕하");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(title_text(&s), "안녕");

    // Text changed under the composition (here behind its back): a new one starts, no panic.
    s.compose_text("ㄱ", None).unwrap();
    s.doc_mut().unwrap().composition.as_mut().unwrap().len = 99;
    s.compose_text("가", None).unwrap();
    assert!(title_text(&s).ends_with('가'));
    // Control characters (an Enter sent as text) never split the paragraph.
    s.commit_text("가\n\r\u{b}").unwrap();
    assert_eq!(s.doc().unwrap().current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs.len(), 1);
}

/// #101: the first preedit on a selected shape starts editing it and replaces its text, as typing
/// does; with nothing selected there is nowhere to compose.
#[test]
fn ime_on_a_selected_shape_replaces_its_text() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Old"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.select(|_, sel| {
        sel.text = None;
        sel.shapes = vec![ShapeId(id as u32)];
    })
    .unwrap();
    assert_eq!(s.compose_text("", None).unwrap()["handled"], false, "an empty preedit doesn't start editing");
    s.compose_text("新", None).unwrap();
    s.commit_text("新しい").unwrap();
    let v = s.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(v["text"], "新しい");
    s.select(|_, sel| {
        sel.text = None;
        sel.shapes.clear();
    })
    .unwrap();
    assert_eq!(s.compose_text("x", None).unwrap()["handled"], false);
    assert_eq!(s.commit_text("x").unwrap()["handled"], false);
}

/// File › Info (#76): the active presentation's name, location, counts and properties.
#[test]
fn file_info_reports_the_presentation() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.go", &json!({"index": 1})).unwrap();
    s.execute("slide.hide", &json!({})).unwrap();
    s.execute("file.properties", &json!({"title": "Quarterly", "author": "Ada"})).unwrap();
    let v = s.execute("file.info", &json!({})).unwrap();
    assert_eq!(v["slides"], 3);
    assert_eq!(v["hiddenSlides"], 1);
    assert_eq!(v["path"], serde_json::Value::Null);
    assert_eq!(v["dirty"], true);
    assert_eq!(v["properties"]["title"], "Quarterly");
    assert_eq!(v["properties"]["author"], "Ada");
    assert!(v["title"].as_str().is_some_and(|t| !t.is_empty()));
    // A query: no undo step, and nothing changes.
    let before = s.doc().unwrap().history.undo.len();
    s.execute("file.info", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
    // Saved to disk, it reports where and how big.
    let dir = std::env::temp_dir().join(format!("deckcraft-info-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Info test.pptx").to_string_lossy().to_string();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    let v = s.execute("file.info", &json!({})).unwrap();
    assert_eq!(v["path"], path.as_str());
    assert_eq!(v["format"], "pptx");
    assert_eq!(v["dirty"], false);
    assert!(v["bytes"].as_u64().is_some_and(|b| b > 0));
    let _ = std::fs::remove_dir_all(&dir);
    // Nothing open: an error, not a panic.
    let mut empty = Session::new();
    assert!(empty.execute("file.info", &json!({})).is_err());
}

/// The Print page's Slides box (#76): PowerPoint-style ranges, 1-based.
#[test]
fn slide_ranges_parse_like_powerpoints_print_box() {
    use cmd::file::parse_slide_range as r;
    assert_eq!(r("1-3, 5", 6).unwrap(), vec![0, 1, 2, 4]);
    assert_eq!(r("3-1;2", 6).unwrap(), vec![0, 1, 2], "reversed ranges and repeats");
    assert_eq!(r(" 6 ", 6).unwrap(), vec![5]);
    assert!(r("7", 6).is_err(), "past the last slide");
    assert!(r("0", 6).is_err());
    assert!(r("a-b", 6).is_err());
    assert!(r(" , ", 6).is_err());
    assert!(r("1-99999999999999999999999", 6).is_err(), "hostile numbers are refused");
    // file.export takes the same text for a PDF.
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let one = cmd::file::pdf_bytes(&doc, &json!({"slides": "2"})).unwrap();
    let both = cmd::file::pdf_bytes(&doc, &json!({"slides": "1-2"})).unwrap();
    assert!(one.len() < both.len());
    assert!(cmd::file::pdf_bytes(&doc, &json!({"slides": "5"})).is_err());
    let opts = cmd::file::pdf_options(&json!({"slides": [0, 7, 1]}), 2).unwrap();
    assert_eq!(opts.slides, Some(vec![0, 1]), "indices past the end are dropped");
}

#[test]
fn outline_rtf_exports_and_opens_back() {
    let mut s = session();
    s.execute("slide.fromOutline", &json!({"text": "Roadmap\n\tShip 1.0\n\t\tLinux first\n"})).unwrap();
    let dir = std::env::temp_dir().join(format!("deckcraft-rtf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("deck.rtf");
    s.execute("file.export", &json!({"path": path.to_string_lossy()})).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"{\\rtf1"));
    let text = crate::cmd::file::outline_text(&bytes);
    assert!(text.contains("Roadmap\n\tShip 1.0\n\t\tLinux first\n"), "{text}");
    s.execute("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let d = s.doc().unwrap();
    assert!(d.doc.slides.iter().any(|sl| sl.title() == "Roadmap"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// PowerPoint's outline RTF keeps an empty title and a title starting `- `, through both openers.
#[test]
fn outline_rtf_keeps_empty_and_dash_titles_through_file_open_and_open_bytes() {
    let rtf = r"{\rtf1\ansi{\stylesheet{\s1\li360 heading 1;}{\s2\li1080 heading 2;}}\pard\plain\s1 Roadmap\par\pard\plain\s2 Ship\par\pard\plain\s1 {\f3 \par }\pard\plain\s1 - dash\par}";
    let titles = |s: &Session| s.doc().unwrap().doc.slides.iter().map(|sl| sl.title()).collect::<Vec<_>>();
    let dir = std::env::temp_dir().join(format!("deckcraft-rtf-titles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("deck.rtf");
    std::fs::write(&path, rtf).unwrap();
    let mut s = session();
    s.execute("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(titles(&s), ["Roadmap", "", "- dash"]);
    let mut s = session();
    s.execute("file.openBytes", &json!({"name": "deck.rtf", "data": crate::cmd::base64_encode(rtf.as_bytes())})).unwrap();
    assert_eq!(titles(&s), ["Roadmap", "", "- dash"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// #725: a layout with a small body placeholder ahead of its content placeholder (as Keynote
/// exports "Title & Bullets") still gets the body in the content placeholder (`idx="1"`).
#[test]
fn new_slide_body_goes_to_the_content_placeholder() {
    for before in [true, false] {
        let mut s = session();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = deckcraft_model::ShapeId(doc.alloc_id().expect("id"));
        let lay = std::sync::Arc::make_mut(&mut doc.masters[0])
            .layouts
            .iter_mut()
            .find(|l| l.kind == deckcraft_model::LayoutType::TitleAndContent)
            .unwrap();
        let at = lay.shapes.iter().position(|x| x.ph.as_ref().is_some_and(|p| p.idx == 1)).unwrap();
        let mut small = lay.shapes[at].clone();
        small.id = id;
        small.name = "Subtitle 21".into();
        let ph = small.ph.as_mut().unwrap();
        ph.kind = deckcraft_model::PhType::Body;
        ph.idx = 21;
        ph.size = Some("quarter".into());
        lay.shapes.insert(if before { at } else { at + 1 }, small);

        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "T", "body": "Line one\nLine two"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let slide = &doc.slides[doc.slides.len() - 1];
        let text = |idx: u32| {
            let sh = slide.shapes.iter().find(|x| x.ph.as_ref().is_some_and(|p| p.idx == idx)).unwrap();
            sh.text.as_ref().map(|t| t.text()).unwrap_or_default()
        };
        assert_eq!(text(1), "Line one\nLine two", "before = {before}");
        assert_eq!(text(21), "", "before = {before}");
    }
}

#[test]
fn cell_fill_walks_only_the_cells_a_huge_selection_covers() {
    // A selection may reach far past the table; filling it touches the real cells and nothing more.
    let mut s = session();
    let id = s.execute("insert.table", &json!({"rows": 2, "cols": 2, "rect": [100.0, 100.0, 200.0, 40.0]})).unwrap()["id"].clone();
    s.execute("table.selectCells", &json!({"id": id, "from": [1, 1], "to": [1_000_000_000u64, 1_000_000_000u64]})).unwrap();
    s.execute("table.cellFill", &json!({"none": true})).unwrap();
    let st = s.doc().unwrap();
    let sh = st.shapes().iter().find(|sh| json!(sh.id) == id).unwrap();
    let deckcraft_model::ShapeKind::Table(t) = &sh.kind else { panic!("not a table") };
    let fills: Vec<bool> = [(0, 0), (0, 1), (1, 0), (1, 1)].iter().map(|&(r, c)| t.cell(r, c).is_some_and(|x| x.fill.is_some())).collect();
    assert_eq!(fills, [false, false, false, true]);
}

/// Each slide as (title, [(level, bullet text)]).
fn outline_of(p: &deckcraft_model::Presentation) -> Vec<(String, Vec<(u8, String)>)> {
    p.slides
        .iter()
        .map(|s| {
            let body =
                s.shapes.get(1).and_then(|b| b.text.as_ref()).map(|t| t.paragraphs.iter().map(|p| (p.level, p.text())).collect()).unwrap_or_default();
            (s.title(), body)
        })
        .collect()
}

const MD_OUTLINE: &str = "# Intro\n- Point one\n- Point two\n  - Sub point\n\n# Second\n- More\n";

fn md_expected() -> Vec<(String, Vec<(u8, String)>)> {
    vec![
        ("Intro".into(), vec![(0, "Point one".into()), (0, "Point two".into()), (1, "Sub point".into())]),
        ("Second".into(), vec![(0, "More".into())]),
    ]
}

#[test]
fn markdown_outlines_take_headings_as_slides_and_lists_as_bullets() {
    let p = crate::cmd::file::open_presentation("outline.md", MD_OUTLINE.as_bytes()).unwrap();
    assert_eq!(outline_of(&p), md_expected());
    // numbered lists, `*` / `+` bullets, text under a heading, and closing #s
    let p = crate::cmd::file::open_presentation("o.md", b"## Plan ##\n1. First\n2) Second\n* star\n+ plus\nA plain line\n").unwrap();
    assert_eq!(
        outline_of(&p),
        vec![("Plan".into(), vec![(0, "First".into()), (0, "Second".into()), (0, "star".into()), (0, "plus".into()), (0, "A plain line".into())])]
    );
}

#[test]
fn slides_from_a_markdown_outline_file() {
    let mut s = session();
    s.execute("slide.fromOutline", &json!({"text": MD_OUTLINE, "markdown": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(outline_of(doc)[1..], md_expected()[..]);
}

#[test]
fn plain_outlines_are_unchanged() {
    // .txt keeps the indentation format, and so does a .md without headings
    let indented = "Intro\n\tPoint one\n\t\tSub point\nSecond\n\tMore\n";
    let want =
        vec![("Intro".to_string(), vec![(0, "Point one".to_string()), (1, "Sub point".to_string())]), ("Second".into(), vec![(0, "More".into())])];
    for name in ["outline.txt", "outline.md"] {
        let p = crate::cmd::file::open_presentation(name, indented.as_bytes()).unwrap();
        assert_eq!(outline_of(&p), want, "{name}");
    }
    let p = crate::cmd::file::open_presentation("outline.txt", MD_OUTLINE.as_bytes()).unwrap();
    assert_eq!(p.slides.first().map(|s| s.title()).as_deref(), Some("# Intro"));
}

#[test]
fn txt_outline_decodes_utf16_boms() {
    let source = "Intro — café\r\n\tPoint one\r\n\t\tSub point 🚀\r\nSecond\r\n\tMore\r\n";
    let want = vec![
        ("Intro — café".to_string(), vec![(0, "Point one".to_string()), (1, "Sub point 🚀".to_string())]),
        ("Second".to_string(), vec![(0, "More".to_string())]),
    ];

    let mut utf16_le = vec![0xFF, 0xFE];
    utf16_le.extend(source.encode_utf16().flat_map(u16::to_le_bytes));

    let mut utf16_be = vec![0xFE, 0xFF];
    utf16_be.extend(source.encode_utf16().flat_map(u16::to_be_bytes));

    for (label, bytes) in [("utf-16le bom", utf16_le.as_slice()), ("utf-16be bom", utf16_be.as_slice())] {
        let p = crate::cmd::file::open_presentation("outline.txt", bytes).unwrap();
        assert_eq!(outline_of(&p), want, "open_presentation ({label})");
        assert_eq!(crate::cmd::file::outline_text(bytes), source, "outline_text ({label})");
    }

    // Truncated trailing byte and unpaired surrogate in UTF-16LE replace rather than panic.
    let truncated_le = [0xFF, 0xFE, b'O', 0x00, b'k', 0x00, 0x00, 0xD8, 0x42];
    let p = crate::cmd::file::open_presentation("truncated.txt", &truncated_le).unwrap();
    assert_eq!(p.slides.len(), 1);
    assert_eq!(p.slides[0].title(), "Ok\u{FFFD}\u{FFFD}");
    assert_eq!(crate::cmd::file::outline_text(&truncated_le), "Ok\u{FFFD}\u{FFFD}");

    // BOM-only UTF-16 files open as one blank slide.
    for bom in [&[0xFF, 0xFE][..], &[0xFE, 0xFF][..]] {
        let p = crate::cmd::file::open_presentation("empty.txt", bom).unwrap();
        assert_eq!(p.slides.len(), 1);
        assert_eq!(p.slides[0].title(), "");
    }
}

#[test]
fn txt_outline_strips_utf8_bom_and_keeps_plain_utf8() {
    let source = "Intro — café\r\n\tPoint one\r\n\t\tSub point 🚀\r\nSecond\r\n\tMore\r\n";
    let want = vec![
        ("Intro — café".to_string(), vec![(0, "Point one".to_string()), (1, "Sub point 🚀".to_string())]),
        ("Second".to_string(), vec![(0, "More".to_string())]),
    ];

    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom.extend_from_slice(source.as_bytes());

    for (label, bytes) in [("utf-8 bom", utf8_bom.as_slice()), ("utf-8 no bom", source.as_bytes())] {
        let p = crate::cmd::file::open_presentation("outline.txt", bytes).unwrap();
        assert_eq!(outline_of(&p), want, "open_presentation ({label})");
        assert!(!p.slides[0].title().starts_with('\u{feff}'), "leading BOM kept ({label})");
        assert_eq!(crate::cmd::file::outline_text(bytes), source, "outline_text ({label})");
    }

    let p = crate::cmd::file::open_presentation("empty.txt", &[0xEF, 0xBB, 0xBF]).unwrap();
    assert_eq!(p.slides.len(), 1);
    assert_eq!(p.slides[0].title(), "");
}

#[test]
fn rtf_without_heading_paragraphs_opens_as_one_blank_slide() {
    let p = crate::cmd::file::open_presentation("empty.rtf", br"{\rtf1\ansi}").unwrap();
    assert_eq!(p.slides.len(), 1);
    assert_eq!(p.slides[0].title(), "");
}

fn text_box_xfrm(s: &Session, id: u64) -> deckcraft_geom::Xfrm {
    let st = s.doc().unwrap();
    cmd::xfrm_of(&st.doc, &st.selection, st.shape(deckcraft_model::ShapeId(id as u32)).unwrap())
}

fn right_click(s: &mut Session, x: f64, y: f64) -> serde_json::Value {
    s.pointer(PointerEvent { kind: PointerKind::ContextClick, x, y, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap()
}

/// A blank slide with a rectangle A (100,100 200×100) and a text box B (400,100 200 wide),
/// nothing selected.
fn two_shapes() -> (Session, deckcraft_model::ShapeId, deckcraft_model::ShapeId) {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 200.0, 100.0], "text": "Shape A"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("insert.textBox", &json!({"rect": [400.0, 100.0, 200.0, 40.0], "text": "Box B"})).unwrap()["id"].as_u64().unwrap();
    s.select(|_, sel| {
        sel.shapes.clear();
        sel.text = None;
    })
    .unwrap();
    (s, deckcraft_model::ShapeId(a as u32), deckcraft_model::ShapeId(b as u32))
}

#[test]
fn right_click_selects_the_shape_under_the_pointer() {
    let (mut s, a, b) = two_shapes();
    let undo_before = s.doc().unwrap().history.undo.len();
    // An unselected shape: selected alone, no text editing, no drag.
    let r = right_click(&mut s, 150.0, 150.0);
    assert_eq!(r["selected"], json!([a]));
    let st = s.doc().unwrap();
    assert_eq!(st.selection.shapes, vec![a]);
    assert!(st.selection.text.is_none());
    assert!(!s.tool.dragging());
    s.pointer(PointerEvent { kind: PointerKind::Drag, x: 190.0, y: 190.0, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
    assert_eq!(text_box_xfrm(&s, a.0 as u64).x, 100.0);
    // A text box, which a left click would start editing: only selected.
    right_click(&mut s, 450.0, 115.0);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.shapes, vec![b]);
    assert!(st.selection.text.is_none());
    // A multiple selection stays when the right click lands on one of its shapes.
    s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
    right_click(&mut s, 450.0, 115.0);
    assert_eq!(s.doc().unwrap().selection.shapes, vec![a, b]);
    // Empty slide: nothing selected (the slide menu).
    let r = right_click(&mut s, 700.0, 450.0);
    assert!(r["hit"].is_null(), "{r}");
    assert!(s.doc().unwrap().selection.shapes.is_empty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
}

#[test]
fn right_click_in_edited_text_keeps_the_text_selection() {
    let (mut s, a, b) = two_shapes();
    s.execute("text.edit", &json!({"id": a, "at": [0, 0]})).unwrap();
    s.execute("text.move", &json!({"to": "wordRight", "extend": true})).unwrap();
    let before = s.doc().unwrap().selection.text.clone().unwrap();
    assert!(before.is_range());
    // Anywhere in the box, even away from the selected word.
    let r = right_click(&mut s, 280.0, 185.0);
    assert_eq!(r["editing"], true);
    assert_eq!(s.doc().unwrap().selection.text.as_ref(), Some(&before));
    // The context menu's Copy and Cut then act on the selected text.
    assert_eq!(s.execute("edit.copy", &json!({})).unwrap()["text"].as_str().unwrap().trim(), "Shape");
    s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(s.execute("text.get", &json!({"id": a})).unwrap()["text"].as_str().unwrap().trim(), "A");
    // A right click on another shape leaves editing and selects that shape.
    right_click(&mut s, 450.0, 115.0);
    let st = s.doc().unwrap();
    assert!(st.selection.text.is_none());
    assert_eq!(st.selection.shapes, vec![b]);
}

mod copy_remap {
    use std::sync::Arc;

    use deckcraft_model::style::PictureFill;
    use deckcraft_model::text::Bullet;
    use deckcraft_model::{Animation, Fill, MediaId, Shape, ShapeId, ShapeKind, Table, TextBody, Transition, Xfrm};
    use serde_json::json;

    use crate::*;

    /// Slide 0 of `s` gets a picture of `bytes`, a box, and a connector from the picture to the box.
    /// Returns (picture, box, connector).
    fn populate(s: &mut Session, bytes: &[u8]) -> (ShapeId, ShapeId, ShapeId) {
        let st = s.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let media = doc.add_media("p.png", "image/png", bytes.to_vec()).expect("media");
        let (p, b, c) = (ShapeId(doc.alloc_id().expect("id")), ShapeId(doc.alloc_id().expect("id")), ShapeId(doc.alloc_id().expect("id")));
        let x = Some(Xfrm::new(10.0, 10.0, 50.0, 50.0));
        let slide = Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.push(Shape {
            id: p,
            kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
            xfrm: x,
            ..Default::default()
        });
        slide.shapes.push(Shape { id: b, xfrm: x, ..Default::default() });
        slide.shapes.push(Shape { id: c, kind: ShapeKind::Connector { start: Some((p, 1)), end: Some((b, 3)) }, xfrm: x, ..Default::default() });
        (p, b, c)
    }

    fn select(s: &mut Session, ids: &[ShapeId]) {
        let sel = &mut s.doc_mut().unwrap().selection;
        sel.slides.clear();
        sel.shapes = ids.to_vec();
    }

    fn shape(s: &Session, slide: usize, id: ShapeId) -> Shape {
        let d = s.doc().unwrap();
        d.doc.slides[slide].shapes.iter().find(|x| x.id == id).cloned().unwrap()
    }

    fn picture_bytes(s: &Session, sh: &Shape) -> Vec<u8> {
        let ShapeKind::Picture { fill } = &sh.kind else { panic!("not a picture") };
        s.doc().unwrap().doc.media(fill.media).unwrap().data.as_ref().clone()
    }

    #[test]
    fn paste_into_a_deck_with_a_colliding_media_id_shows_the_copied_picture() {
        let mut a = Session::with_new();
        let mut b = Session::with_new();
        let (pa, ..) = populate(&mut a, b"deck a picture");
        let (pb, ..) = populate(&mut b, b"deck b picture");
        assert_eq!(picture_bytes(&a, &shape(&a, 0, pa)), b"deck a picture");
        select(&mut a, &[pa]);
        a.execute("edit.copy", &json!({})).unwrap();
        b.clipboard = a.clipboard.clone();
        b.doc_mut().unwrap().selection.shapes.clear();
        let r = b.execute("edit.paste", &json!({})).unwrap();
        let new = ShapeId(r["ids"][0].as_u64().unwrap() as u32);
        assert_eq!(picture_bytes(&b, &shape(&b, 0, new)), b"deck a picture");
        // Deck b's own picture is untouched.
        assert_eq!(picture_bytes(&b, &shape(&b, 0, pb)), b"deck b picture");
    }

    /// A 4 by 4 PNG of one color.
    fn solid_png(rgb: [u8; 3]) -> Vec<u8> {
        deckcraft_render::Image { width: 4, height: 4, pixels: [rgb[0], rgb[1], rgb[2], 255].repeat(16) }.to_png()
    }

    #[test]
    fn paste_as_picture_into_a_deck_with_a_colliding_media_id_draws_the_copied_picture() {
        let mut a = Session::with_new();
        let mut b = Session::with_new();
        let (pa, ..) = populate(&mut a, &solid_png([255, 0, 0]));
        populate(&mut b, &solid_png([0, 0, 255]));
        select(&mut a, &[pa]);
        a.execute("edit.copy", &json!({})).unwrap();
        b.clipboard = a.clipboard.clone();
        b.doc_mut().unwrap().selection.shapes.clear();
        let r = b.execute("edit.pasteSpecial", &json!({"as": "picture"})).unwrap();
        let id = ShapeId(r["id"].as_u64().or_else(|| r["ids"][0].as_u64()).unwrap() as u32);
        let img = deckcraft_render::decode_image(&picture_bytes(&b, &shape(&b, 0, id))).unwrap();
        // The middle of the drawing is the middle of the copied picture.
        assert_eq!(img.get_pixel(img.width() / 2, img.height() / 2).0, [255, 0, 0, 255]);
    }

    #[test]
    fn pictures_inserted_after_a_paste_from_another_deck_get_media_ids_of_their_own() {
        let mut a = Session::with_new();
        let mut b = Session::with_new();
        let (pa, ..) = populate(&mut a, b"deck a picture");
        // Deck a's picture uses a media id above its shape ids that deck b has not handed out yet.
        {
            let doc = Arc::make_mut(&mut a.doc_mut().unwrap().doc);
            let high = MediaId(doc.next_id + 20);
            doc.next_id = high.0;
            doc.media[0].id = high;
            let slide = Arc::make_mut(&mut doc.slides[0]);
            let Some(ShapeKind::Picture { fill }) = slide.shapes.iter_mut().find(|x| x.id == pa).map(|x| &mut x.kind) else { panic!() };
            fill.media = high;
        }
        assert_eq!(picture_bytes(&a, &shape(&a, 0, pa)), b"deck a picture");
        select(&mut a, &[pa]);
        a.execute("edit.copy", &json!({})).unwrap();
        b.clipboard = a.clipboard.clone();
        b.doc_mut().unwrap().selection.shapes.clear();
        let r = b.execute("edit.paste", &json!({})).unwrap();
        let pasted = ShapeId(r["ids"][0].as_u64().unwrap() as u32);
        let mut inserted = vec![];
        for i in 0..12u8 {
            let png = solid_png([i, 0, 0]);
            let r = b.execute("insert.picture", &json!({"data": cmd::base64_encode(&png), "name": "a.png"})).unwrap();
            inserted.push((ShapeId(r["id"].as_u64().unwrap() as u32), png));
        }
        assert_eq!(picture_bytes(&b, &shape(&b, 0, pasted)), b"deck a picture");
        for (id, png) in inserted {
            assert_eq!(picture_bytes(&b, &shape(&b, 0, id)), png);
        }
        let d = b.doc().unwrap();
        let mut ids: Vec<_> = d.doc.media.iter().map(|m| m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), d.doc.media.len(), "media ids are unique");
    }

    /// Slide 0 of `s` gets a table whose first cell, background and second cell's picture bullet
    /// each use a picture of their own, and a transition sound. `tag` starts the bytes of each.
    /// Returns the table.
    fn picture_table(s: &mut Session, tag: &str) -> ShapeId {
        let st = s.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let cell = doc.add_media("cell.png", "image/png", format!("{tag} cell").into_bytes()).expect("media");
        let back = doc.add_media("back.png", "image/png", format!("{tag} background").into_bytes()).expect("media");
        let bullet = doc.add_media("bullet.png", "image/png", format!("{tag} bullet").into_bytes()).expect("media");
        let sound = doc.add_media("sound.wav", "audio/wav", format!("{tag} sound").into_bytes()).expect("media");
        let mut t = Table::new(1, 2, 200.0, 40.0);
        t.background = Some(Fill::Picture(PictureFill { media: back, ..Default::default() }));
        t.rows[0].cells[0].fill = Some(Fill::Picture(PictureFill { media: cell, ..Default::default() }));
        t.rows[0].cells[1].text = TextBody::from_text("item");
        t.rows[0].cells[1].text.paragraphs[0].props.bullet = Some(Bullet::Picture { media: bullet });
        let id = ShapeId(doc.alloc_id().expect("id"));
        let slide = Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.push(Shape { id, kind: ShapeKind::Table(t), xfrm: Some(Xfrm::new(10.0, 10.0, 200.0, 40.0)), ..Default::default() });
        slide.transition = Some(Transition { kind: "fade".into(), sound: Some(sound), ..Default::default() });
        id
    }

    /// The bytes behind a table's first cell fill, background and second cell's bullet.
    fn table_pictures(s: &Session, sh: &Shape) -> [Vec<u8>; 3] {
        let ShapeKind::Table(t) = &sh.kind else { panic!("not a table") };
        let doc = &s.doc().unwrap().doc;
        let bytes = |id: MediaId| doc.media(id).unwrap().data.as_ref().clone();
        let Some(Fill::Picture(cell)) = &t.rows[0].cells[0].fill else { panic!("no cell picture") };
        let Some(Fill::Picture(back)) = &t.background else { panic!("no table picture") };
        let Some(Bullet::Picture { media }) = &t.rows[0].cells[1].text.paragraphs[0].props.bullet else { panic!("no picture bullet") };
        [bytes(cell.media), bytes(back.media), bytes(*media)]
    }

    fn deck_pictures(tag: &str) -> [Vec<u8>; 3] {
        ["cell", "background", "bullet"].map(|w| format!("{tag} {w}").into_bytes())
    }

    #[test]
    fn a_table_pasted_into_another_deck_keeps_its_cell_background_and_bullet_pictures() {
        let mut a = Session::with_new();
        let mut b = Session::with_new();
        let ta = picture_table(&mut a, "a");
        let tb = picture_table(&mut b, "b");
        select(&mut a, &[ta]);
        a.execute("edit.copy", &json!({})).unwrap();
        b.clipboard = a.clipboard.clone();
        b.doc_mut().unwrap().selection.shapes.clear();
        let r = b.execute("edit.paste", &json!({})).unwrap();
        let new = ShapeId(r["ids"][0].as_u64().unwrap() as u32);
        assert_eq!(table_pictures(&b, &shape(&b, 0, new)), deck_pictures("a"));
        // Deck b's own table is untouched.
        assert_eq!(table_pictures(&b, &shape(&b, 0, tb)), deck_pictures("b"));
    }

    #[test]
    fn a_slide_pasted_into_another_deck_keeps_its_table_pictures_and_transition_sound() {
        let mut a = Session::with_new();
        let mut b = Session::with_new();
        picture_table(&mut a, "a");
        let tb = picture_table(&mut b, "b");
        a.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        b.clipboard = a.clipboard.clone();
        b.execute("edit.paste", &json!({"scope": "slides"})).unwrap();
        let d = b.doc().unwrap();
        let pasted = &d.doc.slides[1];
        let table = pasted.shapes.iter().find(|x| matches!(x.kind, ShapeKind::Table(_))).cloned().unwrap();
        assert_eq!(table_pictures(&b, &table), deck_pictures("a"));
        let sound = pasted.transition.as_ref().and_then(|t| t.sound).unwrap();
        assert_eq!(d.doc.media(sound).unwrap().data.as_ref(), b"a sound");
        // Deck b's own slide is untouched.
        assert_eq!(table_pictures(&b, &shape(&b, 0, tb)), deck_pictures("b"));
    }

    #[test]
    fn copied_connectors_follow_copied_ends_and_detach_from_the_rest() {
        let mut s = Session::with_new();
        let (p, b, c) = populate(&mut s, b"x");
        // Both ends copied: the copy connects the copies.
        let r = s.execute("edit.duplicate", &json!({"ids": [p.0, b.0, c.0]})).unwrap();
        let ids: Vec<ShapeId> = r["ids"].as_array().unwrap().iter().map(|v| ShapeId(v.as_u64().unwrap() as u32)).collect();
        let ShapeKind::Connector { start, end } = shape(&s, 0, ids[2]).kind else { panic!() };
        assert_eq!((start, end), (Some((ids[0], 1)), Some((ids[1], 3))));
        // Only the connector copied: it doesn't stay glued to the originals.
        select(&mut s, &[c]);
        s.execute("edit.copy", &json!({})).unwrap();
        s.doc_mut().unwrap().selection.shapes.clear();
        let r = s.execute("edit.paste", &json!({})).unwrap();
        let only = ShapeId(r["ids"][0].as_u64().unwrap() as u32);
        let ShapeKind::Connector { start, end } = shape(&s, 0, only).kind else { panic!() };
        assert_eq!((start, end), (None, None));
        // The original keeps its ends.
        let ShapeKind::Connector { start, .. } = shape(&s, 0, c).kind else { panic!() };
        assert_eq!(start, Some((p, 1)));
    }

    fn triggered(s: &mut Session, target: ShapeId, trigger: ShapeId) {
        let st = s.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        Arc::make_mut(&mut doc.slides[0]).animations.push(Animation {
            shape: target,
            trigger: Some(trigger),
            effect: "fade".into(),
            ..Default::default()
        });
    }

    fn resolves(s: &Session, slide: usize) -> (ShapeId, ShapeId) {
        let d = s.doc().unwrap();
        let sl = &d.doc.slides[slide];
        let a = &sl.animations[0];
        let t = a.trigger.unwrap();
        assert!(sl.shapes.iter().any(|x| x.id == a.shape) && sl.shapes.iter().any(|x| x.id == t), "{a:?}");
        (a.shape, t)
    }

    #[test]
    fn duplicated_and_pasted_slides_retarget_animations_and_triggers() {
        let mut s = Session::with_new();
        let (p, b, _) = populate(&mut s, b"x");
        triggered(&mut s, p, b);
        s.execute("slide.duplicate", &json!({"index": 0})).unwrap();
        let (t, tr) = resolves(&s, 1);
        assert!(t != p && tr != b);
        // Pasted slide.
        s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        s.execute("edit.paste", &json!({"scope": "slides"})).unwrap();
        let n = s.doc().unwrap().doc.slides.len();
        let (t2, tr2) = resolves(&s, n - 1);
        assert!(t2 != t && tr2 != tr);
        // Save and reload keeps them resolving.
        let bytes = crate::cmd::file::save_bytes(&s.doc().unwrap().doc, "deckcraft").unwrap();
        let back = deckcraft_format::load(&bytes).unwrap();
        for sl in &back.slides {
            for a in &sl.animations {
                assert!(sl.shapes.iter().any(|x| x.id == a.shape));
                assert!(a.trigger.is_none_or(|t| sl.shapes.iter().any(|x| x.id == t)));
            }
        }
    }
}

#[test]
fn font_add_refuses_non_fonts_and_rescan_reports_the_catalog() {
    let mut s = session();
    let not_font = crate::cmd::base64_encode(b"definitely not a font file");
    assert!(s.execute("font.add", &json!({"data": not_font})).is_err());
    assert!(s.execute("font.add", &json!({})).is_err());
    let r = s.execute("font.rescan", &json!({})).unwrap();
    assert!(r["families"].as_u64().unwrap() >= 1, "{r}");
}

/// The Print page's paper and orientation reach the PDF options; Letter portrait by default.
#[test]
fn pdf_options_take_paper_and_orientation() {
    let o = cmd::file::pdf_options(&json!({}), 1).unwrap();
    assert_eq!(o.paper, (612.0, 792.0));
    let o = cmd::file::pdf_options(&json!({"paper": "A4", "orientation": "landscape"}), 1).unwrap();
    assert_eq!(o.paper, (841.89, 595.28));
    let o = cmd::file::pdf_options(&json!({"paper": "legal"}), 1).unwrap();
    assert_eq!(o.paper, (612.0, 1008.0));
    assert!(cmd::file::pdf_options(&json!({"paper": "tabloid"}), 1).is_err());
    assert!(cmd::file::pdf_options(&json!({"orientation": "sideways"}), 1).is_err());
}

/// Handout `perPage` accepts only 1, 2, 3, 4, 6 and 9; anything else is an error, not a 9-up page.
#[test]
fn pdf_options_reject_unsupported_per_page() {
    for n in [1, 2, 3, 4, 6, 9] {
        let o = cmd::file::pdf_options(&json!({"layout": "handouts", "perPage": n}), 1).unwrap();
        assert!(matches!(o.layout, deckcraft_pdf::PageLayout::Handouts { per_page } if per_page as usize == n));
    }
    for n in [0, 5, 7, 8, 10] {
        let e = cmd::file::pdf_options(&json!({"layout": "handouts", "perPage": n}), 1).unwrap_err();
        assert!(e.to_string().contains("1, 2, 3, 4, 6, 9"), "perPage {n}: {e}");
    }
    // Not a count at all: refused too, instead of falling back to 6.
    for v in [json!(-1), json!(5.5), json!("6")] {
        assert!(cmd::file::pdf_options(&json!({"layout": "handouts", "perPage": v}), 1).is_err(), "perPage {v}");
    }
}

#[test]
fn shape_line_sets_compound_and_arrow_sizes() {
    // The Format Shape pane's Line page: compound type, arrowheads and their sizes.
    use deckcraft_model::style::Compound;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "line", "rect": [100, 100, 200, 0]})).unwrap();
    s.execute("shape.line", &json!({"compound": "thickThin", "head": "oval", "tail": "triangle", "tailSize": "lg"})).unwrap();
    let line = |s: &Session| s.doc().unwrap().selected_shapes()[0].line.clone().unwrap();
    let l = line(&s);
    assert_eq!(l.compound, Some(Compound::ThickThin));
    assert_eq!(l.head.as_ref().map(|e| (e.kind.as_str(), e.w.as_str())), Some(("oval", "med")));
    assert_eq!(l.tail.as_ref().map(|e| (e.kind.as_str(), e.w.as_str(), e.len.as_str())), Some(("triangle", "lg", "lg")));
    // Changing the arrow keeps its size; an unknown size is ignored; "none" removes it.
    s.execute("shape.line", &json!({"tail": "stealth", "headSize": "huge"})).unwrap();
    let l = line(&s);
    assert_eq!(l.tail.as_ref().map(|e| (e.kind.as_str(), e.w.as_str())), Some(("stealth", "lg")));
    assert_eq!(l.head.as_ref().map(|e| e.w.as_str()), Some("med"));
    s.execute("shape.line", &json!({"head": "none", "compound": "single"})).unwrap();
    let l = line(&s);
    assert!(l.head.is_none());
    assert_eq!(l.compound, Some(Compound::Single));
}

#[test]
fn shape_effects_props_adjust_shadow_glow_and_reflection() {
    // The Format Shape pane's Effects page: shadow, glow and reflection details.
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    let fx = |s: &Session| s.doc().unwrap().selected_shapes()[0].effects.clone().unwrap_or_default();
    // No shadow yet: the props add an outer one and set it.
    s.execute("shape.effects", &json!({"shadowProps": {"blur": 10, "dist": 6, "dir": 405, "transparency": 0.25, "color": "accent2"}})).unwrap();
    let sw = fx(&s).outer_shadow.unwrap();
    assert_eq!((sw.blur, sw.dist, sw.dir), (10.0, 6.0, 45.0));
    assert!((sw.color.alpha() - 0.75).abs() < 1e-6);
    // A new colour keeps the transparency; an inner shadow is adjusted in place.
    s.execute("shape.effects", &json!({"shadowProps": {"color": "accent3"}})).unwrap();
    assert!((fx(&s).outer_shadow.unwrap().color.alpha() - 0.75).abs() < 1e-6);
    s.execute("shape.effects", &json!({"shadow": "inner"})).unwrap();
    s.execute("shape.effects", &json!({"shadowProps": {"blur": 3}})).unwrap();
    let f = fx(&s);
    assert!(f.outer_shadow.is_none());
    assert_eq!(f.inner_shadow.unwrap().blur, 3.0);
    // Size scales both axes (PowerPoint's 0–200%); out-of-range values clamp.
    s.execute("shape.effects", &json!({"shadow": "inner"})).unwrap();
    s.execute("shape.effects", &json!({"shadowProps": {"size": 1.5}})).unwrap();
    let sw = fx(&s).inner_shadow.unwrap();
    assert_eq!((sw.sx, sw.sy), (1.5, 1.5));
    s.execute("shape.effects", &json!({"shadowProps": {"size": 9}})).unwrap();
    assert_eq!(fx(&s).inner_shadow.unwrap().sx, 2.0);
    s.execute("shape.effects", &json!({"shadowProps": {"size": 0}})).unwrap();
    assert_eq!(fx(&s).inner_shadow.unwrap().sy, 0.01);
    // Glow: size, colour, transparency; size 0 removes it.
    s.execute("shape.effects", &json!({"glowProps": {"radius": 12, "transparency": 0.5}})).unwrap();
    let g = fx(&s).glow.unwrap();
    assert_eq!(g.radius, 12.0);
    assert!((g.color.alpha() - 0.5).abs() < 1e-6);
    s.execute("shape.effects", &json!({"glowProps": {"radius": 18}})).unwrap();
    let grown = fx(&s).glow.unwrap();
    assert_eq!(grown.radius, 18.0);
    assert_eq!(grown.color, g.color);
    assert!((grown.color.alpha() - 0.5).abs() < 1e-6);
    s.execute("shape.effects", &json!({"glowProps": {"radius": 0}})).unwrap();
    assert!(fx(&s).glow.is_none());
    // Reflection: transparency, size, distance, blur; hostile values are clamped or ignored.
    s.execute("shape.effects", &json!({"reflectionProps": {"transparency": 0.3, "size": 2.0, "dist": 5, "blur": "x"}})).unwrap();
    let r = fx(&s).reflection.unwrap();
    assert!((r.start_alpha - 0.7).abs() < 1e-9);
    assert_eq!((r.end_pos, r.dist, r.blur), (1.0, 5.0, 0.5));
}

/// Text Fill › Transparency (#32): the text keeps its colour, own or inherited, and gets an alpha;
/// 0 makes it opaque again, and it is one undo step.
#[test]
fn text_transparency_keeps_the_colour_and_sets_alpha() {
    use deckcraft_model::{ColorTransform, Fill};
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Hi"})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    let fill = |s: &Session| {
        let st = s.doc().unwrap();
        st.shape(id).unwrap().text.as_ref().unwrap().paragraphs[0].runs[0].props.fill.clone()
    };
    // Inherited colour: the run gets the colour it showed, now 25% transparent.
    s.execute("format.textTransparency", &json!({"value": 0.25})).unwrap();
    let Some(Fill::Solid { color }) = fill(&s) else { panic!("solid fill expected: {:?}", fill(&s)) };
    assert!((color.alpha() - 0.75).abs() < 1e-9, "{color:?}");
    // Its own colour stays; the alpha is replaced, not stacked.
    s.execute("format.color", &json!({"color": "#C00000"})).unwrap();
    s.execute("format.textTransparency", &json!({"value": 0.6})).unwrap();
    s.execute("format.textTransparency", &json!({"value": 0.5})).unwrap();
    let Some(Fill::Solid { color }) = fill(&s) else { panic!() };
    assert_eq!(color.base, deckcraft_model::ColorBase::Rgb { rgb: deckcraft_model::Rgba::rgb(0xC0, 0, 0) });
    assert_eq!(color.mods.iter().filter(|m| matches!(m, ColorTransform::Alpha(_))).count(), 1);
    assert!((color.alpha() - 0.5).abs() < 1e-9);
    s.execute("format.textTransparency", &json!({"value": 0})).unwrap();
    let Some(Fill::Solid { color }) = fill(&s) else { panic!() };
    assert!(color.mods.is_empty(), "opaque drops the alpha: {color:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let Some(Fill::Solid { color }) = fill(&s) else { panic!() };
    assert!((color.alpha() - 0.5).abs() < 1e-9);
    assert!(s.execute("format.textTransparency", &json!({})).is_err());
}

#[test]
fn edit_points_turns_a_preset_into_a_freeform_and_moves_adds_deletes() {
    use deckcraft_model::Geom;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    let r = s.execute("shape.editPoints", &json!({})).unwrap();
    let id = r["editing"].as_u64().unwrap();
    assert!(matches!(s.doc().unwrap().selected_shapes()[0].geom, Geom::Custom { .. }));
    let pts =
        |s: &mut Session| -> Vec<[f64; 2]> { serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][0].clone()).unwrap() };
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
    let v = pts(&mut s);
    assert_eq!(v.len(), 4, "{v:?}");
    assert!(near(v[0], [100.0, 100.0]) && near(v[2], [300.0, 200.0]));
    // Drag the bottom-right corner out: the box grows to fit, other points stay on the slide.
    s.execute("shape.movePoint", &json!({"index": 2, "x": 350, "y": 260})).unwrap();
    let v = pts(&mut s);
    assert!(near(v[0], [100.0, 100.0]) && near(v[2], [350.0, 260.0]) && near(v[3], [100.0, 200.0]), "{v:?}");
    let x = s.doc().unwrap().selected_shapes()[0].xfrm.unwrap();
    assert!((x.w - 250.0).abs() < 1e-6 && (x.h - 160.0).abs() < 1e-6);
    // Move the first point up-left: the box moves with it.
    s.execute("shape.movePoint", &json!({"index": 0, "x": 80, "y": 90})).unwrap();
    let x = s.doc().unwrap().selected_shapes()[0].xfrm.unwrap();
    assert!((x.x - 80.0).abs() < 1e-6 && (x.y - 90.0).abs() < 1e-6);
    assert!(near(pts(&mut s)[0], [80.0, 90.0]));
    // Add a point in the middle of the closing edge (from the last point back to the first) and
    // of the top edge, then delete one.
    s.execute("shape.addPoint", &json!({"segment": 0})).unwrap();
    assert_eq!(pts(&mut s).len(), 5);
    s.execute("shape.addPoint", &json!({"segment": 1, "t": 0.5})).unwrap();
    let v = pts(&mut s);
    assert_eq!(v.len(), 6);
    assert!(near(v[1], [(80.0 + 300.0) / 2.0, (90.0 + 100.0) / 2.0]), "{v:?}");
    s.execute("shape.deletePoint", &json!({"index": 1})).unwrap();
    s.execute("shape.deletePoint", &json!({"index": 0})).unwrap();
    assert_eq!(pts(&mut s).len(), 4);
    // Bad input is an error, not a panic; an outline keeps two points.
    assert!(s.execute("shape.movePoint", &json!({"index": 99, "x": 1, "y": 1})).is_err());
    assert!(s.execute("shape.movePoint", &json!({"index": 0, "x": f64::NAN, "y": 1})).is_err());
    s.execute("shape.deletePoint", &json!({"index": 0})).unwrap();
    s.execute("shape.deletePoint", &json!({"index": 0})).unwrap();
    assert!(s.execute("shape.deletePoint", &json!({"index": 0})).is_err());
    // Each edit is one undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pts(&mut s).len(), 3);
    // It saves as custom geometry.
    let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap();
    s.execute("file.openBytes", &json!({"name": "e.pptx", "data": cmd::base64_encode(&bytes)})).unwrap();
    let back = s.doc().unwrap().doc.slides.iter().flat_map(|sl| sl.shapes.iter()).find(|sh| sh.id.0 == id as u32).map(|sh| sh.geom.clone());
    assert!(matches!(back, Some(Geom::Custom { .. })), "{back:?}");
}

#[test]
fn edit_points_with_the_pointer_and_curves() {
    use crate::tools::{Mods, PointerEvent, PointerKind};
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let pts =
        |s: &mut Session| -> Vec<[f64; 2]> { serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][0].clone()).unwrap() };
    let v = pts(&mut s);
    assert!(v.len() >= 4, "{v:?}");
    let ev = |kind, x: f64, y: f64, cmd: bool| PointerEvent { kind, x, y, mods: Mods { cmd, ..Default::default() }, ..Default::default() };
    // Drag the first vertex 30 pt left: one undo step.
    let [x0, y0] = v[0];
    s.pointer(ev(PointerKind::Down, x0, y0, false)).unwrap();
    s.pointer(ev(PointerKind::Drag, x0 - 15.0, y0, false)).unwrap();
    s.pointer(ev(PointerKind::Drag, x0 - 30.0, y0, false)).unwrap();
    s.pointer(ev(PointerKind::Up, x0 - 30.0, y0, false)).unwrap();
    let w = pts(&mut s);
    assert!((w[0][0] - (x0 - 30.0)).abs() < 1e-3 && (w[0][1] - y0).abs() < 1e-3, "{w:?}");
    assert!(w[1..].iter().zip(&v[1..]).all(|(a, b)| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((pts(&mut s)[0][0] - x0).abs() < 1e-3);
    // Ctrl-click a vertex deletes it.
    let n = pts(&mut s).len();
    let [x1, y1] = pts(&mut s)[1];
    s.pointer(ev(PointerKind::Down, x1, y1, true)).unwrap();
    s.pointer(ev(PointerKind::Up, x1, y1, true)).unwrap();
    assert_eq!(pts(&mut s).len(), n - 1);
    // Escape leaves Edit Points; then a click on empty slide doesn't touch the shape.
    s.key("Escape", Mods::default()).unwrap();
    assert!(s.tool.edit_points.is_none());
}

/// Esc before the button is released cancels a point or handle drag in Edit Points: the shape
/// is as it was at the press, no undo step is added, and Edit Points stays on.
#[test]
fn edit_points_escape_cancels_a_point_or_handle_drag() {
    use crate::tools::{Mods, PointerEvent, PointerKind};
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let id = deckcraft_model::ShapeId(s.execute("shape.points", &json!({})).unwrap()["id"].as_u64().unwrap() as u32);
    let path = |s: &Session| s.doc().unwrap().shape(id).map(|sh| format!("{:?}", sh.geom)).unwrap_or_default();
    let undo_len = |s: &Session| s.doc().unwrap().history.undo.len();
    let ev = |kind, x: f64, y: f64| PointerEvent { kind, x, y, mods: Mods::default(), ..Default::default() };
    let (before, steps) = (path(&s), undo_len(&s));
    // A vertex: drag it, press Esc, keep dragging, release.
    let v: Vec<[f64; 2]> = serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][0].clone()).unwrap();
    let [x0, y0] = v[0];
    s.pointer(ev(PointerKind::Down, x0, y0)).unwrap();
    s.pointer(ev(PointerKind::Drag, x0 - 30.0, y0)).unwrap();
    assert_ne!(path(&s), before, "the drag moves the point");
    assert_eq!(s.key("Escape", Mods::default()).unwrap()["handled"], true);
    assert_eq!(path(&s), before, "Esc puts the point back");
    assert!(!s.tool.dragging());
    s.pointer(ev(PointerKind::Drag, x0 - 50.0, y0)).unwrap();
    s.pointer(ev(PointerKind::Up, x0 - 50.0, y0)).unwrap();
    assert_eq!(path(&s), before, "the rest of the drag does nothing");
    assert_eq!(undo_len(&s), steps, "no undo step");
    assert_eq!(s.tool.editing_points(s.doc().unwrap()), Some(id), "Edit Points stays on");
    // A handle of the same point, which the press on the point shows.
    let st = s.doc().unwrap();
    let (_, ho, _) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 0).unwrap();
    let ho = ho.unwrap();
    s.pointer(ev(PointerKind::Down, ho.x, ho.y)).unwrap();
    s.pointer(ev(PointerKind::Drag, ho.x + 20.0, ho.y + 20.0)).unwrap();
    assert_ne!(path(&s), before, "the drag moves the handle");
    s.key("Escape", Mods::default()).unwrap();
    s.pointer(ev(PointerKind::Up, ho.x + 20.0, ho.y + 20.0)).unwrap();
    assert_eq!(path(&s), before, "Esc puts the handle back");
    assert_eq!(undo_len(&s), steps, "no undo step");
    assert_eq!(s.tool.editing_points(s.doc().unwrap()), Some(id), "Edit Points stays on");
    // Without a drag, Esc still leaves Edit Points.
    s.key("Escape", Mods::default()).unwrap();
    assert!(s.tool.edit_points.is_none());
}

#[test]
fn edit_points_path_parse_and_write() {
    use crate::cmd::points::{Seg, parse, vertices, write};
    let segs = parse("M 0 0 L 10 0 C 10 5 5 10 0 10 Z junk L");
    // The closing edge is made explicit; its end is not a vertex of its own.
    assert_eq!(segs.len(), 5);
    assert!(matches!(segs[3], Seg::L(_)));
    assert_eq!(vertices(&segs), vec![0, 1, 2]);
    assert_eq!(write(&parse(&write(&segs))), write(&segs));
    assert!(parse("C 1 2 3").is_empty());
}

#[test]
fn edit_points_types_and_handles() {
    use crate::tools::{Mods, PointerEvent, PointerKind};
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let q = |s: &mut Session| s.execute("shape.points", &json!({})).unwrap();
    assert_eq!(q(&mut s)["types"][0][1], "corner");
    // A rectangle's corner has no handles until it is a smooth point.
    let id = deckcraft_model::ShapeId(q(&mut s)["id"].as_u64().unwrap() as u32);
    let handles = |s: &Session| {
        let st = s.doc().unwrap();
        crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 1).unwrap()
    };
    assert_eq!((handles(&s).0, handles(&s).1), (None, None));
    assert!(s.execute("shape.moveHandle", &json!({"index": 1, "side": "out", "x": 0, "y": 0})).is_err());
    s.execute("shape.pointType", &json!({"index": 1, "type": "smooth"})).unwrap();
    assert_eq!(q(&mut s)["types"][0][1], "smooth");
    let (hi, ho, v) = handles(&s);
    let (hi, ho) = (hi.unwrap(), ho.unwrap());
    assert!(((hi - v).hypot() - (ho - v).hypot()).abs() < 1e-6);
    assert!(((hi - v).normalize() + (ho - v).normalize()).hypot() < 1e-6);
    // Dragging one handle of a smooth point mirrors the other.
    let to = v + deckcraft_geom::Vec2::new(40.0, 10.0);
    s.execute("shape.moveHandle", &json!({"index": 1, "side": "out", "x": to.x, "y": to.y})).unwrap();
    let (hi, ho, v) = handles(&s);
    assert!((ho.unwrap() - to).hypot() < 1e-6 || q(&mut s)["types"][0][1] == "smooth");
    assert!(((hi.unwrap() - v) + (ho.unwrap() - v)).hypot() < 1e-6);
    // Straight: in line, lengths kept; corner: independent.
    s.execute("shape.pointType", &json!({"index": 1, "type": "straight"})).unwrap();
    let (_, ho, v) = handles(&s);
    let far = v + (ho.unwrap() - v) * 3.0;
    s.execute("shape.moveHandle", &json!({"index": 1, "side": "out", "x": far.x, "y": far.y, "type": "straight"})).unwrap();
    assert_eq!(q(&mut s)["types"][0][1], "straight");
    s.execute("shape.pointType", &json!({"index": 1, "type": "corner"})).unwrap();
    let (hi0, ho, v) = handles(&s);
    let off = v + deckcraft_geom::Vec2::new(0.0, -30.0);
    let _ = ho;
    // (The pointer passes the type last chosen for the vertex, as here.)
    s.execute("shape.moveHandle", &json!({"index": 1, "side": "out", "x": off.x, "y": off.y, "type": "corner"})).unwrap();
    let (hi1, _, v1) = handles(&s);
    assert!(((hi1.unwrap() - v1) - (hi0.unwrap() - v)).hypot() < 1e-6);
    assert_eq!(q(&mut s)["types"][0][1], "corner");
    assert!(s.execute("shape.pointType", &json!({"index": 1, "type": "wobbly"})).is_err());
    // With the pointer: click a vertex to show its handles, drag one (one undo step).
    s.execute("shape.pointType", &json!({"index": 2, "type": "smooth"})).unwrap();
    let st = s.doc().unwrap();
    let (_, ho, v) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 2).unwrap();
    let ho = ho.unwrap();
    let ev = |kind, x: f64, y: f64| PointerEvent { kind, x, y, mods: Mods::default(), ..Default::default() };
    s.pointer(ev(PointerKind::Down, v.x, v.y)).unwrap();
    s.pointer(ev(PointerKind::Up, v.x, v.y)).unwrap();
    assert_eq!(s.tool.edit_vertex, Some((0, 2)));
    s.pointer(ev(PointerKind::Down, ho.x, ho.y)).unwrap();
    s.pointer(ev(PointerKind::Drag, ho.x + 20.0, ho.y + 20.0)).unwrap();
    s.pointer(ev(PointerKind::Up, ho.x + 20.0, ho.y + 20.0)).unwrap();
    let st = s.doc().unwrap();
    let (_, ho2, _) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 2).unwrap();
    assert!((ho2.unwrap() - (ho + deckcraft_geom::Vec2::new(20.0, 20.0))).hypot() < 1e-3, "{ho2:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let (_, ho3, _) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 2).unwrap();
    assert!((ho3.unwrap() - ho).hypot() < 1e-3);
}

/// Alt, Shift or Ctrl held while dragging a handle makes the point a corner, smooth or straight
/// point, and the point keeps that type for the next drag.
#[test]
fn edit_points_handle_drag_modifiers_set_the_point_type() {
    use crate::tools::{Mods, PointerEvent, PointerKind};
    use deckcraft_geom::Vec2;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let id = deckcraft_model::ShapeId(s.execute("shape.points", &json!({})).unwrap()["id"].as_u64().unwrap() as u32);
    let handles = |s: &Session| {
        let st = s.doc().unwrap();
        let (hi, ho, v) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 0).unwrap();
        (hi.unwrap(), ho.unwrap(), v)
    };
    let ev = |kind, p: deckcraft_geom::Point, mods: Mods| PointerEvent { kind, x: p.x, y: p.y, mods, ..Default::default() };
    let drag = |s: &mut Session, from: deckcraft_geom::Point, to: deckcraft_geom::Point, mods: Mods| {
        s.pointer(ev(PointerKind::Down, from, Mods::default())).unwrap();
        s.pointer(ev(PointerKind::Drag, to, mods)).unwrap();
        s.pointer(ev(PointerKind::Up, to, mods)).unwrap();
    };
    // Click the point to show its handles.
    let (hi, ho, v) = handles(&s);
    drag(&mut s, v, v, Mods::default());
    assert_eq!(s.tool.edit_vertex, Some((0, 0)));
    // Alt: only the dragged handle moves.
    let to = ho + Vec2::new(10.0, -25.0);
    drag(&mut s, ho, to, Mods { alt: true, ..Default::default() });
    let (hi1, ho1, _) = handles(&s);
    assert!((ho1 - to).hypot() < 1e-3, "{ho1:?}");
    assert!((hi1 - hi).hypot() < 1e-3, "the other handle stays: {hi1:?} {hi:?}");
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "corner");
    // A plain drag afterwards keeps it a corner point.
    let to2 = ho1 + Vec2::new(5.0, 5.0);
    drag(&mut s, ho1, to2, Mods::default());
    assert!((handles(&s).0 - hi).hypot() < 1e-3);
    // Shift: the other handle mirrors the dragged one at the same length.
    let to3 = v + Vec2::new(0.0, 40.0);
    drag(&mut s, to2, to3, Mods { shift: true, ..Default::default() });
    let (hi3, ho3, _) = handles(&s);
    assert!((ho3 - to3).hypot() < 1e-3, "{ho3:?}");
    assert!((hi3 - (v - Vec2::new(0.0, 40.0))).hypot() < 1e-3, "{hi3:?}");
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "smooth");
    // Ctrl: the other handle turns in line and keeps its length.
    let to4 = v + Vec2::new(30.0, 0.0);
    drag(&mut s, ho3, to4, Mods { cmd: true, ..Default::default() });
    let (hi4, ho4, _) = handles(&s);
    assert!((ho4 - to4).hypot() < 1e-3, "{ho4:?}");
    assert!((hi4 - (v - Vec2::new(40.0, 0.0))).hypot() < 1e-3, "{hi4:?}");
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "straight");
}

/// Esc during a handle drag with Shift also takes back the point type the modifier chose, so the
/// next plain drag still treats the point as a corner.
#[test]
fn edit_points_escape_takes_back_the_point_type_of_a_modifier_drag() {
    use crate::tools::{Mods, PointerEvent, PointerKind};
    use deckcraft_geom::Vec2;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let id = deckcraft_model::ShapeId(s.execute("shape.points", &json!({})).unwrap()["id"].as_u64().unwrap() as u32);
    let handles = |s: &Session| {
        let st = s.doc().unwrap();
        let (hi, ho, v) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 0).unwrap();
        (hi.unwrap(), ho.unwrap(), v)
    };
    let ev = |kind, p: deckcraft_geom::Point, mods: Mods| PointerEvent { kind, x: p.x, y: p.y, mods, ..Default::default() };
    let alt = Mods { alt: true, ..Default::default() };
    let (_, ho, v) = handles(&s);
    s.pointer(ev(PointerKind::Down, v, Mods::default())).unwrap();
    s.pointer(ev(PointerKind::Up, v, Mods::default())).unwrap();
    // Alt makes it a corner point.
    let to = ho + Vec2::new(10.0, -25.0);
    s.pointer(ev(PointerKind::Down, ho, Mods::default())).unwrap();
    s.pointer(ev(PointerKind::Drag, to, alt)).unwrap();
    s.pointer(ev(PointerKind::Up, to, alt)).unwrap();
    let (hi1, ho1, _) = handles(&s);
    let kind = s.tool.vertex_kind.clone();
    // Shift would make it smooth; Esc cancels that drag.
    s.pointer(ev(PointerKind::Down, ho1, Mods::default())).unwrap();
    s.pointer(ev(PointerKind::Drag, v + Vec2::new(0.0, 40.0), Mods { shift: true, ..Default::default() })).unwrap();
    s.key("Escape", Mods::default()).unwrap();
    s.pointer(ev(PointerKind::Up, v + Vec2::new(0.0, 40.0), Mods::default())).unwrap();
    assert_eq!(s.tool.vertex_kind, kind);
    // A plain drag leaves the other handle where it is.
    s.pointer(ev(PointerKind::Down, ho1, Mods::default())).unwrap();
    s.pointer(ev(PointerKind::Drag, ho1 + Vec2::new(5.0, 5.0), Mods::default())).unwrap();
    s.pointer(ev(PointerKind::Up, ho1 + Vec2::new(5.0, 5.0), Mods::default())).unwrap();
    assert!((handles(&s).0 - hi1).hypot() < 1e-3, "the other handle stays: {:?} {hi1:?}", handles(&s).0);
}

/// A handle drag without a modifier follows the point type remembered with the document that
/// Undo or Redo restores, and only on the shape the type was chosen on.
#[test]
fn edit_points_remembered_point_type_follows_undo_redo_and_its_shape() {
    use crate::tools::{Mods, PointerEvent, PointerKind};
    use deckcraft_geom::Vec2;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let id = deckcraft_model::ShapeId(s.execute("shape.points", &json!({})).unwrap()["id"].as_u64().unwrap() as u32);
    let handles = |s: &Session| {
        let st = s.doc().unwrap();
        let (hi, ho, v) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, 0).unwrap();
        (hi.unwrap(), ho.unwrap(), v)
    };
    let ev = |kind, p: deckcraft_geom::Point, mods: Mods| PointerEvent { kind, x: p.x, y: p.y, mods, ..Default::default() };
    let drag = |s: &mut Session, from: deckcraft_geom::Point, to: deckcraft_geom::Point, mods: Mods| {
        s.pointer(ev(PointerKind::Down, from, Mods::default())).unwrap();
        s.pointer(ev(PointerKind::Drag, to, mods)).unwrap();
        s.pointer(ev(PointerKind::Up, to, mods)).unwrap();
    };
    let (_, ho, v) = handles(&s);
    drag(&mut s, v, v, Mods::default());
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "smooth");
    drag(&mut s, ho, ho + Vec2::new(10.0, -25.0), Mods { alt: true, ..Default::default() });
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "corner");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "smooth");
    // A plain drag moves the other handle with the dragged one, as for a smooth point.
    let (_, ho1, _) = handles(&s);
    let to = v + Vec2::new(0.0, 40.0);
    drag(&mut s, ho1, to, Mods::default());
    let (hi2, ho2, _) = handles(&s);
    assert!((ho2 - to).hypot() < 1e-3, "{ho2:?}");
    assert!((hi2 - (v - Vec2::new(0.0, 40.0))).hypot() < 1e-3, "the other handle mirrors the dragged one: {hi2:?}");
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["types"][0][0], "smooth");
    // Undo of a Corner Point choice that left the outline as it was: the point is smooth again.
    s.execute("shape.pointType", &json!({"index": 0, "type": "corner"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let to = v + Vec2::new(0.0, 50.0);
    drag(&mut s, v + Vec2::new(0.0, 40.0), to, Mods::default());
    let (hi3, ho3, _) = handles(&s);
    assert!((ho3 - to).hypot() < 1e-3, "{ho3:?}");
    assert!((hi3 - (v - Vec2::new(0.0, 50.0))).hypot() < 1e-3, "the other handle mirrors the dragged one: {hi3:?}");
    // Undo of a step that leaves the outline alone keeps a Straight choice, which equal handles
    // cannot show: a plain drag keeps the other handle's length.
    s.execute("shape.pointType", &json!({"index": 0, "type": "straight"})).unwrap();
    s.execute("shape.fill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let to2 = v + Vec2::new(0.0, 70.0);
    drag(&mut s, to, to2, Mods::default());
    let (hi4, ho4, _) = handles(&s);
    assert!((ho4 - to2).hypot() < 1e-3, "{ho4:?}");
    assert!((hi4 - (v - Vec2::new(0.0, 50.0))).hypot() < 1e-3, "the other handle keeps its length: {hi4:?}");
    // Redo brings a Corner Point choice back with the step: a plain drag moves one handle.
    s.execute("shape.pointType", &json!({"index": 0, "type": "corner"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    drag(&mut s, to2, to2 + Vec2::new(10.0, 0.0), Mods::default());
    let (hi5, ho5, _) = handles(&s);
    assert!((ho5 - (to2 + Vec2::new(10.0, 0.0))).hypot() < 1e-3, "{ho5:?}");
    assert!((hi5 - hi4).hypot() < 1e-3, "the other handle stays: {hi5:?}");
    // A Point Type choice that fails leaves the remembered type as it was.
    assert!(s.execute("shape.pointType", &json!({"index": 99, "type": "smooth"})).is_err());
    assert_eq!(s.tool.vertex_kind, Some((id, 0, 0, "corner".to_string())));
    // The remembered type belongs to its shape: the same point of another ellipse stays smooth.
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 300, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let other = deckcraft_model::ShapeId(s.execute("shape.points", &json!({})).unwrap()["id"].as_u64().unwrap() as u32);
    assert_ne!(other, id);
    let handles_of = |s: &Session| {
        let st = s.doc().unwrap();
        let (hi, ho, v) = crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(other).unwrap(), 0, 0).unwrap();
        (hi.unwrap(), ho.unwrap(), v)
    };
    let (_, ho6, v6) = handles_of(&s);
    drag(&mut s, v6, v6, Mods::default());
    let to6 = v6 + Vec2::new(0.0, 40.0);
    drag(&mut s, ho6, to6, Mods::default());
    let (hi6, _, _) = handles_of(&s);
    assert!((hi6 - (v6 - Vec2::new(0.0, 40.0))).hypot() < 1e-3, "the other handle mirrors the dragged one: {hi6:?}");
    // Another document can have a shape with the same id: a change of active document forgets the
    // remembered type, and choosing the active document again keeps it.
    s.execute("shape.pointType", &json!({"index": 0, "type": "corner"})).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    assert_eq!(s.tool.vertex_kind, None);
    s.tool.vertex_kind = Some((other, 0, 0, "corner".to_string()));
    let new_doc = s.active_index().unwrap();
    s.set_active(new_doc);
    assert!(s.tool.vertex_kind.is_some());
    s.set_active(0);
    assert_eq!(s.tool.vertex_kind, None);
}

#[test]
fn edit_points_straight_and_curved_segments() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let q = |s: &mut Session| s.execute("shape.points", &json!({})).unwrap();
    let before = q(&mut s)["paths"].clone();
    // The closing edge ends on the first point, so it is segment 0; an outline starts straight.
    assert_eq!(q(&mut s)["segments"][0], json!(["straight", "straight", "straight", "straight"]));
    // Curved Segment: the top edge gets handles at its thirds, so it looks the same until dragged.
    s.execute("shape.segmentType", &json!({"segment": 1, "type": "curved"})).unwrap();
    assert_eq!(q(&mut s)["segments"][0], json!(["straight", "curved", "straight", "straight"]));
    assert_eq!(q(&mut s)["paths"], before);
    let id = deckcraft_model::ShapeId(q(&mut s)["id"].as_u64().unwrap() as u32);
    let handles = |s: &Session, i| {
        let st = s.doc().unwrap();
        crate::cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), 0, i).unwrap()
    };
    let (out0, in1) = (handles(&s, 0).1.unwrap(), handles(&s, 1).0.unwrap());
    assert!((out0 - deckcraft_geom::Point::new(100.0 + 200.0 / 3.0, 100.0)).hypot() < 1e-3, "{out0:?}");
    assert!((in1 - deckcraft_geom::Point::new(100.0 + 400.0 / 3.0, 100.0)).hypot() < 1e-3, "{in1:?}");
    // Bend it, then Straight Segment drops its handles; the points stay where they are.
    s.execute("shape.moveHandle", &json!({"index": 1, "side": "in", "x": in1.x, "y": 60})).unwrap();
    let bent = q(&mut s)["paths"].clone();
    s.execute("shape.segmentType", &json!({"segment": 1, "type": "straight"})).unwrap();
    assert_eq!(q(&mut s)["segments"][0][1], "straight");
    assert_eq!((handles(&s, 0).1, handles(&s, 1).0), (None, None));
    assert_eq!(q(&mut s)["paths"], before);
    // Each change is one undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(q(&mut s)["segments"][0][1], "curved");
    assert_eq!(q(&mut s)["paths"], bent);
    // The closing edge is segment 0.
    s.execute("shape.segmentType", &json!({"segment": 0, "type": "curved"})).unwrap();
    assert_eq!(q(&mut s)["segments"][0][0], "curved");
    // Asking for the type a segment already has is not an undo step.
    let depth = s.doc().unwrap().history.undo.len();
    s.execute("shape.segmentType", &json!({"segment": 2, "type": "straight"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), depth);
    assert!(s.execute("shape.segmentType", &json!({"segment": 9, "type": "curved"})).is_err());
    assert!(s.execute("shape.segmentType", &json!({"segment": 1, "type": "wavy"})).is_err());
}

#[test]
fn edit_points_open_and_close_path() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let pts =
        |s: &mut Session| -> Vec<[f64; 2]> { serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][0].clone()).unwrap() };
    let d = |s: &Session| match &s.doc().unwrap().selected_shapes()[0].geom {
        deckcraft_model::Geom::Custom { paths } => paths[0].d.clone(),
        g => panic!("{g:?}"),
    };
    assert!(s.execute("shape.closePath", &json!({"index": 0})).is_err(), "the outline is closed already");
    // A point type remembered for handle drags belongs to the old numbering: opening forgets it.
    s.tool.vertex_kind = s.tool.edit_points.map(|id| (id, 0, 2, "straight".to_string()));
    assert!(s.tool.vertex_kind.is_some());
    // Open Path at the bottom-right corner: the outline now starts and ends there, as two points.
    s.execute("shape.openPath", &json!({"index": 2})).unwrap();
    assert!(!d(&s).contains('Z'), "{}", d(&s));
    assert_eq!(s.tool.vertex_kind, None);
    let v = pts(&mut s);
    assert_eq!(v, vec![[300.0, 200.0], [100.0, 200.0], [100.0, 100.0], [300.0, 100.0], [300.0, 200.0]]);
    assert!(s.execute("shape.openPath", &json!({"index": 1})).is_err(), "the outline is open already");
    // The two ends move apart; Close Path joins them with a straight segment.
    s.execute("shape.movePoint", &json!({"index": 4, "x": 320, "y": 180})).unwrap();
    s.execute("shape.closePath", &json!({"index": 1})).unwrap();
    assert!(d(&s).ends_with('Z'), "{}", d(&s));
    assert_eq!(pts(&mut s).len(), 5);
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["segments"][0][0], "straight");
    // Ends that meet become one point again.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("shape.closePath", &json!({"index": 4})).unwrap();
    assert_eq!(pts(&mut s), vec![[300.0, 200.0], [100.0, 200.0], [100.0, 100.0], [300.0, 100.0]]);
    // Opening at the first point keeps the order.
    s.execute("shape.openPath", &json!({"index": 0})).unwrap();
    assert_eq!(pts(&mut s), vec![[300.0, 200.0], [100.0, 200.0], [100.0, 100.0], [300.0, 100.0], [300.0, 200.0]]);
    assert!(s.execute("shape.openPath", &json!({"index": 9})).is_err());
}

#[test]
fn edit_points_delete_segment_opens_the_outline() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let pts =
        |s: &mut Session| -> Vec<[f64; 2]> { serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][0].clone()).unwrap() };
    let d = |s: &Session| match &s.doc().unwrap().selected_shapes()[0].geom {
        deckcraft_model::Geom::Custom { paths } => paths[0].d.clone(),
        g => panic!("{g:?}"),
    };
    // A point type remembered for handle drags belongs to the old numbering: deleting forgets it.
    s.execute("shape.pointType", &json!({"index": 2, "type": "straight"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    // The right edge ends at point 2: the outline now starts at its end and ends at its start.
    s.execute("shape.deleteSegment", &json!({"segment": 2})).unwrap();
    assert!(!d(&s).contains('Z'), "{}", d(&s));
    assert_eq!(s.tool.vertex_kind, None);
    assert_eq!(pts(&mut s), vec![[300.0, 200.0], [100.0, 200.0], [100.0, 100.0], [300.0, 100.0]]);
    assert_eq!(s.execute("shape.points", &json!({})).unwrap()["segments"][0], json!([null, "straight", "straight", "straight"]));
    // A segment of an open outline cannot be deleted, as in PowerPoint, where the item is grayed out.
    assert!(s.execute("shape.deleteSegment", &json!({"segment": 1})).is_err());
    // One undo step brings the closed outline back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(d(&s).ends_with('Z'), "{}", d(&s));
    assert_eq!(pts(&mut s), vec![[100.0, 100.0], [300.0, 100.0], [300.0, 200.0], [100.0, 200.0]]);
    // The closing edge ends at point 0.
    s.execute("shape.deleteSegment", &json!({"segment": 0})).unwrap();
    assert!(!d(&s).contains('Z'), "{}", d(&s));
    assert_eq!(pts(&mut s), vec![[100.0, 100.0], [300.0, 100.0], [300.0, 200.0], [100.0, 200.0]]);
    assert!(s.execute("shape.deleteSegment", &json!({"segment": 0})).is_err(), "the first point of an open outline ends no segment");
    assert!(s.execute("shape.deleteSegment", &json!({"segment": 9})).is_err());
}

/// Adding or deleting a point renumbers the points: a point type remembered for handle drags is
/// forgotten, as it is when the outline opens or closes.
#[test]
fn edit_points_add_and_delete_point_forget_the_point_type() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    s.execute("shape.pointType", &json!({"index": 2, "type": "straight"})).unwrap();
    assert!(s.tool.vertex_kind.is_some());
    s.execute("shape.addPoint", &json!({"segment": 1})).unwrap();
    assert_eq!(s.tool.vertex_kind, None);
    s.execute("shape.pointType", &json!({"index": 2, "type": "straight"})).unwrap();
    s.execute("shape.deletePoint", &json!({"index": 1})).unwrap();
    assert_eq!(s.tool.vertex_kind, None);
}

/// A right click on a segment records where on it the click was, for Add Point.
#[test]
fn edit_points_right_click_records_the_place_on_the_segment() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    // A quarter of the way along the top edge, which ends at point 1.
    right_click(&mut s, 150.0, 100.0);
    assert_eq!(s.tool.edit_segment, Some((0, 1)));
    let t = s.tool.edit_segment_t.expect("the place on the segment");
    assert!((t - 0.25).abs() < 1e-9, "{t}");
    s.execute("shape.addPoint", &json!({"segment": 1, "t": t})).unwrap();
    let v = s.execute("shape.points", &json!({})).unwrap()["paths"][0].clone();
    assert_eq!(v, json!([[100.0, 100.0], [150.0, 100.0], [300.0, 100.0], [300.0, 200.0], [100.0, 200.0]]));
    // Between the places the hit test samples (40% of the way along the edge that now ends at
    // point 2) and on a curve, the new point goes where the click was.
    let added = |s: &mut Session, x: f64, y: f64| {
        right_click(s, x, y);
        let (path, seg) = s.tool.edit_segment.expect("a segment is picked");
        let t = s.tool.edit_segment_t.expect("the place on the segment");
        let before: Vec<[f64; 2]> = serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][path].clone()).unwrap();
        s.execute("shape.addPoint", &json!({"path": path, "segment": seg, "t": t})).unwrap();
        let after: Vec<[f64; 2]> = serde_json::from_value(s.execute("shape.points", &json!({})).unwrap()["paths"][path].clone()).unwrap();
        let new = after.iter().find(|q| !before.contains(q)).copied().expect("a new point");
        ((new[0] - x).hypot(new[1] - y), new)
    };
    let (miss, new) = added(&mut s, 210.0, 100.0);
    assert!(miss < 1e-3, "{new:?}");
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 300, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    // 30° up from the right-most point; the outline is a Bézier copy of the ellipse.
    let (x, y) = (200.0 + 100.0 * 30f64.to_radians().cos(), 350.0 - 50.0 * 30f64.to_radians().sin());
    let (miss, new) = added(&mut s, x, y);
    assert!(miss < 0.1, "{new:?}");
}

/// No segment ends at the first point of an open outline, also when a closed outline follows it
/// in the same path: Add Point there returns an error and leaves the path unchanged.
#[test]
fn edit_points_add_point_at_the_start_of_an_open_outline() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    // The donut's two rings are one path.
    s.execute("shape.insert", &json!({"preset": "donut", "rect": [100, 100, 200, 200]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    let d = |s: &Session| match &s.doc().unwrap().selected_shapes()[0].geom {
        deckcraft_model::Geom::Custom { paths } => paths[0].d.clone(),
        g => panic!("{g:?}"),
    };
    s.execute("shape.openPath", &json!({"index": 0})).unwrap();
    let before = d(&s);
    assert_eq!(before.matches('Z').count(), 1, "{before}");
    assert!(s.execute("shape.addPoint", &json!({"segment": 0})).is_err());
    assert_eq!(d(&s), before);
}

#[test]
fn edit_points_right_click_picks_the_point_or_the_segment() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    // The middle of the right edge: the segment ending at point 2.
    right_click(&mut s, 300.0, 150.0);
    assert_eq!((s.tool.edit_segment, s.tool.edit_vertex), (Some((0, 2)), None));
    right_click(&mut s, 300.0, 100.0);
    assert_eq!((s.tool.edit_segment, s.tool.edit_vertex), (None, Some((0, 1))));
    right_click(&mut s, 200.0, 150.0);
    assert_eq!((s.tool.edit_segment, s.tool.edit_vertex), (None, None));
}

/// A right-click on a control handle keeps the point menu: the vertex stays picked.
#[test]
fn edit_points_right_click_on_a_handle_keeps_the_picked_vertex() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    // The right-most point of the ellipse.
    right_click(&mut s, 300.0, 150.0);
    let (path, index) = s.tool.edit_vertex.expect("the point is picked");
    let st = s.doc().unwrap();
    let id = s.tool.editing_points(st).unwrap();
    let handle = cmd::points::slide_handles(&st.doc, &st.selection, st.shape(id).unwrap(), path, index)
        .and_then(|(hin, hout, _)| hout.or(hin))
        .expect("a smooth point has a handle");
    let r = right_click(&mut s, handle.x, handle.y);
    assert_eq!(r["hit"]["kind"], "handle", "{r}");
    assert_eq!((s.tool.edit_segment, s.tool.edit_vertex), (None, Some((path, index))));
}

/// #2576: reopening a file that is already open shows the open copy, unsaved edits and all,
/// instead of a second clean copy read from disk.
#[test]
fn opening_an_already_open_file_shows_the_open_copy_with_its_edits() {
    let mut s = session();
    let dir = std::env::temp_dir().join(format!("deckcraft-already-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let path = dir.join("deck.deckcraft").to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 100, 50]})).unwrap();
    let shapes = s.doc().unwrap().doc.slides[0].shapes.len();

    // Another spelling of the same file still matches, and keeps the unsaved edit.
    let other = dir.join("sub").join("..").join("deck.deckcraft").to_string_lossy().into_owned();
    let r = s.execute("file.open", &json!({"path": other})).unwrap();
    assert_eq!(r["alreadyOpen"], true, "{r}");
    assert_eq!(s.documents().len(), 1, "no second copy");
    assert_eq!(s.doc().unwrap().doc.slides[0].shapes.len(), shapes, "the unsaved edit is kept");
    for key in ["document", "slides", "missingFonts", "damagedMedia", "lostSlides", "importWarnings", "title", "path"] {
        assert!(r.get(key).is_some(), "{key} missing from {r}");
    }
    assert!(r["damagedMedia"].is_array(), "{r}");

    // A different file with the same name opens as its own document.
    let twin = dir.join("sub").join("deck.deckcraft");
    std::fs::write(&twin, std::fs::read(&path).unwrap()).unwrap();
    let r = s.execute("file.open", &json!({"path": twin.to_string_lossy()})).unwrap();
    assert!(r.get("alreadyOpen").is_none(), "{r}");
    assert_eq!(s.documents().len(), 2, "a different file is a different document");

    // Opening the first one again activates it, not the newer document.
    let r = s.execute("file.open", &json!({"path": path})).unwrap();
    assert_eq!(r["alreadyOpen"], true, "{r}");
    assert_eq!(r["document"], 0, "{r}");
    assert_eq!(s.active_index(), Some(0), "the open copy is shown");

    // The listing names both open documents, with their state.
    let list = s.execute("file.list", &json!({})).unwrap();
    let docs = list["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 2, "{list}");
    assert_eq!(docs[0]["index"], 0, "{list}");
    assert_eq!(docs[0]["path"], json!(path), "{list}");
    assert_eq!(docs[0]["dirty"], true, "{list}");
    assert_eq!(docs[0]["active"], true, "{list}");
    assert_eq!(docs[1]["active"], false, "{list}");

    // A path outside the automation read root is refused even when it is open.
    let root = dir.join("root");
    std::fs::create_dir_all(&root).unwrap();
    let roots = crate::file_access::AutomationRoots::new(std::slice::from_ref(&root), &[]).unwrap().unwrap();
    let refused = crate::file_access::confine(Some(&roots), || s.execute("file.open", &json!({"path": path})));
    assert!(refused.is_err(), "an open path outside the read root is still refused: {refused:?}");
    let enclosing = crate::file_access::AutomationRoots::new(std::slice::from_ref(&dir), &[]).unwrap().unwrap();
    let inside = crate::file_access::confine(Some(&enclosing), || s.execute("file.open", &json!({"path": path})));
    assert_eq!(inside.unwrap()["alreadyOpen"], true, "a path inside the read root still opens the open copy");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #392: a `.deckcraft` whose embedded picture is damaged opens as an untitled "(Repaired)"
/// copy with a message, so Save can't overwrite the original with the empty media.
#[test]
fn damaged_native_file_opens_as_repaired_copy() {
    let mut p = deckcraft_model::Presentation::default();
    p.add_media("a.png", "image/png", b"PICTURE-BYTES-0123456789".to_vec());
    let good = deckcraft_format::save(&p).unwrap();
    // PNGs are stored as they are, so flipping a byte breaks the entry's CRC.
    let mut bad = good.clone();
    let at = bad.windows(13).position(|w| w == b"PICTURE-BYTES").unwrap();
    bad[at] ^= 0xff;
    let dir = std::env::temp_dir().join(format!("deckcraft-392-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, bytes, damaged) in [("good.deckcraft", &good, false), ("bad.deckcraft", &bad, true)] {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let mut s = Session::new();
        s.ui_requests.clear();
        let r = s.execute("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        let st = s.doc().unwrap();
        assert_eq!(r["damagedMedia"].as_array().map(|a| a.len()), Some(usize::from(damaged)), "{r}");
        assert_eq!(st.path.is_none(), damaged, "{name}");
        assert_eq!(st.title.ends_with("(Repaired)"), damaged);
        assert_eq!(s.ui_requests.iter().any(|u| matches!(u, crate::UiRequest::Message { .. })), damaged);
        // Bytes route too.
        let r = s.execute("file.openBytes", &json!({"name": name, "data": crate::cmd::base64_encode(bytes)})).unwrap();
        assert_eq!(r["damagedMedia"].as_array().map(|a| a.len()), Some(usize::from(damaged)));
    }
    assert_eq!(std::fs::read(dir.join("bad.deckcraft")).unwrap(), bad, "original untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn motion_path_presets_have_paths_ids_and_round_trip() {
    use deckcraft_model::anim::{ANIMATIONS, AnimClass, preset_path};
    let paths: Vec<_> = ANIMATIONS.iter().filter(|a| a.2 == AnimClass::Path).collect();
    // Preset ids identify the effect when PowerPoint's file is read back: no two share one.
    let mut ids: Vec<u32> = paths.iter().map(|a| a.3).collect();
    ids.sort_unstable();
    let n = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), n, "duplicate motion-path preset ids");
    assert!(n >= 40, "{n} motion paths");
    let mut s = session();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 50, 50]})).unwrap()["id"].clone();
    s.execute("animation.set", &json!({"ids": [id], "effect": "heart", "class": "path"})).unwrap();
    let a = s.doc().unwrap().doc.slides[s.doc().unwrap().selection.slide].animations[0].clone();
    assert_eq!(a.path, preset_path("heart"));
    let p = s.doc().unwrap().doc.as_ref().clone();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).unwrap()).unwrap();
    let b = back.slides.iter().flat_map(|sl| &sl.animations).next().unwrap();
    assert_eq!((b.effect.as_str(), b.class), ("heart", AnimClass::Path));
    assert!(b.path.as_deref().is_some_and(|p| p.contains('L')));
}

/// Bullets and Numbering dialog: numbering takes a colour and a size like bullets do, and sizes
/// stay within PowerPoint's 25–400 %.
#[test]
fn numbering_takes_color_and_size() {
    let mut s = Session::with_new();
    s.execute("insert.textBox", &json!({"rect": [10, 10, 300, 100], "text": "One\nTwo"})).unwrap();
    {
        let id = s.doc().unwrap().selection.shapes[0];
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let shape = deckcraft_model::find_shape_mut(&mut std::sync::Arc::make_mut(&mut d.slides[0]).shapes, id).unwrap();
        let props = &mut shape.text.as_mut().unwrap().paragraphs[0].props;
        props.bullet_font_follow_text = Some(true);
        props.bullet_color_follow_text = Some(true);
        props.bullet_size_follow_text = Some(true);
        props.bullet_size_points = Some(12.0);
    }
    s.execute("format.numbering", &json!({"on": true, "scheme": "romanUcPeriod", "start": 3, "color": "accent2", "size": 150})).unwrap();
    let para = |s: &Session| {
        let st = s.doc().unwrap();
        let id = st.selection.shapes[0];
        st.shape(id).unwrap().text.as_ref().unwrap().paragraphs[0].props.clone()
    };
    let pp = para(&s);
    assert!(matches!(&pp.bullet, Some(deckcraft_model::text::Bullet::AutoNum { scheme, start_at: 3 }) if scheme == "romanUcPeriod"));
    assert_eq!(pp.bullet_size, Some(1.5));
    assert_eq!(pp.bullet_font_follow_text, Some(true));
    assert_eq!(pp.bullet_color_follow_text, None);
    assert_eq!(pp.bullet_size_follow_text, None);
    assert_eq!(pp.bullet_size_points, None);
    assert_eq!(pp.bullet_color, Some(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent2)));
    s.execute("format.bullets", &json!({"on": true, "char": "★", "size": 9000})).unwrap();
    assert_eq!(para(&s).bullet_size, Some(4.0));
    assert_eq!(para(&s).bullet_size_points, None);
    assert_eq!(para(&s).bullet_font_follow_text, None);
}

#[test]
fn paste_special_keeps_source_look_picture_or_text() {
    use deckcraft_model::style::{ColorBase, Fill};
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Q3 plan"})).unwrap();
    s.execute("shape.fill", &json!({"color": "accent1"})).unwrap();
    let old_accent = {
        let d = s.doc().unwrap();
        let sl = d.current_slide().unwrap();
        d.doc.master_for(sl).unwrap().0.scheme().get(deckcraft_color::SchemeSlot::Accent1)
    };
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("design.theme", &json!({"name": "Ember"})).unwrap();
    {
        let d = s.doc().unwrap();
        let sl = d.current_slide().unwrap();
        assert_ne!(d.doc.master_for(sl).unwrap().0.scheme().get(deckcraft_color::SchemeSlot::Accent1), old_accent);
    }
    let fill_of = |s: &Session, id: &Value| {
        let sid = deckcraft_model::ShapeId(id.as_u64().unwrap() as u32);
        s.doc().unwrap().shape(sid).unwrap().fill.clone()
    };

    let dest = s.execute("edit.pasteSpecial", &json!({"as": "destinationTheme"})).unwrap();
    assert!(matches!(fill_of(&s, &dest["ids"][0]), Some(Fill::Solid { color }) if matches!(color.base, ColorBase::Scheme { .. })));

    let keep = s.execute("edit.pasteSpecial", &json!({"as": "keepSource"})).unwrap();
    match fill_of(&s, &keep["ids"][0]) {
        Some(Fill::Solid { color }) => assert_eq!(color.base, ColorBase::Rgb { rgb: old_accent }),
        f => panic!("{f:?}"),
    }
    // The clipboard itself still holds the theme-following shape.
    assert!(matches!(&s.clipboard.shapes[0].fill, Some(Fill::Solid { color }) if matches!(color.base, ColorBase::Scheme { .. })));

    let pic = s.execute("edit.pasteSpecial", &json!({"as": "picture"})).unwrap();
    let pid = deckcraft_model::ShapeId(pic["id"].as_u64().or_else(|| pic["ids"][0].as_u64()).unwrap() as u32);
    let d = s.doc().unwrap();
    let sh = d.shape(pid).unwrap();
    let deckcraft_model::ShapeKind::Picture { fill } = &sh.kind else { panic!("{:?}", sh.kind) };
    assert_eq!(d.doc.media(fill.media).unwrap().content_type, "image/png");
    let x = sh.xfrm.unwrap();
    assert!((x.w - 216.0).abs() < 1.0 && (x.h - 116.0).abs() < 1.0, "{x:?}");

    let n = s.doc().unwrap().current_slide().unwrap().shapes.len();
    s.execute("edit.pasteSpecial", &json!({"as": "text"})).unwrap();
    let d = s.doc().unwrap();
    let last = d.current_slide().unwrap().shapes.last().unwrap();
    assert_eq!(d.current_slide().unwrap().shapes.len(), n + 1);
    assert_eq!(last.text.as_ref().unwrap().text(), "Q3 plan");
    assert!(s.execute("edit.pasteSpecial", &json!({"as": "bogus"})).is_err());
}

/// Image export keeps the whole slide: the scale is lowered so the picture fits the renderer's
/// largest side (past it the renderer clips, and big exports came out cropped).
#[test]
fn image_export_scale_fits_the_largest_picture() {
    let mut s = Session::with_new();
    let doc = s.doc().unwrap().doc.clone();
    assert_eq!(crate::cmd::file::image_scale(&doc, 2.0), 2.0);
    assert_eq!(crate::cmd::file::image_scale(&doc, f64::NAN), 1.0);
    let max = f64::from(deckcraft_render::MAX_SIDE);
    assert_eq!(crate::cmd::file::image_scale(&doc, 16.0), 16.0, "16× of 960 pt fits");
    s.execute("design.slideSize", &json!({"w": 4032, "h": 72})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let k = crate::cmd::file::image_scale(&doc, 4.0);
    assert!(k * 4032.0 <= max + 1e-6 && k * 4032.0 > max - 1.0, "{k}");
}

/// Exporting every slide as images: when one file can't be written, the error says which
/// slides already were.
#[test]
fn a_failed_all_slides_export_says_what_was_written() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("deck2.png")).unwrap();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let e = s.execute("file.export", &json!({"path": dir.join("deck.png").to_string_lossy(), "all": true, "scale": 0.1})).unwrap_err().to_string();
    assert!(e.contains("slides 1–1 were written"), "{e}");
    assert!(dir.join("deck1.png").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Undo keeps a bounded amount of memory: deck-wide edits (each step holds a copy of every
/// slide) are dropped oldest first once the steps pass the byte budget, while ordinary small
/// edits still get the full step count.
#[test]
fn undo_history_is_capped_by_memory_as_well_as_steps() {
    let mut s = Session::with_new();
    for _ in 0..40 {
        s.execute("slide.new", &json!({})).unwrap();
    }
    let one_copy = crate::undo_cost(&s.doc().unwrap().doc, &Presentation::default());
    assert!(one_copy > 0);
    s.doc_mut().unwrap().history = History { limit: 500, byte_limit: one_copy * 10, ..Default::default() };
    for i in 0..30 {
        // Resizing the slides rescales every shape on every slide: a new copy of each.
        let w = if i % 2 == 0 { 720 } else { 960 };
        s.execute("design.slideSize", &json!({"w": w, "h": 540})).unwrap();
    }
    let n = s.doc().unwrap().history.undo.len();
    assert!((5..=11).contains(&n), "{n} deck-wide steps kept");
    // Still undoable, newest first.
    s.execute("edit.undo", &json!({})).unwrap();
    // Small edits: each keeps one slide's copy, so many fit.
    let mut s = Session::with_new();
    s.doc_mut().unwrap().history.byte_limit = one_copy * 10;
    for _ in 0..120 {
        s.execute("slide.new", &json!({})).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), 120);
}

/// A slide's notes count toward the undo budget: small edits to a slide with large notes keep a
/// copy of those notes per step, and must not slip past the budget as if the slide were empty.
#[test]
fn undo_history_counts_slide_notes() {
    let mut s = Session::with_new();
    let notes = "n".repeat(1 << 20);
    s.edit(|doc, _| {
        std::sync::Arc::make_mut(&mut doc.slides[0]).notes = deckcraft_model::text::TextBody::from_text(&notes);
        Ok(())
    })
    .unwrap();
    s.doc_mut().unwrap().history = History { limit: 500, byte_limit: 8 << 20, ..Default::default() };
    for i in 0..40 {
        s.execute("slide.rename", &json!({"name": format!("v{i}"), "index": 0})).unwrap();
    }
    let n = s.doc().unwrap().history.undo.len();
    assert!((1..=8).contains(&n), "{n} steps of 1 MB notes kept under an 8 MB budget");
}

#[test]
fn picture_styles_replace_each_other_in_one_step() {
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf,
        0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60,
        0x82,
    ];
    let mut s = session();
    let data = cmd::base64_encode(PNG);
    let id = s.execute("insert.picture", &json!({"data": data, "name": "a.png", "rect": [100.0, 100.0, 200.0, 150.0]})).unwrap()["id"].clone();
    let pic = |s: &Session| s.doc().unwrap().shapes().iter().find(|sh| json!(sh.id) == id).unwrap().clone();
    assert_eq!(s.execute("picture.styles", &json!({})).unwrap().as_array().unwrap().len(), 24);

    s.execute("picture.style", &json!({"ids": [id], "style": "reflectedRoundedRectangle"})).unwrap();
    let p = pic(&s);
    assert_eq!(p.geom.preset_name(), Some("roundRect"));
    assert!(p.effects.as_ref().unwrap().reflection.is_some());

    // The next style replaces the whole look: no leftover reflection.
    s.execute("picture.style", &json!({"ids": [id], "style": "simpleFrameWhite"})).unwrap();
    let p = pic(&s);
    assert_eq!(p.geom.preset_name(), Some("rect"));
    let e = p.effects.as_ref().unwrap();
    assert!(e.reflection.is_none() && e.outer_shadow.is_some());
    assert_eq!(p.line.as_ref().and_then(|l| l.width), Some(7.0));

    s.execute("picture.style", &json!({"ids": [id], "style": "softEdgeOval"})).unwrap();
    let p = pic(&s);
    assert_eq!(p.geom.preset_name(), Some("ellipse"));
    assert_eq!(p.effects.as_ref().unwrap().soft_edge, Some(12.0));
    assert!(p.line.as_ref().is_some_and(|l| l.fill == Some(deckcraft_model::Fill::None)));

    // Survives PPTX.
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&doc).unwrap()).unwrap();
    let bp = back.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Picture { .. })).unwrap();
    assert_eq!(bp.geom.preset_name(), Some("ellipse"));
    assert_eq!(bp.effects.as_ref().and_then(|e| e.soft_edge), Some(12.0));

    // One undo step per style; none clears; unknown is refused.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pic(&s).geom.preset_name(), Some("rect"));
    s.execute("picture.style", &json!({"ids": [id], "style": "none"})).unwrap();
    assert!(pic(&s).effects.is_none() && pic(&s).line.is_none());
    assert!(s.execute("picture.style", &json!({"ids": [id], "style": "sparkly"})).is_err());
}

#[test]
fn picture_recolor_and_transparent_color() {
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf,
        0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60,
        0x82,
    ];
    let mut s = session();
    let id = s.execute("insert.picture", &json!({"data": cmd::base64_encode(PNG), "name": "a.png"})).unwrap()["id"].clone();
    let adj = |s: &Session| match &s.doc().unwrap().shapes().iter().find(|sh| json!(sh.id) == id).unwrap().kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.adjust.clone(),
        _ => panic!("not a picture"),
    };
    assert_eq!(s.execute("picture.recolors", &json!({})).unwrap().as_array().unwrap().len(), 21);
    s.execute("picture.recolor", &json!({"ids": [id], "preset": "bw50"})).unwrap();
    assert_eq!(adj(&s).bilevel, Some(0.5));
    // A new preset replaces the old one.
    s.execute("picture.recolor", &json!({"ids": [id], "preset": "accent2Light"})).unwrap();
    let a = adj(&s);
    assert!(a.bilevel.is_none());
    assert!(matches!(&a.duotone, Some((d, _)) if *d == deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent2)));
    s.execute("picture.recolor", &json!({"ids": [id], "preset": "washout"})).unwrap();
    let a = adj(&s);
    assert!(a.duotone.is_none() && a.brightness == 0.7 && a.contrast == -0.7);
    s.execute("picture.recolor", &json!({"ids": [id], "preset": "grayscale"})).unwrap();
    let a = adj(&s);
    assert!(a.grayscale && a.brightness == 0.0, "washout undone by the next preset");
    assert!(s.execute("picture.recolor", &json!({"ids": [id], "preset": "plaid"})).is_err());

    s.execute("picture.transparentColor", &json!({"ids": [id], "color": "#FFFFFF"})).unwrap();
    assert_eq!(adj(&s).clear_color, Some(deckcraft_color::Rgba::rgb(255, 255, 255)));
    // Both survive PPTX.
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&doc).unwrap()).unwrap();
    let ba = back.slides.iter().flat_map(|sl| &sl.shapes).find_map(|sh| match &sh.kind {
        deckcraft_model::ShapeKind::Picture { fill } => Some(fill.adjust.clone()),
        _ => None,
    });
    let ba = ba.unwrap();
    assert!(ba.grayscale);
    assert_eq!(ba.clear_color, Some(deckcraft_color::Rgba::rgb(255, 255, 255)));
    s.execute("picture.transparentColor", &json!({"ids": [id], "none": true})).unwrap();
    assert!(adj(&s).clear_color.is_none());
    s.execute("picture.recolor", &json!({"ids": [id], "preset": "none"})).unwrap();
    assert_eq!(adj(&s), deckcraft_model::style::PictureAdjust::default());
}

#[test]
fn transparent_color_at_a_point_takes_the_pictures_own_pixel_there() {
    // Red on the left half, blue on the right.
    let img = image::RgbaImage::from_fn(4, 2, |x, _| if x < 2 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = session();
    let id =
        s.execute("insert.picture", &json!({"data": cmd::base64_encode(&png), "name": "a.png", "rect": [100, 100, 400, 200]})).unwrap()["id"].clone();
    let clear = |s: &Session| match &s.doc().unwrap().shapes().iter().find(|sh| json!(sh.id) == id).unwrap().kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.adjust.clear_color,
        _ => panic!("not a picture"),
    };
    let red = deckcraft_color::Rgba::rgb(255, 0, 0);
    let blue = deckcraft_color::Rgba::rgb(0, 0, 255);
    s.execute("picture.transparentColor", &json!({"ids": [id], "at": [450, 200]})).unwrap();
    assert_eq!(clear(&s), Some(blue));
    // The picture's own colour, not the one drawn after a correction brightened it.
    s.execute("picture.adjust", &json!({"ids": [id], "brightness": 0.4})).unwrap();
    s.execute("picture.transparentColor", &json!({"ids": [id], "at": [150, 200]})).unwrap();
    assert_eq!(clear(&s), Some(red));
    // Flipped, the blue half is drawn on the left.
    s.execute("shape.flip", &json!({"ids": [id], "axis": "horizontal"})).unwrap();
    s.execute("picture.transparentColor", &json!({"ids": [id], "at": [150, 200]})).unwrap();
    assert_eq!(clear(&s), Some(blue));
    // Beside the picture there is no colour to take, and nothing changes.
    assert!(s.execute("picture.transparentColor", &json!({"ids": [id], "at": [50, 50]})).is_err());
    assert_eq!(clear(&s), Some(blue));
    // A spot that is already transparent hides a colour (black here, as in most PNGs): taking it
    // would clear the black drawn elsewhere in the picture.
    let img = image::RgbaImage::from_fn(4, 2, |x, _| if x < 2 { image::Rgba([0, 0, 0, 0]) } else { image::Rgba([0, 0, 0, 255]) });
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let logo =
        s.execute("insert.picture", &json!({"data": cmd::base64_encode(&png), "name": "b.png", "rect": [100, 400, 400, 200]})).unwrap()["id"].clone();
    assert!(s.execute("picture.transparentColor", &json!({"ids": [logo], "at": [150, 500]})).is_err());
    s.execute("picture.transparentColor", &json!({"ids": [logo], "at": [450, 500]})).unwrap();
}

/// A picture of `n` one-pixel columns whose red channel is 20 * column, inserted at `rect`.
fn ramp_picture(s: &mut Session, n: u32, rect: [u32; 4]) -> serde_json::Value {
    let img = image::RgbaImage::from_fn(n, 1, |x, _| image::Rgba([(20 * x) as u8, 0, 0, 255]));
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("insert.picture", &json!({"data": cmd::base64_encode(&png), "name": "r.png", "rect": rect})).unwrap()["id"].clone()
}

fn clear_color_of(s: &Session, id: &serde_json::Value) -> Option<deckcraft_color::Rgba> {
    fn find(shapes: &[deckcraft_model::Shape], id: &serde_json::Value) -> Option<deckcraft_model::Shape> {
        shapes.iter().find_map(|sh| {
            if json!(sh.id) == *id {
                return Some(sh.clone());
            }
            match &sh.kind {
                deckcraft_model::ShapeKind::Group { children, .. } => find(children, id),
                _ => None,
            }
        })
    }
    match find(s.doc().unwrap().shapes(), id).unwrap().kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.adjust.clear_color,
        _ => panic!("not a picture"),
    }
}

#[test]
fn transparent_color_at_a_point_follows_the_pictures_3d_camera() {
    let mut s = session();
    let id = ramp_picture(&mut s, 10, [100, 100, 200, 100]);
    // Turned 60 degrees about the vertical axis the picture is drawn about half as wide, centred
    // where it was: 149..251 instead of 100..300.
    s.execute("shape.effects", &json!({"ids": [id], "threeD": {"camera": "orthographicFront", "rotX": 60}})).unwrap();
    // 175 is a quarter of the way across the drawn picture: column 2, not column 3 (the 75/200
    // of the unturned box).
    s.execute("picture.transparentColor", &json!({"ids": [id], "at": [175, 150]})).unwrap();
    assert_eq!(clear_color_of(&s, &id), Some(deckcraft_color::Rgba::rgb(40, 0, 0)));
    // Inside the unturned box but outside the drawn picture: nothing is under the pointer.
    assert!(s.execute("picture.transparentColor", &json!({"ids": [id], "at": [120, 150]})).is_err());
}

#[test]
fn transparent_color_at_a_point_finds_a_grouped_picture_without_its_own_box() {
    let mut s = session();
    let pic = ramp_picture(&mut s, 10, [100, 100, 200, 100]);
    let other = s.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 300, 50, 50]})).unwrap()["id"].clone();
    s.execute("edit.select", &json!({"ids": [pic, other]})).unwrap();
    s.execute("arrange.group", &json!({})).unwrap();
    // A grouped picture that keeps no box of its own is drawn where the default box puts it.
    let sz = s.doc().unwrap().doc.slide_size;
    s.edit(|doc, sel| {
        fn clear(shapes: &mut [deckcraft_model::Shape], id: &serde_json::Value) {
            for sh in shapes {
                if json!(sh.id) == *id {
                    sh.xfrm = None;
                }
                if let deckcraft_model::ShapeKind::Group { children, .. } = &mut sh.kind {
                    clear(children, id);
                }
            }
        }
        clear(crate::shapes_mut(doc, sel).unwrap(), &pic);
        Ok(())
    })
    .unwrap();
    // Left tenth of the default box (10%, 10%, 80% x 20% of the slide): column 0.
    let at = [sz.width * 0.1 + 1.0, sz.height * 0.2];
    s.execute("picture.transparentColor", &json!({"ids": [pic], "at": at})).unwrap();
    assert_eq!(clear_color_of(&s, &pic), Some(deckcraft_color::Rgba::rgb(0, 0, 0)));
    let at = [sz.width * 0.9 - 1.0, sz.height * 0.2];
    s.execute("picture.transparentColor", &json!({"ids": [pic], "at": at})).unwrap();
    assert_eq!(clear_color_of(&s, &pic), Some(deckcraft_color::Rgba::rgb(180, 0, 0)));
}

#[test]
fn transparent_color_at_a_point_takes_the_topmost_selected_picture() {
    let mut s = session();
    // `under` is inserted first (drawn below), `over` after it (drawn on top); they overlap in x 150..300.
    let under = ramp_picture(&mut s, 10, [100, 100, 200, 100]);
    let over = ramp_picture(&mut s, 10, [150, 100, 200, 100]);
    // Selected bottom first: selection order is the opposite of the stacking order.
    s.execute("edit.select", &json!({"ids": [under, over]})).unwrap();
    // x = 250 is column 7 of `under` (140) and column 5 of `over` (100): the click is on `over`.
    s.execute("picture.transparentColor", &json!({"at": [250, 150]})).unwrap();
    assert_eq!(clear_color_of(&s, &over), Some(deckcraft_color::Rgba::rgb(100, 0, 0)));
    assert_eq!(clear_color_of(&s, &under), None);
    // Where `over` is not, the picture below is still found.
    s.execute("picture.transparentColor", &json!({"at": [120, 150]})).unwrap();
    assert_eq!(clear_color_of(&s, &under), Some(deckcraft_color::Rgba::rgb(20, 0, 0)));
}

#[test]
fn select_all_slides_scope() {
    let mut s = session();
    // One slide: selects it, no panic.
    let r = s.execute("edit.selectAll", &json!({"scope": "slides"})).unwrap();
    assert_eq!(r["selected"].as_array().map(Vec::len), Some(1));
    for _ in 0..3 {
        s.execute("slide.new", &json!({})).unwrap();
    }
    s.execute("slide.hide", &json!({"index": 1})).unwrap();
    s.execute("slide.go", &json!({"index": 1})).unwrap();
    let before = s.doc().unwrap().selection.slide;
    s.execute("edit.selectAll", &json!({"scope": "slides"})).unwrap();
    let st = s.doc().unwrap();
    let all: Vec<_> = st.doc.slides.iter().map(|x| x.id).collect();
    assert_eq!(st.selection.slides, all);
    assert_eq!(st.selection.slide, before, "the current slide must not jump");
    assert!(st.selection.shapes.is_empty() && st.selection.text.is_none());
    assert_eq!(st.doc.slides.len(), 4);
}

#[test]
fn select_all_slides_leaves_shape_select_all_alone() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    // No scope: still selects shapes on the current slide.
    s.execute("edit.selectAll", &json!({})).unwrap();
    assert!(!s.doc().unwrap().selection.shapes.is_empty());
    assert!(s.doc().unwrap().selection.slides.len() <= 1);
}

#[test]
fn select_all_slides_bad_scope_is_an_error() {
    let mut s = session();
    assert!(s.execute("edit.selectAll", &json!({"scope": "everything"})).is_err());
    assert!(s.execute("edit.selectAll", &json!({"scope": 3})).is_err());
}

#[test]
fn table_borders_margins_and_cell_alignment() {
    let mut s = session();
    let id = s.execute("insert.table", &json!({"rows": 3, "cols": 3, "rect": [100.0, 100.0, 300.0, 120.0]})).unwrap()["id"].clone();
    let table = |s: &Session| {
        let st = s.doc().unwrap();
        let sh = st.shapes().iter().find(|sh| json!(sh.id) == id).unwrap().clone();
        let deckcraft_model::ShapeKind::Table(t) = sh.kind else { panic!("not a table") };
        t
    };
    // Outside borders round the top-left 2×2 block; neighbours get the facing side too.
    let block = json!([[0, 0], [0, 1], [1, 0], [1, 1]]);
    s.execute("table.borders", &json!({"id": id, "which": "outside", "cells": block, "color": "#FF0000", "width": 2.0, "dash": "dash"})).unwrap();
    let t = table(&s);
    let w = |r: usize, c: usize, side: usize| t.rows[r].cells[c].borders[side].as_ref().and_then(|l| l.width);
    assert_eq!(w(0, 0, 0), Some(2.0));
    assert_eq!(w(0, 0, 2), Some(2.0));
    assert_eq!(w(0, 0, 1), None, "inside edge untouched");
    assert_eq!(w(1, 1, 1), Some(2.0));
    assert_eq!(w(1, 2, 0), Some(2.0), "neighbour's facing side");
    assert_eq!(w(2, 1, 2), Some(2.0), "neighbour below");
    assert!(matches!(&t.rows[0].cells[0].borders[0].as_ref().unwrap().dash, Some(deckcraft_model::style::Dash::Preset { name }) if name == "dash"));
    // Inside horizontal only for the block.
    s.execute("table.borders", &json!({"id": id, "which": "insideH", "cells": block})).unwrap();
    let t = table(&s);
    assert!(t.rows[0].cells[0].borders[3].is_some() && t.rows[1].cells[0].borders[2].is_some());
    assert!(t.rows[0].cells[0].borders[1].is_none());
    // Diagonal and none.
    s.execute("table.borders", &json!({"id": id, "which": "diagDown", "cells": [[2, 2]]})).unwrap();
    assert!(table(&s).rows[2].cells[2].diag_down.is_some());
    s.execute("table.borders", &json!({"id": id, "which": "none"})).unwrap();
    let t = table(&s);
    assert!(
        t.rows
            .iter()
            .flat_map(|r| &r.cells)
            .all(|c| c.diag_down.is_none() && c.borders.iter().all(|b| b.as_ref().is_some_and(|l| l.fill == Some(deckcraft_model::Fill::None))))
    );
    assert!(s.execute("table.borders", &json!({"id": id, "which": "sideways"})).is_err());
    // Margins and vertical alignment.
    s.execute("table.cellMargins", &json!({"id": id, "preset": "wide", "cells": [[0, 0]]})).unwrap();
    s.execute("table.cellMargins", &json!({"id": id, "preset": "none", "left": 5.0, "cells": [[0, 1]]})).unwrap();
    s.execute("table.cellAlign", &json!({"id": id, "anchor": "middle"})).unwrap();
    let t = table(&s);
    assert_eq!(t.rows[0].cells[0].margins, Some([14.4; 4]));
    assert_eq!(t.rows[0].cells[1].margins, Some([5.0, 0.0, 0.0, 0.0]));
    assert!(t.rows.iter().flat_map(|r| &r.cells).all(|c| c.anchor == Some(deckcraft_model::text::Anchor::Middle)));
    // Survives PPTX.
    let p = s.doc().unwrap().doc.as_ref().clone();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).unwrap()).unwrap();
    let bt = back
        .slides
        .iter()
        .flat_map(|sl| &sl.shapes)
        .find_map(|sh| if let deckcraft_model::ShapeKind::Table(t) = &sh.kind { Some(t.clone()) } else { None })
        .unwrap();
    assert_eq!(bt.rows[0].cells[0].margins, Some([14.4; 4]));
    assert_eq!(bt.rows[1].cells[1].anchor, Some(deckcraft_model::text::Anchor::Middle));
    // One undo step each.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(table(&s).rows[0].cells[0].anchor.is_none());
}

#[test]
fn smartart_text_pane_edits_regenerate_the_diagram() {
    let mut s = session();
    let r = s.execute("insert.smartArt", &json!({"kind": "blockList", "items": ["Plan", "\tScope", "Build"]})).unwrap();
    let gid = r["id"].as_u64().unwrap();
    let kids = |s: &Session| match s.doc().unwrap().shape(deckcraft_model::ShapeId(gid as u32)).map(|x| &x.kind) {
        Some(deckcraft_model::ShapeKind::Group { children, .. }) => children.clone(),
        _ => panic!("not a group"),
    };
    assert_eq!(kids(&s).len(), 2, "Scope is a bullet inside Plan");
    let box_before = s.doc().unwrap().shape(deckcraft_model::ShapeId(gid as u32)).unwrap().xfrm;

    // Type into the second shape directly, then add a node: the typed text is kept.
    let build = kids(&s)[1].id.0;
    s.execute("text.edit", &json!({"id": build, "end": true})).unwrap();
    s.execute("text.insert", &json!({"text": " it"})).unwrap();
    let r = s.execute("smartArt.addNode", &json!({"id": gid, "index": 2, "position": "after", "text": "Ship"})).unwrap();
    assert_eq!(r["index"], 3);
    let n = s.execute("smartArt.nodes", &json!({"id": gid})).unwrap();
    let texts: Vec<&str> = n["nodes"].as_array().unwrap().iter().map(|x| x["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Plan", "Scope", "Build it", "Ship"]);
    assert_eq!(kids(&s).len(), 3);

    // Demote Ship under Build, promote Scope, remove Plan.
    s.execute("smartArt.demote", &json!({"id": gid, "index": 3})).unwrap();
    assert_eq!(kids(&s).len(), 2);
    s.execute("smartArt.promote", &json!({"id": gid, "index": 1})).unwrap();
    assert_eq!(kids(&s).len(), 3);
    assert!(s.execute("smartArt.promote", &json!({"id": gid, "index": 0})).is_err());
    s.execute("smartArt.removeNode", &json!({"id": gid, "index": 0})).unwrap();
    let n = s.execute("smartArt.nodes", &json!({"id": gid})).unwrap();
    let lv: Vec<u64> = n["nodes"].as_array().unwrap().iter().map(|x| x["level"].as_u64().unwrap()).collect();
    assert_eq!(lv, [0, 0, 1]);

    // A child shape also finds its diagram; layouts switch; the box stays put; undo works.
    let child = kids(&s)[0].id.0;
    s.execute("smartArt.layout", &json!({"id": child, "kind": "hierarchy"})).unwrap();
    assert_eq!(kids(&s).len(), 3 + 1, "three boxes and one link");
    assert_eq!(s.doc().unwrap().shape(deckcraft_model::ShapeId(gid as u32)).unwrap().xfrm, box_before);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s).len(), 2);

    // The outline survives a .deckcraft save.
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let bytes = deckcraft_format::save(&doc).unwrap();
    let back = deckcraft_format::load(&bytes).unwrap();
    assert!(back.slides[0].shapes.iter().any(|x| x.diagram.as_ref().is_some_and(|d| d.nodes.len() == 3)));
}

#[test]
fn smartart_round_trips_through_pptx_as_a_diagram() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "hierarchy", "items": ["CEO", "\tCTO", "\t\tDev", "\tCFO"]})).unwrap();
    s.execute("smartArt.style", &json!({"style": "intense"})).unwrap();
    s.execute("smartArt.colors", &json!({"colors": "accent3"})).unwrap();
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let bytes = deckcraft_pptx::export(&doc).unwrap();
    let names: Vec<String> = {
        let z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        z.file_names().map(String::from).collect()
    };
    for part in ["data1", "layout1", "quickStyle1", "colors1", "drawing1"] {
        assert!(names.iter().any(|n| n == &format!("ppt/diagrams/{part}.xml")), "{part} in {names:?}");
    }
    let back = deckcraft_pptx::import(&bytes).unwrap();
    assert!(back.validate().is_empty());
    let g = back.slides[1].shapes.iter().find(|x| x.diagram.is_some()).expect("a Diagram group");
    let d = g.diagram.as_ref().unwrap();
    assert_eq!(d.kind, "hierarchy");
    assert_eq!((d.style.as_str(), d.colors.as_str()), ("intense", "accent3"), "Diagram style and colours come back");
    assert!(d.imported);
    let outline: Vec<(&str, u8)> = d.nodes.iter().map(|n| (n.text.as_str(), n.level)).collect();
    assert_eq!(outline, [("CEO", 0), ("CTO", 1), ("Dev", 2), ("CFO", 1)]);
    assert!(g.children().len() >= 4, "the cached drawing is read back as shapes");

    // The Text Pane works on the imported diagram, and a second round trip keeps the edit.
    let gid = g.id.0;
    let path = std::env::temp_dir().join(format!("deckcraft-smartart-{}.pptx", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let mut s2 = Session::new();
    s2.execute("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_file(&path);
    s2.execute("slide.go", &json!({"index": 1})).unwrap();
    s2.execute("smartArt.addNode", &json!({"id": gid, "index": 3, "position": "after", "text": "COO"})).unwrap();
    let again = deckcraft_pptx::import(&deckcraft_pptx::export(s2.doc().unwrap().doc.as_ref()).unwrap()).unwrap();
    let d = again.slides[1].shapes.iter().find_map(|x| x.diagram.clone()).unwrap();
    assert_eq!(d.nodes.last().map(|n| (n.text.as_str(), n.level)), Some(("COO", 1)));
}

#[test]
fn smartart_pictures_3d_styles_and_colour_variants() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "pictureCaption", "items": ["Lakes", "\tBlue", "Hills"]})).unwrap();
    let pics = |s: &Session| -> Vec<deckcraft_model::Shape> {
        let st = s.doc().unwrap();
        let g = st.doc.slides[1].shapes.iter().find(|x| x.diagram.is_some()).unwrap().clone();
        g.children().iter().filter(|c| c.name == "Diagram picture").cloned().collect()
    };
    assert_eq!(pics(&s).len(), 2, "one picture placeholder per top-level node");
    assert!(pics(&s).iter().all(|p| !matches!(p.fill, Some(deckcraft_model::Fill::Picture(_)))));
    // A 1×1 PNG put in through a sub-point lands in its top-level node.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    s.execute("smartArt.picture", &json!({"index": 1, "name": "p.png", "data": png})).unwrap();
    let p = pics(&s);
    assert!(matches!(p[0].fill, Some(deckcraft_model::Fill::Picture(_))));
    assert!(!matches!(p[1].fill, Some(deckcraft_model::Fill::Picture(_))));
    // Text edits keep the picture; reset removes it.
    s.execute("smartArt.addNode", &json!({"text": "Woods"})).unwrap();
    assert!(matches!(pics(&s)[0].fill, Some(deckcraft_model::Fill::Picture(_))));
    assert_eq!(pics(&s).len(), 3);
    // The picture is written to the .pptx drawing.
    let bytes = deckcraft_pptx::export(s.doc().unwrap().doc.as_ref()).unwrap();
    let back = deckcraft_pptx::import(&bytes).unwrap();
    assert!(back.validate().is_empty());
    let bd = back.slides[1].shapes.iter().find_map(|x| x.diagram.as_ref()).unwrap();
    assert_eq!(bd.kind, "pictureCaption");
    // The node's picture comes back from the data model's blip, as its media.
    let m = bd.nodes[0].picture.expect("node picture read back");
    assert!(back.media(m).is_some_and(|x| !x.data.is_empty()));
    assert!(bd.nodes.iter().skip(1).all(|n| n.picture.is_none()));
    s.execute("smartArt.picture", &json!({"index": 0, "reset": true})).unwrap();
    assert!(pics(&s).iter().all(|p| !matches!(p.fill, Some(deckcraft_model::Fill::Picture(_)))));

    // 3-D styles carry a lit bevel; colour variants round trip through .pptx.
    s.execute("smartArt.style", &json!({"style": "cartoon"})).unwrap();
    let st = s.doc().unwrap();
    let g = st.doc.slides[1].shapes.iter().find(|x| x.diagram.is_some()).unwrap().clone();
    let raw = g.children().iter().find_map(|c| c.effects.as_ref().and_then(|e| e.raw3d.clone())).expect("3-D XML");
    assert!(raw.contains("scene3d") && raw.contains("softRound"));
    for (style, colors) in [("polished", "range34"), ("powder", "accent5Grad"), ("brick", "accent2")] {
        s.execute("smartArt.style", &json!({"style": style})).unwrap();
        s.execute("smartArt.colors", &json!({"colors": colors})).unwrap();
        let back = deckcraft_pptx::import(&deckcraft_pptx::export(s.doc().unwrap().doc.as_ref()).unwrap()).unwrap();
        let d = back.slides[1].shapes.iter().find_map(|x| x.diagram.clone()).unwrap();
        assert_eq!((d.style.as_str(), d.colors.as_str()), (style, colors));
    }
}

#[test]
fn smartart_converts_to_and_from_text_and_shapes() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.textBox", &json!({"text": "Goals\nRevenue\nGrowth"})).unwrap();
    let before = s.doc().unwrap().doc.slides[1].shapes.len();
    let gid = s.execute("smartArt.fromText", &json!({"kind": "blockList"})).unwrap()["id"].as_u64().unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.slides[1].shapes.len(), before, "the text box is replaced, not added to");
    let d = st.doc.slides[1].shapes.iter().find_map(|x| x.diagram.clone()).unwrap();
    assert_eq!(d.nodes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["Goals", "Revenue", "Growth"]);

    // Name and Title: titles show in their own box and survive a .pptx round trip.
    s.execute("smartArt.layout", &json!({"id": gid, "kind": "nameTitleOrgChart"})).unwrap();
    s.execute("smartArt.setNodes", &json!({"id": gid, "index": 0, "title": "Lead"})).unwrap();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(s.doc().unwrap().doc.as_ref()).unwrap()).unwrap();
    let bd = back.slides[1].shapes.iter().find_map(|x| x.diagram.clone()).unwrap();
    assert_eq!((bd.kind.as_str(), bd.nodes[0].title.as_str()), ("nameTitleOrgChart", "Lead"));

    let tid = s.execute("smartArt.toText", &json!({"id": gid})).unwrap()["id"].as_u64().unwrap();
    let st = s.doc().unwrap();
    let tb = st.doc.slides[1].shapes.iter().find(|x| x.id.0 as u64 == tid).unwrap();
    assert!(tb.diagram.is_none());
    assert_eq!(tb.text.as_ref().unwrap().paragraphs.len(), 3);
    // The text keeps the size it had in the graphic.
    assert!(tb.text.as_ref().unwrap().paragraphs.iter().all(|p| p.runs.iter().all(|r| r.props.size.is_some_and(|z| z > 10.0))));

    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("smartArt.toShapes", &json!({"id": gid})).unwrap();
    let st = s.doc().unwrap();
    let g = st.doc.slides[1].shapes.iter().find(|x| x.id.0 as u64 == gid).unwrap();
    assert!(g.diagram.is_none() && !g.children().is_empty(), "a plain group of the same shapes");
}

/// Action Settings: click and hover actions on the selected shape, removed again with `none`.
#[test]
fn action_settings_set_click_and_hover() {
    use deckcraft_model::text::Action;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 50, 50]})).unwrap();
    let shape = |s: &Session| s.doc().unwrap().selected_shapes()[0].clone();
    s.execute("shape.action", &json!({"action": "slide", "slide": 0, "highlight": false})).unwrap();
    let first = s.doc().unwrap().doc.slides[0].id;
    let sh = shape(&s);
    assert!(matches!(sh.click.as_ref().map(|h| (&h.action, h.highlight_click)), Some((Action::Slide { slide }, false)) if *slide == first));
    s.execute("shape.action", &json!({"on": "hover", "action": "url", "url": "https://example.com"})).unwrap();
    assert!(matches!(shape(&s).hover.map(|h| h.action), Some(Action::Url { url }) if url == "https://example.com"));
    assert!(shape(&s).click.is_some(), "hover leaves the click action");
    s.execute("shape.action", &json!({"action": "none"})).unwrap();
    assert!(shape(&s).click.is_none());
    // Bad input is refused.
    assert!(s.execute("shape.action", &json!({"action": "slide", "slide": 99})).is_err());
    assert!(s.execute("shape.action", &json!({"action": "url"})).is_err());
    assert!(s.execute("shape.action", &json!({"action": "customShow", "show": "nope"})).is_err());
    assert!(s.execute("shape.action", &json!({"on": "drag", "action": "next"})).is_err());
}

#[test]
fn artistic_effects_apply_change_remove_and_round_trip() {
    use deckcraft_model::ShapeKind;
    let mut img = image::RgbaImage::new(40, 30);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = if x < 20 { image::Rgba([200, 30, 30, 255]) } else { image::Rgba([20, 20, 220, if y < 5 { 0 } else { 255 }]) };
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.picture", &json!({"name": "a.png", "data": cmd::base64_encode(&png)})).unwrap();
    let fill = |s: &Session| match &s.doc().unwrap().selected_shapes()[0].kind {
        ShapeKind::Picture { fill } => fill.clone(),
        k => panic!("{k:?}"),
    };
    let original = fill(&s).media;
    assert!(s.execute("picture.artisticEffect", &json!({"effect": "artisticBogus"})).is_err());
    // Every effect draws something of the same size and keeps transparency.
    for (e, _) in cmd::artistic::EFFECTS {
        s.execute("picture.artisticEffect", &json!({"effect": e})).unwrap();
        let f = fill(&s);
        assert_eq!(f.artistic.as_ref().map(|a| (a.effect.as_str(), a.original)), Some((*e, original)));
        assert_ne!(f.media, original);
        let data = s.doc().unwrap().doc.media(f.media).unwrap().data.clone();
        let out = image::load_from_memory(&data).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (40, 30));
        assert_eq!(out.get_pixel(30, 1)[3], 0, "{e}");
    }
    // A pencil sketch is grey.
    s.execute("picture.artisticEffect", &json!({"effect": "artisticPencilGrayscale"})).unwrap();
    let data = s.doc().unwrap().doc.media(fill(&s).media).unwrap().data.clone();
    let out = image::load_from_memory(&data).unwrap().to_rgba8();
    assert!(out.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
    // Saved and reopened, the effect and the original are both there.
    let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap();
    let mut t = Session::new();
    t.execute("file.openBytes", &json!({"name": "a.pptx", "data": cmd::base64_encode(&bytes)})).unwrap();
    let back = t.doc().unwrap().doc.slides.iter().flat_map(|sl| sl.shapes.iter()).find_map(|sh| match &sh.kind {
        ShapeKind::Picture { fill } => Some(fill.clone()),
        _ => None,
    });
    let back = back.unwrap();
    let art = back.artistic.clone().unwrap();
    assert_eq!(art.effect, "artisticPencilGrayscale");
    assert_eq!(*t.doc().unwrap().doc.media(art.original).unwrap().data, png);
    // None (and Reset Picture) puts the original back.
    s.execute("picture.artisticEffect", &json!({"effect": "none"})).unwrap();
    assert_eq!((fill(&s).media, fill(&s).artistic), (original, None));
    s.execute("picture.artisticEffect", &json!({"effect": "artisticBlur"})).unwrap();
    s.execute("picture.reset", &json!({})).unwrap();
    assert_eq!((fill(&s).media, fill(&s).artistic), (original, None));
}

#[test]
fn handout_master_view_edits_and_round_trips() {
    use deckcraft_model::PhType;
    let mut s = Session::with_new();
    assert!(s.doc().unwrap().doc.handout_master.is_none());
    assert!(s.execute("handout.placeholders", &json!({"footer": false})).is_err(), "only in the view");
    let r = s.execute("view.handoutMaster", &json!({})).unwrap();
    assert_eq!(r["created"], true);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.target, Target::Handout);
    assert_eq!(crate::page_size(st), st.doc.notes_size);
    let kinds: Vec<_> = st.shapes().iter().filter_map(|x| x.ph_type()).collect();
    assert_eq!(kinds, [PhType::Header, PhType::Date, PhType::Footer, PhType::SlideNum]);
    // Hide the footer, then show it again; undo restores the hidden state.
    let r = s.execute("handout.placeholders", &json!({"footer": false})).unwrap();
    assert_eq!(r["footer"], false);
    assert_eq!(s.doc().unwrap().shapes().len(), 3);
    s.execute("handout.placeholders", &json!({"footer": true})).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), 4);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), 3);
    // Shapes drawn in the view land on the handout master, not the slide.
    let slide_shapes = s.doc().unwrap().doc.slides[0].shapes.len();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 300, 100, 40]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.handout_master.as_ref().unwrap().shapes.len(), 4);
    assert_eq!(s.doc().unwrap().doc.slides[0].shapes.len(), slide_shapes);
    assert!(crate::master_page(&s.doc().unwrap().doc, Target::Handout).is_some_and(|p| p.masters.len() == 1 && p.slide_size == p.notes_size));
    s.execute("view.closeMaster", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.target, Target::Slides);
    // Reopening doesn't make a second master, and it survives PPTX.
    assert_eq!(s.execute("view.handoutMaster", &json!({})).unwrap()["created"], false);
    let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
    let back = deckcraft_pptx::import(&bytes).unwrap();
    let hm = back.handout_master.expect("handout master kept");
    assert_eq!(hm.shapes.len(), 4);
    assert!(hm.shapes.iter().any(|x| x.ph_type() == Some(PhType::SlideNum)));
}

#[test]
fn notes_master_view_edits_and_saves() {
    use deckcraft_model::PhType;
    let mut s = Session::with_new();
    assert!(s.execute("notes.placeholders", &json!({"header": false})).is_err(), "only in the view");
    assert_eq!(s.execute("view.notesMaster", &json!({})).unwrap()["created"], true);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.target, Target::NotesMaster);
    assert_eq!(crate::page_size(st), st.doc.notes_size);
    let kinds: Vec<_> = st.shapes().iter().filter_map(|x| x.ph_type()).collect();
    assert_eq!(kinds, [PhType::Header, PhType::Date, PhType::SlideImage, PhType::Body, PhType::Footer, PhType::SlideNum]);
    let r = s.execute("notes.placeholders", &json!({"header": false, "date": false})).unwrap();
    assert_eq!((r["header"].as_bool(), r["body"].as_bool()), (Some(false), Some(true)));
    assert_eq!(s.doc().unwrap().shapes().len(), 4);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), 6);
    s.execute("notes.placeholders", &json!({"header": false})).unwrap();
    // A shape added in the view is on the notes master and is saved, even with no notes in the deck.
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [20, 20, 60, 60]})).unwrap();
    assert!(s.doc().unwrap().doc.slides.iter().all(|sl| sl.notes.is_empty()));
    assert!(crate::master_page(&s.doc().unwrap().doc, Target::NotesMaster).is_some());
    let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
    let back = deckcraft_pptx::import(&bytes).unwrap();
    let nm = back.notes_master.expect("notes master written");
    assert_eq!(nm.shapes.len(), 6, "{:?}", nm.shapes.iter().map(|x| &x.name).collect::<Vec<_>>());
    assert!(!nm.shapes.iter().any(|x| x.ph_type() == Some(PhType::Header)));
    s.execute("view.closeMaster", &json!({})).unwrap();
    assert_eq!(s.execute("view.notesMaster", &json!({})).unwrap()["created"], false);
}

/// Default picture export is 2 px per point. The file says 144 dpi, so Preview shows the slide's size.
#[test]
fn a_png_export_records_the_slide_resolution() {
    let mut s = session();
    let dir = std::env::temp_dir().join(format!("deckcraft-dpi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("slide.png");
    s.execute("file.export", &json!({"path": png.to_str().unwrap(), "format": "png"})).unwrap();
    let bytes = std::fs::read(&png).unwrap();
    assert_eq!(deckcraft_render::image_dpi(&bytes), Some((144.0, 144.0)));
    assert_eq!(png_size(&bytes), Some((1920, 1080)), "960×540 pt at 2 px per point");
    let one = dir.join("one.png");
    s.execute("file.export", &json!({"path": one.to_str().unwrap(), "format": "png", "scale": 1})).unwrap();
    let one_bytes = std::fs::read(&one).unwrap();
    assert_eq!(deckcraft_render::image_dpi(&one_bytes), Some((72.0, 72.0)));
    assert_eq!(png_size(&one_bytes), Some((960, 540)));
    let jpg = dir.join("slide.jpg");
    s.execute("file.export", &json!({"path": jpg.to_str().unwrap(), "format": "jpeg"})).unwrap();
    assert_eq!(deckcraft_render::image_dpi(&std::fs::read(&jpg).unwrap()), Some((144.0, 144.0)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_picture_export_adds_the_formats_extension_when_the_path_has_none() {
    let mut s = session();
    let dir = std::env::temp_dir().join(format!("deckcraft-no-ext-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, format, ext) in [("slide", "png", "png"), ("picture", "jpeg", "jpeg"), ("clip", "jpg", "jpg"), ("dot.", "png", "png")] {
        let answer = s.execute("file.export", &json!({"path": dir.join(name).to_str().unwrap(), "format": format, "scale": 0.1})).unwrap();
        let written = answer["files"][0].as_str().unwrap();
        let name = std::path::Path::new(written).file_name().unwrap().to_string_lossy().into_owned();
        assert!(written.ends_with(&format!(".{ext}")), "{format}: {written}");
        assert!(!name.contains(".."), "{format}: {name} keeps one dot before the extension");
        assert!(std::path::Path::new(written).is_file(), "{format}: {written} was not written");
    }
    // A path that names its extension keeps it.
    let named = dir.join("slide.png");
    let answer = s.execute("file.export", &json!({"path": named.to_str().unwrap(), "format": "png", "scale": 0.1})).unwrap();
    assert_eq!(answer["files"][0], json!(named.to_str().unwrap()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #784: `transparentBackground` leaves the slide background out of a PNG export, so only the
/// slide's content is opaque; formats without transparency refuse it and write nothing.
#[test]
fn a_png_export_can_leave_the_background_transparent() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    s.execute("design.background", &json!({"color": "#0000C8"})).unwrap();
    let dir = std::env::temp_dir().join(format!("deckcraft-transparent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let read = |path: &std::path::Path| image::load_from_memory(&std::fs::read(path).unwrap()).unwrap().to_rgba8();
    let opaque = dir.join("opaque.png");
    s.execute("file.export", &json!({"path": opaque.to_str().unwrap(), "scale": 1})).unwrap();
    assert_eq!(read(&opaque).get_pixel(5, 5).0, [0, 0, 200, 255], "the background draws by default");
    let clear = dir.join("clear.png");
    s.execute("file.export", &json!({"path": clear.to_str().unwrap(), "scale": 1, "transparentBackground": true})).unwrap();
    let img = read(&clear);
    assert_eq!(img.get_pixel(5, 5).0[3], 0, "no background: {:?}", img.get_pixel(5, 5));
    assert_eq!(img.get_pixel(200, 150).0[3], 255, "the shape stays opaque: {:?}", img.get_pixel(200, 150));
    for (name, format) in [("slide.jpg", "jpeg"), ("deck.pdf", "pdf"), ("deck.gif", "gif"), ("deck.pptx", "pptx")] {
        let path = dir.join(name);
        let e = s.execute("file.export", &json!({"path": path.to_str().unwrap(), "format": format, "transparentBackground": true})).unwrap_err();
        assert!(e.to_string().contains("for PNG export"), "{format}: {e}");
        assert!(!path.exists(), "{format}: nothing is written");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let w: [u8; 4] = bytes.get(16..20)?.try_into().ok()?;
    let h: [u8; 4] = bytes.get(20..24)?.try_into().ok()?;
    Some((u32::from_be_bytes(w), u32::from_be_bytes(h)))
}

/// A blank slide holding one text box being edited, with smart guides and grid snapping off so
/// drags move by exactly the pointer delta. Returns the session, the box id and its box.
fn editing_text_box(rot: f64) -> (Session, u64, deckcraft_geom::Xfrm) {
    let mut s = session();
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.textBox", &json!({"rect": [200.0, 150.0, 240.0, 60.0], "text": "Hello world"})).unwrap()["id"].as_u64().unwrap();
    if rot != 0.0 {
        s.execute("shape.rotate", &json!({"ids": [id], "deg": rot})).unwrap();
    }
    s.execute("text.edit", &json!({"id": id, "at": [0, 0]})).unwrap();
    let x = text_box_xfrm(&s, id);
    (s, id, x)
}

/// Slide point for a point in the box's own (rotated) frame.
fn on_box(x: &deckcraft_geom::Xfrm, lx: f64, ly: f64) -> (f64, f64) {
    let p = x.affine() * deckcraft_geom::Point::new(lx, ly);
    (p.x, p.y)
}

fn drag_gesture(s: &mut Session, from: (f64, f64), to: (f64, f64)) -> serde_json::Value {
    let ev = |kind, (x, y): (f64, f64)| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
    let down = s.pointer(ev(PointerKind::Down, from)).unwrap();
    let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
    s.pointer(ev(PointerKind::Drag, mid)).unwrap();
    s.pointer(ev(PointerKind::Drag, to)).unwrap();
    s.pointer(ev(PointerKind::Up, to)).unwrap();
    down
}

#[test]
fn dragging_the_frame_of_edited_text_moves_the_box() {
    let (mut s, id, x) = editing_text_box(0.0);
    assert!(x.h > 12.0, "{x:?}");
    let sid = deckcraft_model::ShapeId(id as u32);
    // Hovering the band on either side of the edge says "move"; the inside says "text".
    for ly in [-2.0, 2.0, x.h + 2.0] {
        let (px, py) = on_box(&x, x.w / 4.0, ly);
        s.pointer(PointerEvent { kind: PointerKind::Move, x: px, y: py, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
        assert_eq!(s.tool.hover, Some(tools::Hit::Frame { id: sid }), "ly {ly}");
    }
    let (px, py) = on_box(&x, x.w / 4.0, x.h / 2.0);
    s.pointer(PointerEvent { kind: PointerKind::Move, x: px, y: py, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
    assert_eq!(s.tool.hover, Some(tools::Hit::Shape { id: sid, text: true }));

    // Press on the top edge, just outside, and drag: the box moves, text editing ends.
    let undo_before = s.doc().unwrap().history.undo.len();
    let from = on_box(&x, x.w / 4.0, -1.0);
    let down = drag_gesture(&mut s, from, (from.0 + 30.0, from.1 + 20.0));
    assert_eq!(down["hit"], json!({"kind": "frame", "id": id}));
    let moved = text_box_xfrm(&s, id);
    assert!((moved.x - (x.x + 30.0)).abs() < 1e-9 && (moved.y - (x.y + 20.0)).abs() < 1e-9, "{moved:?}");
    assert_eq!((moved.w, moved.h), (x.w, x.h));
    let st = s.doc().unwrap();
    assert!(st.selection.text.is_none());
    assert_eq!(st.selection.shapes, vec![sid]);
    // One undo step, which puts the box back.
    assert_eq!(st.history.undo.len(), undo_before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text_box_xfrm(&s, id), x);

    // The inner side of the band works too; a click there without a drag selects the box whole
    // and changes nothing.
    s.execute("text.edit", &json!({"id": id, "at": [0, 0]})).unwrap();
    let undo_before = s.doc().unwrap().history.undo.len();
    let (px, py) = on_box(&x, x.w * 0.75, x.h - 1.0);
    let ev = |kind| PointerEvent { kind, x: px, y: py, mods: Mods::default(), tol: 3.0, pressure: None };
    s.pointer(ev(PointerKind::Down)).unwrap();
    s.pointer(ev(PointerKind::Up)).unwrap();
    let st = s.doc().unwrap();
    assert!(st.selection.text.is_none());
    assert_eq!(st.selection.shapes, vec![sid]);
    assert_eq!(st.history.undo.len(), undo_before);
    assert_eq!(text_box_xfrm(&s, id), x);
}

/// Press and release at `at` without moving.
fn click_at(s: &mut Session, at: (f64, f64)) {
    let ev = |kind| PointerEvent { kind, x: at.0, y: at.1, mods: Mods::default(), tol: 3.0, pressure: None };
    s.pointer(ev(PointerKind::Down)).unwrap();
    s.pointer(ev(PointerKind::Up)).unwrap();
}

#[test]
fn clicking_the_frame_of_a_text_box_selects_it_whole() {
    let (mut s, id, x) = editing_text_box(0.0);
    let sid = deckcraft_model::ShapeId(id as u32);
    let undo_before = s.doc().unwrap().history.undo.len();
    // Leave editing and select nothing: a click on empty slide.
    click_at(&mut s, (20.0, 20.0));
    assert!(s.doc().unwrap().selection.shapes.is_empty());

    // Edges and corner bands, inside and just outside the box, select it but don't start typing.
    for (lx, ly) in [(x.w / 4.0, 1.0), (x.w / 4.0, -2.0), (x.w * 0.75, x.h - 1.0), (1.0, x.h / 2.0), (x.w + 2.0, x.h / 2.0)] {
        click_at(&mut s, (20.0, 20.0));
        click_at(&mut s, on_box(&x, lx, ly));
        let st = s.doc().unwrap();
        assert_eq!(st.selection.shapes, vec![sid], "({lx}, {ly})");
        assert!(st.selection.text.is_none(), "({lx}, {ly}) entered text");
    }

    // Dragging the frame moves the box; the inside of an unselected box still takes the caret.
    click_at(&mut s, (20.0, 20.0));
    let from = on_box(&x, x.w / 4.0, 1.0);
    drag_gesture(&mut s, from, (from.0 + 30.0, from.1 + 20.0));
    let moved = text_box_xfrm(&s, id);
    assert!((moved.x - (x.x + 30.0)).abs() < 1e-9 && (moved.y - (x.y + 20.0)).abs() < 1e-9, "{moved:?}");
    click_at(&mut s, (20.0, 20.0));
    click_at(&mut s, on_box(&moved, moved.w / 4.0, moved.h / 2.0));
    assert!(s.doc().unwrap().selection.text.is_some());

    // The frame also deletes: select by frame, press Delete.
    click_at(&mut s, (20.0, 20.0));
    click_at(&mut s, on_box(&moved, moved.w / 4.0, 1.0));
    s.execute("edit.delete", &json!({})).unwrap();
    assert!(s.doc().unwrap().shape(sid).is_none());
    assert!(s.doc().unwrap().history.undo.len() > undo_before);
}

#[test]
fn clicking_the_frame_of_a_selected_plain_shape_still_takes_the_caret() {
    let mut s = session();
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id =
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [200.0, 150.0, 240.0, 60.0], "text": "Hello"})).unwrap()["id"].as_u64().unwrap();
    let sid = deckcraft_model::ShapeId(id as u32);
    let x = text_box_xfrm(&s, id);
    // The first click selects an ordinary shape, the second puts the caret, as before; the frame
    // rule is for text boxes and placeholders only.
    click_at(&mut s, (20.0, 20.0));
    click_at(&mut s, on_box(&x, x.w / 4.0, x.h / 2.0));
    let st = s.doc().unwrap();
    assert_eq!(st.selection.shapes, vec![sid]);
    assert!(st.selection.text.is_none());
    click_at(&mut s, on_box(&x, x.w / 4.0, 1.0));
    assert!(s.doc().unwrap().selection.text.is_some(), "frame click on a selected plain shape lost the caret");
}

#[test]
fn dragging_inside_edited_text_selects_text() {
    let (mut s, id, x) = editing_text_box(0.0);
    let undo_before = s.doc().unwrap().history.undo.len();
    let down = drag_gesture(&mut s, on_box(&x, 8.0, x.h / 2.0), on_box(&x, x.w - 8.0, x.h / 2.0));
    assert!(down.get("caret").is_some(), "{down}");
    assert_eq!(text_box_xfrm(&s, id), x);
    let st = s.doc().unwrap();
    let t = st.selection.text.as_ref().expect("still editing");
    assert!(t.is_range(), "{t:?}");
    assert_eq!(t.ordered(), ((0, 0), (0, 11)));
    assert_eq!(st.history.undo.len(), undo_before);
}

#[test]
fn frame_of_rotated_edited_text_follows_the_rotation() {
    let (mut s, id, x) = editing_text_box(30.0);
    assert_eq!(x.rot, 30.0);
    let sid = deckcraft_model::ShapeId(id as u32);
    // The rotated bottom edge is the frame; dragging it moves the box and keeps its rotation.
    let from = on_box(&x, x.w / 4.0, x.h + 1.0);
    assert_eq!(s.hit_test(deckcraft_geom::Point::new(from.0, from.1), 3.0), Some(tools::Hit::Frame { id: sid }));
    let down = drag_gesture(&mut s, from, (from.0 + 25.0, from.1 - 10.0));
    assert_eq!(down["hit"]["kind"], "frame");
    let moved = text_box_xfrm(&s, id);
    assert!((moved.x - (x.x + 25.0)).abs() < 1e-9 && (moved.y - (x.y - 10.0)).abs() < 1e-9, "{moved:?}");
    assert_eq!(moved.rot, 30.0);
    // Inside the rotated box, pressing still places the caret.
    s.execute("text.edit", &json!({"id": id, "at": [0, 0]})).unwrap();
    let mx = text_box_xfrm(&s, id);
    let (px, py) = on_box(&mx, mx.w / 2.0, mx.h / 2.0);
    let r = s.pointer(PointerEvent { kind: PointerKind::Down, x: px, y: py, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
    s.pointer(PointerEvent { kind: PointerKind::Up, x: px, y: py, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
    assert!(r.get("caret").is_some(), "{r}");
    assert_eq!(text_box_xfrm(&s, id), mx);
    // Inside the axis-aligned bounds but off the rotated box: neither text nor frame, so a press
    // there leaves editing instead of moving the caret.
    let off = on_box(&mx, mx.w / 2.0, -mx.h);
    let off_pt = deckcraft_geom::Point::new(off.0, off.1);
    assert!(mx.bounds().contains(off_pt));
    assert_ne!(s.hit_test(off_pt, 3.0), Some(tools::Hit::Frame { id: sid }));
    let r = s.pointer(PointerEvent { kind: PointerKind::Down, x: off.0, y: off.1, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
    s.pointer(PointerEvent { kind: PointerKind::Up, x: off.0, y: off.1, mods: Mods::default(), tol: 3.0, pressure: None }).unwrap();
    assert!(r.get("caret").is_none(), "{r}");
    assert!(s.doc().unwrap().selection.text.is_none());
    assert_eq!(text_box_xfrm(&s, id), mx);
}

#[test]
fn resize_handles_beat_the_frame_of_edited_text() {
    let (mut s, id, x) = editing_text_box(0.0);
    // The SE corner lies in the frame band, but its handle wins.
    let from = on_box(&x, x.w, x.h);
    let down = drag_gesture(&mut s, from, (from.0 + 40.0, from.1));
    assert_eq!(down["hit"]["kind"], "resize");
    let sized = text_box_xfrm(&s, id);
    assert!((sized.w - (x.w + 40.0)).abs() < 1e-9, "{sized:?}");
    assert_eq!((sized.x, sized.y), (x.x, x.y));
}

#[test]
fn format_language_marks_the_selected_text() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "Hola mundo"})).unwrap();
    s.execute("text.move", &json!({"to": "wordLeft", "extend": true})).unwrap();
    s.execute("format.language", &json!({"lang": "es-ES"})).unwrap();
    assert_eq!(s.execute("format.state", &json!({})).unwrap()["lang"], "es-ES");
    let body = s.doc().unwrap().current_slide().unwrap().shapes[0].text.clone().unwrap();
    let langs: Vec<_> = body.paragraphs[0].runs.iter().map(|r| (r.text.as_str(), r.props.lang.as_deref())).collect();
    assert_eq!(langs, vec![("Hola ", None), ("mundo", Some("es-ES"))]);
}

#[test]
fn every_params_doc_names_its_keys() {
    for c in command_specs() {
        assert!(cmd::param_keys(c.params).is_ok(), "{}: {:?}", c.id, cmd::param_keys(c.params));
    }
    assert_eq!(cmd::param_keys("{index} | {id}").unwrap(), ["index", "id"]);
    assert_eq!(cmd::param_keys("{color? | none?: true, kind?: a|b (x, y), ids?} → {id}").unwrap(), ["color", "none", "kind", "ids"]);
}

#[test]
fn a_params_doc_spells_out_each_parameter() {
    use cmd::Param;
    let p = |name, optional, about, or, object| Param { name, optional, about, or, object };
    assert_eq!(
        cmd::parse_params("{preset: rect|roundRect, rect?: [x,y,w,h] pt, index? (else selected shapes)} → {id}").unwrap(),
        [
            p("preset", false, "rect|roundRect", false, 0),
            p("rect", true, "[x,y,w,h] pt", false, 0),
            p("index", true, "(else selected shapes)", false, 0)
        ]
    );
    assert_eq!(
        cmd::parse_params("{color? | none?: true, gradient?: {stops, kind?: a|b}, ids?}").unwrap(),
        [
            p("color", true, "", false, 0),
            p("none", true, "true", true, 0),
            p("gradient", true, "{stops, kind?: a|b}", false, 0),
            p("ids", true, "", false, 0)
        ]
    );
    assert_eq!(
        cmd::parse_params("{name} | {major, minor}").unwrap(),
        [p("name", false, "", false, 0), p("major", false, "", false, 1), p("minor", false, "", false, 1)]
    );
}

/// `shape.fill`'s params doc names each key and kind its `gradient` takes.
#[test]
fn shape_fill_documents_each_gradient_key_and_kind() {
    use deckcraft_model::style::GradientShape;
    let params = cmd::parse_params(find_command("shape.fill").unwrap().params).unwrap();
    let about = params.iter().find(|p| p.name == "gradient").unwrap().about;
    assert_eq!(cmd::param_keys(about).unwrap(), ["stops", "kind", "angle", "focus", "rotateWithShape"]);
    // The renderer keeps only linear and radial gradients upright (`paint::fill_path`).
    let rotate = cmd::parse_params(about).unwrap().into_iter().find(|p| p.name == "rotateWithShape").unwrap().about;
    assert!(rotate.contains("rectangular and path gradients turn with the shape"), "{rotate}");
    for kind in ["linear", "radial", "rectangular", "path"] {
        assert!(about.contains(kind), "{kind}: {about}");
        let g = cmd::shape::gradient_param(&json!({
            "stops": [[0, "#ffffff"], [1, "#000000"]],
            "kind": kind,
            "angle": 30,
            "focus": [0, 0, 1, 1],
            "rotateWithShape": false
        }))
        .unwrap();
        assert!(!g.rotate_with_shape, "{kind}");
        match g.shape {
            GradientShape::Linear { angle, .. } => assert_eq!((kind, angle), ("linear", 30.0)),
            GradientShape::Path { path, focus } => {
                let expected = match kind {
                    "radial" => "circle",
                    "rectangular" => "rect",
                    _ => "shape",
                };
                assert_eq!((path.as_str(), focus), (expected, [0.0, 0.0, 1.0, 1.0]), "{kind}");
            }
        }
    }
}

#[test]
fn what_a_command_acts_on_names_only_keys_it_takes() {
    for c in command_specs() {
        let keys = cmd::param_keys(c.params).unwrap();
        let said = c.acts_on().unwrap_or_default();
        assert!(!said.contains("`ids`") || keys.contains(&"ids"), "{}: {said}", c.id);
        assert!(!said.contains("`id`") || keys.contains(&"id"), "{}: {said}", c.id);
    }
    let acts = |id: &str| find_command(id).and_then(|c| c.acts_on());
    assert_eq!(acts("shape.resize").as_deref(), Some("Acts on the shapes in `ids`, else on the selected shapes."));
    assert_eq!(acts("table.style").as_deref(), Some("Acts on the shape in `id`, else on the selected shapes."));
    assert_eq!(acts("shape.setDefault").as_deref(), Some("Acts on the selected shapes."));
    assert_eq!(acts("format.size").as_deref(), Some("Acts on the selected text or shapes."));
    assert_eq!(acts("slide.new"), None);
}

/// Tables whose style the file defines (#292, #294: its look and background drawn) edit like the
/// others: the caret is laid out with the file style's lettering, clicks and double-clicks land
/// in the cell where it is drawn, and borders still resize.
#[test]
fn tables_with_a_file_defined_style_edit_and_resize() {
    use deckcraft_model::style::{ColorRef, Fill};
    use deckcraft_model::table::{TablePart, TablePartStyle, TableStyleDef};
    let mut s = session();
    let id = table_at(&mut s, &[200.0, 200.0], json!([["Hello world", "b"], ["c", "d"]]));
    // A file-defined weight needs a real regular/bold pair, independent of missing Inter
    // or whichever system face happened to load first. Leave bold unset for the table style.
    let fonts = deckcraft_fonts::FontDb::global();
    let regular = fonts.face("BIZ UDPGothic", "Regular");
    let bold = fonts.face("BIZ UDPGothic", "Bold");
    let metric_pair = regular.family == "BIZ UDPGothic"
        && bold.family == "BIZ UDPGothic"
        && regular.style == "Regular"
        && bold.style == "Bold"
        && regular.weight < bold.weight;
    // Required native builds validate and embed both BIZ faces (crates/fonts/build.rs);
    // optional local builds may only have Regular, so the weight assertion is skipped there.
    assert!(
        metric_pair || option_env!("CRAFT_FONTS_REQUIRED").is_none(),
        "required native build is missing the BIZ UDPGothic Regular/Bold metric pair"
    );
    if metric_pair {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        let deckcraft_model::ShapeKind::Table(table) = &mut slide.shape_mut(id).unwrap().kind else { panic!("not a table") };
        for cell in &mut table.rows[0].cells {
            for paragraph in &mut cell.text.paragraphs {
                for run in &mut paragraph.runs {
                    run.props.font = Some("BIZ UDPGothic".into());
                    run.props.bold = None;
                }
            }
        }
    } else {
        eprintln!("optional BIZ pair absent: skipping weight-metric assertion; edit/resize checks still run");
    }
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0]})).unwrap();
    let built_in = caret_point(&s, 0, 8);
    s.execute("text.exit", &json!({})).unwrap();
    // The table's style, defined by the file: a plain (not bold) header, a filled body, a
    // background.
    {
        let style = table_of(&s, id).style;
        let d = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut d.doc);
        let solid = |r, g, b| Some(Fill::solid(ColorRef::rgb(deckcraft_color::Rgba::rgb(r, g, b))));
        doc.table_styles.push(TableStyleDef {
            id: style,
            name: "File style".into(),
            parts: vec![
                (TablePart::WholeTbl, TablePartStyle { fill: solid(230, 240, 250), ..Default::default() }),
                (TablePart::FirstRow, TablePartStyle { fill: solid(40, 60, 90), bold: Some(false), ..Default::default() }),
            ],
            background: Some(TablePartStyle { fill: solid(200, 200, 200), ..Default::default() }),
            raw: String::new(),
        });
    }
    s.execute("edit.deselect", &json!({})).unwrap();
    s.execute("text.edit", &json!({"id": id, "cell": [0, 0]})).unwrap();
    let p = caret_point(&s, 0, 8);
    if metric_pair {
        assert!((p.x - built_in.x).abs() > 0.5, "the header is laid out in the file style's (regular) weight: {p:?} vs {built_in:?}");
    }
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    // A double-click selects the word drawn there.
    s.pointer(tev(PointerKind::DoubleClick, p.x, p.y)).unwrap();
    let t = text_sel(&s).unwrap();
    assert_eq!((t.cell, t.ordered()), (Some((0, 0)), ((0, 6), (0, 11))));
    // A click in another cell moves the caret there.
    s.pointer(tev(PointerKind::Down, 400.0, 160.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 400.0, 160.0)).unwrap();
    assert_eq!(text_sel(&s).unwrap().cell, Some((1, 1)));
    // Border drag, while editing: the columns resize, editing goes on.
    s.pointer(tev(PointerKind::Down, 300.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 320.0, 120.0)).unwrap();
    s.pointer(tev(PointerKind::Drag, 330.0, 121.0)).unwrap();
    s.pointer(tev(PointerKind::Up, 330.0, 121.0)).unwrap();
    assert_eq!(table_of(&s, id).cols, vec![230.0, 170.0]);
    assert_eq!(text_sel(&s).unwrap().cell, Some((1, 1)));
}

#[test]
fn editing_notes_keeps_their_formatting_through_pptx() {
    use deckcraft_model::text::{Bullet, ParaProps, Paragraph, Run, RunProps, TextBody};
    // A deck whose notes have a bold heading over indented bullet points, as saved by PowerPoint.
    let mut p = deckcraft_model::defaults::new_presentation(None);
    let bullet = ParaProps { margin_left: Some(22.5), indent: Some(-22.5), bullet: Some(Bullet::Char { char: "•".into() }), ..Default::default() };
    let point = |t: &str| Paragraph { level: 1, props: bullet.clone(), runs: vec![Run::new(t)], ..Default::default() };
    std::sync::Arc::make_mut(&mut p.slides[0]).notes = TextBody {
        paragraphs: vec![
            Paragraph { runs: vec![Run::with("Overview", RunProps { bold: Some(true), ..Default::default() })], ..Default::default() },
            point("First point"),
            point("Second point"),
        ],
        ..Default::default()
    };
    let bytes = deckcraft_pptx::export(&p).unwrap();
    let mut s = session();
    s.execute("file.openBytes", &json!({"name": "notes.pptx", "data": crate::cmd::base64_encode(&bytes)})).unwrap();
    // Type a word into the second bullet, as the notes pane does.
    s.execute("slide.notes", &json!({"index": 0, "text": "Overview\nFirst point\nSecond main point"})).unwrap();
    let check = |notes: &TextBody| {
        assert_eq!(notes.text(), "Overview\nFirst point\nSecond main point");
        assert_eq!(notes.paragraphs[0].runs[0].props.bold, Some(true));
        for para in &notes.paragraphs[1..] {
            assert_eq!(para.level, 1);
            assert_eq!(para.props.margin_left, Some(22.5));
            assert_eq!(para.props.indent, Some(-22.5));
            assert_eq!(para.props.bullet, Some(Bullet::Char { char: "•".into() }));
        }
    };
    check(&s.doc().unwrap().doc.slides[0].notes);
    let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap()["data"].as_str().unwrap().to_string();
    let reopened = deckcraft_pptx::import(&crate::cmd::base64_decode(&saved).unwrap()).unwrap();
    check(&reopened.slides[0].notes);
    // slide.inspect hands out the formatted notes, and slide.notes {body} takes them back as they are.
    let body = s.execute("slide.inspect", &json!({"index": 0})).unwrap()["notesBody"].clone();
    s.execute("slide.notes", &json!({"index": 0, "text": "Plain"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides[0].notes, TextBody::from_text("Plain"), "new text shares nothing: plain");
    s.execute("slide.notes", &json!({"index": 0, "body": body})).unwrap();
    check(&s.doc().unwrap().doc.slides[0].notes);
    assert!(s.execute("slide.notes", &json!({"index": 0, "body": 7})).is_err());
}

#[test]
fn autocorrect_options_as_you_type() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    let typed = |s: &mut Session, text: &str| -> String {
        s.execute("text.edit", &json!({"id": title})).unwrap();
        s.execute("text.selectAll", &json!({})).ok();
        s.execute("text.delete", &json!({"dir": "backward"})).ok();
        for c in text.chars() {
            s.execute("text.insert", &json!({"text": c.to_string()})).unwrap();
        }
        s.execute("text.get", &json!({"id": title})).unwrap()["text"].as_str().unwrap().to_string()
    };
    assert_eq!(typed(&mut s, "hello world. see you monday, i think. "), "Hello world. See you Monday, I think. ");
    assert_eq!(typed(&mut s, "THe tHIS 1/2 recieved... "), "The This ½ received… ");
    // `text.insert` reports the caret after the correction.
    assert_eq!(typed(&mut s, "(c)"), "(c)");
    assert_eq!(s.execute("text.insert", &json!({"text": " "})).unwrap()["caret"], json!([0, 2]));
    assert_eq!(s.execute("text.get", &json!({"id": title})).unwrap()["text"], "© ");
    // Options turn rules off.
    s.execute("text.autocorrect", &json!({"sentenceCaps": false, "days": false})).unwrap();
    assert_eq!(typed(&mut s, "hello monday "), "hello monday ");
    // Your own entries, and deleting a built-in one.
    s.execute("text.autocorrect", &json!({"add": ["dc", "DeckCraft"], "remove": "teh"})).unwrap();
    assert_eq!(typed(&mut s, "dc teh "), "DeckCraft teh ");
    let v = s.execute("text.autocorrect", &json!({})).unwrap();
    let entries = v["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e[0] == "dc"));
    assert!(!entries.iter().any(|e| e[0] == "teh"));
    assert!(s.execute("text.autocorrect", &json!({"add": ["two words", "x"]})).is_err());
    // Off entirely.
    s.execute("text.autocorrect", &json!({"on": false})).unwrap();
    assert_eq!(typed(&mut s, "dc adn "), "dc adn ");
    // Pasting a whole string applies only the replacement list, not the case rules.
    s.execute("text.autocorrect", &json!({"on": true, "sentenceCaps": true})).unwrap();
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.selectAll", &json!({})).ok();
    s.execute("text.insert", &json!({"text": "monday notes "})).unwrap();
    assert_eq!(s.execute("text.get", &json!({"id": title})).unwrap()["text"], "monday notes ");
}

/// #2184: Undo right after AutoCorrect takes back only the correction; the space that set it off
/// stays, and typing on does not correct the word again. A second Undo removes the space.
#[test]
fn undo_takes_back_only_the_autocorrect() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    let text = |s: &Session| {
        s.doc().unwrap().current_slide().unwrap().shapes.iter().find(|sh| sh.id.0 == title).unwrap().text.as_ref().unwrap().paragraphs[0].text()
    };
    s.execute("text.edit", &json!({"id": title})).unwrap();
    for c in "hello ".chars() {
        s.execute("text.insert", &json!({"text": c.to_string()})).unwrap();
    }
    assert_eq!(text(&s), "Hello ");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s), "hello ", "the correction is undone, the space stays");
    assert_eq!(s.doc().unwrap().selection.text.as_ref().map(|t| t.caret), Some((0, 6)), "the caret stays after the space");
    // Redo brings the correction back.
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(text(&s), "Hello ");
    s.execute("edit.undo", &json!({})).unwrap();
    for c in "world ".chars() {
        s.execute("text.insert", &json!({"text": c.to_string()})).unwrap();
    }
    assert_eq!(text(&s), "hello world ", "typing on leaves the word as it is");
    for _ in 0.."world ".len() {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s), "hello", "the next Undo removes the space");
    // Typing that AutoCorrect leaves alone is still one step per character.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s), "hell");
    // A typed comma sets AutoCorrect off too; the space after it leaves the undone word alone.
    s.execute("text.selectAll", &json!({})).ok();
    s.execute("text.delete", &json!({"dir": "backward"})).ok();
    for c in "hello,".chars() {
        s.execute("text.insert", &json!({"text": c.to_string()})).unwrap();
    }
    assert_eq!(text(&s), "Hello,");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.insert", &json!({"text": " "})).unwrap();
    assert_eq!(text(&s), "hello, ", "the space after the comma leaves the undone word alone");
}

#[test]
fn autocorrect_superscripts_ordinals_as_you_type() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    // The typed text with each superscript run in ^(…).
    let typed = |s: &mut Session, text: &str| -> String {
        s.execute("text.edit", &json!({"id": title})).unwrap();
        s.execute("text.selectAll", &json!({})).ok();
        s.execute("text.delete", &json!({"dir": "backward"})).ok();
        for c in text.chars() {
            s.execute("text.insert", &json!({"text": c.to_string()})).unwrap();
        }
        let st = s.doc().unwrap();
        let sh = st.current_slide().unwrap().shapes.iter().find(|sh| sh.id.0 == title).unwrap();
        sh.text.as_ref().unwrap().paragraphs[0]
            .runs
            .iter()
            .map(|r| if r.props.baseline.unwrap_or(0.0) > 0.0 { format!("^({})", r.text) } else { r.text.clone() })
            .collect()
    };
    assert_eq!(typed(&mut s, "1st, 22nd and 103rd. 4th 11th x"), "1^(st), 22^(nd) and 103^(rd). 4^(th) 11^(th) x");
    // Not a word, a number without a suffix it takes, or a suffix not yet followed by a space.
    assert_eq!(typed(&mut s, "first x1st 1th 2st 21st"), "First x1st 1th 2st 21st");
    assert_eq!(s.execute("text.autocorrect", &json!({})).unwrap()["ordinals"], true);
    s.execute("text.autocorrect", &json!({"ordinals": false})).unwrap();
    assert_eq!(typed(&mut s, "2nd "), "2nd ");
    // AutoCorrect off turns it off too.
    s.execute("text.autocorrect", &json!({"ordinals": true, "on": false})).unwrap();
    assert_eq!(typed(&mut s, "2nd "), "2nd ");
}

#[test]
fn autoformat_starts_bulleted_and_numbered_lists_as_you_type() {
    use deckcraft_model::text::Bullet;
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    let para = |s: &Session| {
        let st = s.doc().unwrap();
        let sh = st.current_slide().unwrap().shapes.iter().find(|sh| sh.id.0 == title).unwrap();
        let p = sh.text.as_ref().unwrap().paragraphs[0].clone();
        (p.text(), p.props.bullet)
    };
    // Clear the title (and its paragraph formatting) and type `text` one character at a time.
    let typed = |s: &mut Session, text: &str| {
        s.execute("text.edit", &json!({"id": title})).unwrap();
        s.execute("text.selectAll", &json!({})).ok();
        s.execute("text.delete", &json!({"dir": "backward"})).ok();
        s.execute("format.bullets", &json!({"on": false})).unwrap();
        for c in text.chars() {
            s.execute("text.insert", &json!({"text": c.to_string()})).unwrap();
        }
        para(s)
    };
    let ch = |c: &str| Some(Bullet::Char { char: c.into() });
    let num = |scheme: &str| Some(Bullet::AutoNum { scheme: scheme.into(), start_at: 1 });
    for (text, bullet) in [
        ("* x", ch("•")),
        ("- x", ch("–")),
        ("– x", ch("–")),
        ("-- x", ch("■")),
        ("— x", ch("■")),
        ("> x", ch("➢")),
        ("<> x", ch("◆")),
        ("*\tx", ch("•")),
        ("1. x", num("arabicPeriod")),
        ("1) x", num("arabicParenR")),
        ("I. x", num("romanUcPeriod")),
        ("i. x", num("romanLcPeriod")),
        ("A. x", num("alphaUcPeriod")),
        ("a. x", num("alphaLcPeriod")),
        ("a) x", num("alphaLcParenR")),
    ] {
        assert_eq!(typed(&mut s, text), ("x".to_string(), bullet), "{text:?}");
    }
    // Only a lead at the start of the paragraph, and only before a space or tab.
    let none = Some(Bullet::None);
    assert_eq!(typed(&mut s, "9 * x"), ("9 * x".to_string(), none.clone()));
    assert_eq!(typed(&mut s, "*, x"), ("*, x".to_string(), none.clone()));
    assert_eq!(typed(&mut s, "2. x"), ("2. x".to_string(), none.clone()));
    assert_eq!(typed(&mut s, "b) x"), ("b) x".to_string(), none.clone()));
    // The space that starts the list reports the caret at the start of the emptied paragraph.
    assert_eq!(typed(&mut s, "*"), ("*".to_string(), none.clone()));
    assert_eq!(s.execute("text.insert", &json!({"text": " "})).unwrap()["caret"], json!([0, 0]));
    assert_eq!(para(&s), (String::new(), ch("•")));
    // Backspace right after puts the lead and the space back, with the paragraph as it was.
    s.execute("text.delete", &json!({"dir": "backward"})).unwrap();
    assert_eq!(para(&s), ("* ".to_string(), none.clone()));
    s.execute("text.insert", &json!({"text": "x"})).unwrap();
    assert_eq!(para(&s), ("* x".to_string(), none.clone()));
    // After anything else Backspace deletes as usual.
    assert_eq!(typed(&mut s, "1. xy"), ("xy".to_string(), num("arabicPeriod")));
    s.execute("text.delete", &json!({"dir": "backward"})).unwrap();
    assert_eq!(para(&s), ("x".to_string(), num("arabicPeriod")));
    // The AutoCorrect option turns it off.
    assert_eq!(s.execute("text.autocorrect", &json!({})).unwrap()["lists"], true);
    s.execute("text.autocorrect", &json!({"lists": false})).unwrap();
    assert_eq!(typed(&mut s, "* x"), ("* x".to_string(), none));
    // List AutoFormat is independent of the Replace text as you type setting.
    s.execute("text.autocorrect", &json!({"on": false, "lists": true})).unwrap();
    assert_eq!(typed(&mut s, "*"), ("*".to_string(), Some(Bullet::None)));
    s.execute("text.insert", &json!({"text": " "})).unwrap();
    assert_eq!(para(&s), (String::new(), ch("•")));
    s.execute("text.delete", &json!({"dir": "backward"})).unwrap();
    assert_eq!(para(&s), ("* ".to_string(), Some(Bullet::None)));
    // Word replacements still run while list formatting is disabled.
    s.execute("text.autocorrect", &json!({"on": true, "lists": false})).unwrap();
    assert_eq!(typed(&mut s, "teh "), ("The ".to_string(), Some(Bullet::None)));
}

#[test]
fn theme_variants_apply_and_report_the_current_one() {
    let mut s = session();
    let name = deckcraft_model::theme::builtin_themes()[1].name.clone();
    s.execute("design.theme", &json!({"name": name})).unwrap();
    let v = s.execute("design.variants", &json!({})).unwrap();
    assert_eq!(v["variants"].as_array().unwrap().len(), 4);
    assert_eq!(v["current"], json!(0));
    let base = s.doc().unwrap().doc.masters[0].theme.colors.clone();
    s.execute("design.variant", &json!({"index": 1})).unwrap();
    let c = s.doc().unwrap().doc.masters[0].theme.colors.clone();
    assert_eq!(c.colors[4], base.colors[5], "accents rotate");
    assert_eq!(c.colors[0], base.colors[0]);
    assert_eq!(s.execute("design.variants", &json!({})).unwrap()["current"], json!(1));
    // From a variant, another variant is built from the theme's own colours, not the variant's.
    s.execute("design.variant", &json!({"index": 3})).unwrap();
    let d = s.doc().unwrap().doc.masters[0].theme.colors.clone();
    assert_eq!((d.colors[0], d.colors[1], d.colors[4]), (base.colors[1], base.colors[0], base.colors[4]));
    s.execute("design.variant", &json!({"index": 0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.masters[0].theme.colors.colors, base.colors);
    assert!(s.execute("design.variant", &json!({"index": 9})).is_err());
    // It survives PPTX.
    s.execute("design.variant", &json!({"index": 2})).unwrap();
    let p = s.doc().unwrap().doc.as_ref().clone();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).unwrap()).unwrap();
    assert_eq!(back.masters[0].theme.colors.colors, p.masters[0].theme.colors.colors);
}

#[test]
fn spelling_uses_a_dictionary_suggests_and_changes() {
    crate::spell::install("xx-TEST", crate::spell::Dictionary::parse(crate::spell::tests::AFF.as_bytes(), crate::spell::tests::DIC.as_bytes()));
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 100], "text": "Making sldie photos, sldie"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let v = s.execute("review.spelling", &json!({"lang": "xx-TEST"})).unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 2, "{v}");
    assert_eq!(list[0]["word"], "sldie");
    assert_eq!(list[0]["suggestions"][0], "slide");
    assert!(s.execute("review.spelling", &json!({"lang": "xx-TEST", "ignore": ["SLDIE"]})).unwrap().as_array().unwrap().is_empty());
    let c = s.execute("review.spellingChange", &json!({"shape": id, "word": "sldie", "to": "slide"})).unwrap();
    assert_eq!(c["changed"], 1);
    assert_eq!(s.execute("review.spelling", &json!({"lang": "xx-TEST"})).unwrap().as_array().unwrap().len(), 1);
    let c = s.execute("review.spellingChange", &json!({"word": "sldie", "to": "slide", "all": true})).unwrap();
    assert_eq!(c["changed"], 1);
    assert!(s.execute("review.spelling", &json!({"lang": "xx-TEST"})).unwrap().as_array().unwrap().is_empty());
    // Whole words only, and one undo step per change.
    assert_eq!(s.execute("review.spellingChange", &json!({"word": "slid", "to": "x", "all": true})).unwrap()["changed"], 0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("review.spelling", &json!({"lang": "xx-TEST"})).unwrap().as_array().unwrap().len(), 1);
}

#[test]
fn spelling_without_a_dictionary_falls_back_to_common_misspellings() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 100], "text": "Teh qzxv"})).unwrap();
    let v = s.execute("review.spelling", &json!({"lang": "zz-NONE"})).unwrap();
    assert_eq!(v.as_array().map(Vec::len), Some(1));
    assert_eq!(v[0]["word"], "Teh");
    let d = s.execute("review.dictionary", &json!({"lang": "zz-NONE"})).unwrap();
    assert!(d["found"].is_null());
    assert_eq!(d["available"], false);
}

#[test]
fn spelling_checks_each_run_in_its_language_and_learns_words() {
    let dir = std::env::temp_dir().join(format!("deckcraft-userdic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::spell::set_user_dictionary_path(dir.join("user.dic"));
    crate::spell::install("xx-ONE", crate::spell::Dictionary::parse(b"", b"2\nhello\nworld\n"));
    crate::spell::install("xx-TWO", crate::spell::Dictionary::parse(b"", b"2\nhallo\nwelt\n"));
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 100], "text": "hello hallo deckcraft"})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    // The second word is in another language (as a PPTX run's `lang` gives it).
    s.edit(|doc, _| {
        let sh = deckcraft_model::find_shape_mut(&mut std::sync::Arc::make_mut(&mut doc.slides[0]).shapes, id).unwrap();
        let p = &mut sh.text.as_mut().unwrap().paragraphs[0];
        let t = p.runs[0].text.clone();
        let props = p.runs[0].props.clone();
        p.runs = vec![
            deckcraft_model::Run::with(&t[..6], deckcraft_model::RunProps { lang: Some("xx-ONE".into()), ..props.clone() }),
            deckcraft_model::Run::with(&t[6..12], deckcraft_model::RunProps { lang: Some("xx-TWO".into()), ..props.clone() }),
            deckcraft_model::Run::with(&t[12..], deckcraft_model::RunProps { lang: Some("xx-ONE".into()), ..props }),
        ];
        Ok(())
    })
    .unwrap();
    let v = s.execute("review.spelling", &json!({})).unwrap();
    let words: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["word"].as_str().unwrap().to_string(), w["lang"].as_str().unwrap().to_string(), w["start"].as_u64().unwrap()))
        .collect();
    assert_eq!(words, vec![("deckcraft".to_string(), "xx-ONE".to_string(), 12)]);
    s.execute("review.addToDictionary", &json!({"word": "deckcraft"})).unwrap();
    assert!(s.execute("review.spelling", &json!({})).unwrap().as_array().unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(dir.join("user.dic")).unwrap(), "deckcraft\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn language_marks_text_and_no_proof_and_repeats_are_reported() {
    crate::spell::install("xx-LN", crate::spell::Dictionary::parse(b"", b"3\nthe\nend\nis\n"));
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 100], "text": "the the end is nigh"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.execute("format.language", &json!({"lang": "xx-LN"})).unwrap();
    let v = s.execute("review.spelling", &json!({})).unwrap();
    let got: Vec<(String, bool)> = v.as_array().unwrap().iter().map(|w| (w["word"].as_str().unwrap().to_string(), w["repeated"] == true)).collect();
    assert_eq!(got, vec![("the".to_string(), true), ("nigh".to_string(), false)]);
    assert_eq!(v[0]["deleteFrom"], 3);
    // Deleting the repeat through the exact-occurrence change.
    s.execute("review.spellingChange", &json!({"shape": id, "para": 0, "start": 3, "word": " the", "to": ""})).unwrap();
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert_eq!(v["shape"]["text"]["paragraphs"][0]["runs"][0]["text"], "the end is nigh");
    s.execute("format.language", &json!({"noProof": true})).unwrap();
    assert!(s.execute("review.spelling", &json!({})).unwrap().as_array().unwrap().is_empty());
    assert!(s.execute("format.language", &json!({"lang": "en US!"})).is_err());
}

/// Review › Language › Whole presentation: every run, placeholder list style and default text style
/// takes the language, with nothing selected, in one undo step.
#[test]
fn language_all_marks_every_text_in_the_deck_with_nothing_selected() {
    crate::spell::install("xx-AL", crate::spell::Dictionary::parse(b"", b"2\nhello\nworld\n"));
    let mut s = session();
    let a =
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 100], "text": "hello wurld"})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a]})).unwrap();
    s.execute("format.language", &json!({"lang": "de-DE"})).unwrap();
    s.execute("slide.new", &json!({"title": "world hellow"})).unwrap();
    s.execute("insert.table", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("edit.select", &json!({"ids": []})).unwrap();
    // A layout placeholder with its own list style (a:lstStyle) in another language.
    let placeholder = s
        .edit(|doc, _| {
            let m = std::sync::Arc::make_mut(doc.masters.first_mut().unwrap());
            let sh = m.layouts[0].shapes.iter_mut().find(|sh| sh.text.is_some()).unwrap();
            let lv = deckcraft_model::text::LevelStyle {
                run: deckcraft_model::RunProps { lang: Some("de-DE".into()), ..Default::default() },
                ..Default::default()
            };
            sh.text.as_mut().unwrap().list_style.set(0, lv);
            Ok(sh.id)
        })
        .unwrap();
    s.execute("format.languageAll", &json!({"lang": "xx-AL"})).unwrap();
    let st = s.doc().unwrap();
    let ph = deckcraft_model::find_shape(&st.doc.masters[0].layouts[0].shapes, placeholder).unwrap();
    assert_eq!(ph.text.as_ref().unwrap().list_style.level(0).unwrap().run.lang.as_deref(), Some("xx-AL"));
    // A body without a list style doesn't get one.
    let boxed = st.doc.slides.iter().find_map(|sl| deckcraft_model::find_shape(&sl.shapes, deckcraft_model::ShapeId(a as u32))).unwrap();
    assert!(boxed.text.as_ref().unwrap().list_style.is_empty());
    let mut langs = vec![];
    for sl in &st.doc.slides {
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            langs.extend(sh.text.iter().flat_map(|t| &t.paragraphs).flat_map(|p| &p.runs).map(|r| r.props.lang.clone()));
            if let deckcraft_model::ShapeKind::Table(t) = &sh.kind {
                langs.extend(t.rows.iter().flat_map(|r| &r.cells).flat_map(|c| &c.text.paragraphs).map(|p| p.end_props.lang.clone()));
            }
        });
    }
    assert!(!langs.is_empty() && langs.iter().all(|l| l.as_deref() == Some("xx-AL")), "{langs:?}");
    // The defaults new text inherits.
    assert_eq!(st.doc.default_text_style.level(0).unwrap().run.lang.as_deref(), Some("xx-AL"));
    assert!(st.doc.masters.iter().all(|m| m.body_style.level(0).is_some_and(|l| l.run.lang.as_deref() == Some("xx-AL"))));
    let words: Vec<String> =
        s.execute("review.spelling", &json!({})).unwrap().as_array().unwrap().iter().map(|w| w["word"].as_str().unwrap().to_string()).collect();
    assert_eq!(words, vec!["wurld", "hellow"]);
    // One undo step puts the per-box language back.
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let sh = st.doc.slides.iter().find_map(|sl| deckcraft_model::find_shape(&sl.shapes, deckcraft_model::ShapeId(a as u32))).unwrap();
    assert_eq!(sh.text.as_ref().unwrap().paragraphs[0].runs[0].props.lang.as_deref(), Some("de-DE"));
    assert!(s.execute("format.languageAll", &json!({})).is_err());
    assert!(s.execute("format.languageAll", &json!({"lang": "en US!"})).is_err());
}

/// Smooth Corners (#286): a rounded rectangle becomes a squircle outline that survives PPTX.
#[test]
fn smooth_corners_makes_a_squircle_outline() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "roundRect", "rect": [100, 100, 200, 100]})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    s.execute("shape.smoothCorners", &json!({"smoothing": 60})).unwrap();
    let d = |s: &Session| match &s.doc().unwrap().shape(id).unwrap().geom {
        deckcraft_model::Geom::Custom { paths } => paths[0].d.clone(),
        g => panic!("{g:?}"),
    };
    // The default roundRect radius is 16.667% of the short side: 16.667 pt, smoothed 60%.
    assert_eq!(d(&s), deckcraft_geom::squircle::path_d(200.0, 100.0, 16.667, 0.6));
    // The smoothed outline takes a new smoothing with the radius it was drawn with; without a
    // radius, or with another one (it could be any freeform), it is refused.
    s.execute("shape.smoothCorners", &json!({"smoothing": 100, "radius": 16.667})).unwrap();
    assert_eq!(d(&s), deckcraft_geom::squircle::path_d(200.0, 100.0, 16.667, 1.0));
    assert!(s.execute("shape.smoothCorners", &json!({"smoothing": 50})).is_err());
    assert!(s.execute("shape.smoothCorners", &json!({"smoothing": 50, "radius": 30})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(d(&s), deckcraft_geom::squircle::path_d(200.0, 100.0, 16.667, 0.6));
    // Other shapes are refused.
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [0, 0, 50, 50]})).unwrap();
    assert!(s.execute("shape.smoothCorners", &json!({"smoothing": 50})).is_err());
    // So is a freeform, whatever radius is given.
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 50, 50]})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    s.execute("shape.editPoints", &json!({"on": false})).unwrap();
    assert!(matches!(s.doc().unwrap().shapes().last().unwrap().geom, deckcraft_model::Geom::Custom { .. }), "Edit Points made a freeform");
    assert!(s.execute("shape.smoothCorners", &json!({"smoothing": 50, "radius": 8})).is_err());
    // The outline round-trips through PPTX as custom geometry.
    let bytes = crate::cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap();
    let back = crate::cmd::file::open_presentation("x.pptx", &bytes).unwrap();
    let sh = back.slides.iter().flat_map(|sl| sl.shapes.iter()).find(|sh| matches!(sh.geom, deckcraft_model::Geom::Custom { .. }));
    assert!(sh.is_some(), "a custom outline in the saved file");
}

#[test]
fn wordart_adjust_handle_drags_and_undoes() {
    let mut s = session();
    s.prefs.snap_to_grid = false;
    s.prefs.smart_guides = false;
    let id =
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 60.0, 420.0, 200.0], "text": "ARCHED"})).unwrap()["id"].as_u64().unwrap();
    let sid = model::ShapeId(id as u32);
    {
        let st = s.doc_mut().unwrap();
        let slide = st.selection.slide;
        let mut doc = (*st.doc).clone();
        let sh = model::find_shape_mut(&mut std::sync::Arc::make_mut(&mut doc.slides[slide]).shapes, sid).unwrap();
        sh.text.as_mut().unwrap().body.warp = Some("textArchUp".into());
        st.doc = std::sync::Arc::new(doc);
    }
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let (at, top) = {
        let st = s.doc().unwrap();
        let sh = st.shape(sid).unwrap();
        let x = cmd::xfrm_of(&st.doc, &st.selection, sh);
        let hs = tools::wordart_handles(&st.doc, &st.selection, sh, x.w, x.h);
        assert_eq!(hs.len(), 1);
        let at = x.affine() * hs[0].pos;
        (at, deckcraft_geom::Point::new(x.center().x, x.y))
    };
    assert!(matches!(s.hit_test(at, 4.0), Some(tools::Hit::Warp { index: 0, .. })));
    let ev = |kind, p: deckcraft_geom::Point| PointerEvent { kind, x: p.x, y: p.y, mods: Mods::default(), tol: 4.0, pressure: None };
    s.pointer(ev(PointerKind::Down, at)).unwrap();
    s.pointer(ev(PointerKind::Drag, top)).unwrap();
    s.pointer(ev(PointerKind::Up, top)).unwrap();
    let adj = s.doc().unwrap().shape(sid).unwrap().text.as_ref().unwrap().body.warp_adj.clone();
    let deg = adj.first().copied().unwrap_or(0.0) / 60_000.0;
    assert!((deg - 270.0).abs() < 2.0, "{deg} from {adj:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let body = &s.doc().unwrap().shape(sid).unwrap().text.as_ref().unwrap().body;
    assert_eq!(body.warp.as_deref(), Some("textArchUp"));
    assert!(body.warp_adj.is_empty(), "undo restores the default adjusts");
}

#[test]
fn shape_picture_fill_options_tile_offset_and_round_trip() {
    use deckcraft_model::style::PictureMode;
    let mut img = image::RgbaImage::new(4, 4);
    img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    let pf = |s: &Session| match s.doc().unwrap().selected_shapes()[0].fill.clone() {
        Some(deckcraft_model::Fill::Picture(pf)) => pf,
        other => panic!("{other:?}"),
    };
    // Options without a picture fill are a no-op, not an error.
    s.execute("shape.fill", &json!({"pictureProps": {"tile": true}})).unwrap();
    s.execute("shape.fill", &json!({"picture": cmd::base64_encode(&png)})).unwrap();
    s.execute("shape.fill", &json!({"pictureProps": {"stretch": [0.1, 0.2, 5, "x"]}})).unwrap();
    assert_eq!(pf(&s).mode, PictureMode::Stretch { fill_rect: [0.1, 0.2, 0.99, 0.0] });
    s.execute("shape.fill", &json!({"pictureProps": {"tile": true, "offsetX": 12, "offsetY": -3, "scaleX": 0.5, "scaleY": 50, "align": "ctr", "mirror": "xy", "rotateWithShape": false}})).unwrap();
    s.execute("shape.fill", &json!({"pictureProps": {"align": "bogus", "offsetX": f64::NAN}, "transparency": 0.4})).unwrap();
    let want = PictureMode::Tile { tx: 12.0, ty: -3.0, sx: 0.5, sy: 10.0, flip: "xy".into(), align: "ctr".into() };
    let got = pf(&s);
    assert_eq!(got.mode, want);
    assert!(got.upright);
    assert!((got.alpha.unwrap() - 0.6).abs() < 1e-9);
    // PPTX round trip keeps the options.
    let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap();
    s.execute("file.openBytes", &json!({"name": "p.pptx", "data": cmd::base64_encode(&bytes)})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let back = doc.slides.iter().flat_map(|sl| sl.shapes.iter()).find_map(|sh| match &sh.fill {
        Some(deckcraft_model::Fill::Picture(pf)) => Some(pf.clone()),
        _ => None,
    });
    let back = back.unwrap();
    assert_eq!(back.mode, want);
    assert!(back.upright);
    assert!((back.alpha.unwrap() - 0.6).abs() < 1e-6);
}

#[test]
fn find_and_replace_across_shapes_and_notes() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Old plan, old team\nboldly"})).unwrap();
    s.execute("slide.notes", &json!({"text": "Discuss the old plan"})).unwrap();
    let q = json!({"text": "old"});
    let found = s.execute("text.find", &q).unwrap();
    let n = found.as_array().unwrap().len();
    assert!(n >= 3, "{found}");
    let whole = s.execute("text.find", &json!({"text": "old", "wholeWords": true, "matchCase": true})).unwrap();
    assert_eq!(whole.as_array().unwrap().len(), n - 2, "Old and boldly are not whole lower-case matches");

    let first = found[0].clone();
    assert_eq!((first["para"].as_u64(), first["start"].as_u64()), (Some(0), Some(0)));
    s.execute("text.replace", &json!({"text": "old", "with": "New", "at": first})).unwrap();
    assert_eq!(s.execute("text.find", &q).unwrap().as_array().unwrap().len(), n - 1);

    let r = s.execute("text.replace", &json!({"text": "old", "with": "new", "wholeWords": true})).unwrap();
    assert_eq!(r["replaced"].as_u64(), Some(n as u64 - 2));
    let text = s.doc().unwrap().doc.slides[0].shapes.iter().filter_map(|x| x.text.as_ref()).map(|t| t.text()).collect::<Vec<_>>().join("|");
    assert!(text.contains("New plan, new team\nboldly"), "{text}");
    assert!(s.execute("text.replace", &json!({"text": "zebra", "with": "x"})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("text.find", &q).unwrap().as_array().unwrap().len(), n - 1);
}

#[test]
fn replace_rejects_malformed_explicit_locations_without_content_or_history_changes() {
    let mut s = session();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "OLD OLD"})).unwrap()["id"].clone();
    s.execute("slide.notes", &json!({"text": "OLD"})).unwrap();
    let found = s.execute("text.find", &json!({"text": "OLD"})).unwrap();
    let target = found.as_array().unwrap().iter().find(|at| at["shape"] == id).unwrap().clone();
    // Retain a redo entry too: rejecting a malformed edit must not discard it.
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 100, 100, 100]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let history = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    let mut malformed = vec![json!("target"), json!(true), json!(42), json!([])];
    for key in ["slide", "shape", "para", "start"] {
        let mut missing = target.clone();
        missing.as_object_mut().unwrap().remove(key);
        malformed.push(missing);
    }
    for key in ["slide", "shape", "para", "start", "end"] {
        for value in [json!("0"), json!(-1), json!(0.5), json!(true), json!([])] {
            let mut at = target.clone();
            at[key] = value;
            malformed.push(at);
        }
    }
    for cell in [json!([]), json!([0]), json!([0, 0, 0]), json!([0, "0"]), json!([-1, 0]), json!({}), json!(false)] {
        let mut at = target.clone();
        at["cell"] = cell;
        malformed.push(at);
    }
    let mut oversized_shape = target.clone();
    oversized_shape["shape"] = json!(u64::MAX);
    malformed.push(oversized_shape);
    let mut notes_cell = target.clone();
    notes_cell["shape"] = Value::Null;
    notes_cell["cell"] = json!([0, 0]);
    malformed.push(notes_cell);
    for key in ["slide", "para", "start", "end"] {
        for value in [Value::Null, json!(u64::MAX)] {
            let mut at = target.clone();
            at[key] = value;
            malformed.push(at);
        }
    }
    let mut backwards_range = target.clone();
    backwards_range["start"] = json!(1);
    backwards_range["end"] = json!(0);
    malformed.push(backwards_range);
    for at in malformed {
        let err = s.execute("text.replace", &json!({"text": "OLD", "with": "NEW", "at": at})).unwrap_err();
        assert!(err.to_string().contains("text.replace"), "{err}");
        assert_eq!(s.doc().unwrap().doc, before, "malformed target {at} changed content");
        assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len()), history, "malformed target {at} changed history");
    }
}

#[test]
fn replace_accepts_find_locations_and_intentional_null_defaults() {
    let mut s = session();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "OLD OLD"})).unwrap();
    table_at(&mut s, &[100.0, 100.0], json!([["OLD", "OLD"]]));
    s.execute("slide.notes", &json!({"text": "OLD"})).unwrap();
    let found = s.execute("text.find", &json!({"text": "OLD"})).unwrap();
    let matches = found.as_array().unwrap();
    assert!(matches.iter().any(|at| at["cell"].is_array()));
    assert!(matches.iter().any(|at| at["shape"].is_null()));
    for at in matches {
        let count = s.execute("text.find", &json!({"text": "OLD"})).unwrap().as_array().unwrap().len();
        assert_eq!(s.execute("text.replace", &json!({"text": "OLD", "with": "NEW", "at": at})).unwrap()["replaced"], 1);
        assert_eq!(s.execute("text.find", &json!({"text": "OLD"})).unwrap().as_array().unwrap().len(), count - 1);
    }
    let all = s.execute("text.replace", &json!({"text": "NEW", "with": "OLD", "at": null})).unwrap();
    assert_eq!(all["replaced"].as_u64(), Some(matches.len() as u64));
    let notes = matches.iter().find(|at| at["shape"].is_null()).unwrap();
    let at = json!({"slide": notes["slide"], "shape": null, "para": notes["para"], "start": notes["start"]});
    assert_eq!(s.execute("text.replace", &json!({"text": "OLD", "with": "NOTE", "at": at})).unwrap()["replaced"], 1);
    assert_eq!(s.execute("text.replace", &json!({"text": "OLD", "with": "NEW"})).unwrap()["replaced"].as_u64(), Some(matches.len() as u64 - 1));
}

#[test]
fn find_and_replace_whole_words_respects_unicode_combining_marks() {
    let mut s = session();
    s.execute("insert.textBox", &json!({"rect": [10, 10, 300, 80], "text": "cafe\u{301}ine cafe!"})).unwrap();

    let found = s.execute("text.find", &json!({"text": "cafe", "wholeWords": true})).unwrap();
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["start"].as_u64(), Some(9));
    assert_eq!(found[0]["end"].as_u64(), Some(13));

    let replaced = s.execute("text.replace", &json!({"text": "cafe", "with": "tea", "wholeWords": true})).unwrap();
    assert_eq!(replaced["replaced"].as_u64(), Some(1));
    let text = s.doc().unwrap().doc.slides[0]
        .shapes
        .iter()
        .filter_map(|shape| shape.text.as_ref())
        .map(|body| body.text())
        .find(|text| !text.is_empty())
        .unwrap_or_default();
    assert_eq!(text, "cafe\u{301}ine tea!");
}

/// Find and Replace count a line break as one character, so offsets agree with the editor and no
/// match spans the break.
#[test]
fn find_and_replace_after_a_line_break() {
    let mut s = session();
    let id = s.execute("insert.textBox", &json!({"rect": [10, 10, 300, 80], "text": "ab"})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id, "end": true})).unwrap();
    s.execute("text.insert", &json!({"text": "\u{b}cd"})).unwrap();
    s.execute("text.exit", &json!({})).unwrap();
    let text = |s: &Session| {
        s.doc()
            .unwrap()
            .current_slide()
            .unwrap()
            .shapes
            .iter()
            .find(|x| u64::from(x.id.0) == id)
            .and_then(|x| x.text.as_ref())
            .map(|t| t.text())
            .unwrap()
    };
    assert_eq!(text(&s), "ab\u{b}cd");
    assert!(s.execute("text.find", &json!({"text": "bc"})).unwrap().as_array().unwrap().is_empty(), "no match spans the break");
    let found = s.execute("text.find", &json!({"text": "cd"})).unwrap();
    assert_eq!((found[0]["start"].as_u64(), found[0]["end"].as_u64()), (Some(3), Some(5)), "{found}");
    s.execute("text.replace", &json!({"text": "cd", "with": "X"})).unwrap();
    assert_eq!(text(&s), "ab\u{b}X");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s), "ab\u{b}cd");
}

#[test]
fn pen_pressure_is_kept_and_a_mouse_draws_at_full_width() {
    let mut s = session();
    s.set_tool(tools::ToolKind::Ink { mode: "pen".into(), color: deckcraft_model::Rgba::rgb(20, 20, 20), width: 4.0 });
    let ev = |kind, x, y, pressure| tools::PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure };
    s.pointer(ev(PointerKind::Down, 40.0, 80.0, Some(0.2))).unwrap();
    s.pointer(ev(PointerKind::Drag, 80.0, 80.0, Some(1.0))).unwrap();
    s.pointer(ev(PointerKind::Drag, 120.0, 80.0, Some(0.4))).unwrap();
    s.pointer(ev(PointerKind::Up, 120.0, 80.0, Some(0.4))).unwrap();
    s.pointer(ev(PointerKind::Down, 40.0, 160.0, None)).unwrap();
    s.pointer(ev(PointerKind::Drag, 100.0, 160.0, Some(f32::NAN))).unwrap();
    s.pointer(ev(PointerKind::Up, 100.0, 160.0, None)).unwrap();
    let got = ink_pressures(&s);
    assert_eq!(got, vec![vec![0.2, 1.0, 0.4], vec![1.0, 1.0]]);
}

#[test]
fn a_long_ink_stroke_is_extended_in_place_and_capped() {
    let mut s = session();
    s.set_tool(tools::ToolKind::Ink { mode: "pen".into(), color: deckcraft_model::Rgba::rgb(20, 20, 20), width: 4.0 });
    let ev = |kind, x: f64| tools::PointerEvent { kind, x, y: 80.0, mods: Mods::default(), tol: 3.0, pressure: Some(0.5) };
    s.pointer(ev(PointerKind::Down, 0.0)).unwrap();
    let n = tools::MAX_GESTURE_POINTS + 5_000;
    for i in 1..n {
        s.pointer(ev(PointerKind::Drag, (i % 500) as f64)).unwrap();
    }
    assert_eq!(s.tool.ink_preview.len(), tools::MAX_GESTURE_POINTS);
    s.pointer(ev(PointerKind::Up, 0.0)).unwrap();
    let kept: usize = ink_pressures(&s).iter().map(Vec::len).sum();
    assert!((2..=tools::MAX_GESTURE_POINTS).contains(&kept), "{kept}");
}

#[test]
fn double_clicking_a_capped_freeform_keeps_its_vertices() {
    use deckcraft_geom::Point;

    let mut s = session();
    let before = s.doc().unwrap().shapes().len();
    let undo = s.doc().unwrap().history.undo.len();
    let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, mods: Default::default(), tol: 3.0, pressure: None };
    let start = Point::new(40.0, 40.0);
    let last = Point::new(701.0, 350.0);
    let excess = Point::new(702.0, 350.0);
    s.set_tool(ToolKind::Shape { preset: "freeform".into() });
    s.pointer(ev(PointerKind::Down, start)).unwrap();
    // The last two accepted vertices are close enough to be mistaken for duplicate clicks.
    tools::seed_freeform_below_point_cap(&mut s.tool, Point::new(700.0, 350.0));
    s.pointer(ev(PointerKind::Up, start)).unwrap();
    s.pointer(ev(PointerKind::Down, last)).unwrap();
    s.pointer(ev(PointerKind::Up, last)).unwrap();
    assert_eq!(s.tool.path_preview.len(), tools::MAX_GESTURE_POINTS);
    assert_eq!(s.tool.path_preview.last(), Some(&last));

    for _ in 0..2 {
        s.pointer(ev(PointerKind::Down, excess)).unwrap();
        s.pointer(ev(PointerKind::Up, excess)).unwrap();
    }
    assert_eq!(s.tool.path_preview.len(), tools::MAX_GESTURE_POINTS, "excess presses must be rejected before commit");
    assert_eq!(s.tool.path_preview.last(), Some(&last));

    let result = s.pointer(ev(PointerKind::DoubleClick, excess)).unwrap();
    let id = ShapeId(result["id"].as_u64().unwrap() as u32);
    let st = s.doc().unwrap();
    let deckcraft_model::Geom::Custom { paths } = &st.shape(id).unwrap().geom else { panic!("no freeform") };
    assert_eq!(paths[0].d.matches(" L ").count(), tools::MAX_GESTURE_POINTS - 1);
    assert!(paths[0].d.ends_with(" L 700 350 L 701 350"), "double-click must retain both dense tail vertices");
    assert!(!s.tool.drawing_freeform());
    assert!(s.tool.path_preview.is_empty());
    assert_eq!(st.history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shapes().len(), before);
}

#[test]
fn cancelling_a_capped_freeform_drag_preserves_the_document() {
    use deckcraft_geom::Point;

    let mut s = session();
    let st = s.doc().unwrap();
    let (revision, undo) = (st.revision, st.history.undo.len());
    let doc = st.doc.clone();
    let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, mods: Default::default(), tol: 3.0, pressure: None };
    let last = Point::new(704.0, 350.0);
    s.set_tool(ToolKind::Shape { preset: "freeform".into() });
    s.pointer(ev(PointerKind::Down, Point::new(40.0, 40.0))).unwrap();
    tools::seed_freeform_below_point_cap(&mut s.tool, Point::new(700.0, 350.0));
    s.pointer(ev(PointerKind::Drag, last)).unwrap();
    s.pointer(ev(PointerKind::Drag, Point::new(708.0, 350.0))).unwrap();
    assert_eq!(s.tool.path_preview.len(), tools::MAX_GESTURE_POINTS);
    assert_eq!(s.tool.path_preview.last(), Some(&last));

    s.cancel_drag();
    s.pointer(ev(PointerKind::Up, last)).unwrap();
    assert!(!s.tool.drawing_freeform());
    assert!(s.tool.path_preview.is_empty());
    let st = s.doc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&st.doc, &doc));
    assert_eq!(st.revision, revision);
    assert_eq!(st.history.undo.len(), undo);
}

#[test]
fn freeform_command_keeps_points_up_to_the_gesture_cap() {
    let mut s = session();
    // Send one point beyond the real cap to check that the command keeps as many as the tool can draw.
    let points: Vec<_> = (0..=tools::MAX_GESTURE_POINTS).map(|i| [i % 500, i / 500]).collect();
    let r = s.execute("shape.freeform", &json!({"points": points, "closed": false, "smooth": false})).unwrap();
    let id = ShapeId(r["id"].as_u64().unwrap() as u32);
    let deckcraft_model::Geom::Custom { paths } = &s.doc().unwrap().shape(id).unwrap().geom else { panic!("no freeform") };
    assert_eq!(paths[0].d.matches(" L ").count(), tools::MAX_GESTURE_POINTS - 1);
}

fn ink_pressures(s: &Session) -> Vec<Vec<f32>> {
    let st = s.doc().unwrap();
    let Some(sh) = st.shapes().iter().rev().find(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Ink { .. })) else {
        return vec![];
    };
    let deckcraft_model::ShapeKind::Ink { strokes } = &sh.kind else { return vec![] };
    strokes.iter().map(|stroke| stroke.points.iter().map(|p| p.2).collect()).collect()
}

#[test]
fn shape_three_d_format_and_rotation_round_trip() {
    use crate::cmd::three_d::Shape3d;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    let fx = |s: &Session| s.doc().unwrap().selected_shapes()[0].effects.clone().unwrap_or_default();
    // The old `bevel` key now writes real 3-D XML, so it is drawn and saved.
    s.execute("shape.effects", &json!({"bevel": "angle"})).unwrap();
    let e = fx(&s);
    assert_eq!(e.bevel.as_deref(), Some("angle"));
    assert!(e.raw3d.as_deref().is_some_and(|r| r.contains("bevelT") && r.contains("prst=\"angle\"")));
    s.execute(
        "shape.effects",
        &json!({"threeD": {"bevelTopW": 9, "bevelBottom": "circle", "depth": 20, "contour": 2, "material": "metal",
            "lighting": "harsh", "camera": "isometricTopUp", "rotX": 30, "rotY": -20, "z": 5, "bogus": 1}}),
    )
    .unwrap();
    // Unknown names and non-finite numbers are ignored.
    s.execute("shape.effects", &json!({"threeD": {"material": "gold", "depth": f64::NAN, "camera": 7}})).unwrap();
    let want = fx(&s).raw3d.map(|r| Shape3d::parse(&r)).unwrap();
    assert_eq!(want.top.as_ref().map(|b| (b.preset.as_str(), b.w, b.h)), Some(("angle", 9.0, 6.0)));
    assert_eq!(want.bottom.as_ref().map(|b| b.preset.as_str()), Some("circle"));
    assert_eq!((want.depth, want.contour, want.z), (20.0, 2.0, 5.0));
    assert_eq!((want.material.as_str(), want.light.as_str(), want.camera.as_str()), ("metal", "harsh", "isometricTopUp"));
    assert_eq!(want.rot, Some((30.0, 340.0, 0.0)));
    // PPTX save and reopen keeps every setting.
    let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap();
    s.execute("file.openBytes", &json!({"name": "d.pptx", "data": cmd::base64_encode(&bytes)})).unwrap();
    let back = s.doc().unwrap().doc.slides.iter().flat_map(|sl| sl.shapes.iter()).find_map(|sh| sh.effects.as_ref()?.raw3d.clone());
    assert_eq!(Shape3d::parse(&back.unwrap()), want);
}

#[test]
fn three_d_reset_and_flat_shapes_drop_the_xml() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    let fx = |s: &Session| s.doc().unwrap().selected_shapes()[0].effects.clone().unwrap_or_default();
    s.execute("shape.effects", &json!({"threeD": {"rotZ": 15, "depth": 4}})).unwrap();
    assert!(fx(&s).raw3d.is_some());
    s.execute("shape.effects", &json!({"threeD": {"reset": true}})).unwrap();
    assert_eq!((fx(&s).raw3d, fx(&s).bevel), (None, None));
    // Keeps colours it doesn't model.
    let raw = "<a:scene3d><a:camera prst=\"orthographicFront\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></a:scene3d><a:sp3d extrusionH=\"12700\"><a:extrusionClr><a:srgbClr val=\"FF0000\"/></a:extrusionClr></a:sp3d>";
    let mut s3 = cmd::three_d::Shape3d::parse(raw);
    s3.apply(&json!({"depth": 3}));
    assert!(s3.to_xml().unwrap().contains("<a:extrusionClr><a:srgbClr val=\"FF0000\"/></a:extrusionClr>"));
}

/// A presentation read off the UI thread enters the session through `file.adopt`: journaled like
/// `file.open`, and replayable from the journal without the staged copy.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn background_loads_are_adopted_through_a_command() {
    let mut src = Session::with_new();
    src.execute("slide.new", &json!({})).unwrap();
    let path = std::env::temp_dir().join(format!("deckcraft-adopt-{}.deckcraft", std::process::id()));
    let path = path.to_string_lossy().to_string();
    src.execute("file.saveAs", &json!({"path": path})).unwrap();

    let mut s = Session::new();
    let loaded = cmd::file::read_presentation_file(&path).unwrap();
    let token = s.stage_loaded(loaded);
    let r = s.execute("file.adopt", &json!({"path": path, "token": token})).unwrap();
    assert_eq!(r["slides"], 2, "{r}");
    assert_eq!(s.documents().len(), 1);
    assert_eq!(s.doc().unwrap().path.as_deref(), Some(path.as_str()));
    let (id, params) = s.journal.last().cloned().unwrap();
    assert_eq!(id, "file.adopt");
    // The token was used up; replaying the entry reads the file again.
    let mut replay = Session::new();
    replay.execute(&id, &params).unwrap();
    assert_eq!(replay.doc().unwrap().doc.slides.len(), 2);
    // A token staged for another path is not taken for this one.
    let other = s.stage_loaded(cmd::file::LoadedFile {
        path: "/elsewhere.pptx".into(),
        doc: Default::default(),
        format: Some(cmd::file::OpenedFileFormat::OpenXml),
        powerpoint_source_directory: None,
        damaged: Default::default(),
    });
    s.execute("file.adopt", &json!({"path": path, "token": other})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 2);
    assert!(s.execute("file.adopt", &json!({})).is_err());
    std::fs::remove_file(&path).ok();
}

#[test]
fn every_command_id_is_registered_once() {
    let mut seen = std::collections::HashSet::new();
    let dups: Vec<&str> = crate::command_specs().iter().map(|c| c.id).filter(|id| !seen.insert(*id)).collect();
    assert!(dups.is_empty(), "registered more than once: {dups:?}");
}

/// A deck whose ids are used up (a hostile file can arrive with next_id at the top of the
/// range) refuses to grow instead of handing out duplicate ids (#407).
#[test]
fn an_exhausted_id_space_refuses_growth() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).next_id = u32::MAX;
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("slide.new", &json!({})).is_err(), "a new slide is refused");
    assert!(s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 100, 50]})).is_err());
    assert!(s.execute("slide.duplicate", &json!({})).is_err());
    assert!(s.execute("edit.duplicate", &json!({})).is_err());
    assert!(s.execute("insert.smartArt", &json!({"kind": "blockList", "items": ["Plan", "Build"]})).is_err());
    assert!(s.execute("insert.textBox", &json!({"text": "Hi"})).is_err());
    // What the deck holds is untouched: same slides, same ids, no duplicates.
    let after = s.doc().unwrap().doc.clone();
    assert_eq!(after.slides.len(), before.slides.len());
    let mut ids = vec![];
    deckcraft_model::walk(&after.slides[0].shapes, &mut |sh, _| ids.push(sh.id.0));
    ids.push(after.slides[0].id.0);
    ids.push(after.next_id);
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "no id repeats");
}

#[test]
fn shape_ids_beyond_u32_are_rejected_not_wrapped() {
    let (mut s, a, b) = two_shapes();
    let wrap = |id: deckcraft_model::ShapeId| u64::from(id.0) + (1u64 << 32);
    let shapes_before = s.doc().unwrap().shapes().len();
    let r = s.execute("shape.connect", &json!({"from": wrap(a), "to": wrap(b)}));
    assert!(r.is_err(), "connect must reject ids beyond u32, got {r:?}");
    let r = s.execute("shape.sites", &json!({"id": wrap(a)}));
    assert!(r.is_err(), "sites must reject ids beyond u32, got {r:?}");
    let r = s.execute("shape.points", &json!({"id": wrap(a)}));
    assert!(r.is_err(), "points must reject ids beyond u32, got {r:?}");
    let r = s.execute("shape.movePoint", &json!({"id": wrap(a), "index": 0, "x": 1.0, "y": 1.0}));
    assert!(r.is_err_and(|e| e.to_string().contains("not a valid shape id")), "movePoint must reject ids beyond u32");
    assert_eq!(s.doc().unwrap().shapes().len(), shapes_before, "no connector was created");
    // In-range ids still work.
    assert!(s.execute("shape.sites", &json!({"id": a.0})).is_ok());
    assert!(s.execute("shape.connect", &json!({"from": a.0, "to": b.0})).is_ok());
}

#[test]
fn table_insert_below_or_right_of_a_huge_index_appends_at_the_end() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let r = s.execute("table.insertRowBelow", &json!({"id": id.0, "row": u64::MAX}));
    assert!(r.is_ok(), "insertRowBelow must clamp a huge row, got {r:?}");
    let t = table_of(&s, id);
    assert_eq!(t.n_rows(), 3);
    assert_eq!(t.cell(0, 0).unwrap().text.text(), "a", "the original rows keep their place");
    let r = s.execute("table.insertColumnRight", &json!({"id": id.0, "col": u64::MAX}));
    assert!(r.is_ok(), "insertColumnRight must clamp a huge col, got {r:?}");
    let t = table_of(&s, id);
    assert_eq!(t.n_cols(), 3);
    assert_eq!(t.cell(0, 1).unwrap().text.text(), "b", "the original columns keep their place");
}

#[test]
fn paragraph_commands_clamp_a_hostile_text_selection() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.select", &json!({"anchor": [0, 0], "caret": [u64::MAX, 0]})).unwrap();
    s.execute("text.selectParagraph", &json!({"at": [u64::MAX, 0]})).unwrap();
    s.execute("format.alignCenter", &json!({})).unwrap();
    s.execute("format.case", &json!({"mode": "upper"})).unwrap();
    s.execute("text.insert", &json!({"text": "A"})).unwrap();
    let t = s.doc().unwrap().selection.text.clone().unwrap();
    assert!(t.caret.0 < 1_000, "the caret stayed inside the body: {t:?}");
}

#[test]
fn paragraph_commands_clamp_a_direct_hostile_text_selection() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.select", &json!({"anchor": [0, 0], "caret": [u64::MAX, 0]})).unwrap();
    s.execute("format.alignCenter", &json!({})).unwrap();
    s.execute("format.case", &json!({"mode": "upper"})).unwrap();
    let body = s.doc().unwrap().shape(deckcraft_model::ShapeId(title)).unwrap().text.as_ref().unwrap();
    assert_eq!(body.paragraphs[0].props.align, Some(deckcraft_model::text::Align::Center));
}

#[test]
fn table_row_col_commands_reject_an_invalid_index() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"], ["e", "f"]]));
    for (cmd, key) in [
        ("table.deleteRow", "row"),
        ("table.deleteColumn", "col"),
        ("table.insertRowAbove", "row"),
        ("table.insertColumnLeft", "col"),
        ("table.split", "row"),
    ] {
        for bad in [json!(-1), json!(1.5), json!("1")] {
            let r = s.execute(cmd, &json!({"id": id.0, key: bad}));
            assert!(r.is_err(), "{cmd} {key}={bad} should be rejected, got {r:?}");
            let t = table_of(&s, id);
            assert_eq!((t.n_rows(), t.n_cols()), (3, 2), "{cmd} {key}={bad} must leave the table unchanged");
        }
    }
}

#[test]
fn table_cell_commands_reject_an_invalid_cell_and_name_the_registered_command() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"], ["e", "f"]]));
    s.execute("table.selectCells", &json!({"id": id.0, "from": [0, 0], "to": [1, 1]})).unwrap();
    for (cmd, params) in [
        ("table.split", json!({"id": id.0, "cell": [-1, 0]})),
        ("table.merge", json!({"id": id.0, "from": [-1, 0], "to": [1, 1]})),
        ("table.merge", json!({"id": id.0, "from": [0, 0], "to": "x"})),
        ("table.rowHeight", json!({"id": id.0, "row": -1, "height": 50.0})),
        ("table.rowHeight", json!({"id": id.0, "row": 1.5, "height": 50.0})),
        ("table.columnWidth", json!({"id": id.0, "col": -1, "width": 50.0})),
        ("table.columnWidth", json!({"id": id.0, "col": "1", "width": 50.0, "keepTotal": true})),
    ] {
        let before = table_of(&s, id);
        let (rows, cols) = (before.rows.iter().map(|r| r.height).collect::<Vec<_>>(), before.cols.clone());
        let r = s.execute(cmd, &params);
        assert!(r.is_err(), "{cmd} {params} should be rejected, got {r:?}");
        let t = table_of(&s, id);
        assert_eq!((t.n_rows(), t.n_cols()), (3, 2), "{cmd} {params} must leave the table unchanged");
        assert_eq!(t.rows.iter().map(|r| r.height).collect::<Vec<_>>(), rows, "{cmd} {params} must not change row heights");
        assert_eq!(t.cols, cols, "{cmd} {params} must not change column widths");
    }
    let e = s.execute("table.deleteRow", &json!({"id": id.0, "row": -1})).unwrap_err().to_string();
    assert!(e.contains("table.deleteRow"), "error should name the registered command: {e}");
    let e = s.execute("table.insertColumnLeft", &json!({"id": id.0, "col": -1})).unwrap_err().to_string();
    assert!(e.contains("table.insertColumnLeft"), "error should name the registered command: {e}");
}

/// #2260 (the follow-up #1189's review named): a resize of a row or column the table doesn't
/// have is an error, and leaves the presentation and the undo and redo history as they were.
#[test]
fn table_resize_rejects_a_row_or_column_past_the_table() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    // A row height undone, so there is a redo step for the rejected resizes to keep.
    s.execute("table.rowHeight", &json!({"id": id.0, "row": 0, "height": 30.0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    for (cmd, params) in [
        ("table.rowHeight", json!({"id": id.0, "row": 2, "height": 50.0})),
        ("table.rowHeight", json!({"id": id.0, "row": 99, "height": 50.0})),
        ("table.columnWidth", json!({"id": id.0, "col": 2, "width": 50.0})),
        ("table.columnWidth", json!({"id": id.0, "col": 99, "width": 50.0})),
        ("table.columnWidth", json!({"id": id.0, "col": 99, "width": 50.0, "keepTotal": true})),
        ("table.columnWidth", json!({"id": id.0, "col": u64::MAX, "width": 50.0, "keepTotal": true})),
    ] {
        let doc = s.doc().unwrap().doc.clone();
        let (undo, redo) = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
        let e = s.execute(cmd, &params).expect_err(&format!("{cmd} {params} should be rejected"));
        assert!(e.to_string().contains(cmd), "the error should name {cmd}: {e}");
        let key = if params.get("row").is_some() { "row" } else { "col" };
        assert!(e.to_string().contains(&format!("`{key}`")), "the error should name the explicit parameter: {e}");
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "{cmd} {params} must leave the presentation unchanged");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} {params} must not add an undo step");
        assert_eq!(s.doc().unwrap().history.redo.len(), redo, "{cmd} {params} must keep the redo step");
    }
    // The history behaves as if they never ran: redo still brings back the row height.
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(table_of(&s, id).rows.first().map(|r| r.height), Some(30.0), "the redo step is still the row height");
}

#[test]
fn table_resize_names_the_source_of_an_out_of_range_implicit_index() {
    let mut s = session();
    // Out-of-range implicit indices are diagnosed only for the table that owns the range.
    let target = table_at(&mut s, &[100.0], json!([["e"]]));
    let check = |s: &mut Session, row_error: &str, column_error: &str| {
        let before = s.doc().unwrap();
        let doc = before.doc.clone();
        let history = (before.history.undo.len(), before.history.redo.len());
        for (cmd, params, expected) in [
            ("table.rowHeight", json!({"id": target.0, "height": 50.0}), row_error),
            ("table.columnWidth", json!({"id": target.0, "width": 50.0}), column_error),
        ] {
            let err = s.execute(cmd, &params).unwrap_err().to_string();
            assert!(err.contains(expected), "{cmd}: {err}");
            let after = s.doc().unwrap();
            assert!(std::sync::Arc::ptr_eq(&after.doc, &doc), "{cmd} must leave the presentation unchanged");
            assert_eq!((after.history.undo.len(), after.history.redo.len()), history);
        }
    };

    s.execute("table.selectCells", &json!({"id": target.0, "from": [1, 1]})).unwrap();
    check(&mut s, "the selected cell's row 1 is out of range", "the selected cell's column 1 is out of range");

    s.execute("edit.deselect", &json!({})).unwrap();
    // A table without rows or columns has no index zero to fall back to.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let deckcraft_model::ShapeKind::Table(table) = &mut slide.shape_mut(target).unwrap().kind else { panic!("not a table") };
    table.rows.clear();
    table.cols.clear();
    check(&mut s, "the default row 0 is out of range", "the default column 0 is out of range");
}

#[test]
fn table_resize_in_range_still_works() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("table.rowHeight", &json!({"id": id.0, "row": 1, "height": 50.0})).unwrap();
    s.execute("table.columnWidth", &json!({"id": id.0, "col": 1, "width": 150.0})).unwrap();
    let t = table_of(&s, id);
    assert_eq!(t.rows.get(1).map(|r| r.height), Some(50.0));
    assert_eq!(t.cols, vec![100.0, 150.0]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "one undo step each");
}

/// Slides imported from an outline join the section of the slide they follow, like `slide.new`.
#[test]
fn slides_from_outline_join_the_section_of_the_slide_they_follow() {
    for markdown in [false, true] {
        let mut s = session();
        s.execute("slide.new", &json!({"title": "A"})).unwrap();
        s.execute("section.add", &json!({"name": "B", "at": 1})).unwrap();
        let text = if markdown { "# Imported\n- bullet" } else { "Imported\n\tbullet" };
        s.execute("slide.fromOutline", &json!({"text": text, "markdown": markdown})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let orphans: Vec<_> = doc.slides.iter().map(|x| x.id).filter(|id| doc.section_of(*id).is_none()).collect();
        assert!(orphans.is_empty(), "markdown={markdown}: slides in no section: {orphans:?}; sections {:?}", doc.sections);
        let order: Vec<_> = doc.sections.iter().flat_map(|x| x.slides.iter().copied()).collect();
        let slides: Vec<_> = doc.slides.iter().map(|x| x.id).collect();
        assert_eq!(order, slides, "markdown={markdown}: sections follow the slide order");
    }
}

#[test]
fn opening_a_pptx_with_an_unreadable_slide_says_so() {
    use std::io::{Cursor, Read, Write};
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.len(), 2);
    let good = deckcraft_pptx::export(s.doc().unwrap().doc.as_ref()).unwrap();
    let mut zin = zip::ZipArchive::new(Cursor::new(good.clone())).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for i in 0..zin.len() {
        let mut f = zin.by_index(i).unwrap();
        let mut d = vec![];
        f.read_to_end(&mut d).unwrap();
        if f.name() == "ppt/slides/slide2.xml" {
            d = b"<p:sld".to_vec();
        }
        out.start_file(f.name(), o).unwrap();
        out.write_all(&d).unwrap();
    }
    let broken = out.finish().unwrap().into_inner();

    let mut t = session();
    let r = t.execute("file.openBytes", &json!({"name": "Broken.pptx", "data": cmd::base64_encode(&broken)})).unwrap();
    assert_eq!(r["lostSlides"], json!(["ppt/slides/slide2.xml"]), "{r}");
    assert_eq!(t.doc().unwrap().doc.slides.len(), 1);
    assert!(t.doc().unwrap().title.ends_with("(Repaired)"), "{}", t.doc().unwrap().title);
    assert!(t.ui_requests.iter().any(|u| matches!(u, crate::UiRequest::Message { text } if text.contains("1 slide in this file couldn't be read"))));
    // A good file reports nothing.
    let mut u = session();
    let r = u.execute("file.openBytes", &json!({"name": "Fine.pptx", "data": cmd::base64_encode(&good)})).unwrap();
    assert_eq!(r["lostSlides"], json!([]), "{r}");
    assert!(u.ui_requests.is_empty());
}

/// A file with absurd effect sizes opens with them capped at what Format Shape allows: drawn as
/// they were, a glow of 10^18 pt made the renderer ask for 34 GB and abort.
#[test]
fn opening_a_file_caps_absurd_effect_sizes() {
    use deckcraft_model::style::{Glow, Reflection};
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Glow"})).unwrap();
    s.execute("shape.effects", &json!({"shadow": "outer", "reflection": "tight", "softEdges": 4, "glow": {"radius": 8}})).unwrap();
    s.execute("insert.table", &json!({"rows": 1, "cols": 1, "rect": [400, 300, 100, 40]})).unwrap();
    let huge = 1e18;
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).unwrap();
        for sh in list.iter_mut() {
            if let Some(e) = sh.effects.as_mut() {
                e.glow.as_mut().unwrap().radius = huge;
                e.soft_edge = Some(f64::NAN);
                let sw = e.outer_shadow.as_mut().unwrap();
                (sw.blur, sw.dist, sw.sx) = (huge, huge, huge);
                *e.reflection.as_mut().unwrap() =
                    Reflection { blur: huge, start_alpha: 0.5, end_alpha: 0.0, end_pos: 0.5, dist: huge, ..Default::default() };
            }
            let glow = Some(Glow { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::BLACK), radius: huge });
            let runs: Vec<&mut deckcraft_model::text::Run> = match &mut sh.kind {
                deckcraft_model::ShapeKind::Table(t) => t
                    .rows
                    .iter_mut()
                    .flat_map(|r| r.cells.iter_mut())
                    .flat_map(|c| c.text.paragraphs.iter_mut())
                    .flat_map(|p| p.runs.iter_mut())
                    .collect(),
                _ => sh.text.iter_mut().flat_map(|t| t.paragraphs.iter_mut()).flat_map(|p| p.runs.iter_mut()).collect(),
            };
            for r in runs {
                r.props.glow = glow.clone();
            }
        }
        // Inherited styles too: the deck default, a master's body style, a text box's own list
        // style, and the theme's effect styles that shape styles point at.
        let level = deckcraft_model::text::LevelStyle {
            run: deckcraft_model::text::RunProps {
                glow: Some(Glow { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::BLACK), radius: huge }),
                ..Default::default()
            },
            ..Default::default()
        };
        doc.default_text_style.set(0, level.clone());
        let m = std::sync::Arc::make_mut(&mut doc.masters[0]);
        m.body_style.set(0, level.clone());
        if let Some(fx) = m.theme.format.effects.first_mut() {
            fx.glow = Some(Glow { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::BLACK), radius: huge });
        }
        let list = crate::shapes_mut(doc, sel).unwrap();
        if let Some(t) = list.iter_mut().find_map(|sh| sh.text.as_mut()) {
            t.list_style.set(0, level);
        }
        Ok(())
    })
    .unwrap();
    for format in ["deckcraft", "pptx"] {
        let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, format).unwrap();
        let mut t = Session::new();
        t.execute("file.openBytes", &json!({"name": format!("fx.{format}"), "data": cmd::base64_encode(&bytes)})).unwrap();
        let st = t.doc().unwrap();
        let slide = st.doc.slides.last().unwrap();
        let mut glows = vec![];
        deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
            if let Some(e) = &sh.effects {
                glows.extend(e.glow.as_ref().map(|g| g.radius));
                assert!(e.soft_edge.is_none_or(|v| (0.0..=100.0).contains(&v)), "{format}: {:?}", e.soft_edge);
                if let Some(sw) = &e.outer_shadow {
                    assert!(sw.blur <= 200.0 && sw.dist <= 200.0 && sw.sx <= 10.0, "{format}: {sw:?}");
                }
                if let Some(r) = &e.reflection {
                    assert!(r.blur <= 100.0 && r.dist <= 100.0, "{format}: {r:?}");
                }
            }
            for p in sh.text.iter().flat_map(|t| t.paragraphs.iter()) {
                glows.extend(p.runs.iter().filter_map(|r| r.props.glow.as_ref().map(|g| g.radius)));
            }
            if let deckcraft_model::ShapeKind::Table(tb) = &sh.kind {
                let cells = tb.rows.iter().flat_map(|r| r.cells.iter()).flat_map(|c| c.text.paragraphs.iter());
                glows.extend(cells.flat_map(|p| p.runs.iter()).filter_map(|r| r.props.glow.as_ref().map(|g| g.radius)));
            }
        });
        let inherited = |ls: &deckcraft_model::text::ListStyle| {
            ls.levels.iter().flatten().filter_map(|l| l.run.glow.as_ref().map(|g| g.radius)).collect::<Vec<_>>()
        };
        glows.extend(inherited(&st.doc.default_text_style));
        let m = &st.doc.masters[0];
        for ls in [&m.title_style, &m.body_style, &m.other_style] {
            glows.extend(inherited(ls));
        }
        glows.extend(m.theme.format.effects.iter().filter_map(|e| e.glow.as_ref().map(|g| g.radius)));
        deckcraft_model::walk(&slide.shapes, &mut |sh, _| glows.extend(sh.text.iter().flat_map(|t| inherited(&t.list_style))));
        assert!(!glows.is_empty(), "{format}: the glows were kept");
        assert!(glows.iter().all(|g| (0.0..=150.0).contains(g)), "{format}: {glows:?}");
        // Capped, the slide renders (checked last: uncapped, this is what ran out of memory).
        let i = st.doc.slides.len() - 1;
        t.execute("file.render", &json!({"slide": i, "scale": 0.1})).unwrap();
    }
}

/// A .deckcraft file whose shapes repeat an id (groups included) opens with fresh ids for the
/// repeats: the deck passes `validate`, the first shape keeps its id and none is lost.
#[test]
fn opening_a_file_gives_repeated_shape_ids_fresh_ones() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    for x in [0, 100, 200, 300] {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 50, 80, 80]})).unwrap();
    }
    s.execute("edit.selectAll", &json!({})).unwrap();
    s.execute("arrange.group", &json!({})).unwrap();
    s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [400, 300, 80, 80]})).unwrap();
    let first = s.doc().unwrap().shapes()[0].id;
    // Every shape, the group's children too, takes the group's id.
    s.edit(|doc, sel| {
        fn all(shapes: &mut [deckcraft_model::Shape], id: deckcraft_model::ShapeId) {
            for sh in shapes {
                sh.id = id;
                if let deckcraft_model::ShapeKind::Group { children, .. } = &mut sh.kind {
                    all(children, id);
                }
            }
        }
        all(crate::shapes_mut(doc, sel).unwrap(), first);
        Ok(())
    })
    .unwrap();
    assert!(!s.doc().unwrap().doc.validate().is_empty(), "the deck repeats ids");
    let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, "deckcraft").unwrap();
    let mut t = Session::new();
    t.execute("file.openBytes", &json!({"name": "dup.deckcraft", "data": cmd::base64_encode(&bytes)})).unwrap();
    let st = t.doc().unwrap();
    assert_eq!(st.doc.validate(), Vec::<String>::new());
    let slide = st.doc.slides.last().unwrap();
    let mut ids = vec![];
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| ids.push(sh.id));
    assert_eq!(ids.len(), 6, "the group, its four children and the ellipse");
    assert_eq!(ids[0], first, "the first shape keeps its id");
    assert!(ids.iter().all(|id| id.0 <= st.doc.next_id), "new ids come from the deck's counter");
    // Each shape can be selected by its own id now.
    let last = *ids.last().unwrap();
    t.execute("slide.go", &json!({"index": st.doc.slides.len() - 1})).unwrap();
    t.execute("selection.select", &json!({"id": last.0})).unwrap();
    assert_eq!(t.doc().unwrap().selected_shapes()[0].id, last);
}

#[test]
fn change_case_spans_formatting_runs() {
    let setup = |text: &str, bold_to: usize| {
        let mut s = session();
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 420.0, 160.0], "text": text})).unwrap();
        let id = r["id"].as_u64().unwrap() as u32;
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.execute("text.select", &json!({"anchor": [0, 0], "caret": [0, bold_to]})).unwrap();
        s.execute("format.bold", &json!({"on": true})).unwrap();
        (s, id)
    };
    let text_of = |s: &Session, id: u32| s.doc().unwrap().shape(deckcraft_model::ShapeId(id)).unwrap().text.clone().unwrap();
    for (mode, input, want) in [("title", "hello world", "Hello World"), ("sentence", "hello world. bye", "Hello world. Bye")] {
        // Text range.
        let (mut s, id) = setup(input, 3);
        let n = input.chars().count();
        s.execute("text.select", &json!({"anchor": [0, 0], "caret": [0, n]})).unwrap();
        s.execute("format.case", &json!({"mode": mode})).unwrap();
        assert_eq!(text_of(&s, id).text(), want, "{mode} range");
        // Whole shape.
        let (mut s, id) = setup(input, 3);
        s.execute("text.exit", &json!({})).unwrap();
        s.execute("format.case", &json!({"mode": mode})).unwrap();
        assert_eq!(text_of(&s, id).text(), want, "{mode} shape");
        assert_eq!(text_of(&s, id).paragraphs[0].runs[0].props.bold, Some(true));
    }
    // A length-changing mapping keeps each piece in its own run.
    let (mut s, id) = setup("straße", 4);
    s.execute("text.select", &json!({"anchor": [0, 0], "caret": [0, 6]})).unwrap();
    s.execute("format.case", &json!({"mode": "upper"})).unwrap();
    let body = text_of(&s, id);
    assert_eq!(body.text(), "STRASSE");
    assert_eq!(body.paragraphs[0].runs[0].text, "STRA");
    assert_eq!(body.paragraphs[0].runs[0].props.bold, Some(true));
}

#[test]
fn flipping_a_rotated_shape_mirrors_its_outline() {
    let corners = |s: &Session, id: deckcraft_model::ShapeId| {
        let x = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
        let a = x.affine();
        [(0.0, 0.0), (x.w, 0.0), (x.w, x.h), (0.0, x.h)].map(|(px, py)| {
            let p = a * deckcraft_geom::Point::new(px, py);
            ((p.x * 100.0).round() as i64, (p.y * 100.0).round() as i64)
        })
    };
    let sorted = |mut c: [(i64, i64); 4]| {
        c.sort_unstable();
        c
    };
    for (cmd, horizontal) in [("arrange.flipHorizontal", true), ("arrange.flipVertical", false)] {
        let mut s = session();
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 50]})).unwrap();
        let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
        s.execute("shape.rotate", &json!({"deg": 30})).unwrap();
        let before = corners(&s, id);
        // Mirror about the box's centre line (centre is 200, 125).
        let mirrored = before.map(|(x, y)| if horizontal { (40000 - x, y) } else { (x, 25000 - y) });
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(sorted(corners(&s, id)), sorted(mirrored), "{cmd} of a 30° rotated rectangle is not its mirror image");
        let rot = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap().rot;
        assert!((rot - 330.0).abs() < 1e-9, "{cmd} negates the rotation, got {rot}");
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(sorted(corners(&s, id)), sorted(before), "{cmd} twice restores the outline");
    }
}

#[test]
fn shape_geometry_commands_limit_size_and_position() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "moon", "rect": [100, 100, 200, 100]})).unwrap();
    let xfrm = |s: &Session| s.doc().unwrap().selected_shapes()[0].xfrm.unwrap();
    let within = |s: &Session| {
        let x = xfrm(s);
        [x.w, x.h].iter().all(|v| v.is_finite() && (0.0..=15_840.0).contains(v)) && [x.x, x.y].iter().all(|v| v.is_finite() && v.abs() <= 100_000.0)
    };
    s.execute("shape.setBounds", &json!({"x": 1e100, "y": -1e100, "w": 100000, "h": 1e100})).unwrap();
    let x = xfrm(&s);
    assert!(within(&s), "setBounds stored {x:?}");
    s.execute("shape.resize", &json!({"w": 10, "h": 10})).unwrap();
    s.execute("shape.resize", &json!({"h": 1e100})).unwrap();
    let x = xfrm(&s);
    assert!(within(&s), "resize stored {x:?}");
    s.execute("shape.resize", &json!({"h": 1e100, "lockAspect": true})).unwrap();
    let x = xfrm(&s);
    assert!(within(&s), "locked resize stored {x:?}");
    s.execute("shape.move", &json!({"x": 1e100, "y": -1e100})).unwrap();
    let x = xfrm(&s);
    assert!(within(&s), "move stored {x:?}");
    // A move that overflows to infinity lands on the limit, not back at 0.
    s.execute("shape.move", &json!({"x": 1e308, "dx": 1e308})).unwrap();
    assert_eq!(xfrm(&s).x, 100_000.0);
    // A rotated shape resizes about its centre and still stays inside the limit.
    s.execute("shape.setBounds", &json!({"x": 99_000, "y": 0, "w": 10, "h": 10})).unwrap();
    s.execute("shape.rotate", &json!({"deg": 45})).unwrap();
    s.execute("shape.resize", &json!({"w": 1e100})).unwrap();
    let x = xfrm(&s);
    assert!(within(&s), "rotated resize stored {x:?}");
}

/// Edit Points turns a preset into a freeform: one undo step, so Undo brings the preset back
/// (and leaves Edit Points), Redo the freeform; leaving Edit Points adds no step.
#[test]
fn edit_points_conversion_is_one_undo_step() {
    use deckcraft_model::Geom;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "star5", "rect": [100, 100, 200, 100]})).unwrap();
    let preset = |s: &Session| matches!(s.doc().unwrap().selected_shapes()[0].geom, Geom::Preset { .. });
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    assert!(!preset(&s), "Edit Points made a freeform");
    assert!(s.tool.editing_points(s.doc().unwrap()).is_some());
    s.execute("shape.editPoints", &json!({"on": false})).unwrap();
    // Leaving changed nothing, so the next undo is the conversion itself.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(preset(&s), "Undo brings the star back");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(!preset(&s), "Redo makes it a freeform again");
    // Undo while still editing points ends Edit Points: the star has no points to edit.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(preset(&s));
    assert!(s.tool.editing_points(s.doc().unwrap()).is_none());
    // A freeform needs no conversion: entering Edit Points again adds no undo step.
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("shape.editPoints", &json!({"on": false})).unwrap();
    s.execute("shape.editPoints", &json!({"on": true})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(preset(&s), "the only step was the conversion");
}

/// #1621: build overlapping objects with an ordinary quick style on the foreground shape.
fn no_fill_overlap(s: &mut Session, text: bool) -> (ShapeId, ShapeId) {
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let under = s
        .execute(
            if text { "insert.textBox" } else { "shape.insert" },
            &json!({"preset": "rect", "rect": [100, 300, 300, 60], "text": if text { "UNDERLYING TEXT" } else { "" }}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let over = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80, 270, 350, 140]})).unwrap()["id"].as_u64().unwrap();
    (ShapeId(under as u32), ShapeId(over as u32))
}

/// No Fill passes interior clicks through while preserving outline and actual-fill targets.
#[test]
fn no_fill_shape_allows_selecting_and_editing_underlying_text() {
    let mut s = session();
    let (under, over) = no_fill_overlap(&mut s, true);
    s.execute("shape.fill", &json!({"none": true})).unwrap();
    assert!(s.doc().unwrap().shape(over).unwrap().style.is_some(), "the ordinary quick style remains");
    s.execute("edit.deselect", &json!({})).unwrap();
    let p = deckcraft_geom::Point::new(200.0, 310.0);
    assert!(matches!(s.hit_test(p, 3.0), Some(tools::Hit::Shape { id, .. }) if id == under));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(tev(kind, p.x, p.y)).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.shapes, vec![under]);
    assert_eq!(text_sel(&s).unwrap().shape, under);
    // The transparent foreground also leaves an already-active text editor's caret alone.
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(tev(kind, p.x + 20.0, p.y)).unwrap();
    }
    assert_eq!(text_sel(&s).unwrap().shape, under);
    s.execute("edit.deselect", &json!({})).unwrap();
    // The rectangle's outline is still a target, and selecting it does not remove its style.
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(tev(kind, 80.0, 330.0)).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.shapes, vec![over]);
    assert!(s.doc().unwrap().shape(over).unwrap().style.is_some());
    // A real fill still catches clicks, even with 100% transparency (distinct from No Fill).
    for transparency in [0.0, 1.0] {
        s.execute("edit.select", &json!({"ids": [over.0]})).unwrap();
        s.execute("shape.fill", &json!({"color": "#336699", "transparency": transparency})).unwrap();
        s.execute("edit.deselect", &json!({})).unwrap();
        assert!(matches!(s.hit_test(p, 3.0), Some(tools::Hit::Shape { id, .. }) if id == over));
    }
}

/// Rotation and pointer tolerance must preserve both pass-through interiors and outline hits.
#[test]
fn no_fill_shape_hit_testing_respects_rotation_and_pointer_tolerance() {
    let mut s = session();
    let (under, over) = no_fill_overlap(&mut s, false);
    s.execute("shape.fill", &json!({"none": true})).unwrap();
    s.execute("shape.rotate", &json!({"deg": 30})).unwrap();
    let x = s.doc().unwrap().shape(over).unwrap().xfrm.unwrap();
    let p = x.affine() * deckcraft_geom::Point::new(x.w / 2.0, x.h / 2.0);
    let edge = x.affine() * deckcraft_geom::Point::new(0.0, x.h / 4.0);
    for tol in [0.5, 3.0, 8.0] {
        s.execute("edit.deselect", &json!({})).unwrap();
        assert!(matches!(s.hit_test(p, tol), Some(tools::Hit::Shape { id, .. }) if id == under));
        assert!(matches!(s.hit_test(edge, tol), Some(tools::Hit::Shape { id, .. }) if id == over));
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(PointerEvent { tol, ..tev(kind, p.x, p.y) }).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.shapes, vec![under]);
    }
}

/// Style, theme and absent fills follow rendering, with explicit fill taking precedence.
#[test]
fn no_fill_hit_testing_resolves_style_and_theme_fills() {
    use std::sync::Arc;
    for source in ["style", "theme", "absent"] {
        let mut s = session();
        let (under, over) = no_fill_overlap(&mut s, true);
        {
            let st = s.doc_mut().unwrap();
            let doc = Arc::make_mut(&mut st.doc);
            if source == "theme" {
                Arc::make_mut(&mut doc.masters[0]).theme.format.fills[0] = model::Fill::None;
            }
            let sh = Arc::make_mut(&mut doc.slides[st.selection.slide]).shapes.iter_mut().find(|sh| sh.id == over).unwrap();
            assert!(sh.fill.is_none(), "the shape has no explicit fill override");
            if source == "absent" {
                sh.style = None;
            } else {
                sh.style.as_mut().unwrap().fill_ref.0 = if source == "style" { 0 } else { 1 };
            }
        }
        s.execute("edit.deselect", &json!({})).unwrap();
        let p = deckcraft_geom::Point::new(200.0, 310.0);
        assert!(matches!(s.hit_test(p, 3.0), Some(tools::Hit::Shape { id, .. }) if id == under), "{source}");
        // An explicit fill takes precedence over the no-fill style/theme.
        s.execute("edit.select", &json!({"ids": [over.0]})).unwrap();
        s.execute("shape.fill", &json!({"color": "#336699"})).unwrap();
        s.execute("edit.deselect", &json!({})).unwrap();
        assert!(matches!(s.hit_test(p, 3.0), Some(tools::Hit::Shape { id, .. }) if id == over), "{source}");
    }
}

/// Text on a foreground No Fill shape retains its selection and editing target.
#[test]
fn no_fill_text_shapes_keep_their_interior_text_target() {
    let mut s = session();
    let (_, over) = no_fill_overlap(&mut s, true);
    s.execute("text.set", &json!({"id": over.0, "text": "FOREGROUND TEXT"})).unwrap();
    s.execute("shape.fill", &json!({"none": true})).unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    let p = deckcraft_geom::Point::new(200.0, 310.0);
    assert!(matches!(s.hit_test(p, 3.0), Some(tools::Hit::Shape { id, text: true }) if id == over));
    s.pointer(tev(PointerKind::DoubleClick, p.x, p.y)).unwrap();
    assert_eq!(text_sel(&s).unwrap().shape, over);
}

/// A locked No Fill shape remains selectable on its outline, but dragging cannot move it.
#[test]
fn no_fill_locked_shape_keeps_outline_selection_without_moving() {
    let mut s = session();
    let (under, over) = no_fill_overlap(&mut s, true);
    s.execute("shape.fill", &json!({"none": true})).unwrap();
    s.execute("shape.lock", &json!({"locked": true})).unwrap();
    let before = s.doc().unwrap().shape(over).unwrap().xfrm;
    s.execute("edit.deselect", &json!({})).unwrap();
    let inside = deckcraft_geom::Point::new(200.0, 310.0);
    assert!(matches!(s.hit_test(inside, 3.0), Some(tools::Hit::Shape { id, .. }) if id == under));
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(tev(kind, inside.x, inside.y)).unwrap();
    }
    assert_eq!(text_sel(&s).unwrap().shape, under);
    s.execute("edit.deselect", &json!({})).unwrap();
    let edge = deckcraft_geom::Point::new(80.0, 330.0);
    assert!(matches!(s.hit_test(edge, 3.0), Some(tools::Hit::Shape { id, .. }) if id == over));
    s.pointer(tev(PointerKind::Down, edge.x, edge.y)).unwrap();
    s.pointer(tev(PointerKind::Drag, edge.x + 40.0, edge.y + 20.0)).unwrap();
    s.pointer(tev(PointerKind::Up, edge.x + 40.0, edge.y + 20.0)).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.selection.shapes, vec![over]);
    assert_eq!(st.shape(over).unwrap().xfrm, before);
    assert!(st.shape(over).unwrap().locked);
}

/// Removing both fill and outline leaves the empty interior transparent to clicks, locked or not.
#[test]
fn no_fill_shape_without_text_or_outline_passes_interior_clicks() {
    for locked in [false, true] {
        let mut s = session();
        let (under, _) = no_fill_overlap(&mut s, false);
        s.execute("shape.fill", &json!({"none": true})).unwrap();
        s.execute("shape.line", &json!({"none": true})).unwrap();
        s.execute("shape.lock", &json!({"locked": locked})).unwrap();
        s.execute("edit.deselect", &json!({})).unwrap();
        let p = deckcraft_geom::Point::new(200.0, 310.0);
        assert!(matches!(s.hit_test(p, 3.0), Some(tools::Hit::Shape { id, .. }) if id == under));
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(tev(kind, p.x, p.y)).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.shapes, vec![under]);
    }
}

/// #931: while the text of a placeholder is being edited, a shape in front of it still takes a
/// click (as in PowerPoint); a click on the text where nothing is in front still moves the caret.
#[test]
fn a_shape_in_front_of_edited_text_takes_the_click() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "titleAndContent"})).unwrap();
    let square = s.execute("shape.insert", &json!({"preset": "rect", "rect": [380, 260, 200, 120]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    let ev = |kind, x: f64, y: f64| tools::PointerEvent { kind, x, y, mods: Default::default(), tol: 4.0, pressure: None };
    let click = |s: &mut Session, x: f64, y: f64| {
        s.pointer(ev(tools::PointerKind::Down, x, y)).unwrap();
        s.pointer(ev(tools::PointerKind::Up, x, y)).unwrap();
    };
    // The content placeholder's edge: its (empty) text is now being edited.
    click(&mut s, 66.0, 300.0);
    let body = s.doc().unwrap().selection.text.as_ref().map(|t| t.shape).expect("editing the content placeholder");
    assert_ne!(body.0 as u64, square);
    // A click on the text away from the square keeps editing it.
    click(&mut s, 200.0, 300.0);
    assert_eq!(s.doc().unwrap().selection.text.as_ref().map(|t| t.shape), Some(body));
    // A click on the square, in front of the text, selects the square.
    click(&mut s, 480.0, 320.0);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.shapes.iter().map(|id| id.0 as u64).collect::<Vec<_>>(), vec![square]);
    assert!(st.selection.text.as_ref().is_none_or(|t| t.shape.0 as u64 == square), "{:?}", st.selection.text);

    // A shape over the edited box's edge takes the click there too: the edge would otherwise drag
    // the box.
    let edge = {
        let st = s.doc().unwrap();
        let x = cmd::xfrm_of(&st.doc, &st.selection, st.shape(body).unwrap());
        (x.x, x.y + x.h / 2.0)
    };
    let corner =
        s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [edge.0 - 10.0, edge.1 - 10.0, 20, 20]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.deselect", &json!({})).unwrap();
    s.execute("text.edit", &json!({"id": body.0})).unwrap();
    // On the box's left edge, inside the band that drags it, clear of its middle handle (handles
    // stay on top, as in PowerPoint).
    click(&mut s, edge.0 + 1.0, edge.1 - 9.0);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.shapes.iter().map(|id| id.0 as u64).collect::<Vec<_>>(), vec![corner], "{:?}", st.selection);

    // Text inside a group: a member in front of it takes the click instead of the caret.
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let tb =
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 150], "text": "Grouped text"})).unwrap()["id"].as_u64().unwrap();
    let cover = s.execute("shape.insert", &json!({"preset": "rect", "rect": [200, 150, 60, 40]})).unwrap()["id"].as_u64().unwrap();
    s.execute("arrange.group", &json!({"ids": [tb, cover]})).unwrap();
    s.execute("text.edit", &json!({"id": tb})).unwrap();
    assert_eq!(s.doc().unwrap().selection.text.as_ref().map(|t| t.shape.0 as u64), Some(tb));
    click(&mut s, 230.0, 170.0);
    let st = s.doc().unwrap();
    assert!(st.selection.text.as_ref().is_none_or(|t| t.shape.0 as u64 != tb), "the click on the member in front left the text: {:?}", st.selection);
}

/// A host's save confirmation marks the document saved as it was when posted; until then (or if
/// it never comes) the document stays dirty, and later edits keep it dirty.
#[test]
fn confirm_saved_marks_only_the_posted_snapshot() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let uid = s.doc().unwrap().uid;
    let snapshot = s.doc().unwrap().doc.clone();
    assert!(s.doc().unwrap().is_dirty(), "unconfirmed: still dirty");
    // Another presentation opens and becomes active before the confirmation arrives.
    s.add_document(DocState::new(deckcraft_model::Presentation::default(), None, "Other".into()));
    assert!(s.confirm_saved(uid, snapshot.clone(), 1));
    assert!(!s.documents()[0].is_dirty(), "the saved presentation is clean, not the active one");
    s.set_active(0);
    s.execute("slide.new", &json!({})).unwrap();
    assert!(s.confirm_saved(uid, snapshot, 2));
    assert!(s.doc().unwrap().is_dirty(), "edits after the posted save stay unsaved");
    assert!(!s.confirm_saved(u64::MAX, s.doc().unwrap().doc.clone(), 3), "a closed document confirms nothing");
}

/// Confirmations can arrive out of order: a late answer to an older save must not replace the
/// newer saved state, and a repeated answer does nothing.
#[test]
fn a_late_older_confirmation_does_not_replace_a_newer_saved_state() {
    let mut s = session();
    let uid = s.doc().unwrap().uid;
    let first = s.doc().unwrap().doc.clone();
    s.execute("slide.new", &json!({})).unwrap();
    let second = s.doc().unwrap().doc.clone();
    s.execute("slide.new", &json!({})).unwrap();
    let third = s.doc().unwrap().doc.clone();

    // The newer save (request 2) is confirmed first, then the older one (1) arrives late.
    assert!(s.set_saved_path(uid, "deck.deckcraft".into()));
    assert!(s.confirm_saved(uid, second.clone(), 2));
    assert!(!s.confirm_saved(uid, first, 1), "an older confirmation is refused");
    let doc = s.doc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&doc.saved_doc, &second), "the newer saved state stays");
    assert_eq!(doc.path.as_deref(), Some("deck.deckcraft"), "the path is what the save went to, not changed by a confirmation");
    assert!(doc.is_dirty(), "the edit after the newer save is unsaved");

    assert!(!s.confirm_saved(uid, second, 2), "the same save confirmed twice applies once");
    assert!(s.confirm_saved(uid, third.clone(), 3));
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().saved_doc, &third));
    assert!(!s.doc().unwrap().is_dirty());
}

/// A confirmation names the document it is for, by its session identity. It marks that document
/// saved and leaves every other open document dirty, whichever is active.
#[test]
fn a_confirmation_marks_only_the_document_it_names() {
    let mut s = session();
    let first = s.doc().unwrap().uid;
    s.add_document(DocState::new(deckcraft_model::Presentation::default(), None, "Second".into()));
    let second = s.doc().unwrap().uid;
    s.execute("slide.new", &json!({})).unwrap();
    let posted = s.doc().unwrap().doc.clone();
    s.set_active(0);
    s.execute("slide.new", &json!({})).unwrap();
    assert!(s.documents().iter().all(|d| d.is_dirty()), "both are edited");

    assert!(s.confirm_saved(second, posted, 1));
    let [a, b] = s.documents() else { panic!("two documents") };
    assert_eq!((a.uid, b.uid), (first, second));
    assert!(a.is_dirty(), "the active document was not the one saved, and stays unsaved");
    assert!(!b.is_dirty(), "the document the save came from is saved");
}

/// A save of a document that has since been closed confirms nothing. A document reopened from the
/// same content is a new document: the old confirmation does not clean it.
#[test]
fn a_closed_documents_confirmation_does_not_reach_its_reopened_twin() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    let old = s.doc().unwrap().uid;
    let snapshot = s.doc().unwrap().doc.clone();
    let content = snapshot.as_ref().clone();
    s.close_document(0);
    assert!(s.documents().is_empty(), "the presentation is closed");
    assert!(!s.confirm_saved(old, snapshot.clone(), 1), "a closed document's confirmation applies to nothing");

    s.add_document(DocState::new(content, None, "Reopened".into()));
    let reopened = s.doc().unwrap().uid;
    assert_ne!(old, reopened, "a reopened file is a new document");
    s.execute("slide.new", &json!({})).unwrap();
    assert!(s.doc().unwrap().is_dirty());
    assert!(!s.confirm_saved(old, snapshot, 2), "the old save does not confirm the new document");
    assert!(s.doc().unwrap().is_dirty(), "the reopened document stays unsaved");
}

/// A box at `rect` and a second box at `other` on a fresh slide; smart guides on, the grid off.
/// The first box is selected.
fn snap_scene(rect: [f64; 4], other: [f64; 4]) -> (Session, u64) {
    let mut s = session();
    s.prefs.snap_to_grid = false;
    s.execute("shape.insert", &json!({"preset": "rect", "rect": other})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": rect})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.prefs.smart_guides = true;
    (s, id)
}

/// The slide box (`x`, `y`, `w`, `h`) of shape `id`, as `shape.inspect` reports it.
fn box_of(s: &mut Session, id: u64) -> serde_json::Value {
    s.execute("shape.inspect", &json!({"id": id})).unwrap()["box"].clone()
}

fn two_selected_pictures() -> (Session, [u64; 2]) {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.prefs.smart_guides = false;
    s.prefs.snap_to_grid = false;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 80, 120, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let data = cmd::base64_encode(&png.into_inner());
    let ids = [[110, 140, 160, 100], [400, 170, 130, 95]]
        .map(|rect| s.execute("insert.picture", &json!({"name": "picture.png", "data": data, "rect": rect})).unwrap()["id"].as_u64().unwrap());
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    (s, ids)
}

#[test]
fn shift_before_pointer_down_moves_both_selected_pictures() {
    let (mut s, ids) = two_selected_pictures();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.shapes.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let boxes = ids.map(|id| box_of(&mut s, id));

    for (down_shift, drag_shift) in [(true, true), (false, true), (false, false)] {
        for (kind, x, y, shift) in [
            (PointerKind::Down, 178.0, 181.0, down_shift),
            (PointerKind::Drag, 242.0, 197.0, drag_shift),
            (PointerKind::Up, 242.0, 197.0, drag_shift),
        ] {
            s.pointer(PointerEvent { kind, x, y, mods: Mods { shift, ..Default::default() }, tol: 3.0, pressure: None }).unwrap();
            assert_eq!(s.doc().unwrap().selection.shapes, selection, "{kind:?} keeps both pictures selected");
        }
        for (id, original) in ids.into_iter().zip(&boxes) {
            let actual = box_of(&mut s, id);
            assert_eq!(actual["x"].as_f64().unwrap() - original["x"].as_f64().unwrap(), 64.0);
            let expected_y = if drag_shift { 0.0 } else { 16.0 };
            assert_eq!(actual["y"].as_f64().unwrap() - original["y"].as_f64().unwrap(), expected_y);
            assert_eq!((actual["w"].clone(), actual["h"].clone()), (original["w"].clone(), original["h"].clone()));
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "one Undo restores both transforms");
        assert_eq!(s.doc().unwrap().selection.shapes, selection);
    }
}

#[test]
fn shift_click_deselects_on_release_and_cancel_keeps_the_selection() {
    let (mut s, [a, b]) = two_selected_pictures();
    let both = [ShapeId(a as u32), ShapeId(b as u32)];
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let shift = Mods { shift: true, ..Default::default() };
    let event = |kind, x, mods| PointerEvent { kind, x, y: 181.0, mods, tol: 3.0, pressure: None };

    s.pointer(event(PointerKind::Down, 178.0, shift)).unwrap();
    s.cancel_drag();
    s.pointer(event(PointerKind::Up, 178.0, shift)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes, both);

    s.pointer(event(PointerKind::Down, 178.0, shift)).unwrap();
    s.pointer(event(PointerKind::Drag, 179.0, shift)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes, both);
    s.pointer(event(PointerKind::Up, 179.0, Mods::default())).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes, [both[1]]);

    s.pointer(event(PointerKind::Down, 178.0, shift)).unwrap();
    s.pointer(event(PointerKind::Up, 178.0, shift)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes, [both[1], both[0]]);
    let cmd = Mods { cmd: true, ..Default::default() };
    s.pointer(event(PointerKind::Down, 178.0, cmd)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes, [both[1]], "Cmd/Ctrl still toggles on press");
    s.pointer(event(PointerKind::Up, 178.0, cmd)).unwrap();
    assert_eq!(s.doc().unwrap().selection.shapes, [both[1]]);
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// Two selected boxes with different sizes and aligned right edges, on a blank slide.
fn resize_selection_scene() -> (Session, [u64; 2]) {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.prefs.smart_guides = false;
    s.prefs.snap_to_grid = false;
    let ids = [[100, 100, 100, 80], [120, 300, 80, 100]]
        .map(|rect| s.execute("shape.insert", &json!({"preset": "rect", "rect": rect, "text": "Resize test"})).unwrap()["id"].as_u64().unwrap());
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    (s, ids)
}

/// Simulate file-loaded shapes whose stored boxes have not yet been fitted to their text.
fn pending_resize_autofit(s: &mut Session, ids: &[u64]) {
    s.edit(|doc, sel| {
        let shapes = crate::shapes_mut(doc, sel).unwrap();
        for id in ids {
            let sh = deckcraft_model::find_shape_mut(shapes, ShapeId(*id as u32)).unwrap();
            sh.text.as_mut().unwrap().body.autofit = Some(deckcraft_model::text::AutoFit::Shape);
        }
        Ok(())
    })
    .unwrap();
}

/// Resizing multiple selected shapes scales them proportionally around their anchors in one undo step.
#[test]
fn resizing_selected_shapes_is_one_undo_step() {
    let (mut s, [a, b]) = resize_selection_scene();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let down = drag_gesture(&mut s, (200.0, 180.0), (250.0, 210.0));
    assert_eq!(down["hit"]["kind"], "resize");
    assert_eq!(down["hit"]["id"], a);
    for (id, expected) in [(a, [100.0, 100.0, 150.0, 110.0]), (b, [120.0, 300.0, 120.0, 137.5])] {
        let actual = box_of(&mut s, id);
        for (key, value) in ["x", "y", "w", "h"].into_iter().zip(expected) {
            assert_eq!(actual[key], value, "{id}: {key}");
        }
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    let after = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before, "one undo restores both shapes");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after, "one redo resizes both shapes again");
}

/// Resizing selected shapes refits their text boxes inside the same undo transaction.
#[test]
fn resizing_selected_shapes_refits_text_in_the_same_undo_step() {
    let (mut s, ids) = resize_selection_scene();
    pending_resize_autofit(&mut s, &ids);
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    // An east-handle drag changes width only; a height change must come from text fitting.
    drag_gesture(&mut s, (200.0, 140.0), (250.0, 140.0));
    for (id, old_height) in ids.into_iter().zip([80.0, 100.0]) {
        assert_ne!(box_of(&mut s, id)["h"], old_height, "both shapes' text is refitted");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    let after = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after, "redo includes the final text fit");
}

/// Clicking a resize handle without dragging neither modifies shapes nor triggers text autofit.
#[test]
fn clicking_a_resize_handle_does_not_change_or_refit_selected_shapes() {
    let (mut s, ids) = resize_selection_scene();
    pending_resize_autofit(&mut s, &ids);
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let revision = s.doc().unwrap().revision;
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(PointerEvent { kind, x: 200.0, y: 180.0, tol: 3.0, ..Default::default() }).unwrap();
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "a click creates no undo entry");
    assert_eq!(s.doc().unwrap().revision, revision);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before), "a click does not dirty the document");
    // Ensure this fixture would catch an accidental refit on release.
    for id in ids {
        cmd::text::fit_text_box(&mut s, ShapeId(id as u32)).unwrap();
    }
    assert_ne!(s.doc().unwrap().doc, before);
}

/// Locked shapes in a multi-selection are excluded from both resizing and post-resize text fitting.
#[test]
fn resizing_selected_shapes_skips_locked_shapes_and_their_text_fit() {
    let (mut s, [a, b]) = resize_selection_scene();
    pending_resize_autofit(&mut s, &[b]);
    s.execute("shape.lock", &json!({"ids": [b], "locked": true})).unwrap();
    s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
    let locked = s.doc().unwrap().shape(ShapeId(b as u32)).unwrap().clone();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    drag_gesture(&mut s, (200.0, 180.0), (250.0, 210.0));
    assert_eq!(box_of(&mut s, a)["w"], 150.0);
    assert_eq!(box_of(&mut s, a)["h"], 110.0);
    assert_eq!(s.doc().unwrap().shape(ShapeId(b as u32)).unwrap(), &locked, "the locked shape is neither resized nor refitted");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Resizing selected shapes excludes other selected resize targets from smart-guide snapping.
#[test]
fn resizing_selected_shapes_does_not_snap_to_other_resize_targets() {
    for reverse in [false, true] {
        let (mut s, [a, b]) = resize_selection_scene();
        s.prefs.smart_guides = true;
        let ids = if reverse { [b, a] } else { [a, b] };
        s.execute("edit.select", &json!({"ids": ids})).unwrap();
        // Within snap tolerance of the other selected shape's original right edge.
        drag_gesture(&mut s, (200.0, 140.0), (203.0, 140.0));
        assert_eq!(box_of(&mut s, a)["w"], 103.0, "first shape must not snap back");
        assert_eq!(box_of(&mut s, b)["w"], 82.4, "selection order must not affect snapping");
    }
}

/// Resizing selected shapes snaps the active shape against unselected stationary shapes and scales others proportionally.
#[test]
fn resizing_selected_shapes_still_snaps_to_stationary_shapes() {
    let (mut s, [a, b]) = resize_selection_scene();
    let fixed = s.execute("shape.insert", &json!({"preset": "rect", "rect": [207, 430, 100, 80]})).unwrap()["id"].as_u64().unwrap();
    let fixed_before = box_of(&mut s, fixed);
    s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
    s.prefs.smart_guides = true;
    drag_gesture(&mut s, (200.0, 140.0), (203.0, 140.0));
    assert_eq!(box_of(&mut s, a)["w"], 107.0);
    assert!((box_of(&mut s, b)["w"].as_f64().unwrap() - 85.6).abs() < 1e-9);
    assert_eq!(box_of(&mut s, fixed), fixed_before);
}

/// Secondary pictures resize uniformly around their anchor, preserving independent flips
/// and keeping the complete multi-selection resize in one undo step.
#[test]
fn resizing_selected_shapes_resizes_secondary_pictures() {
    // Pointer destination, Alt, expected rectangle, expected picture, expected flips.
    let cases = [
        ((180.0, 200.0), false, [100.0, 100.0, 80.0, 100.0], [300.0, 300.0, 80.0, 80.0], [false, false]),
        ((200.0, 180.0), false, [100.0, 100.0, 100.0, 80.0], [300.0, 300.0, 80.0, 80.0], [false, false]),
        ((220.0, 200.0), false, [100.0, 100.0, 120.0, 100.0], [300.0, 300.0, 120.0, 120.0], [false, false]),
        ((200.0, 220.0), false, [100.0, 100.0, 100.0, 120.0], [300.0, 300.0, 120.0, 120.0], [false, false]),
        ((180.0, 200.0), true, [120.0, 100.0, 60.0, 100.0], [320.0, 320.0, 60.0, 60.0], [false, false]),
        ((200.0, 180.0), true, [100.0, 120.0, 100.0, 60.0], [320.0, 320.0, 60.0, 60.0], [false, false]),
        ((80.0, 200.0), false, [80.0, 100.0, 20.0, 100.0], [280.0, 300.0, 20.0, 20.0], [true, false]),
        ((200.0, 80.0), false, [100.0, 80.0, 100.0, 20.0], [300.0, 280.0, 20.0, 20.0], [false, true]),
    ];

    for (to, alt, expected_rect, expected_picture, flips) in cases {
        let mut s = session();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        s.prefs.smart_guides = false;
        s.prefs.snap_to_grid = false;

        let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
        let picture = ramp_picture(&mut s, 1, [300, 300, 100, 100]).as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [rect, picture]})).unwrap();

        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        let mods = Mods { alt, ..Default::default() };
        let ev = |kind, (x, y): (f64, f64)| PointerEvent { kind, x, y, mods, tol: 3.0, pressure: None };

        let down = s.pointer(ev(PointerKind::Down, (200.0, 200.0))).unwrap();
        assert_eq!(down["hit"]["kind"], "resize");
        assert_eq!(down["hit"]["id"], rect);
        assert_eq!(down["hit"]["handle"], 4);

        s.pointer(ev(PointerKind::Drag, ((200.0 + to.0) / 2.0, (200.0 + to.1) / 2.0))).unwrap();
        s.pointer(ev(PointerKind::Drag, to)).unwrap();
        s.pointer(ev(PointerKind::Up, to)).unwrap();

        for (id, expected) in [(rect, expected_rect), (picture, expected_picture)] {
            let actual = box_of(&mut s, id);
            for (key, value) in ["x", "y", "w", "h"].into_iter().zip(expected) {
                let got = actual[key].as_f64().unwrap();
                assert!((got - value).abs() < 1e-9, "{to:?}, alt={alt}, shape={id}, {key}: expected {value}, got {got}");
            }

            let xfrm = s.doc().unwrap().shape(ShapeId(id as u32)).unwrap().xfrm.unwrap();
            assert_eq!([xfrm.flip_h, xfrm.flip_v], flips, "{to:?}, alt={alt}, shape={id}");
        }

        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        let after = s.doc().unwrap().doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, after);
    }
}

/// #961: dragging the east handle snaps the dragged (right) edge, even when the fixed left edge
/// already lines up with another shape. The nearest line used to be the fixed edge's, at distance 0.
#[test]
fn resizing_snaps_the_dragged_edge_when_the_fixed_edge_is_already_aligned() {
    // The box spans x 100..200; the other box starts at 100 too and ends at 300.
    let (mut s, id) = snap_scene([100.0, 100.0, 100.0, 80.0], [100.0, 300.0, 200.0, 80.0]);
    drag_gesture(&mut s, (200.0, 140.0), (297.0, 140.0));
    let b = box_of(&mut s, id);
    assert_eq!(b["x"], 100.0, "the fixed edge stays: {b}");
    assert_eq!(b["w"], 200.0, "the right edge snaps to the other box's right edge at 300: {b}");
}

/// #961: only the dragged edge looks for a line. A fixed edge near a line must not shift the
/// edge being dragged by its own distance.
#[test]
fn resizing_is_not_shifted_by_a_fixed_edge_near_a_line() {
    // The other box starts at 103, 3 pt from the fixed left edge; the dragged edge ends far from any line.
    let (mut s, id) = snap_scene([100.0, 100.0, 100.0, 80.0], [103.0, 300.0, 50.0, 80.0]);
    drag_gesture(&mut s, (200.0, 140.0), (421.0, 140.0));
    let b = box_of(&mut s, id);
    assert_eq!(b["x"], 100.0, "the fixed edge stays: {b}");
    assert_eq!(b["w"], 321.0, "the dragged edge goes where the pointer went: {b}");
}

/// #961: dragging a handle past the opposite edge flips the box, and the dragged edge becomes the
/// other side of it: that side snaps, not the fixed one.
#[test]
fn resizing_past_the_opposite_edge_snaps_the_dragged_edge() {
    // East handle of the box at x 100..200, dragged left past its left edge to 3, 3 pt from the
    // other box's left edge at 0.
    let (mut s, id) = snap_scene([100.0, 100.0, 100.0, 80.0], [0.0, 300.0, 50.0, 80.0]);
    drag_gesture(&mut s, (200.0, 140.0), (3.0, 140.0));
    let b = box_of(&mut s, id);
    assert_eq!((b["x"].clone(), b["w"].clone()), (json!(0.0), json!(100.0)), "the dragged edge snaps to 0, the fixed edge stays at 100: {b}");
    // South handle of the box at y 100..180, dragged up past its top edge to 3.
    let (mut s, id) = snap_scene([100.0, 100.0, 100.0, 80.0], [300.0, 0.0, 80.0, 50.0]);
    drag_gesture(&mut s, (150.0, 180.0), (150.0, 3.0));
    let b = box_of(&mut s, id);
    assert_eq!((b["y"].clone(), b["h"].clone()), (json!(0.0), json!(100.0)), "the dragged edge snaps to 0, the fixed edge stays at 100: {b}");
}

/// #961: the handles of a flipped box sit on the other side (the east handle draws on the left),
/// and the edge under the dragged handle snaps.
#[test]
fn resizing_a_flipped_box_snaps_the_dragged_edge() {
    // Flipped box at x 100..200: its east handle is at x 100. Dragged to 3, 3 pt from the other box's left edge at 0.
    let (mut s, id) = snap_scene([100.0, 100.0, 100.0, 80.0], [0.0, 300.0, 50.0, 80.0]);
    s.execute("shape.flip", &json!({"axis": "horizontal"})).unwrap();
    drag_gesture(&mut s, (100.0, 140.0), (3.0, 140.0));
    let b = box_of(&mut s, id);
    assert_eq!((b["x"].clone(), b["w"].clone()), (json!(0.0), json!(200.0)), "the dragged edge snaps to 0, the fixed edge stays at 200: {b}");
}

#[test]
fn duplicating_a_moved_copy_repeats_the_move() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 50, 50]})).unwrap();
    let a = r["id"].as_u64().unwrap();
    let boxed = |s: &mut Session, id: u64| {
        let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
        (v["box"]["x"].as_f64().unwrap(), v["box"]["y"].as_f64().unwrap())
    };
    let dup = |s: &mut Session| s.execute("edit.duplicate", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    // The first copy gets the usual offset.
    let b = dup(&mut s);
    let off = s.prefs.duplicate_offset;
    assert_eq!(boxed(&mut s, b), (100.0 + off, 100.0 + off));
    // Moved, then duplicated again: the next copy repeats the move from the original (#966).
    s.execute("shape.move", &json!({"dx": 80.0 - off, "dy": -off})).unwrap();
    assert_eq!(boxed(&mut s, b), (180.0, 100.0));
    let c = dup(&mut s);
    assert_eq!(boxed(&mut s, c), (260.0, 100.0));
    let d = dup(&mut s);
    assert_eq!(boxed(&mut s, d), (340.0, 100.0));
    // Duplicating something else goes back to the usual offset.
    s.doc_mut().unwrap().selection.shapes = vec![ShapeId(a as u32)];
    let e = dup(&mut s);
    assert_eq!(boxed(&mut s, e), (100.0 + off, 100.0 + off));
    // Undone, its id can go to a new shape: duplicating that one uses the usual offset too.
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [400, 300, 40, 40]})).unwrap();
    let g = r["id"].as_u64().unwrap();
    assert_eq!(g, e, "the new shape reuses the undone copy's id");
    let h = dup(&mut s);
    assert_eq!(boxed(&mut s, h), (400.0 + off, 300.0 + off));
    // After Undo removed that copy, duplicating the last moved copy gets the usual offset too.
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().selection.shapes = vec![ShapeId(d as u32)];
    let f = dup(&mut s);
    assert_eq!(boxed(&mut s, f), (340.0 + off, 100.0 + off));
    assert_eq!(s.doc().unwrap().doc.validate(), Vec::<String>::new());
}

/// Duplicating a shape inside a group puts the copy in that group, last among its children, and
/// selects it. The copy is offset on the slide as a top-level copy is, however the group is moved,
/// stretched or turned, and duplicating a moved copy repeats the move (#966). A shape whose group is
/// duplicated as well goes along with the group's copy. Before, Duplicate looked only at the slide's
/// top level: it answered `{ids: []}` and changed nothing.
#[test]
fn duplicating_a_shape_in_a_group_copies_it_into_the_group() {
    fn rect(s: &mut Session, x: f64) -> u64 {
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap()
    }
    let sid = |id: u64| ShapeId(u32::try_from(id).unwrap());
    // How far shape `to` is drawn from shape `from` on the slide, the same for each of its sites.
    let offset = |s: &Session, from: u64, to: u64| {
        let st = s.doc().unwrap();
        let sites = |id| connect::sites_of(&st.doc, &st.selection, st.shapes(), sid(id)).unwrap();
        let (p, q) = (sites(from), sites(to));
        assert_eq!(p.len(), q.len(), "{p:?} {q:?}");
        let d = q[0] - p[0];
        assert!(p.iter().zip(&q).all(|(p, q)| (*q - *p - d).hypot() < 1e-6), "{p:?} {q:?}");
        (d.x, d.y)
    };
    let grouped = |edit: &str, p: Value| {
        let mut s = session();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 300.0));
        let g = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
        let mut p = p;
        p["ids"] = json!([g]);
        s.execute(edit, &p).unwrap();
        (s, a, b, g)
    };
    for (edit, p) in [("shape.move", json!({"dx": 200})), ("shape.resize", json!({"w": 600})), ("shape.rotate", json!({"deg": 90}))] {
        let (mut s, a, b, g) = grouped(edit, p);
        let off = s.prefs.duplicate_offset;
        let r = s.execute("edit.duplicate", &json!({"ids": [a]})).unwrap();
        assert_eq!(r["ids"].as_array().map(Vec::len), Some(1), "{edit}: {r}");
        let c = r["ids"][0].as_u64().unwrap();
        assert_eq!(s.doc().unwrap().selection.shapes, [sid(c)]);
        let st = s.doc().unwrap();
        let order: Vec<ShapeId> = deckcraft_model::find_shape(st.shapes(), sid(g)).unwrap().children().iter().map(|x| x.id).collect();
        assert_eq!(order, [sid(a), sid(b), sid(c)], "{edit}");
        let (dx, dy) = offset(&s, a, c);
        assert!((dx - off).abs() < 1e-6 && (dy - off).abs() < 1e-6, "{edit}: the copy is drawn ({dx}, {dy}) from the original");
        // Moved, then duplicated again: the next copy is drawn as far from it again.
        s.execute("shape.move", &json!({"ids": [c], "dx": 30})).unwrap();
        let (mx, my) = offset(&s, a, c);
        let d = s.execute("edit.duplicate", &json!({"ids": [c]})).unwrap()["ids"][0].as_u64().unwrap();
        let (nx, ny) = offset(&s, c, d);
        assert!((nx - mx).abs() < 1e-6 && (ny - my).abs() < 1e-6, "{edit}: moved ({mx}, {my}), then ({nx}, {ny})");
        assert_eq!(s.doc().unwrap().doc.validate(), Vec::<String>::new());
    }
    let (mut s, a, _, g) = grouped("shape.move", json!({"dx": 200}));
    let r = s.execute("edit.duplicate", &json!({"ids": [a, g]})).unwrap();
    assert_eq!(r["ids"].as_array().map(Vec::len), Some(1), "{r}");
    let st = s.doc().unwrap();
    let count = |id: u64| deckcraft_model::find_shape(st.shapes(), sid(id)).unwrap().children().len();
    assert_eq!((count(g), count(r["ids"][0].as_u64().unwrap())), (2, 2));
    assert_eq!(st.shapes().len(), 2);
}

fn chart_of(s: &Session, id: u64) -> deckcraft_model::Chart {
    match &s.doc().unwrap().shape(deckcraft_model::ShapeId(id as u32)).unwrap().kind {
        deckcraft_model::ShapeKind::Chart(c) => (**c).clone(),
        k => panic!("not a chart: {k:?}"),
    }
}

/// A chart's text (title, axes, legend, labels) can be coloured: `chart.options {textColor}` sets
/// it, `null` goes back to the default, and a colour that isn't one is refused.
#[test]
fn chart_options_text_color_sets_clears_and_refuses() {
    let mut s = session();
    let id = s.execute("insert.chart", &json!({"type": "column", "title": "Sales"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(chart_of(&s, id).text_color, None);
    s.execute("chart.options", &json!({"id": id, "textColor": "#FF0000"})).unwrap();
    assert_eq!(chart_of(&s, id).text_color, Some(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0))));
    s.execute("chart.options", &json!({"id": id, "textColor": "accent2"})).unwrap();
    assert_eq!(chart_of(&s, id).text_color, Some(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent2)));
    let e = s.execute("chart.options", &json!({"id": id, "textColor": "reddish"})).unwrap_err().to_string();
    assert!(e.contains("textColor"), "{e}");
    assert_eq!(chart_of(&s, id).text_color, Some(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent2)), "refused: unchanged");
    s.execute("chart.options", &json!({"id": id, "textColor": null})).unwrap();
    assert_eq!(chart_of(&s, id).text_color, None);
}

/// Font Color on a selected chart colours the chart's text (it used to answer and change nothing).
#[test]
fn format_color_on_a_selected_chart_sets_its_text_color() {
    let mut s = session();
    let id = s.execute("insert.chart", &json!({"type": "column", "title": "Sales"})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.execute("format.color", &json!({"color": "accent2"})).unwrap();
    assert_eq!(chart_of(&s, id).text_color, Some(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent2)));
}

#[test]
fn slide_hide_and_layout_reject_invalid_index() {
    let mut s = session();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.selectSlides", &json!({"indices": [0]})).unwrap();
    for bad in [json!(-1), json!(1.5)] {
        let e = s.execute("slide.hide", &json!({"index": bad})).unwrap_err().to_string();
        assert!(e.contains("not a valid index"), "{e}");
        let e = s.execute("slide.layout", &json!({"layout": "blank", "index": bad})).unwrap_err().to_string();
        assert!(e.contains("not a valid index"), "{e}");
    }
    assert!(s.doc().unwrap().doc.slides.iter().all(|x| !x.hidden));
}

#[test]
fn transition_timing_invalid_after_keeps_value() {
    let mut s = session();
    let after = |s: &Session| s.doc().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms);
    s.execute("transition.timing", &json!({"after": 5000})).unwrap();
    assert_eq!(after(&s), Some(5000));
    for bad in [json!(-5), json!(1.5), json!("abc")] {
        let _ = s.execute("transition.timing", &json!({"after": bad}));
        assert_eq!(after(&s), Some(5000), "after:{bad} must not clear the auto-advance");
    }
    s.execute("transition.timing", &json!({"after": null})).unwrap();
    assert_eq!(after(&s), None);
}

#[test]
fn invalid_ids_array_never_falls_back_to_the_selection() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    for ids in [json!([-1]), json!([1.5]), json!([4294967296u64]), json!([-1, a])] {
        let r = s.execute("edit.delete", &json!({ "ids": ids }));
        assert!(matches!(r, Err(crate::EngineError::BadParams { .. })), "invalid ids {ids} gave {r:?}");
        assert!(s.doc().unwrap().shape(deckcraft_model::ShapeId(a as u32)).is_some(), "shape deleted for {ids}");
    }
}

#[test]
fn table_cell_align_sets_the_horizontal_alignment() {
    use deckcraft_model::text::{Align, Anchor};
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    s.execute("table.cellAlign", &json!({"id": id.0, "align": "center", "cells": [[0, 0], [1, 0]]})).unwrap();
    s.execute("table.cellAlign", &json!({"id": id.0, "align": "right", "anchor": "bottom", "cells": [[0, 1]]})).unwrap();
    let t = table_of(&s, id);
    let al = |r, c| t.cell(r, c).unwrap().text.paragraphs.iter().map(|p| p.props.align).collect::<Vec<_>>();
    assert_eq!(al(0, 0), vec![Some(Align::Center)]);
    assert_eq!(al(1, 0), vec![Some(Align::Center)]);
    assert_eq!(al(0, 1), vec![Some(Align::Right)]);
    assert_eq!(al(1, 1), vec![None], "other cells are untouched");
    assert_eq!(t.cell(0, 1).unwrap().anchor, Some(Anchor::Bottom));
    assert_eq!(t.cell(0, 0).unwrap().anchor, None, "align alone leaves the vertical anchor");
    assert!(s.execute("table.cellAlign", &json!({"id": id.0, "align": "diagonal"})).is_err());
    // A value that is not a name is refused, not read as absent (which would set the anchor to top).
    let rev = s.doc().unwrap().revision;
    assert!(s.execute("table.cellAlign", &json!({"id": id.0, "align": 1})).is_err());
    assert!(s.execute("table.cellAlign", &json!({"id": id.0, "align": "left", "anchor": true})).is_err());
    assert_eq!(s.doc().unwrap().revision, rev);
}

/// In Slide Master / layout view the insert commands edit the master or layout; their answers say
/// so with `editing`, and on slides carry no such key.
#[test]
fn insert_answers_carry_editing_in_master_and_layout_view() {
    let mut s = session();
    let ins = json!({"preset": "rect", "rect": [10.0, 10.0, 100.0, 100.0]});
    s.execute("view.slideMaster", &json!({"layout": 0})).unwrap();
    let r = s.execute("shape.insert", &ins).unwrap();
    assert_eq!(r["editing"]["kind"], "layout", "{r}");
    assert!(r["editing"]["name"].is_string(), "{r}");
    let r = s.execute("insert.textBox", &json!({"rect": [10.0, 10.0, 100.0, 50.0], "text": "x"})).unwrap();
    assert_eq!(r["editing"]["kind"], "layout", "{r}");
    s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    let r = s.execute("shape.insert", &ins).unwrap();
    assert_eq!(r["editing"]["kind"], "master", "{r}");
    s.execute("view.closeMaster", &json!({})).unwrap();
    let r = s.execute("shape.insert", &ins).unwrap();
    assert!(r.get("editing").is_none(), "{r}");
}

/// MM4: moving a group's child through a command refits the group's box to its children, as
/// PowerPoint does, and the children stay where they were drawn.
#[test]
fn moving_a_group_child_refits_the_group() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let ins = |s: &mut Session, p: serde_json::Value| s.execute("shape.insert", &p).unwrap()["id"].as_u64().unwrap();
    let a = ins(&mut s, json!({"preset": "rect", "rect": [100, 100, 100, 50]}));
    let b = ins(&mut s, json!({"preset": "rect", "rect": [300, 100, 100, 50]}));
    let g = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
    let gb = |s: &Session| s.doc().unwrap().shape(ShapeId(g as u32)).unwrap().xfrm.unwrap();
    assert_eq!((gb(&s).x, gb(&s).w), (100.0, 300.0));
    s.execute("shape.move", &json!({"id": b, "dx": 100, "dy": 60})).unwrap();
    let x = gb(&s);
    assert_eq!((x.x, x.y, x.w, x.h), (100.0, 100.0, 400.0, 110.0), "group follows its children: {x:?}");
    // The child is where it was moved to on the slide.
    let r = s.execute("slide.inspect", &json!({})).unwrap();
    assert!(r.to_string().contains("400"), "{r}");
    s.execute("shape.setBounds", &json!({"ids": [a], "x": 20, "y": 20, "w": 100, "h": 50})).unwrap();
    let x = gb(&s);
    assert_eq!((x.x, x.y, x.w), (20.0, 20.0, 480.0), "{x:?}");
}

/// HH9: Reset Picture discards the picture's formatting (adjustments, artistic effect, picture
/// style effects and outline) but not the frame's shape (Change Shape / Crop to Shape).
#[test]
fn picture_reset_keeps_the_frame_shape() {
    let mut img = image::RgbaImage::new(40, 30);
    img.pixels_mut().for_each(|p| *p = image::Rgba([200, 30, 30, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.picture", &json!({"name": "a.png", "data": cmd::base64_encode(&png)})).unwrap();
    s.execute("shape.change", &json!({"preset": "roundRect"})).unwrap();
    s.execute("picture.adjust", &json!({"brightness": 0.3})).unwrap();
    let geom = s.doc().unwrap().selected_shapes()[0].geom.clone();
    assert_ne!(geom, deckcraft_model::Geom::preset("rect"));
    s.execute("picture.reset", &json!({})).unwrap();
    let sh = s.doc().unwrap().selected_shapes()[0].clone();
    assert_eq!(sh.geom, geom, "the frame shape stays");
    match &sh.kind {
        deckcraft_model::ShapeKind::Picture { fill } => assert_eq!(fill.adjust, Default::default()),
        _ => panic!("not a picture"),
    }
    let doc = command_specs().iter().find(|c| c.id == "picture.reset").unwrap().params;
    assert!(doc.contains("frame shape"), "{doc}");
}

/// HH12: exporting the same slide twice to one PNG path after an edit overwrites the file with
/// the new picture (not a bug: the second file differs).
#[test]
fn exporting_a_slide_again_overwrites_the_png_with_the_edit() {
    /// Removes the folder when the test ends, a failed assertion included.
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    // A folder of this run's own: created exclusively (never one an earlier or parallel run left).
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = (0..100)
        .map(|k| std::env::temp_dir().join(format!("deckcraft-hh12-{}-{stamp}-{k}", std::process::id())))
        .find(|d| std::fs::create_dir(d).is_ok())
        .expect("a fresh temporary folder");
    let _cleanup = Cleanup(dir.clone());
    let png = dir.join("slide.png");
    let mut s = session();
    let path = png.to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path, "format": "png", "slide": 0, "scale": 0.5})).unwrap();
    let first = std::fs::read(&png).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 400, 300]})).unwrap();
    s.execute("shape.fill", &json!({"color": "#FF0000"})).unwrap();
    s.execute("file.export", &json!({"path": path, "format": "png", "slide": 0, "scale": 0.5})).unwrap();
    let second = std::fs::read(&png).unwrap();
    assert_ne!(first, second, "the second export replaced the file with the edited slide");
}

#[test]
fn action_button_fill_follows_the_theme() {
    let mut s = session();
    let id = s.execute("insert.actionButton", &json!({"kind": "next"})).unwrap()["id"].clone();
    let fill = |s: &mut Session| {
        let r = s.execute("slide.inspect", &json!({})).unwrap();
        r["shapes"].as_array().unwrap().iter().find(|x| x["id"] == id).unwrap()["fill"].clone()
    };
    let before = fill(&mut s);
    assert!(before.as_str().is_some_and(|f| f.starts_with('#')), "{before}");
    s.execute("design.theme", &json!({"name": "Ember"})).unwrap();
    let after = fill(&mut s);
    assert_ne!(before, after, "the button takes the new theme's accent1");
    let st = s.doc().unwrap();
    let sh = st.doc.slides[0].shapes.iter().find(|x| x.fill.is_none() && x.style.is_some()).unwrap();
    assert!(sh.fill.is_none(), "no explicit fill: the style binds it to accent1");
}

#[test]
fn invalid_slide_index_never_falls_back_to_the_selection_in_export_commands() {
    let mut s = session();
    let dir = std::env::temp_dir().join(format!("deckcraft-badslide-{}", std::process::id()));
    let path = dir.join("a.png");
    for slide in [json!(-1), json!(1.5), json!("two")] {
        let r = s.execute("file.export", &json!({"path": path.to_string_lossy(), "slide": slide, "scale": 0.1}));
        assert!(matches!(r, Err(crate::EngineError::BadParams { .. })), "export slide {slide} gave {r:?}");
        assert!(!path.exists(), "export wrote a file for {slide}");
        let r = s.execute("file.render", &json!({"slide": slide, "scale": 0.1}));
        assert!(matches!(r, Err(crate::EngineError::BadParams { .. })), "render slide {slide} gave {r:?}");
        let r = s.execute("slide.colorAt", &json!({"slide": slide, "x": 1, "y": 1, "scale": 0.1}));
        assert!(matches!(r, Err(crate::EngineError::BadParams { .. })), "colorAt slide {slide} gave {r:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// G6: with no sites given, shape.connect joins the sites that face each other along the
/// dominant direction between the two shapes (a box mostly below leaves from the bottom), not
/// "the closest pair", which for a diagonal neighbour picked a side site and crossed boxes.
#[test]
fn connector_default_sites_follow_the_dominant_direction() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let diag = s.execute("shape.insert", &json!({"preset": "rect", "rect": [150, 200, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("shape.connect", &json!({"from": a, "to": diag})).unwrap();
    assert_eq!((r["fromSite"].as_u64(), r["toSite"].as_u64()), (Some(2), Some(0)), "mostly below: bottom → top, not right → left: {r}");
    let r = s.execute("shape.connect", &json!({"from": diag, "to": a})).unwrap();
    assert_eq!((r["fromSite"].as_u64(), r["toSite"].as_u64()), (Some(0), Some(2)), "and back: top → bottom: {r}");
    // The direction runs between the shapes' centres, not between the means of their sites: a
    // triangle's sites lie mostly along its base, which pulled the direction sideways and chose
    // the box's left site for a box that is mostly below.
    let tri = s.execute("shape.insert", &json!({"preset": "triangle", "rect": [400, 0, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let below = s.execute("shape.insert", &json!({"preset": "rect", "rect": [520, 155, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("shape.connect", &json!({"from": tri, "to": below})).unwrap();
    assert_eq!(r["toSite"].as_u64(), Some(0), "centre to centre is mostly down: the box's top, not its left: {r}");
    // An exact diagonal ties the bottom with the right side (and the top with the left): the lower
    // site index wins, so bottom → top, and top → bottom back.
    let p = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 300, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let q = s.execute("shape.insert", &json!({"preset": "rect", "rect": [200, 500, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let sites = |s: &mut Session, from: u64, to: u64| {
        let r = s.execute("shape.connect", &json!({"from": from, "to": to})).unwrap();
        (r["fromSite"].as_u64(), r["toSite"].as_u64())
    };
    assert_eq!(sites(&mut s, p, q), (Some(2), Some(0)));
    assert_eq!(sites(&mut s, q, p), (Some(0), Some(2)));
    // Shapes with one centre tie every site: site 0 on both.
    let big = s.execute("shape.insert", &json!({"preset": "rect", "rect": [600, 300, 200, 100]})).unwrap()["id"].as_u64().unwrap();
    let small = s.execute("shape.insert", &json!({"preset": "rect", "rect": [650, 325, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(sites(&mut s, big, small), (Some(0), Some(0)));
    // One site given: the other end is the other shape's site closest to it, as before the facing
    // rule (which is for when neither is given). From a's right side (100, 25) the diagonal box's
    // top (200, 200) is nearest; to its left side (150, 225), a's bottom (50, 50).
    let r = s.execute("shape.connect", &json!({"from": a, "to": diag, "fromSite": 3})).unwrap();
    assert_eq!((r["fromSite"].as_u64(), r["toSite"].as_u64()), (Some(3), Some(0)), "fromSite only: {r}");
    let r = s.execute("shape.connect", &json!({"from": a, "to": diag, "toSite": 1})).unwrap();
    assert_eq!((r["fromSite"].as_u64(), r["toSite"].as_u64()), (Some(2), Some(1)), "toSite only: {r}");
    let r = s.execute("shape.connect", &json!({"from": a, "to": diag, "fromSite": 2, "toSite": 3})).unwrap();
    assert_eq!((r["fromSite"].as_u64(), r["toSite"].as_u64()), (Some(2), Some(3)), "both given: {r}");
}

/// A wide header over a narrow child near its right end: the facing sites are the header's right
/// side and the child's left side, and that segment enters the child through its top edge and
/// runs inside the box. The default sites must instead join sites whose segment crosses the
/// interior of neither box.
#[test]
fn connector_default_sites_do_not_cross_either_box() {
    fn crosses(p0: [f64; 2], p1: [f64; 2], b: [f64; 4]) -> bool {
        let (mut lo, mut hi) = (0.0f64, 1.0f64);
        for axis in 0..2 {
            let (p, d, (min, max)) = (p0[axis], p1[axis] - p0[axis], (b[axis], b[axis + 2]));
            if d.abs() <= 1e-12 {
                if !(p > min && p < max) {
                    return false;
                }
            } else {
                let (t1, t2) = ((min - p) / d, (max - p) / d);
                lo = lo.max(t1.min(t2));
                hi = hi.min(t1.max(t2));
            }
        }
        hi - lo > 1e-9
    }
    let mut s = session();
    let header = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 400, 50]})).unwrap()["id"].as_u64().unwrap();
    let child = s.execute("shape.insert", &json!({"preset": "rect", "rect": [300, 100, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    for (from, to) in [(header, child), (child, header)] {
        let r = s.execute("shape.connect", &json!({"from": from, "to": to})).unwrap();
        let mut sites = |id: u64| s.execute("shape.sites", &json!({"id": id})).unwrap();
        let pick = |v: &Value, i: u64| {
            let q = &v[i as usize];
            [q[0].as_f64().unwrap(), q[1].as_f64().unwrap()]
        };
        let p0 = pick(&sites(from), r["fromSite"].as_u64().unwrap());
        let p1 = pick(&sites(to), r["toSite"].as_u64().unwrap());
        assert!(!crosses(p0, p1, [0.0, 0.0, 400.0, 50.0]), "segment {p0:?}->{p1:?} runs through the header box: {r}");
        assert!(!crosses(p0, p1, [300.0, 100.0, 400.0, 150.0]), "segment {p0:?}->{p1:?} runs through the child box: {r}");
    }
}

#[test]
fn style_commands_given_nothing_to_set_are_refused() {
    let mut s = session();
    s.execute("insert.textBox", &json!({"text": "Hi", "rect": [50.0, 50.0, 200.0, 100.0]})).unwrap();
    for cmd in ["shape.line", "shape.effects", "picture.adjust", "format.paragraph", "format.margins"] {
        let rev = s.doc().unwrap().revision;
        let e = s.execute(cmd, &json!({})).unwrap_err().to_string();
        assert!(e.contains("given nothing to set") && e.contains(cmd), "{cmd}: {e}");
        assert_eq!(s.doc().unwrap().revision, rev, "{cmd} changed the deck");
    }
    let e = s.execute("shape.line", &json!({})).unwrap_err().to_string();
    assert!(e.contains("pass color, none, width, dash"), "{e}");
    // A key, even one that changes nothing visible, is something to set.
    s.execute("shape.line", &json!({"width": 2})).unwrap();
    s.execute("format.margins", &json!({"left": 5})).unwrap();
    // A null glow or soft edge clears it (No Glow, No Soft Edges): that is something to set.
    let fx = |s: &Session| s.doc().unwrap().selected_shapes()[0].effects.clone().unwrap_or_default();
    s.execute("shape.effects", &json!({"glow": 8, "softEdges": 5})).unwrap();
    assert!(fx(&s).glow.is_some() && fx(&s).soft_edge.is_some());
    s.execute("shape.effects", &json!({"glow": null})).unwrap();
    assert!(fx(&s).glow.is_none() && fx(&s).soft_edge.is_some());
    s.execute("shape.effects", &json!({"softEdges": null})).unwrap();
    assert!(fx(&s).soft_edge.is_none());
    // The Paragraph dialog's own fields are format.paragraphDialog's, and the refusal says so.
    for (k, v) in [("special", json!("hanging")), ("spaceBeforeKind", json!("pct")), ("indentRight", json!(10))] {
        let e = s.execute("format.paragraph", &json!({ k: v })).unwrap_err().to_string();
        assert!(e.contains("format.paragraphDialog") && e.contains(k), "{k}: {e}");
    }
    let e = s.execute("format.paragraph", &json!({"spaceBeforeKind": "pct"})).unwrap_err().to_string();
    assert!(e.contains("together with `spaceBefore`"), "{e}");
    // The palette lists only commands that run without arguments; these need one key.
    for cmd in ["shape.line", "shape.effects", "picture.adjust", "format.paragraph", "format.margins"] {
        let spec = crate::command_specs().iter().find(|c| c.id == cmd).unwrap();
        assert!(crate::cmd::needs_arguments(spec.params), "{cmd}: {}", spec.params);
    }
    s.execute("format.paragraphDialog", &json!({"special": "hanging", "specialBy": 18})).unwrap();
}

/// A call whose keys are all null sets nothing and is refused like an empty one, changing
/// nothing; one valid key is enough, nulls beside it ignored.
#[test]
fn style_commands_refuse_only_nulls_and_take_one_key() {
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 30, 30, 255])))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let mut s = session();
    let pic =
        s.execute("insert.picture", &json!({"data": cmd::base64_encode(&png), "name": "a.png", "rect": [100, 100, 40, 20]})).unwrap()["id"].clone();
    let text = s.execute("insert.textBox", &json!({"text": "Hi", "rect": [50, 300, 200, 100]})).unwrap()["id"].clone();
    let nulls = |keys: &[&str]| serde_json::Value::Object(keys.iter().map(|k| ((*k).to_string(), serde_json::Value::Null)).collect());
    for (cmd, id, keys, one) in [
        (
            "picture.adjust",
            &pic,
            &["brightness", "contrast", "saturation", "grayscale", "transparency", "reset"][..],
            json!({"brightness": 0.3, "contrast": null}),
        ),
        (
            "format.paragraph",
            &text,
            &["align", "indentLeft", "indentFirst", "spaceBefore", "spaceAfter", "lineSpacing", "lineSpacingPt"][..],
            json!({"align": "center", "spaceBefore": null}),
        ),
    ] {
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        let rev = s.doc().unwrap().revision;
        let e = s.execute(cmd, &nulls(keys)).unwrap_err().to_string();
        assert!(e.contains("given nothing to set") && e.contains(cmd), "{cmd}: {e}");
        assert_eq!(s.doc().unwrap().revision, rev, "{cmd}: only nulls changed the deck");
        s.execute(cmd, &one).unwrap_or_else(|e| panic!("{cmd} {one}: {e}"));
        assert_ne!(s.doc().unwrap().revision, rev, "{cmd}: one key set something");
    }
}

/// A size (or colour, bold…) set on a shape before it has any text survives the text that is
/// then set: text.set keeps the first run's properties, and an empty paragraph keeps them on its
/// end mark, which is what the agent's format.size then set_text sequence relies on.
#[test]
fn text_set_keeps_the_formatting_of_an_empty_shape() {
    let mut s = session();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 300, 60]})).unwrap()["id"].as_u64().unwrap();
    s.execute("format.size", &json!({"size": 30})).unwrap();
    s.execute("format.bold", &json!({"on": true})).unwrap();
    s.execute("text.set", &json!({"id": id, "text": "Hello"})).unwrap();
    let props =
        |s: &Session| s.doc().unwrap().shape(deckcraft_model::ShapeId(id as u32)).unwrap().text.as_ref().unwrap().paragraphs[0].runs[0].props.clone();
    let run = props(&s);
    assert_eq!((run.size, run.bold), (Some(30.0), Some(true)), "{run:?}");
    // Emptied and filled again: the empty paragraph's end mark carried the formatting.
    s.execute("text.set", &json!({"id": id, "text": ""})).unwrap();
    s.execute("text.set", &json!({"id": id, "text": "Again"})).unwrap();
    let run = props(&s);
    assert_eq!((run.size, run.bold), (Some(30.0), Some(true)), "after an empty text.set: {run:?}");
}

/// The same while editing the text: a bold set in the text editor of a shape with an empty body
/// (no paragraph at all) is what the next typed text gets.
#[test]
fn text_insert_keeps_the_formatting_set_in_an_empty_editor() {
    let mut s = session();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 300, 60]})).unwrap()["id"].as_u64().unwrap();
    s.edit(|doc, sel| {
        let sh = deckcraft_model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), deckcraft_model::ShapeId(id as u32)).unwrap();
        sh.text = Some(deckcraft_model::text::TextBody::default());
        Ok(())
    })
    .unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("format.bold", &json!({"on": true})).unwrap();
    s.execute("text.insert", &json!({"text": "Hi"})).unwrap();
    let run = s.doc().unwrap().shape(deckcraft_model::ShapeId(id as u32)).unwrap().text.as_ref().unwrap().paragraphs[0].runs[0].props.clone();
    assert_eq!(run.bold, Some(true), "{run:?}");
}

/// Font toggles on a selected table read the first selected cell, so the second Bold turns it off
/// again, also for a cell whose empty text got its paragraph from the first toggle.
#[test]
fn bold_toggles_on_a_selected_table_cell() {
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["", "b"], ["c", "d"]]));
    let bold = |s: &Session, r: usize, c: usize| {
        let st = s.doc().unwrap();
        let deckcraft_model::ShapeKind::Table(t) = &st.shape(id).unwrap().kind else { panic!("table") };
        let p = &t.cell(r, c).unwrap().text.paragraphs[0];
        p.runs.first().map_or(p.end_props.bold, |r| r.props.bold)
    };
    s.execute("table.selectCells", &json!({"id": id, "from": [0, 0], "to": [0, 1]})).unwrap();
    s.execute("format.bold", &json!({})).unwrap();
    assert_eq!((bold(&s, 0, 0), bold(&s, 0, 1)), (Some(true), Some(true)));
    assert_eq!(s.execute("format.state", &json!({})).unwrap()["bold"], json!(true));
    s.execute("format.bold", &json!({})).unwrap();
    assert_eq!((bold(&s, 0, 0), bold(&s, 0, 1)), (Some(false), Some(false)));
    assert_eq!(bold(&s, 1, 0), None, "cells outside the range keep their formatting");
}

#[test]
fn highlight_with_an_invalid_colour_is_rejected_and_keeps_the_highlight() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.execute("text.insert", &json!({"text": "ARCH"})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("format.highlight", &json!({"color": "yellow"})).unwrap();
    let has_highlight = |s: &mut Session| {
        let t = s.doc().unwrap().shape(ShapeId(title)).unwrap().text.clone().unwrap();
        t.paragraphs.iter().flat_map(|p| p.runs.iter()).any(|r| r.props.highlight.is_some())
    };
    assert!(has_highlight(&mut s));
    let r = s.execute("format.highlight", &json!({"color": "notacolour"}));
    assert!(matches!(r, Err(crate::EngineError::BadParams { .. })), "{r:?}");
    assert!(has_highlight(&mut s), "an invalid colour must not clear the highlight");
    s.execute("format.highlight", &json!({})).unwrap();
    assert!(!has_highlight(&mut s), "an absent colour clears the highlight");
}

#[test]
fn master_layout_placeholder_format_inherits() {
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let title_of = |shapes: &[model::Shape]| shapes.iter().find(|sh| sh.ph.as_ref().is_some_and(|p| p.kind.is_title())).map(|sh| sh.id.0).unwrap();
    let existing = title_of(&s.doc().unwrap().doc.slides[0].shapes);
    s.execute("view.slideMaster", &json!({"master": 0, "layout": 0})).unwrap();
    let layout_title = title_of(&s.doc().unwrap().doc.masters[0].layouts[0].shapes);
    s.execute("edit.select", &json!({"ids": [layout_title]})).unwrap();
    s.execute("format.font", &json!({"family": "Montserrat"})).unwrap();
    s.execute("format.align", &json!({"align": "right"})).unwrap();
    let st = s.execute("format.state", &json!({})).unwrap();
    assert_eq!(st["fontRef"], "Montserrat", "layout placeholder: {st}");
    s.execute("view.closeMaster", &json!({})).unwrap();
    s.execute("slide.new", &json!({"layout": "title"})).unwrap();
    let slide = s.doc().unwrap().selection.slide;
    let fresh = title_of(&s.doc().unwrap().doc.slides[slide].shapes);
    for (index, id) in [(slide, fresh), (0, existing)] {
        s.execute("slide.go", &json!({"index": index})).unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        let st = s.execute("format.state", &json!({})).unwrap();
        assert_eq!(st["fontRef"], "Montserrat", "slide placeholder {id}: {st}");
        assert_eq!(st["align"], "r", "slide placeholder {id}: {st}");
    }
}

#[test]
fn master_body_placeholder_format_keeps_per_level_formatting() {
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    let body_idx =
        s.doc().unwrap().doc.masters[0].shapes.iter().position(|sh| sh.ph.as_ref().is_some_and(|p| p.kind == model::PhType::Body)).unwrap();
    let id = {
        let st = s.doc_mut().unwrap();
        let sh = &mut std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut st.doc).masters[0]).shapes[body_idx];
        let mut body = model::TextBody::from_text("Alpha\nBeta");
        body.paragraphs[1].level = 1;
        for (l, size) in [(0u8, 32.0), (1, 28.0)] {
            let mut lvl = model::text::LevelStyle::default();
            lvl.run.size = Some(size);
            body.list_style.set(l, lvl);
        }
        sh.text = Some(body);
        sh.id
    };
    let level =
        |s: &Session, l: u8| s.doc().unwrap().doc.masters[0].shapes[body_idx].text.as_ref().unwrap().list_style.level(l).cloned().unwrap_or_default();
    // Bolding the level-2 paragraph reaches level 2 only.
    s.doc_mut().unwrap().selection.shapes = vec![id];
    s.doc_mut().unwrap().selection.text = Some(TextSel { shape: id, anchor: (1, 0), caret: (1, 4), cell: None, notes: false, line_end: None });
    s.execute("format.bold", &json!({"on": true})).unwrap();
    assert_eq!(level(&s, 1).run.bold, Some(true));
    for l in [0, 2, 3, 8] {
        assert_eq!(level(&s, l).run.bold, None, "level {}", l + 1);
    }
    // Grow and shrink step each level from its own size.
    s.doc_mut().unwrap().selection.text = None;
    // The text itself: a run's explicit size, else its level's effective size.
    let shown = |s: &Session| -> Vec<Option<f64>> {
        let st = s.doc().unwrap();
        let ctx = crate::cmd::text::ctx_for(&st.doc, &st.selection).unwrap();
        let sh = &st.doc.masters[0].shapes[body_idx];
        let body = sh.text.as_ref().unwrap();
        body.paragraphs.iter().map(|p| p.runs[0].props.size.or(deckcraft_model::resolve::level_style(&ctx, sh, p.level).run.size)).collect()
    };
    s.execute("format.grow", &json!({})).unwrap();
    assert_eq!((level(&s, 0).run.size, level(&s, 1).run.size), (Some(36.0), Some(32.0)));
    assert_eq!(shown(&s), vec![Some(36.0), Some(32.0)]);
    s.execute("format.shrink", &json!({})).unwrap();
    s.execute("format.shrink", &json!({})).unwrap();
    assert_eq!((level(&s, 0).run.size, level(&s, 1).run.size), (Some(28.0), Some(24.0)));
    assert_eq!(shown(&s), vec![Some(28.0), Some(24.0)]);
}

/// A `keepWidth` that is not a bool is refused, naming it, and the table is left alone, not read
/// as the default (the table growing by the new column).
#[test]
fn table_insert_column_refuses_a_keep_width_that_is_not_a_bool() {
    let mut s = session();
    let id = table_at(&mut s, &[280.0, 280.0, 280.0], json!([["a", "b", "c"]]));
    for (cmd, bad) in [("table.insertColumnRight", json!("false")), ("table.insertColumnLeft", json!(0))] {
        let err = s.execute(cmd, &json!({"id": id.0, "col": 1, "keepWidth": bad})).unwrap_err().to_string();
        assert!(err.contains("keepWidth") && err.contains(cmd), "{err}");
        let t = table_of(&s, id);
        assert_eq!(t.n_cols(), 3, "{cmd} changed the table: {:?}", t.cols);
        assert!((t.width() - 840.0).abs() < 1e-6, "width {}", t.width());
    }
}

#[test]
fn table_insert_column_with_keep_width_keeps_the_table_width_and_copies_the_neighbour_format() {
    let mut s = session();
    let id = table_at(&mut s, &[280.0, 280.0, 280.0], json!([["a", "b", "c"], ["d", "e", "f"]]));
    s.execute("table.cellFill", &json!({"id": id.0, "color": "#FF0000", "cells": [[0, 2], [1, 2]]})).unwrap();
    s.execute("table.cellMargins", &json!({"id": id.0, "left": 20, "right": 20, "top": 5, "bottom": 5, "cells": [[0, 2]]})).unwrap();
    s.execute("table.cellAlign", &json!({"id": id.0, "anchor": "bottom", "cells": [[0, 2]]})).unwrap();
    s.execute("edit.select", &json!({"ids": [id.0]})).unwrap();
    s.execute("table.selectCells", &json!({"from": [0, 2], "to": [1, 2]})).unwrap();
    s.execute("format.bold", &json!({"on": true})).unwrap();
    // Right of the last column: four columns in the same 840 pt, the new one as wide as its
    // neighbour, the others shrunk to make room.
    s.execute("table.insertColumnRight", &json!({"id": id.0, "col": 2, "keepWidth": true})).unwrap();
    let t = table_of(&s, id);
    assert_eq!(t.n_cols(), 4);
    assert!((t.width() - 840.0).abs() < 1e-6, "width {}", t.width());
    assert!(t.cols.iter().all(|w| (w - 210.0).abs() < 1e-6), "{:?}", t.cols);
    let x = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
    assert!((x.w - 840.0).abs() < 1e-6, "frame {}", x.w);
    // The new cells take the neighbour's explicit formatting.
    let new = t.cell(0, 3).unwrap();
    assert_eq!(new.fill, Some(deckcraft_model::Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0)))));
    assert_eq!(new.margins, Some([20.0, 20.0, 5.0, 5.0]));
    assert_eq!(new.anchor, Some(deckcraft_model::text::Anchor::Bottom));
    assert_eq!(new.text.text(), "", "the new cell is empty");
    let bold = new.text.paragraphs.first().map(|p| p.end_props.bold.or(p.def_props.bold));
    assert_eq!(bold, Some(Some(true)), "the neighbour's bold carries over: {:?}", new.text);
    assert_eq!(t.cell(1, 3).unwrap().fill, t.cell(1, 2).unwrap().fill);
    // Left of the first column: the neighbour is the old first column.
    s.execute("table.insertColumnLeft", &json!({"id": id.0, "col": 0, "keepWidth": true})).unwrap();
    let t = table_of(&s, id);
    assert_eq!(t.n_cols(), 5);
    assert!((t.width() - 840.0).abs() < 1e-6, "width {}", t.width());
    assert_eq!(t.cell(0, 1).unwrap().text.text(), "a");
    assert_eq!(t.cell(0, 0).unwrap().fill, None);
    // keepWidth: false grows the table by the neighbour's width, as before.
    s.execute("table.insertColumnRight", &json!({"id": id.0, "col": 4, "keepWidth": false})).unwrap();
    let t = table_of(&s, id);
    assert_eq!(t.n_cols(), 6);
    assert!((t.width() - 840.0 - 168.0).abs() < 1e-6, "width {}", t.width());
    // The insertion is journaled as called, and each one is a single undo step back to the table
    // as it was: the columns, their widths and the frame.
    let (jid, jp) = s.journal.last().cloned().unwrap();
    assert_eq!(jid, "table.insertColumnRight");
    assert_eq!(jp["keepWidth"], json!(false), "{jp}");
    s.execute("edit.undo", &json!({})).unwrap();
    let t = table_of(&s, id);
    assert_eq!(t.n_cols(), 5);
    assert!((t.width() - 840.0).abs() < 1e-6, "width {}", t.width());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let t = table_of(&s, id);
    assert_eq!(t.n_cols(), 3);
    assert!(t.cols.iter().all(|w| (w - 280.0).abs() < 1e-6), "{:?}", t.cols);
    assert_eq!(t.cell(0, 2).unwrap().text.text(), "c");
    let x = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
    assert!((x.w - 840.0).abs() < 1e-6, "frame {}", x.w);
}

#[test]
fn table_insert_column_beside_a_merge_copies_the_anchor_format() {
    let mut s = session();
    let id = table_at(&mut s, &[280.0, 280.0, 280.0], json!([["a", "b", "c"], ["d", "e", "f"]]));
    s.execute("table.cellFill", &json!({"id": id.0, "color": "#FF0000", "cells": [[0, 0]]})).unwrap();
    s.execute("table.merge", &json!({"id": id.0, "from": [0, 0], "to": [0, 1]})).unwrap();
    // Right of the merge: the neighbour column holds the covered cell, but the anchor shows.
    s.execute("table.insertColumnRight", &json!({"id": id.0, "col": 1})).unwrap();
    let t = table_of(&s, id);
    assert!(t.cell(0, 1).unwrap().h_merge, "the merge stays put");
    assert_eq!(t.cell(0, 2).unwrap().fill, t.cell(0, 0).unwrap().fill);
    assert!(t.cell(0, 2).unwrap().fill.is_some());
}

#[test]
fn table_insert_column_beside_a_two_row_merge_copies_the_anchor_format() {
    let mut s = session();
    let id = table_at(&mut s, &[280.0, 280.0, 280.0], json!([["a", "b", "c"], ["d", "e", "f"]]));
    s.execute("table.cellFill", &json!({"id": id.0, "color": "#FF0000", "cells": [[0, 0]]})).unwrap();
    s.execute("table.merge", &json!({"id": id.0, "from": [0, 0], "to": [1, 1]})).unwrap();
    s.execute("table.insertColumnRight", &json!({"id": id.0, "col": 1})).unwrap();
    let t = table_of(&s, id);
    assert!(t.cell(1, 1).unwrap().h_merge && t.cell(1, 1).unwrap().v_merge, "the merge stays put");
    assert!(t.cell(0, 2).unwrap().fill.is_some());
    assert_eq!(t.cell(1, 2).unwrap().fill, t.cell(0, 0).unwrap().fill);
}

/// A table near the slide's right edge, with no room for another column: by default an inserted
/// column widens it past the edge (the frame keeps its left and grows), and `keepWidth: true`
/// keeps it on the slide.
#[test]
fn table_insert_column_near_the_slide_edge_grows_past_it_unless_it_keeps_its_width() {
    let mut s = session();
    let id = table_at(&mut s, &[280.0, 280.0, 280.0], json!([["a", "b", "c"]]));
    let slide_w = s.doc().unwrap().doc.slide_size.width;
    let frame = |s: &Session| s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
    let before = frame(&s);
    assert!(before.x + before.w <= slide_w && before.x + before.w + 280.0 > slide_w, "another column won't fit: {before:?}");
    s.execute("table.insertColumnRight", &json!({"id": id.0, "col": 2})).unwrap();
    assert_eq!(table_of(&s, id).n_cols(), 4);
    let grown = frame(&s);
    assert!((grown.x - before.x).abs() < 1e-6 && (grown.w - 1120.0).abs() < 1e-6, "{grown:?}");
    assert!(grown.x + grown.w > slide_w, "past the edge");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("table.insertColumnRight", &json!({"id": id.0, "col": 2, "keepWidth": true})).unwrap();
    let kept = frame(&s);
    assert_eq!(table_of(&s, id).n_cols(), 4);
    assert!((kept.x - before.x).abs() < 1e-6 && (kept.w - before.w).abs() < 1e-6, "{kept:?}");
    assert!(kept.x + kept.w <= slide_w, "still on the slide");
}

/// An inserted column is as wide as its neighbour and widens the table by that amount; the
/// other widths stay. Deleting a column narrows the table by its width, the others untouched.
#[test]
fn table_insert_and_delete_column_leave_other_widths_alone() {
    let mut s = session();
    let id = table_at(&mut s, &[160.0, 234.0, 235.0, 235.0], json!([["a", "b", "c", "d"]]));
    for (cmd, col, at, wide) in [("table.insertColumnRight", 0, 1, 160.0), ("table.insertColumnLeft", 3, 3, 235.0)] {
        let before = table_of(&s, id).cols.clone();
        let w0 = table_of(&s, id).width();
        s.execute(cmd, &json!({"id": id.0, "col": col})).unwrap();
        let t = table_of(&s, id);
        let mut want = before.clone();
        want.insert(at, wide);
        assert_eq!(t.cols, want, "{cmd}");
        assert!((t.width() - w0 - wide).abs() < 1e-6, "{cmd} width {}", t.width());
        let x = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
        assert!((x.w - t.width()).abs() < 1e-6, "{cmd} frame {}", x.w);
    }
    let before = table_of(&s, id).cols.clone();
    s.execute("table.deleteColumn", &json!({"id": id.0, "col": 1})).unwrap();
    let t = table_of(&s, id);
    let mut want = before.clone();
    let gone = want.remove(1);
    assert_eq!(t.cols, want);
    assert!((t.width() - (before.iter().sum::<f64>() - gone)).abs() < 1e-6);
    let x = s.doc().unwrap().shape(id).unwrap().xfrm.unwrap();
    assert!((x.w - t.width()).abs() < 1e-6, "frame {}", x.w);
}

#[test]
fn table_edits_past_the_cell_cap_are_refused_not_trimmed() {
    use deckcraft_model::table::{MAX_CELLS, Row};
    let mut s = session();
    let id = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let cols = 200;
    let rows = MAX_CELLS / cols;
    let big = deckcraft_model::Table {
        cols: vec![1.0; cols],
        rows: vec![Row { height: 1.0, cells: vec![Default::default(); cols] }; rows],
        ..Default::default()
    };
    for sl in std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).slides.iter_mut() {
        for sh in std::sync::Arc::make_mut(sl).shapes.iter_mut() {
            if sh.id == id {
                sh.kind = deckcraft_model::ShapeKind::Table(big.clone());
            }
        }
    }
    for cmd in ["table.insertRowAbove", "table.insertRowBelow"] {
        let e = s.execute(cmd, &json!({"id": id.0, "row": 0})).unwrap_err().to_string();
        assert!(e.contains("cell limit"), "{cmd}: {e}");
    }
    let e = s.execute("table.insertColumnLeft", &json!({"id": id.0, "col": 0})).unwrap_err().to_string();
    assert!(e.contains("cell limit"), "{e}");
    assert_eq!(table_of(&s, id), big, "a refused insert leaves every row in place");
    // A table already over the cap is refused too, not trimmed behind a success.
    let huge = deckcraft_model::Table { rows: vec![Row { height: 1.0, cells: vec![Default::default(); cols] }; rows + 1], ..big.clone() };
    for sl in std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).slides.iter_mut() {
        for sh in std::sync::Arc::make_mut(sl).shapes.iter_mut() {
            if sh.id == id {
                sh.kind = deckcraft_model::ShapeKind::Table(huge.clone());
            }
        }
    }
    assert!(s.execute("table.deleteRow", &json!({"id": id.0, "row": 0})).is_err());
    assert_eq!(table_of(&s, id).n_rows(), rows + 1);
}

/// #2059: Decrease Font Size (Ctrl+[, Cmd+Shift+,) steps down one size at a time from any size:
/// PowerPoint's list up to 96, then 8 points at a time above it, as Increase Font Size steps up.
/// A size above 66 used to shrink straight to 66.
#[test]
fn shrinking_a_large_font_steps_down_one_size_at_a_time() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 420.0, 160.0], "text": "Big"})).unwrap();
    let id = deckcraft_model::ShapeId(u32::try_from(r["id"].as_u64().unwrap()).unwrap());
    let size = |s: &Session| s.doc().unwrap().shape(id).unwrap().text.as_ref().unwrap().paragraphs[0].runs[0].props.size;
    s.execute("format.size", &json!({"size": 120})).unwrap();
    let mut down = vec![];
    for _ in 0..9 {
        s.execute("format.shrink", &json!({})).unwrap();
        down.push(size(&s).unwrap());
    }
    assert_eq!(down, [112.0, 104.0, 96.0, 88.0, 80.0, 72.0, 66.0, 60.0, 54.0]);
    let mut up = vec![];
    for _ in 0..7 {
        s.execute("format.grow", &json!({})).unwrap();
        up.push(size(&s).unwrap());
    }
    assert_eq!(up, [60.0, 66.0, 72.0, 80.0, 88.0, 96.0, 104.0]);
    // A size between list steps goes to the next one down, and one past the top steps 8 at most.
    s.execute("format.size", &json!({"size": 99})).unwrap();
    s.execute("format.shrink", &json!({})).unwrap();
    assert_eq!(size(&s), Some(96.0));
    s.execute("format.size", &json!({"size": 150})).unwrap();
    s.execute("format.shrink", &json!({})).unwrap();
    assert_eq!(size(&s), Some(142.0));
}

/// A shape named many times in one edit is edited once and not copied per mention.
#[test]
fn repeated_target_ids_edit_the_shape_once() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 300, 100], "text": "x".repeat(100_000)})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let edited = s.execute("shape.fill", &json!({"ids": vec![id; 50_000], "color": "#ff0000"})).unwrap();
    assert_eq!(edited, json!(1));
    let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
    assert_eq!(v["shape"]["fill"]["color"]["base"]["rgb"], json!({"a": 255, "b": 0, "g": 0, "r": 255}));
}

#[test]
fn many_distinct_fonts_are_listed_once_each_without_a_quadratic_scan() {
    // 30,000 runs in 15,000 families, each written twice in different case.
    let mut p = deckcraft_model::Presentation::default();
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    let mut body = deckcraft_model::text::TextBody::from_text("x");
    let run = body.paragraphs[0].runs[0].clone();
    body.paragraphs[0].runs = (0..30_000)
        .map(|i| {
            let mut r = run.clone();
            let name = format!("Qqq Font {}", i / 2);
            r.props.font = Some(if i % 2 == 0 { name } else { name.to_uppercase() });
            r
        })
        .collect();
    slide.shapes[0].text = Some(body);
    let used = crate::fonts::used_fonts(&p);
    assert_eq!(used.iter().filter(|f| f.starts_with("Qqq Font ")).count(), 15_000);
    assert_eq!(crate::fonts::missing_fonts(&p).iter().filter(|f| f.to_ascii_lowercase().starts_with("qqq font ")).count(), 15_000);
}

#[test]
fn slide_master_view_rejects_invalid_indices() {
    let mut s = Session::with_new();
    for p in [json!({"master": -1}), json!({"master": 0.5}), json!({"master": 0, "layout": -1}), json!({"master": 0, "layout": 1.5})] {
        let r = s.execute("view.slideMaster", &p);
        assert!(r.is_err(), "invalid index accepted for {p}: {r:?}");
    }
    assert!(s.execute("view.slideMaster", &json!({})).is_ok());
    assert!(s.execute("view.slideMaster", &json!({"master": 0})).is_ok());
}

#[test]
fn presentation_save_refuses_export_destinations_without_losing_unsaved_work() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::with_new();
    s.recovery_dir = Some(dir.join("recovery"));
    let original = dir.join("original.deckcraft").to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": original})).unwrap();
    s.execute("slide.notes", &json!({"text": "Only the editable copy keeps these notes"})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let (doc, baseline, path, undo, redo) =
        (st.doc.clone(), serde_json::to_value(&st.saved_doc).unwrap(), st.path.clone(), st.history.undo.len(), st.history.redo.len());
    let checkpoint = s.recovery_dir.as_ref().unwrap().join(format!("{}.deckcraft", st.uid));
    let checkpoint_bytes = std::fs::read(&checkpoint).unwrap();
    for command in ["file.save", "file.saveAs", "file.saveTemplate"] {
        for extension in ["txt", "md", "rtf", "pdf", "gif", "png", "jpg", "jpeg"] {
            let destination = dir.join(format!("copy.{extension}"));
            std::fs::write(&destination, b"existing destination").unwrap();
            for explicit_format in [false, true] {
                let mut params = json!({"path": destination.to_string_lossy()});
                if explicit_format {
                    params["format"] = json!(crate::cmd::file::format_for_path(&destination.to_string_lossy()));
                }
                let error = s.execute(command, &params).unwrap_err();
                assert!(error.to_string().contains("Export"), "{command} {extension}: {error}");
                assert_eq!(std::fs::read(&destination).unwrap(), b"existing destination");
                let st = s.doc().unwrap();
                assert!(std::sync::Arc::ptr_eq(&st.doc, &doc));
                assert_eq!(serde_json::to_value(&st.saved_doc).unwrap(), baseline);
                assert_eq!(st.path, path);
                assert!(st.is_dirty());
                assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, redo));
                assert_eq!(std::fs::read(&checkpoint).unwrap(), checkpoint_bytes);
            }
        }
    }
    // Export and Save Bytes remain serialization/copy operations, not presentation saves.
    let destination = dir.join("export.txt");
    s.execute("file.export", &json!({"path": destination.to_string_lossy()})).unwrap();
    assert!(!std::fs::read(destination).unwrap().is_empty());
    let bytes = s.execute("file.saveBytes", &json!({"format": "txt"})).unwrap();
    assert!(bytes["bytes"].as_u64().unwrap() > 0);
    assert!(s.doc().unwrap().is_dirty());
    assert_eq!(s.doc().unwrap().path, path);
    assert_eq!(serde_json::to_value(&s.doc().unwrap().saved_doc).unwrap(), baseline);
    assert_eq!(std::fs::read(&checkpoint).unwrap(), checkpoint_bytes);
    // A real presentation save establishes the baseline and removes its checkpoint.
    s.execute("file.save", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    assert!(!checkpoint.exists());
    let reopened = crate::cmd::file::open_presentation(&original, &std::fs::read(&original).unwrap()).unwrap();
    assert_eq!(reopened.slides[0].notes.text(), doc.slides[0].notes.text());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refused_presentation_saves_preserve_ime_until_an_accepted_save() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-ime-policy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for command in ["file.save", "file.saveAs", "file.saveTemplate"] {
        let mut s = session();
        let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
        s.execute("text.edit", &json!({"id": title})).unwrap();
        s.compose_text("한글", None).unwrap();
        let st = s.doc().unwrap();
        let (doc, baseline, undo, redo, revision) = (st.doc.clone(), st.saved_doc.clone(), st.history.undo.len(), st.history.redo.len(), st.revision);
        let settles = s.composition_settles();
        for params in [
            json!({"path": dir.join("copy.txt").to_string_lossy()}),
            json!({"format": "txt"}),
            json!({"path": dir.join("copy.pptx").to_string_lossy(), "format": "potx"}),
        ] {
            assert!(s.execute(command, &params).is_err(), "{command}: {params}");
            let st = s.doc().unwrap();
            assert!(std::sync::Arc::ptr_eq(&st.doc, &doc));
            assert!(std::sync::Arc::ptr_eq(&st.saved_doc, &baseline));
            assert_eq!((st.history.undo.len(), st.history.redo.len(), st.revision), (undo, redo, revision));
            assert!(st.composition.is_some(), "{command} must leave the preedit active");
            assert_eq!(s.composition_settles(), settles);
        }
        if command == "file.save" {
            s.doc_mut().unwrap().path = Some(dir.join("legacy.txt").to_string_lossy().into_owned());
            assert!(s.execute(command, &json!({})).is_err());
            assert!(s.doc().unwrap().composition.is_some());
            assert_eq!(s.doc().unwrap().history.undo.len(), undo);
            assert_eq!(s.composition_settles(), settles);
        }
        let path = dir.join(format!("{}.deckcraft", command.replace('.', "-")));
        s.execute(command, &json!({"path": path.to_string_lossy()})).unwrap();
        let st = s.doc().unwrap();
        assert!(st.composition.is_none());
        assert_eq!(st.history.undo.len(), undo + 1);
        assert!(s.composition_settles() > settles);
        assert!(!st.is_dirty());
        let saved = deckcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved.slides[0].shapes[0].text.as_ref().unwrap().text(), "한글");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(title_text(&s), "");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_an_imported_outline_does_not_overwrite_it_or_clear_changes() {
    let dir = std::env::temp_dir().join(format!("deckcraft-import-save-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for extension in ["txt", "md", "rtf"] {
        let path = dir.join(format!("imported.{extension}"));
        let original = if extension == "rtf" { b"{\\rtf1 Original title\\par}".as_slice() } else { b"Original title\n\tOriginal body\n" };
        std::fs::write(&path, original).unwrap();
        let mut s = Session::new();
        s.execute("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        assert!(s.doc().unwrap().path.is_none(), "an ordinary outline import has no presentation association");
        assert_eq!(s.execute("file.save", &json!({})).unwrap()["needsPath"], true);
        // Also protect sessions carrying an outline association from an earlier Save,
        // a host or recovery: implicit Save must validate that destination too.
        s.doc_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
        s.execute("slide.notes", &json!({"text": "Unsaved notes"})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let association = s.doc().unwrap().path.clone();
        let error = s.execute("file.save", &json!({})).unwrap_err();
        assert!(error.to_string().contains("Export"), "{extension}: {error}");
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc));
        assert_eq!(s.doc().unwrap().path, association);
        assert!(s.doc().unwrap().is_dirty());
        let saved = dir.join(format!("converted-{extension}.pptx"));
        s.execute("file.saveAs", &json!({"path": saved.to_string_lossy(), "format": "pptx"})).unwrap();
        assert!(!s.doc().unwrap().is_dirty());
        assert_eq!(s.doc().unwrap().path.as_deref(), Some(saved.to_str().unwrap()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pathless_save_rejects_export_formats_before_requesting_a_destination() {
    for command in ["file.save", "file.saveAs", "file.saveTemplate"] {
        let mut s = Session::with_new();
        s.execute("slide.notes", &json!({"text": "Unsaved notes"})).unwrap();
        s.ui_requests.clear();
        let error = s.execute(command, &json!({"format": "txt"})).unwrap_err();
        assert!(error.to_string().contains("Export"), "{command}: {error}");
        assert!(s.ui_requests.is_empty(), "a refused export must not request a presentation save");
        assert!(s.doc().unwrap().is_dirty());
        let result = s.execute(command, &json!({})).unwrap();
        assert_eq!(result["needsPath"], true);
        assert!(s.doc().unwrap().is_dirty());
    }
}

#[test]
fn save_to_image_path_is_an_error_not_zip_bytes() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-img-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (cmd, name) in [("file.save", "a.png"), ("file.saveAs", "a.jpg"), ("file.save", "a.jpeg")] {
        let mut s = Session::new();
        sample::open_sample(&mut s).unwrap();
        let path = dir.join(name).to_string_lossy().to_string();
        let before = s.doc().unwrap().path.clone();
        assert!(s.execute(cmd, &json!({"path": path})).is_err(), "{cmd} {name} should fail");
        assert!(!std::path::Path::new(&path).exists(), "{name} must not be written");
        assert_eq!(s.doc().unwrap().path, before);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsupported_save_paths_are_refused_and_write_nothing() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["a.pptm", "a.ppt", "a.pot", "a.potm", "a.pps", "a.ppsm", "a.odp", "a.xml", "a.svg", "a.bmp", "a"] {
        let mut s = Session::new();
        sample::open_sample(&mut s).unwrap();
        let path = dir.join(name).to_string_lossy().to_string();
        let before = s.doc().unwrap().path.clone();
        let err = s.execute("file.saveAs", &json!({"path": path})).unwrap_err();
        assert!(err.to_string().contains("cannot save"), "{name}: {err}");
        assert!(!std::path::Path::new(&path).exists(), "{name} must not be written");
        assert_eq!(s.doc().unwrap().path, before, "{name}: the document keeps its path");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsupported_paths_are_refused_even_with_an_explicit_format() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-ext-fmt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("a.pptm").to_string_lossy().to_string();
    let err = s.execute("file.saveAs", &json!({"path": path, "format": "pptx"})).unwrap_err();
    assert!(err.to_string().contains("cannot save"), "{err}");
    assert!(!std::path::Path::new(&path).exists(), "the path guard wins over the explicit format");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsupported_extensionless_save_is_refused_even_with_an_explicit_format() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-extless-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("no-extension").to_string_lossy().to_string();
    let err = s.execute("file.saveAs", &json!({"path": path, "format": "pptx"})).unwrap_err();
    assert!(err.to_string().contains("cannot save"), "{err}");
    assert!(!std::path::Path::new(&path).exists(), "the path guard wins over the explicit format");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_bytes_rejects_an_unknown_format() {
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let err = s.execute("file.saveBytes", &json!({"format": "odp"})).unwrap_err();
    assert!(err.to_string().contains("unknown save format"), "{err}");
    assert!(s.execute("file.saveBytes", &json!({"format": "deckcraft"})).is_ok());
}

#[test]
fn unsupported_export_paths_are_refused() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("a.pptm").to_string_lossy().to_string();
    assert!(s.execute("file.export", &json!({"path": path})).is_err());
    assert!(!std::path::Path::new(&path).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extensionless_export_with_an_explicit_format_still_writes() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-fmt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("out").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path, "format": "png", "slide": 0})).unwrap();
    let written = dir.join("out.png");
    assert!(std::fs::read(&written).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"), "the extensionless png export writes out.png");
    assert!(!std::path::Path::new(&path).exists(), "nothing is written under the bare name");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn explicit_export_format_must_match_the_path() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-mismatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    for (name, format) in [("a.pptm", "pptx"), ("a.pptm", "deckcraft"), ("a.pptx", "deckcraft")] {
        let path = dir.join(name).to_string_lossy().to_string();
        std::fs::write(&path, b"sentinel").unwrap();
        let err = s.execute("file.export", &json!({"path": path, "format": format})).unwrap_err();
        assert!(err.to_string().contains("does not match"), "{name} as {format}: {err}");
        assert_eq!(std::fs::read(&path).unwrap(), b"sentinel", "{name}: the existing file is untouched");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mismatched_export_leaves_the_destination_untouched() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-mismatch-file-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();

    // A writable extension that names a different writer.
    let png = dir.join("slide.png").to_string_lossy().to_string();
    std::fs::write(&png, b"sentinel").unwrap();
    let err = s.execute("file.export", &json!({"path": png, "format": "jpeg", "slide": 0})).unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
    assert_eq!(std::fs::read(&png).unwrap(), b"sentinel", "no JPEG bytes under the PNG name");

    // A concrete extension with no writer of its own.
    let svg = dir.join("x.svg").to_string_lossy().to_string();
    std::fs::write(&svg, b"sentinel").unwrap();
    let err = s.execute("file.export", &json!({"path": svg, "format": "png", "slide": 0})).unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
    assert_eq!(std::fs::read(&svg).unwrap(), b"sentinel", "no PNG bytes under the SVG name");

    // An extension DeckCraft does not write, and no file to replace.
    let odp = dir.join("deck.odp").to_string_lossy().to_string();
    let err = s.execute("file.export", &json!({"path": odp, "format": "pptx"})).unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
    assert!(!std::path::Path::new(&odp).exists(), "a refused export creates nothing");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn extensionless_and_alias_export_formats_still_write() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();

    let out = dir.join("out").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": out, "format": "png", "slide": 0})).unwrap();
    assert!(std::fs::read(dir.join("out.png")).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"), "an extensionless png export writes PNG bytes to out.png");
    assert!(!std::path::Path::new(&out).exists(), "nothing is written under the bare name");

    let jpg = dir.join("photo.jpeg").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": jpg, "format": "jpg", "slide": 0})).unwrap();
    assert!(std::fs::read(&jpg).unwrap().starts_with(b"\xFF\xD8\xFF"), "the jpg alias writes JPEG bytes");

    let txt = dir.join("outline.txt").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": txt, "format": "outline"})).unwrap();
    assert!(std::fs::read(&txt).unwrap().windows(2).any(|w| w == b"\r\n"), "the outline alias writes CRLF to .txt");

    let pptx = dir.join("deck.pptx").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": pptx, "format": "pptx"})).unwrap();
    assert!(std::fs::read(&pptx).unwrap().starts_with(b"PK"), "a matching extension still writes");

    let pdf = dir.join("out-pdf").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": pdf, "format": "pdf"})).unwrap();
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"), "an extensionless pdf export writes PDF bytes");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn supported_paths_still_save() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-ok-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["a.pptx", "a.potx", "a.ppsx", "a.deckcraft"] {
        let mut s = Session::new();
        sample::open_sample(&mut s).unwrap();
        let path = dir.join(name).to_string_lossy().to_string();
        s.execute("file.saveAs", &json!({"path": path})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.is_empty(), "{name}");
        assert!(bytes.starts_with(b"PK"), "{name}: not a ZIP");
        assert!(!s.doc().unwrap().is_dirty());
        assert_eq!(s.doc().unwrap().path.as_deref(), Some(path.as_str()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn explicit_save_format_must_match_the_path() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-mismatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("a.pptx").to_string_lossy().to_string();
    std::fs::write(&path, b"sentinel").unwrap();
    let before = s.doc().unwrap().path.clone();
    let err = s.execute("file.saveAs", &json!({"path": path, "format": "deckcraft"})).unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel", "the existing file is untouched");
    assert_eq!(s.doc().unwrap().path, before, "the document keeps its path");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn existing_unsupported_destination_is_untouched() {
    let dir = std::env::temp_dir().join(format!("deckcraft-save-existing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("a.pptm").to_string_lossy().to_string();
    std::fs::write(&path, b"sentinel").unwrap();
    let before = s.doc().unwrap().path.clone();
    let err = s.execute("file.saveAs", &json!({"path": path})).unwrap_err();
    assert!(err.to_string().contains("cannot save"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel", "the existing file is untouched");
    assert_eq!(s.doc().unwrap().path, before, "the document keeps its path");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn explicit_txt_format_is_allowed_for_a_txt_export_path() {
    let dir = std::env::temp_dir().join(format!("deckcraft-export-txt-alias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    sample::open_sample(&mut s).unwrap();
    let path = dir.join("outline.txt").to_string_lossy().to_string();
    s.execute("file.export", &json!({"path": path, "format": "txt"})).unwrap();
    assert!(!std::fs::read(&path).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `shape.connect` glues to a shape inside a group, as PowerPoint does: the connector's
/// end is set to the grouped shape and follows it when the group moves. The glue was dropped at
/// once (the end stayed `None`) because rerouting only looked at the slide's top-level shapes,
/// and the sites of a grouped shape were computed in the group's child space.
#[test]
fn shape_connect_glues_to_a_shape_inside_a_group() {
    use deckcraft_model::{ShapeId, ShapeKind};
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 200, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let g = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 10, 100, 50]})).unwrap()["id"].as_u64().unwrap();
    let glue = |s: &Session, id: u64| {
        let st = s.doc().unwrap();
        match st.shape(ShapeId(id as u32)).unwrap().kind {
            ShapeKind::Connector { start, end } => (start.map(|(i, _)| i.0 as u64), end.map(|(i, _)| i.0 as u64)),
            _ => (None, None),
        }
    };
    let near = |p: deckcraft_geom::Point, x: f64, y: f64| (p.x - x).abs() < 1e-6 && (p.y - y).abs() < 1e-6;
    // A new connector into the group.
    let r = s.execute("shape.connect", &json!({"from": c, "to": a})).unwrap();
    let k = r["id"].as_u64().unwrap();
    assert_eq!(glue(&s, k), (Some(c), Some(a)), "{r}");
    let (p0, p1) = line_ends(&s, k);
    assert!(near(p0, 400.0, 35.0), "from C's left site: {p0:?}");
    assert!(near(p1, 110.0, 35.0), "to A's right site in slide space: {p1:?}");
    s.execute("shape.move", &json!({"ids": [g], "dy": 100})).unwrap();
    assert_eq!(glue(&s, k), (Some(c), Some(a)), "the glue survives the move");
    let (_, p1) = line_ends(&s, k);
    assert!(near(p1, 110.0, 135.0), "the connector follows the grouped shape: {p1:?}");
    // Re-gluing an existing line with `id`.
    let l = s.execute("shape.insert", &json!({"preset": "straightConnector1", "rect": [600, 400, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("shape.connect", &json!({"id": l, "from": c, "to": b})).unwrap();
    assert_eq!(r["id"], l, "{r}");
    assert_eq!(glue(&s, l), (Some(c), Some(b)), "{r}");
    let (_, p1) = line_ends(&s, l);
    assert!(near(p1, 110.0, 325.0), "to B's right site (C is mostly to its right) in slide space, B moved with the group: {p1:?}");
    s.execute("shape.move", &json!({"ids": [g], "dx": 50})).unwrap();
    assert_eq!(glue(&s, l), (Some(c), Some(b)));
    let (_, p1) = line_ends(&s, l);
    assert!(near(p1, 160.0, 325.0), "{p1:?}");
    // shape.sites answers in slide space, as shape.connect uses them: A's right site, A moved
    // with the group.
    let v = s.execute("shape.sites", &json!({"id": a})).unwrap();
    assert!(
        v.as_array().unwrap().iter().any(|q| near(deckcraft_geom::Point::new(q[0].as_f64().unwrap(), q[1].as_f64().unwrap()), 160.0, 135.0)),
        "{v}"
    );
    // A line inside a group is refused as `id`: its ends would be written in slide space into
    // the group's space, and rerouting does not follow grouped connectors.
    let m = s.execute("shape.insert", &json!({"preset": "line", "rect": [600, 300, 50, 0]})).unwrap()["id"].as_u64().unwrap();
    let n = s.execute("shape.insert", &json!({"preset": "rect", "rect": [600, 450, 50, 50]})).unwrap()["id"].as_u64().unwrap();
    s.execute("arrange.group", &json!({"ids": [m, n]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("shape.connect", &json!({"id": m, "from": c, "to": b})).unwrap_err().to_string();
    assert!(e.contains("inside a group"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changed");
    // A grouped shape that is not a line is refused as not a line, not as a grouped line.
    let e = s.execute("shape.connect", &json!({"id": n, "from": c, "to": b})).unwrap_err().to_string();
    assert!(e.contains("not a line"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changed");
}

#[test]
fn flip_is_refused_on_a_smartart_graphic_and_leaves_it_a_graphic() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.textBox", &json!({"text": "Goals\nRevenue"})).unwrap();
    let gid = s.execute("smartArt.fromText", &json!({"kind": "blockList"})).unwrap()["id"].as_u64().unwrap();
    for cmd in ["arrange.flipHorizontal", "arrange.flipVertical", "shape.flip"] {
        let e = s.execute(cmd, &json!({"ids": [gid]})).unwrap_err().to_string();
        assert!(e.contains("Diagram") && e.contains("smartArt.layout"), "{cmd}: {e}");
    }
    // Grouped with another shape it cannot be flipped either: ungrouping would hand it the flip.
    let other = s.execute("insert.textBox", &json!({"text": "x"})).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("arrange.group", &json!({"ids": [gid, other]})).unwrap()["id"].as_u64().unwrap();
    let e = s.execute("shape.flip", &json!({"ids": [group]})).unwrap_err().to_string();
    assert!(e.contains("Diagram"), "{e}");
    s.execute("arrange.ungroup", &json!({"ids": [group]})).unwrap();
    // Still a SmartArt graphic: smartArt commands keep working.
    s.execute("smartArt.layout", &json!({"id": gid, "kind": "cycle"})).unwrap();
    // Ordinary shapes still flip.
    let b = s.execute("insert.textBox", &json!({"text": "x"})).unwrap();
    let id = b["id"].as_u64().unwrap();
    assert_eq!(s.execute("arrange.flipHorizontal", &json!({"ids": [id]})).unwrap(), json!(1));
}

/// Table cell commands refuse a `cells` that is not a list of [row, col] cells in the table,
/// instead of dropping the entry or reading the list as absent (which acts on the selection).
#[test]
fn table_cell_commands_refuse_a_malformed_cells_list() {
    let mut s = session();
    let t = table_at(&mut s, &[100.0, 100.0], json!([["a", "b"], ["c", "d"]]));
    let rev = s.doc().unwrap().revision;
    for cells in [
        json!([[-1, 0]]),
        json!([[0]]),
        json!([[0, 0], "x"]),
        json!([[0, 0, "x"]]),
        json!([[0, 2]]),
        json!([[0, u64::MAX]]),
        json!("0,0"),
        json!({"0": 0}),
    ] {
        for (cmd, extra) in [
            ("table.cellFill", json!({"color": "#FF0000"})),
            ("table.cellMargins", json!({"left": 4})),
            ("table.cellAlign", json!({"align": "center"})),
            ("table.borders", json!({"which": "right"})),
        ] {
            let mut p = extra.clone();
            p["id"] = json!(t);
            p["cells"] = cells.clone();
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains(cmd) && e.contains("cell"), "{cmd} {cells}: {e}");
        }
    }
    assert_eq!(s.doc().unwrap().revision, rev, "nothing changed");
    let many = json!(vec![[0, 0]; 100_001]);
    assert!(s.execute("table.cellFill", &json!({"id": t, "color": "#FF0000", "cells": many})).unwrap_err().to_string().contains("at most"));
    s.execute("table.cellFill", &json!({"id": t, "color": "#FF0000", "cells": [[1, 1]]})).unwrap();
    assert!(table_of(&s, t).cell(1, 1).unwrap().fill.is_some() && table_of(&s, t).cell(0, 0).unwrap().fill.is_none());
}

/// The outline exports (PowerPoint's outline view) holds titles and body text only: footer,
/// date and slide-number placeholders are not body lines.
#[test]
fn outline_export_skips_footer_date_and_slide_number() {
    let mut s = session();
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Agenda", "body": "First point\nSecond point"})).unwrap();
    s.execute(
        "design.headerFooter",
        &json!({"footer": true, "footerText": "Company Confidential", "slideNumber": true, "date": true, "dateText": "1 May 2026"}),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("deckcraft-outline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("deck.md");
    s.execute("file.export", &json!({"path": path.to_string_lossy(), "format": "outline"})).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(text.contains("Agenda") && text.contains("First point") && text.contains("Second point"), "{text:?}");
    assert!(!text.contains("Company Confidential"), "footer text is not a body line: {text:?}");
    assert!(!text.contains("‹#›"), "the slide-number field is not a body line: {text:?}");
    assert!(!text.contains("1 May 2026"), "the date is not a body line: {text:?}");
    // The RTF outline (Save As ▸ Outline/RTF) too.
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("deck.rtf");
    s.execute("file.export", &json!({"path": path.to_string_lossy(), "format": "rtf"})).unwrap();
    let rtf = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(rtf.contains("Agenda") && rtf.contains("First point"), "{rtf:?}");
    assert!(!rtf.contains("Company Confidential") && !rtf.contains("1 May 2026"), "{rtf:?}");
}

#[test]
fn shape_adjust_and_quick_style_reject_invalid_index() {
    let mut s = session();
    let r = s.execute("shape.insert", &json!({"preset": "roundRect", "rect": [100, 100, 200, 100]})).unwrap();
    let id = deckcraft_model::ShapeId(r["id"].as_u64().unwrap() as u32);
    let before = s.doc().unwrap().shape(id).unwrap().clone();
    for bad in [json!(-1), json!(1.5)] {
        assert!(s.execute("shape.adjust", &json!({"index": bad, "value": 0.4})).is_err(), "adjust accepted {bad}");
        assert!(s.execute("shape.quickStyle", &json!({"index": bad})).is_err(), "quickStyle accepted {bad}");
    }
    assert_eq!(s.doc().unwrap().shape(id).unwrap().geom, before.geom);
    assert_eq!(s.doc().unwrap().shape(id).unwrap().style, before.style);
    s.execute("shape.adjust", &json!({"value": 0.4})).unwrap();
}

/// A collapsed parent invalidates the entire captured rotation, including other selected members.
#[test]
fn grouped_rotation_rechecks_all_current_parents() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for nested in [false, true] {
        for collapse in [0, 1, 2] {
            for (w, h) in [(0.0, 160.0), (240.0, 0.0), (0.0, 0.0)] {
                let mut s = session();
                let mut ids = vec![];
                let mut groups = vec![];
                for x in [300.0, 700.0] {
                    let id =
                        ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[0,0,120,80]})).unwrap()["id"].as_u64().unwrap() as u32);
                    wrap_test_member_in_group(&mut s, id, Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(x, 100.0, 240.0, 160.0) }, nested);
                    ids.push(id);
                    groups.push(s.doc().unwrap().shapes().last().unwrap().id);
                }
                s.execute("edit.select", &json!({"ids":if collapse == 2 { &ids[..1] } else { &ids[..] }})).unwrap();
                let st = s.doc().unwrap();
                let parent = cmd::parent_transform(st, ids[0]);
                let x = st.shape(ids[0]).unwrap().xfrm.unwrap();
                let center = parent * x.center();
                let at = tools::transformed_box_handles(&x, parent).1;
                assert_eq!(s.hit_test(at, 1.0), Some(tools::Hit::Rotate { id: ids[0] }));
                let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
                s.pointer(ev(PointerKind::Down, at)).unwrap();
                s.edit(|doc, sel| {
                    let x = model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), groups[collapse % 2]).unwrap().xfrm.as_mut().unwrap();
                    x.w = w;
                    x.h = h;
                    Ok(())
                })
                .unwrap();
                let original = s.doc().unwrap().doc.clone();
                let d = at - center;
                let target = center + Vec2::new(-d.y, d.x);
                s.pointer(ev(PointerKind::Drag, target)).unwrap();
                assert_eq!(s.doc().unwrap().doc, original, "rotation changed after parent collapse: {nested}/{collapse}/{w}/{h}");
                s.pointer(ev(PointerKind::Up, target)).unwrap();
                assert_eq!(s.doc().unwrap().doc, original);
            }
        }
    }
}

/// Invalid live text mappings cannot extend a selection to an unrelated paragraph.
#[test]
fn grouped_text_selection_rechecks_collapsed_frame() {
    use deckcraft_geom::{Point, Xfrm};
    for nested in [false, true] {
        for (w, h) in [(0.0, 160.0), (240.0, 0.0), (0.0, 0.0)] {
            let mut s = session();
            let id = ShapeId(
                s.execute("shape.insert", &json!({"preset":"rect","rect":[0,0,120,80],"text":"First line\nSecond line"})).unwrap()["id"]
                    .as_u64()
                    .unwrap() as u32,
            );
            wrap_test_member_in_group(&mut s, id, Xfrm::new(300.0, 100.0, 240.0, 160.0), nested);
            s.execute("text.edit", &json!({"id":id,"at":[0,2]})).unwrap();
            let st = s.doc().unwrap();
            let t = st.selection.text.as_ref().unwrap();
            let (l, m) = cmd::text::text_frame(st, t).unwrap();
            assert_eq!(l.lines.len(), 2);
            let (cx, top, bot) = l.caret_drawn(deckcraft_text::Pos { para: 0, ch: 2 }, deckcraft_text::Affinity::Downstream).unwrap();
            let at = m * Point::new(cx, (top + bot) / 2.0);
            let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
            s.pointer(ev(PointerKind::Down, at)).unwrap();
            assert_eq!(s.doc().unwrap().selection.text.as_ref().unwrap().shape, id);
            s.edit(|doc, sel| {
                let x = crate::shapes_mut(doc, sel).unwrap().last_mut().unwrap().xfrm.as_mut().unwrap();
                x.w = w;
                x.h = h;
                Ok(())
            })
            .unwrap();
            let before = s.doc().unwrap().selection.text.clone();
            s.pointer(ev(PointerKind::Drag, Point::new(500.0, 500.0))).unwrap();
            assert_eq!(s.doc().unwrap().selection.text, before, "selection changed after collapse: {nested}/{w}/{h}");
            s.pointer(ev(PointerKind::Up, Point::new(500.0, 500.0))).unwrap();
            assert_eq!(s.doc().unwrap().selection.text, before);
        }
    }
}

/// A finite inverse is valid even when the group is tiny; non-finite mapped points are not hits.
#[test]
fn grouped_text_hit_accepts_tiny_finite_frames() {
    use deckcraft_geom::{Point, Xfrm};
    for size in [240.0, 1e-6, 1e-12] {
        let mut s = session();
        let id = ShapeId(
            s.execute("shape.insert", &json!({"preset":"rect","rect":[0,0,120,80],"text":"First line"})).unwrap()["id"].as_u64().unwrap() as u32,
        );
        wrap_test_member_in_group(&mut s, id, Xfrm::new(0.0, 0.0, size, size), false);
        s.execute("text.edit", &json!({"id":id,"at":[0,0]})).unwrap();
        let st = s.doc().unwrap();
        let t = st.selection.text.as_ref().unwrap();
        let (l, m) = cmd::text::text_frame(st, t).unwrap();
        let (cx, top, bot) = l.caret_drawn(deckcraft_text::Pos { para: 0, ch: 0 }, deckcraft_text::Affinity::Downstream).unwrap();
        let p = m * Point::new(cx, (top + bot) / 2.0);
        assert_eq!(cmd::text::text_pos_at(st, t, p), Some((0, 0)), "size={size}");
        assert_eq!(cmd::text::text_pos_at(st, t, Point::new(f64::INFINITY, 0.0)), None);
    }
}

/// Moving a connector or its containing group detaches only targets outside the moved trees.
#[test]
fn grouped_connector_moves_detach_stationary_external_targets() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for nesting in [None, Some(false), Some(true)] {
        for move_group in [false, true] {
            // A line body inside a group selects the group; member endpoint drags are
            // separate gestures. Exercise whole-group moves and the root-line control.
            if nesting.is_some() != move_group {
                continue;
            }
            for together in [false, true] {
                let mut s = session();
                s.prefs.smart_guides = false;
                s.prefs.snap_to_grid = false;
                let a = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[100,100,100,50]})).unwrap()["id"].as_u64().unwrap() as u32);
                let b = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[600,300,100,50]})).unwrap()["id"].as_u64().unwrap() as u32);
                let line = ShapeId(
                    s.execute("shape.connect", &json!({"from":a,"to":b,"preset":"straightConnector1"})).unwrap()["id"].as_u64().unwrap() as u32,
                );
                if let Some(nested) = nesting {
                    wrap_test_member_in_group(&mut s, line, Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 300.0, 120.0) }, nested);
                }
                let moved = if move_group { s.doc().unwrap().shapes().last().unwrap().id } else { line };
                s.execute("edit.select", &json!({"ids":if together {vec![moved,b]} else {vec![moved]}})).unwrap();
                let ends = |s: &Session| {
                    let st = s.doc().unwrap();
                    let parent = cmd::parent_transform(st, line);
                    let (a, b) = connect::endpoints(&st.shape(line).unwrap().xfrm.unwrap());
                    (parent * a, parent * b)
                };
                let (p0, p1) = ends(&s);
                let at = Point::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0);
                assert!(
                    matches!(s.hit_test(at,1.0),Some(tools::Hit::Shape{id,..}) if id==moved),
                    "{nesting:?}/{move_group}: {:?}",
                    s.hit_test(at, 1.0)
                );
                let before = s.doc().unwrap().doc.clone();
                let d = Vec2::new(35.0, 45.0);
                let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
                s.pointer(ev(PointerKind::Down, at)).unwrap();
                for delta in [d, d * 2.0] {
                    s.pointer(ev(PointerKind::Drag, at + delta)).unwrap();
                    let (q0, q1) = ends(&s);
                    assert!(
                        (q0 - (p0 + delta)).hypot() < 1e-8 && (q1 - (p1 + delta)).hypot() < 1e-8,
                        "connector snapped back: {nesting:?}/{move_group}/{together}"
                    );
                    let model::ShapeKind::Connector { start, end } = s.doc().unwrap().shape(line).unwrap().kind else { panic!("connector") };
                    assert_eq!(start, None);
                    assert_eq!(end.map(|g| g.0), together.then_some(b));
                }
                s.pointer(ev(PointerKind::Up, at + d * 2.0)).unwrap();
                let st = s.doc().unwrap();
                let bytes = cmd::file::save_bytes(&st.doc, "deckcraft").unwrap();
                let back = deckcraft_format::load(&bytes).unwrap();
                // Native loading normalizes angles (for example -12 to 348 degrees).
                // Check the persisted attachment and rendered ends rather than angle spelling.
                let (loaded, parent) = connect::locate(&back, &st.selection, &back.slides[st.selection.slide].shapes, line).unwrap();
                assert_eq!(loaded.kind, st.shape(line).unwrap().kind);
                let (a, b) = connect::endpoints(&loaded.xfrm.unwrap());
                assert!((parent * a - (p0 + d * 2.0)).hypot() < 1e-8);
                assert!((parent * b - (p1 + d * 2.0)).hypot() < 1e-8);
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(s.doc().unwrap().doc, before);
            }
        }
    }
}

#[test]
fn grouped_elbow_follows_facing_sites_in_its_parent_frame() {
    use deckcraft_geom::PathEl;

    let mut s = session();
    let rect = |s: &mut Session, bounds| s.execute("shape.insert", &json!({"preset": "rect", "rect": bounds})).unwrap()["id"].as_u64().unwrap();
    let top = rect(&mut s, [200, 80, 200, 80]);
    let bottom = rect(&mut s, [520, 300, 200, 80]);
    let line = s.execute("shape.connect", &json!({"from": top, "to": bottom, "fromSite": 2, "toSite": 0, "preset": "bentConnector3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let group = s.execute("arrange.group", &json!({"ids": [top, bottom, line]})).unwrap()["id"].as_u64().unwrap();
    s.execute("shape.rotate", &json!({"ids": [group], "deg": 29})).unwrap();
    s.execute("shape.move", &json!({"ids": [bottom], "dx": 19, "dy": 23})).unwrap();

    let st = s.doc().unwrap();
    let line = ShapeId(line as u32);
    let shape = st.shape(line).unwrap();
    let x = shape.xfrm.unwrap();
    let frame = cmd::parent_transform(st, line);
    let (start, end) = connect::endpoints(&x);
    let site = |id, index: usize| connect::sites_of(&st.doc, &st.selection, st.shapes(), ShapeId(id as u32)).unwrap()[index];
    assert!((frame * start - site(top, 2)).hypot() < 1e-6);
    assert!((frame * end - site(bottom, 0)).hypot() < 1e-6);

    let geometry = deckcraft_render::shape_geometry(shape, x.w, x.h);
    let [PathEl::MoveTo(_), PathEl::LineTo(first_bend), ..] = geometry.paths[0].path.elements() else { panic!("expected an elbow") };
    let first_leg = x.affine() * *first_bend - start;
    assert!(first_leg.x.abs() < 1e-6 && first_leg.y > 0.0, "the elbow should leave the bottom site outward: {first_leg:?}");
}

/// A group's internal glue survives a move while its connection to an external target detaches.
#[test]
fn grouped_connector_move_keeps_internal_target_glue() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for nested in [false, true] {
        let mut s = session();
        s.prefs.smart_guides = false;
        s.prefs.snap_to_grid = false;
        let a = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[100,100,100,50]})).unwrap()["id"].as_u64().unwrap() as u32);
        let b = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[600,300,100,50]})).unwrap()["id"].as_u64().unwrap() as u32);
        let line =
            ShapeId(s.execute("shape.connect", &json!({"from":a,"to":b,"preset":"straightConnector1"})).unwrap()["id"].as_u64().unwrap() as u32);
        let group = ShapeId(s.execute("arrange.group", &json!({"ids":[line,a]})).unwrap()["id"].as_u64().unwrap() as u32);
        if nested {
            wrap_test_member_in_group(&mut s, group, Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 450.0, 200.0) }, true);
        }
        let moved = s.doc().unwrap().shapes().last().unwrap().id;
        s.execute("edit.select", &json!({"ids":[moved]})).unwrap();
        let ends = |s: &Session| {
            let st = s.doc().unwrap();
            let parent = cmd::parent_transform(st, line);
            let (a, b) = connect::endpoints(&st.shape(line).unwrap().xfrm.unwrap());
            (parent * a, parent * b)
        };
        let (p0, p1) = ends(&s);
        let at = Point::new((p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0);
        let d = Vec2::new(35.0, 45.0);
        assert!(matches!(s.hit_test(at,1.0),Some(tools::Hit::Shape{id,..}) if id==moved));
        let before = s.doc().unwrap().doc.clone();
        for (kind, p) in [(PointerKind::Down, at), (PointerKind::Drag, at + d), (PointerKind::Up, at + d)] {
            s.pointer(PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() }).unwrap();
        }
        let (q0, q1) = ends(&s);
        assert!((q0 - (p0 + d)).hypot() < 1e-8 && (q1 - (p1 + d)).hypot() < 1e-8);
        let model::ShapeKind::Connector { start, end } = s.doc().unwrap().shape(line).unwrap().kind else { panic!("connector") };
        assert_eq!(start.map(|g| g.0), Some(a));
        assert_eq!(end, None);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// A page-wide cleanup pass must not detach stationary connectors outside a large moved tree.
#[test]
fn grouped_bulk_move_preserves_stationary_connector_attachments() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    let mut s = session();
    s.prefs.smart_guides = false;
    s.prefs.snap_to_grid = false;
    let a = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[100,100,100,50]})).unwrap()["id"].as_u64().unwrap() as u32);
    let b = ShapeId(s.execute("shape.insert", &json!({"preset":"rect","rect":[600,300,100,50]})).unwrap()["id"].as_u64().unwrap() as u32);
    let moving = ShapeId(s.execute("shape.connect", &json!({"from":a,"to":b,"preset":"straightConnector1"})).unwrap()["id"].as_u64().unwrap() as u32);
    let stationary =
        ShapeId(s.execute("shape.connect", &json!({"from":a,"to":b,"preset":"straightConnector1"})).unwrap()["id"].as_u64().unwrap() as u32);
    let group = ShapeId(s.execute("arrange.group", &json!({"ids":[a,moving]})).unwrap()["id"].as_u64().unwrap() as u32);
    s.edit(|doc, sel| {
        let base = model::find_shape(crate::shapes_mut(doc, sel).unwrap(), a).unwrap().xfrm.unwrap();
        let mut extra = vec![];
        for _ in 0..2048 {
            extra.push(Shape { id: ShapeId(doc.alloc_id().unwrap()), xfrm: Some(Xfrm::new(base.x, base.y, 1.0, 1.0)), ..Default::default() });
        }
        let model::ShapeKind::Group { children, .. } = &mut model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), group).unwrap().kind else {
            panic!("group")
        };
        children.extend(extra);
        Ok(())
    })
    .unwrap();
    s.execute("edit.select", &json!({"ids":[group]})).unwrap();
    let (p0, p1) = line_ends(&s, moving.0 as u64);
    let parent = cmd::parent_transform(s.doc().unwrap(), moving);
    let (p0, p1) = (parent * p0, parent * p1);
    // Both connectors share the same segment. Grab the grouped target's interior so the
    // stationary root connector does not correctly intercept the press above the group.
    let st = s.doc().unwrap();
    let target = st.shape(a).unwrap();
    let x = target.xfrm.unwrap();
    let at = cmd::shape_to_slide(st, target) * Point::new(x.w / 2.0, x.h / 2.0);
    assert!(matches!(s.hit_test(at,1.0),Some(tools::Hit::Shape{id,..}) if id==group), "{:?}", s.hit_test(at, 1.0));
    let before = s.doc().unwrap().doc.clone();
    let ev = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
    s.pointer(ev(PointerKind::Down, at)).unwrap();
    for d in [Vec2::new(35.0, 45.0), Vec2::new(70.0, 90.0)] {
        s.pointer(ev(PointerKind::Drag, at + d)).unwrap();
        let st = s.doc().unwrap();
        let parent = cmd::parent_transform(st, moving);
        let (q0, q1) = line_ends(&s, moving.0 as u64);
        assert!((parent * q0 - (p0 + d)).hypot() < 1e-8 && (parent * q1 - (p1 + d)).hypot() < 1e-8);
        let (q0, q1) = line_ends(&s, stationary.0 as u64);
        assert!((q0 - (p0 + d)).hypot() < 1e-8 && (q1 - p1).hypot() < 1e-8);
        assert!(matches!(st.shape(stationary).unwrap().kind,model::ShapeKind::Connector{start:Some((id,_)),end:Some((to,_))} if id==a && to==b));
        assert!(matches!(st.shape(moving).unwrap().kind,model::ShapeKind::Connector{start:Some((id,_)),end:None} if id==a));
    }
    s.pointer(ev(PointerKind::Up, at + Vec2::new(70.0, 90.0))).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Source collapse must be checked before rounded products of rotated group matrices are inverted.
#[test]
fn grouped_rotated_parent_collapse_preserves_live_geometry_and_text() {
    use deckcraft_geom::{Point, Vec2, Xfrm};
    for ancestor in [0, 1] {
        for width in [false, true] {
            for rotate in [false, true] {
                let mut s = session();
                let id = ShapeId(
                    s.execute("shape.insert", &json!({"preset":"rect", "rect":[0,0,140,80],"text":"Editable text"})).unwrap()["id"].as_u64().unwrap()
                        as u32,
                );
                wrap_test_member_in_group(&mut s, id, Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 280.0, 40.0) }, true);
                s.execute("edit.select", &json!({"ids":[id.0]})).unwrap();
                let st = s.doc().unwrap();
                let outer = st.shapes().last().unwrap();
                let collapsed = if ancestor == 0 { outer.id } else { outer.children()[0].id };
                let x = st.shape(id).unwrap().xfrm.unwrap();
                let (handles, rotation) = tools::transformed_box_handles(&x, cmd::parent_transform(st, id));
                let at = if rotate { rotation } else { handles[4] };
                assert_eq!(s.hit_test(at, 1.0), Some(if rotate { tools::Hit::Rotate { id } } else { tools::Hit::Resize { id, handle: 4 } }));
                let event = |kind, p: Point| PointerEvent { kind, x: p.x, y: p.y, tol: 1.0, ..Default::default() };
                s.pointer(event(PointerKind::Down, at)).unwrap();
                s.edit(|doc, sel| {
                    let x = model::find_shape_mut(crate::shapes_mut(doc, sel).unwrap(), collapsed).unwrap().xfrm.as_mut().unwrap();
                    if width {
                        x.w = 0.0;
                    } else {
                        x.h = 0.0;
                    }
                    Ok(())
                })
                .unwrap();
                let before = s.doc().unwrap().doc.clone();
                s.pointer(event(PointerKind::Drag, at + Vec2::new(35.0, 45.0))).unwrap();
                assert_eq!(s.doc().unwrap().doc, before, "ancestor={ancestor} width={width} rotate={rotate}");
                let target = TextSel { shape: id, caret: (0, 3), anchor: (0, 3), ..Default::default() };
                assert_eq!(cmd::text::text_pos_at(s.doc().unwrap(), &target, Point::new(300.0, 100.0)), None);
                assert_eq!(cmd::text::caret_line(s.doc().unwrap(), &target), None);
            }
        }
    }
}

#[test]
fn active_document_transitions_invalidate_captures_without_edits() {
    let mut s = Session::new();
    let empty = s.active_generation();
    s.execute("file.new", &json!({})).unwrap();
    let a = s.active_index().unwrap();
    let a_uid = s.doc().unwrap().uid;
    let a_revision = s.doc().unwrap().revision;
    let first = s.active_generation();
    assert_ne!(first, empty);
    s.execute("file.new", &json!({})).unwrap();
    let b = s.active_index().unwrap();
    let b_uid = s.doc().unwrap().uid;
    let second = s.active_generation();
    assert_ne!(second, first);
    for index in [a, b, a] {
        let before = s.active_generation();
        s.set_active(index);
        assert_ne!(s.active_generation(), before);
    }
    assert_eq!(s.doc().unwrap().uid, a_uid);
    assert_eq!(s.doc().unwrap().revision, a_revision);
    let same = s.active_generation();
    s.set_active(a);
    s.set_active(usize::MAX);
    s.close_document(usize::MAX);
    assert_eq!(s.active_generation(), same);
    s.close_document(a);
    assert_ne!(s.active_generation(), same);
    assert_eq!(s.doc().unwrap().uid, b_uid);
    let remaining = s.active_generation();
    s.close_document(s.active_index().unwrap());
    assert!(s.active().is_none());
    assert_ne!(s.active_generation(), remaining);
    let closed = s.active_generation();
    s.execute("file.new", &json!({})).unwrap();
    assert_ne!(s.active_generation(), closed);
    assert_ne!(s.doc().unwrap().uid, a_uid);
    assert_ne!(s.doc().unwrap().uid, b_uid);
}

#[test]
fn partial_alt_text_updates_preserve_mixed_descriptions_and_decorative_values() {
    let (mut s, a, b) = two_shapes();
    for (id, text, decorative) in [(a, "A diagram", false), (b, "A caption", true)] {
        s.execute("shape.altText", &json!({"ids": [id.0], "text": text, "decorative": decorative})).unwrap();
    }
    let descriptions = |s: &Session| [a, b].map(|id| s.doc().unwrap().shape(id).unwrap().descr.clone());
    let flags = |s: &Session| [a, b].map(|id| s.doc().unwrap().shape(id).unwrap().decorative);
    let original = descriptions(&s);
    assert_ne!(original[0], original[1]);
    s.execute("shape.altText", &json!({"ids": [a.0, b.0], "decorative": true})).unwrap();
    assert_eq!(descriptions(&s), original);
    assert!(flags(&s).into_iter().all(|decorative| decorative));
    s.execute("shape.altText", &json!({"ids": [a.0], "decorative": false})).unwrap();
    assert_eq!(descriptions(&s), original);
    let mixed = flags(&s);
    assert_ne!(mixed[0], mixed[1]);
    s.execute("shape.altText", &json!({"ids": [a.0, b.0], "text": ""})).unwrap();
    assert!(descriptions(&s).iter().all(String::is_empty));
    assert_eq!(flags(&s), mixed);
}

#[test]
fn editor_replacements_report_autocorrection_and_cancel_only_the_open_session() {
    let mut s = session();
    let title = s.doc().unwrap().current_slide().unwrap().shapes[0].id.0;
    let original = "(c)";
    s.execute("text.set", &json!({"id": title, "text": original})).unwrap();
    s.execute("text.edit", &json!({"id": title})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let at = original.chars().count();
    let corrected = cmd::text::correct_word(&s.prefs, original, true, true).unwrap();
    let expected = format!("{corrected} ");
    let written = s.replace_text_range(at..at, " ", crate::TextReplaceKind::Typed).unwrap();
    assert_eq!(title_text(&s), expected);
    assert_eq!(written.range, 0..expected.chars().count());
    assert_eq!(written.selection.caret, (0, expected.chars().count()));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let before = s.doc().unwrap().clone();
    assert!(s.replace_text_range(0..usize::MAX, "x", crate::TextReplaceKind::Typed).is_err());
    let after = s.doc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&before.doc, &after.doc));
    assert_eq!(after.selection, before.selection);
    assert_eq!(after.history.undo.len(), before.history.undo.len());
    s.finish_text_edit_session(true).unwrap();
    assert_eq!(title_text(&s), original);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    let restored = s.doc().unwrap().doc.clone();
    s.finish_text_edit_session(true).unwrap();
    assert!(std::sync::Arc::ptr_eq(&restored, &s.doc().unwrap().doc));
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("text.edit", &json!({"id": title})).unwrap();
    s.finish_text_edit_session(true).unwrap();
    assert!(std::sync::Arc::ptr_eq(&restored, &s.doc().unwrap().doc));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

fn smartart_child_ids(s: &Session, id: &Value) -> Vec<u32> {
    let gid = deckcraft_model::ShapeId(id.as_u64().expect("diagram group id") as u32);
    let g = s.doc().unwrap().shape(gid).expect("diagram group");
    let deckcraft_model::ShapeKind::Group { children, .. } = &g.kind else { panic!("group") };
    children.iter().map(|c| c.id.0).collect()
}

#[test]
fn smartart_colors_layout_and_style_answer_the_regenerated_ids() {
    let mut s = session();
    let r = s.execute("insert.smartArt", &json!({"kind": "process"})).unwrap();
    let gid = r["id"].clone();
    for (cmd, params) in [
        ("smartArt.colors", json!({"id": gid, "colors": "colorful"})),
        ("smartArt.layout", json!({"id": gid, "kind": "cycle"})),
        ("smartArt.style", json!({"id": gid, "style": "intense"})),
    ] {
        let a = s.execute(cmd, &params).unwrap();
        assert_eq!(a["id"], gid, "{cmd}: {a}");
        let kids = smartart_child_ids(&s, &gid);
        assert_eq!(a["ids"], json!(kids), "{cmd}: {a}");
    }
}

/// Preset sites sit on the outline, not on the box: a triangle's edge midpoints and an ellipse's
/// diagonal points are inside its bounding rectangle. Judging the segment against the box alone
/// counted those as crossing, so the default left the facing pair for a worse one even with
/// nothing in the way; the outline test keeps it, as before the crossing check.
#[test]
fn connector_default_sites_keep_the_facing_pair_for_inset_sites() {
    let mut s = session();
    let add = |s: &mut Session, preset: &str, r: [f64; 4]| {
        s.execute("shape.insert", &json!({"preset": preset, "rect": r})).unwrap()["id"].as_u64().unwrap()
    };
    let tri = add(&mut s, "triangle", [0.0, 0.0, 100.0, 100.0]);
    let rect = add(&mut s, "rect", [300.0, 25.0, 100.0, 50.0]);
    let ell = add(&mut s, "ellipse", [0.0, 0.0, 100.0, 100.0]);
    let ell2 = add(&mut s, "ellipse", [150.0, 150.0, 100.0, 100.0]);
    let pick = |s: &mut Session, a: u64, b: u64| {
        let r = s.execute("shape.connect", &json!({"from": a, "to": b})).unwrap();
        (r["fromSite"].as_u64().unwrap(), r["toSite"].as_u64().unwrap())
    };
    assert_eq!(pick(&mut s, tri, rect), (5, 1), "the triangle's slanted right side faces the rect");
    assert_eq!(pick(&mut s, rect, tri), (1, 5), "and back");
    assert_eq!(pick(&mut s, ell, ell2), (5, 1), "the ellipse's right site faces the other ellipse");
    assert_eq!(pick(&mut s, ell2, ell), (1, 5), "and back");
}

/// Two touching boxes: the facing sites are the same point on the shared edge, so the segment
/// between them is empty and must not be counted as crossing either box.
#[test]
fn connector_default_sites_keep_the_facing_pair_for_touching_boxes() {
    let mut s = session();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 0.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap();
    let pick = |s: &mut Session, from: u64, to: u64| {
        let r = s.execute("shape.connect", &json!({"from": from, "to": to})).unwrap();
        (r["fromSite"].as_u64().unwrap(), r["toSite"].as_u64().unwrap())
    };
    assert_eq!(pick(&mut s, a, b), (3, 1), "right side to left side, the same point");
    assert_eq!(pick(&mut s, b, a), (1, 3), "and back");
}

/// Only a filled path has an interior to cross: the multidocument's open outline of its back
/// pages must not count. And a segment that merely starts in the cloud's outline, which reaches
/// a fraction of a point past its bottom site, does not run through the cloud.
#[test]
fn connector_default_sites_keep_the_facing_pair_with_nothing_in_the_way() {
    let cases = [
        ("flowChartMultidocument", [300.0, 25.0, 100.0, 50.0], (3, 1)),
        ("cloud", [0.0, 200.0, 100.0, 100.0], (2, 0)),
        ("cloud", [150.0, 200.0, 100.0, 100.0], (2, 0)),
    ];
    for (preset, rect, (from, to)) in cases {
        let mut s = session();
        let a = s.execute("shape.insert", &json!({"preset": preset, "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": rect})).unwrap()["id"].as_u64().unwrap();
        let mut pick = |x: u64, y: u64| {
            let r = s.execute("shape.connect", &json!({"from": x, "to": y})).unwrap();
            (r["fromSite"].as_u64().unwrap(), r["toSite"].as_u64().unwrap())
        };
        assert_eq!(pick(a, b), (from, to), "{preset} to {rect:?}");
        assert_eq!(pick(b, a), (to, from), "{rect:?} back to {preset}");
    }
}

#[test]
fn insert_smartart_answers_the_generated_shape_ids() {
    let mut s = session();
    let r = s.execute("insert.smartArt", &json!({"kind": "process"})).unwrap();
    let kids = smartart_child_ids(&s, &r["id"]);
    assert!(!kids.is_empty(), "{r}");
    assert_eq!(r["ids"], json!(kids), "{r}");
}

/// CodeRabbit on #3263: a bitmap-rewrite command must drop the retained SVG, which no longer
/// depicts the rewritten bitmap; a command that changes nothing keeps it.
#[test]
fn bitmap_rewrites_drop_the_retained_svg() {
    use deckcraft_model::ShapeKind;
    let mut img = image::RgbaImage::new(80, 60);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (dx, dy) = (f64::from(x) - 40.0, f64::from(y) - 30.0);
        *p = if dx * dx + dy * dy < 15.0 * 15.0 {
            image::Rgba([220, 30, 30, 255])
        } else {
            let g = 255 - (x / 2) as u8;
            image::Rgba([g, g, g, 255])
        };
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.picture", &json!({"name": "a.png", "data": cmd::base64_encode(&png)})).unwrap();
    // Give the picture a retained SVG, as a PPTX svgBlip import does.
    {
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let svg = doc.add_media("a.svg", "image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()).unwrap();
        for slide in doc.slides.iter_mut() {
            let slide = std::sync::Arc::make_mut(slide);
            for sh in slide.shapes.iter_mut() {
                if let ShapeKind::Picture { fill } = &mut sh.kind {
                    fill.svg = Some(svg);
                }
            }
        }
    }
    let svg_of = |s: &Session| match &s.doc().unwrap().selected_shapes()[0].kind {
        ShapeKind::Picture { fill } => fill.svg,
        k => panic!("{k:?}"),
    };
    assert!(svg_of(&s).is_some());
    s.execute("picture.artisticEffect", &json!({"effect": "artisticBlur"})).unwrap();
    assert_eq!(svg_of(&s), None, "the processed bitmap is not the retained vector");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(svg_of(&s).is_some(), "undo restores the vector with the original bitmap");
    s.execute("picture.removeBackground", &json!({})).unwrap();
    assert_eq!(svg_of(&s), None, "the matted bitmap is not the retained vector");
}

#[test]
fn restoring_the_artistic_original_drops_the_stale_svg() {
    use deckcraft_model::ShapeKind;
    let mut img = image::RgbaImage::new(80, 60);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (dx, dy) = (f64::from(x) - 40.0, f64::from(y) - 30.0);
        *p = if dx * dx + dy * dy < 15.0 * 15.0 {
            image::Rgba([220, 30, 30, 255])
        } else {
            let g = 255 - (x / 2) as u8;
            image::Rgba([g, g, g, 255])
        };
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.picture", &json!({"name": "a.png", "data": cmd::base64_encode(&png)})).unwrap();
    // Simulate an externally authored file: a picture carrying both an
    // artistic effect and an SVG that describes the processed bitmap.
    fn set_svg(s: &mut Session) {
        let st = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        let svg = doc.add_media("a.svg", "image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()).unwrap();
        for slide in doc.slides.iter_mut() {
            let slide = std::sync::Arc::make_mut(slide);
            for sh in slide.shapes.iter_mut() {
                if let ShapeKind::Picture { fill } = &mut sh.kind {
                    fill.svg = Some(svg);
                }
            }
        }
    }
    let state_of = |s: &Session| match &s.doc().unwrap().selected_shapes()[0].kind {
        ShapeKind::Picture { fill } => (fill.svg, fill.artistic.is_some()),
        k => panic!("{k:?}"),
    };
    s.execute("picture.artisticEffect", &json!({"effect": "artisticBlur"})).unwrap();
    set_svg(&mut s);
    assert!(state_of(&s).0.is_some() && state_of(&s).1, "external state: svg plus an artistic effect");
    s.execute("picture.artisticEffect", &json!({"effect": "none"})).unwrap();
    assert_eq!(state_of(&s), (None, false), "the restored original is not the retained vector");
    // With no effect in place, removing "none" is a no-op: the SVG still
    // describes the current bitmap and must survive.
    set_svg(&mut s);
    s.execute("picture.artisticEffect", &json!({"effect": "none"})).unwrap();
    assert!(state_of(&s).0.is_some(), "a no-op removal keeps the vector");
    // picture.reset restores the original the same way.
    s.execute("picture.artisticEffect", &json!({"effect": "artisticBlur"})).unwrap();
    set_svg(&mut s);
    s.execute("picture.reset", &json!({})).unwrap();
    assert_eq!(state_of(&s), (None, false), "reset restores the original, so the vector is stale");
    set_svg(&mut s);
    s.execute("picture.reset", &json!({})).unwrap();
    assert!(state_of(&s).0.is_some(), "reset with no effect in place keeps the vector");
}
