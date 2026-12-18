//! A rename form in Slide Master view renames what was chosen when it opened, whatever is chosen or
//! edited when it is accepted, and nothing once that is gone, undone or another presentation is shown;
//! it keeps no presentation of its own.

use deckcraft_engine::Session;
use egui_kittest::Harness;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("view.slideMaster", &json!({"master": 0, "layout": 0})).unwrap();
    let mut h = crate::test_harness::harness(s, Services::default());
    h.run_steps(4);
    h
}

/// The master's name and its layouts'.
fn names(h: &Harness<'_, SlideApp>) -> (String, Vec<String>) {
    let master = &h.state().session.active().unwrap().doc.masters[0];
    (master.name.clone(), master.layouts.iter().map(|l| l.name.clone()).collect())
}

/// Opens Rename on what is chosen, types `name`, runs the `meanwhile` commands, then accepts.
fn rename(h: &mut Harness<'_, SlideApp>, name: &str, meanwhile: &[(&str, serde_json::Value)]) {
    h.state_mut().run("app.dialog", json!({"id": "renameLayout"})).unwrap();
    h.run_steps(2);
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "name", "value": name})).unwrap().unwrap();
    for (command, params) in meanwhile {
        h.state_mut().run(command, params.clone()).unwrap();
    }
    super::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    for _ in 0..8 {
        h.run_steps(1);
        if !super::open_keys(&h.ctx).iter().any(|key| key == "renameLayout") {
            break;
        }
    }
}

#[test]
fn a_rename_form_renames_what_was_chosen_when_it_opened() {
    let mut h = harness();
    let (master, layouts) = names(&h);
    // Rename Layout, the master chosen before it is accepted: the layout takes the name.
    rename(&mut h, "Revised layout", &[("view.slideMaster", json!({"master": 0}))]);
    let (now, renamed) = names(&h);
    assert_eq!(now, master);
    assert_eq!(renamed[0], "Revised layout");
    assert_eq!(renamed[1..], layouts[1..]);
    // Rename Master, a layout chosen before it is accepted: the master takes the name.
    rename(&mut h, "Revised master", &[("view.slideMaster", json!({"master": 0, "layout": 1}))]);
    assert_eq!(names(&h), ("Revised master".to_owned(), renamed.clone()));
    // Notes typed on before and while Rename Master is open, joined in one undo step: the master takes the name.
    h.state_mut().run("view.slideMaster", json!({"master": 0})).unwrap();
    h.state_mut().run("slide.notes", json!({"index": 0, "text": "one", "coalesce": true})).unwrap();
    h.run_steps(2);
    rename(&mut h, "Noted master", &[("slide.notes", json!({"index": 0, "text": "two", "coalesce": true}))]);
    assert_eq!(names(&h), ("Noted master".to_owned(), renamed.clone()));
    // A layout deleted while its Rename Layout is open: nothing is renamed, and the status says so.
    h.state_mut().run("master.insertLayout", json!({})).unwrap();
    h.run_steps(2);
    let before = names(&h);
    let deckcraft_engine::Target::Layout { layout: added, .. } = h.state().session.active().unwrap().selection.target else {
        panic!("the inserted layout is chosen")
    };
    h.state_mut().status = None;
    rename(&mut h, "Gone", &[("master.deleteLayout", json!({"master": 0, "layout": added}))]);
    let after = names(&h);
    assert!(after.0 == before.0 && after.1.iter().all(|n| n != "Gone"), "{after:?}");
    assert_eq!(after.1.len(), before.1.len() - 1);
    assert!(h.state().status.is_some());
    // A layout inserted, undone and another inserted in its place, taking its id, while its Rename Layout is
    // open: nothing is renamed.
    h.state_mut().run("master.insertLayout", json!({})).unwrap();
    h.run_steps(2);
    let before = names(&h);
    h.state_mut().status = None;
    rename(&mut h, "Reused", &[("edit.undo", json!({})), ("master.insertLayout", json!({}))]);
    let after = names(&h);
    assert!(after.0 == before.0 && after.1.len() == before.1.len() && after.1.iter().all(|n| n != "Reused"), "{after:?}");
    assert!(h.state().status.is_some());
    // Another presentation made the one shown while Rename Master is open: no master of either is renamed.
    h.state_mut().run("view.slideMaster", json!({"master": 0})).unwrap();
    h.run_steps(2);
    h.state_mut().status = None;
    rename(&mut h, "Elsewhere", &[("file.new", json!({}))]);
    let masters: Vec<String> = h.state().session.documents().iter().flat_map(|d| d.doc.masters.iter().map(|m| m.name.clone())).collect();
    assert!(h.state().session.documents().len() > 1 && masters.iter().all(|n| n != "Elsewhere"), "{masters:?}");
    assert!(h.state().status.is_some());
}

#[test]
fn a_cancelled_rename_keeps_no_presentation() {
    let mut h = harness();
    let shown = std::sync::Arc::downgrade(&h.state().session.active().unwrap().doc);
    h.state_mut().run("app.dialog", json!({"id": "renameLayout"})).unwrap();
    h.run_steps(2);
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, "ui.dialog.cancel", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("file.close", &json!({})).unwrap();
    h.run_steps(4);
    assert!(shown.upgrade().is_none(), "the closed presentation is still kept");
}
