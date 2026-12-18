use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::Services;

#[test]
fn effect_preset_tiles_have_room_for_their_previews() {
    let mut session = Session::with_new();
    let inserted = session.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = inserted["id"].as_u64().unwrap();
    session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "fill".into();
    h.run_steps(3);
    h.get_by_label("Effects").click();
    h.run_steps(3);
    for label in ["Bottom shadow", "18 pt glow", "10 pt soft edges"] {
        let rect = h.get_by_label(label).rect();
        // The accessible tile may include the frame gap, but must remain wider than a square preview.
        assert!(rect.width() >= 46.0 && rect.height() >= 38.0 && rect.height() < 44.0, "{label}: {rect:?}");
    }
}
