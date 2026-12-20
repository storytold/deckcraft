//! The Alt Text pane: a typed description is committed when the pane stops drawing, and a
//! save writes the description the pane holds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui_kittest::Harness;
use serde_json::json;

use crate::state::{AltTextDraft, AltTextTree};
use crate::{Services, SlideApp};

/// A slide with one selected Cameo and the Alt Text pane open.
fn pane() -> (Harness<'static, SlideApp>, ShapeId) {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    h.state_mut().ui.pane = Some("altText".into());
    h.run_steps(3);
    (h, ShapeId(u32::try_from(id).unwrap()))
}

fn descr(h: &Harness<'_, SlideApp>, id: ShapeId) -> String {
    h.state().session.active().unwrap().shape(id).unwrap().descr.clone()
}

#[test]
fn a_pane_that_is_not_drawn_commits_its_draft() {
    let (mut h, id) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    // The user typed a description; the pane still holds it and the document does not.
    h.state_mut().ui.alt_text_draft = Some(AltTextDraft {
        uid,
        shape: id.0,
        target: AltTextTree::Slides,
        slide: h.state().session.active().unwrap().doc.slides.first().map(|sl| sl.id),
        base: original.clone(),
        text: "A webcam view of the speaker".into(),
    });
    assert_eq!(descr(&h, id), original);
    // The pane stops drawing: the frame commits what it held.
    h.state_mut().ui.pane = None;
    h.run_steps(3);
    assert_eq!(descr(&h, id), "A webcam view of the speaker", "closing the pane keeps what was typed");
    assert!(h.state().ui.alt_text_draft.is_none());
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(descr(&h, id), original, "and the commit is one undo step");
}

#[test]
fn a_save_writes_the_description_the_pane_holds() {
    let (mut h, id) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    h.state_mut().ui.alt_text_draft = Some(AltTextDraft {
        uid,
        shape: id.0,
        target: AltTextTree::Slides,
        slide: h.state().session.active().unwrap().doc.slides.first().map(|sl| sl.id),
        base: original.clone(),
        text: "Kept on save".into(),
    });
    // The save snapshots the document, so the draft must be written before it.
    h.state_mut().save();
    assert_eq!(descr(&h, id), "Kept on save", "the save writes what the pane holds");
}

/// Save All flushes a typed Alt Text draft before collecting dirty documents, so a clean
/// document whose only change is the draft is included in the save.
#[test]
fn save_all_writes_the_description_the_pane_holds() {
    let (mut h, id) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    {
        let st = h.state_mut().session.active_mut().unwrap();
        st.saved_doc = st.doc.clone();
    }
    assert!(!h.state().session.active().unwrap().is_dirty(), "the document itself is clean");
    h.state_mut().ui.alt_text_draft = Some(AltTextDraft {
        uid,
        shape: id.0,
        target: AltTextTree::Slides,
        slide: h.state().session.active().unwrap().doc.slides.first().map(|sl| sl.id),
        base: original.clone(),
        text: "Kept by Save All".into(),
    });
    let _ = h.state_mut().save_all();
    assert_eq!(descr(&h, id), "Kept by Save All", "Save All writes the draft it holds");
    assert!(h.state().ui.alt_text_draft.is_none());
}

/// A draft typed for a master or layout object commits to that tree, not only to slides, and
/// puts the previous selection back afterwards.
#[test]
fn a_master_or_layout_alt_text_draft_is_committed_to_its_own_tree() {
    for layout in [false, true] {
        let mut s = Session::with_new();
        let view = if layout { json!({"master": 0, "layout": 0}) } else { json!({"master": 0}) };
        s.execute("view.slideMaster", &view).unwrap();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 120, 60], "text": "M"})).unwrap()["id"].as_u64().unwrap();
        let shape_id = u32::try_from(id).unwrap();
        let shape = ShapeId(shape_id);
        let uid = s.active().unwrap().uid;
        let base = if layout {
            let shapes = &s.active().unwrap().doc.masters[0].layouts[0].shapes;
            deckcraft_model::find_shape(shapes, shape).map(|sh| sh.descr.clone()).unwrap_or_default()
        } else {
            let shapes = &s.active().unwrap().doc.masters[0].shapes;
            deckcraft_model::find_shape(shapes, shape).map(|sh| sh.descr.clone()).unwrap_or_default()
        };
        let selection = s.active().unwrap().selection.clone();
        let target = s.active().unwrap().selection.target;
        let tree = super::alt_text::tree_of(&s.active().unwrap().doc, target).unwrap();
        let mut app = crate::test_harness::test_app(s, Services::default());
        app.ui.alt_text_draft = Some(AltTextDraft { uid, shape: shape_id, target: tree, slide: None, base, text: "Master note".into() });
        super::alt_text::flush(&mut app);
        let st = app.session.active().unwrap();
        let found = if layout {
            deckcraft_model::find_shape(&st.doc.masters[0].layouts[0].shapes, shape).unwrap().descr.clone()
        } else {
            deckcraft_model::find_shape(&st.doc.masters[0].shapes, shape).unwrap().descr.clone()
        };
        assert_eq!(found, "Master note", "layout={layout}");
        assert_eq!(st.selection, selection, "selection restored after the commit (layout={layout})");
    }
}

/// A master and layout may share a shape id; a draft typed in the layout must update only the
/// layout's object, never the master with the same id.
#[test]
fn a_shared_shape_id_commits_only_to_the_drafts_tree() {
    let mut s = Session::with_new();
    s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 120, 60], "text": "M"})).unwrap()["id"].as_u64().unwrap();
    let shape = ShapeId(u32::try_from(id).unwrap());
    let shared = deckcraft_model::find_shape(&s.active().unwrap().doc.masters[0].shapes, shape).unwrap().clone();
    {
        let st = s.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        Arc::make_mut(&mut doc.masters[0]).layouts[0].shapes.push(shared);
    }
    let uid = s.active().unwrap().uid;
    let master = s.active().unwrap().doc.masters[0].id;
    let layout = s.active().unwrap().doc.masters[0].layouts[0].id;
    let mut app = crate::test_harness::test_app(s, Services::default());
    app.session.active_mut().unwrap().selection.target = crate::Target::Layout { master: 0, layout: 0 };
    app.ui.alt_text_draft = Some(AltTextDraft {
        uid,
        shape: shape.0,
        target: AltTextTree::Layout { master, layout },
        slide: None,
        base: String::new(),
        text: "Layout note".into(),
    });
    super::alt_text::flush(&mut app);
    let st = app.session.active().unwrap();
    let layout = deckcraft_model::find_shape(&st.doc.masters[0].layouts[0].shapes, shape).unwrap().descr.clone();
    let master = deckcraft_model::find_shape(&st.doc.masters[0].shapes, shape).unwrap().descr.clone();
    assert_eq!(layout, "Layout note", "the draft commits to its layout tree");
    assert!(master.is_empty(), "the master object with the same id is untouched: {master:?}");
}

/// A draft typed in one layout follows its stable id: deleting an earlier unused layout shifts
/// the indices, but the commit still lands in the originating layout and not its neighbour that
/// shares the same shape id and starting description.
#[test]
fn a_layout_draft_survives_another_layouts_deletion() {
    let mut s = Session::with_new();
    // Drop the title slide so the first layout is unused and can be deleted.
    s.edit(|doc, _| {
        doc.slides.clear();
        Ok(())
    })
    .unwrap();
    let shape = ShapeId(9001);
    let original = s.active().unwrap().doc.clone();
    let master_id = original.masters[0].id;
    let first = original.masters[0].layouts[1].id;
    let neighbour = original.masters[0].layouts[2].id;
    // Both layouts carry the same shape id and the same base description: only the stable tree
    // identity tells them apart after the earlier layout is removed.
    let shared = deckcraft_model::Shape { id: shape, descr: "Original".into(), ..Default::default() };
    {
        let st = s.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let master = Arc::make_mut(&mut doc.masters[0]);
        master.layouts[1].shapes.push(shared.clone());
        master.layouts[2].shapes.push(shared);
    }
    let uid = s.active().unwrap().uid;
    let mut app = crate::test_harness::test_app(s, Services::default());
    app.ui.alt_text_draft = Some(AltTextDraft {
        uid,
        shape: shape.0,
        target: AltTextTree::Layout { master: master_id, layout: first },
        slide: None,
        base: "Original".into(),
        text: "First layout note".into(),
    });
    // Deleting layout 0 shifts the original layout 1 to index 0 and its neighbour to index 1.
    app.session.execute("master.deleteLayout", &json!({"master": 0, "layout": 0})).unwrap();
    super::alt_text::flush(&mut app);
    let doc = app.session.active().unwrap().doc.clone();
    let found: Vec<String> =
        doc.masters[0].layouts.iter().filter_map(|l| deckcraft_model::find_shape(&l.shapes, shape).map(|sh| sh.descr.clone())).collect();
    assert_eq!(found, vec!["First layout note".to_string(), "Original".to_string()], "only the originating layout changes");
    assert_eq!(doc.masters[0].layouts[0].id, first, "the originating layout is still the first one");
    assert_eq!(doc.masters[0].layouts[1].id, neighbour, "the shared-id neighbour keeps its description");
}
