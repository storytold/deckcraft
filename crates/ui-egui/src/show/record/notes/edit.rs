//! Editable notes draft: focus, editing during a take and saving with `slide.notes`.
//!
//! The draft belongs to the slide it was written on. It is loaded from the slide's notes when the
//! slide changes and refreshed when the notes change elsewhere in the document, as long as the
//! field is not focused. An edit is written back with `slide.notes {body}` when the field loses
//! focus (including a click on another control or Escape), when the slide changes and when the
//! pane closes, so a script can be corrected between takes without leaving the Record view.

use std::sync::Arc;

use deckcraft_model::Presentation;
use egui::{Color32, Ui};
use serde_json::json;

use super::{Draft, Look, editor as notes_editor};
use crate::SlideApp;

use super::RecordView;

/// The notes editor's per-slide draft and the slide it belongs to.
///
/// The slide is held by id, not by index: the draft can outlive a `slide.move` or `slide.delete`
/// while the field has focus, and an index would then write the text to a different slide.
#[derive(Default)]
pub(crate) struct State {
    pub(super) slide: Option<deckcraft_model::SlideId>,
    /// The slide instance the draft was written on: slide ids are reused after an undo/new slide.
    pub(super) instance: Option<u64>,
    /// The presentation the draft was written in. New presentations reuse slide ids, so the id
    /// alone cannot tell the draft's slide from a fresh one.
    pub(super) doc: Option<u64>,
    /// The last save failure, shown in the Record view until a save succeeds or the draft is
    /// discarded.
    pub(super) error: Option<String>,
    /// The slide the egui editor state (and its undo history) was last cleared for.
    undo_for: Option<(Option<u64>, Option<deckcraft_model::SlideId>)>,
    pub(super) draft: Draft,
}

impl State {
    /// Start a fresh draft for `slide`; the notes are loaded on the next [`ui`].
    pub(super) fn reset(&mut self, slide: Option<deckcraft_model::SlideId>) {
        self.slide = slide;
        self.draft = Draft::default();
        self.error = None;
    }

    /// The draft for `slide` in `doc`; a different document starts a fresh one.
    pub(crate) fn reset_in(&mut self, doc: u64, slide: Option<deckcraft_model::SlideId>) {
        self.doc = Some(doc);
        self.reset(slide);
    }
}

/// The presentation that owns `rec`'s draft: the one it was written in, or the active tab when the
/// draft has not been bound to a document yet.
pub(super) fn owner(app: &SlideApp, rec: &RecordView) -> Option<u64> {
    rec.notes_edit.doc.or_else(|| app.session.active().map(|d| d.uid))
}

/// The notes-save failure currently shown in the Record view, if any.
pub(super) fn save_error(rec: &RecordView) -> Option<&str> {
    rec.notes_edit.error.as_deref()
}

/// Whether `rec` holds a typed script that belongs to `uid` and is not in its document yet.
pub(super) fn has_unsaved_for(rec: &RecordView, uid: u64, active: Option<u64>) -> bool {
    rec.notes_edit.draft.edited && rec.notes_edit.doc.or(active) == Some(uid)
}

/// The editor's fixed id, shared by every slide so focus survives a slide change cleanly.
pub(super) fn editor_id() -> egui::Id {
    egui::Id::unique("record_notes_edit")
}

/// Whether the notes editor owns the keyboard this frame.
pub(super) fn has_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(editor_id()))
}

/// Whether the notes editor owns this frame's Escape. egui surrenders a text field's focus at
/// the start of the frame a plain Escape arrives in (`Memory::begin_pass`), so by the time any
/// UI runs `has_focus` is already false; `had_focus_last_frame` still names the field the Escape
/// came from. The Record shell and the show must not read that Escape as a close request.
pub(super) fn owns_escape(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(editor_id()) || m.had_focus_last_frame(editor_id()))
}

/// Draw the editable script for `slide`, saving an edit once the field loses focus.
pub(super) fn ui(app: &mut SlideApp, ui: &mut Ui, rec: &mut RecordView, doc: &Arc<Presentation>, slide: usize) {
    let notes = doc.slides.get(slide).map(|s| s.notes.clone()).unwrap_or_default();
    // A draft written for another slide, or an unedited draft whose notes changed elsewhere
    // (even with focus still in the field after a slide deletion), is replaced by what the
    // document holds now. An edited draft is kept until it is saved.
    let stale = !rec.notes_edit.draft.edited && rec.notes_edit.draft.body != notes;
    let slide_id = doc.slides.get(slide).map(|s| s.id);
    let slide_instance = doc.slides.get(slide).map(|s| s.instance_id());
    let replaced = rec.notes_edit.instance.is_some_and(|inst| Some(inst) != slide_instance);
    if rec.notes_edit.slide != slide_id || rec.notes_edit.instance.is_none() {
        rec.notes_edit.slide = slide_id;
        rec.notes_edit.instance = slide_instance;
    }
    if stale || replaced || (rec.notes_edit.slide != slide_id && !rec.notes_edit.draft.edited) {
        rec.notes_edit.slide = slide_id;
        rec.notes_edit.instance = slide_instance;
        rec.notes_edit.draft = Draft::new(&notes);
        // The editor's undo history belongs to the text it just left behind.
        rec.notes_edit.undo_for = None;
    }
    // The editor id is shared by every slide so focus survives navigation; its undo history is
    // not, because undo restores whole-text snapshots from the previous slide.
    let undo_for = Some((rec.notes_edit.doc, slide_id));
    if rec.notes_edit.undo_for != undo_for {
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), editor_id()) {
            state.clear_undoer();
            egui::TextEdit::store_state(ui.ctx(), editor_id(), state);
        }
        rec.notes_edit.undo_for = undo_for;
    }
    // Escape leaves the field; it must not leave the Record view or stop the take. egui has
    // already surrendered the field's focus at the start of this frame, so consume the key here
    // before the Record shell or the show can read it as a close request.
    if owns_escape(ui.ctx()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        ui.ctx().memory_mut(|m| m.surrender_focus(editor_id()));
    }

    let look = Look { size: rec.notes_px, color: Some(Color32::from_gray(224)) };
    let output = notes_editor(ui, &mut rec.notes_edit.draft, &look, |e| {
        e.id(editor_id()).desired_width(f32::INFINITY).desired_rows(2).frame(egui::Frame::NONE).hint_text(crate::tl!("Click to add notes"))
    });

    if rec.notes_edit.draft.edited {
        // Clicking any other control blurs the field in this same frame, so the edit is not left
        // waiting for the next one.
        let clicked_outside =
            ui.input(|i| i.pointer.primary_clicked() && i.pointer.interact_pos().is_some_and(|p| !output.response.response.rect.contains(p)));
        if clicked_outside {
            ui.ctx().memory_mut(|m| m.surrender_focus(editor_id()));
        }
        if !has_focus(ui.ctx())
            && let Err(e) = save(app, rec, slide)
        {
            app.set_status(e.clone());
        }
    }
}

/// Write the draft back to its slide if it has an unsaved edit, then clear the flag. The draft is
/// kept and the error returned when the write fails.
pub(super) fn save(app: &mut SlideApp, rec: &mut RecordView, slide: usize) -> Result<(), String> {
    let result = save_inner(app, rec, slide);
    rec.notes_edit.error = result.as_ref().err().cloned();
    result
}

fn save_inner(app: &mut SlideApp, rec: &mut RecordView, slide: usize) -> Result<(), String> {
    if !rec.notes_edit.draft.edited {
        return Ok(());
    }
    // The Record view can keep showing its owning presentation while another tab is active: the
    // document the draft was written in, not the active tab, decides where the script is saved.
    let uid = owner(app, rec);
    let Some(target_idx) = uid.and_then(|uid| app.session.documents().iter().position(|d| d.uid == uid)) else {
        let reason = "the presentation this note belongs to is not open".to_string();
        log::warn!("record notes: {reason}");
        return Err(reason);
    };
    // Resolve the draft's slide id against that document as it is now. A slide deleted meanwhile
    // has nowhere to go: keep the draft and report why rather than write to whichever slide took
    // the index.
    let index = match rec.notes_edit.slide {
        Some(id) => match app.session.documents()[target_idx].doc.slide_index(id) {
            Some(i) => i,
            None => {
                let reason = "the slide this note was written on is no longer in the presentation".to_string();
                log::warn!("record notes: {reason}");
                return Err(reason);
            }
        },
        None => slide,
    };
    // A replacement slide can reuse the numeric id: refuse to write the old draft onto it.
    if let Some(instance) = rec.notes_edit.instance
        && app.session.documents()[target_idx].doc.slides.get(index).map(|slide| slide.instance_id()) != Some(instance)
    {
        let reason = "the slide this note was written on was replaced; discard the draft".to_string();
        log::warn!("record notes: {reason}");
        return Err(reason);
    }
    // A newer edit to the same slide's notes wins: an edited draft may not overwrite it.
    let current = app.session.documents()[target_idx].doc.slides.get(index).map(|slide| slide.notes.clone()).unwrap_or_default();
    if current != rec.notes_edit.draft.base {
        let reason = "the notes on this slide changed elsewhere; discard the draft or reopen it".to_string();
        log::warn!("record notes: {reason}");
        return Err(reason);
    }
    // The editor holds plain text; the command takes the formatted body. Rebuild it from what
    // was actually typed, otherwise a typed script is discarded on blur.
    deckcraft_model::edit::replace_text(&mut rec.notes_edit.draft.body, &rec.notes_edit.draft.text);
    let body = rec.notes_edit.draft.body.clone();
    // Write to the draft's own document, restoring the active tab afterwards. The command acts on
    // the active document only, so another tab must not be the target (or left active).
    let active_before = app.session.active_index();
    if active_before != Some(target_idx) {
        app.session.set_active(target_idx);
    }
    let result = app.session.execute("slide.notes", &json!({"body": body, "index": index})).map(|_| ()).map_err(|e| e.to_string());
    if active_before != Some(target_idx)
        && let Some(i) = active_before
    {
        app.session.set_active(i);
    }
    match result {
        Ok(()) => {
            rec.notes_edit.draft.base = rec.notes_edit.draft.body.clone();
            rec.notes_edit.draft.edited = false;
            Ok(())
        }
        Err(e) => {
            log::warn!("record notes: edit to slide {index} not saved: {e}");
            Err(e)
        }
    }
}

/// Save an in-progress edit before the pane or the Record view goes away.
pub(super) fn flush(app: &mut SlideApp, rec: &mut RecordView, slide: usize) -> Result<(), String> {
    save(app, rec, slide)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use deckcraft_model::Presentation;
    use deckcraft_model::text::TextBody;
    use serde_json::json;

    use super::*;

    fn app_with(text: &str) -> (SlideApp, Arc<Presentation>) {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.notes", &json!({"index": 0, "text": text})).unwrap();
        let doc = session.active().unwrap().doc.clone();
        (crate::test_harness::test_app(session, crate::Services::default()), doc)
    }

    fn notes_text(app: &SlideApp) -> String {
        app.session.active().unwrap().doc.slides[0].notes_text()
    }

    #[test]
    fn flush_saves_an_edited_draft_and_is_idempotent() {
        let (mut app, doc) = app_with("original");
        let mut rec = RecordView::default();
        rec.notes_edit.reset(Some(doc.slides[0].id));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("original"));
        rec.notes_edit.draft.text = "edited".into();
        rec.notes_edit.draft.body = TextBody::from_text("edited");
        rec.notes_edit.draft.edited = true;

        flush(&mut app, &mut rec, 0).unwrap();
        assert_eq!(notes_text(&app), "edited", "the draft is written to the slide");
        assert!(!rec.notes_edit.draft.edited, "the edit is marked saved");

        // A second flush has nothing to save, even if the body is changed without an edit.
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("stale"));
        flush(&mut app, &mut rec, 0).unwrap();
        assert_eq!(notes_text(&app), "edited", "an unedited draft does not overwrite the notes");
    }

    #[test]
    fn an_unedited_draft_is_not_saved() {
        let (mut app, doc) = app_with("keep me");
        let mut rec = RecordView::default();
        rec.notes_edit.reset(Some(doc.slides[0].id));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("discarded"));

        flush(&mut app, &mut rec, 0).unwrap();
        assert_eq!(notes_text(&app), "keep me");
    }

    /// The notes draft is written to the document that supplied the notes even when another tab
    /// is active, and the active tab is left as it was.
    #[test]
    fn a_draft_saves_to_its_own_document_not_the_active_tab() {
        let mut session = deckcraft_engine::Session::new();
        session.execute("file.new", &json!({})).unwrap();
        session.execute("slide.notes", &json!({"index": 0, "text": "owner notes"})).unwrap();
        let owner_uid = session.active().unwrap().uid;
        let owner_slide = session.active().unwrap().doc.slides[0].id;
        session.execute("file.new", &json!({})).unwrap();
        session.execute("slide.notes", &json!({"index": 0, "text": "other notes"})).unwrap();
        let other_uid = session.active().unwrap().uid;
        let mut app = crate::test_harness::test_app(session, crate::Services::default());
        assert_eq!(app.session.active().unwrap().uid, other_uid);

        let mut rec = RecordView::default();
        rec.notes_edit.reset_in(owner_uid, Some(owner_slide));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("owner notes"));
        rec.notes_edit.draft.text = "owner notes edited".into();
        rec.notes_edit.draft.body = TextBody::from_text("owner notes edited");
        rec.notes_edit.draft.edited = true;
        flush(&mut app, &mut rec, 0).unwrap();

        assert!(!rec.notes_edit.draft.edited, "the edit is saved");
        let docs = app.session.documents();
        assert_eq!(docs.iter().find(|d| d.uid == owner_uid).unwrap().doc.slides[0].notes_text(), "owner notes edited");
        assert_eq!(docs.iter().find(|d| d.uid == other_uid).unwrap().doc.slides[0].notes_text(), "other notes");
        assert_eq!(app.session.active().unwrap().uid, other_uid, "the active tab stays active");
    }

    /// A draft that cannot be written (its document or slide is gone) is kept and reported, never
    /// silently dropped or written to another slide.
    #[test]
    fn a_draft_that_cannot_be_written_is_kept_and_reported() {
        let (mut app, _doc) = app_with("original");
        let mut rec = RecordView::default();
        rec.notes_edit.reset_in(u64::MAX, Some(deckcraft_model::SlideId(1)));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("unsaved script"));
        rec.notes_edit.draft.edited = true;
        let err = flush(&mut app, &mut rec, 0).unwrap_err();
        assert!(err.contains("not open"), "{err}");
        assert!(rec.notes_edit.draft.edited, "the unwritable draft is retained");
        assert_eq!(notes_text(&app), "original", "nothing was written elsewhere");

        rec.notes_edit.doc = app.session.active().map(|d| d.uid);
        rec.notes_edit.slide = Some(deckcraft_model::SlideId(424_242));
        let err = flush(&mut app, &mut rec, 0).unwrap_err();
        assert!(err.contains("no longer in the presentation"), "{err}");
        assert!(rec.notes_edit.draft.edited, "the draft stays for the user to recover");
        assert_eq!(notes_text(&app), "original", "no other slide was overwritten");
    }

    /// A newer edit to the same slide's notes is not overwritten by a stale focused draft.
    #[test]
    fn a_newer_edit_to_the_same_slide_wins_over_a_stale_draft() {
        let (mut app, doc) = app_with("original");
        let mut rec = RecordView::default();
        rec.notes_edit.reset(Some(doc.slides[0].id));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("original"));
        rec.notes_edit.draft.text = "stale edit".into();
        rec.notes_edit.draft.edited = true;
        app.session.execute("slide.notes", &json!({"index": 0, "text": "newer edit"})).unwrap();
        let err = flush(&mut app, &mut rec, 0).unwrap_err();
        assert!(err.contains("changed elsewhere"), "{err}");
        assert_eq!(notes_text(&app), "newer edit", "the newer document edit is preserved");
        assert!(rec.notes_edit.draft.edited, "the draft is retained for an explicit choice");
    }

    #[test]
    fn reset_moves_the_draft_to_the_new_slide_and_clears_it() {
        let (first, second) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
        let mut rec = RecordView {
            notes_edit: State {
                slide: Some(first),
                instance: None,
                doc: None,
                error: None,
                undo_for: None,
                draft: Draft::new(&TextBody::from_text("first")),
            },
            ..Default::default()
        };

        rec.notes_edit.reset(Some(second));
        assert_eq!(rec.notes_edit.slide, Some(second));
        assert_eq!(rec.notes_edit.draft, Draft::default(), "the old slide's text is not carried over");
    }
}
