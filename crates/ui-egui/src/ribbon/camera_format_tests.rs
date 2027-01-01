//! Camera Format: the contextual tab of a Cameo, its sections and the Camera Styles gallery.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// A width that shows every Camera Format group whole, so its gallery and buttons take clicks.
const WIDE: f32 = 3400.0;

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
    let (mut h, id) = cameo_app(WIDE);
    assert!(h.query_by_label("Scroll ribbon right").is_none(), "the Camera Format ribbon row fits {WIDE} px");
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
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(WIDE, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    assert!(h.query_by_label("Scroll ribbon right").is_none(), "the Camera Format ribbon row fits {WIDE} px");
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

/// A Camera Border button saved to the Quick Access Toolbar carries no shape ids: it styles the
/// Cameo selected when the button runs, not the one that was selected when it was saved.
#[test]
fn a_saved_camera_border_targets_the_cameo_selected_when_run() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let a = s.execute("insert.cameo", &json!({"rect": [40, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("insert.cameo", &json!({"rect": [300, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(WIDE, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    // Save the ribbon button for Cameo A through its context menu.
    h.get_by_label("Camera Border").click_secondary();
    h.run_steps(2);
    h.get_by_label("Add to Quick Access Toolbar").click();
    h.run_steps(2);
    let (index, params) = {
        let app = h.state();
        let index = app.ui.qat.iter().position(|q| q.id == "camera.border").expect("the button is on the toolbar");
        (index, app.ui.qat[index].params.clone())
    };
    assert!(params.get("ids").is_none(), "the saved command carries no shape ids: {params}");
    // Select Cameo B and run the saved button.
    h.state_mut().session.execute("edit.select", &json!({"ids": [b]})).unwrap();
    h.run_steps(2);
    assert!(crate::ribbon::qat::run_index(h.state_mut(), index), "the saved button runs");
    h.run_steps(2);
    let st = h.state().session.active().unwrap();
    let a_line = st.shape(ShapeId(a as u32)).and_then(|sh| sh.line.as_ref()).and_then(|l| l.width);
    let b_line = st.shape(ShapeId(b as u32)).and_then(|sh| sh.line.as_ref()).and_then(|l| l.width);
    assert_eq!(b_line, Some(2.0), "the Cameo selected when the button runs gets the border");
    assert_eq!(a_line, None, "the Cameo selected when the button was saved is untouched");
}

/// A Size and Position button saved to the Quick Access Toolbar carries no shape ids: it opens
/// for the Cameo selected when the button runs, not the one that was selected when it was saved.
#[test]
fn a_saved_camera_size_position_opens_for_the_cameo_selected_when_run() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let a = s.execute("insert.cameo", &json!({"rect": [40, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("insert.cameo", &json!({"rect": [300, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [a]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(WIDE, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    // Save the Camera Format Size and Position launcher through its context menu. Its label is
    // the camera-specific one, so it does not replace the generic Size and Position action.
    h.get_by_label("Camera Size and Position…").click_secondary();
    h.run_steps(2);
    h.get_by_label("Add to Quick Access Toolbar").click();
    h.run_steps(2);
    let (index, params) = {
        let app = h.state();
        let index = app.ui.qat.iter().position(|q| q.id == "camera.sizePosition").expect("the launcher is on the toolbar");
        (index, app.ui.qat[index].params.clone())
    };
    assert!(params.get("ids").is_none(), "the saved command carries no shape ids: {params}");
    // Select Cameo B and run the saved button.
    h.state_mut().session.execute("edit.select", &json!({"ids": [b]})).unwrap();
    h.run_steps(2);
    assert!(crate::ribbon::qat::run_index(h.state_mut(), index), "the saved button runs");
    h.run_steps(3);
    let dialogs = crate::dialogs::inspect(&h.ctx);
    let dlg = dialogs.as_array().unwrap().iter().find(|d| d["key"] == "sizePosition").expect("the dialog opened");
    let ids: serde_json::Value = serde_json::from_str(dlg["fields"]["ids"].as_str().expect("the ids field")).expect("ids json");
    assert_eq!(ids, json!([b]), "the dialog targets the Cameo selected when the command runs");
    assert_eq!(dlg["fields"]["x"].as_f64(), Some(300.0), "and shows that Cameo's box");
}

/// A control client may send anything as the parameters: a value that is not an object is
/// refused, not written into, so the UI thread keeps running.
#[test]
fn camera_border_refuses_parameters_that_are_not_an_object() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let cameo = s.execute("insert.cameo", &json!({"rect": [40, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [cameo]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    h.run_steps(2);
    let err = h.state_mut().run("camera.border", json!([])).expect_err("an array is not a parameter object");
    assert!(err.contains("object of parameters"), "{err}");
    let err = h.state_mut().run("camera.border", json!("red")).expect_err("a string is not a parameter object");
    assert!(err.contains("object of parameters"), "{err}");
    let err = h.state_mut().run("camera.border", json!(null)).expect_err("the border needs an appearance parameter");
    assert!(err.contains("nothing to set"), "null means no parameters: {err}");
}

/// Camera commands refuse a non-camera selection instead of falling back to the engine's general
/// selection, and a delegated engine failure reaches the caller.
#[test]
fn camera_commands_guard_the_selection_and_propagate_delegated_errors() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let cameo = s.execute("insert.cameo", &json!({"rect": [40, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [300, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [rect]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |_| {});
    h.run_steps(2);
    h.state_mut().run("camera.border", json!({"color": "#ff0000", "width": 2.0})).expect_err("an ordinary rectangle is not a camera selection");
    assert!(h.state().session.active().unwrap().shape(ShapeId(rect as u32)).unwrap().line.is_none(), "the rectangle's border is untouched");
    h.state_mut().run("camera.sizePosition", json!({})).expect_err("an ordinary rectangle is not a camera selection");
    assert!(
        !crate::dialogs::inspect(&h.ctx).as_array().unwrap().iter().any(|d| d["key"] == "sizePosition"),
        "no Size and Position dialog opens for the rectangle"
    );
    h.state_mut().session.execute("edit.select", &json!({"ids": [cameo]})).unwrap();
    let err = h.state_mut().run("camera.border", json!({})).expect_err("shape.line rejects the missing appearance parameters");
    assert!(err.contains("nothing to set"), "the delegated engine error is returned: {err}");
    h.state_mut().run("camera.border", json!({"color": "#ff0000", "width": 2.0})).expect("a valid border applies to the selected Cameo");
    let line = h.state().session.active().unwrap().shape(ShapeId(cameo as u32)).unwrap().line.clone().expect("the border was applied");
    assert_eq!(line.width, Some(2.0));
}
