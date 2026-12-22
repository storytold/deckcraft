//! JJ3: `show.presenter` answers the setting and where presenter view appears.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use crate::Services;
use crate::test_harness::{harness, harness_with};
use craft::behavior::{Monitor, MonitorKey};
use craft::window::system::FakeSystem;
use deckcraft_engine::Session;
use std::sync::Arc;

#[test]
fn show_presenter_answers_on_and_window() {
    let mut h = harness(Session::with_new(), Services::default());
    let app = h.state_mut();
    let v = app.run("show.presenter", json!({"on": true})).unwrap();
    assert_eq!(v, json!({"on": true, "window": true}));
    let v = app.run("show.presenter", json!({})).unwrap();
    assert_eq!(v["on"], false, "no `on` toggles: {v}");
}

#[test]
fn presenter_view_needs_a_second_display() {
    // One display: the presenter window covered the show (or the show covered it) and the
    // hidden window stalled every frame.
    let presenter = |displays: Option<usize>, setting: bool| {
        let system = Arc::new(FakeSystem::default());
        system.set_monitors(
            (0..displays.unwrap_or(0))
                .map(|i| Monitor::new(MonitorKey::new(format!("Display {i}"), [1280, 800]), [i as i32 * 1280, 0], [1280, 800], 1.0))
                .collect(),
        );
        let mut h = harness_with(
            Session::with_new(),
            Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            move |platform| platform.install.window_system = system,
        );
        h.state_mut().ui.presenter_view = setting;
        h.state_mut().start_show(0, false);
        h.run_steps(3);
        h.state().show.as_ref().map(|s| s.presenter)
    };
    assert_eq!(presenter(Some(1), true), Some(false));
    assert_eq!(presenter(Some(2), true), Some(true));
    assert_eq!(presenter(None, true), Some(true), "a host that can't count displays keeps Presenter View");
    assert_eq!(presenter(Some(2), false), Some(false), "the setting still turns it off");
}

/// Reading View must not replace a show that still owns an unsaved take; the refusal must reach
/// the caller as an error while leaving the current show and capture intact.
#[test]
fn reading_view_refuses_an_unsaved_take() {
    let mut h = harness(Session::with_new(), Services::default());
    let app = h.state_mut();
    app.start_show(0, false);
    if let Some(show) = app.show.as_mut() {
        show.record = true;
        show.record_view.captured = true;
        show.take_saved = false;
    }
    let err = app.run("view.reading", json!({})).expect_err("refused");
    assert!(err.contains("End or discard the captured take"), "{err}");
    assert!(app.show.is_some(), "the current show is kept");
    assert!(app.show.as_ref().unwrap().record_view.captured, "the take stays intact");
}
