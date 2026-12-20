//! Picture Format edits the image in a shape's fill without changing the shape.

use deckcraft_engine::Session;
use deckcraft_model::{Fill, Shape, ShapeId, style::PictureMode};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn picture_data() -> String {
    // Original pixels generated for this test.
    let png = deckcraft_render::Image { width: 2, height: 2, pixels: [32, 125, 200, 255].repeat(4) }.to_png();
    deckcraft_engine::cmd::base64_encode(&png)
}

fn filled_shape() -> TestResult<(Harness<'static, SlideApp>, ShapeId)> {
    let mut session = Session::with_new();
    session.execute("slide.layout", &json!({"layout": "blank"}))?;
    let result = session.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100, 100, 200, 120]}))?;
    let id = ShapeId(u32::try_from(result["id"].as_u64().ok_or("no shape id")?)?);
    session.execute("edit.select", &json!({"ids": [id.0]}))?;
    session.execute("shape.line", &json!({"color": "accent2", "width": 3}))?;
    session.execute("shape.fill", &json!({"picture": picture_data(), "transparency": 0.3}))?;
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |_| {});
    h.run_steps(3);
    Ok((h, id))
}

fn shape(h: &Harness<'_, SlideApp>, id: ShapeId) -> TestResult<Shape> {
    Ok(h.state().session.active().and_then(|st| st.shape(id)).ok_or("shape is missing")?.clone())
}

#[test]
fn picture_fill_tab_edits_the_fill_by_keyboard_and_undo_restores_the_shape() -> TestResult {
    let (mut h, id) = filled_shape()?;
    let before = shape(&h, id)?;
    let tabs: Vec<_> = h.query_all_by_role(Role::Tab).filter_map(|tab| tab.accesskit_node().label()).collect();
    assert!(tabs.windows(2).any(|pair| pair == ["Shape Format", "Picture Format"]));
    h.get_by_role_and_label(Role::Tab, "Picture Format").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Tile Picture").focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Tile Picture").is_focused());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let mut edited = shape(&h, id)?;
    let Some(Fill::Picture(fill)) = &mut edited.fill else { return Err("picture fill was lost".into()) };
    assert!(matches!(fill.mode, PictureMode::Tile { .. }));
    fill.mode = PictureMode::default();
    assert_eq!(edited, before, "only the fill mode should change");
    h.state_mut().session.execute("edit.undo", &json!({}))?;
    h.run_steps(3);
    assert_eq!(shape(&h, id)?, before);
    h.get_by_role_and_label(Role::Button, "Transparency").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::MenuItem, "15%").click();
    h.run_steps(3);
    let Some(Fill::Picture(fill)) = shape(&h, id)?.fill else { return Err("picture fill was lost".into()) };
    assert_eq!(fill.alpha, Some(0.85));
    h.get_by_role_and_label(Role::Button, "Picture Fill Options").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Tile picture as texture");
    Ok(())
}

#[test]
fn mixed_selections_do_not_offer_shape_wide_picture_fill_edits() -> TestResult {
    let (mut h, id) = filled_shape()?;
    let plain = h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [350, 100, 200, 120]}))?;
    for ids in [json!([plain["id"]]), json!([id.0, plain["id"]])] {
        h.state_mut().session.execute("edit.select", &json!({"ids": ids}))?;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Tab, "Shape Format");
        assert!(h.query_by_role_and_label(Role::Tab, "Picture Format").is_none());
    }
    let picture = h.state_mut().session.execute("insert.picture", &json!({"data": picture_data(), "name": "generated.png"}))?;
    h.state_mut().session.execute("edit.select", &json!({"ids": [id.0, picture["id"]]}))?;
    h.run_steps(3);
    h.get_by_role_and_label(Role::Tab, "Picture Format").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Compress Pictures");
    assert!(h.query_by_role_and_label(Role::Button, "Tile Picture").is_none());
    Ok(())
}
