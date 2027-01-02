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
    /// The presentation the draft was written in. New presentations reuse slide ids, so the id
    /// alone cannot tell the draft's slide from a fresh one.
    pub(super) doc: Option<u64>,
    /// The slide instance the draft was loaded from; a recreated slide with a reused id differs.
    /// The slide's own instance token, not its address: a notes edit replaces the slide's
    /// allocation, and that must not read as a new slide.
    pub(super) slide_instance: Option<u64>,
    draft: Draft,
}

impl State {
    /// Start a fresh draft for `slide`; the notes are loaded on the next [`ui`].
    pub(super) fn reset(&mut self, slide: Option<deckcraft_model::SlideId>) {
        self.slide = slide;
        self.slide_instance = None;
        self.draft = Draft::default();
    }

    /// The draft for `slide` in `doc`, loaded from the destination's notes.
    pub(super) fn reset_in(
        &mut self,
        doc: u64,
        slide: Option<deckcraft_model::SlideId>,
        slide_instance: Option<u64>,
        notes: &deckcraft_model::text::TextBody,
    ) {
        self.doc = Some(doc);
        self.reset(slide);
        self.slide_instance = slide_instance;
        self.draft = Draft::new(notes);
    }
}

/// The editor's fixed id, shared by every slide so focus survives a slide change cleanly.
pub(super) fn editor_id() -> egui::Id {
    egui::Id::unique("record_notes_edit")
}

/// Whether the notes editor owns the keyboard this frame.
pub(super) fn has_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(editor_id()))
}

/// Draw the editable script for `slide`, saving an edit once the field loses focus.
pub(super) fn ui(app: &mut SlideApp, ui: &mut Ui, rec: &mut RecordView, doc: &Arc<Presentation>, slide: usize) {
    let notes = doc.slides.get(slide).map(|s| s.notes.clone()).unwrap_or_default();
    let focused = has_focus(ui.ctx());
    // A draft written for another slide, or notes changed elsewhere while the field is not
    // focused, is replaced by what the document holds now. An unsaved edit is kept: it is saved
    // once the field loses focus, so a refresh must not overwrite it first.
    let changed_elsewhere = !focused && !rec.notes_edit.draft.edited && rec.notes_edit.draft.body != notes;
    let slide_id = doc.slides.get(slide).map(|s| s.id);
    let slide_instance = doc.slides.get(slide).map(|s| s.instance);
    if rec.notes_edit.slide != slide_id || rec.notes_edit.slide_instance != slide_instance || changed_elsewhere {
        rec.notes_edit.slide = slide_id;
        rec.notes_edit.slide_instance = slide_instance;
        rec.notes_edit.draft = Draft::new(&notes);
    }
    // Escape leaves the field; it must not leave the Record view or stop the take.
    if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        ui.ctx().memory_mut(|m| m.surrender_focus(editor_id()));
    }

    let look = Look { size: rec.notes_px, color: Some(Color32::from_gray(224)) };
    let output = notes_editor(ui, &mut rec.notes_edit.draft, &look, |e| {
        e.id(editor_id()).desired_width(f32::INFINITY).desired_rows(2).frame(egui::Frame::NONE).hint_text(crate::tl!("Click to add notes")).accessible_name(crate::tl!("Slide notes"))
    });

    if rec.notes_edit.draft.edited {
        // Clicking any other control blurs the field in this same frame, so the edit is not left
        // waiting for the next one.
        let clicked_outside =
            ui.input(|i| i.pointer.primary_clicked() && i.pointer.interact_pos().is_some_and(|p| !output.response.response.rect.contains(p)));
        if clicked_outside {
            ui.ctx().memory_mut(|m| m.surrender_focus(editor_id()));
        }
        if !has_focus(ui.ctx()) {
            save(app, rec, slide);
        }
    }
}

/// Write the draft back to its slide if it has an unsaved edit, then clear the flag.
pub(super) fn save(app: &mut SlideApp, rec: &mut RecordView, _slide: usize) {
    if !rec.notes_edit.draft.edited {
        return;
    }
    // Resolve the draft's slide id against the document as it is now. A slide deleted meanwhile
    // means the edit has nowhere to go: skip it rather than write to whichever slide took the
    // index.
    let owning = rec.notes_edit.doc.and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid));
    let owning = owning.or_else(|| if rec.notes_edit.doc.is_none() { app.session.active() } else { None });
    let Some(slide_id) = rec.notes_edit.slide else {
        rec.notes_edit.draft.edited = false;
        return;
    };
    let Some(d) = owning else {
        log::warn!("record notes: the presentation this edit belonged to is closed; the edit is dropped");
        rec.notes_edit.draft.edited = false;
        return;
    };
    let Some(index) = d.doc.slide_index(slide_id) else {
        log::warn!("record notes: the slide this edit was written on is gone; the edit is dropped");
        rec.notes_edit.draft.edited = false;
        return;
    };
    let current_instance = d.doc.slides.get(index).map(|s| s.instance);
    if rec.notes_edit.slide_instance.is_some_and(|instance| Some(instance) != current_instance) {
        log::warn!("record notes: the slide instance this edit belonged to was replaced; the edit is dropped");
        rec.notes_edit.draft.edited = false;
        return;
    }
    let owner_uid = d.uid;
    // The editor holds plain text; the command takes the formatted body. Rebuild it from what
    // was actually typed, otherwise a typed script is discarded on blur.
    deckcraft_model::edit::replace_text(&mut rec.notes_edit.draft.body, &rec.notes_edit.draft.text);
    let target = crate::FileTarget::Document { doc: owner_uid, place: crate::state::FilePlace::Slide(slide_id) };
    if let Err(e) = app.execute_on_target(&target, "Record notes", "slide.notes", &json!({"body": rec.notes_edit.draft.body.clone(), "index": index}))
    {
        log::warn!("record notes: edit to slide {index} not saved: {e}");
        return;
    }
    rec.notes_edit.draft.edited = false;
}

/// Save an in-progress edit before the pane or the Record view goes away.
pub(super) fn flush(app: &mut SlideApp, rec: &mut RecordView, _doc: &Arc<Presentation>, slide: usize) {
    save(app, rec, slide);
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
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("edited"));
        rec.notes_edit.draft.edited = true;

        flush(&mut app, &mut rec, &doc, 0);
        assert_eq!(notes_text(&app), "edited", "the draft is written to the slide");
        assert!(!rec.notes_edit.draft.edited, "the edit is marked saved");

        // A second flush has nothing to save, even if the body is changed without an edit.
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("stale"));
        flush(&mut app, &mut rec, &doc, 0);
        assert_eq!(notes_text(&app), "edited", "an unedited draft does not overwrite the notes");
    }

    #[test]
    fn an_unedited_draft_is_not_saved() {
        let (mut app, doc) = app_with("keep me");
        let mut rec = RecordView::default();
        rec.notes_edit.reset(Some(doc.slides[0].id));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("discarded"));

        flush(&mut app, &mut rec, &doc, 0);
        assert_eq!(notes_text(&app), "keep me");
    }

    #[test]
    fn save_writes_notes_to_the_draft_owning_document() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.notes", &json!({"index": 0, "text": "A"})).unwrap();
        let uid_a = session.active().unwrap().uid;
        let doc_a = session.active().unwrap().doc.clone();
        let slide_a = doc_a.slides[0].id;
        let mut app = crate::test_harness::test_app(session, crate::Services::default());
        let mut rec = RecordView::default();
        rec.notes_edit.reset_in(uid_a, Some(slide_a), Some(doc_a.slides[0].instance), &TextBody::from_text("A"));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("edited A"));
        rec.notes_edit.draft.edited = true;
        app.session.execute("file.new", &json!({})).unwrap();
        let uid_b = app.session.active().unwrap().uid;
        assert_ne!(uid_a, uid_b);
        flush(&mut app, &mut rec, &doc_a, 0);
        let edited_a = app.session.documents().iter().find(|d| d.uid == uid_a).unwrap();
        assert_eq!(edited_a.doc.slides[0].notes_text(), "edited A");
        assert!(!rec.notes_edit.draft.edited);
    }

    #[test]
    fn a_reused_slide_id_does_not_take_a_stale_draft() {
        let (mut app, doc) = app_with("original");
        let uid = app.session.active().unwrap().uid;
        let mut rec = RecordView::default();
        rec.notes_edit.reset_in(uid, Some(doc.slides[0].id), Some(u64::MAX), &TextBody::from_text("original"));
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("edited"));
        rec.notes_edit.draft.edited = true;
        flush(&mut app, &mut rec, &doc, 0);
        assert_eq!(notes_text(&app), "original", "a replacement slide instance does not receive the stale draft");
        assert!(!rec.notes_edit.draft.edited);
    }

    #[test]
    fn reset_moves_the_draft_to_the_new_slide_and_clears_it() {
        let (first, second) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
        let mut rec = RecordView {
            notes_edit: State { slide: Some(first), doc: None, slide_instance: None, draft: Draft::new(&TextBody::from_text("first")) },
            ..Default::default()
        };

        rec.notes_edit.reset(Some(second));
        assert_eq!(rec.notes_edit.slide, Some(second));
        assert_eq!(rec.notes_edit.draft, Draft::default(), "the old slide's text is not carried over");
    }
}
