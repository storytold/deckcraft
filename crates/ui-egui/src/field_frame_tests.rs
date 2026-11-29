//! Text fields must show where they are: in the light theme the field was as white as the dialog,
//! pane or ribbon it sits on and had no outline, so only its label (or hint) was visible (#1204).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui::epaint::Shape;
use egui::{Color32, Rect, Stroke};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

<<<<<<< HEAD
fn harness() -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness(Session::with_new(), Services::default());
    h.state_mut().ui.brightness = Default::default();
=======
fn harness(app: SlideApp) -> Harness<'static, SlideApp> {
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    // The app keeps asking for frames, so step instead of run().
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(3);
    h
}

fn color(c: craft::theme::color::Rgba) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// The largest per-channel difference between two colours.
fn distance(a: Color32, b: Color32) -> u8 {
    a.r().abs_diff(b.r()).max(a.g().abs_diff(b.g())).max(a.b().abs_diff(b.b()))
}

/// Every rectangle painted, with those nested in shape lists (a field paints its fill and outline as one list).
fn painted_rects(shapes: &[Shape], out: &mut Vec<egui::epaint::RectShape>) {
    for shape in shapes {
        match shape {
            Shape::Rect(r) => out.push(r.clone()),
            Shape::Vec(nested) => painted_rects(nested, out),
            _ => {}
        }
    }
}

/// The frame painted for the text field at `field` (its fill and outline): of the rectangles round
/// it, no more than twice its size (a combo box's frame also holds its drop-down button; a field's
/// layers may include an unpainted one), the one that stands apart from `surface`, else the smallest.
fn frame_at(h: &Harness<'_, SlideApp>, field: Rect, surface: Color32) -> (Color32, Stroke) {
    let shapes: Vec<Shape> = h.output().shapes.iter().map(|c| c.shape.clone()).collect();
    let mut rects = Vec::new();
    painted_rects(&shapes, &mut rects);
    let mut frames: Vec<(Rect, Color32, Stroke)> = rects
        .into_iter()
        .filter(|r| r.rect.expand(2.0).contains_rect(field) && r.rect.width() <= field.width() * 2.0 && r.rect.height() <= field.height() * 2.0)
        .map(|r| (r.rect, r.fill, r.stroke))
        .collect();
    frames.sort_by(|a, b| a.0.area().total_cmp(&b.0.area()));
    frames
        .iter()
        .map(|(_, fill, stroke)| (*fill, *stroke))
        .find(|(fill, stroke)| stands_apart(*fill, *stroke, surface))
        .or_else(|| frames.first().map(|(_, fill, stroke)| (*fill, *stroke)))
        .unwrap_or_else(|| panic!("no frame painted for the field at {field:?}"))
}

/// Whether `node` lies inside the group or dialog named `label`.
fn within(node: &egui_kittest::Node<'_>, label: &str) -> bool {
    let mut parent = node.parent();
    while let Some(node) = parent {
        if node.accesskit_node().label().as_deref() == Some(label) {
            return true;
        }
        parent = node.parent();
    }
    false
}

/// The text fields on one surface: those inside `inside` when given, and none inside `outside`.
fn fields_on(h: &Harness<'_, SlideApp>, inside: Option<&str>, outside: &[&str]) -> Vec<Rect> {
    h.query_all_by_role(Role::TextInput)
        .filter(|node| inside.is_none_or(|label| within(node, label)) && !outside.iter().any(|label| within(node, label)))
        .map(|node| node.rect())
        .collect()
}

/// What `c` shows when painted over the opaque `surface`. `Color32` is premultiplied, so each
/// channel is `c + surface * (255 - alpha) / 255`.
fn over(c: Color32, surface: Color32) -> Color32 {
    let behind = |s: u8| (u16::from(s) * u16::from(255 - c.a()) / 255) as u8;
    Color32::from_rgb(c.r().saturating_add(behind(surface.r())), c.g().saturating_add(behind(surface.g())), c.b().saturating_add(behind(surface.b())))
}

/// A frame with this `fill` and `stroke` stands apart from the opaque `surface`: it paints a fill
/// or an outline (at least 1 px wide) that, as actually shown over the surface, differs from it.
fn stands_apart(fill: Color32, stroke: Stroke, surface: Color32) -> bool {
    let outlined = stroke.width >= 1.0 && distance(over(stroke.color, surface), surface) >= 24;
    outlined || distance(over(fill, surface), surface) >= 16
}

/// Each of `fields` stands apart from `surface` by its fill or by its outline.
fn assert_visible(h: &Harness<'_, SlideApp>, what: &str, fields: Vec<Rect>, surface: Color32) {
    assert!(!fields.is_empty(), "{what}: no text field");
    for field in fields {
        let (fill, stroke) = frame_at(h, field, surface);
        assert!(
            stands_apart(fill, stroke, surface),
            "{what}: the field at {field:?} (fill {fill:?}, outline {stroke:?}) can't be told from the {surface:?} behind it"
        );
    }
}

#[test]
fn only_a_painted_fill_or_outline_stands_apart() {
    let surface = Color32::WHITE;
    // Stroke::NONE is transparent black: nothing is painted, whatever its RGB.
    assert!(!stands_apart(surface, Stroke::NONE, surface));
    assert!(!stands_apart(Color32::WHITE, Stroke::NONE, Color32::from_rgb(250, 250, 250)));
    // A fully transparent fill shows the surface.
    assert!(!stands_apart(Color32::TRANSPARENT, Stroke::NONE, surface));
    assert!(!stands_apart(Color32::TRANSPARENT, Stroke::new(0.5, Color32::BLACK), surface));
    // A transparent outline paints nothing either.
    assert!(!stands_apart(surface, Stroke::new(1.0, Color32::TRANSPARENT), surface));
    // A real 1 px dark outline, or a clearly different opaque fill, does.
    assert!(stands_apart(surface, Stroke::new(1.0, Color32::from_gray(120)), surface));
    assert!(stands_apart(Color32::from_gray(200), Stroke::NONE, surface));
}

#[test]
fn light_text_fields_show_in_dialogs_panes_and_the_ribbon() {
    let mut h = harness();
    h.state_mut().run("app.find", json!({})).unwrap();
    h.run_steps(3);
    let tokens = craft::ui::runtime::env::Env::of_root(&h.ctx).tokens.clone();
    let raised = color(tokens.color.surface.raised);
    assert_visible(&h, "Find and Replace", fields_on(&h, Some("Find and Replace"), &[]), raised);
    let field = h.get_by_role_and_label(Role::TextInput, "Find what:").rect();
    h.get_by_role_and_label(Role::TextInput, "Find what:").click();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::TextInput, "Find what:").is_focused(), "Find what: holds keyboard focus");
    let (fill, stroke) = frame_at(&h, field, raised);
    assert!(stands_apart(fill, stroke, raised), "focused field: fill {fill:?}, outline {stroke:?}");

    let mut h = harness();
    h.state_mut().ui.pane = Some("thesaurus".into());
    h.run_steps(3);
    let tokens = craft::ui::runtime::env::Env::of_root(&h.ctx).tokens.clone();
    // The ribbon's and the status bar's fields sit on the window chrome, not on the pane.
    assert_visible(&h, "Thesaurus pane", fields_on(&h, None, &["Ribbon", "Status Bar"]), color(tokens.color.surface.panel));

    let mut h = harness();
    h.state_mut().ui.tab = "Transitions".into();
    h.run_steps(3);
    let tokens = craft::ui::runtime::env::Env::of_root(&h.ctx).tokens.clone();
    assert_visible(&h, "Transitions ribbon", fields_on(&h, Some("Ribbon"), &[]), color(tokens.color.surface.chrome));
}
