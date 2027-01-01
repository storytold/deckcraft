//! The notes/script pane of the Record view.
//!
//! The pane shows the current slide's speaker notes over a dark surface. The notes are editable
//! while the recording runs, so a script can be corrected between takes without leaving the
//! Record view; each slide keeps its own draft and an edit is saved with `slide.notes` when the
//! field loses focus, the slide changes or the pane closes. A-/A+ (and Ctrl+-/Ctrl++) change the
//! script's text size within [`NOTES_MIN`]..[`NOTES_MAX`], long scripts scroll inside the pane,
//! and the Teleprompter view adds an auto-scrolling read-only script over the slide while the
//! take is running.
//!
//! The section files own one feature each:
//! - [`display`] draws a read-only script and its empty state;
//! - [`sizing`] owns the A-/A+ controls, the limits and the sample size;
//! - [`scroll`] wraps the script in the pane's scroll area and keeps its offset;
//! - [`edit`] owns the editable draft, focus and saving;
//! - [`teleprompter`] owns the auto-scrolling overlay and its speed.

mod display;
mod edit;
mod scroll;
mod sizing;
mod teleprompter;

use std::sync::Arc;

use deckcraft_model::Presentation;
use egui::{Color32, CornerRadius, RichText, Stroke, Ui, UiBuilder, vec2};

use super::views::ViewKind;
use super::{Layout as RecordLayout, RecordView, Show};
use crate::SlideApp;

pub(crate) use edit::State as EditState;
pub(crate) use sizing::{NOTES_DEFAULT, NOTES_MAX, NOTES_MIN, clamp_size};
pub(crate) use teleprompter::State as TeleprompterState;

/// How the Record pane draws notes. Kept here because upstream's editor pane no longer exposes
/// these view helpers; the Record shell draws its own dark-surface notes.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub size: f32,
    pub color: Option<Color32>,
}

/// The Record pane's notes draft: plain text and the formatted body it came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Draft {
    pub text: String,
    pub body: deckcraft_model::text::TextBody,
    /// The document's notes when the draft was loaded: an edited draft must not overwrite a
    /// newer edit made elsewhere.
    pub base: deckcraft_model::text::TextBody,
    pub edited: bool,
}

impl Draft {
    pub(super) fn new(body: &deckcraft_model::text::TextBody) -> Self {
        Draft { text: body.text(), body: body.clone(), base: body.clone(), edited: false }
    }
}

/// Draw read-only notes text at the pane's chosen size.
pub(super) fn view(ui: &mut Ui, body: &deckcraft_model::text::TextBody, look: &Look) -> egui::Response {
    let mut text = egui::RichText::new(body.text()).size(look.size);
    if let Some(color) = look.color {
        text = text.color(color);
    }
    ui.add(egui::Label::new(text).wrap())
}

/// Draw the editable note field and record whether its text changed.
pub(super) fn editor(
    ui: &mut Ui,
    draft: &mut Draft,
    look: &Look,
    configure: impl for<'a> FnOnce(egui::TextEdit<'a>) -> egui::TextEdit<'a>,
) -> egui::text_edit::TextEditOutput {
    let before = draft.text.clone();
    let mut edit = configure(egui::TextEdit::multiline(&mut draft.text));
    // The editor shows the script at the pane's chosen size, like the read-only view does.
    edit = edit.font(egui::FontSelection::from(egui::FontId::proportional(look.size)));
    if let Some(color) = look.color {
        edit = edit.text_color(color);
    }
    let out = edit.show(ui);
    if draft.text != before {
        draft.edited = true;
    }
    out
}

/// Draw the notes pane. `show` supplies the current slide index; `doc` its notes.
pub(super) fn ui(
    app: &mut SlideApp,
    ui: &mut Ui,
    show: &mut Show,
    rec: &mut RecordView,
    doc: &Arc<Presentation>,
    doc_uid: u64,
    layout: &RecordLayout,
) {
    let rect = layout.notes;
    let slide = show.state.slide;
    // The draft is bound to the presentation that supplied the notes (the show's owner), not to
    // whichever tab happens to be active in the editor window.
    let uid = doc_uid;
    // Follow the slide and the view even while the pane is hidden: the Teleprompter overlay
    // stays active and must not keep the previous slide's scroll offset.
    let slide_id = doc.slides.get(slide).map(|s| s.id);
    let slide_instance = doc.slides.get(slide).map(|s| s.instance_id());
    // A new presentation can reuse the old slide id, and undo/new can reuse it within a deck.
    if rec.notes_edit.slide != slide_id || rec.notes_edit.doc != Some(uid) || rec.notes_edit.instance.is_some_and(|inst| Some(inst) != slide_instance)
    {
        match edit::flush(app, rec, slide) {
            Ok(()) => {
                rec.notes_edit.reset_in(uid, slide_id);
                rec.notes_edit.instance = slide_instance;
                rec.notes_scroll = 0.0;
                rec.teleprompter.rewind();
            }
            // A draft that cannot be written stays in the field (and says why) instead of being
            // dropped for the next slide's notes.
            Err(e) => app.set_status(e),
        }
    }
    if rect.height() < 1.0 || rec.view == ViewKind::Slide {
        // Leaving the pane must not lose an edit, and a script written on this slide is kept
        // for the next time the pane opens.
        if let Err(e) = edit::flush(app, rec, slide) {
            app.set_status(e);
        }
        return;
    }

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), Color32::from_rgb(26, 26, 30));
    painter.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, Color32::from_gray(58)), egui::StrokeKind::Inside);

    sizing::shortcuts(ui.ctx(), rec);
    let mut body_rect = sizing::header(ui, rec, rect);
    if body_rect.height() < 1.0 {
        return;
    }
    if let Some(error) = rec.notes_edit.error.clone() {
        let band_h = CONTROL.y.min(body_rect.height());
        let band = egui::Rect::from_min_max(body_rect.min, egui::pos2(body_rect.max.x, body_rect.min.y + band_h));
        let mut row = ui.new_child(UiBuilder::new().max_rect(band).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.visuals_mut().override_text_color = Some(Color32::from_rgb(240, 156, 120));
        row.label(RichText::new(format!("{}: {error}", tl!("Notes"))).size(12.0));
        if row.button(crate::tl!("Discard draft")).clicked() {
            rec.notes_edit.reset_in(uid, slide_id);
            rec.notes_edit.instance = slide_instance;
        }
        body_rect.min.y += band_h + 2.0;
        if body_rect.height() < 1.0 {
            return;
        }
    }
    let mut body = ui.new_child(UiBuilder::new().max_rect(body_rect));
    body.visuals_mut().override_text_color = Some(Color32::from_gray(224));
    // With the teleprompter overlay off, the pane's script is the visible one: it follows the
    // take's offset instead of its own scroll position.
    let following = rec.view == ViewKind::Teleprompter && !rec.teleprompter.overlay;
    let start = if following { rec.teleprompter.offset } else { rec.notes_scroll };
    rec.notes_scroll = scroll::pane(&mut body, start, body_rect, |ui| {
        edit::ui(app, ui, rec, doc, slide);
    });
    if following {
        // The pane hands back the offset it could actually show; the take's offset follows it, so
        // neither runs past the rendered script.
        rec.teleprompter.offset = rec.notes_scroll;
    }
}

/// A read-only script over the slide while a Teleprompter take is running. Drawn after the pane
/// so it cannot be hidden by the pane's background.
pub(super) fn overlay(ui: &mut Ui, rec: &mut RecordView, doc: &Presentation, show: &Show, layout: &RecordLayout) {
    if rec.view != ViewKind::Teleprompter || !rec.teleprompter.overlay || rec.status != super::RecordStatus::Recording {
        // Nothing is drawn, so no part of the slide is chrome: a stale rectangle would keep
        // swallowing clicks there.
        rec.overlay = None;
        return;
    }
    let rect = teleprompter::overlay_rect(layout);
    if rect.height() < 1.0 {
        rec.overlay = None;
        return;
    }
    rec.overlay = Some(rect);
    let slide = doc.slides.get(show.state.slide);
    let body = slide.map_or_else(deckcraft_model::text::TextBody::default, |s| s.notes.clone());
    display::overlay(ui, rect, &body, &mut rec.teleprompter, rec.notes_px);
}

/// Advance the script's scroll for this frame. The shell calls it after the top bar, so a
/// Record or Pause click takes effect on the same frame.
pub(super) fn tick(ctx: &egui::Context, rec: &mut RecordView) {
    teleprompter::tick(ctx, rec);
}

/// The editor's focus id, for the tests that check who owns the keyboard.
#[cfg(test)]
pub(super) fn editor_id_for_tests() -> egui::Id {
    edit::editor_id()
}

/// Whether the notes field owns this frame's Escape (including the frame egui leaves it on).
pub(super) fn owns_escape(ctx: &egui::Context) -> bool {
    edit::owns_escape(ctx)
}

/// Save an in-progress script edit before the Record view goes away. The draft stays and the
/// error is returned when the write fails, so a caller that must not save can refuse to go on.
pub(crate) fn flush(app: &mut SlideApp, rec: &mut RecordView, slide: usize) -> Result<(), String> {
    edit::flush(app, rec, slide)
}

/// The presentation that owns `rec`'s notes draft.
pub(crate) fn owner(app: &SlideApp, rec: &RecordView) -> Option<u64> {
    edit::owner(app, rec)
}

/// The notes-save failure currently shown in the Record view.
pub(super) fn error(rec: &RecordView) -> Option<&str> {
    edit::save_error(rec)
}

/// Whether `rec` holds a typed script owned by `uid` that the document does not have yet.
pub(crate) fn has_unsaved_for(rec: &RecordView, uid: u64, active: Option<u64>) -> bool {
    edit::has_unsaved_for(rec, uid, active)
}

/// Put a typed, unsaved draft on the open Record view for a test.
#[cfg(test)]
pub(crate) fn set_draft_for_tests(app: &mut SlideApp, doc: u64, slide: deckcraft_model::SlideId, text: &str) {
    let base = app
        .session
        .documents()
        .iter()
        .find(|candidate| candidate.uid == doc)
        .and_then(|candidate| candidate.doc.slides.iter().find(|candidate| candidate.id == slide))
        .map(|candidate| candidate.notes.clone())
        .unwrap_or_default();
    let Some(show) = app.show.as_mut() else { return };
    show.record_view.notes_edit.reset_in(doc, Some(slide));
    show.record_view.notes_edit.draft = Draft::new(&base);
    show.record_view.notes_edit.draft.text = text.into();
    show.record_view.notes_edit.draft.body = deckcraft_model::text::TextBody::from_text(text);
    show.record_view.notes_edit.draft.edited = true;
}

/// The notes pane's inner margin, shared by the header and the body.
const INSET: f32 = 12.0;

/// The body rect under the header, inside the pane's padding.
fn body_rect(rect: egui::Rect, header_height: f32) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(rect.min.x + INSET, rect.min.y + header_height + 2.0), egui::pos2(rect.max.x - INSET, rect.max.y - 8.0))
}

/// Size of the little resize handle widgets, used by the header layout.
const CONTROL: egui::Vec2 = vec2(22.0, 20.0);

#[cfg(test)]
mod tests;
