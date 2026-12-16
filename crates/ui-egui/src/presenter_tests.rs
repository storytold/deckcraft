//! JJ3: `show.presenter` answers the setting and where presenter view appears.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use crate::Services;
use crate::show::ShowZoomInputs;
use crate::show::commands::{ShowCommands, ShowWindow, run_command};
use crate::test_harness::{harness, harness_with};
use craft::behavior::{Monitor, MonitorKey, ZoomScheme};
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

/// Runs `steps` frames and collects the `SetMonitor` commands they sent, per viewport. Commands drain
/// into each frame's output, so a later frame cannot re-report an earlier frame's.
fn monitor_commands(
    h: &mut egui_kittest::Harness<'static, crate::SlideApp>,
    steps: usize,
) -> std::collections::HashMap<egui::ViewportId, Vec<usize>> {
    let mut sent: std::collections::HashMap<egui::ViewportId, Vec<usize>> = std::collections::HashMap::new();
    for _ in 0..steps {
        h.run_steps(1);
        for (id, output) in &h.output().viewport_output {
            let indices: Vec<usize> = output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::ViewportCommand::SetMonitor(index) => Some(*index),
                    _ => None,
                })
                .collect();
            sent.entry(*id).or_default().extend(indices);
        }
    }
    sent
}

fn two_monitor_show() -> egui_kittest::Harness<'static, crate::SlideApp> {
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![
        Monitor::new(MonitorKey::new("Display 0", [1280, 800]), [0, 0], [1280, 800], 1.0),
        Monitor::new(MonitorKey::new("Display 1", [1280, 800]), [1280, 0], [1280, 800], 1.0),
    ]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    h
}

#[test]
fn the_presenter_window_takes_the_monitor_the_audience_is_not_on() {
    let mut h = two_monitor_show();
    let sent = monitor_commands(&mut h, 4);
    assert!(h.state().show.as_ref().is_some_and(|show| show.presenter_viewport.is_some()), "the presenter window opened");
    assert!(sent.values().flatten().any(|index| *index == 1), "the presenter window is sent borderless-fullscreen to the second monitor: {sent:?}");
    assert_eq!(h.state().show.as_ref().map(|show| show.placement_sent), Some(Some(0)), "the show records the placement it sent");
}

#[test]
fn flipping_the_screens_sends_each_window_to_the_other_monitor() {
    let mut h = two_monitor_show();
    monitor_commands(&mut h, 4);
    // Flip Screens toggles the audience monitor; the next pass places both windows again.
    h.state_mut().show.as_mut().expect("the show").audience_monitor = 1;
    let sent = monitor_commands(&mut h, 2);
    let indices: Vec<usize> = sent.values().flatten().copied().collect();
    assert!(indices.contains(&0), "the presenter window moves to the audience's old monitor: {sent:?}");
    assert!(indices.contains(&1), "the audience window moves to the presenter's old monitor: {sent:?}");
    assert_eq!(h.state().show.as_ref().map(|show| show.placement_sent), Some(Some(1)), "the show records the new placement");
}

/// #2890: Toggling the presenter window off forgets the placement it sent, so reopening it during the
/// same show places the windows again instead of trusting the record from the first open.
#[test]
fn a_reopened_presenter_window_is_placed_again() {
    let mut h = two_monitor_show();
    monitor_commands(&mut h, 4);
    assert_eq!(h.state().show.as_ref().map(|show| show.placement_sent), Some(Some(0)), "the first open places the windows");
    let doc = h.state().session.active().unwrap().doc.clone();
    let now = h.ctx.input(|i| i.time);
    let pixels_per_point = h.ctx.pixels_per_point();
    let size = craft::behavior::kurbo::Size::new(doc.slide_size.width, doc.slide_size.height);
    let scheme = ZoomScheme::PHOTOSHOP;
    let zoom = ShowZoomInputs { size, pixels_per_point, scheme: &scheme };
    let show = h.state_mut().show.as_mut().unwrap();
    assert!(run_command(show, &doc, now, ShowCommands::Presenter, ShowWindow::Audience, &zoom));
    h.run_steps(1);
    assert_eq!(h.state().show.as_ref().map(|show| show.placement_sent), Some(None), "toggling the window off forgets the placement");
    let show = h.state_mut().show.as_mut().unwrap();
    assert!(run_command(show, &doc, now, ShowCommands::Presenter, ShowWindow::Audience, &zoom));
    let sent = monitor_commands(&mut h, 4);
    assert!(sent.values().flatten().any(|index| *index == 1), "the reopened presenter window is placed again: {sent:?}");
}

/// #2890: Two monitors reporting the same name and size are still different places. The audience
/// window's placement compares positions, so a flip really moves it to the other monitor.
#[test]
fn two_monitors_of_one_name_are_told_apart_by_position() {
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![
        Monitor::new(MonitorKey::new("Display", [1280, 800]), [0, 0], [1280, 800], 1.0),
        Monitor::new(MonitorKey::new("Display", [1280, 800]), [1280, 0], [1280, 800], 1.0),
    ]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    monitor_commands(&mut h, 4);
    // Flip Screens sends the audience to the second monitor, which the audience window is not on.
    h.state_mut().show.as_mut().expect("the show").audience_monitor = 1;
    let sent = monitor_commands(&mut h, 2);
    let root: &[usize] = sent.get(&egui::ViewportId::ROOT).map_or(&[], Vec::as_slice);
    assert!(root.contains(&1), "the audience window moves to the other monitor of the same name: {sent:?}");
}

/// One display shows only slides, so the show never opens the presenter window on its own; the control
/// bar's Presenter button reaches it there. The command opens the windowed view on the show's monitor.
#[test]
fn the_control_bar_opens_the_presenter_window_on_a_single_monitor() {
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![Monitor::new(MonitorKey::new("Display 0", [1280, 800]), [0, 0], [1280, 800], 1.0)]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    h.run_steps(4);
    assert!(
        h.state().show.as_ref().is_some_and(|show| !show.presenter && show.presenter_viewport.is_none()),
        "one display starts the show without a presenter window"
    );
    let doc = h.state().session.active().unwrap().doc.clone();
    let now = h.ctx.input(|i| i.time);
    let pixels_per_point = h.ctx.pixels_per_point();
    let size = craft::behavior::kurbo::Size::new(doc.slide_size.width, doc.slide_size.height);
    let scheme = ZoomScheme::PHOTOSHOP;
    let zoom = ShowZoomInputs { size, pixels_per_point, scheme: &scheme };
    let show = h.state_mut().show.as_mut().unwrap();
    assert!(run_command(show, &doc, now, ShowCommands::Presenter, ShowWindow::Audience, &zoom));
    h.run_steps(4);
    assert!(
        h.state().show.as_ref().is_some_and(|show| show.presenter && show.presenter_viewport.is_some()),
        "the command opens the windowed presenter view on the show's own monitor"
    );
}
