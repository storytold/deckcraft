//! The notes/script pane: formatted display, size limits, scrolling, editing during a take,
//! keyboard focus, and the Teleprompter view.
#![allow(clippy::unwrap_used, clippy::expect_used)]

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
    crate::test_harness::harness_ui(
        session,
        crate::Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_step_dt(0.05),
        |app| app.ui.presenter_view = false,
    )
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
    let mut h = harness(session_with(&["Open with the market chart", "Then the roadmap"]));
    open_record(&mut h, 0);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Open with the market chart"));
    h.get_by_label("Next slide").click();
    h.run_steps(3);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Then the roadmap"), "the pane follows the slide");
}

#[test]
fn a_long_script_scrolls_inside_the_pane() {
    let long: Vec<String> = (1..=80).map(|i| format!("Line {i} of a long teleprompter script")).collect();
    let mut h = harness(session_with(&[&long.join("\n")]));
    open_record(&mut h, 0);
    h.state_mut().show.as_mut().unwrap().record_view.notes_scroll = 30.0;
    h.run_steps(3);
    let offset = view(&h).notes_scroll;
    assert!(offset.is_finite() && offset >= 0.0);
    assert!(offset > 0.0, "long notes keep the requested scroll offset");
}

#[test]
fn size_controls_stop_at_the_limits() {
    let mut h = harness(session_with(&["Script"]));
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
    let mut h = harness(session_with(&["Meet the team"]));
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
    let mut h = harness(session_with(&["First", "Second"]));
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
    let mut h = harness(session_with(&["A very long script\nline after line\nfor the teleprompter"]));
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
    let mut h = harness(session_with(&["Script"]));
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
fn undo_after_changing_slides_does_not_restore_the_previous_slides_notes() {
    let mut h = harness(session_with(&["First", "Second"]));
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" slide");
    h.run_steps(10);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("First slide"));
    let doc = h.state().session.active().unwrap().doc.clone();
    let now = h.ctx.input(|i| i.time);
    let editor = super::editor_id_for_tests();
    h.ctx.memory_mut(|m| m.surrender_focus(editor));
    {
        let show = h.state_mut().show.as_mut().unwrap();
        let action = show.state.next(&doc);
        let _ = show.apply(action, &doc, now);
    }
    h.run_steps(3);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Second"));
    assert_eq!(h.state().session.active().unwrap().doc.slides[0].notes_text(), "First slide");
    notes_editor(&h).focus();
    h.run_steps(2);
    assert!(h.ctx.memory(|m| m.has_focus(super::editor_id_for_tests())), "the notes editor owns the keyboard");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(3);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Second"), "Ctrl+Z cannot pull the previous slide's text in");
    h.get_by_label("A+").click();
    h.run_steps(3);
    let doc = h.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].notes_text(), "First slide");
    assert_eq!(doc.slides[1].notes_text(), "Second", "the second slide's notes are not overwritten");
}

/// Escape in the focused script field leaves the field and keeps the Record view open, even in
/// the Idle state where it would otherwise reach the show's Cancel command.
#[test]
fn escape_in_the_focused_script_leaves_the_field_and_keeps_the_record_view_open() {
    let mut h = harness(session_with(&["First"]));
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    assert!(h.ctx.memory(|m| m.has_focus(super::editor_id_for_tests())), "the script field owns the keyboard");
    press(&mut h, egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().show.is_some(), "Escape in the script field must not end the show");
    assert!(!h.ctx.memory(|m| m.has_focus(super::editor_id_for_tests())), "Escape leaves the field");
}

/// `show.end` writes a focused Record-view script draft before closing the show.
#[test]
fn show_end_writes_a_focused_notes_draft_before_closing() {
    let mut h = harness(session_with(&["Start"]));
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" typed");
    h.run_steps(2);
    assert!(h.ctx.memory(|m| m.has_focus(super::editor_id_for_tests())), "the draft is still being edited");
    assert_eq!(h.state().session.active().unwrap().doc.slides[0].notes_text(), "Start", "not written yet");
    h.state_mut().run("show.end", json!({})).expect("show.end");
    assert!(h.state().show.is_none(), "the show closed");
    assert_eq!(h.state().session.active().unwrap().doc.slides[0].notes_text(), "Start typed", "show.end wrote the focused draft first");
}

/// Switching the active tab while the Record view runs does not rebind the script draft to the
/// other presentation: the edit saves to the show's owner and leaves the other tab untouched.
#[test]
fn a_script_edit_saves_to_the_documents_owner_after_a_tab_switch() {
    let mut session = deckcraft_engine::Session::new();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.notes", &json!({"index": 0, "text": "Owner script"})).unwrap();
    let owner_uid = session.active().unwrap().uid;
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.notes", &json!({"index": 0, "text": "Other script"})).unwrap();
    let other_uid = session.active().unwrap().uid;
    session.set_active(0);
    let mut h = harness(session);
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    // Window control activates the other tab while the show keeps rendering the owner deck.
    h.state_mut().session.set_active(1);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().uid, other_uid);
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Owner script edit"), "the field keeps the owner's draft");
    h.get_by_label("A+").click();
    h.run_steps(3);
    let docs = h.state().session.documents();
    assert_eq!(docs.iter().find(|d| d.uid == owner_uid).unwrap().doc.slides[0].notes_text(), "Owner script edit");
    assert_eq!(docs.iter().find(|d| d.uid == other_uid).unwrap().doc.slides[0].notes_text(), "Other script");
    assert_eq!(h.state().session.active().unwrap().uid, other_uid, "the active tab stays active");
    assert!(h.state().show.is_some(), "the Record view stays open");
}

/// A draft whose slide was deleted keeps the text, reports why in the Record view and offers an
/// explicit discard that resolves the stale draft without undoing the deletion.
#[test]
fn a_deleted_slides_draft_reports_the_error_and_can_be_discarded() {
    let mut h = harness(session_with(&["First", "Second"]));
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" edit");
    h.run_steps(2);
    h.state_mut().run("slide.delete", json!({"index": 0})).expect("delete slide");
    h.run_steps(3);
    let error = view(&h).notes_edit.error.clone().expect("the failed save is reported");
    assert!(error.contains("no longer in the presentation"), "{error}");
    assert!(h.query_all_by_label_contains("no longer in the presentation").next().is_some(), "the error is visible in the Record view");
    assert_eq!(h.state().session.active().unwrap().doc.slides.len(), 1, "the deletion is not undone");
    assert_eq!(notes_editor(&h).value().as_deref(), Some("First edit"), "the draft is kept for recovery");
    h.get_by_label("Discard draft").click();
    h.run_steps(3);
    assert!(view(&h).notes_edit.error.is_none(), "discarding clears the error");
    assert_eq!(notes_editor(&h).value().as_deref(), Some("Second"), "the editor shows the current slide's notes");
    assert!(h.state_mut().run("show.end", json!({})).is_ok(), "Record can be left after discarding the stale draft");
    assert!(h.state().show.is_none());
}

/// A direct `file.close` cannot drop the Record view holding an unsaved script draft.
#[test]
fn a_direct_file_close_is_refused_while_a_script_draft_is_pending() {
    let mut h = harness(session_with(&["First"]));
    open_record(&mut h, 0);
    notes_editor(&h).click();
    h.run_steps(2);
    notes_editor(&h).type_text(" typed");
    h.run_steps(2);
    let err = h.state_mut().run("file.close", json!({})).unwrap_err();
    assert!(err.contains("notes draft"), "{err}");
    assert!(h.state().show.is_some(), "the Record view keeps the draft");
    assert_eq!(h.state().session.documents().len(), 1, "the presentation stays open");
}

/// Saving one presentation does not flush a retained unwritable draft owned by another one.
#[test]
fn saving_another_presentation_skips_an_unwritable_draft_from_this_one() {
    let mut session = deckcraft_engine::Session::new();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.notes", &json!({"index": 0, "text": "Owner script"})).unwrap();
    let owner_uid = session.active().unwrap().uid;
    session.execute("file.new", &json!({})).unwrap();
    let other_uid = session.active().unwrap().uid;
    let mut h = harness(session);
    open_record(&mut h, 0);
    {
        let rec = &mut h.state_mut().show.as_mut().unwrap().record_view;
        rec.notes_edit.reset_in(owner_uid, Some(deckcraft_model::SlideId(424_242)));
        rec.notes_edit.draft = super::Draft::new(&deckcraft_model::text::TextBody::from_text("owner edit"));
        rec.notes_edit.draft.edited = true;
    }
    assert!(crate::show::flush_record_notes(h.state_mut(), Some(other_uid)).is_ok(), "saving B skips A's draft");
    assert!(h.state().show.as_ref().unwrap().record_view.notes_edit.draft.edited, "A's draft is kept");
    let err = crate::show::flush_record_notes(h.state_mut(), Some(owner_uid)).unwrap_err();
    assert!(err.contains("no longer in the presentation"), "{err}");
    assert!(h.state().show.as_ref().unwrap().record_view.notes_edit.draft.edited, "A's draft stays for recovery");
}

#[test]
fn leaving_the_pane_saves_an_edit() {
    let mut h = harness(session_with(&["Keep this"]));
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
