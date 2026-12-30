//! The Alt Text pane: a typed description is committed when the pane stops drawing, and a
//! save writes the description the pane holds.

use std::sync::Arc;

use craft::host::ScriptedFiles;
use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui_kittest::Harness;
use serde_json::json;

use crate::state::{AltTextDraft, FilePlace};
use crate::{Services, SlideApp};

/// A slide with one selected Cameo and the Alt Text pane open.
fn pane() -> (Harness<'static, SlideApp>, ShapeId, Arc<ScriptedFiles>) {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let files = Arc::new(ScriptedFiles::new());
    let installed = files.clone();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), move |platform| {
        platform.host = platform.host.with_files(installed);
    });
    h.state_mut().ui.pane = Some("altText".into());
    h.run_steps(3);
    (h, ShapeId(u32::try_from(id).unwrap()), files)
}

fn descr(h: &Harness<'_, SlideApp>, id: ShapeId) -> String {
    h.state().session.active().unwrap().shape(id).unwrap().descr.clone()
}

#[test]
fn a_pane_that_is_not_drawn_commits_its_draft() {
    let (mut h, id, _) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    // The user typed a description; the pane still holds it and the document does not.
    let place = FilePlace::Slide(h.state().session.active().unwrap().current_slide().unwrap().id);
    h.state_mut().ui.alt_text_draft =
        Some(AltTextDraft { uid, shape: id.0, place, base: original.clone(), text: "A webcam view of the speaker".into() });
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
    let (mut h, id, files) = pane();
    let original = descr(&h, id);
    let uid = h.state().session.active().unwrap().uid;
    let place = FilePlace::Slide(h.state().session.active().unwrap().current_slide().unwrap().id);
    h.state_mut().session.active_mut().unwrap().path = Some("/deckcraft-tests/alt-text.deckcraft".into());
    h.state_mut().ui.alt_text_draft = Some(AltTextDraft { uid, shape: id.0, place, base: original.clone(), text: "Kept on save".into() });
    // The save snapshots the document, so the draft must be written before it.
    h.state_mut().save();
    assert_eq!(descr(&h, id), "Kept on save", "the save writes what the pane holds");
    let bytes = files.file(std::path::Path::new("/deckcraft-tests/alt-text.deckcraft")).expect("the saved document");
    let saved = deckcraft_engine::cmd::file::loaded_file("alt-text.deckcraft", &bytes).expect("load saved").doc;
    assert_eq!(saved.slides[0].shape(id).expect("shape").descr, "Kept on save", "the saved snapshot holds the typed description");
}
