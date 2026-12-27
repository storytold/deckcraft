//! Canvas input reaches the framework editor and preserves the engine's composition history.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::{Event, ImeEvent};
use serde_json::json;

use crate::{Services, SlideApp};
use deckcraft_engine::Session;

fn harness(session: Session) -> egui_kittest::Harness<'static, SlideApp> {
    let builder = egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0));
    let mut h = crate::test_harness::harness_with(session, Services::default(), builder, |_| {});
    h.run_steps(3);
    h
}

fn preedit(text: &str) -> Event {
    Event::Ime(ImeEvent::Preedit { text: text.into(), active_range_chars: None })
}

fn title_text(app: &SlideApp) -> String {
    let sh = &app.session.active().unwrap().doc.slides[0].shapes[0];
    sh.text.as_ref().map(|t| t.paragraphs.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

fn undo_len(app: &SlideApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

#[test]
fn korean_composes_in_a_slide_text_box() {
    let mut h = harness(Session::with_new());
    assert!(h.output().platform_output.ime.is_none());
    let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
    let original = title_text(h.state());
    h.state_mut().run("text.edit", json!({"id": title})).unwrap();
    h.run_steps(2);
    let caret = h.output().platform_output.ime.as_ref().unwrap().cursor_rect;
    let slide = h.state().slide_rect().unwrap();
    assert!(slide.contains(caret.center()));
    assert!(caret.height() > caret.width());
    let undo = undo_len(h.state());
    let word = "한글";
    for text in ["ㅎ", "하", "한", "한ㄱ", "한그", word] {
        // Only the input pass receives this preedit; a layout replay must not apply it again.
        h.ctx.request_discard("exercise composition across layout passes");
        h.input_mut().events.push(preedit(text));
        h.run_steps(1);
        assert_eq!(title_text(h.state()), text);
        assert_eq!(undo_len(h.state()), undo);
    }
    let advanced = h.output().platform_output.ime.as_ref().unwrap().cursor_rect;
    assert!(advanced.center().x > caret.center().x);
    h.ctx.request_discard("exercise commit across layout passes");
    h.input_mut().events.push(Event::Ime(ImeEvent::Commit(word.into())));
    h.run_steps(1);
    assert_eq!(title_text(h.state()), word);
    assert!(h.state().session.active().unwrap().composition.is_none());
    assert_eq!(undo_len(h.state()), undo + 1);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(title_text(h.state()), original);
}

#[test]
fn japanese_conversion_shows_the_active_part() {
    let mut h = harness(Session::with_new());
    let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
    h.state_mut().run("text.edit", json!({"id": title})).unwrap();
    // The platform composes only after a frame's output turned the input method on.
    h.run_steps(2);
    assert!(h.output().platform_output.ime.is_some());
    let undo = undo_len(h.state());
    let converted = "日本ご";
    h.event(Event::Ime(ImeEvent::Preedit { text: converted.into(), active_range_chars: Some(2..3) }));
    h.run_steps(1);
    assert_eq!(title_text(h.state()), converted);
    assert!(h.state().session.active().unwrap().composition.is_some());
    assert_eq!(undo_len(h.state()), undo);
    h.key_down(egui::Key::End);
    h.run_steps(1);
    assert!(h.output().platform_output.ime.as_ref().unwrap().should_interrupt_composition);
    assert!(h.state().session.active().unwrap().composition.is_none());
    assert_eq!(title_text(h.state()), converted);
    assert_eq!(undo_len(h.state()), undo + 1);
    h.key_up(egui::Key::End);
    h.run_steps(1);
    assert_eq!(undo_len(h.state()), undo + 1);
}

#[test]
fn composing_on_a_selected_shape_starts_editing_it() {
    let mut h = harness(Session::with_new());
    let original = "Old";
    let id = h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": original})).unwrap()["id"].clone();
    h.state_mut().run("text.exit", json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state().session.active().unwrap().selection.text.is_none());
    assert!(h.output().platform_output.ime.is_some());
    let undo = undo_len(h.state());
    let marked = "新";
    h.ctx.request_discard("adopt the canvas composition in the editor's next pass");
    h.input_mut().events.push(preedit(marked));
    h.run_steps(1);
    assert!(h.state().session.active().unwrap().selection.text.is_some());
    let text = h.state_mut().session.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(text["text"], marked);
    assert_eq!(undo_len(h.state()), undo);
    let committed = "新しい";
    h.event(Event::Ime(ImeEvent::Commit(committed.into())));
    h.run_steps(1);
    let text = h.state_mut().session.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(text["text"], committed);
    assert_eq!(undo_len(h.state()), undo + 1);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    let text = h.state_mut().session.execute("text.get", &json!({"id": id})).unwrap();
    assert_eq!(text["text"], original);
}

#[test]
fn ime_delete_surrounding_handles_chars_bytes_and_composition_undo() {
    for bytes in [false, true] {
        let mut h = harness(Session::with_new());
        let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
        let (before, after, tail) = ("a", "🙂", "b");
        let original = format!("{before}{after}{tail}");
        h.state_mut().run("text.set", json!({"id": title, "text": original})).unwrap();
        h.state_mut().run("text.edit", json!({"id": title, "at": [0, before.chars().count()]})).unwrap();
        h.run_steps(2);
        let undo = undo_len(h.state());
        let marked = "한";
        h.event(preedit(marked));
        h.run_steps(1);
        assert_eq!(title_text(h.state()), format!("{before}{marked}{after}{tail}"));
        // In a한🙂b the trailing 2..3 goes before 0..1, leaving the mark at 0..1.
        let deletion = if bytes {
            ImeEvent::DeleteSurroundingBytes { before_bytes: before.len(), after_bytes: after.len() }
        } else {
            ImeEvent::DeleteSurrounding { before_chars: before.chars().count(), after_chars: after.chars().count() }
        };
        h.ctx.request_discard("exercise surrounding deletion across layout passes");
        h.input_mut().events.push(Event::Ime(deletion));
        h.run_steps(1);
        assert_eq!(title_text(h.state()), format!("{marked}{tail}"));
        assert_eq!(undo_len(h.state()), undo);
        let committed = "한글";
        h.event(Event::Ime(ImeEvent::Commit(committed.into())));
        h.run_steps(1);
        assert_eq!(title_text(h.state()), format!("{committed}{tail}"));
        assert_eq!(undo_len(h.state()), undo + 1);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(title_text(h.state()), original);
    }
}

#[test]
fn opening_backstage_palette_and_modal_routes_are_explicitly_ineligible() {
    use craft::ui::runtime::env::WindowKey;
    use craft::ui::shell::WindowDialogs;

    let mut h = harness(Session::with_new());
    let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
    h.state_mut().run("text.edit", json!({"id": title})).unwrap();
    h.run_steps(2);
    let owner = h.output().platform_output.ime.as_ref().unwrap().owner;
    for route in 0..4 {
        match route {
            0 => h.state_mut().opening = Some(crate::opening::Opening::for_test("deck.pptx")),
            1 => h.state_mut().open_backstage(crate::backstage::Page::Home),
            2 => h.state_mut().palette_open = true,
            _ => h.state_mut().open_dialog("about", json!({})),
        }
        h.run_steps(2);
        assert!(h.output().platform_output.ime.as_ref().is_none_or(|ime| ime.owner != owner), "route {route} hides the canvas owner");
        match route {
            0 => h.state_mut().opening = None,
            1 => h.state_mut().close_backstage(),
            2 => h.state_mut().palette_open = false,
            _ => {
                // The request id "about" opens the framework's hosted About, keyed "help.about".
                assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "help.about"));
                let id = crate::dialogs::top_dialog(&h.ctx).unwrap();
                assert!(WindowDialogs::of(&h.ctx, &WindowKey::main()).with(|host| host.cancel_by_id(&h.ctx, id)));
            }
        }
        // The old owner's interrupt goes out first, so the editor may publish a frame later.
        let mut published = None;
        for _ in 0..4 {
            h.run_steps(1);
            published = h.output().platform_output.ime.as_ref().map(|ime| ime.owner);
            if published == Some(owner) {
                break;
            }
        }
        assert_eq!(published, Some(owner), "closing route {route} restores the canvas editor");
    }
}
