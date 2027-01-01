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
    rec.toggle_record(&mut show, 2.0, false);
    assert_eq!(rec.status, RecordStatus::Recording);
    rec.toggle_record(&mut show, 3.0, false);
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

fn app_with(slides: usize) -> SlideApp {
    let mut app = crate::test_harness::test_app(session_with(slides), crate::Services::default());
    app.ui.presenter_view = false;
    app
}

fn harness(session: deckcraft_engine::Session, services: crate::Services) -> Harness<'static, SlideApp> {
    crate::test_harness::harness_app(session, services, Harness::builder().with_size(vec2(1600.0, 1000.0)).with_step_dt(0.05), |app| {
        app.ui.presenter_view = false
    })
}

fn shell(slides: usize) -> Harness<'static, SlideApp> {
    harness(session_with(slides), crate::Services::default())
}

fn open_record(h: &mut Harness<'static, SlideApp>, slide: usize) {
    h.state_mut().start_show(slide, false);
    h.state_mut().show.as_mut().unwrap().record = true;
    h.run_steps(3);
}

#[test]
fn record_and_stop_are_wired_to_show_record() {
    let mut h = shell(2);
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
    let mut h = shell(1);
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
fn pausing_and_navigating_in_one_pass_keeps_the_outgoing_slide_timing() {
    let mut h = shell(2);
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(4);
    // Queue the Pause shortcut and the bottom strip's Next click for the same pass.
    h.get_by_label("Next slide").click();
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::P,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    });
    h.step();
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.state.slide, 1, "the click navigated");
    assert_eq!(show.record_view.status, RecordStatus::Paused, "the shortcut paused");
    assert!(show.timings.iter().any(|(slide, secs)| *slide == 0 && *secs > 0.0), "the outgoing slide's time was recorded: {:?}", show.timings);
    assert!(!show.timings.iter().any(|(slide, _)| *slide == 1), "the destination got no zero-length timing: {:?}", show.timings);
}

#[test]
fn record_and_pause_in_one_frame_after_an_idle_slide_edit_keeps_the_take() {
    let mut h = shell(1);
    open_record(&mut h, 0);
    // The deck changes while the view is idle: the take must snapshot it when capture starts.
    h.state_mut().session.execute("slide.new", &json!({})).unwrap();
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::R,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::P,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    });
    h.step();
    h.run_steps(2);
    let ids: Vec<_> = h.state().session.active().unwrap().doc.slides.iter().map(|s| s.id).collect();
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.record_view.status, RecordStatus::Paused, "Record then Pause land in one frame");
    assert!(show.record_view.captured);
    assert_eq!(show.take_slides, ids, "the take snapshot followed the idle slide edit");
    // Resume and stop normally, then leave: the take must save instead of being discarded.
    h.get_by_label("Resume").click();
    h.run_steps(3);
    h.get_by_label("Stop").click();
    h.run_steps(3);
    h.get_by_label("‹ Edit").click();
    h.run_steps(3);
    assert!(h.state().show.is_none(), "leaving the Record view saved the take");
    let doc = h.state().session.active().unwrap().doc.clone();
    assert!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms).is_some(), "the take's timing reached the deck");
    let status = h.state().status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    assert!(!status.contains("discarded"), "the take was not discarded: {status}");
}

#[test]
fn the_bottom_chevrons_navigate_the_show() {
    let mut h = shell(3);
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
    let mut h = harness(session, crate::Services::default());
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
    let mut h = shell(1);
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
    let mut h = shell(2);
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.view, views::ViewKind::Teleprompter);
    assert_eq!(
        h.get_by_label("Views").accesskit_node().value().as_deref(),
        Some("Teleprompter"),
        "the closed dropdown exposes the selected view to assistive technology"
    );
    h.get_by_label("Views").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Slide").click();
    h.run_steps(2);
    let rec = &h.state().show.as_ref().unwrap().record_view;
    assert_eq!(rec.view, views::ViewKind::Slide);
    assert!(!rec.notes_open, "Slide view hides the notes");
    assert_eq!(h.get_by_label("Views").accesskit_node().value().as_deref(), Some("Slide"));
}

#[test]
fn devices_report_unavailable_instead_of_faking_success() {
    let mut h = shell(1);
    open_record(&mut h, 0);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
    // The buttons are disabled without a host, so a click cannot turn a missing camera on.
    h.get_by_label("Camera").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
}

#[test]
fn a_shell_snapshot() {
    let mut h = shell(3);
    open_record(&mut h, 0);
    h.snapshot("record_window_shell");
}

/// One take's microphone: a successful start feeds samples to `take_narration`, a refused or
/// disabled one leaves timing-only recording without claiming narration was captured.
#[test]
fn taking_a_show_starts_microphone_capture_or_stays_timing_only() {
    use crate::show::MicSlot;
    use deckcraft_media::MicIn;

    struct OneMic {
        started: bool,
        samples: Vec<f32>,
        fail: Option<String>,
    }
    impl MicIn for OneMic {
        fn start(&mut self) -> Result<(), String> {
            if let Some(e) = &self.fail {
                return Err(e.clone());
            }
            self.started = true;
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            if self.started { (8_000, std::mem::take(&mut self.samples)) } else { (0, Vec::new()) }
        }
        fn stop(&mut self) {
            self.started = false;
        }
    }

    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let mut mic: MicSlot = Some(Box::new(OneMic { started: false, samples: vec![0.0; 16], fail: None }));
    show.begin_recording_with_mic(&mut mic, true, 1.0);
    assert!(show.mic_tried && show.mic_ok && show.mic_error.is_none());
    take_narration(mic.as_deref_mut(), &mut show, 0);
    assert_eq!(show.narration.len(), 1, "the take has narration samples");
    assert_eq!(show.narration[0].1, 8_000);

    let mut mic: MicSlot = Some(Box::new(OneMic { started: false, samples: vec![0.0; 16], fail: None }));
    show.begin_recording_with_mic(&mut mic, false, 2.0);
    assert!(!show.mic_tried && !show.mic_ok, "a switched-off microphone is not opened");
    take_narration(mic.as_deref_mut(), &mut show, 0);
    assert_eq!(show.narration.len(), 0, "no samples arrive while the device is off");

    show.begin_recording_with_mic(&mut None, true, 3.0);
    assert!(!show.mic_ok && show.mic_error.is_none(), "timing-only recording on a host without a microphone");

    let mut mic: MicSlot = Some(Box::new(OneMic { started: false, samples: Vec::new(), fail: Some("denied".into()) }));
    show.begin_recording_with_mic(&mut mic, true, 4.0);
    assert!(!show.mic_ok && show.mic_error.as_deref() == Some("denied"), "a refused start is reported");
}

#[test]
fn a_show_take_owns_the_microphone_against_audio_recording() {
    for status in [RecordStatus::Recording, RecordStatus::Paused] {
        let mut app = app_with(1);
        let doc = app.session.active().unwrap().doc.clone();
        let mut show = Show::new(&doc, 0, false, false);
        show.record = true;
        show.record_view.status = status;
        show.record_view.captured = true;
        app.show = Some(show);
        let err = app.start_audio_recording().expect_err("the show take owns the microphone");
        assert!(err.contains("show recording"), "{status:?}: {err}");
        assert!(!app.audio_recording());
    }
}

#[test]
fn an_idle_show_record_view_owns_the_microphone_against_audio_recording() {
    let mut app = app_with(1);
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    assert_eq!(show.record_view.status, RecordStatus::Idle);
    assert!(!show.record_view.captured, "premise: the Record view is idle before its first take");
    app.show = Some(show);
    let err = app.start_audio_recording().expect_err("the open Record view owns the shared microphone");
    assert!(err.contains("show recording"), "{err}");
    assert!(!app.audio_recording());
}

#[test]
fn a_record_press_is_refused_while_standalone_audio_is_active() {
    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    let mut rec = RecordView::default();
    assert!(!rec.toggle_record(&mut show, 1.0, true), "standalone audio owns the shared microphone");
    assert_eq!(rec.status, RecordStatus::Idle);
    assert!(!rec.captured, "no show take was started");
}

#[test]
fn the_laser_records_points_only_over_the_slide_not_record_chrome() {
    let mut h = shell(1);
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(3);
    h.state_mut().show.as_mut().unwrap().laser = true;
    let doc = h.state().session.active().unwrap().doc.clone();
    let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 1000.0));
    let layout = layout(full, &doc, &h.state().show.as_ref().unwrap().record_view);
    h.input_mut().events.push(egui::Event::PointerMoved(layout.notes.center()));
    h.run_steps(2);
    assert!(h.state().show.as_ref().unwrap().laser_live.is_empty(), "moving over the notes pane must not add a recorded laser point");
    h.input_mut().events.push(egui::Event::PointerMoved(layout.slide.center()));
    h.run_steps(2);
    assert!(!h.state().show.as_ref().unwrap().laser_live.is_empty(), "movement over the slide still records the laser path");
}

#[test]
fn a_replacement_visit_does_not_inherit_the_previous_lead_in() {
    use crate::show::MicSlot;
    use deckcraft_media::MicIn;

    struct OneMic {
        samples: Vec<f32>,
    }
    impl MicIn for OneMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, std::mem::take(&mut self.samples))
        }
        fn stop(&mut self) {}
    }

    let doc = doc_with(2);
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    let mut mic: MicSlot = Some(Box::new(OneMic { samples: vec![0.5; 16] }));
    show.begin_recording_with_mic(&mut mic, true, 0.0);
    // The microphone is unmuted at 2.0 while no samples have arrived yet.
    show.pad_narration_gap(0, 2.0);
    assert_eq!(show.narration_lead_in, Some((0, 2.0)));
    // Leave slide 0 and return: the new visit replaces the earlier one, including its lead-in.
    let leave = show.state.goto(&doc, 1);
    show.apply(leave, &doc, 2.0);
    let back = show.state.goto(&doc, 0);
    show.apply(back, &doc, 3.0);
    assert_eq!(show.narration_lead_in, None, "the earlier visit's lead-in does not carry over");
    take_narration(mic.as_deref_mut(), &mut show, 0);
    let (_, _, samples) = show.narration.iter().find(|(index, _, _)| *index == 0).expect("slide 0 narration");
    assert_eq!(samples.len(), 16, "the new visit starts with its own samples, without the earlier silence");
    assert!(samples.iter().all(|s| *s == 0.5));
}

#[test]
fn the_drain_after_a_slide_change_keeps_the_outgoing_visits_clock() {
    use crate::show::MicSlot;
    use deckcraft_media::MicIn;

    struct DelayedMic {
        delay: Option<f64>,
        takes: std::collections::VecDeque<Vec<f32>>,
    }
    impl MicIn for DelayedMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, self.takes.pop_front().unwrap_or_default())
        }
        fn startup_delay(&self) -> Option<f64> {
            self.delay
        }
        fn stop(&mut self) {}
    }

    let doc = doc_with(2);
    let mut show = Show::new(&doc, 0, false, false);
    let mut mic: MicSlot = Some(Box::new(DelayedMic { delay: Some(0.25), takes: std::collections::VecDeque::from([vec![0.5; 16]]) }));
    show.begin_recording_with_mic(&mut mic, true, 2.0);
    let action = show.state.goto(&doc, 1);
    show.apply(action, &doc, 2.1);
    assert_eq!(show.slide_start, 2.1, "the destination visit starts at the slide change");
    let (source, entry) = show.take_narration_drain().expect("the slide action records its source");
    assert_eq!(source, 0);
    crate::show::take_narration_from(mic.as_deref_mut(), &mut show, source, entry);
    let (_, _, samples) = show.narration.iter().find(|(index, _, _)| *index == 0).expect("slide 0 narration");
    assert_eq!(samples.len(), 16 + 2_000, "the outgoing visit's device-open delay is still padded");
    assert!(samples[..2_000].iter().all(|s| *s == 0.0));
    assert!(samples[2_000..].iter().all(|s| *s == 0.5));
}

#[test]
fn an_asynchronous_microphone_start_pads_narration_to_the_slide_clock() {
    use crate::show::MicSlot;
    use deckcraft_media::MicIn;

    struct DelayedMic {
        delay: Option<f64>,
        takes: std::collections::VecDeque<Vec<f32>>,
    }
    impl MicIn for DelayedMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, self.takes.pop_front().unwrap_or_default())
        }
        fn startup_delay(&self) -> Option<f64> {
            self.delay
        }
        fn stop(&mut self) {}
    }

    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    let mut mic: MicSlot = Some(Box::new(DelayedMic { delay: Some(0.25), takes: std::collections::VecDeque::from([vec![0.5; 16]]) }));
    show.begin_recording_with_mic(&mut mic, true, 1.0);
    take_narration(mic.as_deref_mut(), &mut show, 0);
    let (_, rate, samples) = &show.narration[0];
    assert_eq!(*rate, 8_000);
    assert_eq!(samples.len(), 16 + 2_000, "the device-open delay is padded before the first samples");
    assert!(samples[..2_000].iter().all(|s| *s == 0.0), "the lead-in is silence");
    assert!(samples[2_000..].iter().all(|s| *s == 0.5), "the captured speech keeps its place");

    // A slide change while the device is still opening moves the segment origin: only the part
    // of the delay after the new slide's entry is padded.
    let mut mic: MicSlot = Some(Box::new(DelayedMic { delay: Some(0.25), takes: std::collections::VecDeque::from([Vec::new(), vec![0.5; 16]]) }));
    show.begin_recording_with_mic(&mut mic, true, 2.0);
    assert_eq!(show.mic_startup_at, Some(2.0));
    take_narration(mic.as_deref_mut(), &mut show, 0);
    assert_eq!(show.mic_startup_at, Some(2.0), "an empty take keeps the pending microphone start");
    show.slide_start = 2.1;
    take_narration(mic.as_deref_mut(), &mut show, 1);
    let (_, _, samples) = show.narration.iter().find(|(index, _, _)| *index == 1).expect("slide 1 narration");
    assert_eq!(samples.len(), 16 + 1_200, "only the delay past the slide entry is padded");
    assert!(samples[..1_200].iter().all(|s| *s == 0.0));
    assert!(samples[1_200..].iter().all(|s| *s == 0.5));
}

/// A take that is paused and resumed keeps the narration it already recorded: only the interval
/// the microphone needed to open again is padded, so the resumed speech keeps its slide time.
#[test]
fn a_resumed_take_pads_only_the_missing_interval() {
    use crate::show::MicSlot;
    use deckcraft_media::MicIn;

    struct DelayedMic {
        delay: Option<f64>,
        takes: std::collections::VecDeque<Vec<f32>>,
    }
    impl MicIn for DelayedMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, self.takes.pop_front().unwrap_or_default())
        }
        fn startup_delay(&self) -> Option<f64> {
            self.delay
        }
        fn stop(&mut self) {}
    }

    let doc = doc_with(1);
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    let mut mic: MicSlot =
        Some(Box::new(DelayedMic { delay: Some(0.25), takes: std::collections::VecDeque::from([vec![0.5; 14_000], vec![0.5; 16]]) }));
    show.begin_recording_with_mic(&mut mic, true, 0.0);
    take_narration(mic.as_deref_mut(), &mut show, 0);
    assert_eq!(show.narration[0].2.len(), 16_000, "the device delay is padded once at the start");

    // The take is paused at 2 s and resumed at 12 s: the slide's entry moves to 10 s and the
    // retained two seconds of narration stay where they were.
    show.pause_recording(2.0);
    show.resume_recording(12.0);
    assert_eq!(show.slide_start, 10.0, "the pause shifts the visit's entry");
    show.start_mic(&mut mic, true, 12.0);
    take_narration(mic.as_deref_mut(), &mut show, 0);
    let (_, rate, samples) = &show.narration[0];
    assert_eq!(*rate, 8_000);
    assert_eq!(samples.len(), 16_000 + 2_000 + 16, "only the 0.25 s the device needed again is padded");
    assert!(samples[16_000..18_000].iter().all(|s| *s == 0.0), "the gap is silence");
    assert!(samples[18_000..].iter().all(|s| *s == 0.5), "the resumed speech keeps its place");
}

#[test]
fn a_microphone_failure_during_the_take_is_reported_while_recording() {
    use deckcraft_media::MicIn;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FailingMic {
        samples: Vec<f32>,
        failed: Arc<AtomicBool>,
    }
    impl MicIn for FailingMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, std::mem::take(&mut self.samples))
        }
        fn failure(&self) -> Option<String> {
            self.failed.load(Ordering::Relaxed).then(|| "the device was unplugged".to_string())
        }
        fn stop(&mut self) {}
    }

    let failed = Arc::new(AtomicBool::new(false));
    let mic = FailingMic { samples: vec![0.5; 16], failed: failed.clone() };
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut h = harness(session, crate::Services { mic: Some(Box::new(mic)), ..Default::default() });
    open_record(&mut h, 0);
    h.get_by_label("Record").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.status, RecordStatus::Recording);
    failed.store(true, Ordering::Relaxed);
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.mic_error.as_deref(), Some("the device was unplugged"));
    assert!(show.record_view.devices.mic.failed, "the device control shows the failed state");
    assert!(!show.mic_ok, "no further samples are expected from the failed device");
    let (_, _, samples) = show.narration.iter().find(|(index, _, _)| *index == 0).expect("samples before the failure are kept");
    assert_eq!(samples.len(), 16);
    // The failure is exposed in the accessibility tree, not only painted.
    let label = h.get_by_role_and_label(egui::accesskit::Role::Label, "Microphone: the device was unplugged");
    assert!(label.rect().width() > 0.0, "the error label occupies the painted text");
    // The device is back: a retry restarts capture, and the outage is padded into the narration.
    failed.store(false, Ordering::Relaxed);
    h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Microphone").click();
    h.run_steps(3);
    let show = h.state().show.as_ref().unwrap();
    assert!(show.mic_ok, "the retried device captures again");
    let (_, _, samples) = show.narration.iter().find(|(index, _, _)| *index == 0).expect("the narration is kept");
    assert!(samples.len() > 16, "the outage is padded into the narration: {} samples", samples.len());
}

#[test]
fn the_top_bar_keeps_the_clock_and_every_control_visible() {
    for (width, height) in [(1280.0, 800.0), (1600.0, 1000.0)] {
        let mut h = crate::test_harness::harness_app(
            session_with(1),
            crate::Services::default(),
            Harness::builder().with_size(vec2(width, height)).with_step_dt(0.05),
            |app| app.ui.presenter_view = false,
        );
        open_record(&mut h, 0);
        let doc = h.state().session.active().unwrap().doc.clone();
        let layout = layout(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height)), &doc, &h.state().show.as_ref().unwrap().record_view);
        let clock = h.get_by_role_and_label(egui::accesskit::Role::Label, "00:00 / 00:00").rect();
        assert!(layout.top.contains_rect(clock), "the clock stays inside the bar at {width} px: {clock:?}");
        for name in ["Camera", "Microphone", "Screen recording"] {
            let control = h.get_by_role_and_label(egui::accesskit::Role::CheckBox, name).rect();
            assert!(layout.top.contains_rect(control), "{name} stays inside the bar at {width} px: {control:?}");
            assert!(!control.intersects(clock), "{name} must not cover the clock at {width} px: {control:?} vs {clock:?}");
        }
    }
}

#[test]
fn the_capture_clock_is_exposed_to_screen_readers() {
    let mut h = shell(1);
    open_record(&mut h, 0);
    let clock = h.get_by_role_and_label(egui::accesskit::Role::Label, "00:00 / 00:00");
    assert!(clock.rect().width() > 0.0, "the clock label occupies the painted text");
}

#[test]
fn the_wheel_over_record_chrome_keeps_the_slide() {
    let mut h = shell(3);
    open_record(&mut h, 0);
    let doc = h.state().session.active().unwrap().doc.clone();
    let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 1000.0));
    let layout = layout(full, &doc, &h.state().show.as_ref().unwrap().record_view);
    let wheel = |h: &mut Harness<'static, SlideApp>, at: Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(at));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, -1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(4);
    };
    let slide = |h: &Harness<'static, SlideApp>| h.state().show.as_ref().unwrap().state.slide;
    wheel(&mut h, layout.notes.center());
    assert_eq!(slide(&h), 0, "the wheel over the notes pane scrolls the notes, not the deck");
    h.get_by_label("Record").click();
    h.run_steps(3);
    let overlay = h.state().show.as_ref().unwrap().record_view.overlay.expect("the teleprompter band is drawn while recording");
    wheel(&mut h, overlay.center());
    assert_eq!(slide(&h), 0, "the wheel over the teleprompter overlay stays on the slide");
    wheel(&mut h, layout.slide.center());
    assert_eq!(slide(&h), 1, "the wheel over the slide still turns the page");
}
