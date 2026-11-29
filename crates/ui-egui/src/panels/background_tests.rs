//! Format Background pane: picture transparency, tiling, and Apply to All.

use deckcraft_engine::Session;
use deckcraft_model::style::PictureMode;
use deckcraft_model::{Background, Fill};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// 1×1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

<<<<<<< HEAD
fn harness(session: Session) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.tab = "Design".into();
    h.state_mut().ui.pane = Some("background".into());
=======
fn harness(mut app: SlideApp) -> Harness<'static, SlideApp> {
    app.ui.tab = "Design".into();
    app.ui.pane = Some("background".into());
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1800.0, 1100.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(3);
    h
}

fn picture_mode(h: &Harness<'_, SlideApp>) -> PictureMode {
    match &h.state().session.active().unwrap().doc.slides[0].background {
        Some(Background::Fill { fill: Fill::Picture(pf) }) => pf.mode.clone(),
        other => panic!("expected a picture background, got {other:?}"),
    }
}

#[test]
fn picture_fill_shows_transparency_and_tiling() {
    for (params, picture) in [(json!({"color": "accent1"}), false), (json!({"picture": PNG, "name": "dot.png"}), true)] {
        let mut s = Session::with_new();
        s.execute("design.background", &params).unwrap();
        let mut h = harness(s);
        let _ = h.get_by_role_and_label(Role::Slider, "Transparency");
        let _ = h.get_by_role_and_label(Role::RadioButton, if picture { "Picture or texture fill" } else { "Solid fill" });
        assert_eq!(h.query_by_role_and_label(Role::Button, "Color color").is_some(), !picture);
        assert_eq!(h.query_by_role_and_label(Role::CheckBox, "Tile picture as texture").is_some(), picture);
        let tile_rows = [
            (Role::SpinButton, "Offset X"),
            (Role::SpinButton, "Offset Y"),
            (Role::SpinButton, "Scale X"),
            (Role::SpinButton, "Scale Y"),
            (Role::ComboBox, "Alignment"),
            (Role::ComboBox, "Mirror"),
        ];
        for (role, name) in tile_rows {
            assert!(h.query_by_role_and_label(role, name).is_none());
        }
        if picture {
            h.get_by_role_and_label(Role::CheckBox, "Tile picture as texture").click();
            h.run_steps(2);
            for (role, name) in tile_rows {
                let _ = h.get_by_role_and_label(role, name);
            }
            assert!(matches!(picture_mode(&h), PictureMode::Tile { .. }));
        }
    }
}

#[test]
fn apply_to_all_copies_the_picture() {
    let mut s = Session::with_new();
    s.execute("design.background", &json!({"picture": PNG, "name": "dot.png"})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    let mut h = harness(s);
    h.get_by_label("Apply to All").click();
    h.run_steps(2);
    let doc = &h.state().session.active().unwrap().doc;
    assert!(matches!(doc.slides[1].background, Some(Background::Fill { fill: Fill::Picture(_) })));
    assert_eq!(doc.slides[1].background, doc.slides[0].background);
    assert_eq!(doc.masters[0].background, doc.slides[0].background);
}
