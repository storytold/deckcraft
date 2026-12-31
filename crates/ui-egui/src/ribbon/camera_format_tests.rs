//! Camera Format: the contextual tab of a Cameo, its sections and the Camera Styles gallery.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

/// A blank deck with one selected Cameo, on the Camera Format tab, in a `width` px window.
fn cameo_app(width: f32) -> (Harness<'static, SlideApp>, ShapeId) {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(width, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    (h, ShapeId(u32::try_from(id).unwrap()))
}

/// The engine reads camera state from the session; ticking the host must write it back.
#[test]
fn ticking_the_camera_copies_its_outcome_to_the_session() {
    use deckcraft_media::camera::testing::FakeCamera;
    let fake = FakeCamera::default();
    let mut app = crate::test_harness::test_app(Session::with_new(), Services { camera_in: Some(Box::new(fake)), ..Default::default() });
    app.camera.set_device(Some("B".into()));
    app.camera.set_preview(true);
    app.tick_camera(&egui::Context::default());
    assert_eq!(app.session.camera_status, *app.camera.status());
    assert_eq!(app.session.camera_device.as_deref(), Some("B"));
}

/// A toggle with no `on` resolves against the running preview before any device change, so one
/// request that names another device while preview runs turns preview off instead of restarting.
#[test]
fn a_toggle_off_request_does_not_restart_on_the_named_device() {
    use deckcraft_media::camera::testing::FakeCamera;
    let fake = FakeCamera::default();
    let mut app = crate::test_harness::test_app(Session::with_new(), Services { camera_in: Some(Box::new(fake.clone())), ..Default::default() });
    app.camera.set_device(Some("B".into()));
    app.camera.set_preview(true);
    assert!(app.camera.preview_on());
    let starts = fake.starts();
    app.apply_camera_request(None, Some("C".into()));
    assert!(!app.camera.preview_on(), "the toggle resolved to off");
    assert_eq!(fake.starts(), starts, "no restart happened on C");
    assert_eq!(app.camera.device().map(String::as_str), Some("B"), "the running device was not replaced before the off decision");
}

fn cameos(app: &SlideApp) -> Vec<deckcraft_model::Shape> {
    app.session
        .active()
        .map(|st| {
            st.doc
                .slides
                .iter()
                .flat_map(|sl| {
                    let mut v = vec![];
                    deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                        if sh.is_cameo() {
                            v.push(sh.clone());
                        }
                    });
                    v
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_cameo_shows_camera_format_and_not_picture_format() {
    let (h, _) = cameo_app(1440.0);
    let tabs = super::contextual(h.state());
    assert!(tabs.contains(&"Camera Format"), "{tabs:?}");
    assert!(!tabs.contains(&"Picture Format"), "{tabs:?}");
    assert!(h.query_by_label("Camera Format").is_some(), "the tab is drawn");
}

#[test]
fn a_plain_picture_keeps_picture_format_and_has_no_camera_tab() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let pixels = (0..4).flat_map(|_| [40, 120, 200, 255]).collect();
    let png = deckcraft_render::Image { width: 2, height: 2, pixels }.to_png();
    let data = deckcraft_engine::cmd::base64_encode(&png);
    s.execute("insert.picture", &json!({"data": data, "name": "a.png", "rect": [100, 100, 200, 150]})).unwrap();
    let h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    let tabs = super::contextual(h.state());
    assert!(tabs.contains(&"Picture Format"), "{tabs:?}");
    assert!(!tabs.contains(&"Camera Format"), "{tabs:?}");
}

#[test]
fn the_tab_wires_the_camera_and_picture_commands() {
    for width in [1600.0, 1920.0] {
        let (h, _) = cameo_app(width);
        for label in ["Apply to All Slides", "Camera Shape", "Camera Border", "Camera Effects", "Alt Text", "Crop", "Height", "Width"] {
            assert!(h.query_by_label(label).is_some(), "{label} missing at {width} px");
        }
        for style in deckcraft_engine::cmd::camera::STYLES.iter() {
            assert!(h.query_by_label(style.label).is_some(), "{} missing at {width} px", style.label);
        }
    }
}

#[test]
fn the_styles_gallery_applies_a_preset_once_and_undoably() {
    let (mut h, id) = cameo_app(1920.0);
    let undo = h.state().session.active().unwrap().history.undo.len();
    h.get_by_label("Center Shadow Circle").click();
    h.run_steps(2);
    let st = h.state().session.active().unwrap();
    let sh = st.doc.slides[0].shape(id).expect("cameo");
    assert_eq!(sh.geom.preset_name(), Some("ellipse"));
    assert!(sh.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some());
    assert_eq!(st.history.undo.len(), undo + 1);
}

#[test]
fn apply_to_all_slides_styles_every_cameo() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("insert.cameo", &json!({"all": true})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1920.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    h.get_by_label("Center Shadow Rectangle").click();
    h.run_steps(2);
    h.get_by_label("Apply to All Slides").click();
    h.run_steps(2);
    let shapes = cameos(h.state());
    assert_eq!(shapes.len(), 2);
    for sh in shapes {
        assert_eq!(sh.geom.preset_name(), Some("rect"));
        assert!(sh.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some());
    }
}

/// The Camera Border colour menu arms its eyedropper with the menu's answer key; a sampled colour
/// must reach the selected Cameos, not sit unconsumed in the host answers.
#[test]
fn the_camera_border_eyedropper_answer_reaches_the_selected_cameos() {
    use craft::ui::runtime::requests::HostAnswer;
    use deckcraft_model::style::Fill;
    use deckcraft_model::{ColorBase, ColorRef};
    let (mut h, id) = cameo_app(1920.0);
    h.state_mut()
        .host_answers
        .push(HostAnswer::Eyedropper { key: "ribbon.cameraFormat.cameraBorder".into(), color: craft::theme::Srgba::rgb(1.0, 0.0, 0.0) });
    h.run_steps(2);
    assert!(h.state().host_answers.is_empty(), "the Camera Border consumes its eyedropper answer");
    let st = h.state().session.active().unwrap();
    let sh = st.doc.slides[0].shape(id).expect("cameo");
    let hex = match sh.line.as_ref().and_then(|l| l.fill.as_ref()) {
        Some(Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, .. } }) => Some(rgb.hex()),
        _ => None,
    };
    assert_eq!(hex.as_deref(), Some("FF0000"), "the sampled colour is the Cameo's border");
}

/// A Camera Border eyedropper answer is scoped to the deck it was sampled in: another deck must
/// neither consume it nor change its own Cameos.
#[test]
fn a_camera_border_answer_does_not_apply_to_another_deck() {
    use craft::ui::runtime::requests::HostAnswer;
    use deckcraft_model::style::Fill;
    use deckcraft_model::{ColorBase, ColorRef};
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap();
    let owner = s.active().unwrap().uid;
    s.execute("file.new", &json!({})).unwrap();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let other = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [other]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1920.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.state_mut().host_answers_doc = Some(owner);
    h.state_mut()
        .host_answers
        .push(HostAnswer::Eyedropper { key: "ribbon.cameraFormat.cameraBorder".into(), color: craft::theme::Srgba::rgb(1.0, 0.0, 0.0) });
    h.run_steps(2);
    assert!(h.state().host_answers.is_empty(), "the other deck discards the answer instead of using it");
    let st = h.state().session.active().unwrap();
    let sh = st.doc.slides[0].shape(ShapeId(u32::try_from(other).unwrap())).expect("cameo");
    let red = matches!(
        sh.line.as_ref().and_then(|l| l.fill.as_ref()),
        Some(Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, .. } }) if rgb.hex() == "FF0000"
    );
    assert!(!red, "another deck's Cameo must not receive the sampled colour");
}

/// A blank deck with a Cameo and an ordinary rectangle selected together (the rectangle first, so
/// the selection's first shape differs from the selected Cameo), on the Camera Format tab.
fn mixed_cameo_app() -> (Harness<'static, SlideApp>, ShapeId, ShapeId) {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let cameo = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
    let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [500, 100, 144, 72]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [rect, cameo]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1920.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    (h, ShapeId(cameo as u32), ShapeId(rect as u32))
}

fn type_into(h: &mut Harness<'_, SlideApp>, name: &str, text: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::SpinButton, name).focus();
    h.run_steps(1);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(egui::accesskit::Role::SpinButton, name).type_text(text);
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

/// The Camera Format Size group shows and resizes only the selected Cameos, not an ordinary shape
/// picked alongside them.
#[test]
fn the_camera_size_controls_target_only_the_selected_cameos() {
    let (mut h, cameo, rect) = mixed_cameo_app();
    let shown = h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Width").accesskit_node().numeric_value().unwrap();
    assert!((shown - 2.25).abs() < 1e-6, "the field shows the Cameo's width, not the rectangle's: {shown}");
    type_into(&mut h, "Width", "1");
    let st = h.state().session.active().unwrap();
    let doc = &st.doc;
    let w = |id: ShapeId| doc.slides[0].shape(id).unwrap().xfrm.unwrap().w;
    assert!((w(cameo) - 72.0).abs() < 0.01, "the Cameo resized to 1 in: {}", w(cameo));
    assert!((w(rect) - 144.0).abs() < 0.01, "the ordinary rectangle was left alone: {}", w(rect));
}

/// Camera Effects targets only the selected Cameos when the selection also holds an ordinary shape.
#[test]
fn camera_effects_target_only_the_selected_cameos() {
    let (mut h, cameo, rect) = mixed_cameo_app();
    h.get_by_label("Camera Effects").click();
    h.run_steps(3);
    h.get_by_label("Shadow").hover();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::MenuItem, "Outer").click();
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    let doc = &st.doc;
    let outer_shadow = |id: ShapeId| doc.slides[0].shape(id).and_then(|s| s.effects.as_ref()).and_then(|e| e.outer_shadow.as_ref()).is_some();
    assert!(outer_shadow(cameo), "the Cameo received the outer shadow");
    assert!(!outer_shadow(rect), "the ordinary rectangle was left alone");
}
