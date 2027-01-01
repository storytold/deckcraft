//! The notes/script pane: formatted display, size limits, scrolling, editing during a take,
//! keyboard focus, and the Teleprompter view.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::Rect;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use super::super::RecordStatus;
use super::super::views;
use super::*;

fn session_with(notes: &[&str]) -> deckcraft_engine::Session {
    let mut session = deckcraft_engine::Session::with_new();
    for (i, text) in notes.iter().enumerate() {
        if i > 0 {
            session.execute("slide.new", &json!({})).unwrap();
        }
        session.execute("slide.notes", &json!({"index": i, "text": text})).unwrap();
    }
    session
}

fn harness(session: deckcraft_engine::Session) -> Harness<'static, SlideApp> {
    crate::test_harness::harness_app(
        session,
        crate::Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_step_dt(0.05),
        |app| app.ui.presenter_view = false,
    )
}

fn shell(notes: &[&str]) -> Harness<'static, SlideApp> {
    harness(session_with(notes))
}

fn open_record(h: &mut Harness<'static, SlideApp>, slide: usize) {
    h.state_mut().start_show(slide, false);
    h.state_mut().show.as_mut().unwrap().record = true;
    h.run_steps(3);
}

fn notes_editor<'a>(h: &'a Harness<'static, SlideApp>) -> egui_kittest::Node<'a> {
    // The script field is the shell's only multiline input; its hint is not a stable name.
    h.get_by_role(Role::MultilineTextInput)
}

fn view<'a>(h: &'a Harness<'static, SlideApp>) -> &'a RecordView {
    &h.state().show.as_ref().unwrap().record_view
}

fn press(h: &mut Harness<'static, SlideApp>, key: egui::Key) {
    h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    // A real key press also produces its text, which is what a focused field inserts.
    if key == egui::Key::Space {
        h.input_mut().events.push(egui::Event::Text(" ".into()));
    }
    h.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::NONE });
}

#[test]
fn the_pane_shows_the_current_slides_script() {
    let mut h = shell(&["Open with the market chart", "Then the roadmap"]);
    open_record(&mut h, 0);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Open with the market chart"));
    h.get_by_label("Next slide").click();
    h.run_steps(3);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Then the roadmap"), "the pane follows the slide");
}

#[test]
fn a_long_script_scrolls_inside_the_pane() {
    let long: Vec<String> = (1..=80).map(|i| format!("Line {i} of a long teleprompter script")).collect();
    let mut h = shell(&[&long.join("\n")]);
    open_record(&mut h, 0);
    h.state_mut().show.as_mut().unwrap().record_view.notes_scroll = 30.0;
    h.run_steps(3);
    let offset = view(&h).notes_scroll;
    assert!(offset.is_finite() && offset >= 0.0);
    assert!(offset > 0.0, "long notes keep the requested scroll offset");
}

#[test]
fn size_controls_stop_at_the_limits() {
    let mut h = shell(&["Script"]);
    open_record(&mut h, 0);
    for _ in 0..30 {
        h.get_by_label("A+").click();
        h.run_steps(1);
    }
    assert_eq!(view(&h).notes_px, super::NOTES_MAX);
    for _ in 0..30 {
        h.get_by_label("A−").click();
        h.run_steps(1);
    }
    assert_eq!(view(&h).notes_px, super::NOTES_MIN);
}

#[test]
fn an_edit_while_recording_is_saved_when_the_field_loses_focus() {
    let mut h = shell(&["Meet the team"]);
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(2);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" and the plan");
    h.run_steps(2);
    assert_eq!(view(&h).status, RecordStatus::Recording, "editing does not stop the take");
    // A+ takes the focus away; the draft is written to the slide.
    h.get_by_label("A+").click();
    h.run_steps(3);
    let doc = h.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].notes_text(), "Meet the team and the plan");
    assert_eq!(view(&h).status, RecordStatus::Recording, "the take is still running");
}

#[test]
fn the_editor_keeps_navigation_keys_out_of_the_show() {
    let mut h = shell(&["First", "Second"]);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    press(&mut h, egui::Key::Space);
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 0, "Space typed, not advanced");
    assert!(notes_editor(&h).value().as_deref().unwrap_or_default().contains("First "), "Space reached the script");
    press(&mut h, egui::Key::ArrowRight);
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 0, "an arrow moves the caret, not the slide");
}

#[test]
fn the_teleprompter_scrolls_only_while_recording() {
    let mut h = shell(&["A very long script\nline after line\nfor the teleprompter"]);
    open_record(&mut h, 0);
    assert_eq!(view(&h).view, views::ViewKind::Teleprompter);
    assert_eq!(view(&h).teleprompter.offset, 0.0);
    h.get_by_label("Record").click();
    h.run_steps(10);
    assert!(view(&h).teleprompter.offset > 0.0, "the script advances with the take");
    h.get_by_label("Pause").click();
    h.run_steps(3);
    // The press and release land on separate frames; measure from the settled paused state.
    assert_eq!(view(&h).status, RecordStatus::Paused);
    let before = view(&h).teleprompter.offset;
    h.run_steps(10);
    assert!((view(&h).teleprompter.offset - before).abs() < 1e-6, "pausing stops the teleprompter");
}

#[test]
fn teleprompter_speed_and_overlay_are_controls() {
    let mut h = shell(&["Script"]);
    open_record(&mut h, 0);
    let speed = view(&h).teleprompter.speed;
    h.get_by_label("Teleprompter faster").click();
    h.run_steps(2);
    assert!(view(&h).teleprompter.speed > speed);
    h.get_by_label("Teleprompter slower").click();
    h.run_steps(2);
    assert_eq!(view(&h).teleprompter.speed, speed);
    h.get_by_label("Teleprompter overlay").click();
    h.run_steps(2);
    assert!(!view(&h).teleprompter.overlay);
}

#[test]
fn a_native_save_is_refused_while_notes_have_a_pending_edit() {
    let mut h = shell(&["Keep this"]);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    assert!(view(&h).has_pending_notes());
    for (id, params) in [
        ("file.save", json!({})),
        ("file.saveAs", json!({"path": "/nonexistent-deckcraft-test/should-not-write.pptx"})),
        ("file.saveTemplate", json!({"path": "/nonexistent-deckcraft-test/should-not-write.thmx"})),
        ("edit.batch", json!({"commands": [{"id": "file.saveAs", "params": {"path": "/nonexistent-deckcraft-test/x.pptx"}}]})),
    ] {
        let err = h.state_mut().run(id, params).unwrap_err();
        assert!(err.contains("finish the notes edit before saving"), "{id}: {err}");
    }
    assert!(view(&h).has_pending_notes(), "a refused save leaves the draft pending");
}

#[test]
fn a_foreign_draft_survives_rendering_another_document() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.notes", &json!({"index": 0, "text": "Doc A script"})).unwrap();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("window.next", &json!({"index": 0})).unwrap();
    let mut h = harness(session);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    let owner = view(&h).notes_doc_uid();
    assert!(view(&h).has_pending_notes());

    h.state_mut().run("window.next", json!({"index": 1})).unwrap();
    // The active document's displayed slide has a different id than the draft's slide.
    h.state_mut().show.as_mut().unwrap().state.slide = 1;
    h.run_steps(3);

    let rec = view(&h);
    assert!(rec.has_pending_notes(), "the retained draft must not be replaced by the other document's slide");
    assert_eq!(rec.notes_doc_uid(), owner, "the draft still belongs to its own document");
    assert_eq!(rec.notes_edit.draft.text, "Doc A script edit", "the typed edit is kept");
}

#[test]
fn leaving_record_keeps_a_foreign_notes_draft_open() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.notes", &json!({"index": 0, "text": "Doc A script"})).unwrap();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("window.next", &json!({"index": 0})).unwrap();
    let mut h = harness(session);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    assert!(view(&h).has_pending_notes());
    h.state_mut().run("window.next", json!({"index": 1})).unwrap();
    h.state_mut().show.as_mut().unwrap().state.slide = 1;
    h.run_steps(3);
    // Edit would close the Record view, but the draft belongs to the other document; closing
    // would drop its only copy with the Show.
    h.get_by_label("‹ Edit").click();
    h.run_steps(3);
    let show = h.state().show.as_ref().expect("the Record view stays open for the draft");
    assert!(show.record, "the Record shell stays available to resolve the draft");
    assert!(show.record_view.has_pending_notes(), "the foreign draft is still pending");
    assert_eq!(show.record_view.notes_edit.draft.text, "Doc A script edit", "the edited text is kept");
}

#[test]
fn escape_keeps_a_foreign_notes_draft_open() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.notes", &json!({"index": 0, "text": "Doc A script"})).unwrap();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("window.next", &json!({"index": 0})).unwrap();
    let mut h = harness(session);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    assert!(view(&h).has_pending_notes());
    h.state_mut().run("window.next", json!({"index": 1})).unwrap();
    h.state_mut().show.as_mut().unwrap().state.slide = 1;
    h.run_steps(3);
    // Move focus out of the notes field, then press Escape (the show's Cancel).
    h.get_by_label("A+").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let show = h.state().show.as_ref().expect("the pending notes draft keeps the show open");
    assert!(show.record, "the Record shell stays available to resolve the draft");
    assert!(show.record_view.has_pending_notes(), "the foreign draft is still pending");
    assert_eq!(show.record_view.notes_edit.draft.text, "Doc A script edit", "the edited text is kept");
}

/// A hidden notes pane rewinds the script once per slide change: the script it shows follows the
/// slide, and the teleprompter is not rewound again on every frame.
#[test]
fn a_hidden_notes_pane_rewinds_the_script_once_per_slide_change() {
    let session = session_with(&["First script", "Second script"]);
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let doc = app.session.active().unwrap().doc.clone();
    let uid = app.session.active().unwrap().uid;
    let mut show = crate::show::Show::new(&doc, 0, false, false);
    let mut rec = RecordView::default();
    // The pane is hidden: only the script identity matters.
    let layout = RecordLayout {
        full: Rect::NOTHING,
        top: Rect::NOTHING,
        notes: Rect::NOTHING,
        slide: Rect::NOTHING,
        bottom: Rect::NOTHING,
        camera: Rect::NOTHING,
        camera_preview: Rect::NOTHING,
        views: Rect::NOTHING,
        next: None,
    };
    let ctx = egui::Context::default();
    let raw = || egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))), ..Default::default() };
    let _ = ctx.run_ui(raw(), |ui| super::ui(&mut app, ui, &mut show, &mut rec, &doc, &layout));
    assert_eq!(rec.notes_script, Some((uid, Some(doc.slides[0].id))), "the hidden pane records the script it shows");
    rec.teleprompter.offset = 42.0;
    let _ = ctx.run_ui(raw(), |ui| super::ui(&mut app, ui, &mut show, &mut rec, &doc, &layout));
    assert_eq!(rec.teleprompter.offset, 42.0, "the same script is not rewound again");
    show.state.slide = 1;
    let _ = ctx.run_ui(raw(), |ui| super::ui(&mut app, ui, &mut show, &mut rec, &doc, &layout));
    assert_eq!(rec.teleprompter.offset, 0.0, "the next slide's script starts at the top");
    assert_eq!(rec.notes_script, Some((uid, Some(doc.slides[1].id))), "the identity follows the slide");
    rec.teleprompter.offset = 42.0;
    let _ = ctx.run_ui(raw(), |ui| super::ui(&mut app, ui, &mut show, &mut rec, &doc, &layout));
    assert_eq!(rec.teleprompter.offset, 42.0, "the new script is not rewound again");
}

/// Discarding a take with an unsaved script edit is refused: the edit would be lost.
#[test]
fn discarding_a_take_keeps_a_pending_notes_edit() {
    let mut h = shell(&["Keep this"]);
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(2);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    assert!(view(&h).has_pending_notes());
    let err = h.state_mut().run("show.discardTake", json!({})).expect_err("the pending edit blocks the discard");
    assert!(err.contains("finish the notes edit"), "{err}");
    assert!(h.state().show.is_some(), "the show stays open");
    assert!(view(&h).has_pending_notes(), "the pending edit is kept");
    assert_eq!(view(&h).notes_edit.draft.text, "Keep this edit");
}

#[test]
fn leaving_the_pane_saves_an_edit() {
    let mut h = shell(&["Keep this"]);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    // Slide view hides the pane; the draft must be flushed before it disappears.
    h.get_by_role_and_label(Role::ComboBox, "Views").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Slide").click();
    h.run_steps(3);
    let doc = h.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].notes_text(), "Keep this edit");
}
