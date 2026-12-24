//! Format Shape ▸ Effects (#1356): Reflection "None" clears the effect after another preset.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};
use deckcraft_engine::Session;

fn has_reflection(h: &Harness<'_, SlideApp>) -> bool {
    let st = h.state().session.active().unwrap();
    let id = *st.selection.shapes.first().unwrap();
    st.shape(id).unwrap().effects.as_ref().is_some_and(|e| e.reflection.is_some())
}

#[test]
fn reflection_none_clears_after_a_second_preset() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [72.0, 36.0, 144.0, 108.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1400.0, 900.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "effects".into();
    h.run_steps(3);
    for preset in ["Tight", "Half", "Full"] {
        h.get_by_role_and_label(egui::accesskit::Role::RadioGroup, "Reflection").get_by_label(preset).click();
        h.run_steps(4);
        assert!(has_reflection(&h), "{preset} adds a reflection");
        h.get_by_role_and_label(egui::accesskit::Role::RadioGroup, "Reflection").get_by_label("None").click();
        h.run_steps(4);
        assert!(!has_reflection(&h), "None clears the {preset} reflection");
    }
}
