//! Ribbon popups: what they open with and how they name their rows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::AnimClass;
use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use super::picture_styles_tests::picture_format;
use crate::{Services, SlideApp};

const WIDTH: f32 = 1440.0;

#[test]
fn compress_options_open_with_the_print_resolution_chosen() {
    let mut h = picture_format(WIDTH);
    h.get_by_label("Compress Pictures").click();
    h.run_steps(4);
    let print = h.get_by_role_and_label(Role::RadioButton, "Print (220 ppi): excellent quality on most printers and screens");
    assert_eq!(print.accesskit_node().toggled(), Some(Toggled::True), "the session's resolution is chosen when the options open");
}

/// The Animations popup tiles stand no taller than about twice the ribbon strip's, and the last animation in
/// the list can be scrolled into the window and picked there (#2692: at the card size only a few rows stood
/// in the window and the rest of the list was off screen).
#[test]
fn animation_popup_tiles_match_strip_size_and_the_last_one_can_be_picked() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    let strip_tile = h.get_by_role_and_label(Role::RadioButton, "Appear").rect();
    // The gallery's More button stands in the strip's row; another group may offer a More of its own.
    let more = h
        .query_all_by_role_and_label(Role::Button, "More")
        .min_by(|a, b| {
            let dist = |n: &egui_kittest::Node<'_>| (n.rect().center().y - strip_tile.center().y).abs();
            dist(a).partial_cmp(&dist(b)).unwrap_or(std::cmp::Ordering::Equal)
        })
        .expect("the Animations gallery has a More button");
    more.click();
    h.run_steps(4);
    let first_popup_tile = h.get_by_role_and_label(Role::ListItem, "Appear").rect();
    assert!(
        first_popup_tile.height() < strip_tile.height() * 2.0,
        "popup tiles ({} tall) are strip-sized ({} tall), so rows of the list stand in the window",
        first_popup_tile.height(),
        strip_tile.height()
    );
    // Wheel over the popup until the list's last tile stands in the window, then pick it there.
    h.input_mut().events.push(egui::Event::PointerMoved(first_popup_tile.center()));
    for _ in 0..8 {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.run_steps(6);
    let last = h.get_by_role_and_label(Role::ListItem, "Custom Path");
    let window = h.ctx.content_rect();
    assert!(
        last.rect().max.y <= window.max.y && last.rect().min.y >= window.min.y,
        "the last tile stands inside the window at {:?}, after scrolling",
        last.rect()
    );
    last.click();
    h.run_steps(4);
    let picked = {
        let active = h.state().session.active().expect("the sample deck is active");
        active.doc.slides[active.selection.slide].animations.iter().any(|a| a.effect == "customPath")
    };
    assert!(picked, "picking the scrolled-to tile applies its animation");
}

#[test]
fn add_animation_shows_effect_names_as_written() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Add Animation").click();
    h.run_steps(4);
    assert!(h.query_by_label("Grow & Turn").is_some(), "the ampersand of an effect name is taken as a mnemonic marker");
}

/// The selected slide's effects as (effect, class), in sequence order.
fn effects(h: &Harness<'_, SlideApp>) -> Vec<(String, AnimClass)> {
    let active = h.state().session.active().expect("a document is open");
    active.doc.slides[active.selection.slide].animations.iter().map(|a| (a.effect.clone(), a.class)).collect()
}

/// With only clips selected, the Animations tab offers Play, Pause and Stop first in its strip
/// and under Add Animation, which adds each after the clip's other effects, so a click sequence
/// can play, pause and stop it between other steps (#973). Other shapes aren't offered them.
#[test]
fn media_effects_are_offered_for_clips_and_add_in_sequence() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::RadioButton, "Play").is_none(), "a picture is offered Play in the strip");
    h.get_by_role_and_label(Role::Button, "Add Animation").click();
    h.run_steps(4);
    assert!(h.query_all_by_role_and_label(Role::MenuItem, "Fade").next().is_some(), "Add Animation is open");
    assert!(h.query_by_role_and_label(Role::MenuItem, "Pause").is_none(), "a picture is offered Pause under Add Animation");

    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    // A bare WAV header: embedded as a clip, never played here.
    let data = deckcraft_engine::cmd::base64_encode(b"RIFF\0\0\0\0WAVE");
    let clip = s.execute("insert.audio", &json!({"name": "a.wav", "data": data})).unwrap()["id"].clone();
    s.execute("edit.select", &json!({"ids": [clip]})).unwrap();
    s.execute("animation.add", &json!({"effect": "fade"})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(WIDTH, 900.0)), |_| {});
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::RadioButton, "Play").is_some(), "a clip is offered Play in the strip");
    for label in ["Play", "Pause", "Stop"] {
        h.get_by_role_and_label(Role::Button, "Add Animation").click();
        h.run_steps(4);
        h.get_by_role_and_label(Role::MenuItem, label).click();
        h.run_steps(4);
    }
    let media = |e: &str| (e.to_string(), AnimClass::Media);
    assert_eq!(effects(&h), [("fade".to_string(), AnimClass::Entrance), media("play"), media("pause"), media("stop")]);
}
