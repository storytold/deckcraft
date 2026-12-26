//! Slide Master ribbon: Preserve, Title and Footers on the open layout.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::PhType;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

fn harness(session: Session) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Slide Master".into();
    h.run_steps(3);
    h
}

fn app_on_blank() -> (Session, usize) {
    let mut session = Session::with_new();
    let blank = session.doc().unwrap().doc.masters[0].layouts.iter().position(|l| l.name == "Blank").unwrap();
    session.execute("view.slideMaster", &json!({"master": 0, "layout": blank})).unwrap();
    (session, blank)
}

fn click_check(h: &mut Harness<'_, SlideApp>, label: &str) {
    h.query_all_by_role_and_label(Role::CheckBox, label).next().unwrap_or_else(|| panic!("no {label} checkbox")).click();
    h.run_steps(3);
}

#[test]
fn duplicate_slide_master_ribbon_button_requires_the_master_thumbnail() {
    let (session, _) = app_on_blank();
    let mut h = harness(session);
    let label = "Duplicate Slide Master";
    assert!(h.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled());

    h.state_mut().session.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    h.run_steps(3);
    let button = h.get_by_role_and_label(Role::Button, label);
    assert!(!button.accesskit_node().is_disabled());
    button.click();
    h.run_steps(3);

    let st = h.state().session.doc().unwrap();
    assert_eq!(st.doc.masters.len(), 2);
    assert_eq!(st.selection.target, deckcraft_engine::Target::Master { master: 1 });
    assert_eq!(st.doc.masters[1].name, format!("{} Copy", st.doc.masters[0].name));
}

#[test]
fn slide_master_preserve_title_and_footers() {
    let (app, blank) = app_on_blank();
    let mut h = harness(app);
    assert!(h.query_all_by_role_and_label(Role::CheckBox, "Preserve").next().is_some());
    assert!(h.query_all_by_role_and_label(Role::CheckBox, "Title").next().is_some());
    assert!(h.query_all_by_role_and_label(Role::CheckBox, "Footers").next().is_some());
    {
        let st = h.state().session.doc().unwrap();
        assert!(st.doc.masters[0].layouts[blank].preserve);
        assert!(!st.shapes().iter().any(|sh| sh.ph_type().is_some_and(PhType::is_title)));
        assert!(st.shapes().iter().any(|sh| sh.ph_type().is_some_and(PhType::is_footer_kind)));
    }

    click_check(&mut h, "Title");
    assert!(h.state().session.doc().unwrap().shapes().iter().any(|sh| sh.ph_type().is_some_and(PhType::is_title)));

    click_check(&mut h, "Footers");
    assert!(!h.state().session.doc().unwrap().shapes().iter().any(|sh| sh.ph_type().is_some_and(PhType::is_footer_kind)));

    click_check(&mut h, "Preserve");
    assert!(!h.state().session.doc().unwrap().doc.masters[0].layouts[blank].preserve);
}
