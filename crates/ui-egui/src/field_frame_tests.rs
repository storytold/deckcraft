//! Text fields must show where they are: in the light theme the field was as white as the dialog,
//! pane or ribbon it sits on and had no outline, so only its label (or hint) was visible (#1204).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui::epaint::Shape;
use egui::{Color32, Rect, Stroke};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness(Session::with_new(), Services::default());
    h.state_mut().ui.brightness = Default::default();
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

/// The frame painted for the text field at `field` (its fill and outline): of the rectangles laid
/// exactly over it (a field's layers may include an unpainted one) the one that stands apart from
/// `surface`, else the first.
fn frame_at(h: &Harness<'_, SlideApp>, field: Rect, surface: Color32) -> (Color32, Stroke) {
    let frames: Vec<(Color32, Stroke)> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Rect(r) if r.rect.min.distance(field.min) < 2.0 && r.rect.max.distance(field.max) < 2.0 => Some((r.fill, r.stroke)),
            _ => None,
        })
        .collect();
    frames
        .iter()
        .copied()
        .find(|(fill, stroke)| stands_apart(*fill, *stroke, surface))
        .or_else(|| frames.first().copied())
        .unwrap_or_else(|| panic!("no frame painted for the field at {field:?}"))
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

/// The field stands apart from `surface` by its fill or by its outline.
fn assert_visible(h: &Harness<'_, SlideApp>, what: &str, surface: Color32) {
    let fields: Vec<Rect> = h.query_all_by_role(Role::TextInput).map(|n| n.rect()).collect();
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
    h.state_mut().open_dialog("find-replace", json!({}));
    h.run_steps(3);
    let tokens = craft::ui::runtime::env::Env::of_root(&h.ctx).tokens.clone();
    let raised = color(tokens.color.surface.raised);
    assert_visible(&h, "Find and Replace", raised);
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
    assert_visible(&h, "Thesaurus pane", color(tokens.color.surface.panel));

    let mut h = harness();
    h.state_mut().ui.tab = "Transitions".into();
    h.run_steps(3);
    let tokens = craft::ui::runtime::env::Env::of_root(&h.ctx).tokens.clone();
    assert_visible(&h, "Transitions ribbon", color(tokens.color.surface.chrome));
}
