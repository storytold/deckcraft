//! Format Background pane: picture transparency, tiling, and Apply to All.

use deckcraft_engine::Session;
use deckcraft_model::style::PictureMode;
use deckcraft_model::{Background, Fill, ShapeId};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// 1×1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn harness(session: Session) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.tab = "Design".into();
    h.state_mut().ui.pane = Some("background".into());
    h.run_steps(3);
    h
}

fn picture_mode(h: &Harness<'_, SlideApp>) -> PictureMode {
    match &h.state().session.active().unwrap().doc.slides[0].background {
        Some(Background::Fill { fill: Fill::Picture(pf) }) => pf.mode.clone(),
        other => panic!("expected a picture background, got {other:?}"),
    }
}

#[test]
fn picture_fill_shows_transparency_and_tiling() {
    for (params, picture) in [(json!({"color": "accent1"}), false), (json!({"picture": PNG, "name": "dot.png"}), true)] {
        let mut s = Session::with_new();
        s.execute("design.background", &params).unwrap();
        let mut h = harness(s);
        let _ = h.get_by_role_and_label(Role::Slider, "Transparency");
        let _ = h.get_by_role_and_label(Role::RadioButton, if picture { "Picture or texture fill" } else { "Solid fill" });
        assert_eq!(h.query_by_role_and_label(Role::Button, "Color color").is_some(), !picture);
        assert_eq!(h.query_by_role_and_label(Role::CheckBox, "Tile picture as texture").is_some(), picture);
        let tile_rows = [
            (Role::SpinButton, "Offset X"),
            (Role::SpinButton, "Offset Y"),
            (Role::SpinButton, "Scale X"),
            (Role::SpinButton, "Scale Y"),
            (Role::ComboBox, "Alignment"),
            (Role::ComboBox, "Mirror"),
        ];
        for (role, name) in tile_rows {
            assert!(h.query_by_role_and_label(role, name).is_none());
        }
        if picture {
            h.get_by_role_and_label(Role::CheckBox, "Tile picture as texture").click();
            h.run_steps(2);
            for (role, name) in tile_rows {
                let _ = h.get_by_role_and_label(role, name);
            }
            assert!(matches!(picture_mode(&h), PictureMode::Tile { .. }));
        }
    }
}

#[test]
fn apply_to_all_copies_the_picture() {
    let mut s = Session::with_new();
    s.execute("design.background", &json!({"picture": PNG, "name": "dot.png"})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    let mut h = harness(s);
    h.get_by_label("Apply to All").click();
    h.run_steps(2);
    let doc = &h.state().session.active().unwrap().doc;
    assert!(matches!(doc.slides[1].background, Some(Background::Fill { fill: Fill::Picture(_) })));
    assert_eq!(doc.slides[1].background, doc.slides[0].background);
    assert_eq!(doc.masters[0].background, doc.slides[0].background);
}

/// Selecting a shape while Format Background is open switches the pane to Format Shape,
/// and deselecting switches back to Format Background.
#[test]
fn format_background_switches_to_format_shape_on_selection_and_back_on_deselect() {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    // Start with deselect so no shape is selected.
    s.execute("edit.select", &json!({"ids": []})).unwrap();

    let mut h = harness(s);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));
    assert!(h.query_all_by_label("Format Background").next().is_some());
    assert!(h.query_by_label("Follow the layout").is_some());

    // Selecting the shape switches the format pane to "format" (Format Shape).
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("format"));
    assert!(h.query_all_by_label("Format Shape").next().is_some());
    assert!(h.query_by_label("Follow the layout").is_none());

    // Deselecting switches back to "background" (Format Background).
    h.state_mut().session.execute("edit.select", &json!({"ids": []})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));
    assert!(h.query_all_by_label("Format Shape").next().is_none());
    assert!(h.query_by_label("Follow the layout").is_some());
}

/// Explicitly opening the background pane via view.pane clears the active shape selection.
#[test]
fn format_background_command_clears_shape_selection() {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();

    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("format"));
    assert_eq!(h.state().session.active().unwrap().selection.shapes.len(), 1);

    // Opening background pane clears shape selection and opens Format Background.
    h.state_mut().run("view.pane", json!({"pane": "background"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));
    assert!(h.state().session.active().unwrap().selection.shapes.is_empty());
    assert!(h.query_all_by_label("Format Background").next().is_some());
}

/// Toggling an already-open background pane off via view.pane must not clear shape selection.
#[test]
fn toggling_background_pane_off_preserves_shape_selection() {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": []})).unwrap();

    let mut h = harness(s);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));

    // Select a shape before the next frame runs, then toggle the background pane off.
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.state_mut().run("view.pane", json!({"pane": "background", "toggle": true})).unwrap();
    assert!(h.state().ui.pane.is_none());
    assert_eq!(h.state().session.active().unwrap().selected_shapes().len(), 1);

    h.run_steps(3);
    assert!(h.state().ui.pane.is_none());
    assert_eq!(h.state().session.active().unwrap().selected_shapes().len(), 1);
}

/// Panes unrelated to shape formatting (such as the Animation Pane) keep their state
/// when selection changes.
#[test]
fn unrelated_pane_is_not_affected_by_selection_changes() {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": []})).unwrap();

    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("animation".into());
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("animation"));

    // Selecting a shape does not change the animation pane.
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("animation"));
}

/// Editing text outside of slide shapes (e.g. speaker notes where selection.text has notes: true)
/// does not trigger Format Shape and keeps Format Background.
#[test]
fn speaker_notes_text_does_not_switch_to_format_shape() {
    let s = Session::with_new();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("background".into());
    if let Some(d) = h.state_mut().session.active_mut() {
        d.selection.shapes.clear();
        d.selection.text =
            Some(deckcraft_engine::TextSel { shape: ShapeId(0), anchor: (0, 0), caret: (0, 0), cell: None, notes: true, line_end: None });
    }
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));
    assert!(h.query_all_by_label("Format Background").next().is_some());
    assert!(h.query_by_label("Format Shape").is_none());
}

/// Editing text inside a shape (via `text.edit`) selects the shape alongside `selection.text`
/// and keeps the Format Shape pane open while typing, whereas switching to speaker notes clears
/// `selection.shapes` and flips back to Format Background.
#[test]
fn editing_shape_text_keeps_format_shape_pane() {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0], "text": "Hello"})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": []})).unwrap();

    let mut h = harness(s);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));

    // Entering shape text editing from an unselected state switches to Format Shape.
    h.state_mut().session.execute("text.edit", &json!({"id": id})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("format"));
    assert!(h.state().session.active().is_some_and(|d| {
        !d.selected_shapes().is_empty() && d.selection.text.as_ref().is_some_and(|t| !t.notes && t.shape == ShapeId(id as u32))
    }));
    assert!(h.query_all_by_label("Format Shape").next().is_some());
    assert!(h.query_by_label("Follow the layout").is_none());

    // Typing inside the shape keeps Format Shape open.
    h.state_mut().session.execute("text.insert", &json!({"text": " world"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("format"));
    assert!(h.query_all_by_label("Format Shape").next().is_some());

    // Switching to speaker notes clears shape selection and flips back to Format Background.
    h.state_mut().session.execute("text.edit", &json!({"notes": true})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("background"));
    assert!(h.query_all_by_label("Format Background").next().is_some());
    assert!(h.query_by_label("Format Shape").is_none());
}
