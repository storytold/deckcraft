//! The Spelling dialog with a dictionary: suggestions change the word, Ignore All hides it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::test_harness::harness_with;
use crate::{Services, SlideApp};

#[test]
fn spelling_dialog_changes_and_ignores_words() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let aff = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzxjq\nSFX S Y 1\nSFX S 0 s .\n";
    let dic = "6\nthe/S\nslide/S\nquarter/S\nplan/S\nour\nfor\n";
    deckcraft_engine::spell::install("en-US", deckcraft_engine::spell::Dictionary::parse(aff.as_bytes(), dic.as_bytes()));
    let mut session = Session::with_new();
    session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let original = "our plan\n— Our plna for teh quarter";
    let id =
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 500, 120], "text": original})).unwrap()["id"].as_u64().unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 700.0)), |_| {});
    h.state_mut().open_dialog("spelling", json!({}));
    h.run_steps(3);
    let words = h.state().host.words().set::<craft::text::ui::spelling::CheckSpellingWords>();
    let count = |h: &Harness<'_, SlideApp>| super::inspect(&h.ctx)[0]["fields"]["count"].as_u64().unwrap();
    let before = count(&h);
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "changeTo", "value": "plan"})).unwrap().unwrap();
    // A Change must apply once in a two-pass frame.
    h.ctx.on_end_pass(
        "spelling input pass",
        std::sync::Arc::new(|ui| {
            if ui.input(|input| !input.events.is_empty()) {
                ui.ctx().request_discard("spelling action within a two-pass frame");
            }
        }),
    );
    h.get_by_label(words.change.as_str()).click();
    h.run_steps(3);
    let text = |h: &Harness<'_, SlideApp>| {
        h.state().session.active().unwrap().shape(deckcraft_model::ShapeId(id as u32)).unwrap().text.as_ref().unwrap().text()
    };
    assert_eq!(text(&h), original.replacen("plna", "plan", 1));
    assert_eq!(count(&h), before - 1);
    assert!(h.state().status.is_none(), "replaying an exact-location correction must not report that its word is gone");
    h.get_by_label(words.ignore_all.as_str()).click();
    h.run_steps(3);
    let empty = count(&h);
    assert!(empty < before);
    assert!(!super::modal_open(&h.ctx));
    h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 300, 500, 120], "text": "plna"})).unwrap();
    h.run_steps(3);
    assert_eq!(count(&h), empty + 1, "modeless edits refresh the check while Ignore All remains in force");
    super::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert!(super::open_keys(&h.ctx).is_empty());
}

/// The Spelling dialog is refreshed every frame and the check reads the whole deck, so it keeps
/// its findings until the deck, the ignored words or the user dictionary change.
#[test]
fn spelling_dialog_checks_again_only_when_something_changed() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let mut session = Session::with_new();
    install_plan_dictionary("3\nthe\nplan\nour\n");
    session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 500, 120], "text": "Our plna for teh plan"})).unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 700.0)), |_| {});
    h.state_mut().open_dialog("spelling", json!({}));
    h.run_steps(3);
    let first = findings(&h);
    assert!(words(&first).contains(&"plna"));
    h.run_steps(5);
    assert!(Arc::ptr_eq(&first, &findings(&h)), "an unchanged deck is not checked again");
    // Go to: the slide and the selection change, not the text.
    let shape = first[0]["shape"].clone();
    h.state_mut().session.execute("slide.go", &json!({"index": 0})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
    h.run_steps(3);
    assert!(Arc::ptr_eq(&first, &findings(&h)), "a change of selection is not checked again");
    h.state_mut().session.execute("review.spellingChange", &json!({"shape": shape, "para": 0, "start": 4, "word": "plna", "to": "plan"})).unwrap();
    h.run_steps(3);
    assert!(!Arc::ptr_eq(&first, &findings(&h)), "an edit is checked again");
    let first = findings(&h);
    let labels = h.state().host.words().set::<craft::text::ui::spelling::CheckSpellingWords>();
    h.get_by_label(labels.ignore_all.as_str()).click();
    h.run_steps(3);
    assert!(!Arc::ptr_eq(&first, &findings(&h)), "an ignored word is checked again");
    // A dictionary installed while the dialog is open: "plan" is no longer in it.
    let first = findings(&h);
    assert!(!words(&first).contains(&"plan"));
    install_plan_dictionary("3\nthe\nour\nfor\n");
    h.run_steps(3);
    assert!(!Arc::ptr_eq(&first, &findings(&h)), "an installed dictionary is checked against again");
    assert!(words(&findings(&h)).contains(&"plan"), "the new dictionary's verdict shows");
}

/// The cache is keyed by the document: switching to another one, with the same ignored words,
/// checks that one.
#[test]
fn spelling_dialog_checks_another_document() {
    let _gpu = crate::gpu_lock::gpu_lock();
    install_plan_dictionary("3\nthe\nplan\nour\n");
    let mut session = Session::with_new();
    session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 500, 120], "text": "Our plna"})).unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 700.0)), |_| {});
    h.state_mut().open_dialog("spelling", json!({}));
    h.run_steps(3);
    assert_eq!(words(&findings(&h)), ["plna"]);
    let uid = h.state().session.active().unwrap().uid;
    h.state_mut().session.execute("file.new", &json!({})).unwrap();
    h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 500, 120], "text": "Our teh"})).unwrap();
    assert_ne!(h.state().session.active().unwrap().uid, uid, "a second document is active");
    h.run_steps(3);
    assert_eq!(words(&findings(&h)), ["teh"]);
}

fn install_plan_dictionary(dic: &str) {
    let aff = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzxjq\n";
    deckcraft_engine::spell::install("en-US", deckcraft_engine::spell::Dictionary::parse(aff.as_bytes(), dic.as_bytes()));
}

fn findings(h: &Harness<'_, SlideApp>) -> Arc<Vec<serde_json::Value>> {
    h.state().dialogs.spelling.as_ref().unwrap().locations.clone()
}

fn words(findings: &[serde_json::Value]) -> Vec<&str> {
    findings.iter().filter_map(|i| i["word"].as_str()).collect()
}

/// Misspelt words on the slide get squiggles from the background check; not the word being
/// typed; the context menu's correction and Add to Dictionary clear them.
#[test]
fn squiggles_mark_misspelt_words_in_the_background() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let aff = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzxjq\nSFX S Y 1\nSFX S 0 s .\n";
    let dic = "7\nthe/S\nslide/S\nquarter/S\nplan/S\nour\nfor\nreview\n";
    deckcraft_engine::spell::install("xx-SQ", deckcraft_engine::spell::Dictionary::parse(aff.as_bytes(), dic.as_bytes()));
    let dir = std::env::temp_dir().join(format!("deckcraft-ui-userdic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    deckcraft_engine::spell::set_user_dictionary_path(dir.join("user.dic"));
    let mut session = Session::with_new();
    session.execute("slide.layout", &json!({"layout": "blank"})).ok();
    let original = "Our plna for teh quarter reveiw";
    let correction = "plan";
    let id =
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [80, 120, 700, 160], "text": original})).unwrap()["id"].as_u64().unwrap();
    session.execute("format.size", &json!({"size": 40})).unwrap();
    // Mark the runs' language directly (what a PPTX run's `lang` gives).
    let sid = deckcraft_model::ShapeId(id as u32);
    session
        .edit(|doc, _| {
            let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
            let sh = deckcraft_model::find_shape_mut(&mut sl.shapes, sid).unwrap();
            for r in sh.text.as_mut().unwrap().paragraphs.iter_mut().flat_map(|p| p.runs.iter_mut()) {
                r.props.lang = Some("xx-SQ".into());
            }
            Ok(())
        })
        .unwrap();
    session.execute("edit.select", &json!({"ids": []})).unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 700.0)), |_| {});
    h.run_steps(4);
    if let (Ok(path), Ok(img)) = (std::env::var("DECKCRAFT_PNG_OUT_SQUIGGLES"), h.render()) {
        let _ = img.save(path);
    }
    // The context menu's word under the first squiggle, and its correction.
    let st = h.state().session.active().unwrap().clone();
    let lines = h.state_mut().squiggles.settle(&st);
    assert_eq!(lines.len(), 3, "{lines:?}");
    let (a, _) = lines[0];
    let w = h.state().squiggles.word_at(&st, deckcraft_geom::Point::new(a.x + 5.0, a.y - 5.0), 2.0).unwrap();
    assert_eq!(w.word, original.split_whitespace().nth(1).unwrap());
    assert_eq!(w.suggestions.first().map(String::as_str), Some(correction));
    h.state_mut()
        .session
        .execute("review.spellingChange", &json!({"shape": id, "para": 0, "start": w.start, "word": w.word, "to": correction}))
        .unwrap();
    h.state_mut().session.execute("review.addToDictionary", &json!({"word": "reveiw"})).unwrap();
    h.run_steps(1);
    let st = h.state().session.active().unwrap().clone();
    assert_eq!(h.state_mut().squiggles.settle(&st).len(), 1);
    // Typing at the end of a misspelt word: no squiggle under it until the caret leaves.
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.state_mut().session.execute("text.edit", &json!({})).unwrap();
    let caret = original.replacen("plna", correction, 1).find("teh").unwrap() + "teh".chars().count();
    h.state_mut().session.execute("text.select", &json!({"anchor": [0, caret], "caret": [0, caret]})).unwrap();
    h.run_steps(1);
    let st = h.state().session.active().unwrap().clone();
    assert_eq!(st.selection.text.as_ref().map(|t| t.caret), Some((0, caret)));
    assert_eq!(h.state_mut().squiggles.settle(&st).len(), 0, "the word being typed isn't marked");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Table cells and speaker notes are squiggled too, and the UI-thread checker (the web build's)
/// gets there a few milliseconds per frame.
#[test]
fn squiggles_in_table_cells_and_notes_and_on_the_ui_thread() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let aff = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzxjq\nSFX S Y 1\nSFX S 0 s .\n";
    let dic = "10\nthe/S\nplan/S\nsales\nregion/S\ntotal/S\nnorth\nsouth\nremember\nto\nshow\n";
    deckcraft_engine::spell::install("xx-TB", deckcraft_engine::spell::Dictionary::parse(aff.as_bytes(), dic.as_bytes()));
    let mut session = Session::with_new();
    session.execute("slide.layout", &json!({"layout": "blank"})).ok();
    let id = session.execute("insert.table", &json!({"rows": 2, "cols": 2, "rect": [80, 80, 600, 160]})).unwrap()["id"].as_u64().unwrap();
    let sid = deckcraft_model::ShapeId(id as u32);
    let cell_word = "Regoin";
    let correction = "Region";
    let note_source = "Remmeber to show the totl";
    let lang = deckcraft_model::RunProps { lang: Some("xx-TB".into()), size: Some(28.0), ..Default::default() };
    session
        .edit(|doc, _| {
            let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
            sl.notes = deckcraft_model::TextBody {
                paragraphs: vec![deckcraft_model::Paragraph {
                    runs: vec![deckcraft_model::Run::with(note_source, lang.clone())],
                    ..Default::default()
                }],
                ..Default::default()
            };
            let sh = deckcraft_model::find_shape_mut(&mut sl.shapes, sid).unwrap();
            let deckcraft_model::ShapeKind::Table(tb) = &mut sh.kind else { panic!("not a table") };
            for (r, c, t) in [(0, 0, cell_word), (0, 1, "Sales"), (1, 0, "North"), (1, 1, "Soth totals")] {
                tb.cell_mut(r, c).unwrap().text.paragraphs =
                    vec![deckcraft_model::Paragraph { runs: vec![deckcraft_model::Run::with(t, lang.clone())], ..Default::default() }];
            }
            Ok(())
        })
        .unwrap();
    session.execute("edit.select", &json!({"ids": []})).unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 760.0)), |_| {});
    h.state_mut().squiggles.force_inline = true;
    h.run_steps(6);
    let st = h.state().session.active().unwrap().clone();
    let lines = h.state_mut().squiggles.settle(&st);
    assert_eq!(lines.len(), 2, "Regoin and Soth: {lines:?}");
    // Each under its own cell: the first in the top-left one, the second in the bottom-right one.
    assert!(lines[0].0.x < 380.0 && lines[0].0.y < 160.0 && lines[1].0.x > 380.0 && lines[1].0.y > 160.0, "{lines:?}");
    let flags = h.state_mut().squiggles.settle_notes(note_source, "xx-TB");
    let end = note_source.chars().count();
    let first_end = note_source.split_whitespace().next().unwrap().chars().count();
    let last_start = end - note_source.split_whitespace().last().unwrap().chars().count();
    assert_eq!(flags, vec![(0, first_end), (last_start, end)]);
    let flagged: Vec<String> = flags.iter().map(|&(start, end)| note_source.chars().skip(start).take(end - start).collect()).collect();
    assert_eq!(flagged, vec![note_source.split_whitespace().next().unwrap(), note_source.split_whitespace().last().unwrap()]);
    if let (Ok(path), Ok(img)) = (std::env::var("DECKCRAFT_PNG_OUT_TABLE"), h.render()) {
        let _ = img.save(path);
    }
    // Correcting a cell's word through the context menu's command (settled again: frames may
    // have moved the document on).
    let st = h.state().session.active().unwrap().clone();
    let lines = h.state_mut().squiggles.settle(&st);
    let (a, _) = lines[0];
    let w = h.state().squiggles.word_at(&st, deckcraft_geom::Point::new(a.x + 3.0, a.y - 5.0), 2.0).unwrap();
    assert_eq!((w.word.as_str(), w.suggestions.first().map(String::as_str)), (cell_word, Some(correction)));
    h.state_mut()
        .session
        .execute("review.spellingChange", &json!({"shape": id, "row": 0, "col": 0, "para": 0, "start": w.start, "word": w.word, "to": correction}))
        .unwrap();
    h.run_steps(1);
    let st = h.state().session.active().unwrap().clone();
    assert_eq!(h.state_mut().squiggles.settle(&st).len(), 1);
    // The Spelling dialog's list has the cell and the notes too.
    let v = h.state_mut().session.execute("review.spelling", &json!({})).unwrap();
    let words: Vec<&str> = v.as_array().unwrap().iter().filter_map(|w| w["word"].as_str()).collect();
    let mut expected = vec!["Soth"];
    expected.extend(flagged.iter().map(String::as_str));
    assert_eq!(words, expected);
}

fn right_click(h: &mut Harness<'_, SlideApp>, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::default() });
    }
    h.run_steps(3);
}

/// The notes pane's right-click menu corrects a word and deletes a repeated one; the Language
/// dialog marks text and Do Not Check Spelling clears its squiggles.
#[test]
fn notes_menu_language_dialog_and_repeated_words() {
    let _gpu = crate::gpu_lock::gpu_lock();
    use egui::accesskit::Role;
    let aff = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzxjq\n";
    let dic = "6\nthe\nplan\nremember\nis\ngood\nwork\n";
    deckcraft_engine::spell::install("xx-NM", deckcraft_engine::spell::Dictionary::parse(aff.as_bytes(), dic.as_bytes()));
    let mut session = Session::with_new();
    session.execute("slide.layout", &json!({"layout": "blank"})).ok();
    let id =
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [80, 120, 700, 160], "text": "the plan is is good wrok"})).unwrap()["id"]
            .as_u64()
            .unwrap();
    session.execute("format.size", &json!({"size": 40})).unwrap();
    session.execute("format.language", &json!({"lang": "xx-NM"})).unwrap();
    let note_source = "Remmeber the the plan";
    let lang = deckcraft_model::RunProps { lang: Some("xx-NM".into()), ..Default::default() };
    session
        .edit(|doc, _| {
            std::sync::Arc::make_mut(&mut doc.slides[0]).notes = deckcraft_model::TextBody {
                paragraphs: vec![deckcraft_model::Paragraph {
                    runs: vec![deckcraft_model::Run::with(note_source, lang.clone())],
                    ..Default::default()
                }],
                ..Default::default()
            };
            Ok(())
        })
        .unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 760.0)), |_| {});
    h.state_mut().ui.notes = true;
    h.run_steps(8);
    let st = h.state().session.active().unwrap().clone();
    // "is is" is flagged as repeated, "wrok" as misspelt.
    assert_eq!(h.state_mut().squiggles.settle(&st).len(), 2);
    if let (Ok(path), Ok(img)) = (std::env::var("DECKCRAFT_PNG_OUT_NOTES"), h.render()) {
        let _ = img.save(path);
    }
    // Right-click the notes' first word, once the (background) notes check is in.
    let flags = h.state_mut().squiggles.settle_notes(note_source, "xx-NM");
    let first_end = note_source.split_whitespace().next().unwrap().chars().count();
    let repeat_start = note_source.split_whitespace().take(2).collect::<Vec<_>>().join(" ").chars().count() + 1;
    let repeat_end = repeat_start + note_source.split_whitespace().nth(2).unwrap().chars().count();
    assert_eq!(flags, vec![(0, first_end), (repeat_start, repeat_end)]);
    let flagged: Vec<String> = flags.iter().map(|&(start, end)| note_source.chars().skip(start).take(end - start).collect()).collect();
    assert_eq!(flagged, vec![note_source.split_whitespace().next().unwrap(), note_source.split_whitespace().nth(2).unwrap()]);
    h.run_steps(2);
    let notes = h.query_all_by_role(Role::MultilineTextInput).next().map(|n| n.rect()).unwrap();
    right_click(&mut h, egui::pos2(notes.left() + 14.0, notes.top() + 8.0));
    if let (Ok(path), Ok(img)) = (std::env::var("DECKCRAFT_PNG_OUT_NOTES_MENU"), h.render()) {
        let _ = img.save(path);
    }
    let menu_word = h.state().squiggles.notes_menu.as_ref().unwrap();
    assert_eq!(menu_word.word, note_source.split_whitespace().next().unwrap());
    let correction = menu_word.suggestions.first().unwrap().clone();
    h.get_by_label(&correction).click();
    h.run_steps(3);
    let notes_text = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().doc.slides[0].notes_text();
    let corrected = note_source.replacen(note_source.split_whitespace().next().unwrap(), &correction, 1);
    assert_eq!(notes_text(&h), corrected);
    h.state_mut().squiggles.settle_notes(&corrected, "xx-NM");
    h.run_steps(4);
    let x = h.query_all_by_role(Role::MultilineTextInput).next().map(|n| n.rect()).unwrap();
    let mut found = false;
    for dx in (60..160).step_by(6) {
        right_click(&mut h, egui::pos2(x.left() + dx as f32, x.top() + 8.0));
        if h.state().squiggles.notes_menu.as_ref().is_some_and(|w| w.delete_from.is_some()) {
            found = true;
            break;
        }
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
    }
    assert!(found, "no repeated word menu in the notes");
    let words = h.state().host.words();
    let delete = words.get(craft::ui::runtime::env::Word::plain("Delete Repeated Word"));
    h.get_by_label(delete.as_ref()).click();
    h.run_steps(3);
    let mut expected: Vec<&str> = corrected.split_whitespace().collect();
    expected.dedup();
    assert_eq!(notes_text(&h), expected.join(" "));
    // Language dialog: Do Not Check Spelling on the shape clears its squiggles.
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.state_mut().open_dialog("language", json!({}));
    h.run_steps(4);
    if let (Ok(path), Ok(img)) = (std::env::var("DECKCRAFT_PNG_OUT_LANG"), h.render()) {
        let _ = img.save(path);
    }
    assert_eq!(crate::dialogs::selected_language(h.state()).0, "xx-NM");
    let no_proof = words.get(craft::ui::runtime::env::Word::plain("Do not check spelling or grammar"));
    h.get_by_label(no_proof.as_ref()).click();
    h.run_steps(2);
    let common = words.set::<craft::ui::runtime::words::CommonWords>();
    h.get_by_label(common.ok.as_str()).click();
    h.run_steps(3);
    assert_eq!(crate::dialogs::selected_language(h.state()), ("xx-NM".to_string(), true));
    let st = h.state().session.active().unwrap().clone();
    assert!(h.state_mut().squiggles.settle(&st).is_empty(), "nothing in text marked Do Not Check is flagged, repeats included");
}

#[test]
fn missing_dictionary_note_omits_paths_and_hunspell_jargon() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let mut session = Session::with_new();
    session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let id =
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 400, 100], "text": "hello"})).unwrap()["id"].as_u64().unwrap();
    let sid = deckcraft_model::ShapeId(id as u32);
    session
        .edit(|doc, _| {
            let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
            let sh = deckcraft_model::find_shape_mut(&mut sl.shapes, sid).unwrap();
            for r in sh.text.as_mut().unwrap().paragraphs.iter_mut().flat_map(|p| p.runs.iter_mut()) {
                r.props.lang = Some("zz-ZZ".into());
            }
            Ok(())
        })
        .unwrap();
    let info = session.execute("review.dictionary", &json!({})).unwrap();
    assert_eq!(info["available"].as_bool(), Some(false));
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1100.0, 700.0)), |_| {});
    h.state_mut().open_dialog("spelling", json!({}));
    h.run_steps(3);
    assert!(h.query_by_label_contains("No dictionary installed for zz-ZZ. Only common misspellings are checked.").is_some());
    assert!(h.query_by_label_contains("Hunspell").is_none());
    assert!(h.query_by_label_contains(".aff").is_none());
    assert!(h.query_by_label_contains(".dic").is_none());
    for folder in info["folders"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str) {
        if !folder.is_empty() {
            assert!(h.query_by_label_contains(folder).is_none(), "spelling dialog leaked folder path {folder}");
        }
    }
}
