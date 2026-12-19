//! Ribbon popups: what they open with and how they name their rows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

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

/// Opens Animations ▸ Effect Options and says whether the row `label` is in the menu.
fn effect_options_has(h: &mut egui_kittest::Harness<'static, crate::SlideApp>, label: &str) -> bool {
    h.get_by_label("Effect Options").click();
    h.run_steps(3);
    h.query_by_label(label).is_some()
}

#[test]
fn effect_options_offers_by_paragraph_for_a_whole_box_effect() {
    // Wipe has a direction, so the menu has rows either way; By Paragraph is how a whole box plays.
    let mut h = crate::animpane_tests::bullets_harness("wipe");
    let tb = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("animation.set", &json!({"effect": "wipe", "ids": [tb]})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    h.run_steps(3);
    assert!(effect_options_has(&mut h, "By Paragraph"));
}

#[test]
fn effect_options_hides_the_build_rows_for_a_single_bullet() {
    let mut h = crate::animpane_tests::bullets_harness("wipe");
    crate::animpane_tests::click_row(&mut h, 2, egui::PointerButton::Primary);
    assert!(!effect_options_has(&mut h, "By Paragraph"), "a bullet has no build of its own");
    assert!(h.query_by_label("From Bottom").is_some(), "its direction rows stay");
}

#[test]
fn effect_options_is_off_for_a_single_bullet_with_no_options() {
    let mut h = crate::animpane_tests::bullets_harness("fade");
    crate::animpane_tests::click_row(&mut h, 2, egui::PointerButton::Primary);
    assert!(h.get_by_label("Effect Options").accesskit_node().is_disabled(), "Fade has no options and a bullet no build");
}

#[test]
fn by_paragraph_on_a_clicked_row_changes_only_that_effect() {
    // Two whole-box effects on the same box; the second row is clicked.
    let mut h = crate::animpane_tests::bullets_harness("fade");
    let tb = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    let s = &mut h.state_mut().session;
    s.execute("animation.remove", &json!({"ids": [tb]})).unwrap();
    for effect in ["fade", "wipe"] {
        s.execute("animation.add", &json!({"effect": effect, "ids": [tb]})).unwrap();
    }
    s.execute("edit.select", &json!({"ids": []})).unwrap();
    h.run_steps(3);
    crate::animpane_tests::click_row(&mut h, 2, egui::PointerButton::Primary);
    assert_eq!(h.state().anim_row_index(), Some(1));
    assert!(effect_options_has(&mut h, "By Paragraph"));
    h.get_by_label("By Paragraph").click();
    h.run_steps(3);
    let builds: Vec<String> =
        h.state().session.active().unwrap().current_slide().unwrap().animations.iter().map(|a| format!("{:?}", a.text_build)).collect();
    assert_ne!(builds[0], builds[1], "only the clicked effect plays by paragraph: {builds:?}");
    assert!(builds[1].contains("ByParagraph"), "{builds:?}");
}
