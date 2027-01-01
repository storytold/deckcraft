//! Record view shell: state machine, layout, and the kittest behaviour of its sections.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use deckcraft_model::Presentation;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::*;
use serde_json::json;

fn doc_with(slides: usize) -> Arc<Presentation> {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    session.active().unwrap().doc.clone()
}

/// Recording two slides in separate takes without leaving the Record view keeps the first take:
/// a stopped take is finalized before the next take clears its buffers.
#[test]
fn a_second_take_keeps_the_stopped_first_take() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    let mut rec = RecordView::default();

    assert!(super::toggle_record(&mut app, &mut show, &mut rec, 0.0));
    assert_eq!(rec.status, RecordStatus::Recording);
    show.record_test_strokes(1);
    assert!(super::toggle_record(&mut app, &mut show, &mut rec, 3.0));
    assert_eq!(rec.status, RecordStatus::Idle);

    // Slide B: starting the second take finalizes the stopped take on slide A first.
    show.apply_with_source(deckcraft_anim::ShowAction::Slide(1), &doc, 4.0, Some(0));
    assert!(super::toggle_record(&mut app, &mut show, &mut rec, 5.0));
    assert_eq!(rec.status, RecordStatus::Recording);
    let state = app.session.active().unwrap();
    let saved = state.doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Ink { .. }));
    assert!(saved, "the stopped take on slide 0 was saved before the new take began");
}

#[test]
fn the_capture_clock_starts_pauses_resumes_and_stops() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let mut rec = RecordView::default();
    assert_eq!(rec.status, RecordStatus::Idle);
    rec.start(&mut show, 10.0);
    assert_eq!(rec.status, RecordStatus::Recording);
    assert!(rec.captured, "a take that started is saved when the view closes");
    assert!((rec.elapsed(13.0) - 3.0).abs() < 1e-9);
    rec.pause(&mut show, 13.0);
    assert_eq!(rec.status, RecordStatus::Paused);
    assert!((rec.elapsed(30.0) - 3.0).abs() < 1e-9, "a paused clock does not move");
    rec.resume(&mut show, 30.0);
    assert_eq!(rec.status, RecordStatus::Recording);
    assert!((rec.elapsed(32.0) - 5.0).abs() < 1e-9, "the pause is not counted");
    rec.stop(&mut show, 32.0);
    assert_eq!(rec.status, RecordStatus::Idle);
    assert!((rec.elapsed(99.0) - 5.0).abs() < 1e-9, "a stopped clock keeps its value");
}

#[test]
fn record_toggles_from_idle_and_pause_needs_a_take() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let mut rec = RecordView::default();
    // Pause does nothing before the first take.
    rec.pause(&mut show, 1.0);
    assert_eq!(rec.status, RecordStatus::Idle);
    rec.toggle_record(&mut show, 2.0);
    assert_eq!(rec.status, RecordStatus::Recording);
    rec.toggle_record(&mut show, 3.0);
    assert_eq!(rec.status, RecordStatus::Idle);
}

#[test]
fn reset_and_undo_move_the_clock() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let mut rec = RecordView::default();
    rec.start(&mut show, 100.0);
    assert!((rec.elapsed(105.0) - 5.0).abs() < 1e-9);
    rec.reset(105.0);
    assert!(rec.elapsed(105.0) < 1e-9, "Reset zeroes the clock");
    assert!(rec.undo(106.0));
    // The clock kept running for the second between Reset and Undo, so the restored run is 5 + 1
    // at 106 and 7 a second later.
    assert!((rec.elapsed(106.0) - 6.0).abs() < 1e-9, "Undo restores the elapsed time plus the time since Reset");
    assert!((rec.elapsed(107.0) - 7.0).abs() < 1e-9, "and the clock runs on from there");
    assert!(!rec.undo(108.0), "one Undo per Reset");
}

#[test]
fn the_shell_geometry_matches_the_powerpoint_layout() {
    let doc = doc_with(3);
    let rec = RecordView::default();
    let full = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1920.0, 1200.0));
    let layout = layout(full, &doc, &rec);
    assert!(layout.top.min.y < 80.0 && layout.top.width() > 800.0, "floating top bar");
    assert!(layout.notes.min.y >= layout.top.max.y, "notes below the top bar");
    assert!(layout.slide.min.y >= layout.notes.max.y, "slide below the notes");
    assert!((layout.bottom.max.y - full.max.y).abs() < 1e-6, "bottom strip reaches the window bottom");
    assert!(layout.slide.width() > 0.0 && layout.slide.height() > 0.0);
    assert!(layout.slide.contains_rect(layout.camera), "cameo bubble sits on the slide");
    assert!(layout.camera.center().x > layout.slide.center().x && layout.camera.center().y > layout.slide.center().y, "bottom-right");
    assert!(layout.views.max.x < layout.bottom.max.x, "Views menu inside the bottom strip");
    assert!(layout.camera_preview.max.x <= layout.views.min.x, "preview icon left of Views");
    assert!(layout.next.is_none(), "only Presenter view reserves a next-slide strip");
}

#[test]
fn view_kind_resizes_the_notes_and_reserves_the_next_strip() {
    let doc = doc_with(3);
    let full = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1920.0, 1200.0));
    let mut rec = RecordView::default();
    let tele = layout(full, &doc, &rec);
    rec.view = views::ViewKind::Presenter;
    let presenter = layout(full, &doc, &rec);
    rec.view = views::ViewKind::Slide;
    let slide_only = layout(full, &doc, &rec);
    assert!(tele.notes.height() > presenter.notes.height());
    assert_eq!(slide_only.notes.height(), 0.0, "Slide view hides the script");
    assert!(presenter.next.is_some(), "Presenter view has a next-slide strip");
    assert!(presenter.next.unwrap().max.y <= presenter.notes.max.y);
}

fn session_with(slides: usize) -> deckcraft_engine::Session {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    session
}

fn harness(session: deckcraft_engine::Session) -> Harness<'static, SlideApp> {
    crate::test_harness::harness_ui(
        session,
        crate::Services::default(),
        Harness::builder().with_size(vec2(1600.0, 1000.0)).with_step_dt(0.05),
        |app| app.ui.presenter_view = false,
    )
}

fn open_record(h: &mut Harness<'static, SlideApp>, slide: usize) {
    h.state_mut().start_show(slide, false);
    h.state_mut().show.as_mut().unwrap().record = true;
    h.run_steps(3);
}

#[test]
fn record_and_stop_are_wired_to_show_record() {
    let mut h = harness(session_with(2));
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Idle);
    h.get_by_label("Record").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording);
    assert!(h.state().show.as_ref().unwrap().record_view.captured, "the take is marked");
    // The button is named after what it does: a running take offers Stop.
    h.get_by_label("Stop").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Idle);
}

#[test]
fn pause_and_resume_are_buttons_on_the_top_bar() {
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(3);
    h.get_by_label("Pause").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Paused);
    h.get_by_label("Resume").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording);
}

#[test]
fn the_bottom_chevrons_navigate_the_show() {
    let mut h = harness(session_with(3));
    open_record(&mut h, 0);
    h.get_by_label("Next slide").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 1);
    h.get_by_label("Previous slide").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 0);
}

#[test]
fn the_notes_pane_shows_the_current_slides_script_and_its_size_controls() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.notes", &json!({"index": 0, "text": "Open with the market chart"})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.notes", &json!({"index": 1, "text": "Then the roadmap"})).unwrap();
    let mut h = harness(session);
    open_record(&mut h, 0);
    // The script is the editor's value; its accessible label is only the empty-state hint.
    let script = |h: &Harness<'static, SlideApp>| h.get_by_role(egui::accesskit::Role::MultilineTextInput).value().unwrap_or_default();
    assert!(script(&h).contains("Open with the market chart"), "slide 1 notes: {}", script(&h));
    assert!(!script(&h).contains("Then the roadmap"), "not the next slide's notes: {}", script(&h));
    let before = h.state().show.as_ref().unwrap().record_view.notes_px;
    h.get_by_label("A+").click();
    h.run_steps(2);
    assert!(h.state().show.as_ref().unwrap().record_view.notes_px > before);
    h.get_by_label("A−").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.notes_px, before);
}

#[test]
fn the_ink_bar_selects_tools_and_colours() {
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    h.get_by_label("Highlighter").click();
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.record_view.ink.tool, InkTool::Highlighter);
    assert!(show.pen, "the shell turns the show's pen on for an ink tool");
    h.get_by_label("Ink colour 4 Red").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.ink.color, 3);
    h.get_by_label("Pen").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.ink.tool, InkTool::Pen);
    h.get_by_label("Eraser").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.ink.tool, InkTool::Eraser);
    assert!(!h.state().show.as_ref().unwrap().pen, "Eraser leaves the pen capture off");
}

#[test]
fn the_views_menu_switches_layouts() {
    let mut h = harness(session_with(2));
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.view, views::ViewKind::Teleprompter);
    h.get_by_label("Views").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Slide").click();
    h.run_steps(2);
    let rec = &h.state().show.as_ref().unwrap().record_view;
    assert_eq!(rec.view, views::ViewKind::Slide);
    assert!(!rec.notes_open, "Slide view hides the notes");
}

#[test]
fn devices_report_unavailable_instead_of_faking_success() {
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
    // The buttons are disabled without a host, so a click cannot turn a missing camera on.
    h.get_by_label("Camera").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
}

#[test]
fn a_shell_snapshot() {
    let mut h = harness(session_with(3));
    open_record(&mut h, 0);
    h.snapshot("record_window_shell");
}

fn harness_at(session: deckcraft_engine::Session, width: f32, height: f32) -> Harness<'static, SlideApp> {
    crate::test_harness::harness_ui(
        session,
        crate::Services::default(),
        Harness::builder().with_size(vec2(width, height)).with_step_dt(0.05),
        |app| app.ui.presenter_view = false,
    )
}

/// #1836 review: at supported narrow widths every right-hand Record top-bar control stays inside
/// the bar, clear of the clock, and the enabled ones respond to clicks.
#[test]
fn the_top_bar_controls_fit_and_work_at_narrow_widths() {
    use egui::accesskit::Role;
    for (width, height) in [(900.0, 560.0), (1024.0, 700.0)] {
        let mut h = harness_at(session_with(2), width, height);
        open_record(&mut h, 0);
        let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
        let doc = h.state().session.active().unwrap().doc.clone();
        let top = layout(full, &doc, &h.state().show.as_ref().unwrap().record_view).top;
        let clock = h.get_by_role(Role::Timer).rect();
        assert!(top.contains_rect(clock), "{width}: clock inside the top bar: {clock:?} in {top:?}");
        let controls = [
            (Role::Button, "Pause"),
            (Role::Button, "Record"),
            (Role::Button, "Reset"),
            (Role::Button, "Undo"),
            (Role::Button, "Export ›"),
            (Role::Button, "More"),
            (Role::CheckBox, "Screen recording"),
            (Role::CheckBox, "Microphone"),
            (Role::CheckBox, "Camera"),
        ];
        let mut placed: Vec<(&str, Rect)> = Vec::new();
        for (role, label) in controls {
            let node = h.query_by_role_and_label(role, label).unwrap_or_else(|| panic!("{label} missing at {width}"));
            let rect = node.rect();
            assert!(top.contains_rect(rect), "{width}: {label} clipped: {rect:?} outside {top:?}");
            assert!(full.contains_rect(rect), "{width}: {label} outside the window: {rect:?}");
            assert!(!rect.intersects(clock), "{width}: {label} overlaps the clock: {rect:?} vs {clock:?}");
            for (other, other_rect) in &placed {
                assert!(!rect.intersects(*other_rect), "{width}: {label} overlaps {other}: {rect:?} vs {other_rect:?}");
            }
            placed.push((label, rect));
        }

        h.get_by_role_and_label(Role::Button, "Record").click();
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording);
        h.get_by_role_and_label(Role::Button, "Pause").click();
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Paused);
        h.get_by_role_and_label(Role::Button, "Resume").click();
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording);
        h.get_by_role_and_label(Role::Button, "Reset").click();
        h.run_steps(2);
        assert!(h.state().show.as_ref().unwrap().record_view.undo_elapsed.is_some());
        h.get_by_role_and_label(Role::Button, "Undo").click();
        h.run_steps(2);
        assert!(h.state().show.as_ref().unwrap().record_view.undo_elapsed.is_none());
        h.get_by_role_and_label(Role::Button, "Stop").click();
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Idle);
        h.get_by_role_and_label(Role::Button, "Export ›").click();
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().record_view.pending, Some(RecordCommand::Export));
        h.get_by_role_and_label(Role::Button, "More").click();
        h.run_steps(2);
        assert!(h.state().show.as_ref().unwrap().record_view.more_open, "More opens its menu");
    }
}

#[test]
fn closing_the_record_view_commits_its_captured_take() {
    use egui::accesskit::Role;
    let mut h = harness(session_with(2));
    open_record(&mut h, 0);
    h.get_by_role_and_label(Role::Button, "Record").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Stop").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "‹ Edit").click();
    h.run_steps(4);
    assert!(h.state().show.is_none(), "closing the Record view leaves the show");
    let transition = h.state().session.active().unwrap().doc.slides[0].transition.clone();
    let after = transition.and_then(|t| t.advance_after_ms);
    assert!(after.is_some_and(|ms| ms > 0), "the captured take was saved: {after:?}");
}

#[test]
fn a_failed_take_commit_keeps_the_record_view_and_take_open() {
    use egui::accesskit::Role;
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    h.get_by_role_and_label(Role::Button, "Record").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Stop").click();
    h.run_steps(3);
    {
        let show = h.state_mut().show.as_mut().unwrap();
        // One `ink.stroke` command per recorded stroke takes the take past the batch limit.
        show.record_test_strokes(10_001);
    }
    h.get_by_role_and_label(Role::Button, "‹ Edit").click();
    h.run_steps(4);
    assert!(h.state().show.is_some(), "a total save failure keeps the Record view open");
    assert!(h.state().show.as_ref().unwrap().has_unsaved_take(), "the take remains retryable");
    let status = h.state().status.as_ref().map(|(m, _)| m.clone()).unwrap_or_default();
    assert!(status.contains("could not be saved"), "the failure is reported: {status}");
    assert!(h.state().session.active().unwrap().doc.slides[0].transition.is_none(), "nothing was committed");
}

fn recorded_show_app(slides: usize) -> SlideApp {
    let mut app = crate::test_harness::test_app(session_with(slides), crate::Services::default());
    app.start_show(0, false);
    let show = app.show.as_mut().expect("the show started");
    show.record = true;
    show.record_view.captured = true;
    show.begin_recording(0.0);
    show.end_take_timing(1.0);
    show.end_recording();
    app
}

#[test]
fn show_end_commits_a_captured_take_once() {
    let mut app = recorded_show_app(1);
    app.run("show.end", json!({})).expect("show.end saves the take and closes");
    assert!(app.show.is_none(), "the show ended");
    assert_eq!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1000),
        "the captured timing reached the deck"
    );

    let mut app = recorded_show_app(1);
    let mut show = app.show.take().expect("the show");
    let first = crate::show::finalize_show_take(&mut app, &mut show, 1.0).expect("first save");
    assert!(first.commands > 0, "the first finalizer saves the take");
    let second = crate::show::finalize_show_take(&mut app, &mut show, 1.0).expect("second save");
    assert_eq!(second.commands, 0, "a committed take is not saved a second time");
}

#[test]
fn show_end_keeps_the_show_and_take_when_the_take_cannot_be_saved() {
    let mut app = recorded_show_app(1);
    {
        let show = app.show.as_mut().unwrap();
        show.record_test_strokes(10_001);
    }
    let err = app.run("show.end", json!({})).expect_err("the oversized take cannot be saved");
    assert!(err.contains("could not be saved"), "{err}");
    assert!(app.show.is_some(), "show.end must not drop an unsaved take");
    assert!(app.show.as_ref().unwrap().has_unsaved_take());
    assert!(app.session.active().unwrap().doc.slides[0].transition.is_none());
}

#[test]
fn pause_and_resume_do_not_sum_one_visits_cumulative_timing_twice() {
    let mut app = crate::test_harness::test_app(session_with(1), crate::Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
        show.pause_recording(2.0);
        show.end_take_timing(2.0);
        show.resume_recording(7.0);
        show.end_take_timing(10.0);
        show.end_recording();
    }
    app.run("show.end", json!({})).expect("show.end saves the take");
    assert_eq!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(5000),
        "the 5 seconds of active capture are saved once, not 2 + 5"
    );
}

#[test]
fn a_partially_failed_take_rolls_back_and_keeps_the_take() {
    let mut app = recorded_show_app(1);
    {
        let show = app.show.as_mut().unwrap();
        // The points exceed the engine's coordinate bound, so `ink.stroke` fails after the
        // clear and timing entries already ran.
        show.recorded.push((0, vec![(2.0e7, 0.0), (3.0e7, 0.0)], crate::show::InkMode::Pen, deckcraft_color::Rgba::rgb(0, 0, 0), 2.0, 0));
    }
    let err = app.run("show.end", json!({})).expect_err("the replacement cannot be completed");
    assert!(err.contains("could not be saved"), "{err}");
    assert!(app.show.is_some(), "show.end keeps the show");
    assert!(app.show.as_ref().unwrap().has_unsaved_take(), "the take stays retryable");
    assert!(app.session.active().unwrap().doc.slides[0].transition.is_none(), "the atomic batch rolled back the clear and timing it had applied");
}
