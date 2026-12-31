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

/// A control-channel stop/pause finalizes the capture segment immediately, even with no visible
/// Record pass: the timing is stashed and capture ends before the reply.
#[test]
fn control_stop_and_pause_finalize_without_a_visible_pass() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let doc = app.session.active().unwrap().doc.clone();
    let uid = app.session.active().unwrap().uid;
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = Some(uid);
    show.record = true;
    show.slide = Some(super::super::RecordedSlide::from_id(&doc, doc.slides[0].id).expect("the slide is in the presentation"));
    show.record_view.devices.mic.status = devices::DeviceStatus::Off;
    let mut rec = std::mem::take(&mut show.record_view);
    rec.start(&mut show, 0.0);
    show.record_view = rec;
    let v = super::control_now(&mut app, &mut show, super::RecordControl::Pause, 2.0).unwrap();
    assert_eq!(v["status"], "paused");
    assert_eq!(show.record_view.status, RecordStatus::Paused);
    assert_eq!(show.timings.len(), 1, "Pause finalized the slide timing");
    assert!(!show.capturing, "Pause ended capture");
    let v = super::control_now(&mut app, &mut show, super::RecordControl::Stop, 3.0).unwrap();
    assert_eq!(v["status"], "idle");
    assert_eq!(show.record_view.status, RecordStatus::Idle);
    assert!(!show.capturing, "Stop ended capture");

    // A queued show.record start is cancelled by Stop/Pause, consumed when Toggle starts a take,
    // and cannot be left pending for a later visible pass to restart.
    show.record_view.pending_start = true;
    let v = super::control_now(&mut app, &mut show, super::RecordControl::Stop, 4.0).unwrap();
    assert_eq!(v["status"], "idle");
    assert!(!show.record_view.pending_start, "Stop cancels a queued start");
    show.record_view.pending_start = true;
    let v = super::control_now(&mut app, &mut show, super::RecordControl::Pause, 5.0).unwrap();
    assert_eq!(v["status"], "idle");
    assert!(!show.record_view.pending_start, "Pause cancels a queued start");
    // A stopped user take refuses automation Toggle even when a queued start is pending.
    show.record_view.pending_start = true;
    let err = super::control_now(&mut app, &mut show, super::RecordControl::Toggle, 6.0).unwrap_err();
    assert!(err.contains("DeckCraft window"), "{err}");
    assert_eq!(show.record_view.status, RecordStatus::Idle);
    assert!(show.record_view.captured, "the stopped user take is retained");
    assert!(show.record_view.pending_start, "the refused Toggle left the queued start untouched");
    // An automation-owned take can still consume a queued start.
    show.record_view.mic_authorized = false;
    show.record_view.pending_start = true;
    let v = super::control_now(&mut app, &mut show, super::RecordControl::Toggle, 6.0).unwrap();
    assert_eq!(v["status"], "recording");
    assert!(!show.record_view.pending_start, "Toggle consumes the queued start instead of leaving it to restart the take");
}

/// `record.start` starts a take synchronously and reports its state; a retained take that cannot
/// be saved refuses the start instead of acknowledging a capture that never began.
#[test]
fn record_start_reports_the_started_take_and_refuses_a_retained_one() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let v = app.run("record.start", json!({})).unwrap();
    assert_eq!(v["status"], "recording", "{v}");
    assert!(app.show.as_ref().is_some_and(|s| s.record), "the Record view is open");
    {
        let show = app.show.as_mut().unwrap();
        show.end_recording();
        show.record_view.status = RecordStatus::Idle;
        show.record_view.captured = true;
        show.record_view.awaiting_retry = true;
    }
    let err = app.run("record.start", json!({})).unwrap_err();
    assert!(err.contains("End the current show"), "the refusal is reported: {err}");
    assert!(app.show.as_ref().is_some_and(|s| s.record_view.awaiting_retry), "the retained take stayed protected");
}

/// A synchronous non-rendering `record.start` initializes device availability, opens an installed
/// microphone, and anchors the show lifecycle so the first visible pass cannot reset capture time.
#[test]
fn record_start_initializes_microphone_and_show_clock() {
    let session = deckcraft_engine::Session::with_new();
    let mic = BufferedMic {
        samples: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        stopped: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        started: false,
    };
    let mut app = crate::test_harness::test_app(session, crate::Services { mic: Some(Box::new(mic)), ..Default::default() });
    app.session.set_ui_caller(true);
    let v = app.run("record.start", json!({})).unwrap();
    assert_eq!(v["status"], "recording", "{v}");
    let show = app.show.as_ref().expect("the show is open");
    assert_eq!(show.record_view.devices.mic.status, devices::DeviceStatus::On);
    assert!(show.mic_tried && show.mic_ok, "the installed microphone opened for the take");
    assert!(show.started, "the show lifecycle is anchored before capture starts");
}

/// The engine `show.record` command reports the real recorder state on success and propagates a
/// window refusal (an open take) as an error instead of returning the queued engine success.
#[test]
fn engine_show_record_reports_state_and_propagates_refusal() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let v = app.run("show.record", json!({})).unwrap();
    assert_eq!(v["status"], "recording", "{v}");
    assert!(app.show.as_ref().is_some_and(|s| s.record), "the Record view started");
    {
        let show = app.show.as_mut().unwrap();
        show.end_recording();
        show.record_view.status = RecordStatus::Idle;
        show.record_view.captured = true;
        show.record_view.awaiting_retry = true;
    }
    let err = app.run("show.record", json!({})).unwrap_err();
    assert!(err.contains("End the current show"), "the window refusal is returned: {err}");
}

/// Record control times follow the show's clock policy (a held show clock), not the raw frame clock.
#[test]
fn control_times_follow_the_show_hold_clock() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let doc = app.session.active().unwrap().doc.clone();
    let uid = app.session.active().unwrap().uid;
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = Some(uid);
    show.record = true;
    show.started = true;
    show.slide = Some(super::super::RecordedSlide::from_id(&doc, doc.slides[0].id).expect("the slide is in the presentation"));
    show.record_view.devices.mic.status = devices::DeviceStatus::Off;
    let mut rec = std::mem::take(&mut show.record_view);
    rec.start(&mut show, 0.5);
    show.record_view = rec;
    // begin_recording anchored show_start at 0.5 too; set the origin so show_start + hold = 0.5.
    show.show_start = 0.0;
    show.set_hold(Some(0.5));
    let raw = 100.0;
    let now = show.clock(raw);
    assert!((now - 0.5).abs() < 1e-9, "the held show clock reads 0.5 s for a raw 100 s");
    super::control_now(&mut app, &mut show, super::RecordControl::Pause, now).unwrap();
    assert!((show.timings[0].1 - 0.0).abs() < 1e-6, "the held time subtracts from the held slide start: {:?}", show.timings);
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

/// A short window shrinks (or hides) the camera bubble so it stays inside the slide area and
/// does not overlap the top bar.
#[test]
fn a_short_window_keeps_the_camera_bubble_inside_the_slide() {
    let doc = doc_with(1);
    let rec = RecordView::default();
    let full = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(500.0, 260.0));
    let layout = layout(full, &doc, &rec);
    assert!(!layout.slide.is_negative(), "the slide has an area");
    assert!(layout.camera == Rect::NOTHING || layout.slide.contains_rect(layout.camera), "bubble {:?} fits slide {:?}", layout.camera, layout.slide);
    assert!(layout.camera == Rect::NOTHING || layout.camera.min.y >= layout.top.max.y, "bubble clears the top bar");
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

fn app_with(slides: usize) -> deckcraft_engine::Session {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    session
}

fn harness(session: deckcraft_engine::Session) -> Harness<'static, SlideApp> {
    crate::test_harness::state_harness(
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
    let mut h = harness(app_with(2));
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
    let mut h = harness(app_with(1));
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
    let mut h = harness(app_with(3));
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
    let mut h = harness(app_with(1));
    open_record(&mut h, 0);
    h.get_by_label("Highlighter").click();
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.record_view.ink.tool, InkTool::Highlighter);
    assert!(show.pen, "the shell turns the show's pen on for an ink tool");
    h.get_by_label("Ink colour 4").click();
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
    let mut h = harness(app_with(2));
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.view, views::ViewKind::Teleprompter);
    h.get_by_label("Views: Teleprompter").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Slide").click();
    h.run_steps(2);
    let rec = &h.state().show.as_ref().unwrap().record_view;
    assert_eq!(rec.view, views::ViewKind::Slide);
    assert!(!rec.notes_open, "Slide view hides the notes");
}

#[test]
fn devices_report_unavailable_instead_of_faking_success() {
    let mut h = harness(app_with(1));
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
    assert!(!h.state().show.as_ref().unwrap().record_view.camera_bubble, "the camera placeholder starts hidden until a camera surface is available");
    // The buttons are disabled without a host, so a click cannot turn a missing camera on.
    h.get_by_label("Camera — unavailable").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
}

#[test]
fn a_shell_snapshot() {
    let mut h = harness(app_with(3));
    open_record(&mut h, 0);
    h.snapshot("record_window_shell");
}

/// A microphone whose capture the test holds, so turning it off mid-slide can check the buffered
/// speech was drained before the backend stopped.
struct BufferedMic {
    samples: std::sync::Arc<std::sync::Mutex<Vec<f32>>>,
    stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    started: bool,
}

impl deckcraft_media::MicIn for BufferedMic {
    fn start(&mut self) -> Result<(), String> {
        self.started = true;
        Ok(())
    }
    fn take(&mut self) -> (u32, Vec<f32>) {
        if !self.started {
            return (0, Vec::new());
        }
        (8_000, std::mem::take(&mut *self.samples.lock().unwrap()))
    }
    fn stop(&mut self) {
        self.started = false;
        self.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn harness_with_mic(session: deckcraft_engine::Session, mic: BufferedMic) -> Harness<'static, SlideApp> {
    crate::test_harness::state_harness(
        session,
        crate::Services { mic: Some(Box::new(mic)), ..Default::default() },
        Harness::builder().with_size(vec2(1600.0, 1000.0)).with_step_dt(0.05),
        |app| app.ui.presenter_view = false,
    )
}

#[test]
fn turning_the_microphone_off_keeps_the_speech_it_buffered() {
    let samples = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mic = BufferedMic { samples: samples.clone(), stopped: stopped.clone(), started: false };
    let mut h = harness_with_mic(app_with(1), mic);
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(3);
    assert!(h.state().show.as_ref().unwrap().mic_ok, "the microphone opened for the take");
    stopped.store(false, std::sync::atomic::Ordering::SeqCst);
    samples.lock().unwrap().extend_from_slice(&vec![0.25f32; 400]);
    // The user switches the microphone Off: the samples it buffered must reach the slide's
    // narration before the backend stop discards them.
    h.get_by_label("Microphone on").click();
    h.run_steps(3);
    let show = h.state().show.as_ref().unwrap();
    assert!(!show.mic_ok, "the microphone is off");
    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        show.narration.iter().any(|n| n.samples.contains(&0.25)),
        "the buffered speech is kept: {:?}",
        show.narration.iter().map(|n| n.samples.len()).collect::<Vec<_>>()
    );
}

/// A device lost mid-take keeps its warning across a later retry: the saved status still reports
/// that speech during the interruption was missing.
#[test]
fn a_microphone_failure_is_reported_even_after_a_retry() {
    let samples = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mic = BufferedMic { samples: samples.clone(), stopped: stopped.clone(), started: false };
    let mut h = harness_with_mic(app_with(1), mic);
    open_record(&mut h, 0);
    let show = h.state_mut().show.as_mut().unwrap();
    show.begin_recording(0.0);
    show.note_mic_failure("the device was unplugged".into());
    // A successful retry (open_mic) clears the current device error but not the take's history.
    let mut retry = BufferedMic { samples: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())), stopped: stopped.clone(), started: false };
    show.mic_tried = false;
    show.open_mic(Some(&mut retry));
    assert!(show.mic_ok && show.mic_error.is_none());
    assert_eq!(show.mic_take_error.as_deref(), Some("the device was unplugged"));
}

/// A rejected take awaiting retry is not ordinary Idle: the Record button and shortcut cannot
/// start a new take over its buffers; only an explicit discard clears them.
#[test]
fn a_retained_rejected_take_cannot_be_overwritten_by_record() {
    let mut h = harness(app_with(1));
    open_record(&mut h, 0);
    let doc = h.state().session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let recorded = super::super::RecordedSlide::from_id(&doc, slide).expect("the slide is in the presentation");
    {
        let show = h.state_mut().show.as_mut().unwrap();
        show.begin_recording(0.0);
        show.record = true;
        show.record_view.captured = true;
        show.slide = Some(recorded);
        show.timings.push((recorded, 2.0));
        show.recorded.push(crate::show::RecordedStroke {
            slide: recorded,
            visit: 0,
            points: vec![(0.1, 0.1), (0.2, 0.2)],
            mode: crate::show::InkMode::Pen,
            color: deckcraft_color::Rgba::rgb(255, 0, 0),
            width: 2.0,
            at_ms: 0,
        });
        show.narration_cut = true;
        show.record_view.awaiting_retry = true;
        show.record_view.status = RecordStatus::Idle;
        show.end_recording();
    }
    h.run_steps(1);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Idle);
    // The enabled/disabled Record button and Ctrl+R must not clear the retained take.
    h.get_by_label("Record").click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::R);
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert!(show.record_view.awaiting_retry, "the take still awaits retry");
    assert_eq!(show.timings.len(), 1, "retained timings survive");
    assert_eq!(show.recorded.len(), 1, "retained ink survives");
    assert!(show.narration_cut, "retained narration state survives");
    assert_eq!(show.record_view.status, RecordStatus::Idle);
    // The explicit Discard take action clears the buffers and lets Record start again.
    h.get_by_label("Discard take").click();
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert!(!show.record_view.awaiting_retry && !show.record_view.captured, "the retained take is discarded");
    assert!(show.timings.is_empty() && show.recorded.is_empty(), "its buffers are cleared");
    h.get_by_label("Record").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording, "a new take can start after discard");
}

fn move_pen(h: &mut Harness<'static, SlideApp>, at: egui::Pos2) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
}

fn pen_button(h: &mut Harness<'static, SlideApp>, at: egui::Pos2, pressed: bool) {
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    h.step();
}

/// Open a recording take with the pen tool active and return the canvas centre.
fn pen_harness() -> (Harness<'static, SlideApp>, egui::Pos2) {
    let mut h = harness(app_with(1));
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(2);
    h.get_by_label("Pen").click();
    h.run_steps(2);
    assert!(h.state().show.as_ref().unwrap().pen, "the pen tool is active");
    let center = {
        let doc = h.state().session.active().unwrap().doc.clone();
        let show = h.state().show.as_ref().unwrap();
        show.view.to_screen(craft::behavior::kurbo::Point::new(doc.slide_size.width / 2.0, doc.slide_size.height / 2.0))
    };
    (h, center)
}

/// Pen points carry their capture membership while they are collected: points drawn while paused
/// stay out of the take and points drawn while recording survive a pause before release.
#[test]
fn pen_stroke_released_while_paused_keeps_only_the_captured_points() {
    let (mut h, center) = pen_harness();
    let pause = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let (a, b, c) = (center + vec2(-60.0, -30.0), center + vec2(-20.0, -30.0), center + vec2(20.0, -30.0));
    move_pen(&mut h, a);
    pen_button(&mut h, a, true);
    move_pen(&mut h, b);
    h.key_press_modifiers(pause, egui::Key::P);
    h.run_steps(1);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Paused);
    move_pen(&mut h, c);
    pen_button(&mut h, c, false);
    h.run_steps(1);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.ink_strokes.len(), 1, "the captured part is kept even though release happened while paused");
    assert!(show.ink_strokes[0].in_take);
    assert_eq!(show.ink_strokes[0].points.len(), 2, "only the points drawn while capturing are recorded");
}

#[test]
fn pen_stroke_split_across_pause_and_resume_records_each_captured_run_once() {
    let (mut h, center) = pen_harness();
    let pause = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let (a, b, c, d, e) =
        (center + vec2(-80.0, 30.0), center + vec2(-40.0, 30.0), center + vec2(0.0, 30.0), center + vec2(40.0, 30.0), center + vec2(80.0, 30.0));
    move_pen(&mut h, a);
    pen_button(&mut h, a, true);
    move_pen(&mut h, b);
    h.key_press_modifiers(pause, egui::Key::P);
    h.run_steps(1);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Paused);
    move_pen(&mut h, c);
    h.key_press_modifiers(pause, egui::Key::P);
    h.run_steps(1);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.record_view.status, RecordStatus::Recording);
    assert!(show.pen, "the record shortcut leaves the show's ink tool alone");
    move_pen(&mut h, d);
    move_pen(&mut h, e);
    pen_button(&mut h, e, false);
    h.run_steps(1);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(
        show.ink_strokes.len(),
        2,
        "the captured runs on both sides of the paused point join the take (pen={}, status={:?}, strokes={:?})",
        show.pen,
        show.record_view.status,
        show.strokes.iter().map(|s| (s.points.len(), s.in_take.clone(), s.recorded)).collect::<Vec<_>>()
    );
    assert!(show.ink_strokes.iter().all(|stroke| stroke.in_take));
    assert_eq!(
        show.ink_strokes.iter().map(|stroke| stroke.points.len()).collect::<Vec<_>>(),
        vec![2, 2],
        "the points drawn while paused stay out and the resumed part is recorded once"
    );
}

/// Automation cannot pause, resume, stop or toggle a user-owned take with a live microphone
/// segment: Pause would finalize the speech segment and Resume would run the clock with
/// microphone authorization off.
#[test]
fn automation_cannot_interrupt_a_users_live_microphone_take() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    let doc = app.session.active().unwrap().doc.clone();
    let uid = app.session.active().unwrap().uid;
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = Some(uid);
    show.record = true;
    show.slide = Some(super::super::RecordedSlide::from_id(&doc, doc.slides[0].id).expect("the slide is in the presentation"));
    show.record_view.devices.mic.status = devices::DeviceStatus::On;
    let mut rec = std::mem::take(&mut show.record_view);
    rec.start(&mut show, 0.0);
    show.record_view = rec;
    show.record_view.mic_authorized = true;
    show.mic_ok = true;
    show.mic_tried = true;
    let err = super::control_now(&mut app, &mut show, super::RecordControl::Pause, 2.0).unwrap_err();
    assert!(err.contains("DeckCraft window"), "{err}");
    assert_eq!(show.record_view.status, RecordStatus::Recording, "the user's take keeps recording");
    assert!(show.timings.is_empty(), "the live segment was not finalized");
    assert!(show.mic_ok, "the microphone stays open");
    // The window may pause its own take; automation still cannot resume it without authority.
    app.session.set_ui_caller(true);
    super::control_now(&mut app, &mut show, super::RecordControl::Pause, 3.0).unwrap();
    app.session.set_ui_caller(false);
    let err = super::control_now(&mut app, &mut show, super::RecordControl::Resume, 4.0).unwrap_err();
    assert!(err.contains("DeckCraft window"), "{err}");
    assert_eq!(show.record_view.status, RecordStatus::Paused, "automation cannot restart the paused user take");
    // The window stops the take; automation still cannot toggle an Idle stopped take into a new
    // recording, which would clear the retained take.
    app.session.set_ui_caller(true);
    super::control_now(&mut app, &mut show, super::RecordControl::Stop, 5.0).unwrap();
    app.session.set_ui_caller(false);
    let timings = show.timings.len();
    let err = super::control_now(&mut app, &mut show, super::RecordControl::Toggle, 6.0).unwrap_err();
    assert!(err.contains("DeckCraft window"), "{err}");
    assert_eq!(show.record_view.status, RecordStatus::Idle);
    assert!(show.record_view.captured, "the stopped user take is retained");
    assert_eq!(show.timings.len(), timings, "automation did not start a new take and clear the retained timing");
}

/// The window's toolbar and shortcut guard shares the user-take ownership rule with automation:
/// a non-window caller cannot pause, resume or toggle a user-owned take, while the window can.
#[test]
fn non_window_toolbar_input_cannot_control_a_users_take() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.slide = Some(super::super::RecordedSlide::from_id(&doc, doc.slides[0].id).expect("the slide is in the presentation"));
    show.record_view.devices.mic.status = devices::DeviceStatus::On;
    let mut rec = std::mem::take(&mut show.record_view);
    rec.start(&mut show, 0.0);
    rec.mic_authorized = true;
    show.mic_ok = true;
    show.mic_tried = true;

    assert!(!super::ui_control(&mut show, &mut rec, super::RecordControl::Pause, 1.0, false), "synthetic input cannot pause the user's take");
    assert_eq!(rec.status, RecordStatus::Recording);
    assert!(super::ui_control(&mut show, &mut rec, super::RecordControl::Pause, 2.0, true), "the window pauses its take");
    assert_eq!(rec.status, RecordStatus::Paused);
    assert!(!super::ui_control(&mut show, &mut rec, super::RecordControl::Resume, 3.0, false), "synthetic input cannot resume the user's take");
    assert_eq!(rec.status, RecordStatus::Paused);
    assert!(super::ui_control(&mut show, &mut rec, super::RecordControl::Resume, 4.0, true), "the window resumes its take");
    assert_eq!(rec.status, RecordStatus::Recording);
    assert!(super::ui_control(&mut show, &mut rec, super::RecordControl::Stop, 5.0, true), "the window stops its take");
    assert_eq!(rec.status, RecordStatus::Idle);
    assert!(rec.captured, "the stopped take is retained");
    assert!(
        !super::ui_control(&mut show, &mut rec, super::RecordControl::Toggle, 6.0, false),
        "synthetic input cannot start a new take over the retained one"
    );
    assert_eq!(rec.status, RecordStatus::Idle);
    assert!(rec.captured, "the retained take is untouched");
    assert!(super::ui_control(&mut show, &mut rec, super::RecordControl::Toggle, 7.0, true), "the window starts a new take");
    assert_eq!(rec.status, RecordStatus::Recording);
}

/// Synthetic input cannot end a user-owned take through the Record view's ‹ Edit ▸ End
/// recording confirmation: the verdict is refused and the confirmation and the take stay,
/// while the window's own click ends the take.
#[test]
fn synthetic_edit_confirm_cannot_end_a_users_take() -> Result<(), Box<dyn std::error::Error>> {
    use craft::automation::control::{ControlChannel, ControlRequest};
    use std::sync::mpsc;
    let session = deckcraft_engine::Session::with_new();
    let (sender, receiver) = mpsc::channel();
    let channel = ControlChannel::new(receiver);
    let mut h = crate::test_harness::harness_with(
        session,
        crate::Services::default(),
        Harness::builder().with_size(vec2(1600.0, 1000.0)).with_step_dt(0.05),
        |platform| platform.control = Some(channel),
    );
    h.run_steps(3);
    {
        let app = h.state_mut();
        app.session.set_ui_caller(true);
        app.run("record.start", json!({})).expect("the window starts its take");
        let show = app.show.as_mut().expect("the Record view is open");
        show.mic_ok = true;
        show.mic_tried = true;
        show.record_view.mic_authorized = true;
    }
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording);
    let click = |h: &mut Harness<'static, SlideApp>, label: &str| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let (request, reply) = ControlRequest::new("ui.click", json!({"label": label}));
        sender.send(request).map_err(|_| "control channel closed")?;
        for _ in 0..30 {
            h.run_steps(1);
            if let Ok(answer) = reply.try_recv() {
                return Ok(answer);
            }
        }
        Err(format!("the click on `{label}` was not answered").into())
    };
    let reply = click(&mut h, "‹ Edit")?;
    assert_eq!(reply["ok"], true, "{reply}");
    h.run_steps(2);
    assert!(h.state().show.as_ref().is_some_and(|s| s.record_view.close_confirm), "the running take asks before leaving");
    let reply = click(&mut h, "End recording")?;
    assert_eq!(reply["ok"], true, "{reply}");
    h.run_steps(2);
    let show = h.state().show.as_ref().expect("the refused End keeps the Record view open");
    assert_eq!(show.record_view.status, RecordStatus::Recording, "the user's take keeps recording");
    assert!(show.record_view.close_confirm, "the confirmation stays open for the window");
    assert!(show.timings.is_empty(), "the refused End did not finalize the take");
    // The window's own confirmation ends the take and closes the view.
    h.get_by_label("End recording").click();
    h.run_steps(4);
    assert!(h.state().show.is_none(), "the window ends its take and closes the Record view");
    Ok(())
}

/// Generic control dispatch (`engine.execute` → `app.run("show.end")`) must apply the same
/// automation refusal as the dedicated show.end method, while the window can still finalize.
#[test]
fn generic_show_end_keeps_an_unsaved_take_for_the_window() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    app.run("record.start", json!({})).expect("automation starts a take");
    let err = app.run("show.end", json!({})).unwrap_err();
    assert!(err.contains("End the show from the DeckCraft window"), "{err}");
    assert!(app.show.is_some(), "the unsaved take stays open");
    app.session.set_ui_caller(true);
    app.run("show.end", json!({})).expect("the window ends its take");
}
