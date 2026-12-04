use super::*;
use std::collections::BTreeSet;

#[test]
fn ribbon_opens_a_writable_composer_and_sends_without_editing_the_document() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.state_mut().ui.show_wingman = true;
    let before = h.state().target();
    h.run_steps(4);
    h.get_by_label("Wingman").click();
    h.run_steps(3);
    let canvas = h.state().canvas_rect().expect("the editor canvas stays visible");
    assert!(canvas.right() <= h.get_by_label("Wingman message").rect().left(), "the canvas cannot cover the dock");
    h.get_by_label("Wingman message").click();
    h.run_steps(2);
    h.get_by_label("Wingman message").type_text("/help");
    h.run_steps(2);
    assert_eq!(h.get_by_label("Wingman message").value().as_deref(), Some("/help"));
    let send = h.get_by_label("Send").rect();
    h.get_by_label("Send").hover();
    h.run_steps(1);
    let pointer =
        |pressed| egui::Event::PointerButton { pos: send.center(), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    h.event(pointer(true));
    h.run_steps(1);
    let at_press = h.get_by_label("Send").rect();
    h.event(pointer(false));
    h.run_steps(3);
    let at_release = h.get_by_label("Send").rect();
    let draft = h.get_by_label("Wingman message").value();
    assert_eq!(draft.unwrap_or_default(), "", "Send moved: before={send:?}, pressed={at_press:?}, released={at_release:?}");
    assert!(
        h.root()
            .children_recursive()
            .any(|node| { [node.accesskit_node().label(), node.value()].into_iter().flatten().any(|text| text.starts_with("References:")) }),
        "the transcript contains the local command's reply"
    );
    assert_eq!(h.state().target(), before, "typing into the dock never edits the document");
    h.get_by_label("Close Wingman").click();
    h.run_steps(2);
    assert!(h.query_by_label("Wingman message").is_none());
    assert!(h.get_by_label("Wingman").is_focused(), "closing returns the keyboard to the ribbon");
}

#[test]
fn deleting_the_last_slide_keeps_presentation_context() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.delete", &json!({"index":0})).unwrap();
    let h = crate::test_harness::harness(session, crate::Services::default());
    let app = h.state();
    let context = app.reference("presentation").unwrap();
    assert_eq!(context["slideCount"], 0);
    assert!(context["slideIndex"].is_null());
    assert_eq!(app.reference("attachment"), Some(Value::Null));
    assert!(app.reference("slide").is_none());
    assert!(!app.supports_visual());
}

/// The notes editors' text: what Wingman must not rewrite on its own.
fn notes_of(app: &crate::SlideApp) -> String {
    app.session.active().unwrap().doc.slides[0].notes_text()
}

/// A tool call that names only the slide is refused rather than blanking the notes already there;
/// an explicit empty string stays the way to clear them on purpose, and a `body` as `slide.inspect`
/// handed it out puts the formatting back.
#[test]
fn notes_calls_name_their_text_before_rewriting_a_slide() {
    let mut session = deckcraft_engine::Session::new();
    deckcraft_engine::sample::open_sample(&mut session).unwrap();
    let kept = session.active().unwrap().doc.slides[0].notes_text();
    assert!(!kept.is_empty(), "the sample deck carries notes for this trial to protect");
    let body = session.execute("slide.inspect", &json!({"index": 0})).unwrap()["notesBody"].clone();
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    assert!(h.state_mut().call("slide_notes", &json!({"index": 0})).is_err(), "index alone must not dispatch");
    assert_eq!(notes_of(h.state()), kept, "a refused call leaves the notes as they were");
    assert!(h.state_mut().call("slide_notes", &json!({"index": 0, "text": ""})).is_ok(), "an intentional clear stays open");
    assert!(notes_of(h.state()).is_empty(), "the empty text was applied");
    assert!(h.state_mut().call("slide_notes", &json!({"index": 0, "body": body})).is_ok(), "a formatted body is a value");
    assert_eq!(notes_of(h.state()), kept, "the notes come back as slide.inspect handed them out");
}

#[test]
fn command_index_matches_the_advertised_host_contract() {
    let h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    let tools = h.state().tools();
    let names: BTreeSet<_> = tools.iter().map(Tool::name).collect();
    assert_eq!(tools.len(), names.len(), "duplicate Wingman tool");
    let index = include_str!("../../../../docs/wingman-commands.md");
    let documented: BTreeSet<_> = index.lines().filter_map(|line| line.strip_prefix("| `")?.split_once("` |").map(|(name, _)| name)).collect();
    assert_eq!(names, documented, "update the command index with the editor contract");
    for (name, writes) in [("document_inspect", false), ("picture_useAttachment", true)] {
        assert_eq!(tools.iter().find(|tool| tool.name() == name).map(Tool::writes), Some(writes), "{name} access");
    }
}
