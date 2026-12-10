//! The Eyedropper on the slide canvas through real egui input.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use craft::color_ui::ui::{ColorPick, ThemeColorMenu};
use craft::ui::runtime::requests::HostAnswer;
use deckcraft_engine::Session;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::eyedropper::{self, Target};
use crate::{Services, SlideApp};

const RED: deckcraft_color::Rgba = deckcraft_color::Rgba::rgb(255, 0, 0);

fn harness() -> Harness<'static, SlideApp> {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
    session.execute("shape.fill", &json!({"color": RED.hex()})).unwrap();
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1400.0, 900.0)), |_| {});
    rerun_input_passes(&h);
    h.run_steps(4);
    h
}

// A second pass in each input frame must neither repeat an answer nor lose an arming.
fn rerun_input_passes(h: &Harness<'static, SlideApp>) {
    h.ctx.on_end_pass(
        "eyedropper-input-rerun",
        Arc::new(|ui| {
            if ui.ctx().current_pass_index() == 0 && ui.input(|i| !i.events.is_empty()) {
                ui.ctx().request_discard("exercise eyedropper routing in a second pass");
            }
        }),
    );
}

fn menu() -> &'static str {
    "test"
}

/// A colour menu asked for the Eyedropper.
fn ask(h: &mut Harness<'static, SlideApp>) {
    eyedropper::arm(h.state_mut(), Target::Menu(menu().into()));
    h.run_steps(3);
}

/// Where a point of the slide is on screen.
fn at(h: &Harness<'static, SlideApp>, x: f32, y: f32) -> Pos2 {
    let app = h.state();
    let r = app.slide_rect().expect("the slide is drawn");
    r.min + egui::vec2(x, y) * app.canvas_scale()
}

fn click(h: &mut Harness<'static, SlideApp>, pos: Pos2) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(2);
}

fn selection(h: &Harness<'static, SlideApp>) -> Vec<u32> {
    h.state().session.doc().unwrap().selection.shapes.iter().map(|s| s.0).collect()
}

#[test]
fn a_click_on_the_slide_takes_the_colour_under_it_and_nothing_else_happens() {
    let mut h = harness();
    let before = selection(&h);
    let revision = h.state().session.doc().unwrap().revision;
    ask(&mut h);
    assert!(h.state().eyedropper.is_some(), "asking starts the Eyedropper");
    // A hover shows the colour; nothing is chosen yet.
    let on_shape = at(&h, 150.0, 150.0);
    h.input_mut().events.push(Event::PointerMoved(on_shape));
    h.run_steps(3);
    assert!(h.state().eyedropper.is_some() && h.state().host_answers.is_empty());
    click(&mut h, on_shape);
    assert!(h.state().eyedropper.is_none(), "one click ends it");
    assert!(matches!(h.state().host_answers.as_slice(), [HostAnswer::Eyedropper { key, .. }] if key == menu()));
    assert!(ThemeColorMenu::take_answer(&mut h.state_mut().host_answers, "other").is_none(), "another menu cannot take the answer");
    let red = ColorPick::Rgb(RED);
    assert_eq!(ThemeColorMenu::take_answer(&mut h.state_mut().host_answers, menu()), Some(red.clone()), "the shape's fill reaches its asker");
    assert!(ThemeColorMenu::take_answer(&mut h.state_mut().host_answers, menu()).is_none(), "taken once");
    assert_eq!(selection(&h), before, "the click did not select or move anything");
    assert_eq!(h.state().session.doc().unwrap().revision, revision, "the deck is untouched");
    // Beside the shape the same click takes the slide's background instead.
    ask(&mut h);
    let empty = at(&h, 700.0, 450.0);
    click(&mut h, empty);
    let bg = ThemeColorMenu::take_answer(&mut h.state_mut().host_answers, menu()).expect("a colour");
    assert_ne!(bg, red);
}

#[test]
fn escape_and_a_click_off_the_slide_take_nothing() {
    let mut h = harness();
    ask(&mut h);
    let on_shape = at(&h, 150.0, 150.0);
    h.input_mut().events.push(Event::PointerMoved(on_shape));
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    assert!(h.state().eyedropper.is_none(), "Esc cancels");
    assert!(h.state().host_answers.is_empty());

    ask(&mut h);
    let off = h.state().slide_rect().unwrap().min - egui::vec2(10.0, 10.0);
    assert!(h.state().canvas_rect().unwrap().contains(off), "the pasteboard case reaches the canvas tool");
    click(&mut h, off);
    assert!(h.state().eyedropper.is_none(), "a click beside the slide cancels");
    assert!(h.state().host_answers.is_empty());

    ask(&mut h);
    let outside = h.state().canvas_rect().unwrap().min - egui::vec2(1.0, 1.0);
    h.input_mut().events.push(Event::PointerMoved(outside));
    h.run_steps(2);
    h.input_mut().events.push(Event::PointerButton { pos: outside, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!(h.state().eyedropper.is_none(), "a press outside the canvas disarms before release");
    assert!(h.state().host_answers.is_empty());
    h.input_mut().events.push(Event::PointerButton { pos: outside, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!(h.state().host_answers.is_empty(), "the later release cannot hand back a colour");
}

#[test]
fn set_transparent_color_takes_the_colour_clicked_in_the_picture() {
    // Red on the left half, blue on the right.
    let blue = [0, 0, 255, 255];
    let pixels = (0..8).flat_map(|i| if i % 4 < 2 { [255, 0, 0, 255] } else { blue }).collect();
    let png = deckcraft_render::Image { width: 4, height: 2, pixels }.to_png();
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let data = deckcraft_engine::cmd::base64_encode(&png);
    session.execute("insert.picture", &json!({"data": data, "name": "a.png", "rect": [100, 100, 400, 200]})).unwrap();
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 1200.0)), |_| {});
    h.state_mut().ui.tab = "Picture Format".into();
    rerun_input_passes(&h);
    h.run_steps(4);
    h.get_by_label("Color").click();
    h.run_steps(3);
    h.get_by_label("Set Transparent Color").click();
    h.run_steps(3);
    assert!(h.state().eyedropper.is_some(), "the command arms the pointer");
    let blue_half = at(&h, 450.0, 200.0);
    click(&mut h, blue_half);
    assert!(h.state().eyedropper.is_none(), "one click ends it");
    assert!(h.state().host_answers.is_empty(), "the colour went to the picture, not to a menu");
    let doc = h.state().session.doc().unwrap();
    let clear = doc.shapes().iter().find_map(|sh| match &sh.kind {
        deckcraft_model::ShapeKind::Picture { fill, .. } => Some(fill.adjust.clear_color),
        _ => None,
    });
    let [r, g, b, _] = blue;
    assert_eq!(clear, Some(Some(deckcraft_color::Rgba::rgb(r, g, b))));
}

/// An arming belongs to the presentation it was armed in: after a switch to another window, a click
/// there must not set the transparent colour of that presentation's selected picture.
#[test]
fn a_document_switch_ends_set_transparent_color() {
    let png = deckcraft_render::Image { width: 1, height: 1, pixels: vec![0, 0, 255, 255] }.to_png();
    let picture = json!({"data": deckcraft_engine::cmd::base64_encode(&png), "name": "a.png", "rect": [100, 100, 400, 200]});
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("insert.picture", &picture).unwrap();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("insert.picture", &picture).unwrap();
    session.execute("window.next", &json!({"index": 0})).unwrap();
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 1200.0)), |_| {});
    rerun_input_passes(&h);
    h.run_steps(4);
    eyedropper::arm(h.state_mut(), Target::TransparentColor);
    h.run_steps(3);
    assert!(h.state().eyedropper.is_some(), "the command arms the pointer");
    h.state_mut().session.execute("window.next", &json!({"index": 1})).unwrap();
    h.run_steps(3);
    let inside = at(&h, 300.0, 200.0);
    click(&mut h, inside);
    assert!(h.state().eyedropper.is_none(), "the switch ends the arming");
    let transparent = h.state().session.documents().iter().flat_map(|d| d.shapes()).any(|sh| match &sh.kind {
        deckcraft_model::ShapeKind::Picture { fill, .. } => fill.adjust.clear_color.is_some(),
        _ => false,
    });
    assert!(!transparent, "no picture took a transparent colour");
}
