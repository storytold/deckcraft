#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use super::*;
use crate::Services;
use crate::icons::Icon;
use crate::test_harness::harness;

const AR: &str = "@id\tlanguage.name\tالعربية\n";

#[test]
fn directional_icons_are_drawn_mirrored_in_arabic_only() {
    crate::icons::register();
    let ar = use_fixture("ar", AR);
    for (icon, flips) in [(Icon::Undo, true), (Icon::IncreaseIndent, true), (Icon::Bold, false), (Icon::Numbering, false)] {
        set_current(Lang::EN);
        let plain = icon.id();
        set_current(ar);
        assert_eq!(icon.id() != plain, flips, "{icon:?}");
        assert!(craft::ui::primitives::has_icon(&icon.id()), "{icon:?}");
    }
    set_current(Lang::EN);
}

#[test]
fn choosing_arabic_mirrors_the_window_and_english_restores_it() {
    let ar = use_fixture("ar", AR);
    assert!(ar.rtl() && !Lang::EN.rtl());
    assert_eq!(normalize_pref("AR"), Some("ar"));

    let mut h = harness(Session::with_new(), Services::default());
    h.run_steps(3);
    let middle = h.ctx.content_rect().center().x;
    let left_of_middle = |h: &egui_kittest::Harness<'_, crate::SlideApp>| h.get_by_role_and_label(Role::Tab, "Insert").rect().center().x < middle;
    assert!(left_of_middle(&h));
    h.state_mut().run("app.language", json!({"language": "ar"})).unwrap();
    h.run_steps(4);
    assert!(!left_of_middle(&h), "the ribbon tabs run from the right");
    h.state_mut().run("app.language", json!({"language": "en"})).unwrap();
    h.run_steps(4);
    assert!(left_of_middle(&h));
    set_current(Lang::EN);
}
