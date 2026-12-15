//! Alt Text pane (Camera Format ▸ Accessibility): the description a screen reader reads for the
//! selected object, and whether it is decorative. Edits go through `shape.altText`, so each commit
//! is one undo step and the description is written to `p:cNvPr@descr` on save.

use egui::Ui;
use serde_json::json;

use crate::SlideApp;
use crate::state::AltTextDraft;
use crate::theme::Tokens;

use super::run;

/// The text the field shows: what was typed while the document still holds the description the
/// draft started from, otherwise the description the document holds.
fn text_draft(stored: Option<(String, String)>, descr: &str) -> String {
    match stored {
        Some((base, text)) if base == descr => text,
        _ => descr.to_string(),
    }
}

/// The object the pane would describe now, if the selection has one.
fn selected(app: &SlideApp) -> Option<(u64, u32)> {
    let st = app.session.active()?;
    let id = st.selected_shapes().first()?.id.0;
    Some((st.uid, id))
}

/// Commit a description the pane holds but the document does not, when the pane is closing, a
/// command is about to move its object, or another object takes over. The field cannot report
/// `lost_focus` once it is no longer drawn, so without this a typed description would be dropped.
pub(crate) fn flush(app: &mut SlideApp) {
    let Some(draft) = app.ui.alt_text_draft.clone() else { return };
    let shape = deckcraft_model::ShapeId(draft.shape);
    let Some(target_idx) = app.session.documents().iter().position(|d| d.uid == draft.uid) else {
        app.ui.alt_text_draft = None;
        return;
    };
    let slide = {
        let doc = &app.session.documents()[target_idx];
        let Some(sh) = doc.doc.slides.iter().find_map(|sl| sl.shape(shape)) else {
            app.ui.alt_text_draft = None;
            return;
        };
        // Only a draft typed over the description the document still holds is written: an undo or
        // another edit wins, and a draft equal to the document's text is nothing to write.
        if sh.descr != draft.base || draft.text == draft.base {
            app.ui.alt_text_draft = None;
            return;
        }
        doc.doc.slides.iter().position(|sl| sl.shape(shape).is_some())
    };
    let Some(slide) = slide else {
        app.ui.alt_text_draft = None;
        return;
    };
    app.ui.alt_text_draft = None;
    let active_before = app.session.active_index();
    let active_selection = active_before.and_then(|i| app.session.documents().get(i).map(|d| d.selection.clone()));
    let target_selection = app.session.documents()[target_idx].selection.clone();
    if active_before != Some(target_idx) {
        app.session.set_active(target_idx);
    }
    if let Some(doc) = app.session.active_mut() {
        doc.selection.slide = slide;
        doc.selection.target = deckcraft_engine::Target::Slides;
        doc.selection.shapes = vec![shape];
    }
    let result = app
        .session
        .execute("shape.altText", &json!({ "text": draft.text, "ids": [draft.shape] }))
        .map(|_| ())
        .map_err(|e| e.to_string());
    if let Some(doc) = app.session.active_mut() {
        doc.selection = target_selection;
    }
    if active_before != Some(target_idx)
        && let Some(i) = active_before
    {
        app.session.set_active(i);
    }
    if active_before == Some(target_idx)
        && let Some(sel) = active_selection
        && let Some(doc) = app.session.active_mut()
    {
        doc.selection = sel;
    }
    if let Err(e) = result {
        app.set_status(e);
    }
}

pub(super) fn alt_text(app: &mut SlideApp, ui: &mut Ui) {
    app.ui.alt_text_shown = true;
    let t = Tokens::get(ui.ctx());
    // The draft belongs to the object it was typed for: another selection commits it first.
    let keeps = match (&app.ui.alt_text_draft, selected(app)) {
        (Some(d), Some((uid, id))) => d.uid == uid && d.shape == id,
        _ => false,
    };
    if !keeps {
        flush(app);
    }
    let Some(st) = app.session.active() else { return };
    let uid = st.uid;
    let Some(sh) = st.selected_shapes().first().map(|s| (*s).clone()) else {
        ui.label(egui::RichText::new("Select an object to describe it.").color(t.text_dim));
        return;
    };
    let what = if sh.is_cameo() { "camera" } else { "object" };
    ui.label(format!("How would you describe this {what} and its context to someone who is blind or has low vision?"));
    ui.add_space(4.0);

    // The field keeps what is typed while the document still holds the text it started from, as
    // the Format Shape pane's does; an undo or another edit replaces the draft.
    let stored = app.ui.alt_text_draft.as_ref().filter(|d| d.uid == uid && d.shape == sh.id.0).map(|d| (d.base.clone(), d.text.clone()));
    let mut draft = text_draft(stored, &sh.descr);
    let l = ui.label(egui::RichText::new("Description").color(t.text_dim));
    let r = ui
        .add_enabled(!sh.decorative, egui::TextEdit::multiline(&mut draft).hint_text("Alt text").desired_rows(5).desired_width(f32::INFINITY))
        .labelled_by(l.id);
    let text_commit = r.lost_focus() && draft != sh.descr;
    app.ui.alt_text_draft = Some(AltTextDraft { uid, shape: sh.id.0, base: sh.descr.clone(), text: draft.clone() });

    ui.add_space(6.0);
    let mut deco = sh.decorative;
    let toggled = ui.checkbox(&mut deco, "Mark as decorative").changed();
    // One command carries the typed description and the flag: the click that takes the field's
    // focus must not spend two undo steps.
    if toggled {
        run(app, "shape.altText", json!({ "text": draft, "decorative": deco, "ids": [sh.id.0] }));
    } else if text_commit {
        run(app, "shape.altText", json!({ "text": draft, "ids": [sh.id.0] }));
    }
    if sh.decorative || toggled && deco {
        ui.label(egui::RichText::new("A decorative object needs no description: screen readers skip it.").color(t.text_dim));
    }
}
