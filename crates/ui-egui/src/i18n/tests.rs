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
    // A code this build doesn't offer (saved by a newer version) is kept, and the interface
    // follows the system meanwhile.
    for kept in ["ko", "nl-BE", "zh_Hant"] {
        let ui = UiState { language: kept.into(), ..Default::default() }.sanitized();
        assert_eq!(ui.language, kept.to_ascii_lowercase());
        assert_eq!(Lang::from_pref(&ui.language), Lang::EN);
    }
    assert_eq!(UiState { language: "PT-br".into(), ..Default::default() }.sanitized().language, "pt-br");
    assert_eq!(UiState { language: "zh-CN".into(), ..Default::default() }.sanitized().language, "zh-cn");
    assert_eq!(UiState { language: "zh-Hans-CN".into(), ..Default::default() }.sanitized().language, "zh-cn");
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
    assert_eq!(codes, LANGUAGES);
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

/// Cancel in Options puts the language back, like the other settings there.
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
    assert!(!h.state().backstage_open(), "Cancel closes Options");
    assert_eq!(h.state().ui.language, AUTO);
}

/// All built-in catalogs parse cleanly, offer all 9 languages, and detect Arabic as RTL;
/// external `CRAFT_I18N` catalogs (when provided via `CRAFT_I18N_DIR`) are validated separately.
#[test]
fn embedded_catalogs_parse_cleanly() {
    let (builtin, problems) = I18n::new(BUILTIN_LOCALES, &LANGUAGES);
    assert!(problems.is_empty(), "{problems:?}");
    let rows = builtin.check_all();
    assert!(rows.is_empty(), "{rows:#?}");
    for code in LANGUAGES {
        assert!(builtin.from_code(code).is_some(), "built-in catalog missing offered language {code}");
    }
    let ar = builtin.from_code("ar").unwrap();
    let es = builtin.from_code("es").unwrap();
    let pt_br = builtin.from_code("pt-br").unwrap();
    assert!(builtin.rtl(ar), "Arabic is RTL");
    assert!(!builtin.rtl(craft_i18n::Lang::EN), "English is LTR");
    assert!(!builtin.rtl(es), "Spanish is LTR");
    assert!(!builtin.rtl(pt_br), "Portuguese (Brazil) is LTR");

    if !CRAFT_I18N.is_empty() {
        let (merged, merged_problems) = I18n::from_owned(merged_embedded_locales(CRAFT_I18N, BUILTIN_LOCALES), &LANGUAGES);
        assert!(merged_problems.is_empty(), "{merged_problems:?}");
        let merged_rows = merged.check_all();
        assert!(merged_rows.is_empty(), "{merged_rows:#?}");
        for code in LANGUAGES {
            assert!(merged.from_code(code).is_some(), "merged catalog missing offered language {code}");
        }
        for (code, ..) in CRAFT_I18N {
            if !LANGUAGES.iter().any(|l| l.eq_ignore_ascii_case(code)) {
                assert!(Lang::from_code(code).is_none(), "{code} is embedded but not offered");
                assert!(Lang::all().all(|l| !l.code().eq_ignore_ascii_case(code)), "{code} is not in the language list");
            }
        }
    }
}

/// Merging external `CRAFT_I18N` catalogs with `BUILTIN_LOCALES` keeps all 9 offered languages,
/// preserves external shared/app translations, adds missing built-in rows, and produces zero
/// duplicate locale or `(context, source)` errors in `check_all()`.
#[test]
fn merging_external_and_builtin_catalogs_keeps_all_languages_without_duplicates() {
    let (builtin_only, problems) = I18n::from_owned(merged_embedded_locales(&[], BUILTIN_LOCALES), &LANGUAGES);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(builtin_only.check_all().is_empty());
    for code in LANGUAGES {
        assert!(builtin_only.from_code(code).is_some(), "missing {code}");
    }

    let external: &craft_i18n::Embedded = &[("de", "@id\tlanguage.name\tDeutsch\n\tCancel\tExternes Abbrechen\n", "\tHome\tExterner Start\n")];
    let (merged, problems) = I18n::from_owned(merged_embedded_locales(external, BUILTIN_LOCALES), &LANGUAGES);
    assert!(problems.is_empty(), "{problems:?}");
    let rows = merged.check_all();
    assert!(rows.is_empty(), "{rows:#?}");
    for code in LANGUAGES {
        assert!(merged.from_code(code).is_some(), "merged catalog lost offered language {code}");
    }
    let de = merged.from_code("de").unwrap();
    assert_eq!(merged.t(de, "Cancel"), "Externes Abbrechen", "external shared translation is preserved");
    assert_eq!(merged.t(de, "Home"), "Externer Start", "external app translation is preserved");
    assert_eq!(merged.t(de, "Reset to defaults"), "Auf Standardwerte zurücksetzen", "missing built-in row is added");
}

/// Simplified Chinese system and preference tags resolve to `zh-cn`, while Traditional Chinese tags
/// do not falsely map to Simplified Chinese.
#[test]
fn simplified_chinese_tags_resolve_to_zh_cn_without_matching_traditional() {
    let zh_cn = Lang::from_code("zh-cn").expect("zh-cn is offered");
    for tag in ["zh-Hans-CN", "zh-Hans", "zh-Hans-SG", "zh_Hans_CN.UTF-8", "zh-SG", "zh-CN", "zh_CN.UTF-8"] {
        assert_eq!(lang_from_tag(tag), Some(zh_cn), "expected {tag:?} to resolve to zh-cn");
    }
    for pref in ["zh-Hans-CN", "zh-Hans", "zh-Hans-SG", "zh-SG", "zh-CN"] {
        assert_eq!(normalize_pref(pref), Some("zh-cn"), "expected pref {pref:?} to normalize to zh-cn");
        assert_eq!(Lang::from_pref(pref), zh_cn, "expected from_pref({pref:?}) to resolve to zh-cn");
    }
    for trad in ["zh-Hant-TW", "zh-Hant", "zh-TW", "zh-HK", "zh-MO"] {
        assert_eq!(lang_from_tag(trad), None, "{trad:?} must not map to zh-cn");
        assert_eq!(normalize_pref(trad), None, "{trad:?} must not normalize to zh-cn");
    }
    assert_eq!(first_supported(["zh-Hant-TW", "zh-Hans-SG"]), Some(zh_cn));
    assert_eq!(first_supported(["zh-Hant-TW", "fr-FR"]), Lang::from_code("fr"));
}
