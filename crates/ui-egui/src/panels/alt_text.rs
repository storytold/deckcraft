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
fn selected(app: &SlideApp) -> Option<(u64, u32, deckcraft_engine::Target, usize)> {
    let st = app.session.active()?;
    let id = st.selected_shapes().first()?.id.0;
    Some((st.uid, id, st.selection.target, st.selection.slide))
}

/// A hashable identity for the shape tree: the editor id changes with the object it edits, so
/// Undo in one description can never restore another object's text.
fn target_key(target: deckcraft_engine::Target) -> (u8, usize, usize) {
    match target {
        deckcraft_engine::Target::Slides => (0, 0, 0),
        deckcraft_engine::Target::Master { master } => (1, master, 0),
        deckcraft_engine::Target::Layout { master, layout } => (2, master, layout),
        deckcraft_engine::Target::Handout => (3, 0, 0),
        deckcraft_engine::Target::NotesMaster => (4, 0, 0),
    }
}

/// The editor id of the description field for one object. Each object has its own editor state,
/// so the field's undo history cannot bring back the description of the object selected before
/// it.
pub(crate) fn description_field_id(uid: u64, shape: u32, target: deckcraft_engine::Target, slide: usize) -> egui::Id {
    egui::Id::unique(("alt_text_description", uid, shape, target_key(target), slide))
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
    {
        let doc = &app.session.documents()[target_idx];
        let sel = deckcraft_engine::Selection { target: draft.target, slide: draft.slide, ..Default::default() };
        let Some(sh) = deckcraft_model::find_shape(deckcraft_engine::shapes_of(&doc.doc, &sel), shape) else {
            app.ui.alt_text_draft = None;
            return;
        };
        // Only a draft typed over the description the document still holds is written: an undo or
        // another edit wins, and a draft equal to the document's text is nothing to write.
        if sh.descr != draft.base || draft.text == draft.base {
            app.ui.alt_text_draft = None;
            return;
        }
    }
    app.ui.alt_text_draft = None;
    let active_before = app.session.active_index();
    if active_before != Some(target_idx) {
        app.session.set_active(target_idx);
    }
    // The command targets the recorded shape tree explicitly, so the user's selection (and the
    // selection Undo restores) is never replaced by the object being flushed.
    let result = app
        .session
        .execute(
            "shape.altText",
            &json!({
                "text": draft.text,
                "ids": [draft.shape],
                "target": draft.target,
                "slide": draft.slide,
            }),
        )
        .map(|_| ())
        .map_err(|e| e.to_string());
    if active_before != Some(target_idx)
        && let Some(i) = active_before
    {
        app.session.set_active(i);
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
        (Some(d), Some((uid, id, target, slide))) => d.uid == uid && d.shape == id && d.target == target && d.slide == slide,
        _ => false,
    };
    if !keeps {
        flush(app);
    }
    let Some(st) = app.session.active() else { return };
    let (uid, target, slide) = (st.uid, st.selection.target, st.selection.slide);
    let Some(sh) = st.selected_shapes().first().map(|s| (*s).clone()) else {
        ui.label(egui::RichText::new("Select an object to describe it.").color(t.text_dim));
        return;
    };
    let what = if sh.is_cameo() { "camera" } else { "object" };
    ui.label(format!("How would you describe this {what} and its context to someone who is blind or has low vision?"));
    ui.add_space(4.0);

    // The field keeps what is typed while the document still holds the text it started from, as
    // the Format Shape pane's does; an undo or another edit replaces the draft.
    let stored = app
        .ui
        .alt_text_draft
        .as_ref()
        .filter(|d| d.uid == uid && d.shape == sh.id.0 && d.target == target && d.slide == slide)
        .map(|d| (d.base.clone(), d.text.clone()));
    let mut draft = text_draft(stored, &sh.descr);
    let l = ui.label(egui::RichText::new("Description").color(t.text_dim));
    // Each object gets its own editor state, so the field's undo history cannot bring back the
    // description of the object that was selected before it.
    let field_id = description_field_id(uid, sh.id.0, target, slide);
    let r = ui
        .add_enabled(
            !sh.decorative,
            egui::TextEdit::multiline(&mut draft).id(field_id).hint_text("Alt text").desired_rows(5).desired_width(f32::INFINITY),
        )
        .labelled_by(l.id);
    let text_commit = r.lost_focus() && draft != sh.descr;
    app.ui.alt_text_draft = Some(AltTextDraft { uid, shape: sh.id.0, target, slide, base: sh.descr.clone(), text: draft.clone() });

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
