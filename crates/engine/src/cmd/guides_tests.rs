//! Drawing guides: commands, shape snapping while visible and the PPTX round trip.

use serde_json::json;

use crate::Session;
use crate::tools::{Mods, PointerEvent, PointerKind};

fn ev(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
    s.pointer(PointerEvent { kind, x, y, mods: Mods::default(), tol: 4.0, pressure: None }).unwrap();
}

#[test]
fn add_move_delete_and_undo() {
    let mut s = Session::with_new();
    assert_eq!(s.execute("guide.add", &json!({"defaults": true})).unwrap()["added"], 2);
    assert_eq!(s.execute("guide.add", &json!({"defaults": true})).unwrap()["added"], 0, "only when there are none");
    let i = s.execute("guide.add", &json!({"vertical": false, "pos": 100})).unwrap()["index"].as_u64().unwrap();
    assert_eq!(i, 2);
    s.execute("guide.move", &json!({"index": 2, "pos": 5000})).unwrap();
    assert_eq!(s.doc().unwrap().doc.guides[2].pos, 540.0, "kept on the slide");
    assert!(s.execute("guide.move", &json!({"index": 9, "pos": 1})).is_err());
    assert!(s.execute("guide.move", &json!({"index": 0, "pos": null})).is_err());
    s.execute("guide.delete", &json!({"index": 0})).unwrap();
    assert_eq!(s.execute("guide.list", &json!({})).unwrap().as_array().unwrap().len(), 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.guides.len(), 3);
}

#[test]
fn drag_a_guide_drop_it_off_the_slide_and_snap_shapes_to_it() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 300})).unwrap();
    s.execute("guide.move", &json!({"index": 0, "pos": 350})).unwrap();
    s.tool.guides_visible = true;

    // A shape dragged near the guide snaps its left edge onto it.
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 200, 80, 60]})).unwrap()["id"].as_u64().unwrap();
    s.prefs.snap_to_grid = false;
    ev(&mut s, PointerKind::Down, 140.0, 230.0);
    ev(&mut s, PointerKind::Drag, 200.0, 230.0);
    ev(&mut s, PointerKind::Drag, 388.0, 231.0);
    ev(&mut s, PointerKind::Up, 388.0, 231.0);
    let x = s.doc().unwrap().shapes().iter().find(|sh| sh.id.0 as u64 == id).and_then(|sh| sh.xfrm).unwrap();
    let guide = s.doc().unwrap().doc.guides[0].pos;
    assert!((x.x - guide).abs() < 0.01, "{x:?}");

    s.execute("shape.setBounds", &json!({"id": id, "x": 100, "y": 200, "w": 80, "h": 60})).unwrap();
    s.tool.guides_visible = false;
    ev(&mut s, PointerKind::Down, 140.0, 230.0);
    ev(&mut s, PointerKind::Drag, 200.0, 230.0);
    ev(&mut s, PointerKind::Drag, 388.0, 231.0);
    ev(&mut s, PointerKind::Up, 388.0, 231.0);
    let hidden = s.doc().unwrap().shapes().iter().find(|sh| sh.id.0 as u64 == id).and_then(|sh| sh.xfrm).unwrap();
    assert!((hidden.x - guide).abs() > 1.0, "a hidden guide does not snap the shape: {hidden:?}");
}

#[test]
fn replacing_guides_validates_atomically_and_undoes_the_whole_vector() {
    let mut s = Session::with_new();
    for (vertical, pos) in [(true, 100.0), (false, 150.0), (true, 200.0)] {
        s.execute("guide.add", &json!({"vertical": vertical, "pos": pos})).unwrap();
    }
    let before = s.doc().unwrap().doc.guides.clone();
    let replacement = vec![
        deckcraft_model::DrawGuide { pos: before[2].pos + 25.0, ..before[2] },
        deckcraft_model::DrawGuide { pos: before[0].pos + 15.0, ..before[0] },
    ];
    s.execute("guide.set", &json!({"guides": replacement})).unwrap();
    assert_eq!(s.doc().unwrap().doc.guides, replacement, "one commit preserves the final order, moves and deletion");
    assert!(s.execute("guide.set", &json!({"guides": [before[0], {"vertical": false, "pos": null}]})).is_err());
    assert!(s.execute("guide.set", &json!({"guides": vec![before[0]; super::MAX_GUIDES + 1]})).is_err());
    assert_eq!(s.doc().unwrap().doc.guides, replacement, "a refused vector changes no guide");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.guides, before, "one undo restores every moved and deleted guide");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.guides, replacement);
    s.execute("guide.set", &json!({"guides": []})).unwrap();
    assert!(s.doc().unwrap().doc.guides.is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.guides, replacement);
}

#[test]
fn guides_round_trip_through_pptx() {
    let mut s = Session::with_new();
    s.execute("guide.add", &json!({"vertical": true, "pos": 123.5})).unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 400})).unwrap();
    let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
    let back = deckcraft_pptx::import(&bytes).unwrap();
    assert_eq!(back.guides, s.doc().unwrap().doc.guides);
    let none = deckcraft_pptx::import(&deckcraft_pptx::export(&deckcraft_model::Presentation::default()).unwrap()).unwrap();
    assert!(none.guides.is_empty());
}
