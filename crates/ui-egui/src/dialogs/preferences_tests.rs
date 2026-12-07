//! Options applies live in Backstage and restores its opening settings on Cancel / Escape.

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT as _, Queryable};
use egui_kittest::{Harness, Node};
use serde_json::{Value, json};

use craft::automation::control::{ControlRequest, Reply};

use crate::backstage::Page;
use crate::control::handle;
use crate::state::Brightness;
use crate::test_harness::harness;
use crate::{Services, SlideApp};

fn interface_size<'a>(h: &'a Harness<'_, SlideApp>) -> Node<'a> {
    let mut sliders = h.query_all_by_role_and_label(egui::accesskit::Role::Slider, "Interface size");
    let slider = sliders.next().expect("the slider is there");
    assert!(sliders.next().is_none(), "exactly one Interface size slider");
    slider
}

fn in_file_navigation(node: &Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(node) = parent {
        let access = node.accesskit_node();
        if access.role() == Role::Group && access.label().as_deref() == Some("File navigation") {
            return true;
        }
        parent = node.parent();
    }
    false
}

/// Finds a button in the Options body/footer, excluding the Backstage File navigation sidebar.
fn options_button<'a>(h: &'a Harness<'_, SlideApp>, label: &'a str) -> Node<'a> {
    h.query_all_by_role_and_label(Role::Button, label).find(|node| !in_file_navigation(node)).unwrap_or_else(|| panic!("no Options button {label:?}"))
}

fn open_options(h: &mut Harness<'_, SlideApp>) {
    h.state_mut().run("app.preferences", json!({})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().backstage.as_ref().map(|b| b.page), Some(Page::Options));
}

fn dark(app: &SlideApp) -> bool {
    app.ui.brightness == Brightness::Dark
}

fn try_request(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) -> Value {
    let (request, _reply) = ControlRequest::new(method, params);
    let ctx = h.ctx.clone();
    let Reply::Done(answer) = handle(h.state_mut(), &ctx, &request) else { panic!("{method} must reply") };
    answer
}

fn request(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) {
    let answer = try_request(h, method, params);
    assert_eq!(answer["ok"], true, "{method}: {answer}");
}

fn set(h: &mut Harness<'_, SlideApp>, field: &str, value: Value) {
    request(h, "ui.dialog.set", json!({ "dialog": "top", "field": field, "value": value }));
    h.run_steps(1);
}

#[test]
fn options_cancel_undoes_every_editing_setting_and_save_keeps_them() {
    let mut h = harness(Session::with_new(), Services::default());
    let before = h.state().session.prefs.clone();

    for save in [false, true] {
        open_options(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Editing & Proofing").click_accesskit();
        h.run_steps(2);
        for label in ["Show smart guides", "Snap objects to grid", "Replace straight quotes with smart quotes", "AutoCorrect as you type"] {
            h.get_by_role_and_label(egui::accesskit::Role::CheckBox, label).click_accesskit();
            h.run_steps(1);
        }
        assert_ne!(h.state().session.prefs.smart_guides, before.smart_guides);
        assert_ne!(h.state().session.prefs.snap_to_grid, before.snap_to_grid);
        assert_ne!(h.state().session.prefs.smart_quotes, before.smart_quotes);
        assert_ne!(h.state().session.prefs.autocorrect, before.autocorrect);

        let button = if save { "Save" } else { "Cancel" };
        options_button(&h, button).click_accesskit();
        h.run_steps(2);
        assert!(!h.state().backstage_open(), "{button} closes Options");
        if save {
            assert_ne!(h.state().session.prefs.smart_guides, before.smart_guides);
        } else {
            assert_eq!(h.state().session.prefs.smart_guides, before.smart_guides);
            assert_eq!(h.state().session.prefs.snap_to_grid, before.snap_to_grid);
            assert_eq!(h.state().session.prefs.smart_quotes, before.smart_quotes);
            assert_eq!(h.state().session.prefs.autocorrect, before.autocorrect);
        }
    }
}

/// Appearance and scale belong to the same transaction even though they live outside engine preferences.
#[test]
fn options_cancel_puts_the_appearance_and_scale_back() {
    let mut h = harness(Session::with_new(), Services::default());
    let (dark_before, scale_before) = (dark(h.state()), h.state().ui.ui_scale);
    let scale_committed = if scale_before < 1.5 { scale_before + 0.25 } else { scale_before - 0.25 };

    for confirm in [false, true] {
        open_options(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Appearance").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Dark appearance").click_accesskit();
        h.run_steps(1);
        assert_ne!(dark(h.state()), dark_before, "appearance applies with Options open");
        interface_size(&h).set_value_accesskit(f64::from(scale_committed));
        h.run_steps(2);
        assert!((h.state().ui.ui_scale - scale_committed).abs() < f32::EPSILON, "scale applies with Options open");

        if confirm {
            options_button(&h, "Save").click_accesskit();
        } else {
            h.key_press(egui::Key::Escape);
        }
        h.run_steps(2);
        let expected_dark = if confirm { !dark_before } else { dark_before };
        let expected_scale = if confirm { scale_committed } else { scale_before };
        assert_eq!(dark(h.state()), expected_dark, "the closing path settles appearance");
        assert!((h.state().ui.ui_scale - expected_scale).abs() < f32::EPSILON, "the closing path settles scale");
        assert!(!h.state().backstage_open(), "Options closes");
    }
}

#[test]
fn options_reset_to_defaults_restores_defaults_and_remains_cancelable() {
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().ui.brightness = Brightness::Dark;
    h.state_mut().ui.ui_scale = 1.5;
    h.state_mut().session.prefs.smart_guides = false;
    open_options(&mut h);
    options_button(&h, "Reset to defaults").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().ui.brightness, Brightness::Light);
    assert!((h.state().ui.ui_scale - 1.0).abs() < f32::EPSILON);
    assert!(h.state().session.prefs.smart_guides);

    options_button(&h, "Cancel").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().ui.brightness, Brightness::Dark, "Cancel restores pre-reset state");
    assert!((h.state().ui.ui_scale - 1.5).abs() < f32::EPSILON);
    assert!(!h.state().session.prefs.smart_guides);
}

/// Replacement-list edits apply independently of the AutoCorrect dialog flags and Options Cancel.
#[test]
fn autocorrect_list_edits_survive_nested_and_preferences_cancel() {
    let mut h = harness(Session::with_new(), Services::default());
    let (from, to) = ("zzw17entry", "replacement");
    for remove in [false, true] {
        open_options(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Editing & Proofing").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "AutoCorrect Options…").click_accesskit();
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
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click_accesskit();
        h.run_steps(2);
        assert_eq!(h.state().session.prefs.ac_entries.iter().any(|(key, _)| key == from), !remove, "neither Cancel undoes list edits");
    }
}

/// Cancel puts back a saved language this build doesn't offer (a code a build with more catalogs
/// wrote, which `UiState::sanitized` keeps), rather than leaving the one picked in Options.
#[test]
fn options_cancel_keeps_a_saved_language_this_build_does_not_offer() {
    crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n");
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().ui.language = "ko".into();
    open_options(&mut h);

    h.state_mut().run("app.language", json!({"language": "de"})).expect("German is offered");
    h.run_steps(2);
    assert_eq!(h.state().ui.language, "de");

    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().ui.language, "ko", "Esc restores the saved code");
    assert!(!h.state().backstage_open(), "and Options closes");
}

/// Automation edits preferences via `ui.options` and confirms or cancels the transaction.
#[test]
fn automation_ui_options_edits_and_settles_transaction() {
    let mut h = harness(Session::with_new(), Services::default());
    let before = crate::dialogs::preferences::of(h.state());
    let edited_author = format!("{} Auto", before.author);
    let edited_units =
        if before.units == deckcraft_geom::Unit::Centimeters { deckcraft_geom::Unit::Inches } else { deckcraft_geom::Unit::Centimeters };

    for action in ["cancel", "save"] {
        request(
            &mut h,
            "ui.options",
            json!({
                "open": true,
                "fields": {
                    "dark": !before.dark,
                    "smartGuides": !before.smart_guides,
                    "author": edited_author,
                    "units": edited_units,
                }
            }),
        );
        h.run_steps(2);
        assert_eq!(h.state().session.prefs.author, edited_author, "edits apply live");
        assert_eq!(h.state().session.prefs.units, edited_units);

        request(&mut h, "ui.options", json!({ "action": action }));
        h.run_steps(2);
        assert!(!h.state().backstage_open(), "{action} settles Options");
        if action == "cancel" {
            assert_eq!(crate::dialogs::preferences::of(h.state()), before, "cancel restores snapshot");
        } else {
            assert_eq!(h.state().session.prefs.author, edited_author, "save keeps edits");
            assert_eq!(h.state().session.prefs.units, edited_units);
        }
    }
}

/// Closing Backstage via automation (`app.backstage {on: false}`) rolls back unsaved Options edits.
#[test]
fn automation_closing_backstage_rolls_back_unsaved_options() {
    let mut h = harness(Session::with_new(), Services::default());
    let before = h.state().session.prefs.smart_guides;
    open_options(&mut h);
    request(&mut h, "ui.options", json!({ "fields": { "smartGuides": !before } }));
    h.run_steps(1);
    assert_ne!(h.state().session.prefs.smart_guides, before);

    h.state_mut().run("app.backstage", json!({ "on": false })).unwrap();
    h.run_steps(2);
    assert!(!h.state().backstage_open());
    assert_eq!(h.state().session.prefs.smart_guides, before, "closing Backstage rolls back Options");
}

/// Pressing Escape on Options from the start screen (no open document) cancels and returns to Home.
#[test]
fn options_escape_on_start_screen_cancels_and_returns_to_home() {
    let mut h = harness(Session::default(), Services::default());
    let before = h.state().session.prefs.smart_guides;
    h.state_mut().open_backstage(Page::Options);
    h.run_steps(3);
    request(&mut h, "ui.options", json!({ "fields": { "smartGuides": !before } }));
    h.run_steps(1);
    assert_ne!(h.state().session.prefs.smart_guides, before);

    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().backstage.as_ref().map(|b| b.page), Some(Page::Home));
    assert_eq!(h.state().session.prefs.smart_guides, before, "Esc restores snapshot on start screen");
}

/// Switching to Arabic sets `RootEnv.direction` to RTL, and Cancel restores LTR.
#[test]
fn root_env_direction_tracks_arabic_rtl_and_restores_ltr_on_cancel() {
    use craft::ui::runtime::env::{Direction, Env};

    crate::i18n::use_fixture("ar", "@id\tlanguage.name\tالعربية\n\tCancel\tإلغاء الأمر\n");
    let mut h = harness(Session::with_new(), Services::default());
    h.run_steps(2);
    assert_eq!(Env::of_root(&h.ctx).direction, Direction::Ltr);

    open_options(&mut h);
    request(&mut h, "ui.options", json!({ "fields": { "language": "ar" } }));
    h.run_steps(3);
    assert_eq!(Env::of_root(&h.ctx).direction, Direction::Rtl, "Arabic switches RootEnv.direction to RTL");

    options_button(&h, "إلغاء الأمر").click_accesskit();
    h.run_steps(3);
    assert_eq!(h.state().ui.language, crate::i18n::AUTO);
    assert_eq!(Env::of_root(&h.ctx).direction, Direction::Ltr, "Cancel restores RootEnv.direction to LTR");
}

/// Invalid `ui.options` requests (closed Options, unknown action, or out-of-range/overflowing `uiScale`)
/// return an error without mutating any preferences.
#[test]
fn ui_options_errors_do_not_mutate_preferences_and_validate_ui_scale() {
    let mut h = harness(Session::with_new(), Services::default());
    let before = crate::dialogs::preferences::of(h.state());

    // Editing fields while Options is closed must fail without mutating preferences.
    let closed_err = try_request(&mut h, "ui.options", json!({ "fields": { "smartGuides": !before.smart_guides } }));
    assert_eq!(closed_err["ok"], false, "fields require Options to be open");
    assert_eq!(crate::dialogs::preferences::of(h.state()), before);

    open_options(&mut h);
    // An invalid action combined with valid fields must fail before writing any field.
    let bad_action =
        try_request(&mut h, "ui.options", json!({ "fields": { "smartGuides": !before.smart_guides, "dark": !before.dark }, "action": "invalid" }));
    assert_eq!(bad_action["ok"], false, "unknown action is rejected");
    assert_eq!(crate::dialogs::preferences::of(h.state()), before, "rejected action leaves preferences untouched");

    // Out-of-range and f32-overflowing `uiScale` values must be rejected without mutating other fields.
    for bad_scale in [json!(0.1), json!(-1.0), json!(3.5), json!(1.0e308)] {
        let reply = try_request(&mut h, "ui.options", json!({ "fields": { "smartGuides": !before.smart_guides, "uiScale": bad_scale } }));
        assert_eq!(reply["ok"], false, "uiScale {bad_scale} must be rejected");
        assert_eq!(crate::dialogs::preferences::of(h.state()), before, "rejected uiScale mutates nothing");
    }

    // Valid scale within `UI_SCALE_RANGE` succeeds.
    request(&mut h, "ui.options", json!({ "fields": { "uiScale": 1.5 } }));
    assert!((h.state().ui.ui_scale - 1.5).abs() < f32::EPSILON);
    request(&mut h, "ui.options", json!({ "action": "cancel" }));
    assert_eq!(crate::dialogs::preferences::of(h.state()), before);
}

/// Saving Options without touching AI Integrations must not overwrite external `app.agents` updates.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn options_save_does_not_overwrite_untouched_external_agents_update() {
    use std::sync::{Arc, Mutex};

    use craft::automation::agents::{AgentSettings, AgentSwitch, WhenAppClosed};

    let base = std::env::temp_dir().join(format!("dc-ui-opts-agents-untouched-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("settings")).unwrap();
    let mut h = harness(Session::with_new(), Services::default());
    let saved = Arc::new(Mutex::new(Vec::<AgentSettings>::new()));
    let into = saved.clone();
    let save: crate::agents::SaveFn = Box::new(move |settings| {
        into.lock().unwrap().push(settings.clone());
        Ok(())
    });
    let agents = crate::agents::Agents::new(
        Some(base.join("settings")),
        "DeckCraft test".into(),
        AgentSwitch::fixed(true, false),
        AgentSettings::default(),
        save,
    )
    .with_default_folder(None);
    h.state_mut().with_agents(agents);
    h.run_steps(2);

    open_options(&mut h);
    // Simulate an external update to `app.agents` while Options stays on General.
    let updated = if AgentSettings::default().when_app_closed == WhenAppClosed::Headless { "launch" } else { "headless" };
    crate::agents::command(h.state_mut(), &json!({ "whenAppClosed": updated })).unwrap();
    let external_saved = crate::agents::page_state(h.state()).unwrap().0;
    let count_before_save = saved.lock().unwrap().len();

    options_button(&h, "Save").click_accesskit();
    h.run_steps(2);
    assert_eq!(crate::agents::page_state(h.state()).unwrap().0, external_saved, "external agents update is preserved");
    assert_eq!(saved.lock().unwrap().len(), count_before_save, "untouched agents draft triggers no overwrite");
    let _ = std::fs::remove_dir_all(&base);
}
