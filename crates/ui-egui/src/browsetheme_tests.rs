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
<<<<<<< HEAD
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |p| {
        p.host = p.host.clone().with_files(files.clone())
    });
    h.state_mut().ui.tab = "Design".into();
=======
    let mut app = SlideApp::new(s, services);
    app.ui.tab = "Design".into();
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1600.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(3);
    h.get_by_label("Browse for Themes…").click();
    h.run_steps(3);
    assert!(files.requests().iter().any(|request| request.purpose == "theme"));
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, "Lato");
}
