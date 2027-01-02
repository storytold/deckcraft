//! Preferences applies live and restores its opening settings through both Cancel paths.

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

/// #1655: Options › "Automatically preview transitions when selecting them" goes back to what it
/// was when the dialog is cancelled, like the other Options settings.
#[test]
fn options_cancel_undoes_auto_preview_transitions() {
    let mut h = harness(Session::with_new(), Services::default());
    let was = h.state().ui.auto_preview_transitions;
    open_options(&mut h);

    h.query_by_label("Automatically preview transitions when selecting them").expect("checkbox exists").click();
    h.run_steps(2);
    assert_eq!(h.state().ui.auto_preview_transitions, !was);

    h.query_by_label("Cancel").expect("the Cancel button is there").click();
    h.run_steps(2);
    assert_eq!(h.state().ui.auto_preview_transitions, was);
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
    // The author edit applies through `Prefs::set_author`, so the applied state is a choice; the
    // raw values alone are not the whole transaction.
    let applied = {
        let mut applied = edited.clone();
        applied["authorChosen"] = json!(true);
        applied
    };
    let changes: Vec<_> = edited.as_object().expect("preferences are an object").iter().filter(|(key, value)| before[*key] != **value).collect();

    for closing in ["ui.dialog.cancel", "ui.dialog.confirm"] {
        open_options(&mut h);
        for (key, value) in &changes {
            set(&mut h, key, (*value).clone());
            let applied = serde_json::to_value(&h.state().session.prefs).expect("preferences serialize");
            assert_eq!(&applied[*key], *value, "{key} applies before the dialog closes");
        }
        assert_eq!(serde_json::to_value(&h.state().session.prefs).unwrap(), applied, "all editing values applied");
        request(&mut h, closing, json!({ "dialog": "top" }));
        h.run_steps(1);
        let expected = if closing == "ui.dialog.cancel" { &before } else { &applied };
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

/// Cancel puts back a saved language this build doesn't offer (a code a build with more catalogs
/// wrote, which `UiState::sanitized` keeps), rather than leaving the one picked in the dialog.
#[test]
fn options_cancel_keeps_a_saved_language_this_build_does_not_offer() {
    crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n");
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().ui.language = "it".into();
    open_options(&mut h);

    h.state_mut().run("app.language", json!({"language": "de"})).expect("German is offered");
    h.run_steps(2);
    assert_eq!(h.state().ui.language, "de");

    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().ui.language, "it", "Esc restores the saved code");
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "preferences"), "and the dialog closes");
}

/// The account name the first-start lookup applied while Preferences was already open survives an
/// untouched author field: the row adopts it, and neither Cancel nor OK puts the placeholder back
/// over it, even though other settings changed in the same transaction.
#[test]
fn the_late_account_name_survives_an_untouched_author_field() {
    let mut h = harness(Session::with_new(), Services::default());
    for closing in ["ui.dialog.cancel", "ui.dialog.confirm"] {
        open_options(&mut h);
        // The lookup's worker answers after the dialog opened; what `use_system_user_name` does
        // with its answer is this `set_author`.
        h.state_mut().session.prefs.set_author("Ada Lovelace");
        set(&mut h, "smartGuides", json!(false)); // an unrelated edit, the author row untouched
        h.run_steps(1);
        assert_eq!(h.state().session.prefs.author, "Ada Lovelace", "{closing}: the applied name is saved");
        request(&mut h, closing, json!({ "dialog": "top" }));
        h.run_steps(2);
        assert_eq!(h.state().session.prefs.author, "Ada Lovelace", "{closing}: the placeholder does not come back");
        assert!(h.state().session.prefs.author_chosen, "{closing}: the lookup's name stays a choice");
        assert!(!super::open_keys(&h.ctx).iter().any(|key| key == "preferences"), "the dialog closes");
    }
}

/// An edit typed over the adopted name keeps its place: Cancel returns to the name the lookup
/// applied, unfilled again so a later start asks once more, and does not resurrect the edit.
#[test]
fn an_edit_over_the_adopted_name_cancel_returns_to_it() {
    let mut h = harness(Session::with_new(), Services::default());
    open_options(&mut h);
    // The lookup's worker answers while the field is untouched; the row adopts the name.
    h.state_mut().session.prefs.set_author("Ada Lovelace");
    h.run_steps(1);

    set(&mut h, "author", json!("Grace Hopper")); // the person types over the adopted name
    assert_eq!(h.state().session.prefs.author, "Grace Hopper", "the edit applies as typed");
    request(&mut h, "ui.dialog.cancel", json!({ "dialog": "top" }));
    h.run_steps(2);
    assert_eq!(h.state().session.prefs.author, "Ada Lovelace", "Cancel returns to the adopted name");
    assert!(!h.state().session.prefs.author_chosen, "unfilled again, so a later start asks once more");
}

/// Retyping the exact placeholder in the dialog is a choice: it applies live and OK keeps it, so
/// the first-start lookup never replaces it.
#[test]
fn an_author_edited_to_the_exact_placeholder_is_a_choice() {
    let mut h = harness(Session::with_new(), Services::default());
    open_options(&mut h);
    assert_eq!(h.state().session.prefs.author, deckcraft_engine::DEFAULT_AUTHOR, "the run starts unfilled");
    set(&mut h, "author", json!(deckcraft_engine::DEFAULT_AUTHOR));
    assert!(h.state().session.prefs.author_chosen, "the deliberate placeholder applies as a choice");

    request(&mut h, "ui.dialog.confirm", json!({ "dialog": "top" }));
    h.run_steps(2);
    assert_eq!(h.state().session.prefs.author, deckcraft_engine::DEFAULT_AUTHOR);
    assert!(h.state().session.prefs.author_chosen, "OK keeps the choice");
}

/// An applied author edit that Cancel rolls back also un-marks the choice it made: the name and
/// the provenance the dialog opened with come back, without marking the restored name a choice.
#[test]
fn a_cancelled_author_edit_puts_back_the_name_and_provenance() {
    let mut h = harness(Session::with_new(), Services::default());
    open_options(&mut h);
    set(&mut h, "author", json!("Grace Hopper"));
    assert!(h.state().session.prefs.author_chosen, "the edit applies as a choice");

    request(&mut h, "ui.dialog.cancel", json!({ "dialog": "top" }));
    h.run_steps(2);
    assert_eq!(h.state().session.prefs.author, deckcraft_engine::DEFAULT_AUTHOR, "Cancel restores the opened name");
    assert!(!h.state().session.prefs.author_chosen, "and the unfilled state, not a chosen placeholder");
}
