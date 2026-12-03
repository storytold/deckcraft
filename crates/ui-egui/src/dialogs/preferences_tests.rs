//! Preferences applies live and restores its opening settings through both Cancel paths.

use std::sync::Arc;

use deckcraft_engine::Session;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, Node};
use serde_json::{Value, json};

use craft::automation::control::{ControlRequest, Reply};

use crate::control::handle;
use crate::state::Brightness;
use crate::test_harness::harness;
use crate::{Services, SlideApp};

/// The slider itself, not the label drawn beside it.
fn interface_size<'a>(h: &'a Harness<'_, SlideApp>) -> Node<'a> {
    let mut sliders = h.query_all_by_role_and_label(egui::accesskit::Role::Slider, "Interface size");
    let slider = sliders.next().expect("the slider is there");
    assert!(sliders.next().is_none(), "exactly one Interface size slider");
    slider
}

fn open_options(h: &mut Harness<'_, SlideApp>) {
    h.state_mut().open_dialog("preferences", json!({}));
    h.run_steps(3);
}

fn dark(app: &SlideApp) -> bool {
    app.ui.brightness == Brightness::Dark
}

fn request(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) {
    let (request, _reply) = ControlRequest::new(method, params);
    let ctx = h.ctx.clone();
    let Reply::Done(answer) = handle(h.state_mut(), &ctx, &request) else { panic!("{method} must reply") };
    assert_eq!(answer["ok"], true, "{method}: {answer}");
}

fn set(h: &mut Harness<'_, SlideApp>, field: &str, value: Value) {
    request(h, "ui.dialog.set", json!({ "dialog": "top", "field": field, "value": value }));
    h.run_steps(1);
}

fn try_set(h: &mut Harness<'_, SlideApp>, field: &str, value: Value) -> Result<Value, String> {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({ "dialog": "top", "field": field, "value": value }))
        .expect("ui.dialog.set must reply")
}

/// Preferences with the interface catalogs on the host, as the desktop app builds it.
fn translated_options() -> Harness<'static, SlideApp> {
    crate::test_harness::harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |platform| {
        platform.host = craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: "DeckCraft", version: "0" })
            .files(Arc::new(craft::host::ScriptedFiles::new()))
            .i18n(Arc::clone(crate::i18n::catalogs()))
            .build();
    })
}

/// Omitting any editing setting from the live writer or the opening snapshot loses either its preview or its rollback.
#[test]
fn options_cancel_undoes_every_editing_setting() {
    let mut h = harness(Session::with_new(), Services::default());
    let before = serde_json::to_value(&h.state().session.prefs).expect("preferences serialize");
    let mut edited = before.clone();
    for key in [
        "smartGuides",
        "snapToGrid",
        "smartQuotes",
        "autocorrect",
        "acTwoInitials",
        "acSentenceCaps",
        "acDays",
        "acCapsLock",
        "acFractions",
        "acOrdinals",
        "acLists",
    ] {
        edited[key] = json!(!before[key].as_bool().expect("a boolean preference"));
    }
    edited["author"] = json!(format!("{} Z", h.state().session.prefs.author));
    edited["units"] = json!(match h.state().session.prefs.units {
        deckcraft_geom::Unit::Centimeters => deckcraft_geom::Unit::Inches,
        _ => deckcraft_geom::Unit::Centimeters,
    });
    let changes: Vec<_> = edited.as_object().expect("preferences are an object").iter().filter(|(key, value)| before[*key] != **value).collect();

    for closing in ["ui.dialog.cancel", "ui.dialog.confirm"] {
        open_options(&mut h);
        for (key, value) in &changes {
            set(&mut h, key, (*value).clone());
            let applied = serde_json::to_value(&h.state().session.prefs).expect("preferences serialize");
            assert_eq!(&applied[*key], *value, "{key} applies before the dialog closes");
        }
        assert_eq!(serde_json::to_value(&h.state().session.prefs).unwrap(), edited, "all editing values applied");
        request(&mut h, closing, json!({ "dialog": "top" }));
        h.run_steps(1);
        let expected = if closing == "ui.dialog.cancel" { &before } else { &edited };
        assert_eq!(&serde_json::to_value(&h.state().session.prefs).unwrap(), expected, "{closing} settles the transaction");
        assert!(!super::open_keys(&h.ctx).iter().any(|key| key == "preferences"), "the dialog closes");
    }
}

/// Appearance and scale belong to the same transaction even though they live outside engine preferences.
#[test]
fn options_cancel_puts_the_appearance_and_scale_back() {
    let mut h = harness(Session::with_new(), Services::default());
    h.ctx.on_end_pass(
        "preferences input across two passes",
        std::sync::Arc::new(|ui: &mut egui::Ui| {
            if ui.ctx().output(|output| output.num_completed_passes) == 0 {
                ui.ctx().request_discard("preferences input across two passes");
            }
        }),
    );
    let (dark_before, scale_before) = (dark(h.state()), h.state().ui.ui_scale);
    let scale_edited = if scale_before < 1.5 { scale_before + 0.25 } else { scale_before - 0.25 };
    let scale_committed = scale_edited - 0.1;

    for confirm in [false, true] {
        open_options(&mut h);
        let _ = interface_size(&h);
        set(&mut h, "dark", json!(!dark_before));
        assert_ne!(dark(h.state()), dark_before, "appearance applies with the dialog open");
        set(&mut h, "uiScale", json!(scale_edited));
        assert!((h.state().ui.ui_scale - scale_edited).abs() < f32::EPSILON, "scale applies with the dialog open");
        assert_ne!(h.state().ui.ui_scale, scale_before);
        interface_size(&h).set_value_accesskit(f64::from(scale_committed));
        h.run_steps(1);
        assert!((h.state().ui.ui_scale - scale_committed).abs() < f32::EPSILON, "the slider's Set commits across a second pass");

        if confirm {
            request(&mut h, "ui.dialog.confirm", json!({ "dialog": "top" }));
        } else {
            h.key_press(egui::Key::Escape);
        }
        h.run_steps(2);
        let expected_dark = if confirm { !dark_before } else { dark_before };
        let expected_scale = if confirm { scale_committed } else { scale_before };
        assert_eq!(dark(h.state()), expected_dark, "the closing path settles appearance");
        assert!((h.state().ui.ui_scale - expected_scale).abs() < f32::EPSILON, "the closing path settles scale");
        assert!(!super::open_keys(&h.ctx).iter().any(|key| key == "preferences"), "the dialog closes");
    }
}

/// Replacement-list edits apply independently of the nested flags and the parent's cancelled settings.
#[test]
fn autocorrect_list_edits_survive_nested_and_preferences_cancel() {
    let mut h = harness(Session::with_new(), Services::default());
    let (from, to) = ("zzw17entry", "replacement");
    for remove in [false, true] {
        open_options(&mut h);
        h.state_mut().open_dialog("autocorrect", json!({}));
        h.run_steps(3);
        set(&mut h, "from", json!(from));
        set(&mut h, "to", json!(to));
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Add").click_accesskit();
        h.run_steps(2);
        assert!(h.state().session.prefs.ac_entries.iter().any(|(key, value)| key == from && value == to), "Add reaches the engine");
        if remove {
            set(&mut h, "from", json!(from));
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Delete").click_accesskit();
            h.run_steps(2);
            assert!(!h.state().session.prefs.ac_entries.iter().any(|(key, _)| key == from), "Delete reaches the engine");
        }
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        request(&mut h, "ui.dialog.cancel", json!({ "dialog": "top" }));
        h.run_steps(2);
        assert_eq!(h.state().session.prefs.ac_entries.iter().any(|(key, _)| key == from), !remove, "neither Cancel undoes list edits");
    }
}

/// Setting language through the dialog API rejects an unavailable tag and canonicalizes a valid alias
/// to the same choice `app.language` would store.
#[test]
fn preferences_language_set_rejects_unavailable_and_canonicalizes_aliases() {
    let mut h = translated_options();
    // The embedded faces without craft-fonts have no Han glyphs; the stored choice is what's checked.
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.state_mut().run("app.language", json!({ "lang": "en" })).unwrap();
    h.run_steps(2);
    let expected = h.state_mut().run("app.language", json!({ "lang": "zh-TW" })).unwrap();
    assert_eq!(expected["language"], "zh-hant");
    h.state_mut().run("app.language", json!({ "lang": "en" })).unwrap();
    h.run_steps(2);

    open_options(&mut h);
    let refused = try_set(&mut h, "language", json!("ja"));
    assert!(refused.is_err(), "an unavailable tag is refused: {refused:?}");
    assert!(refused.unwrap_err().contains("language"), "the refusal names the field");
    assert_eq!(h.state().ui.language, "en", "the draft is left unchanged");

    try_set(&mut h, "language", json!("zh-TW")).expect("a valid alias is accepted");
    h.run_steps(1);
    assert_eq!(h.state().ui.language, expected["language"], "the dialog stores the same choice as app.language");
}

/// An unrecognized saved language is normalized on load, so Cancel can restore the opening choice.
#[test]
fn cancel_restores_a_normalized_saved_language() {
    let path = std::env::temp_dir().join(format!("deckcraft-prefs-lang-{}-{}", std::process::id(), "cancel"));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    let mut settings = crate::settings::DeckSettings::default();
    settings.ui.language = "ja".into();
    let (mut store, _) = craft::settings::SettingsStore::open_with(craft::settings::OpenOptions::new(craft::settings::Location::Dir(path.clone())));
    store.set(settings);
    store.flush().unwrap();
    drop(store);

    let mut h = crate::test_harness::harness_with(
        Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        |platform| {
            platform.host = craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: "DeckCraft", version: "0" })
                .files(Arc::new(craft::host::ScriptedFiles::new()))
                .i18n(Arc::clone(crate::i18n::catalogs()))
                .build();
            platform.settings = craft::settings::Location::Dir(path.clone());
        },
    );
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    assert_eq!(h.state().ui.language, "auto", "the opening choice is a valid language");

    open_options(&mut h);
    try_set(&mut h, "language", json!("zh-hant")).expect("an offered language applies");
    h.run_steps(1);
    assert_eq!(h.state().ui.language, "zh-hant");
    request(&mut h, "ui.dialog.cancel", json!({ "dialog": "top" }));
    h.run_steps(1);
    assert_eq!(h.state().ui.language, "auto", "Cancel restores the normalized opening choice");
    drop(h);
    let _ = std::fs::remove_dir_all(path);
}
