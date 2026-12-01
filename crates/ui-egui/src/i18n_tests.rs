use crate::{Services, Session};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use serde_json::json;

/// The production window with the interface catalogs on its host, as the desktop app builds it.
fn translated_window() -> egui_kittest::Harness<'static, crate::SlideApp> {
    let mut session = Session::new();
    deckcraft_engine::sample::open_sample(&mut session).unwrap();
    crate::test_harness::harness_with(
        session,
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        |platform| {
            platform.host = craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: "DeckCraft", version: "0" })
                .files(std::sync::Arc::new(craft::host::ScriptedFiles::new()))
                .i18n(std::sync::Arc::clone(crate::i18n::catalogs()))
                .build();
        },
    )
}

/// DeckCraft's own catalogs parse without a rejected row, so no translated string silently falls
/// back to English.
#[test]
fn the_embedded_catalogs_have_no_rejected_rows() {
    assert_eq!(crate::i18n::catalogs().check_all(), Vec::<String>::new());
}

/// `app.language` takes any tag of an offered language and redraws the ribbon tabs, the status
/// bar's words and the command labels in it; English brings the English back.
#[test]
fn the_interface_language_switches_the_shell_and_back() {
    let mut h = translated_window();
    // The embedded faces without craft-fonts have no Han glyphs; the labels are what's checked.
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.state_mut().run("app.language", json!({"lang": "en"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.query_all_by_role_and_label(Role::Tab, "Insert").count(), 1, "English tabs first");

    let chosen = h.state_mut().run("app.language", json!({"lang": "zh-TW"})).unwrap();
    assert_eq!(chosen["language"], "zh-hant");
    assert_eq!(chosen["shown"], "zh-hant");
    h.run_steps(3);
    assert_eq!(h.query_all_by_role_and_label(Role::Tab, "插入").count(), 1, "the Insert tab follows the language");
    assert_eq!(h.query_all_by_role_and_label(Role::Tab, "Insert").count(), 0, "and the English tab is gone");
    assert!(h.query_all_by_label_contains("張，共").next().is_some(), "the status bar's slide count follows");
    let preferences = crate::i18n::command_label(h.state().host.lang(), "app.preferences", "Preferences…");
    assert_ne!(preferences, "Preferences…", "command labels follow");
    assert_eq!(h.state().ui.language, "zh-hant", "the choice is kept with the interface state");

    h.state_mut().run("app.language", json!({"lang": "en"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.query_all_by_role_and_label(Role::Tab, "Insert").count(), 1, "English comes back");
}

/// A language this build can't show is refused and changes nothing.
#[test]
fn an_unavailable_language_is_refused() {
    let mut h = translated_window();
    h.state_mut().run("app.language", json!({"lang": "en"})).unwrap();
    let refused = h.state_mut().run("app.language", json!({"lang": "ja"}));
    assert!(refused.is_err());
    assert_eq!(h.state().ui.language, "en");
}

/// Preferences offers the interface language, and its own labels follow the language shown.
#[test]
fn preferences_offer_the_interface_language_in_that_language() {
    let mut h = translated_window();
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    for (lang, label) in [("en", "Interface language"), ("zh-hant", "介面語言")] {
        h.state_mut().run("app.language", json!({"lang": lang})).unwrap();
        h.run_steps(2);
        h.state_mut().run("app.preferences", json!({})).unwrap();
        h.run_steps(4);
        assert!(h.query_all_by_label_contains(label).next().is_some(), "{lang}: the {label:?} row");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
    }
}
