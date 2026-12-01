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

#[test]
fn add_animation_shows_effect_names_as_written() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Add Animation").click();
    h.run_steps(4);
    assert!(h.query_by_label("Grow & Turn").is_some(), "the ampersand of an effect name is taken as a mnemonic marker");
}
