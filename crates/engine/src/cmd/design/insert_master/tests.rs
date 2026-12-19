use std::sync::Arc;

use serde_json::json;

use crate::{Session, Target, cmd::file};

#[test]
fn inserting_standard_masters_is_independent_and_undoable() {
    let mut s = Session::with_new();
    let original = Arc::clone(&s.doc().unwrap().doc);
    assert!(s.execute("master.insert", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, original);
    s.execute("view.slideMaster", &json!({"master": 0, "layout": 0})).unwrap();
    let history = s.doc().unwrap().history.undo.len();
    let result = s.execute("master.insert", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let index = original.masters.len();
    let master = &st.doc.masters[index];
    assert_eq!(result, json!({"id": master.id, "name": master.name, "master": index}));
    assert_eq!(st.selection.target, Target::Master { master: index });
    assert_eq!(st.history.undo.len(), history + 1);
    assert_eq!(st.doc.slides, original.slides);
    assert_eq!(st.doc.masters[..index], original.masters);
    assert!(master.preserve);
    assert_eq!(master.layouts.len(), original.masters[0].layouts.len());
    assert!(master.layouts.iter().any(|l| l.name == "Blank"));
    assert_ne!(master.id, original.masters[0].id);
    assert!(master.layouts.iter().all(|l| original.layout(l.id).is_none()));
    let name = master.name.clone();
    let layout = master.layouts.iter().find(|l| l.name == "Blank").unwrap().id;
    let inserted = Arc::clone(&st.doc);

    for format in ["deckcraft", "pptx"] {
        let bytes = file::save_bytes(&inserted, format).unwrap();
        let reopened = file::open_presentation(&format!("test.{format}"), &bytes).unwrap();
        let restored = reopened.masters.iter().find(|m| m.name == name).unwrap();
        assert!(restored.preserve);
        assert_eq!(restored.layouts.len(), master.layouts.len());
        assert!(restored.layouts.iter().any(|l| l.name == "Blank"));
        assert_eq!(reopened.slides.len(), original.slides.len());
    }

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, original);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, inserted);
    s.execute("master.insert", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_ne!(st.doc.masters[index + 1].name, name);
    s.execute("master.renameLayout", &json!({"master": index, "layout": 0, "name": "Changed"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.masters[index + 1].layouts[0].name, inserted.masters[index].layouts[0].name);
    assert_eq!(s.doc().unwrap().doc.masters[0], original.masters[0]);
    s.execute("view.closeMaster", &json!({})).unwrap();
    s.execute("slide.new", &json!({"layout": layout.0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides.last().unwrap().layout, layout);
}

#[test]
fn inserting_master_rejects_wrong_views_and_exhausted_ids_atomically() {
    let mut s = Session::with_new();
    for view in ["view.handoutMaster", "view.notesMaster"] {
        s.execute(view, &json!({})).unwrap();
        let before = Arc::clone(&s.doc().unwrap().doc);
        assert!(s.execute("master.insert", &json!({})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        s.execute("view.closeMaster", &json!({})).unwrap();
    }
    s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    s.edit(|doc, _| {
        doc.next_id = u32::MAX - 2;
        Ok(())
    })
    .unwrap();
    let before = Arc::clone(&s.doc().unwrap().doc);
    let history = s.doc().unwrap().history.undo.len();
    assert!(s.execute("master.insert", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}
