//! Formatting chosen with a bare caret at a word boundary applies to the text typed next.
use serde_json::{Value, json};

use crate::{Session, tools::Mods};

/// A text box reading "one two", with the caret at `at`.
fn editing(at: usize) -> Session {
    let mut s = Session::with_new();
    s.execute("insert.textBox", &json!({"rect": [100, 100, 400, 60], "text": "one two"})).unwrap();
    let id = s.doc().unwrap().selection.shapes[0];
    s.execute("text.edit", &json!({"id": id, "at": [0, at]})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) {
    s.execute(id, &p).unwrap();
}

/// Each run's text, and whether it is bold.
fn runs(s: &Session) -> Vec<(String, bool)> {
    let st = s.doc().unwrap();
    let body = st.shape(st.selection.shapes[0]).unwrap().text.as_ref().unwrap();
    body.paragraphs.iter().flat_map(|p| &p.runs).map(|r| (r.text.clone(), r.props.bold == Some(true))).collect()
}

fn state(s: &mut Session, key: &str) -> Value {
    s.execute("format.state", &json!({})).unwrap()[key].clone()
}

fn bold(text: &str) -> (String, bool) {
    (text.into(), true)
}

fn plain(text: &str) -> (String, bool) {
    (text.into(), false)
}

#[test]
fn bold_at_a_word_boundary_is_for_the_text_typed_next() {
    for (at, before, after) in [(0, "", "one two"), (3, "one", " two"), (4, "one ", "two"), (7, "one two", "")] {
        let mut s = editing(at);
        let steps = s.doc().unwrap().history.undo.len();
        s.key("b", Mods { cmd: true, ..Default::default() }).unwrap();
        assert_eq!(state(&mut s, "bold"), true, "at {at}");
        assert_eq!(runs(&s), [plain("one two")], "the text there keeps its formatting");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "nothing to undo yet");
        for c in ["x", "y"] {
            s.type_text(c).unwrap();
        }
        let expected: Vec<_> = [plain(before), bold("xy"), plain(after)].into_iter().filter(|r| !r.0.is_empty()).collect();
        assert_eq!(runs(&s), expected, "at {at}");
        // Pressed again, the text goes on as it was, unless the caret is now inside a word.
        if after.starts_with('t') || before.is_empty() {
            continue;
        }
        run(&mut s, "format.bold", json!({}));
        assert_eq!(state(&mut s, "bold"), false);
        s.type_text("z").unwrap();
        let text: String = runs(&s).iter().filter(|r| r.1).map(|r| r.0.as_str()).collect();
        assert_eq!(text, "xy", "at {at}");
    }
}

#[test]
fn a_caret_inside_a_word_still_formats_the_word() {
    let mut s = editing(1);
    run(&mut s, "format.bold", json!({}));
    assert_eq!(runs(&s), [bold("one"), plain(" two")]);
}

#[test]
fn every_choice_made_at_the_caret_adds_up() {
    let mut s = editing(7);
    run(&mut s, "format.bold", json!({}));
    run(&mut s, "format.italic", json!({}));
    run(&mut s, "format.underline", json!({}));
    run(&mut s, "format.size", json!({"size": 40}));
    run(&mut s, "format.grow", json!({}));
    run(&mut s, "format.font", json!({"family": "Lato"}));
    run(&mut s, "format.color", json!({"color": "#FF0000"}));
    assert_eq!((state(&mut s, "italic"), state(&mut s, "size"), state(&mut s, "fontRef")), (json!(true), json!(44.0), json!("Lato")));
    s.type_text("x").unwrap();
    let st = s.doc().unwrap();
    let runs = &st.shape(st.selection.shapes[0]).unwrap().text.as_ref().unwrap().paragraphs[0].runs;
    let typed = &runs.last().unwrap().props;
    assert_eq!((runs.len(), typed.bold, typed.italic, typed.underline.as_deref()), (2, Some(true), Some(true), Some("sng")));
    assert_eq!((typed.size, typed.font.as_deref(), typed.fill.is_some()), (Some(44.0), Some("Lato"), true));
    assert_ne!(runs[0].props.fill, typed.fill);
}

#[test]
fn moving_the_caret_forgets_the_choice() {
    let mut s = editing(3);
    run(&mut s, "format.bold", json!({}));
    run(&mut s, "text.move", json!({"to": "right"}));
    run(&mut s, "text.move", json!({"to": "left"}));
    assert_eq!(state(&mut s, "bold"), false);
    s.type_text("x").unwrap();
    assert_eq!(runs(&s), [plain("onex two")]);
}

#[test]
fn undo_takes_back_the_text_and_keeps_the_choice() {
    let mut s = editing(7);
    run(&mut s, "format.bold", json!({}));
    s.type_text("x").unwrap();
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(runs(&s), [plain("one two")]);
    s.type_text("y").unwrap();
    assert_eq!(runs(&s), [plain("one two"), bold("y")]);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(runs(&s), [plain("one two"), bold("y")]);
}

#[test]
fn a_new_paragraph_and_an_input_method_take_it_too() {
    let mut s = editing(7);
    run(&mut s, "format.bold", json!({}));
    s.type_text("\n").unwrap();
    s.type_text("x").unwrap();
    assert_eq!(runs(&s), [plain("one two"), bold("x")]);

    let mut s = editing(7);
    run(&mut s, "format.bold", json!({}));
    s.compose_text("k", None).unwrap();
    s.compose_text("か", None).unwrap();
    s.commit_text("か").unwrap();
    assert_eq!(runs(&s), [plain("one two"), bold("か")]);
}

#[test]
fn a_corrected_word_keeps_its_formatting() {
    let mut s = editing(7);
    s.prefs.autocorrect = true;
    s.type_text(" ").unwrap();
    run(&mut s, "format.bold", json!({}));
    for c in ["t", "e", "h", " "] {
        s.type_text(c).unwrap();
    }
    assert_eq!(runs(&s), [plain("one two "), bold("the ")]);
}
