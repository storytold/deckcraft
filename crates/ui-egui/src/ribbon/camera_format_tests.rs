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

/// The Camera Format captions are translated at the call site (`tl!`), like the rest of the
/// ribbon: a raw string arrives as a `Label::Static` the UI dependency never looks up.
#[test]
fn the_camera_format_captions_follow_the_language() {
    const DE: &str = "@id\tlanguage.name\tDeutsch
\tAlt Text\tAlternativtext
\tCamera Border\tKamerarahmen
\tApply to All Slides\tAuf alle Folien anwenden
\tCamera\\nEffects\tKameraeffekte
";
    crate::i18n::use_fixture("de", DE);
    let (mut h, _) = cameo_app(1920.0);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(4);
    for label in ["Alternativtext", "Kamerarahmen", "Auf alle Folien anwenden", "Kameraeffekte"] {
        assert!(h.query_by_label(label).is_some(), "{label} missing in German");
    }
    assert!(h.query_by_label("Camera Border").is_none(), "the English caption must not remain");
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

/// Style comparison ignores ordinary selected shapes: a rectangle beside a styled Cameo must
/// not clear the gallery highlight that a later re-application cannot restore.
#[test]
fn a_selected_rectangle_does_not_clear_the_cameo_style_highlight() {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let cameo = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
    s.execute("camera.style", &json!({"style": "centerShadowCircle", "ids": [cameo]})).unwrap();
    let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [500, 100, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [cameo, rect]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1920.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Camera Format".into();
    h.run_steps(4);
    assert_eq!(
        h.get_by_label("Center Shadow Circle").accesskit_node().is_selected(),
        Some(true),
        "the selected Cameo's style stays highlighted beside an ordinary rectangle"
    );
}

/// Camera Style tile labels are translated at the call site, like the other Camera Format
/// captions.
#[test]
fn the_camera_style_gallery_labels_follow_the_language() {
    const DE: &str = "@id\tlanguage.name\tDeutsch
\tCenter Shadow Circle\tMitten-Schatten-Kreis
";
    crate::i18n::use_fixture("de", DE);
    let (mut h, _) = cameo_app(1920.0);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(4);
    assert!(h.query_by_label("Mitten-Schatten-Kreis").is_some(), "the style tile is translated");
    assert!(h.query_by_label("Center Shadow Circle").is_none(), "the English style label must not remain");
}
