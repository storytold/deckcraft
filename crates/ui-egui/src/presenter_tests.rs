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

fn monitor(name: &str, pos_px: [i32; 2], size_px: [u32; 2], scale: f32) -> Monitor {
    Monitor::new(MonitorKey::new(name, size_px), pos_px, size_px, scale)
}

#[test]
fn choose_displays_splits_audience_and_presenter_across_distinct_screens() {
    // Adrián's Mac15,12 geometry: LG FULL HD primary (1x) + Built-in Retina below it (2x).
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let both = [lg.clone(), retina.clone()];

    assert_eq!(crate::show::choose_displays(&[], None), None);
    assert_eq!(crate::show::choose_displays(std::slice::from_ref(&lg), Some(&lg)), None);

    let mirrored = monitor("Mirror", [0, 0], [1920, 1080], 1.0);
    assert_eq!(crate::show::choose_displays(&[lg.clone(), mirrored], Some(&lg)), None, "mirrored outputs share one desktop");

    let from_lg = crate::show::choose_displays(&both, Some(&lg)).unwrap();
    assert_eq!(from_lg.presenter, lg);
    assert_eq!(from_lg.audience, retina);

    let from_retina = crate::show::choose_displays(&both, Some(&retina)).unwrap();
    assert_eq!(from_retina.presenter, retina);
    assert_eq!(from_retina.audience, lg);

    let unknown_editor = crate::show::choose_displays(&both, None).unwrap();
    assert_eq!(unknown_editor.presenter, lg, "primary monitor hosts Presenter View when editor monitor is unknown");
    assert_eq!(unknown_editor.audience, retina);
}

#[test]
fn dual_display_rects_use_each_monitors_own_scale_and_clamp_presenter_size() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let small = monitor("Tablet", [-1024, 0], [1024, 768], 1.0);

    let retina_pts = crate::show::monitor_rect_pts(&retina);
    assert_eq!(retina_pts, egui::Rect::from_min_size(egui::pos2(223.0, 1080.0), egui::vec2(1470.0, 956.0)));

    let audience_pos = crate::show::audience_target_pos(&retina);
    assert!(retina_pts.contains(audience_pos) && audience_pos.x > retina_pts.min.x && audience_pos.y > retina_pts.min.y);
    assert!(!crate::show::monitor_rect_pts(&lg).contains(audience_pos), "inset point must not touch the adjacent screen edge");

    let presenter_lg = crate::show::presenter_window_rect(&lg);
    assert!(crate::show::monitor_rect_pts(&lg).contains(presenter_lg.min));
    assert!(crate::show::monitor_rect_pts(&lg).contains(presenter_lg.max));
    assert_eq!(presenter_lg.size(), crate::show::PRESENTER_SIZE);

    let presenter_small = crate::show::presenter_window_rect(&small);
    assert!(crate::show::monitor_rect_pts(&small).contains(presenter_small.min));
    assert!(crate::show::monitor_rect_pts(&small).contains(presenter_small.max));
    assert!(presenter_small.width() <= 1024.0 && presenter_small.height() <= 768.0);
}

#[test]
fn dual_display_moves_show_before_fullscreen_and_restores_editor_on_exit() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg.clone(), retina.clone()]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    let set_root = |h: &mut egui_kittest::Harness<'static, crate::SlideApp>, pos: egui::Pos2, size: egui::Vec2, fullscreen: bool| {
        let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
        let rect = egui::Rect::from_min_size(pos, size);
        info.inner_rect = Some(rect);
        info.outer_rect = Some(rect);
        info.fullscreen = Some(fullscreen);
    };
    let root_cmds = |h: &egui_kittest::Harness<'static, crate::SlideApp>| -> Vec<egui::ViewportCommand> {
        h.output().viewport_output.get(&egui::ViewportId::ROOT).into_iter().flat_map(|v| v.commands.clone()).collect()
    };

    let editor_pos = egui::pos2(100.0, 80.0);
    let editor_size = egui::vec2(1440.0, 900.0);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);

    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);

    // Step 1: editor is on LG, so the show moves to Retina as a plain window first (no Fullscreen yet).
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    let target = crate::show::audience_target_pos(&retina);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - target).length() < 0.5)),
        "expected OuterPosition({target:?}) before fullscreen, got {cmds:?}"
    );
    assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "must not enter fullscreen before moving: {cmds:?}");
    assert_eq!(h.state().show.as_ref().and_then(|s| s.presenter_plan.as_ref()).map(|p| &p.presenter), Some(&lg));

    // Step 2: OS reports the window arrived on Retina; now the show enters fullscreen there.
    set_root(&mut h, target, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "expected Fullscreen(true) once on audience display: {cmds:?}");

    // Step 3: exiting while still in OS fullscreen waits to move the editor back.
    h.state_mut().show = None;
    set_root(&mut h, target, editor_size, true);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(false)), "expected Fullscreen(false) on exit: {cmds:?}");
    assert!(
        !cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(_))),
        "must wait for OS fullscreen exit before restoring editor position: {cmds:?}"
    );

    // Step 4: once OS exits fullscreen, the editor is moved and sized back onto LG.
    set_root(&mut h, target, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - editor_pos).length() < 0.5)),
        "expected editor restore OuterPosition({editor_pos:?}) after fullscreen exit: {cmds:?}"
    );
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::InnerSize(s) if (*s - editor_size).length() < 0.5)),
        "expected editor restore InnerSize({editor_size:?}) after fullscreen exit: {cmds:?}"
    );
}
