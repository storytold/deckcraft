//! Design › Browse for Themes…: picking a .pptx applies its theme.

use std::sync::Arc;

use craft::host::{Picked, ScriptedFiles};

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::Services;

#[test]
fn browse_button_applies_the_picked_files_theme() {
    let mut brand = Session::with_new();
    brand.execute("design.fonts", &json!({"major": "Lato", "minor": "Lato"})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&brand.active().unwrap().doc, "pptx").unwrap();
    let files = Arc::new(ScriptedFiles::answering([Picked::Contents(vec![("Brand.pptx".into(), bytes)])]).hosted());
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "title", "title": "Hello"})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |p| {
        p.host = p.host.clone().with_files(files.clone())
    });
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(3);
    h.get_by_label("Browse for Themes…").click();
    h.run_steps(3);
    assert!(files.requests().iter().any(|request| request.purpose == "theme"));
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, "Lato");
}

#[test]
fn browse_button_applies_a_deferred_ticket_without_a_blocking_picker() {
    let mut brand = Session::with_new();
    brand.execute("design.fonts", &json!({"major": "Lato", "minor": "Lato"})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&brand.active().unwrap().doc, "pptx").unwrap();
    let files = Arc::new(ScriptedFiles::held());
    let mut h =
        crate::test_harness::harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |p| {
            p.host = p.host.clone().with_files(files.clone())
        });
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(3);
    let before = h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin.clone();
    h.get_by_label("Browse for Themes…").click();
    h.run_steps(3);
    assert_eq!(files.requests().last().unwrap().purpose, "theme");
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, before);
    assert!(files.answer(Picked::Contents(vec![("Brand.pptx".into(), bytes)])).is_some());
    h.run_steps(3);
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, "Lato");
}
