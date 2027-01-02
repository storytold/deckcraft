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
        show.presenter_placement = crate::show::PresenterPlacement::Pending;
        show.presenter_place_waits = 0;
        show.presenter_move_sent = false;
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
    assert!(h.state().show.as_ref().is_some_and(|s| s.presenter_placement == crate::show::PresenterPlacement::Fullscreen));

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
    assert!(
        h.state().show.as_ref().is_some_and(|s| s.presenter_plan.is_none() && s.presenter_placement == crate::show::PresenterPlacement::Unplaced)
    );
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
        show.presenter_placement = crate::show::PresenterPlacement::Fullscreen;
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
        assert!(show.presenter_viewport.is_none() && show.presenter_placement == crate::show::PresenterPlacement::Pending);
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

#[test]
fn restart_while_fullscreen_on_wrong_display_exits_moves_and_preserves_restore() {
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

    // Start editor on external LG so the initial show saves editor_restore.
    let editor_pos = egui::pos2(100.0, 80.0);
    let editor_size = egui::vec2(1440.0, 900.0);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    let saved = h.state().editor_restore.expect("editor_restore captured");

    // Simulate restarting a dual-display show while root is still fullscreen on Retina (the wrong display).
    let retina_pos = crate::show::audience_target_pos(&retina);
    h.state_mut().show = None;
    h.state_mut().start_show(0, false);
    set_root(&mut h, retina_pos, editor_size, true);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(false)), "must exit fullscreen on wrong display: {cmds:?}");
    assert!(!cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(_))), "must not move before exiting fullscreen: {cmds:?}");
    assert!(h.state().show.as_ref().is_some_and(crate::show::Show::is_moving_displays));
    assert_eq!(h.state().editor_restore, Some(saved), "restart while fullscreen must preserve saved editor geometry");

    // Once OS reports fullscreen exited, move root to LG before re-entering fullscreen.
    let lg_target = crate::show::audience_target_pos(&lg);
    set_root(&mut h, retina_pos, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - lg_target).length() < 0.5)),
        "expected move to audience display {lg_target:?}: {cmds:?}"
    );
    assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "must not fullscreen before arriving on LG: {cmds:?}");

    // Once root arrives on LG, enter fullscreen there with Presenter View planned on Retina.
    set_root(&mut h, lg_target, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "expected fullscreen once on LG: {cmds:?}");
    assert_eq!(h.state().show.as_ref().and_then(|s| s.presenter_plan.as_ref()).map(|p| &p.audience), Some(&lg));
    assert_eq!(h.state().show.as_ref().and_then(|s| s.presenter_plan.as_ref()).map(|p| &p.presenter), Some(&retina));
}

#[test]
fn presenter_view_move_timeout_does_not_fullscreen_over_audience() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg, retina]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    let wrong_rect = egui::Rect::from_min_size(egui::pos2(100.0, 80.0), egui::vec2(1440.0, 900.0));
    {
        let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
        info.inner_rect = Some(wrong_rect);
        info.outer_rect = Some(wrong_rect);
        info.fullscreen = Some(false);
    }
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    h.run_steps(1);
    let vp = h.state().show.as_ref().and_then(|s| s.presenter_viewport).expect("presenter viewport opened");
    {
        let show = h.state_mut().show.as_mut().unwrap();
        show.presenter_placement = crate::show::PresenterPlacement::Pending;
        show.presenter_place_waits = 0;
        show.presenter_move_sent = false;
    }

    for _ in 0..=crate::show::MAX_DISPLAY_WAIT_FRAMES {
        h.input_mut().viewports.entry(vp).or_default().outer_rect = Some(wrong_rect);
        h.input_mut().viewports.entry(vp).or_default().inner_rect = Some(wrong_rect);
        h.run_steps(1);
        let cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
        assert!(
            !cmds.contains(&egui::ViewportCommand::Fullscreen(true)),
            "timed-out move must not fullscreen Presenter View over audience: {cmds:?}"
        );
    }
    let show = h.state().show.as_ref().unwrap();
    assert!(
        matches!(show.presenter_placement, crate::show::PresenterPlacement::Failed(_)),
        "timeout must transition to Failed without claiming placed/fullscreen, got {:?}",
        show.presenter_placement
    );
}

#[test]
fn root_never_exits_fullscreen_fails_conservatively() {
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
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);

    // Swap displays while root is stuck in fullscreen on LG.
    let doc = h.state().session.active().unwrap().doc.clone();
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

    for _ in 0..=crate::show::MAX_FULLSCREEN_EXIT_FRAMES {
        set_root(&mut h, editor_pos, editor_size, true);
        h.run_steps(1);
        let cmds = root_cmds(&h);
        assert!(
            !cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(_))),
            "must not emit OuterPosition while root is still fullscreen: {cmds:?}"
        );
    }

    // Run one extra pass so presenter_pass runs after display_move finishes.
    set_root(&mut h, editor_pos, editor_size, true);
    h.run_steps(1);
    let show = h.state().show.as_ref().unwrap();
    assert!(matches!(show.display_move, crate::show::DisplayMove::Done), "expected Done after exit timeout");
    assert!(show.presenter_plan.is_none(), "expected presenter_plan cleared after exit timeout");
    assert!(
        matches!(show.presenter_placement, crate::show::PresenterPlacement::Failed(_)),
        "Presenter View must fail closed after exit timeout, got {:?}",
        show.presenter_placement
    );
    if let Some(vp) = show.presenter_viewport {
        let cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
        assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "Presenter View must not fullscreen over stuck root: {cmds:?}");
    }
}

#[test]
fn root_never_moves_to_audience_display_fails_conservatively() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg, retina]);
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

    // Start editor on Retina; dual-display show tries to move root to LG, which ignores the move.
    let editor_pos = egui::pos2(240.0, 1100.0);
    let editor_size = egui::vec2(1200.0, 800.0);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);

    // Initial Pending step + wait past MAX_DISPLAY_WAIT_FRAMES while root stays on Retina.
    for _ in 0..=crate::show::MAX_DISPLAY_WAIT_FRAMES + 1 {
        set_root(&mut h, editor_pos, editor_size, false);
        h.run_steps(1);
    }

    // Run one extra pass so presenter_pass executes with display_move == Done.
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    let show = h.state().show.as_ref().unwrap();
    assert!(matches!(show.display_move, crate::show::DisplayMove::Done), "expected Done after move timeout");
    assert!(show.presenter_plan.is_none(), "expected presenter_plan cleared after move timeout");
    assert!(
        matches!(show.presenter_placement, crate::show::PresenterPlacement::Failed(_)),
        "Presenter View must fail closed after move timeout, got {:?}",
        show.presenter_placement
    );
    if let Some(vp) = show.presenter_viewport {
        let cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
        assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "Presenter View must not fullscreen on root display: {cmds:?}");
    }
}

#[test]
fn restore_editor_move_timeout_does_not_maximize_on_wrong_display() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg.clone(), retina]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    let set_root = |h: &mut egui_kittest::Harness<'static, crate::SlideApp>, pos: egui::Pos2, size: egui::Vec2, fullscreen: bool, maximized: bool| {
        let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
        let rect = egui::Rect::from_min_size(pos, size);
        info.inner_rect = Some(rect);
        info.outer_rect = Some(rect);
        info.fullscreen = Some(fullscreen);
        info.maximized = Some(maximized);
    };
    let root_cmds = |h: &egui_kittest::Harness<'static, crate::SlideApp>| -> Vec<egui::ViewportCommand> {
        h.output().viewport_output.get(&egui::ViewportId::ROOT).into_iter().flat_map(|v| v.commands.clone()).collect()
    };

    // Start editor maximized on Retina so editor_restore captures maximized: true.
    let editor_pos = egui::pos2(240.0, 1100.0);
    let editor_size = egui::vec2(1200.0, 800.0);
    set_root(&mut h, editor_pos, editor_size, false, true);
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    set_root(&mut h, editor_pos, editor_size, false, true);
    h.run_steps(1);
    assert!(h.state().editor_restore.is_some_and(|s| s.maximized), "expected maximized editor_restore saved");

    // Exit show while root stays stuck on LG (the audience display) past MAX_DISPLAY_WAIT_FRAMES.
    let lg_pos = crate::show::audience_target_pos(&lg);
    h.state_mut().show = None;
    for _ in 0..=crate::show::MAX_DISPLAY_WAIT_FRAMES + 1 {
        set_root(&mut h, lg_pos, editor_size, false, false);
        h.run_steps(1);
        let cmds = root_cmds(&h);
        assert!(
            !cmds.contains(&egui::ViewportCommand::Maximized(true)),
            "must not maximize editor on the wrong display after restore timeout: {cmds:?}"
        );
    }
    assert!(h.state().editor_restore.is_none(), "expected editor_restore cleared after timeout");
}

#[test]
fn missing_positions_fails_closed_without_fullscreen_or_notes() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg, retina]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| {
            platform.install.window_system = system;
            platform.install.shell_info.backend = craft::host::target::Backend::Wayland;
        },
    );
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert!(show.presenter_plan.is_none(), "missing positions must not create a placement plan");
    assert!(
        matches!(show.presenter_placement, crate::show::PresenterPlacement::Failed(_)),
        "missing positions must fail closed, got {:?}",
        show.presenter_placement
    );
    for vp in [egui::ViewportId::ROOT].into_iter().chain(show.presenter_viewport) {
        let cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
        assert!(!cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "must not fullscreen with missing positions: {cmds:?}");
    }
}

#[test]
fn second_show_after_restore_sent_resets_progress_and_hides_editor_while_pending() {
    use egui_kittest::kittest::Queryable;

    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg.clone(), retina]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        move |platform| platform.install.window_system = system,
    );
    let set_root = |h: &mut egui_kittest::Harness<'static, crate::SlideApp>, pos: egui::Pos2, size: egui::Vec2, fullscreen: bool, maximized: bool| {
        let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
        let rect = egui::Rect::from_min_size(pos, size);
        info.inner_rect = Some(rect);
        info.outer_rect = Some(rect);
        info.fullscreen = Some(fullscreen);
        info.maximized = Some(maximized);
    };
    let root_cmds = |h: &egui_kittest::Harness<'static, crate::SlideApp>| -> Vec<egui::ViewportCommand> {
        h.output().viewport_output.get(&egui::ViewportId::ROOT).into_iter().flat_map(|v| v.commands.clone()).collect()
    };

    let editor_pos = egui::pos2(240.0, 1100.0);
    let editor_size = egui::vec2(1200.0, 800.0);
    let lg_pos = crate::show::audience_target_pos(&lg);

    // Show 1 captures maximized editor_restore on Retina and starts moving to LG.
    set_root(&mut h, editor_pos, editor_size, false, true);
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    set_root(&mut h, editor_pos, editor_size, false, true);
    h.run_steps(1);

    // End Show 1 on LG (non-fullscreen) so restore_editor sends OuterPosition and sets sent=true.
    h.state_mut().show = None;
    set_root(&mut h, lg_pos, editor_size, false, false);
    h.run_steps(1);
    h.state_mut().editor_restore.as_mut().expect("maximized restore still pending").wait_frames = 5;
    assert!(h.state().editor_restore.is_some_and(|s| s.sent && s.wait_frames == 5));

    // Show 2 starts before maximize finishes; saved restore progress must reset.
    h.state_mut().start_show(0, false);
    set_root(&mut h, lg_pos, editor_size, false, false);
    h.run_steps(1);
    let saved = h.state().editor_restore.expect("editor_restore preserved across second show");
    assert!(!saved.sent && saved.wait_frames == 0, "second show must reset restore progress, got {saved:?}");

    // Exit Show 2 while still fullscreen on LG: editor must stay hidden while restore is pending.
    h.state_mut().show = None;
    set_root(&mut h, lg_pos, editor_size, true, false);
    h.run_steps(1);
    assert!(h.state().editor_restore.is_some());
    assert!(h.query_by_label("Ribbon").is_none(), "editor ribbon must stay hidden while restore is pending");

    // Once fullscreen exits on LG, restore_editor must re-send OuterPosition and InnerSize.
    set_root(&mut h, lg_pos, editor_size, false, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - editor_pos).length() < 0.5)),
        "expected restore OuterPosition re-sent after second show: {cmds:?}"
    );
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::InnerSize(s) if (*s - editor_size).length() < 0.5)),
        "expected restore InnerSize re-sent after second show: {cmds:?}"
    );
}

#[test]
fn presenter_body_hides_notes_when_pending_or_failed() {
    use crate::presenter_view::{NextPic, PresenterModel, PresenterSurface, PreviewPic, presenter_body};
    use crate::show::commands::ShowCommands;
    use craft::ui::runtime::commands::CommandSet as _;
    use craft::ui::runtime::env::{RootEnv, WindowKey};
    use craft::ui::runtime::frame::FrameInput;
    use craft::ui::shell::{AppShell, embed};
    use egui_kittest::kittest::Queryable;

    let notes = deckcraft_model::text::TextBody::from_text("SECRET NOTES");
    for surface in [PresenterSurface::Pending, PresenterSurface::Failed("placement timed out")] {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 600.0))
            .with_context_setup(|ctx| {
                let install = craft::ui::runtime::InstallSpec::new(Default::default(), std::sync::Arc::new(craft::window::system::NoWindows));
                embed::install(ctx, install, &crate::app::ui_fonts()).unwrap();
                embed::before_input(ctx, |_| FrameInput::new(RootEnv::default()));
            })
            .build_ui(|ui| {
                let pictures = Vec::new();
                let mut out = Vec::new();
                AppShell::new(WindowKey::main())
                    .page(
                        true,
                        ShowCommands::SCOPE,
                        |_| None,
                        |ui, cx, ()| {
                            let model = PresenterModel {
                                aspect: 16.0 / 9.0,
                                slide: 0,
                                total: 1,
                                ended: false,
                                elapsed: 0.0,
                                paused: false,
                                notes: &notes,
                                notes_px: 18.0,
                                blank: None,
                                grid: false,
                                zoom_armed: false,
                                zoomed: false,
                                zoom_frame: None,
                                current: PreviewPic::Pending,
                                next: NextPic::End,
                                slides: crate::show::GridSource::Pictures(&pictures),
                                can_swap_displays: true,
                                placement: surface,
                            };
                            presenter_body(ui, cx, &model, &mut out);
                        },
                    )
                    .show(ui, &mut ());
            });
        h.run_steps(1);
        assert!(h.query_by_label("SECRET NOTES").is_none(), "notes leaked in {surface:?}");
        assert!(h.query_by_label("Notes").is_none(), "notes header shown in {surface:?}");
        assert!(h.query_by_label("Swap Displays").is_none(), "Swap Displays shown in {surface:?}");
        if matches!(surface, PresenterSurface::Failed(_)) {
            assert!(h.query_by_label("Presenter View placement failed").is_some());
            assert!(h.query_by_label("placement timed out").is_some());
            assert!(h.query_by_label("End Show").is_some());
        }
    }
}

#[test]
fn presenter_view_still_moves_after_initial_missing_facts() {
    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg, retina.clone()]);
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
    h.run_steps(1);
    let vp = h.state().show.as_ref().and_then(|s| s.presenter_viewport).expect("presenter viewport opened");
    {
        let show = h.state_mut().show.as_mut().unwrap();
        show.presenter_placement = crate::show::PresenterPlacement::Pending;
        show.presenter_place_waits = 0;
        show.presenter_move_sent = false;
    }

    // Two frames with unreadable viewport facts increment presenter_place_waits without consuming the move attempt.
    for _ in 0..2 {
        let info = h.input_mut().viewports.entry(vp).or_default();
        info.outer_rect = None;
        info.inner_rect = None;
        h.run_steps(1);
    }
    {
        let show = h.state().show.as_ref().unwrap();
        assert!(show.presenter_place_waits >= 1, "expected missing facts to increment wait counter");
        assert!(!show.presenter_move_sent, "missing facts must not mark corrective move as sent");
    }

    // First readable out-of-place position must still emit SetOuterPosition toward Retina.
    let target_rect = crate::show::presenter_window_rect(&retina);
    {
        let info = h.input_mut().viewports.entry(vp).or_default();
        info.outer_rect = Some(editor_rect);
        info.inner_rect = Some(editor_rect);
    }
    h.run_steps(1);
    let vp_cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
    assert!(
        vp_cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - target_rect.min).length() < 0.5)),
        "expected corrective move to {target_rect:?} after initial missing facts, got {vp_cmds:?}"
    );
    assert!(h.state().show.as_ref().is_some_and(|s| s.presenter_move_sent));

    // Once Presenter View reports landing on Retina, it enters fullscreen.
    {
        let info = h.input_mut().viewports.entry(vp).or_default();
        info.outer_rect = Some(target_rect);
        info.inner_rect = Some(target_rect);
    }
    h.run_steps(1);
    let vp_cmds: Vec<_> = h.output().viewport_output.get(&vp).into_iter().flat_map(|v| v.commands.clone()).collect();
    assert!(vp_cmds.contains(&egui::ViewportCommand::Fullscreen(true)), "expected Presenter View fullscreen: {vp_cmds:?}");
    assert!(h.state().show.as_ref().is_some_and(|s| s.presenter_placement == crate::show::PresenterPlacement::Fullscreen));
}

#[test]
fn restore_editor_waits_for_non_maximized_move_and_retains_geometry_past_fullscreen_exit_poll_limit() {
    use egui_kittest::kittest::Queryable;

    let lg = monitor("LG FULL HD", [0, 0], [1920, 1080], 1.0);
    let retina = monitor("Built-in Retina Display", [446, 2160], [2940, 1912], 2.0);
    let system = Arc::new(FakeSystem::default());
    system.set_monitors(vec![lg.clone(), retina]);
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
        info.maximized = Some(false);
    };
    let root_cmds = |h: &egui_kittest::Harness<'static, crate::SlideApp>| -> Vec<egui::ViewportCommand> {
        h.output().viewport_output.get(&egui::ViewportId::ROOT).into_iter().flat_map(|v| v.commands.clone()).collect()
    };

    let editor_pos = egui::pos2(240.0, 1100.0);
    let editor_size = egui::vec2(1200.0, 800.0);
    let lg_pos = crate::show::audience_target_pos(&lg);

    // (a) Non-maximized editor exits on LG: stay hidden while move is still pending, reveal on arrival.
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    h.state_mut().ui.presenter_view = true;
    h.state_mut().start_show(0, false);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    h.state_mut().show = None;
    set_root(&mut h, lg_pos, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - editor_pos).length() < 0.5)),
        "expected restore OuterPosition({editor_pos:?}): {cmds:?}"
    );
    assert!(h.state().editor_restore.is_some(), "non-maximized restore must stay pending until arrival");
    assert!(h.query_by_label("Ribbon").is_none(), "editor must not draw on audience display before move applies");

    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    assert!(h.state().editor_restore.is_none(), "restore must clear once editor reports arriving");
    assert!(h.query_all_by_label("Ribbon").next().is_some(), "editor ribbon must appear once restore arrives");

    // (b) Fullscreen exit stalls past MAX_FULLSCREEN_EXIT_FRAMES: stop hiding, keep geometry, restore later.
    h.state_mut().start_show(0, false);
    set_root(&mut h, editor_pos, editor_size, false);
    h.run_steps(1);
    h.state_mut().show = None;
    for _ in 0..crate::show::MAX_FULLSCREEN_EXIT_FRAMES + 2 {
        set_root(&mut h, lg_pos, editor_size, true);
        h.run_steps(1);
    }
    let saved = h.state().editor_restore.expect("saved geometry must be retained past fullscreen-exit poll limit");
    assert!(!saved.hides_editor(), "editor must not remain trapped blank after poll limit");

    set_root(&mut h, lg_pos, editor_size, false);
    h.run_steps(1);
    let cmds = root_cmds(&h);
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::OuterPosition(p) if (*p - editor_pos).length() < 0.5)),
        "expected late restore OuterPosition({editor_pos:?}): {cmds:?}"
    );
    assert!(
        cmds.iter().any(|c| matches!(c, egui::ViewportCommand::InnerSize(s) if (*s - editor_size).length() < 0.5)),
        "expected late restore InnerSize({editor_size:?}): {cmds:?}"
    );
}
