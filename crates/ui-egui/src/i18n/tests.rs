#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use super::*;
use crate::test_harness::harness;
use crate::{Services, UiState};

/// A German catalog for the tests, in craft-i18n's format (context, English, translation).
macro_rules! de_catalog {
    () => {
        "@id\tlanguage.name\tDeutsch
\tHome\tStart
\tInsert\tEinfügen
\tFile\tDatei
\tNew\\nSlide\tNeue\\nFolie
\tSlide {n} of {total}\tFolie {n} von {total}
\tNotes\tNotizen
\t{name} options\tOptionen für {name}
\tSystem language\tSystemsprache
"
    };
}
const DE: &str = de_catalog!();
/// [`DE`] plus the one-line `New Slide` the Home tab's button asks for (craft-i18n has both forms).
/// Kept out of [`DE`] so `t_flat` there still has to find the caption through its line break.
const DE_RIBBON: &str = concat!(de_catalog!(), "\tNew Slide\tNeue Folie\n");

#[test]
fn a_string_without_a_translation_stays_english() {
    let de = fixture_lang("de", DE);
    assert_eq!(tr(de, "Insert"), "Einfügen");
    assert_eq!(tr(de, "New\nSlide"), "Neue\nFolie", "`\\n` in a catalog is a line break");
    assert_eq!(tr(de, "Not in the catalog"), "Not in the catalog");
    assert_eq!(tr(Lang::EN, "Insert"), "Insert");
    assert!(has(de, "Insert") && !has(Lang::EN, "Insert"));
    assert_eq!(de.name(), "Deutsch");
    set_current(de);
    assert_eq!(fmt(t("Slide {n} of {total}"), &[("n", "2"), ("total", "9")]), "Folie 2 von 9");
    assert_eq!(location("Home › Insert"), "Start › Einfügen");
    // A Quick Access Toolbar label is a ribbon caption with its line break saved as a space.
    assert_eq!(t_flat("New Slide"), "Neue Folie");
    assert_eq!(t_flat("Insert"), "Einfügen");
    assert_eq!(t_flat("Not in the catalog"), "Not in the catalog");
    set_current(Lang::EN);
}

#[test]
fn the_language_setting_is_auto_or_an_offered_code() {
    assert_eq!(normalize_pref("auto"), Some(AUTO));
    assert_eq!(normalize_pref(" AUTO "), Some(AUTO));
    assert_eq!(normalize_pref("EN"), Some("en"));
    for bad in ["", "xx", "en-US-x-whatever", "Deutsch"] {
        assert_eq!(normalize_pref(bad), None, "{bad:?}");
    }
    // Tests always resolve the system language to English, so labels can be queried in English.
    assert_eq!(Lang::from_pref(AUTO), Lang::EN);
    assert_eq!(Lang::from_pref("a code from a newer version"), Lang::EN);
    assert_eq!(Lang::all().next(), Some(Lang::EN), "English is first and always offered");
    // A damaged or hand-edited `ui.json` follows the system.
    for bad in ["klingon", "", "d", "de-", "<script>"] {
        assert_eq!(UiState { language: bad.into(), ..Default::default() }.sanitized().language, AUTO, "{bad:?}");
    }
    assert_eq!(UiState { language: "EN".into(), ..Default::default() }.sanitized().language, "en");
    // A code this build doesn't offer (German saved by a release, read by a build without the
    // catalogs) is kept, and the interface follows the system meanwhile.
    for kept in ["it", "PT-br", "zh_Hans"] {
        let ui = UiState { language: kept.into(), ..Default::default() }.sanitized();
        assert_eq!(ui.language, kept.to_ascii_lowercase());
        assert_eq!(Lang::from_pref(&ui.language), Lang::EN);
    }
}

/// A Quick Access Toolbar label a caller supplies through `app.qat` is its own text: it stays as
/// given even when it matches a catalog key, while a built-in label follows the language.
#[test]
fn a_callers_toolbar_label_stays_literal() {
    let de = fixture_lang("de", DE);
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().run("app.qat", json!({"add": "insert.table", "label": "Home"})).unwrap();
    let saved: UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
    let find = |id: &str| saved.qat.iter().find(|q| q.id == id).unwrap().clone();
    let (home, table) = (find("app.home"), find("insert.table"));
    set_current(de);
    // The toolbar button's label and tooltip both come from `shown_label` (`qat::bar` hands it to `BarItems`).
    let (home_shown, table_shown) = (home.shown_label(), table.shown_label());
    set_current(Lang::EN);
    assert_eq!(home_shown, "Start", "a built-in label translates");
    assert_eq!(table_shown, "Home", "a caller's label stays literal");
}

/// A toolbar saved before `literal` existed has no record of where a label came from. The built-in
/// item still translates. A custom caption stays as saved, even when its command and label
/// match a built-in item but its icon or parameters differ.
#[test]
fn a_toolbar_saved_before_labels_recorded_their_origin_keeps_custom_labels() {
    let de = fixture_lang("de", DE);
    let old: UiState = serde_json::from_value(json!({"qat": [
        {"id": "app.home", "label": "Home", "icon": "home"},
        {"id": "app.home", "label": "Home", "icon": "table"},
        {"id": "app.home", "label": "Home", "icon": "home", "params": {"context": "custom"}},
        {"id": "insert.table", "label": "Home", "icon": "table"},
        {"id": "insert.table", "params": {"rows": 2}, "label": "New Slide", "icon": "table"},
    ]}))
    .unwrap();
    let new = crate::qat::QatItem::new("app.home", "Home", crate::icons::Icon::Home);
    set_current(de);
    let shown: Vec<String> = old.qat.iter().chain([&new]).map(|q| q.shown_label()).collect();
    set_current(Lang::EN);
    assert_eq!(shown, ["Start", "Home", "Home", "Home", "New Slide", "Start"]);
}

#[test]
fn app_language_reports_and_changes_the_setting() {
    use_fixture("de", DE);
    let mut h = harness(Session::with_new(), Services::default());
    let app = h.state_mut();
    let v = app.run("app.language", json!({})).unwrap();
    assert_eq!((v["language"].as_str(), v["current"].as_str()), (Some(AUTO), Some("en")));
    let codes: Vec<&str> = v["available"].as_array().unwrap().iter().filter_map(|l| l["code"].as_str()).collect();
    // French, Spanish and Traditional Chinese are offered when their catalogs are embedded (a build with `CRAFT_I18N_DIR`).
    let mut expected = vec!["en", "de"];
    for code in ["fr", "es", "zh-hant"] {
        if CRAFT_I18N.iter().any(|(embedded, ..)| *embedded == code) {
            expected.push(code);
        }
    }
    assert_eq!(codes, expected);
    let v = app.run("app.language", json!({"language": "DE"})).unwrap();
    assert_eq!((v["language"].as_str(), v["current"].as_str()), (Some("de"), Some("de")));
    assert_eq!(app.ui.language, "de");
    for bad in [json!({"language": "xx"}), json!({"language": 7}), json!({"language": null})] {
        assert!(app.run("app.language", bad.clone()).is_err(), "{bad}");
        assert_eq!(app.ui.language, "de", "a refused value keeps the setting");
    }
    app.run("app.language", json!({"language": "auto"})).unwrap();
    assert_eq!(app.ui.language, AUTO);
}

/// Switching the language redraws the ribbon and accessible names in German, while the tab ids the
/// control channel and `view.tab` use stay English. The status bar (slide counter, Notes) draws
/// craft-ui `words!` in the host's language, which a fixture language leaves English
/// (`host_lang`), so it is checked here only in English.
#[test]
fn switching_to_german_translates_the_interface_and_back() {
    use_fixture("de", DE_RIBBON);
    let mut h = harness(Session::with_new(), Services::default());
    h.run_steps(3);
    h.get_by_role_and_label(Role::Tab, "Insert");
    h.get_by_value("Slide 1 of 1");

    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::Tab, "Insert").is_none(), "the English tab name is gone");
    h.get_by_role_and_label(Role::Tab, "Einfügen").click();
    h.run_steps(3);
    assert_eq!(h.state().ui.tab, "Insert", "the tab id stays English");
    // Insert › New Slide names its arrow part through the catalog's `{name} options`.
    h.get_by_role_and_label(Role::Button, "Optionen für Neue Folie");
    h.state_mut().run("view.tab", json!({"tab": "Home"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Neue Folie");
    h.get_by_role_and_label(Role::Tab, "Datei");
    // A string the catalog lacks shows in English.
    h.get_by_role_and_label(Role::Tab, "Design");

    h.state_mut().run("app.language", json!({"language": "en"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Tab, "Insert");
    h.get_by_value("Slide 1 of 1");
}

/// Cancel in Preferences puts the language back, like the other settings there.
#[test]
fn preferences_cancel_restores_the_language() {
    use_fixture("de", DE);
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().run("app.preferences", json!({})).unwrap();
    h.run_steps(3);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty(), "Cancel closes Preferences");
    assert_eq!(h.state().ui.language, AUTO);
}

/// The catalogs `build.rs` embedded parse without a problem. `build.rs` embeds every locale
/// craft-i18n has a DeckCraft catalog for; one [`LANGUAGES`] doesn't list (yet) is embedded but
/// not offered, so a new catalog there never fails a pin bump here.
/// Skipped in a build without craft-i18n (`CRAFT_I18N_DIR`), which is English only.
#[test]
fn embedded_catalogs_parse_cleanly() {
    if CRAFT_I18N.is_empty() {
        eprintln!("skipped: built without craft-i18n (CRAFT_I18N_DIR); the interface is English only");
        return;
    }
    // Only the offered languages' catalogs are checked: a row in one DeckCraft doesn't offer yet is
    // craft-i18n's to fix and must not fail a `craft-i18n.rev` bump here.
    let offered: Vec<_> = CRAFT_I18N.iter().filter(|(code, ..)| LANGUAGES.contains(code)).copied().collect();
    let offered: &'static craft_i18n::Embedded = Box::leak(offered.into_boxed_slice());
    let (i18n, problems) = I18n::new(offered, &LANGUAGES);
    assert!(problems.is_empty(), "{problems:?}");
    let rows = i18n.check_all();
    assert!(rows.is_empty(), "{rows:#?}");
    for (code, ..) in CRAFT_I18N {
        if !LANGUAGES.contains(code) {
            assert!(Lang::from_code(code).is_none(), "{code} is embedded but not offered");
            assert!(Lang::all().all(|l| l.code() != *code), "{code} is not in the language list");
        }
    }
}

/// The status bar looks its message up as it draws it (#2110): the UI's own messages, a plain or
/// an `@msg` row, and a language switch applies to a message already showing.
#[test]
fn status_messages_follow_the_interface_language() {
    use_fixture(
        "de",
        "@id\tlanguage.name\tDeutsch\n\tCopied the path\tPfad kopiert\n@msg\tSaved\tGespeichert\n@plural\tInserted {n} slide|Inserted {n} slides\t{n} Folie eingefügt|{n} Folien eingefügt\n",
    );
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().set_status("Copied the path");
    h.run_steps(2);
    h.get_by_value("Copied the path");
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(2);
    h.get_by_value("Pfad kopiert");
    h.state_mut().set_status("Saved");
    h.run_steps(2);
    h.get_by_value("Gespeichert");
    assert_eq!(tn(3, "Inserted {n} slide", "Inserted {n} slides"), "3 Folien eingefügt");
    // A message without a row shows as the engine or the UI wrote it.
    h.state_mut().set_status("Nothing to undo");
    h.run_steps(2);
    h.get_by_value("Nothing to undo");
    set_current(Lang::EN);
}

/// A status message built from a template keeps its English text for the control channel and
/// scripts, and the status bar fills the template in the interface language as it draws it, also
/// after a language switch (#2110 review).
#[test]
fn template_status_messages_stay_english_for_scripts() {
    use_fixture(
        "de",
        "@id\tlanguage.name\tDeutsch\n\tSaved {name}\t{name} gespeichert\n@plural\tInserted {n} slide|Inserted {n} slides\t{n} Folie eingefügt|{n} Folien eingefügt\n",
    );
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().set_status_message(Message::Fmt("Saved {name}", vec![("name", "talk.pptx".into())]));
    h.run_steps(2);
    h.get_by_value("talk.pptx gespeichert");
    let ctx = h.ctx.clone();
    assert_eq!(crate::control::inspect(h.state(), &ctx)["status"], json!("Saved talk.pptx"), "scripts read English");
    h.state_mut().run("app.language", json!({"language": "en"})).unwrap();
    h.run_steps(2);
    h.get_by_value("Saved talk.pptx");
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().set_status_message(Message::Count(3, "Inserted {n} slide", "Inserted {n} slides"));
    h.run_steps(2);
    h.get_by_value("3 Folien eingefügt");
    assert_eq!(crate::control::inspect(h.state(), &ctx)["status"], json!("Inserted 3 slides"));
    set_current(Lang::EN);
}

/// A French catalog for the tests, in craft-i18n's format. Exact wording and plural forms are
/// checked here, so a wording change in craft-i18n never fails a pin bump.
const FR: &str = "@id\tlanguage.name\tFrançais
\tInsert\tInsérer
\tCancel\tAnnuler
\tNew\\nSlide\tNouvelle\\ndiapositive
\tSlide {n} of {total}\tDiapositive {n} sur {total}
@plural\t{n} item|{n} items\t{n} élément|{n} éléments
";

/// A build that embeds craft-i18n (`CRAFT_I18N_DIR`, always so in CI and releases) must embed the
/// French DeckCraft catalog and offer it: a checkout without `fr/deckcraft.tsv` fails here instead
/// of silently dropping French. Without craft-i18n the interface is English only, which stays valid.
/// The rows are checked for being used, not for their wording (see [`FR`] for that).
#[test]
fn an_embedded_french_catalog_is_offered_and_used() {
    if CRAFT_I18N.is_empty() {
        eprintln!("skipped: built without craft-i18n (CRAFT_I18N_DIR); the interface is English only");
        return;
    }
    assert!(CRAFT_I18N.iter().any(|(code, ..)| *code == "fr"), "craft-i18n has no fr/deckcraft.tsv: French would be dropped");
    let french = Lang::from_code("fr").expect("fr is embedded, so it is offered");
    for key in ["Insert", "Cancel", "New\nSlide"] {
        assert!(has(french, key), "the French catalog has no row for {key:?}");
        assert_ne!(tr(french, key), key, "{key:?} is not translated");
    }
    assert_ne!(tr(french, "Slide {n} of {total}"), "Slide {n} of {total}");
    for tag in ["fr-FR", "fr-CA", "fr_BE.UTF-8"] {
        assert_eq!(lang_from_tag(tag), Some(french), "{tag}");
    }
}

/// French wording, a two-line ribbon label, a placeholder line and the plural rule that puts 0 in
/// the singular, from a fixture.
#[test]
fn french_catalog_lookups_and_plurals() {
    let french = fixture_lang("fr", FR);
    assert_eq!(french.name(), "Français");
    assert_eq!(tr(french, "Insert"), "Insérer");
    assert_eq!(tr(french, "New\nSlide"), "Nouvelle\ndiapositive");
    assert_eq!(fmt(tr(french, "Slide {n} of {total}"), &[("n", "1"), ("total", "8")]), "Diapositive 1 sur 8");
    let count = |n| french.i18n().trn(french.lang, n, "{n} item", "{n} items");
    assert_eq!(count(0), "0 élément");
    assert_eq!(count(1), "1 élément");
    assert_eq!(count(2), "2 éléments");
}

/// A Spanish catalog for the tests, in craft-i18n's format; exact wording and plurals are checked
/// against it, not against the real catalog.
const ES: &str = "@id\tlanguage.name\tEspañol
\tInsert\tInsertar
\tCancel\tCancelar
\tNew\\nSlide\tNueva\\ndiapositiva
\tSlide {n} of {total}\tDiapositiva {n} de {total}
@plural\t{n} item|{n} items\t{n} elemento|{n} elementos
";

/// A catalog-backed build must embed and offer Spanish, and use its rows (not their wording).
/// Skipped without `CRAFT_I18N_DIR`, which is English only.
#[test]
fn an_embedded_spanish_catalog_is_offered_and_used() {
    if CRAFT_I18N.is_empty() {
        eprintln!("skipped: built without craft-i18n (CRAFT_I18N_DIR); the interface is English only");
        return;
    }
    assert!(CRAFT_I18N.iter().any(|(code, ..)| *code == "es"), "craft-i18n has no es/deckcraft.tsv: Spanish would be dropped");
    let spanish = Lang::from_code("es").expect("es is embedded, so it is offered");
    for key in ["Insert", "Cancel", "New\nSlide"] {
        assert!(has(spanish, key), "the Spanish catalog has no row for {key:?}");
        assert_ne!(tr(spanish, key), key, "{key:?} is not translated");
    }
    for tag in ["es-ES", "es-MX", "es-419", "es_AR.UTF-8"] {
        assert_eq!(lang_from_tag(tag), Some(spanish), "{tag}");
    }
}

/// Spanish wording, a two-line ribbon label, a placeholder line and the plural rule that, like
/// English and unlike French, puts 0 in the plural, from a fixture.
#[test]
fn spanish_catalog_lookups_and_plurals() {
    let spanish = fixture_lang("es", ES);
    assert_eq!(spanish.name(), "Español");
    assert_eq!(tr(spanish, "Insert"), "Insertar");
    assert_eq!(tr(spanish, "New\nSlide"), "Nueva\ndiapositiva");
    assert_eq!(fmt(tr(spanish, "Slide {n} of {total}"), &[("n", "1"), ("total", "8")]), "Diapositiva 1 de 8");
    let count = |n| spanish.i18n().trn(spanish.lang, n, "{n} item", "{n} items");
    assert_eq!(count(0), "0 elementos");
    assert_eq!(count(1), "1 elemento");
    assert_eq!(count(2), "2 elementos");
}

/// A Traditional Chinese catalog for the tests, in craft-i18n's format; exact wording and the
/// single plural form are checked against it, not against the real catalog.
const ZH_HANT: &str = "@id\tlanguage.name\t繁體中文
\tInsert\t插入
\tCancel\t取消
\tNew\\nSlide\t新增\\n投影片
\tSlide {n} of {total}\t投影片 {n} / {total}
@plural\t{n} item|{n} items\t{n} 個項目
";

/// Once a catalog-backed build embeds Traditional Chinese (after the `craft-i18n.rev` bump that
/// activates it), it must offer and use it, name it `繁體中文`, resolve `zh-TW`/`zh-HK`/`zh-MO`
/// to it and not match `zh-CN`. Until that bump the pinned craft-i18n has no
/// `zh-hant/deckcraft.tsv`, so the catalog is not embedded and there is nothing to guard yet;
/// skipped then, and without `CRAFT_I18N_DIR`, which is English only.
#[test]
fn an_embedded_traditional_chinese_catalog_is_offered_and_used() {
    if CRAFT_I18N.is_empty() {
        eprintln!("skipped: built without craft-i18n (CRAFT_I18N_DIR); the interface is English only");
        return;
    }
    if !CRAFT_I18N.iter().any(|(code, ..)| *code == "zh-hant") {
        eprintln!("skipped: zh-hant/deckcraft.tsv is not embedded yet (craft-i18n.rev has not activated it)");
        return;
    }
    let chinese = Lang::from_code("zh-hant").expect("zh-hant is embedded, so it is offered");
    assert_eq!(chinese.name(), "繁體中文");
    for key in ["Insert", "Cancel", "New\nSlide"] {
        assert!(has(chinese, key), "the Traditional Chinese catalog has no row for {key:?}");
        assert_ne!(tr(chinese, key), key, "{key:?} is not translated");
    }
    assert_ne!(tr(chinese, "Slide {n} of {total}"), "Slide {n} of {total}");
    for tag in ["zh-TW", "zh-HK", "zh-MO"] {
        assert_eq!(lang_from_tag(tag), Some(chinese), "{tag}");
    }
    assert_ne!(lang_from_tag("zh-CN"), Some(chinese), "zh-CN must not resolve to zh-hant");
}

/// Traditional Chinese wording, a two-line ribbon label, a placeholder line and the single
/// plural form Chinese uses for every count, from a fixture.
#[test]
fn traditional_chinese_catalog_lookups_and_plurals() {
    let chinese = fixture_lang("zh-hant", ZH_HANT);
    assert_eq!(chinese.name(), "繁體中文");
    assert_eq!(tr(chinese, "Insert"), "插入");
    assert_eq!(tr(chinese, "New\nSlide"), "新增\n投影片");
    assert_eq!(fmt(tr(chinese, "Slide {n} of {total}"), &[("n", "1"), ("total", "8")]), "投影片 1 / 8");
    let count = |n| chinese.i18n().trn(chinese.lang, n, "{n} item", "{n} items");
    assert_eq!(count(0), "0 個項目");
    assert_eq!(count(1), "1 個項目");
    assert_eq!(count(2), "2 個項目");
}

/// The renderer draws the placeholder prompts below the UI (#2107): the editor hands it the
/// interface language's lookup, and a language switch re-renders the canvas.
#[test]
fn placeholder_prompts_follow_the_interface_language() {
    let de = fixture_lang("de", "@id\tlanguage.name\tDeutsch\n\tClick to add title\tTitel durch Klicken hinzufügen\n");
    set_current(de);
    let prompts = prompts();
    set_current(Lang::EN);
    assert_eq!(prompts("Click to add title"), "Titel durch Klicken hinzufügen", "the language when the render started");
    assert_eq!(prompts("Click to add text"), "Click to add text", "a prompt without a row stays English");

    use_fixture("de", DE);
    let mut h = harness(Session::with_new(), Services::default());
    h.run_steps(4);
    let before = h.state().picture.canvas_renders;
    h.run_steps(3);
    assert_eq!(h.state().picture.canvas_renders, before, "an unchanged canvas isn't drawn again");
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.state().picture.canvas_renders > before, "switching the language redraws the prompts");
}

/// Buttons that set their own accessible name (Insert › Date & Time, Design › Colors) keep the
/// translated one, so a screen reader hears the interface language (#2142).
#[test]
fn ribbon_buttons_that_name_themselves_are_translated() {
    use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tDate &\\nTime\tDatum und\\nUhrzeit\n\tColors\tFarben\n");
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().run("view.tab", json!({"tab": "Insert"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::Button, "Date & Time").is_none());
    h.get_by_role_and_label(Role::Button, "Datum und Uhrzeit");
    h.state_mut().run("view.tab", json!({"tab": "Design"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::Button, "Colors").is_none());
    h.get_by_role_and_label(Role::Button, "Farben");
}

/// A dialog field's label grows past its 120-point column for a longer translation, or wraps,
/// instead of being cut off, and the field keeps its width (#2142).
#[test]
fn a_long_field_label_is_not_clipped() {
    use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tNew show name:\tName der neuen benutzerdefinierten Präsentation:\n");
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().open_dialog("customShow", json!({}));
    h.run_steps(4);
    let text = "Name der neuen benutzerdefinierten Präsentation:";
    let label = h.get_by_role_and_label(Role::Label, text).rect();
    assert!(label.width() > 125.0 || label.height() > 25.0, "the label shows its whole text, wider or on two lines: {label:?}");
    let field = h.get_by_role_and_label(Role::TextInput, text).rect();
    assert!(field.width() > 150.0, "the field keeps its width: {field:?}");
}
