//! Alt Text pane (Camera Format ▸ Accessibility): the description a screen reader reads for the
//! selected object, and whether it is decorative. Edits go through `shape.altText`, so each commit
//! is one undo step and the description is written to `p:cNvPr@descr` on save.

use egui::Ui;
use serde_json::json;

use crate::SlideApp;
use crate::state::{AltTextDraft, AltTextTree};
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

/// The stable tree identity of the current selection, or `None` when the target names no tree.
pub(crate) fn tree_of(doc: &deckcraft_model::Presentation, target: crate::Target) -> Option<AltTextTree> {
    match target {
        crate::Target::Slides => Some(AltTextTree::Slides),
        crate::Target::Master { master } => doc.masters.get(master).map(|m| AltTextTree::Master(m.id)),
        crate::Target::Layout { master, layout } => {
            let master = doc.masters.get(master)?;
            let layout = master.layouts.get(layout)?;
            Some(AltTextTree::Layout { master: master.id, layout: layout.id })
        }
        crate::Target::Handout => Some(AltTextTree::Handout),
        crate::Target::NotesMaster => Some(AltTextTree::NotesMaster),
    }
}

/// The object the pane would describe now, if the selection has one, and the stable tree it is in.
fn selected(app: &SlideApp) -> Option<(u64, u32, AltTextTree)> {
    let st = app.session.active()?;
    let id = st.selected_shapes().first()?.id.0;
    Some((st.uid, id, tree_of(&st.doc, st.selection.target)?))
}

/// The tree and place an object lives in, resolved by stable master/layout ids inside the tree the
/// draft was typed in, so a master and a layout that share a shape id cannot stand in for each
/// other and deleting another tree cannot shift the draft onto a different one.
fn locate<'a>(
    doc: &'a deckcraft_model::Presentation,
    id: deckcraft_model::ShapeId,
    tree: AltTextTree,
    slide: Option<deckcraft_model::SlideId>,
) -> Option<(&'a deckcraft_model::Shape, crate::Target, Option<usize>)> {
    match tree {
        AltTextTree::Slides => {
            if let Some(slide_id) = slide {
                let i = doc.slides.iter().position(|s| s.id == slide_id)?;
                let sh = deckcraft_model::find_shape(&doc.slides[i].shapes, id)?;
                return Some((sh, crate::Target::Slides, Some(i)));
            }
            for (i, sl) in doc.slides.iter().enumerate() {
                if let Some(sh) = deckcraft_model::find_shape(&sl.shapes, id) {
                    return Some((sh, crate::Target::Slides, Some(i)));
                }
            }
            None
        }
        AltTextTree::Master(master) => {
            let mi = doc.masters.iter().position(|m| m.id == master)?;
            let sh = deckcraft_model::find_shape(&doc.masters[mi].shapes, id)?;
            Some((sh, crate::Target::Master { master: mi }, None))
        }
        AltTextTree::Layout { master, layout } => {
            let mi = doc.masters.iter().position(|m| m.id == master)?;
            let li = doc.masters[mi].layouts.iter().position(|l| l.id == layout)?;
            let sh = deckcraft_model::find_shape(&doc.masters[mi].layouts[li].shapes, id)?;
            Some((sh, crate::Target::Layout { master: mi, layout: li }, None))
        }
        AltTextTree::Handout => {
            let sh = deckcraft_model::find_shape(&doc.handout_master.as_ref()?.shapes, id)?;
            Some((sh, crate::Target::Handout, None))
        }
        AltTextTree::NotesMaster => {
            let sh = deckcraft_model::find_shape(&doc.notes_master.as_ref()?.shapes, id)?;
            Some((sh, crate::Target::NotesMaster, None))
        }
    }
}

/// Commit a description the pane holds but the document does not, when the pane is closing, a
/// command is about to move its object, or another object takes over. The field cannot report
/// `lost_focus` once it is no longer drawn, so without this a typed description would be dropped.
pub(crate) fn flush(app: &mut SlideApp) {
    let Some(draft) = app.ui.alt_text_draft.take() else { return };
    let id = deckcraft_model::ShapeId(draft.shape);
    // The draft belongs to the document it was typed for. Another document becoming active, or
    // the user moving to another object, must not discard it or write it into the wrong
    // presentation: resolve the owning document among the open ones and find the object in the
    // tree that owns it (slides, masters, layouts or the handout/notes master).
    let Some(owner_idx) = app.session.documents().iter().position(|d| d.uid == draft.uid) else { return };
    let Some((current, target, slide_idx)) = locate(&app.session.documents()[owner_idx].doc, id, draft.target, draft.slide) else {
        return;
    };
    // Only a draft typed over the description the document still holds is written: an undo or
    // another edit wins, and a draft equal to the document's text is nothing to write.
    if current.descr != draft.base || draft.text == draft.base {
        return;
    }
    let previous_active = app.session.active_index();
    let owner_selection = app.session.documents()[owner_idx].selection.clone();
    if previous_active != Some(owner_idx) {
        app.session.set_active(owner_idx);
    }
    if let Some(st) = app.session.active_mut() {
        st.selection.target = target;
        if let Some(slide) = slide_idx {
            st.selection.slide = slide;
        }
        st.selection.shapes = vec![id];
        st.selection.text = None;
        st.selection.cells = None;
    }
    run(app, "shape.altText", json!({ "text": draft.text, "ids": [draft.shape] }));
    if let Some(st) = app.session.active_mut() {
        st.selection = owner_selection;
    }
    if let Some(prev) = previous_active.filter(|p| *p != owner_idx && *p < app.session.documents().len()) {
        app.session.set_active(prev);
    }
}

pub(super) fn alt_text(app: &mut SlideApp, ui: &mut Ui) {
    app.ui.alt_text_shown = true;
    let t = Tokens::get(ui.ctx());
    // The draft belongs to the object it was typed for: another selection commits it first.
    let keeps = match (&app.ui.alt_text_draft, selected(app)) {
        (Some(d), Some((uid, id, tree))) => d.uid == uid && d.shape == id && d.target == tree,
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
    let Some(tree) = tree_of(&st.doc, st.selection.target) else { return };
    let what = if sh.is_cameo() { "camera" } else { "object" };
    ui.label(format!("How would you describe this {what} and its context to someone who is blind or has low vision?"));
    ui.add_space(4.0);

    // The field keeps what is typed while the document still holds the text it started from, as
    // the Format Shape pane's does; an undo or another edit replaces the draft.
    let slide = if tree == AltTextTree::Slides { st.doc.slides.get(st.selection.slide).map(|sl| sl.id) } else { None };
    let stored =
        app.ui.alt_text_draft.as_ref().filter(|d| d.uid == uid && d.shape == sh.id.0 && d.target == tree).map(|d| (d.base.clone(), d.text.clone()));
    let mut draft = text_draft(stored, &sh.descr);
    let l = ui.label(egui::RichText::new("Description").color(t.text_dim));
    let r = ui
        .add_enabled(!sh.decorative, egui::TextEdit::multiline(&mut draft).hint_text("Alt text").desired_rows(5).desired_width(f32::INFINITY))
        .labelled_by(l.id);
    let text_commit = r.lost_focus() && draft != sh.descr;
    app.ui.alt_text_draft = Some(AltTextDraft { uid, shape: sh.id.0, target: tree, slide, base: sh.descr.clone(), text: draft.clone() });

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
