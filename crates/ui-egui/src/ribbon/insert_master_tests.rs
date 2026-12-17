//! The Slide Master ribbon inserts a new master through its registered command.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::{Session, Target};
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

#[test]
fn insert_slide_master_is_accessible_and_selects_the_new_master() {
    let mut session = Session::with_new();
    session.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    let count = session.doc().unwrap().doc.masters.len();
    let mut h = crate::test_harness::harness_with(
        session,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1800.0, 900.0)),
        |_| {},
    );
    h.state_mut().ui.tab = "Slide Master".into();
    h.run_steps(3);
    h.query_all_by_role_and_label(Role::Button, "Insert Slide Master").next().expect("accessible insert button").click();
    h.run_steps(3);
    let st = h.state().session.doc().unwrap();
    assert_eq!(st.doc.masters.len(), count + 1);
    assert_eq!(st.selection.target, Target::Master { master: count });
}
