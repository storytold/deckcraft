use serde_json::{Value, json};

use super::*;

/// A translation file with these (context, English, translation) rows, for language `code`.
fn file(code: &str, name: &str, rows: &[(&str, &str, &str)]) -> Vec<u8> {
    let strings: Vec<Value> = rows
        .iter()
        .map(|(context, source, translation)| {
            json!({
                "id": id_of(context, source),
                "context": context,
                "source": source,
                "translation": translation,
            })
        })
        .collect();
    let doc = json!({ "format": FORMAT, "version": VERSION, "target": { "code": code, "name": name }, "strings": strings });
    doc.to_string().into_bytes()
}

fn errors(result: Result<Imported, Vec<Message>>) -> Vec<String> {
    result.err().unwrap_or_default().iter().map(Message::english).collect()
}

fn mentions(problems: &[String], needle: &str) -> bool {
    problems.iter().any(|p| p.contains(needle))
}

#[test]
fn a_valid_file_installs_a_language_that_looks_up_and_falls_back() {
    let bytes = file("xt-ok", "Testo", &[("", "Save", "Salva"), ("", "Open {name}…", "Apri {name}…"), ("", "Close", "")]);
    let done = import(&bytes).expect("a valid file installs");
    assert_eq!((done.code.as_str(), done.name.as_str(), done.translated, done.total), ("xt-ok", "Testo", 2, 3));
    assert!(!done.replaced);

    let lang = Lang::from_code("XT-OK").expect("the language is installed");
    assert_eq!(lang.code(), "xt-ok");
    assert_eq!(lang.name(), "Testo");
    assert_eq!(super::super::tr(lang, "Save"), "Salva");
    assert_eq!(super::super::tr(lang, "Open {name}…"), "Apri {name}…");
    // Left empty, or never listed: English.
    assert_eq!(super::super::tr(lang, "Close"), "Close");
    assert_eq!(super::super::tr(lang, "Never listed"), "Never listed");
    assert!(Lang::all().any(|l| l.code() == "xt-ok"));
    assert!(done.warnings.iter().any(|w| w.english().contains("no translation yet")));
    assert!(remove("xt-ok"));
    assert!(Lang::from_code("xt-ok").is_none());
}

#[test]
fn unicode_and_escapes_survive() {
    let bytes = file("xt-uni", "日本語 · عربى", &[("", "Line one\nLine two", "一行目\n二行目 — «ok» 🎉"), ("", "Tab\there", "Tab\tqui")]);
    import(&bytes).expect("installs");
    let lang = Lang::from_code("xt-uni").expect("installed");
    assert_eq!(super::super::tr(lang, "Line one\nLine two"), "一行目\n二行目 — «ok» 🎉");
    assert_eq!(super::super::tr(lang, "Tab\there"), "Tab\tqui");
    assert_eq!(lang.name(), "日本語 · عربى");
    remove("xt-uni");
}

#[test]
fn plural_rows_follow_the_languages_rules() {
    // Italian has two forms (one, other).
    let bytes = file("it-xx", "Testo", &[("@plural", "{n} page|{n} pages", "{n} pagina|{n} pagine")]);
    import(&bytes).expect("installs");
    let lang = Lang::from_code("it-xx").expect("installed");
    super::super::set_current(lang);
    assert_eq!(super::super::tn(1, "{n} page", "{n} pages"), "1 pagina");
    assert_eq!(super::super::tn(3, "{n} page", "{n} pages"), "3 pagine");
    super::super::set_current(Lang::EN);
    remove("it-xx");
}

#[test]
fn a_plural_row_needs_the_right_number_of_forms() {
    // Polish has four plural forms, so two is wrong.
    let bytes = file("pl-test", "Polski", &[("@plural", "{n} page|{n} pages", "{n} strona|{n} strony")]);
    let problems = errors(import(&bytes));
    assert!(mentions(&problems, "plural forms"), "{problems:?}");
    assert!(Lang::from_code("pl-test").is_none(), "a refused file installs nothing");
}

#[test]
fn an_altered_placeholder_is_refused_and_named() {
    let bytes = file("xt-ph", "Testo", &[("", "Save", "Salva"), ("", "Open {name}", "Apri {nome}")]);
    let problems = errors(import(&bytes));
    assert!(mentions(&problems, "Open {name}") && mentions(&problems, "placeholders"), "{problems:?}");
    assert!(Lang::from_code("xt-ph").is_none());
}

#[test]
fn a_missing_or_added_ellipsis_is_refused() {
    let bytes = file("xt-el", "Testo", &[("", "Open…", "Apri")]);
    assert!(mentions(&errors(import(&bytes)), "…"));
}

#[test]
fn an_edited_id_context_or_source_is_refused() {
    let mut doc: Value = serde_json::from_slice(&file("xt-id", "Testo", &[("", "Save", "Salva")])).expect("json");
    doc["strings"][0]["source"] = json!("Save as");
    let problems = errors(import(doc.to_string().as_bytes()));
    assert!(mentions(&problems, "id does not match"), "{problems:?}");

    let mut doc: Value = serde_json::from_slice(&file("xt-id", "Testo", &[("", "Save", "Salva")])).expect("json");
    doc["strings"][0]["id"] = json!("0000000000000000");
    assert!(mentions(&errors(import(doc.to_string().as_bytes())), "id does not match"));
}

#[test]
fn a_string_listed_twice_is_refused() {
    let bytes = file("xt-dup", "Testo", &[("", "Save", "Salva"), ("", "Save", "Salva ancora")]);
    assert!(mentions(&errors(import(&bytes)), "listed twice"));
}

#[test]
fn a_file_with_nothing_translated_is_refused() {
    let bytes = file("xt-none", "Testo", &[("", "Save", ""), ("", "Open", "  ")]);
    assert!(mentions(&errors(import(&bytes)), "No string has a translation"));
}

#[test]
fn bad_files_are_refused_with_readable_errors() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (b"not json at all".to_vec(), "not valid JSON"),
        (b"[1, 2]".to_vec(), "top level must be an object"),
        (vec![0xff, 0xfe, 0x00], "not UTF-8"),
        (json!({ "format": "other", "version": 1 }).to_string().into_bytes(), "not a DeckCraft translation"),
        (json!({ "format": FORMAT, "version": 99 }).to_string().into_bytes(), "newer version"),
        (json!({ "format": FORMAT, "version": 0 }).to_string().into_bytes(), "\"version\" must be"),
        (json!({ "format": FORMAT, "version": 1, "target": { "code": "xt", "name": "T" } }).to_string().into_bytes(), "no \"strings\""),
        (file("", "Testo", &[("", "Save", "Salva")]), "target.code is empty"),
        (file("xt-n", "", &[("", "Save", "Salva")]), "target.name is empty"),
        (file("not a code!", "Testo", &[("", "Save", "Salva")]), "is not a language code"),
        (file("en", "English", &[("", "Save", "Save")]), "already built into"),
        (file("de", "Deutsch", &[("", "Save", "Speichern")]), "already built into"),
        (file("de", "Deutsch", &[("", "Save", "Speichern")]), "already built into"),
        (file("xt-ctl", "Testo", &[("", "Save", "Sal\u{0007}va")]), "invisible character"),
        (file("xt-ctx", "Testo", &[("@id", "file.save", "Salva")]), "not translatable"),
    ];
    for (bytes, needle) in cases {
        let problems = errors(import(&bytes));
        assert!(mentions(&problems, needle), "expected {needle:?} in {problems:?}");
    }
}

#[test]
fn an_entry_that_is_not_an_object_or_lacks_text_is_refused() {
    let doc = json!({ "format": FORMAT, "version": 1, "target": { "code": "xt-bad", "name": "T" },
        "strings": [1, { "id": "x", "source": "Save" }, { "id": "x", "source": "", "translation": "x" }] });
    let problems = errors(import(doc.to_string().as_bytes()));
    assert!(mentions(&problems, "String 1: must be an object"), "{problems:?}");
    assert!(mentions(&problems, "String 2"), "{problems:?}");
    assert_eq!(problems.len(), 3, "{problems:?}");
}

#[test]
fn limits_hold() {
    // Too large.
    let big = vec![b' '; MAX_BYTES + 1];
    assert!(mentions(&errors(import(&big)), "too large"));
    // Too many strings.
    let strings: Vec<Value> = (0..MAX_STRINGS + 1).map(|i| json!({ "id": "x", "source": format!("s{i}"), "translation": "t" })).collect();
    let doc = json!({ "format": FORMAT, "version": 1, "target": { "code": "xt-many", "name": "T" }, "strings": strings });
    assert!(mentions(&errors(import(doc.to_string().as_bytes())), "limit is"));
    // A long text.
    let long = "x".repeat(MAX_TEXT + 1);
    assert!(mentions(&errors(import(&file("xt-long", "T", &[("", "Save", &long)]))), "too long"));
}

#[test]
fn problems_are_capped_with_a_count_of_the_rest() {
    let rows: Vec<(String, String)> = (0..40).map(|i| (format!("Item {i} {{a}}"), format!("Voce {i} {{b}}"))).collect();
    let rows: Vec<(&str, &str, &str)> = rows.iter().map(|(s, t)| ("", s.as_str(), t.as_str())).collect();
    let problems = errors(import(&file("xt-cap", "T", &rows)));
    assert_eq!(problems.len(), MAX_PROBLEMS + 1, "{problems:?}");
    assert!(problems.last().is_some_and(|p| p.contains("15 more problems")), "{problems:?}");
}

#[test]
fn a_file_cannot_run_anything_or_reach_the_system() {
    // Text that looks like code, a path or markup is only ever text.
    let hostile = "${HOME} $(rm -rf /) <script>alert(1)</script> ../../etc/passwd {{x}}";
    let bytes = file("xt-bad2", "Testo", &[("", "Save", hostile)]);
    // `{{x}}` has a placeholder `{x` … `}` the source lacks, so it is refused, not run.
    assert!(import(&bytes).is_err());
    let text = "$HOME %PATH% $(rm -rf /) <script>alert(1)</script> ../../etc/passwd";
    let bytes = file("xt-txt", "Testo", &[("", "Save", text)]);
    import(&bytes).expect("plain text installs");
    let lang = Lang::from_code("xt-txt").expect("installed");
    assert_eq!(super::super::tr(lang, "Save"), text);
    remove("xt-txt");
}

#[test]
fn replacing_a_language_and_the_install_cap() {
    import(&file("xt-rep", "Uno", &[("", "Save", "Uno")])).expect("first");
    let again = import(&file("xt-rep", "Due", &[("", "Save", "Due")])).expect("second");
    assert!(again.replaced);
    let lang = Lang::from_code("xt-rep").expect("installed");
    assert_eq!((lang.name(), super::super::tr(lang, "Save")), ("Due", "Due"));
    assert_eq!(all().iter().filter(|l| l.code() == "xt-rep").count(), 1);
    assert!(remove("xt-rep") && !remove("xt-rep"));
}

#[test]
fn a_built_in_language_cannot_be_removed() {
    assert!(!remove("en"));
    assert!(!remove("de"));
}

#[test]
fn what_is_kept_installs_again_and_a_damaged_copy_is_skipped() {
    let done = import(&file("xt-keep", "Testo", &[("", "Save", "Salva")])).expect("installs");
    assert_eq!(catalog_of("xt-keep"), Some(done.catalog.as_str()));
    remove("xt-keep");
    assert!(Lang::from_code("xt-keep").is_none());

    assert!(install_saved("xt-keep", &done.catalog));
    assert_eq!(super::super::tr(Lang::from_code("xt-keep").expect("back"), "Save"), "Salva");
    remove("xt-keep");

    // Damaged on disk: a broken placeholder, no name, a built-in code, nonsense.
    assert!(!install_saved("xt-dmg", "@id\tlanguage.name\tT\n\tOpen {a}\tApri {b}\n"));
    assert!(!install_saved("xt-dmg", "\tSave\tSalva\n"));
    assert!(!install_saved("de", "@id\tlanguage.name\tT\n\tSave\tSalva\n"));
    assert!(!install_saved("not a code", "@id\tlanguage.name\tT\n\tSave\tSalva\n"));
    assert!(Lang::from_code("xt-dmg").is_none());
}

#[test]
fn installed_languages_match_system_locale_tags() {
    import(&file("xt-sys", "Testo", &[("", "Save", "Salva")])).expect("installs");
    assert_eq!(match_tag("xt_SY.UTF-8").map(Lang::code), None);
    assert_eq!(match_tag("xt-sys").map(Lang::code), Some("xt-sys"));
    assert_eq!(match_tag("C").map(Lang::code), None, "C is English, which is built in");
    remove("xt-sys");
}

#[test]
fn an_exact_locale_wins_over_a_parent_whatever_the_install_order() {
    import(&file("xt-aa", "Parent", &[("", "Save", "Salva")])).expect("installs");
    import(&file("xt-aa-bb", "Exact", &[("", "Save", "Salve")])).expect("installs");
    assert_eq!(match_tag("xt_AA_BB.UTF-8").map(Lang::code), Some("xt-aa-bb"));
    assert_eq!(match_tag("xt-aa").map(Lang::code), Some("xt-aa"));
    remove("xt-aa");
    remove("xt-aa-bb");
}

#[test]
fn listing_installed_languages_works_while_others_are_installed() {
    import(&file("xt-l1", "Uno", &[("", "Save", "Salva")])).expect("installs");
    import(&file("xt-l2", "Due", &[("", "Save", "Salva")])).expect("installs");
    let codes: Vec<&str> = all().into_iter().map(Lang::code).collect();
    assert!(codes.contains(&"xt-l1") && codes.contains(&"xt-l2"));
    remove("xt-l1");
    remove("xt-l2");
}

#[test]
fn the_documented_example_id_is_the_real_one() {
    assert_eq!(id_of("", "Open {name}…"), "102cecce87b6fe34");
}

#[test]
fn ids_are_stable_and_tell_contexts_apart() {
    assert_eq!(id_of("", "Save"), id_of("", "Save"));
    assert_ne!(id_of("", "Save"), id_of("menu", "Save"));
    assert_ne!(id_of("", "Save"), id_of("", "Save "));
    assert_eq!(id_of("", "Save").len(), 16);
    // Pinned: a change here would orphan every translation file already written.
    assert_eq!(id_of("", ""), "af63bd4c8601b7df");
}

#[test]
fn the_template_lists_every_known_string_and_round_trips() {
    let Ok(text) = template() else { return }; // a build without catalogs has nothing to list
    let doc: Value = serde_json::from_str(&text).expect("the template is JSON");
    assert_eq!(doc["format"], FORMAT);
    assert_eq!(doc["version"], VERSION);
    assert!(doc["instructions"].as_array().is_some_and(|a| a.len() >= 5));
    assert_eq!(doc["target"]["code"], "");
    let strings = doc["strings"].as_array().expect("strings");
    let known = known_by_id();
    assert_eq!(strings.len(), known.len());
    for s in strings {
        let (context, source) = known.get(s["id"].as_str().expect("id")).expect("every id is known");
        assert_eq!((s["context"].as_str(), s["source"].as_str()), (Some(context.as_str()), Some(source.as_str())));
        assert_eq!(s["translation"], "");
        let wanted: Vec<String> = placeholders(source);
        let listed: Vec<String> = s["placeholders"].as_array().expect("placeholders").iter().filter_map(|p| p.as_str().map(String::from)).collect();
        assert_eq!(listed, wanted);
        assert_eq!(s["plural"], context == "@plural");
        assert!(s["note"].is_string());
    }

    // An untouched template is refused as empty; with the language filled in and every string
    // "translated" with itself (placeholders and ellipsis intact) it installs.
    assert!(mentions(&errors(import(text.as_bytes())), "target.code is empty"));
    let mut doc = doc;
    doc["target"] = json!({ "code": "xt-rt", "name": "Round trip" });
    let copies: Vec<(String, String)> = known.values().map(|(c, s)| (c.clone(), s.clone())).collect();
    for (i, s) in doc["strings"].as_array_mut().expect("strings").iter_mut().enumerate() {
        let Some((context, source)) = copies.iter().find(|(c, src)| id_of(c, src) == s["id"].as_str().unwrap_or("")) else { continue };
        // A plural row needs as many forms as the language has: `xt-rt` has none, so one form.
        s["translation"] = if context == "@plural" { json!(source.split('|').next_back().unwrap_or(source)) } else { json!(source) };
        let _ = i;
    }
    let done = import(doc.to_string().as_bytes()).unwrap_or_else(|e| panic!("{:?}", e.iter().map(Message::english).collect::<Vec<_>>()));
    assert_eq!(done.translated, known.len());
    let lang = Lang::from_code("xt-rt").expect("installed");
    assert_eq!(coverage("xt-rt"), Some((known.len(), known.len())));
    let _ = lang;
    remove("xt-rt");
}

mod app {
    use deckcraft_engine::Session;

    use super::*;
    use crate::test_harness::harness;
    use crate::{Services, SlideApp};

    fn window() -> egui_kittest::Harness<'static, SlideApp> {
        let mut h = harness(Session::with_new(), Services::default());
        h.run_steps(2);
        h
    }

    fn text(code: &str, name: &str) -> String {
        String::from_utf8(file(code, name, &[("", "Save", "Salva")])).expect("utf-8")
    }

    #[test]
    fn importing_installs_keeps_and_reports() {
        let mut h = window();
        let app = h.state_mut();
        let done = app.run("app.importTranslation", json!({ "text": text("xa-app", "Testo") })).expect("imports");
        assert_eq!((done["code"].as_str(), done["name"].as_str(), done["translated"].as_u64()), (Some("xa-app"), Some("Testo"), Some(1)));
        assert!(Lang::from_code("xa-app").is_some());
        assert!(app.store.get().languages.contains_key("xa-app"), "the catalog is kept with the settings for the next start");
        // It is offered by `app.language` and can be chosen.
        app.run("app.language", json!({ "language": "xa-app" })).expect("an installed language can be chosen");
        assert_eq!(app.ui.language, "xa-app");
        // Removing it returns the interface to the system language and forgets it.
        app.run("app.removeLanguage", json!({ "code": "xa-app" })).expect("removes");
        assert_eq!(app.ui.language, crate::i18n::AUTO);
        assert!(Lang::from_code("xa-app").is_none());
        assert!(!app.store.get().languages.contains_key("xa-app"));
        assert!(app.run("app.removeLanguage", json!({ "code": "xa-app" })).is_err());
        assert!(app.run("app.removeLanguage", json!({ "code": "en" })).is_err(), "a built-in language stays");
    }

    #[test]
    fn a_language_that_cannot_be_kept_says_it_lasts_until_closing() {
        let mut h = window(); // settings in memory, as on the web
        let app = h.state_mut();
        let done = app.run("app.importTranslation", json!({ "text": text("xa-mem", "Testo") })).expect("imports");
        let warnings = done["warnings"].as_array().cloned().unwrap_or_default();
        assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("lasts until DeckCraft closes"))), "{warnings:?}");
        app.run("app.removeLanguage", json!({ "code": "xa-mem" })).expect("removes");
    }

    #[test]
    fn removing_by_a_differently_cased_code_forgets_it_everywhere() {
        let mut h = window();
        let app = h.state_mut();
        app.run("app.importTranslation", json!({ "text": text("xa-case", "Testo") })).expect("imports");
        app.run("app.language", json!({ "language": "xa-case" })).expect("chosen");
        app.run("app.removeLanguage", json!({ "code": " XA-CASE " })).expect("removes");
        assert_eq!(app.ui.language, crate::i18n::AUTO);
        assert!(Lang::from_code("xa-case").is_none());
        assert!(!app.store.get().languages.contains_key("xa-case"), "it must not return at the next start");
    }

    #[test]
    fn a_translation_file_over_the_limit_is_refused_without_being_read() {
        // The size comes from the host's file service (which is where an agent's roots apply),
        // not from the disk: a scripted host holds the file.
        let files = craft::host::ScriptedFiles::new().with_file("/big-translation.json", vec![b' '; MAX_BYTES + 1]);
        let mut h = crate::test_harness::harness_with(
            Session::with_new(),
            Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            |platform| platform.host = platform.host.clone().with_files(std::sync::Arc::new(files)),
        );
        h.run_steps(2);
        let app = h.state_mut();
        let err = app.run("app.importTranslation", json!({ "path": "/big-translation.json" })).expect_err("refused");
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn a_refused_file_installs_nothing_and_says_why() {
        let mut h = window();
        let app = h.state_mut();
        let bad = String::from_utf8(file("xa-bad", "Testo", &[("", "Open {name}", "Apri {nome}")])).expect("utf-8");
        let err = app.run("app.importTranslation", json!({ "text": bad })).expect_err("refused");
        assert!(err.contains("{name}"), "{err}");
        assert!(Lang::from_code("xa-bad").is_none());
        assert!(!app.store.get().languages.contains_key("xa-bad"), "nothing is kept for a refused file");
        assert!(app.run("app.importTranslation", json!({ "text": "not json" })).is_err());
    }

    #[test]
    fn the_template_is_written_through_the_host() {
        if template().is_err() {
            return; // a build without catalogs can't make one
        }
        let mut h = window();
        let app = h.state_mut();
        let path = "deckcraft-translation-template.json";
        app.run("app.downloadTranslationTemplate", json!({ "path": path })).expect("writes");
        let bytes = app.host.files().read(std::path::Path::new(path)).expect("handed to the host");
        let doc: Value = serde_json::from_slice(&bytes).expect("JSON");
        assert_eq!(doc["format"], FORMAT);
    }

    #[test]
    fn a_kept_language_is_installed_again_before_the_saved_choice_resolves() {
        let mut h = window();
        let app = h.state_mut();
        app.run("app.importTranslation", json!({ "text": text("xa-kept", "Testo") })).expect("imports");
        let kept = app.store.get().languages.get("xa-kept").cloned().expect("kept");
        remove("xa-kept");
        assert!(Lang::from_code("xa-kept").is_none());
        assert!(install_saved("xa-kept", &kept), "what was kept installs at the next start");
        assert!(Lang::from_code("xa-kept").is_some());
        remove("xa-kept");
    }
}
