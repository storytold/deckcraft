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

    // Built-in hosts Presenter View and external hosts the audience show regardless of editor screen.
    for editor in [Some(&lg), Some(&retina), None] {
        let plan = crate::show::choose_displays(&both, editor).unwrap();
        assert_eq!(plan.presenter, retina, "built-in display should host Presenter View (editor={editor:?})");
        assert_eq!(plan.audience, lg, "external display should host the audience show (editor={editor:?})");
    }

    // Multiple external displays: prefer the editor's external display for the audience show.
    let dell = monitor("DELL U2723QE", [1920, 0], [2560, 1440], 1.0);
    let triple = [lg.clone(), retina.clone(), dell.clone()];
    let from_dell = crate::show::choose_displays(&triple, Some(&dell)).unwrap();
    assert_eq!(from_dell.presenter, retina);
    assert_eq!(from_dell.audience, dell);

    // Tagged macOS winit monitor names ("Built-in Display (Monitor #<model>)") route built-in to Presenter View.
    let mac_ext = monitor("Monitor #5678", [0, 0], [1920, 1080], 1.0);
    let mac_builtin = monitor("Built-in Display (Monitor #1234)", [446, 2160], [2940, 1912], 2.0);
    let mac_plan = crate::show::choose_displays(&[mac_ext.clone(), mac_builtin.clone()], Some(&mac_ext)).unwrap();
    assert_eq!(mac_plan.presenter, mac_builtin);
    assert_eq!(mac_plan.audience, mac_ext);

    // Localized built-in name and Linux internal connector prefixes.
    let es_builtin = monitor("Pantalla integrada", [0, 0], [1920, 1080], 1.0);
    let edp = monitor("eDP-1", [0, 0], [1920, 1080], 1.0);
    let fr_builtin = monitor("Écran intégré", [0, 0], [1920, 1080], 1.0);
    assert!(crate::show::is_builtin_display(&es_builtin));
    assert!(crate::show::is_builtin_display(&edp));
    assert!(crate::show::is_builtin_display(&fr_builtin));
    assert!(!crate::show::is_builtin_display(&lg));
    let linux_plan = crate::show::choose_displays(&[edp.clone(), dell.clone()], Some(&edp)).unwrap();
    assert_eq!(linux_plan.presenter, edp);
    assert_eq!(linux_plan.audience, dell);

    // Fallback when two external displays have no built-in panel: editor (or primary) gets Presenter View.
    let two_ext = [lg.clone(), dell.clone()];
    let ext_from_lg = crate::show::choose_displays(&two_ext, Some(&lg)).unwrap();
    assert_eq!(ext_from_lg.presenter, lg);
    assert_eq!(ext_from_lg.audience, dell);
    let ext_from_dell = crate::show::choose_displays(&two_ext, Some(&dell)).unwrap();
    assert_eq!(ext_from_dell.presenter, dell);
    assert_eq!(ext_from_dell.audience, lg);
    let ext_unknown = crate::show::choose_displays(&two_ext, None).unwrap();
    assert_eq!(ext_unknown.presenter, lg);
    assert_eq!(ext_unknown.audience, dell);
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

    // Start editor on the built-in Retina display; audience show moves to external LG first.
    let editor_pos = egui::pos2(240.0, 1100.0);
    let editor_size = egui::vec2(1200.0, 800.0);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);

    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);

    // Step 1: editor is on Retina, so the show moves to external LG as a plain window first (no Fullscreen yet).
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    let target = crate::show::audience_target_pos(&lg);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - target).length() < 0.5)),
        "expected OuterPosition({target:?}) before fullscreen, got {cmds:?}"
    );
    assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "must not enter fullscreen before moving: {cmds:?}");
    assert_eq!(h.state().show.as_ref().and_then(|s| s.presenter_plan.as_ref()).map(|p| &p.presenter), Some(&retina));

    // Step 2: OS reports the window arrived on LG; now the show enters fullscreen there.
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

    // Step 4: once OS exits fullscreen, the editor is moved and sized back onto Retina.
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

#[test]
fn presenter_view_fullscreens_only_in_dual_display_mode_once_placed() {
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
    let editor_rect = egui::Rect::from_min_size(egui::pos2(100.0, 80.0), egui::vec2(1440.0, 900.0));
    {
        let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
        info.inner_rect = Some(editor_rect);
        info.outer_rect = Some(editor_rect);
        info.fullscreen = Some(false);
    }
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);

    // First pass opens Presenter View; reset placement flags to exercise a window that opened on the wrong display.
    let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
    info.inner_rect = Some(editor_rect);
    info.outer_rect = Some(editor_rect);
    info.fullscreen = Some(false);
    h.run_steps(1);
    let vp = h.state().show.as_ref().and_then(|s| s.presenter_viewport).expect("presenter viewport opened");
    {
        let show = h.state_mut().show.as_mut().unwrap();
        show.presenter_placed = false;
        show.presenter_place_waits = 0;
        show.presenter_fullscreen = false;
    }
    let vp_cmds = |h: &egui_kittest::Harness<'static, crate::SlideApp>| -> Vec<egui::ViewportCommand> {
        h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect()
    };

    // Wait while Presenter View is reported on LG; must move to Retina and not fullscreen on the wrong display.
    let target_rect = crate::show::presenter_window_rect(&retina);
    h.input_mut().viewports.entry(vp).or_default().outer_rect = Some(editor_rect);
    h.input_mut().viewports.entry(vp).or_default().inner_rect = Some(editor_rect);
    h.run_steps(1);
    assert!(
        vp_cmds(&h).iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - target_rect.min).length() < 0.5)),
        "expected Presenter View moved to {target_rect:?}: {:?}",
        vp_cmds(&h)
    );
    assert!(!vp_cmds(&h).contains(&egui::ViewportCommand::Fullscreen(true)));

    // Once Presenter View lands on Retina, it enters fullscreen exactly once.
    h.input_mut().viewports.entry(vp).or_default().outer_rect = Some(target_rect);
    h.input_mut().viewports.entry(vp).or_default().inner_rect = Some(target_rect);
    h.run_steps(1);
    assert!(vp_cmds(&h).contains(&egui::ViewportCommand::Fullscreen(true)), "expected Presenter View fullscreen: {:?}", vp_cmds(&h));
    assert!(h.state().show.as_ref().is_some_and(|s| s.presenter_fullscreen));

    // Subsequent passes do not fight the user by sending Fullscreen(true) again.
    h.input_mut().viewports.entry(vp).or_default().fullscreen = Some(false);
    h.run_steps(1);
    assert!(!vp_cmds(&h).contains(&egui::ViewportCommand::Fullscreen(true)));
}

#[test]
fn single_display_forced_presenter_does_not_fullscreen() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    h.state_mut().start_show_with(0, false, crate::show::PresenterStart::Forced);
    h.run_steps(2);
    let vp = h.state().show.as_ref().and_then(|s| s.presenter_viewport);
    assert!(h.state().show.as_ref().is_some_and(|s| s.presenter_plan.is_none() && !s.presenter_fullscreen));
    if let Some(vp) = vp {
        let cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
        assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "single-display presenter stays windowed: {cmds:?}");
    }
}

#[test]
fn swap_displays_exits_fullscreen_moves_root_preserves_state_and_restores_original_editor() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg.clone(), retina.clone()]);
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut h = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)), move |platform| {
        platform.install.window_system = system
    });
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

    // Start editor on the external LG display (already_there == true for the initial audience display).
    let editor_pos = egui::pos2(100.0, 80.0);
    let editor_size = egui::vec2(1440.0, 900.0);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);

    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    assert!(h.state().editor_restore.is_some(), "editor_restore must be captured even when already on the audience display");
    assert_eq!(h.state().show.as_ref().and_then(|s| s.presenter_plan.as_ref()).map(|p| &p.audience), Some(&lg));
    assert_eq!(h.state().show.as_ref().and_then(|s| s.presenter_plan.as_ref()).map(|p| &p.presenter), Some(&retina));

    // Advance to slide 1 before swapping.
    let doc = h.state().session.active().unwrap().doc.clone();
    {
        let show = h.state_mut().show.as_mut().unwrap();
        let action = show.state.goto(&doc, 1);
        assert!(show.state.slide == 1);
        let _ = action;
        show.presenter_viewport = Some(egui::ViewportId::from_hash_of("old-presenter"));
        show.presenter_placed = true;
        show.presenter_fullscreen = true;
    }

    // Trigger SwapDisplays while root is fullscreen on LG.
    let scheme = craft::behavior::ZoomScheme::PHOTOSHOP;
    let zoom = crate::show::ShowZoomInputs {
        size: craft::behavior::kurbo::Size::new(doc.slide_size.width, doc.slide_size.height),
        pixels_per_point: 1.0,
        scheme: &scheme,
    };
    let keep = crate::show::commands::run_command(
        h.state_mut().show.as_mut().unwrap(),
        &doc,
        1.0,
        crate::show::commands::ShowCommands::SwapDisplays,
        crate::show::commands::ShowWindow::Presenter,
        &zoom,
    );
    assert!(keep);
    {
        let show = h.state().show.as_ref().unwrap();
        assert_eq!(show.presenter_plan.as_ref().map(|p| &p.audience), Some(&retina));
        assert_eq!(show.presenter_plan.as_ref().map(|p| &p.presenter), Some(&lg));
        assert!(show.presenter_viewport.is_none() && !show.presenter_placed && !show.presenter_fullscreen);
        assert!(show.is_moving_displays());
    }

    // While OS still reports fullscreen on LG, exit fullscreen first and do not move yet.
    set_root(&mut h, editor_pos, editor_size, true);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(false)), "swap must exit fullscreen first: {cmds:?}");
    assert!(!cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(_))), "must not move before exiting fullscreen: {cmds:?}");

    // Once OS reports fullscreen exited, move root to Retina.
    let retina_target = crate::show::audience_target_pos(&retina);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - retina_target).length() < 0.5)),
        "expected move to swapped audience display {retina_target:?}: {cmds:?}"
    );
    assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "must not fullscreen before arriving on Retina: {cmds:?}");

    // Once OS reports root arrived on Retina, enter fullscreen there and keep slide 1.
    set_root(&mut h, retina_target, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "expected fullscreen on Retina after swap: {cmds:?}");
    assert_eq!(h.state().show.as_ref().map(|s| s.state.slide), Some(1), "slide index must survive display swap");

    // Exiting the show after swapping restores the editor back to its original LG rect.
    h.state_mut().show = None;
    set_root(&mut h, retina_target, editor_size, true);
    h.run_steps(1);
    set_root(&mut h, retina_target, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - editor_pos).length() < 0.5)),
        "expected editor restored to original LG position {editor_pos:?}: {cmds:?}"
    );
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::InnerSize(s) if (*s - editor_size).length() < 0.5)),
        "expected editor restored to original size {editor_size:?}: {cmds:?}"
    );
}
