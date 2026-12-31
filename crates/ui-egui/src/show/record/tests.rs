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
    // The right-hand controls need room from the clock to the bar's right edge at 1280 px.
    let narrow = super::layout(Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1280.0, 800.0)), &doc, &rec);
    assert!(narrow.top.max.x - (narrow.top.center().x + 40.0) >= 520.0, "controls fit right of the clock: {}", narrow.top);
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

fn app_with(slides: usize) -> (egui::Context, SlideApp) {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = crate::test_harness::test_app_on(&ctx, session, crate::Services::default());
    app.ui.presenter_view = false;
    (ctx, app)
}

fn harness((ctx, app): (egui::Context, SlideApp)) -> Harness<'static, SlideApp> {
    Harness::builder().with_context(ctx).with_size(vec2(1600.0, 1000.0)).with_step_dt(0.05).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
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
    let ctx = egui::Context::default();
    let mut app = crate::test_harness::test_app_on(&ctx, session, crate::Services::default());
    app.ui.presenter_view = false;
    let mut h = harness((ctx, app));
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
    h.get_by_label("Ink colour 4 Red").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.ink.color, 3);
    // The show's own floating bar has a second "Pen" toggle; the ink bar's tool is the one in
    // the Record view's bottom strip.
    let bottom = {
        let doc = h.state().session.active().unwrap().doc.clone();
        let show = h.state().show.as_ref().unwrap();
        layout(h.ctx.content_rect(), &doc, &show.record_view).bottom
    };
    let pen = h.query_all_by_label("Pen").find(|node| bottom.contains(node.rect().center())).expect("the ink bar's Pen tool");
    pen.click();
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
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Views: Teleprompter").click();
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
    // The buttons are disabled without a host, so a click cannot turn a missing camera on.
    h.get_by_label("Camera").click();
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().record_view.devices.camera.status, devices::DeviceStatus::Unavailable);
}

#[test]
fn a_shell_snapshot() {
    let mut h = harness(app_with(3));
    open_record(&mut h, 0);
    h.snapshot("record_window_shell");
}

/// A take started after a deck switch binds the show to the deck on screen, so the take's deck
/// and slide identities name the content it captures.
#[test]
fn a_take_after_a_deck_switch_records_the_deck_on_screen() {
    let mut h = harness(app_with(2));
    open_record(&mut h, 0);
    h.state_mut().run("file.new", json!({})).unwrap();
    h.run_steps(3);
    let (uid, ids) = {
        let d = h.state().session.active().unwrap();
        (d.uid, d.doc.slides.iter().map(|s| s.id).collect::<Vec<_>>())
    };
    h.get_by_label("Record").click();
    h.run_steps(3);
    let show = h.state().show.as_ref().expect("the record view is open");
    assert_eq!(show.doc_uid, uid, "the take names the deck it records");
    assert_eq!(show.take_slide_ids, ids, "slide identities follow the deck on screen");
}

/// A short mono PCM WAV for the media-voice test.
fn tone_wav() -> Vec<u8> {
    let rate = 8_000u32;
    let data: Vec<u8> = (0..rate).flat_map(|_| 8_192i16.to_le_bytes()).collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    b
}

/// Pause holds the Show's own media with the take clock; Resume restarts only the voices Pause
/// stopped, and a voice the presenter paused by hand stays paused.
#[test]
fn pausing_the_take_holds_show_media_and_resume_restarts_only_it() {
    use crate::media::Owner;
    let mut h = harness(app_with(1));
    open_record(&mut h, 0);
    let (uid, doc, media) = {
        let st = h.state_mut().session.active_mut().unwrap();
        let media = Arc::make_mut(&mut st.doc).add_media("tone.wav", "audio/wav", tone_wav()).unwrap();
        (st.uid, st.doc.clone(), media)
    };
    let clip = deckcraft_model::MediaClip { media, volume: 0.0, ..Default::default() };
    let playing = deckcraft_model::ShapeId(1001);
    let manual = deckcraft_model::ShapeId(1002);
    h.state_mut().media.play(uid, &doc, playing, &clip, None, Owner::Show);
    h.state_mut().media.play(uid, &doc, manual, &clip, None, Owner::Show);
    h.state_mut().media.pause(manual);
    h.get_by_label("Record").click();
    h.run_steps(3);
    h.get_by_label("Pause").click();
    h.run_steps(3);
    assert_eq!(h.state().media.status(playing).map(|s| s.state), Some(deckcraft_media::PlayState::Paused), "Pause stops the Show's playing clip");
    assert_eq!(h.state().media.status(manual).map(|s| s.state), Some(deckcraft_media::PlayState::Paused), "a voice paused by hand stays paused");
    h.get_by_label("Resume").click();
    h.run_steps(3);
    assert!(h.state().media.is_playing(playing), "Resume restarts the voice Pause stopped");
    assert_eq!(h.state().media.status(manual).map(|s| s.state), Some(deckcraft_media::PlayState::Paused), "and leaves the manual pause alone");
}

/// A wheel notch over the open More menu is chrome, not the slide behind it.
#[test]
fn wheel_over_the_open_more_menu_does_not_change_slides() {
    let mut h = harness(app_with(3));
    open_record(&mut h, 0);
    h.get_by_label("More").click();
    h.run_steps(2);
    let rect = h.state().show.as_ref().unwrap().record_view.more_rect.expect("the open menu's rectangle");
    h.input_mut().events.push(egui::Event::PointerMoved(rect.center()));
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 0, "the open menu owns the wheel");
}

/// A wheel notch over the open Views menu is chrome, not the slide behind it.
#[test]
fn wheel_over_the_open_views_menu_does_not_change_slides() {
    let mut h = harness(app_with(3));
    open_record(&mut h, 0);
    h.get_by_label("Views: Teleprompter").click();
    h.run_steps(2);
    let rect = h.state().show.as_ref().unwrap().record_view.views_menu_rect.expect("the open menu's rectangle");
    h.input_mut().events.push(egui::Event::PointerMoved(rect.center()));
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 0, "the open menu owns the wheel");
}

/// Every view's label is cut to fit between the left inset and the caret, never over the arrow.
#[test]
fn every_view_label_fits_clear_of_the_views_arrow() {
    let ctx = {
        let mut h = harness(app_with(1));
        open_record(&mut h, 0);
        h.ctx.clone()
    };
    let doc = doc_with(1);
    let rec = RecordView::default();
    let full = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1600.0, 1000.0));
    let r = layout(full, &doc, &rec).views;
    let font = crate::theme::font(12.0);
    let measure = |text: &str| ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE).size().x);
    let max = views::label_max_width(r, measure("▾"));
    let mut truncated = false;
    for view in [views::ViewKind::Teleprompter, views::ViewKind::Presenter, views::ViewKind::Slide] {
        let full = format!("Views: {}", view.label());
        let fitted = views::fit_label(&full, max, measure);
        assert!(measure(&fitted) <= max, "{view:?}: {fitted:?} runs into the arrow");
        assert!(!fitted.is_empty(), "{view:?}: the label is not cut to nothing");
        truncated |= fitted != full;
    }
    assert!(truncated, "the longest label is cut before the arrow");
}

/// The canvas is fitted to the Record shell's slide area, not the whole window: the shell then
/// paints only chrome around it instead of cropping the slide.
#[test]
fn the_record_shell_fits_the_slide_before_painting() {
    let doc = doc_with(1);
    let full = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1440.0, 900.0));
    let mut show = Show::new(&doc, 0, false, false);
    let outside = crate::show::ui::show_room(full, &show, &doc);
    assert_eq!(outside, full, "the ordinary canvas uses the whole room");
    show.record = true;
    let inside = crate::show::ui::show_room(full, &show, &doc);
    let layout = layout(full, &doc, &show.record_view);
    assert_eq!(inside, layout.slide, "the slide is fitted to the Record layout");
    assert!(full.contains_rect(inside) && inside.width() < full.width(), "the slide is a subset of the window");
}

/// A manual play and pause of a held voice during Pause survives Resume: the generation token
/// Pause saved no longer matches, so Resume leaves the presenter's pause in place.
#[test]
fn a_manual_pause_during_a_held_take_survives_resume() {
    use crate::media::Owner;
    let mut h = harness(app_with(1));
    open_record(&mut h, 0);
    let (uid, doc, media) = {
        let st = h.state_mut().session.active_mut().unwrap();
        let media = Arc::make_mut(&mut st.doc).add_media("tone.wav", "audio/wav", tone_wav()).unwrap();
        (st.uid, st.doc.clone(), media)
    };
    let clip = deckcraft_model::MediaClip { media, volume: 0.0, ..Default::default() };
    let id = deckcraft_model::ShapeId(1003);
    h.state_mut().media.play(uid, &doc, id, &clip, None, Owner::Show);
    h.get_by_label("Record").click();
    h.run_steps(3);
    h.get_by_label("Pause").click();
    h.run_steps(3);
    assert_eq!(h.state().media.status(id).map(|s| s.state), Some(deckcraft_media::PlayState::Paused), "Pause holds the voice");
    // While held, the presenter plays the clip and then pauses it by hand.
    h.state_mut().media.toggle(uid, &doc, id, &clip, Owner::Show);
    h.state_mut().media.toggle(uid, &doc, id, &clip, Owner::Show);
    h.run_steps(2);
    h.get_by_label("Resume").click();
    h.run_steps(3);
    assert_eq!(
        h.state().media.status(id).map(|s| s.state),
        Some(deckcraft_media::PlayState::Paused),
        "the manual pause made during the held take stays effective after Resume"
    );
}

/// A slide opened while the take is Paused does not start its automatic media until Resume.
#[test]
fn navigation_during_pause_holds_the_destination_slides_automatic_media() {
    use deckcraft_model::{MediaClip, ShapeKind};
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.edit(|doc, _| {
        let media = doc
            .add_media("tone.wav", "audio/wav", tone_wav())
            .ok_or_else(|| deckcraft_engine::EngineError::BadParams { cmd: "test".into(), msg: "no media".into() })?;
        let id = deckcraft_model::ShapeId(
            doc.alloc_id().ok_or_else(|| deckcraft_engine::EngineError::BadParams { cmd: "test".into(), msg: "no id".into() })?,
        );
        let shape = deckcraft_model::Shape {
            id,
            xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 40.0, 40.0)),
            kind: ShapeKind::Media(MediaClip { media, autoplay: true, duration_ms: 5_000, ..Default::default() }),
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[1]).shapes.push(shape);
        Ok(())
    })
    .unwrap();
    let ctx = egui::Context::default();
    let mut app = crate::test_harness::test_app_on(&ctx, s, crate::Services::default());
    app.ui.presenter_view = false;
    let mut h = harness((ctx, app));
    open_record(&mut h, 0);
    let id = h
        .state()
        .session
        .active()
        .and_then(|d| d.doc.slides.get(1))
        .and_then(|sl| sl.shapes.iter().find_map(|sh| matches!(sh.kind, ShapeKind::Media(_)).then_some(sh.id)))
        .expect("the destination slide's automatic clip");
    h.get_by_label("Record").click();
    h.run_steps(3);
    h.get_by_label("Pause").click();
    h.run_steps(3);
    h.get_by_label("Next slide").click();
    h.run_steps(3);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 1, "the presenter moved to the destination slide");
    assert!(h.state().media.status(id).is_none(), "automatic media waits while the take is paused");
    h.get_by_label("Resume").click();
    h.run_steps(3);
    assert!(h.state().media.is_playing(id), "Resume starts the destination slide's automatic media");
}

/// A failed `show.end` that keeps the take memory-only holds Show-owned media with the take
/// clock, and Resume restarts the held voice.
#[test]
fn a_failed_show_end_holds_show_media_with_the_take() {
    use crate::media::Owner;
    let mut h = harness(app_with(2));
    open_record(&mut h, 0);
    let (uid, doc, media) = {
        let st = h.state_mut().session.active_mut().unwrap();
        let media = Arc::make_mut(&mut st.doc).add_media("tone.wav", "audio/wav", tone_wav()).unwrap();
        (st.uid, st.doc.clone(), media)
    };
    let clip = deckcraft_model::MediaClip { media, volume: 0.0, duration_ms: 5_000, play_across_slides: true, ..Default::default() };
    let voice = deckcraft_model::ShapeId(1004);
    h.get_by_label("Record").click();
    h.run_steps(3);
    h.state_mut().media.play(uid, &doc, voice, &clip, None, Owner::Show);
    h.run_steps(1);
    assert!(h.state().media.is_playing(voice), "the Show voice plays with the take");
    let blocked = std::env::temp_dir().join(format!("deckcraft-blocked-media-{}", std::process::id()));
    let _ = std::fs::remove_file(&blocked);
    std::fs::write(&blocked, b"this is a file, not a folder").unwrap();
    h.state_mut().session.recovery_dir = Some(blocked.join("recovery"));
    // Deleting the slide with recorded timing leaves the take with an unresolved slide.
    let first = h.state().session.active().unwrap().doc.slides[0].id;
    h.state_mut().run("slide.delete", json!({"ids": [first]})).unwrap();
    h.run_steps(1);
    let err = h.state_mut().run("show.end", json!({})).expect_err("the end is refused");
    assert!(err.contains("close is held"), "{err}");
    let show = h.state().show.as_ref().expect("the show stays open with its take");
    assert_eq!(show.record_view.status, RecordStatus::Paused, "the held take is paused");
    assert_eq!(h.state().media.status(voice).map(|s| s.state), Some(deckcraft_media::PlayState::Paused), "Show media is held with the take clock");
    h.run_steps(2);
    h.get_by_label("Resume").click();
    h.run_steps(3);
    assert!(h.state().media.is_playing(voice), "Resume restarts the held voice");
    let _ = std::fs::remove_file(&blocked);
}
