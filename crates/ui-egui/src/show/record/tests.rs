//! Record view shell: state machine, layout, and the kittest behaviour of its sections.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use deckcraft_model::Presentation;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};

use super::*;
use serde_json::json;

fn doc_with(slides: usize) -> Arc<Presentation> {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    session.active().unwrap().doc.clone()
}

#[test]
fn erasing_a_staged_stroke_removes_it_from_the_take() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let (w, h) = (doc.slide_size.width, doc.slide_size.height);
    let pts = vec![deckcraft_geom::Point::new(10.0, 10.0), deckcraft_geom::Point::new(50.0, 50.0)];
    show.strokes.push(pts.clone());
    show.stroke_ids.push(Some(1));
    show.ink_strokes.push(crate::show::InkStroke {
        id: Some(1),
        points: pts.iter().map(|p| egui::pos2((p.x / w) as f32, (p.y / h) as f32)).collect(),
        mode: crate::show::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
        at_ms: Some(0),
        in_take: true,
    });
    show.stash_ink(&doc, 0, true, 1.0);
    assert_eq!(show.recorded.len(), 1);
    assert!(show.erase_stroke((30.0, 30.0), w, h));
    assert!(show.recorded.is_empty(), "erasing the visible stroke removes its staged copy too");
}

#[test]
fn erasing_an_earlier_stroke_keeps_a_staged_stroke_over_the_same_points() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let (w, h) = (doc.slide_size.width, doc.slide_size.height);
    let pts = vec![deckcraft_geom::Point::new(10.0, 10.0), deckcraft_geom::Point::new(50.0, 50.0)];
    show.strokes.push(pts.clone());
    show.stroke_ids.push(Some(1));
    show.strokes.push(pts.clone());
    show.stroke_ids.push(Some(2));
    show.ink_strokes.push(crate::show::InkStroke {
        id: Some(2),
        points: pts.iter().map(|p| egui::pos2((p.x / w) as f32, (p.y / h) as f32)).collect(),
        mode: crate::show::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
        at_ms: Some(0),
        in_take: true,
    });
    show.stash_ink(&doc, 0, true, 1.0);
    assert!(show.erase_stroke((30.0, 30.0), w, h));
    assert_eq!(show.strokes.len(), 1, "only the first visible stroke is erased");
    assert_eq!(show.recorded.len(), 1, "the staged stroke at the same points is kept");
}

#[test]
fn erasing_a_staged_stroke_whose_stored_points_were_truncated_removes_it() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let (w, h) = (doc.slide_size.width, doc.slide_size.height);
    let pts: Vec<deckcraft_geom::Point> = (0..5000).map(|i| deckcraft_geom::Point::new(10.0 + f64::from(i % 40), 10.0)).collect();
    show.strokes.push(pts.clone());
    show.stroke_ids.push(Some(1));
    show.ink_strokes.push(crate::show::InkStroke {
        id: Some(1),
        points: pts.iter().take(4096).map(|p| egui::pos2((p.x / w) as f32, (p.y / h) as f32)).collect(),
        mode: crate::show::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
        at_ms: Some(0),
        in_take: true,
    });
    show.stash_ink(&doc, 0, true, 1.0);
    assert_eq!(show.recorded.len(), 1);
    assert!(show.erase_stroke((20.0, 10.0), w, h));
    assert!(show.recorded.is_empty(), "identity removes the truncated staged copy too");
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
    crate::test_harness::harness_with_app(
        session,
        crate::Services::default(),
        Harness::builder().with_size(vec2(1600.0, 1000.0)).with_step_dt(0.05),
        |_| {},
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
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Slide").click();
    h.run_steps(2);
    let rec = &h.state().show.as_ref().unwrap().record_view;
    assert_eq!(rec.view, views::ViewKind::Slide);
    assert!(!rec.notes_open, "Slide view hides the notes");
}

#[test]
fn a_stopped_take_is_saved_before_a_new_recording_starts() {
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(20);
    h.get_by_label("Stop").click();
    h.run_steps(3);
    let show = h.state().show.as_ref().unwrap();
    assert!(show.record_view.captured, "the stopped take is still staged");
    let saved_before = show.record_view.status == RecordStatus::Idle;
    assert!(saved_before);
    let before = h.state().session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms);
    assert!(before.is_none(), "the stopped take is not saved on Stop");
    h.get_by_label("Record").click();
    h.run_steps(3);
    let after = h.state().session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms);
    assert!(after.is_some_and(|ms| ms > 0), "the stopped take's timing was saved before the new take cleared it: {after:?}");
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.record_view.status, RecordStatus::Recording, "the new recording started");
    assert!(show.timings.is_empty(), "the new take starts with empty timing buffers");
}

#[test]
fn device_buttons_expose_their_visible_label_in_the_accessible_name() {
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    h.run_steps(2);
    let mic = h.get_by_label("Microphone — unavailable");
    assert_eq!(mic.accesskit_node().role(), egui::accesskit::Role::CheckBox);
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
fn the_capture_clock_and_recording_status_are_accessible() {
    let mut h = harness(session_with(1));
    open_record(&mut h, 0);
    h.run_steps(2);
    assert_eq!(h.get_by_label("00:00 / 00:00").accesskit_node().role(), egui::accesskit::Role::Label);
    assert_eq!(h.get_by_label("Ready").accesskit_node().role(), egui::accesskit::Role::Label);
    h.get_by_label("Record").click();
    h.run_steps(3);
    assert_eq!(h.get_by_label("Recording").accesskit_node().role(), egui::accesskit::Role::Label);
}

#[test]
fn a_shell_snapshot() {
    let mut h = harness(session_with(3));
    open_record(&mut h, 0);
    h.snapshot("record_window_shell");
}

/// A Pause and a Resume in one frame leave capture running: the take is not settled, so the
/// later Stop still stages the post-resume stroke and the final capture duration.
#[test]
fn a_pause_and_resume_in_one_frame_leaves_the_take_unsettled() {
    let mut app = crate::test_harness::test_app(session_with(1), crate::Services::default());
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    let mut rec = RecordView::default();
    rec.start(&mut show, 0.0);
    rec.pause(&mut show, 0.0);
    rec.resume(&mut show, 0.0);
    settle_capture(&mut app, &mut show, &mut rec, &doc, 0.0);
    assert!(!rec.settled, "capture resumed in the same frame: the take is not settled yet");
    let (w, h) = (doc.slide_size.width, doc.slide_size.height);
    let pts = vec![egui::pos2(10.0 / w as f32, 10.0 / h as f32), egui::pos2(50.0 / w as f32, 50.0 / h as f32)];
    show.ink_strokes.push(crate::show::InkStroke {
        id: Some(1),
        points: pts,
        mode: crate::show::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
        at_ms: Some(0),
        in_take: true,
    });
    rec.stop(&mut show, 2.0);
    settle_capture(&mut app, &mut show, &mut rec, &doc, 2.0);
    assert_eq!(show.recorded.len(), 1, "Stop stages the stroke drawn after the resume");
    assert!(
        show.timings.iter().any(|(slide, secs)| *slide == 0 && (*secs - 2.0).abs() < 1e-9),
        "the final capture duration is kept: {:?}",
        show.timings
    );
}
