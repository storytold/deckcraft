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
