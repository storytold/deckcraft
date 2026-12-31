//! Record tab label hygiene and honest recording status note (#3274).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui_kittest::kittest::Queryable;

#[test]
fn record_tab_replaces_cameo_and_discloses_unsupported_recording() {
    let mut h = crate::test_harness::harness_with(
        Session::with_new(),
        crate::Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        |_| {},
    );
    h.state_mut().ui.tab = "Record".into();
    h.run_steps(4);
    assert!(h.query_by_label("Cameo").is_none(), "Record tab must not show the trademarked Cameo label");
    assert!(h.query_by_label("Camera").is_some(), "Record tab replaces Cameo with Camera");
    assert!(h.query_by_label("Slide recording is not supported yet.").is_some(), "Record tab discloses unsupported recording");
    assert!(h.query_by_label("From Beginning").is_some());
    assert!(h.query_by_label("From Current Slide").is_some());
}
