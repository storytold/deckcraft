//! Review › Thesaurus driven like a person: caret in a word, open the pane, click a synonym.

use deckcraft_engine::Session;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::Services;

#[test]
fn thesaurus_pane_swaps_the_word_at_the_caret() {
    let word = "Goal";
    let original = format!("Our {word} is growth.");
    let synonym = deckcraft_engine::thesaurus::lookup(word)[0].synonyms[1].clone();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.textBox", &json!({"rect": [100, 100, 500, 50]})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("text.insert", &json!({"text": original})).unwrap();
    s.execute("text.edit", &json!({"id": id, "at": [0, 6]})).unwrap();
    let mut h = crate::test_harness::harness(s, Services::default());
    h.state_mut().ui.tab = "Review".into();
    h.run_steps(3);
    h.get_by_label("Thesaurus").click();
    h.run_steps(3);
    assert_eq!(h.state().ui.pane.as_deref(), Some("thesaurus"));
    assert_eq!(h.state().thesaurus_query, word);
    h.get_by_role_and_label(egui::accesskit::Role::ListItem, &synonym).click();
    h.run_steps(3);
    let text = h
        .state()
        .session
        .active()
        .unwrap()
        .shapes()
        .iter()
        .find(|x| x.id.0 as u64 == id)
        .and_then(|x| x.text.as_ref())
        .map(|t| t.paragraphs[0].text());
    assert_eq!(text, Some(original.replace(word, &synonym)));
    assert_eq!(h.state().thesaurus_query, synonym, "the pane follows the new word");

    // Typing a word that isn't listed says so instead of showing nothing.
    h.state_mut().thesaurus_query = "zzxq".into();
    h.run_steps(2);
    assert!(h.query_by_label_contains("No synonyms").is_some());
}
