//! Labels built from a number or a name (#2014) are looked up with their `{placeholder}`s before
//! the value goes in, and dialog choices are looked up where they are drawn, so both show in the
//! interface language.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui_kittest::kittest::{NodeT, Queryable};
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
    // A fixture writes numbers as en-US does, whatever the system region.
    assert_eq!(tn(1234, "{n} Column", "{n} Columns"), "1,234 Spalten");
    assert_eq!(fmt(&tn(2, "{name} ({n} slide)", "{name} ({n} slides)"), &[("name", "Kurz")]), "Kurz (2 Folien)");
    // Without a row, the English text comes back with the values in it.
    assert_eq!(fmt(tl!("Opening {name}…"), &[("name", "deck.pptx")]), "Opening deck.pptx…");
    // An English fixture: `Lang::EN` writes numbers as the system region does.
    set_current(crate::i18n::fixture_lang("en", ""));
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

/// The Language list marks a row that has a dictionary with the catalog's whole-entry row, whatever dictionaries this host has.
#[test]
fn language_rows_are_marked_in_the_interface_language() {
    let lang = use_fixture("de", "@id\tlanguage.name\tDeutsch\n\t{name}  (dictionary)\t{name}  (Wörterbuch)\n");
    crate::i18n::set_current(lang);
    assert_eq!(crate::dialogs::language::row_label("Deutsch", true), "Deutsch  (Wörterbuch)");
    assert_eq!(crate::dialogs::language::row_label("Deutsch", false), "Deutsch");
    crate::i18n::set_current(crate::i18n::Lang::EN);
}

/// A number put into a message has the digits of the counts beside it, whatever the region's are.
#[test]
fn numbers_in_messages_are_written_like_counts() {
    let lang = use_fixture("de", "@id\tlanguage.name\tDeutsch\n");
    lang.i18n().set_region(&craft_i18n::Region::from_tag("ar-EG"), craft_i18n::Digits::Locale);
    set_current(lang);
    assert_eq!(crate::i18n::integer(12), tn(12, "{n}", "{n}"));
    assert_ne!(crate::i18n::integer(12), "12");
    set_current(Lang::EN);
}

/// The strings the German smoke check on #2015 found in English: the closed Set Up Show choice,
/// the GitHub link, the dictionary mark in the Language list and the fixed Accessibility Checker
/// issues (#2235). The task pane titles are craft-ui words, in the host's language.
#[test]
fn strings_from_the_german_smoke_check_are_looked_up() {
    use_fixture(
        "de",
        "@id\tlanguage.name\tDeutsch
\tAll slides\tAlle Folien
\tSource on GitHub\tQuellcode auf GitHub
\t{name}  (dictionary)\t{name}  (Wörterbuch)
\tSpelling is checked for languages marked (dictionary).\tDie Rechtschreibung wird für Sprachen geprüft, die mit (Wörterbuch) markiert sind.
\tMissing slide title\tFolientitel fehlt
\tAccessibility issues\tProbleme mit der Barrierefreiheit
\tBulleted\tAufzählung
\tNumbered\tNummerierung
",
    );
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    let show = |h: &mut egui_kittest::Harness<'static, crate::SlideApp>, id: &str| {
        let ctx = h.ctx.clone();
        while !crate::dialogs::open_keys(&ctx).is_empty() {
            crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.close", &json!({"dialog": "top"})).unwrap().unwrap();
            h.run_steps(1);
        }
        h.state_mut().open_dialog(id, json!({}));
        h.run_steps(4);
    };
    show(&mut h, "setupShow");
    assert!(h.query_by_value("All slides").is_none(), "the closed Slides choice");
    h.get_by_value("Alle Folien");
    show(&mut h, "about");
    h.get_by_label("Quellcode auf GitHub");
    show(&mut h, "language");
    // Whether a row carries the mark depends on the installed dictionaries; `language_rows_are_marked_in_the_interface_language` tests the row text.
    assert!(h.query_all_by_label_contains("  (dictionary)").next().is_none());
    show(&mut h, "accessibility");
    assert!(h.query_by_label_contains("Missing slide title").is_none(), "a fixed Accessibility Checker issue");
    assert!(h.query_all_by_label_contains("Folientitel fehlt").next().is_some());
    assert!(h.query_by_label("Accessibility issues").is_none(), "the Accessibility Checker's list");
    h.get_by_label("Probleme mit der Barrierefreiheit");
    show(&mut h, "bullets");
    for (english, german) in [("Bulleted", "Aufzählung"), ("Numbered", "Nummerierung")] {
        assert!(h.query_all_by_label(english).next().is_none(), "the Bullets and Numbering tab {english}");
        assert!(h.query_all_by_label(german).next().is_some(), "the Bullets and Numbering tab {german}");
    }
}

/// A colour opener named after its property (a pattern's Foreground and Background) names it in
/// the interface language, as its field caption does.
#[test]
fn a_colour_opener_names_its_property_in_the_interface_language() {
    use egui_kittest::Harness;
    use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tForeground\tVordergrund\n\tBackground\tHintergrund\n");
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    s.execute("edit.select", &json!({"ids": [r["id"].as_u64().unwrap()]})).unwrap();
    s.execute("shape.fill", &json!({"pattern": {"preset": "pct25", "fg": "accent1", "bg": "bg1"}})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().ui.pane = Some("format".into());
    h.run_steps(4);
    for (english, german) in [("Foreground", "Vordergrund"), ("Background", "Hintergrund")] {
        let named =
            |word: &str| h.query_all_by_role(egui::accesskit::Role::Button).any(|b| b.accesskit_node().label().is_some_and(|l| l.contains(word)));
        assert!(!named(english), "the {english} colour opener");
        assert!(named(german), "the {german} colour opener");
    }
}
