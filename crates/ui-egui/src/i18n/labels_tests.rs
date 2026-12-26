//! Labels built from a number or a name (#2014) are looked up with their `{placeholder}`s before
//! the value goes in, and dialog choices are looked up where they are drawn, so both show in the
//! interface language.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use super::*;
use crate::Services;
use crate::test_harness::harness;

/// German rows for the labels these tests look at, in craft-i18n's format.
const DE: &str = "@id\tlanguage.name\tDeutsch
\tSlide {n}\tFolie {n}
\tAccept All ({n})\tAlle annehmen ({n})
\tNo synonyms for \"{word}\".\tKeine Synonyme für „{word}“.
\tFit\tEinpassen
\tDeckCraft can't find “{text}”.\tDeckCraft findet „{text}“ nicht.
\tMatch {n} of {total} on slide {slide}.\tTreffer {n} von {total} auf Folie {slide}.
@plural\t{n} Column|{n} Columns\t{n} Spalte|{n} Spalten
@plural\t{name} ({n} slide)|{name} ({n} slides)\t{name} ({n} Folie)|{name} ({n} Folien)
";

#[test]
fn a_label_is_looked_up_before_its_values_are_filled_in() {
    let de = fixture_lang("de", DE);
    set_current(de);
    assert_eq!(fmt(tl!("Accept All ({n})"), &[("n", "4")]), "Alle annehmen (4)");
    // A value that looks like a placeholder is not filled in again.
    assert_eq!(fmt(tl!("No synonyms for \"{word}\"."), &[("word", "{n}")]), "Keine Synonyme für „{n}“.");
    // Counts take the language's plural form, also with a second placeholder.
    assert_eq!(tn(1, "{n} Column", "{n} Columns"), "1 Spalte");
    assert_eq!(tn(3, "{n} Column", "{n} Columns"), "3 Spalten");
    assert_eq!(fmt(&tn(2, "{name} ({n} slide)", "{name} ({n} slides)"), &[("name", "Kurz")]), "Kurz (2 Folien)");
    // Without a row, the English text comes back with the values in it.
    assert_eq!(fmt(tl!("Opening {name}…"), &[("name", "deck.pptx")]), "Opening deck.pptx…");
    set_current(Lang::EN);
    assert_eq!(tn(1, "{n} Column", "{n} Columns"), "1 Column");
    assert_eq!(fmt(tl!("Accept All ({n})"), &[("n", "4")]), "Accept All (4)");
}

/// Dialog choices show in the interface language; what they store stays the same.
#[test]
fn dialog_choices_are_drawn_in_the_interface_language() {
    use_fixture("de", DE);
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().ui.zoom = Some(1.5);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(4);
    assert!(h.query_by_label("Fit").is_none());
    h.get_by_label("Einpassen").click();
    h.run_steps(3);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.zoom, None, "the stored choice is Fit, whatever its label");
}

/// Translated labels passed as finished strings stay as `tl!` returned them when the host holds
/// catalogs, instead of being looked up a second time as `Word::plain` (#3246).
#[test]
fn translated_labels_are_not_looked_up_again_by_the_host() {
    use craft::ui::runtime::env::{Label, Word};
    use egui::accesskit::Role;

    // A fixture reproduces the collision ("Left" -> "Links" -> "Verknüpfungen") even without
    // embedded catalogs: `Word::plain` triggers the second lookup, while a plain string does not.
    let embedded: &'static craft_i18n::Embedded =
        Box::leak(Box::new([("de", "", "@id\tlanguage.name\tDeutsch\n\tLeft\tLinks\n\tLinks\tVerknüpfungen\n")]));
    let (catalogs, problems) = I18n::new(embedded, &["de"]);
    assert!(problems.is_empty(), "{problems:?}");
    let de = catalogs.from_code("de").expect("de fixture");
    let words = craft_i18n::Words::from_i18n(Arc::new(catalogs), de);
    let shown = words.get(Word::plain("Left"));
    assert_eq!(shown.as_ref(), "Links");
    assert_eq!(Label::from(Word::plain("Links")).resolved(&words).as_str(), "Verknüpfungen");
    assert_eq!(Label::from("Links").resolved(&words).as_str(), "Links");
    assert_eq!(Label::from(kept_colon("Links")).resolved(&words).as_str(), "Links");
    assert_eq!(Label::from(kept_colon("Width (cm):")).resolved(&words).as_str(), "Width (cm):");

    // With the real embedded catalogs installed on the host, the same guarantee holds and ribbon
    // buttons passed as finished strings render in German through that host.
    if !CRAFT_I18N.is_empty() {
        let mut h = crate::test_harness::harness_with(
            Session::with_new(),
            Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| {
                platform.host = craft::host::Host::builder(craft::host::AppInfo {
                    id: "deckcraft",
                    name: crate::flavor::app_name(),
                    version: crate::flavor::version(),
                })
                .files(Arc::new(craft::host::ScriptedFiles::new()))
                .i18n(host_i18n())
                .build();
            },
        );
        let de = Lang::from_code("de").expect("de is offered when catalogs are embedded");
        h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
        h.run_steps(3);
        assert_eq!(h.state().host.lang(), host_lang(de));
        let host_words = craft_i18n::Words::from_i18n(host_i18n(), host_lang(de));
        for key in ["Left", "Theme"] {
            let once = tr(de, key);
            let twice = tr(de, once);
            if twice != once {
                assert_eq!(Label::from(Word::plain(once)).resolved(&host_words).as_str(), twice);
                assert_eq!(Label::from(once).resolved(&host_words).as_str(), once);
                assert_eq!(Label::from(kept_colon(once)).resolved(&host_words).as_str(), once);
            }
        }
        h.get_by_role_and_label(Role::Button, tr(de, "New Slide"));
    }
}
