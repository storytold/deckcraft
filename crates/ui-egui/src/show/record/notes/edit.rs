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
    /// Whether the draft has been loaded from the slide's notes yet. A cleared draft (`reset`) is
    /// not loaded, even when focus stays in the editor across a slide change.
    loaded: bool,
    draft: Draft,
}

impl State {
    /// Start a fresh draft for `slide`; the notes are loaded on the next [`ui`].
    pub(super) fn reset(&mut self, slide: Option<deckcraft_model::SlideId>) {
        self.slide = slide;
        self.draft = Draft::default();
        self.loaded = false;
    }

    /// The draft for `slide` in `doc`; a different document starts a fresh one.
    pub(super) fn reset_in(&mut self, doc: u64, slide: Option<deckcraft_model::SlideId>) {
        self.doc = Some(doc);
        self.reset(slide);
    }

    /// Replace the draft with the document's notes when the draft is not loaded yet (a slide or
    /// document change), or when unfocused notes changed elsewhere. An unsaved edit is kept and
    /// saved once the field loses focus.
    fn sync(&mut self, slide: Option<deckcraft_model::SlideId>, notes: &deckcraft_model::text::TextBody, focused: bool) {
        let changed_elsewhere = !focused && !self.draft.edited && self.draft.body != *notes;
        if !self.loaded || self.slide != slide || changed_elsewhere {
            self.slide = slide;
            self.draft = Draft::new(notes);
            self.loaded = true;
        }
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
    // A draft written for another slide, a cleared draft (slide/document change) even while the
    // field keeps focus, or notes changed elsewhere while unfocused, is loaded from the document.
    let slide_id = doc.slides.get(slide).map(|s| s.id);
    rec.notes_edit.sync(slide_id, &notes, focused);
    // Escape leaves the field; it must not leave the Record view or stop the take.
    if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        ui.ctx().memory_mut(|m| m.surrender_focus(editor_id()));
    }

    let look = Look { size: rec.notes_px, color: Some(Color32::from_gray(224)) };
    let output = notes_editor(ui, &mut rec.notes_edit.draft, &look, |e| {
        e.id(editor_id()).desired_width(f32::INFINITY).desired_rows(2).frame(egui::Frame::NONE).hint_text("Click to add notes")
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
pub(super) fn save(app: &mut SlideApp, rec: &mut RecordView, slide: usize) {
    if !rec.notes_edit.draft.edited {
        return;
    }
    // Resolve the draft's slide id against the document as it is now. A slide deleted meanwhile
    // means the edit has nowhere to go: skip it rather than write to whichever slide took the
    // index.
    // The draft belongs to the show's presentation, not whichever tab is active: resolve its
    // owner and run the command there, restoring the active tab afterwards.
    let owner_idx = match rec.notes_edit.doc {
        Some(uid) => match app.session.documents().iter().position(|d| d.uid == uid) {
            Some(i) => Some(i),
            None => {
                log::warn!("record notes: the presentation this edit was written in is gone; the edit is dropped");
                rec.notes_edit.draft.edited = false;
                return;
            }
        },
        None => None,
    };
    let index = match rec.notes_edit.slide {
        Some(id) => {
            let resolved = match owner_idx {
                Some(i) => app.session.documents()[i].doc.slide_index(id),
                None => app.session.active().and_then(|d| d.doc.slide_index(id)),
            };
            match resolved {
                Some(i) => i,
                None => {
                    log::warn!("record notes: the slide this edit was written on is gone; the edit is dropped");
                    rec.notes_edit.draft.edited = false;
                    return;
                }
            }
        }
        None => slide,
    };
    // The editor holds plain text; the command takes the formatted body. Rebuild it from what
    // was actually typed, otherwise a typed script is discarded on blur.
    deckcraft_model::edit::replace_text(&mut rec.notes_edit.draft.body, &rec.notes_edit.draft.text);
    rec.notes_edit.draft.edited = false;
    let previous = app.session.active_index();
    let switched = owner_idx.is_some_and(|i| previous != Some(i));
    if let Some(i) = owner_idx
        && switched
    {
        app.session.set_active(i);
    }
    let result = app.run("slide.notes", json!({"body": rec.notes_edit.draft.body.clone(), "index": index}));
    if switched && let Some(prev) = previous.filter(|p| *p != owner_idx.unwrap_or(usize::MAX) && *p < app.session.documents().len()) {
        app.session.set_active(prev);
    }
    if let Err(e) = result {
        log::warn!("record notes: edit to slide {index} not saved: {e}");
    }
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
        rec.notes_edit.loaded = true;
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
        rec.notes_edit.loaded = true;
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("discarded"));

        flush(&mut app, &mut rec, &doc, 0);
        assert_eq!(notes_text(&app), "keep me");
    }

    #[test]
    fn reset_moves_the_draft_to_the_new_slide_and_clears_it() {
        let (first, second) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
        let mut rec = RecordView {
            notes_edit: State { slide: Some(first), doc: None, loaded: true, draft: Draft::new(&TextBody::from_text("first")) },
            ..Default::default()
        };

        rec.notes_edit.reset(Some(second));
        assert_eq!(rec.notes_edit.slide, Some(second));
        assert_eq!(rec.notes_edit.draft, Draft::default(), "the old slide's text is not carried over");
    }

    /// A slide change while the field keeps focus clears the draft; the next pass must load the
    /// destination slide's notes even though the focus state would otherwise suppress a reload.
    #[test]
    fn a_cleared_draft_loads_the_destination_notes_even_when_focused() {
        let (first, second) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
        let mut rec = RecordView::default();
        rec.notes_edit.reset_in(7, Some(first));
        rec.notes_edit.sync(Some(first), &TextBody::from_text("first slide"), true);
        assert_eq!(rec.notes_edit.draft.text, "first slide");
        rec.notes_edit.reset_in(7, Some(second));
        rec.notes_edit.sync(Some(second), &TextBody::from_text("second slide"), true);
        assert_eq!(rec.notes_edit.draft.text, "second slide", "the focused field loads the new slide's notes instead of staying empty");
    }

    /// The draft's own presentation is written even when another tab is active; the active tab
    /// is restored afterwards and the other document's reused slide id is not touched.
    #[test]
    fn save_writes_to_the_drafts_presentation_not_the_active_tab() {
        let (mut app, doc) = app_with("A notes");
        let uid_a = app.session.active().unwrap().uid;
        let slide_a = doc.slides[0].id;
        let other = (*doc).clone();
        let b_idx = app.session.add_document(deckcraft_engine::DocState::new(other, None, "B".into()));
        let uid_b = app.session.documents()[b_idx].uid;
        app.session.set_active(b_idx);
        app.run("slide.go", json!({"index": 0})).unwrap();
        app.run("slide.notes", json!({"index": 0, "text": "B notes"})).unwrap();
        let slide_b = app.session.active().unwrap().doc.slides[0].id;
        let mut rec = RecordView::default();
        rec.notes_edit.reset_in(uid_a, Some(slide_a));
        rec.notes_edit.sync(Some(slide_a), &TextBody::from_text("A notes"), false);
        rec.notes_edit.draft = Draft::new(&TextBody::from_text("A edited"));
        rec.notes_edit.draft.edited = true;
        assert_eq!(slide_a, slide_b, "both decks reuse the slide id; the draft's document keeps the edit apart");
        save(&mut app, &mut rec, 0);
        let notes_a = app.session.documents()[0].doc.slides[0].notes_text();
        let notes_b = app.session.documents()[b_idx].doc.slides[0].notes_text();
        assert_eq!(notes_a, "A edited", "the show's own document gets the edit");
        assert_eq!(notes_b, "B notes", "the other presentation's slide is untouched");
        assert_eq!(app.session.active_index(), Some(b_idx), "the active tab is restored");
        assert_eq!(app.session.active().unwrap().uid, uid_b);
    }
}
