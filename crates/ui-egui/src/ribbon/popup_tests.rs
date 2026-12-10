//! Ribbon popups: what they open with and how they name their rows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{NodeT, Queryable};

use super::picture_styles_tests::picture_format;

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

/// The Transitions gallery's tiles are as wide as the Animations gallery's, so the names under them read whole
/// ("Fade", "Push" and "Reveal" were cut to "Fa…", "Pu…" and "Re…" on square tiles).
#[test]
fn transition_names_fit_under_their_tiles() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    let animation = h.get_by_role_and_label(Role::RadioButton, "Appear").rect();
    h.state_mut().ui.tab = "Transitions".into();
    h.run_steps(4);
    let transition = h.get_by_role_and_label(Role::RadioButton, "Fade").rect();
    assert!(
        (transition.width() - animation.width()).abs() < 1.0,
        "a transition tile ({} wide) is as wide as an animation tile ({} wide)",
        transition.width(),
        animation.width()
    );
}
