//! Alt Text pane (Camera Format ▸ Accessibility): the description a screen reader reads for the
//! selected object, and whether it is decorative. Edits go through `shape.altText`, so each commit
//! is one undo step and the description is written to `p:cNvPr@descr` on save.

use egui::Ui;
use serde_json::json;

use crate::SlideApp;
use crate::state::{AltTextDraft, FilePlace};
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
fn selected(app: &SlideApp) -> Option<(u64, u32, FilePlace)> {
    let st = app.session.active()?;
    let id = st.selected_shapes().first()?.id.0;
    let place = match app.capture_file_target() {
        crate::FileTarget::Document { doc, place } if doc == st.uid => place,
        _ => FilePlace::Unspecified,
    };
    Some((st.uid, id, place))
}

fn shape_at_place(doc: &deckcraft_model::Presentation, place: FilePlace, id: deckcraft_model::ShapeId) -> Option<deckcraft_model::Shape> {
    match place {
        FilePlace::Slide(slide_id) => doc.slide_index(slide_id).and_then(|i| doc.slides.get(i)).and_then(|slide| slide.shape(id)).cloned(),
        FilePlace::Master(master_id) => {
            doc.masters.iter().find(|master| master.id == master_id).and_then(|master| deckcraft_model::find_shape(&master.shapes, id)).cloned()
        }
        FilePlace::Layout { master, layout } => doc
            .masters
            .iter()
            .find(|m| m.id == master)
            .and_then(|m| m.layouts.iter().find(|l| l.id == layout))
            .and_then(|l| deckcraft_model::find_shape(&l.shapes, id))
            .cloned(),
        FilePlace::NotesPage(target) => deckcraft_engine::master_page(doc, target)
            .and_then(|page| page.masters.first().and_then(|m| deckcraft_model::find_shape(&m.shapes, id)).cloned()),
        FilePlace::Unspecified => None,
    }
}

/// Commit a description the pane holds but the document does not, when the pane is closing, a
/// command is about to move its object, or another object takes over. The field cannot report
/// `lost_focus` once it is no longer drawn, so without this a typed description would be dropped.
fn shape_addr_at_place(doc: &deckcraft_model::Presentation, place: FilePlace, id: deckcraft_model::ShapeId) -> Option<usize> {
    let shape = match place {
        FilePlace::Slide(slide_id) => doc.slide_index(slide_id).and_then(|i| doc.slides.get(i)).and_then(|slide| slide.shape(id)),
        FilePlace::Master(master_id) => {
            doc.masters.iter().find(|master| master.id == master_id).and_then(|master| deckcraft_model::find_shape(&master.shapes, id))
        }
        FilePlace::Layout { master, layout } => doc
            .masters
            .iter()
            .find(|m| m.id == master)
            .and_then(|m| m.layouts.iter().find(|l| l.id == layout))
            .and_then(|l| deckcraft_model::find_shape(&l.shapes, id)),
        FilePlace::NotesPage(_) => None,
        FilePlace::Unspecified => None,
    }?;
    Some(shape as *const deckcraft_model::Shape as usize)
}

pub(crate) fn flush(app: &mut SlideApp) {
    let Some(draft) = app.ui.alt_text_draft.clone() else { return };
    let id = deckcraft_model::ShapeId(draft.shape);
    let target = app.session.documents().iter().find(|doc| doc.uid == draft.uid).and_then(|doc| {
        if draft.addr != 0 && shape_addr_at_place(&doc.doc, draft.place, id) != Some(draft.addr) {
            return None;
        }
        let shape = shape_at_place(&doc.doc, draft.place, id)?;
        // Only a draft typed over the description the document still holds is written: an undo
        // or another edit wins, and a draft equal to the document's text is nothing to write.
        if shape.descr != draft.base || draft.text == draft.base {
            return None;
        }
        Some((doc.uid, draft.place))
    });
    app.ui.alt_text_draft = None;
    let Some((owner, place)) = target else { return };
    let target = crate::FileTarget::Document { doc: owner, place };
    let _ = app.execute_on_target(&target, "Alt Text", "shape.altText", &json!({ "text": draft.text, "ids": [draft.shape] }));
}

pub(super) fn alt_text(app: &mut SlideApp, ui: &mut Ui) {
    app.ui.alt_text_shown = true;
    let t = Tokens::get(ui.ctx());
    // The draft belongs to the object it was typed for: another selection commits it first.
    let keeps = match (&app.ui.alt_text_draft, selected(app)) {
        (Some(d), Some((uid, id, place))) => {
            let addr = app
                .session
                .active()
                .and_then(|st| (st.uid == uid).then(|| shape_addr_at_place(&st.doc, place, deckcraft_model::ShapeId(id))).flatten());
            d.uid == uid && d.shape == id && d.place == place && (d.addr == 0 || addr == Some(d.addr))
        }
        _ => false,
    };
    if !keeps {
        flush(app);
    }
    let Some(st) = app.session.active() else { return };
    let uid = st.uid;
    let place = selected(app).map_or(FilePlace::Unspecified, |(_, _, place)| place);
    let Some(sh) = st.selected_shapes().first().map(|s| (*s).clone()) else {
        ui.label(egui::RichText::new("Select an object to describe it.").color(t.text_dim));
        return;
    };
    let what = if sh.is_cameo() { "camera" } else { "object" };
    ui.label(format!("How would you describe this {what} and its context to someone who is blind or has low vision?"));
    ui.add_space(4.0);

    // The field keeps what is typed while the document still holds the text it started from, as
    // the Format Shape pane's does; an undo or another edit replaces the draft.
    let shape_addr = shape_addr_at_place(&st.doc, place, sh.id);
    let stored = app
        .ui
        .alt_text_draft
        .as_ref()
        .filter(|d| d.uid == uid && d.shape == sh.id.0 && d.place == place && (d.addr == 0 || Some(d.addr) == shape_addr))
        .map(|d| (d.base.clone(), d.text.clone()));
    let mut draft = text_draft(stored, &sh.descr);
    let l = ui.label(egui::RichText::new("Description").color(t.text_dim));
    let r = ui
        .add_enabled(!sh.decorative, egui::TextEdit::multiline(&mut draft).hint_text("Alt text").desired_rows(5).desired_width(f32::INFINITY))
        .labelled_by(l.id);
    let text_commit = r.lost_focus() && draft != sh.descr;
    app.ui.alt_text_draft =
        Some(AltTextDraft { uid, shape: sh.id.0, place, addr: shape_addr.unwrap_or(0), base: sh.descr.clone(), text: draft.clone() });

    ui.add_space(6.0);
    let mut deco = sh.decorative;
    let toggled = ui.checkbox(&mut deco, "Mark as decorative").changed();
    // One command carries the typed description and the flag: the click that takes the field's
    // focus must not spend two undo steps.
    if toggled {
        run(app, "shape.altText", json!({ "text": draft, "decorative": deco, "ids": [sh.id.0] }));
        app.ui.alt_text_draft = None;
    } else if text_commit {
        run(app, "shape.altText", json!({ "text": draft, "ids": [sh.id.0] }));
        app.ui.alt_text_draft = None;
    }
    if sh.decorative || toggled && deco {
        ui.label(egui::RichText::new("A decorative object needs no description: screen readers skip it.").color(t.text_dim));
    }
}
