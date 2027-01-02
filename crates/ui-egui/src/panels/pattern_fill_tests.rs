//! Pattern edits preserve colour references in both fill hosts.

use deckcraft_color::Rgba;
use deckcraft_engine::Session;
use deckcraft_model::style::PatternFill;
use deckcraft_model::{Background, ColorBase, ColorRef, Fill, ShapeId};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness(session: Session, pane: &str) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some(pane.into());
    h.run_steps(3);
    h
}

/// A new deck with one rectangle selected and filled with `pct25` in accent 1 on background 1.
fn patterned_shape() -> (Session, ShapeId) {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.execute("shape.fill", &json!({"pattern": {"preset": "pct25", "fg": "accent1", "bg": "bg1"}})).unwrap();
    (s, ShapeId(u32::try_from(id).unwrap()))
}

fn shape_pattern(h: &Harness<'_, SlideApp>, id: ShapeId) -> PatternFill {
    match &h.state().session.active().unwrap().shape(id).unwrap().fill {
        Some(Fill::Pattern(pt)) => pt.clone(),
        other => panic!("expected a pattern fill, got {other:?}"),
    }
}

fn background_pattern(h: &Harness<'_, SlideApp>) -> PatternFill {
    match &h.state().session.active().unwrap().doc.slides[0].background {
        Some(Background::Fill { fill: Fill::Pattern(pt) }) => pt.clone(),
        other => panic!("expected a pattern background, got {other:?}"),
    }
}

/// Enter a colour through the menu's named hex field and submit it with Enter.
fn pick_hex(h: &mut Harness<'_, SlideApp>, button: &str, hex: &str) {
    // The opener is hovered before it is pressed, as a pointer reaches it.
    let opener = h.get_by_role_and_label(Role::Button, button).rect().center();
    h.input_mut().events.push(Event::PointerMoved(opener));
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos: opener, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "More Colors…").click();
    h.run_steps(1);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key {
            key: Key::A,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers { ctrl: true, command: true, ..Modifiers::NONE },
        });
        h.run_steps(1);
    }
    h.get_by_role_and_label(Role::TextInput, "More Colors…").type_text(hex);
    h.run_steps(1);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(2);
}

// PLAN: plan error: panels-w8 owns the solid-fill move target fill_color_and_transparency_show_only_where_they_change_the_fill in format_shape_tests.rs outside this set's Files table.

#[test]
#[expect(clippy::disallowed_methods, reason = "test data: the colour the test picks")]
fn shape_pattern_fill_keeps_preset_and_system_colors() {
    for pane in ["format", "background"] {
        let (mut s, id) = patterned_shape();
        let fg = json!({"preset": "red", "lumMod": 50000});
        let bg = json!({"system": "window", "last": "#F0F0F0"});
        let command = if pane == "format" { "shape.fill" } else { "design.background" };
        if pane == "background" {
            s.execute("edit.select", &json!({"ids": []})).unwrap();
        }
        s.execute(command, &json!({"pattern": {"preset": "pct25", "fg": fg, "bg": bg}})).unwrap();
        let mut h = harness(s, pane);
        let pattern = |h: &Harness<'_, SlideApp>| if pane == "format" { shape_pattern(h, id) } else { background_pattern(h) };
        let before = pattern(&h);
        assert!(matches!(before.fg.base, ColorBase::Preset { .. }) && matches!(before.bg.base, ColorBase::System { .. }));
        h.get_by_label("Zig zag").click();
        h.run_steps(2);
        let picked = pattern(&h);
        assert_ne!(picked.preset, before.preset, "the tile pick reached the document");
        assert_eq!((&picked.fg, &picked.bg), (&before.fg, &before.bg), "a preset change keeps both colour references");
        pick_hex(&mut h, "Foreground color", "00FF00");
        let recolored = pattern(&h);
        assert_eq!(recolored.fg, ColorRef::rgb(Rgba::from_hex("00FF00").unwrap()), "the hex submission reached the foreground");
        assert_eq!(recolored.bg, before.bg, "a foreground edit keeps the system background");
        assert_eq!(recolored.preset, picked.preset, "a foreground edit keeps the chosen pattern");
        assert!(paints_color(&h, "Foreground color", egui::Color32::from_rgb(0, 255, 0)), "the opener shows the colour picked");
    }
}

/// Whether the button `label` paints `color` inside itself.
fn paints_color(h: &Harness<'_, SlideApp>, label: &str, color: egui::Color32) -> bool {
    fn any(shape: &egui::Shape, within: egui::Rect, color: egui::Color32) -> bool {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| any(shape, within, color)),
            egui::Shape::Rect(rect) => rect.fill == color && within.contains_rect(rect.rect),
            egui::Shape::Mesh(mesh) => mesh.vertices.iter().any(|vertex| vertex.color == color && within.contains(vertex.pos)),
            _ => false,
        }
    }
    let button = h.get_by_role_and_label(Role::Button, label).rect().expand(0.5);
    h.output().shapes.iter().any(|shape| any(&shape.shape, button, color))
}
