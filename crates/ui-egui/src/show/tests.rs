#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{ShowFrameOptions, prepare};
use super::media::{media_bar_height, slide_media_bars};
use super::presenter::PresenterTimer;
use super::render::{below_playing_video, render_frame};
use super::tool::{Out, ShowTool};
use super::zoom::GOTO_DIGITS;
use super::{BackKey, Blank, Show, ShowZoomInputs, state_for};
use crate::presenter::{Command, Snapshot, SnapshotDelta, merge};
use crate::test_harness::{harness, harness_with};
use crate::{Services, SlideApp};
use craft::behavior::kurbo::{Point, Size};
use craft::behavior::{Cursor, CursorIcon, PaintedCursor};
use craft::web_host::link::{LinkError, LinkState, WindowLink};
use deckcraft_anim::{ShowAction, ShowState, StepStamp, Timeline, TriggerPlay};
use deckcraft_media::MicIn;
use deckcraft_model::{Presentation, ShapeId};
use egui::{Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::Queryable;
use serde_json::json;
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// #1005: shapes stacked above a playing video must be drawn over its frame; the video, what
/// is below it and other videos stay out of that overlay.
#[test]
fn shapes_above_a_playing_video_are_the_overlay() {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..3 {
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap();
    }
    let mut doc = (*session.active().unwrap().doc).clone();
    // Keep only the three inserted rects (a new slide may start with placeholders).
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let keep = slide.shapes.len() - 3;
    slide.shapes.drain(..keep);
    let ids: Vec<ShapeId> = slide.shapes.iter().map(|s| s.id).collect();
    slide.shapes[1].kind = deckcraft_model::ShapeKind::Media(deckcraft_model::MediaClip { video: true, ..Default::default() });
    // Video in the middle: the shape above it is drawn over it.
    assert_eq!(below_playing_video(&doc, 0, &[ids[1]]), vec![ids[0], ids[1]]);
    // Video on top: nothing above it, the frame is painted last as before.
    std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.swap(1, 2);
    assert!(below_playing_video(&doc, 0, &[ids[1]]).is_empty());
    // No video playing.
    assert!(below_playing_video(&doc, 0, &[]).is_empty());
}

/// #1668: live video inside nested groups must not cover its later siblings or a caption above
/// the group. The overlay must keep group transforms and inherited fills, but not redraw lower siblings.
#[test]
fn grouped_video_preserves_caption_and_sibling_pixels() {
    use deckcraft_color::Rgba;
    use deckcraft_geom::Xfrm;
    use deckcraft_model::style::{ColorRef, Fill};
    use deckcraft_model::{Shape, ShapeKind};

    let rect = |id, x, y, w, h, fill| Shape { id: ShapeId(id), xfrm: Some(Xfrm::new(x, y, w, h)), fill: Some(fill), ..Default::default() };
    let solid = |r, g, b| Fill::solid(ColorRef::rgb(Rgba::rgb(r, g, b)));
    let below = rect(7000, 0.0, 0.0, 80.0, 40.0, solid(220, 0, 0));
    let video = Shape {
        id: ShapeId(7001),
        xfrm: Some(Xfrm::new(0.0, 0.0, 80.0, 40.0)),
        kind: ShapeKind::Media(deckcraft_model::MediaClip { video: true, ..Default::default() }),
        ..Default::default()
    };
    let sibling = rect(7002, 10.0, 10.0, 10.0, 10.0, Fill::Group);
    let inner = Shape {
        id: ShapeId(7003),
        xfrm: Some(Xfrm::new(0.0, 0.0, 80.0, 40.0)),
        kind: ShapeKind::Group { children: vec![below, video, sibling], child: Xfrm::new(0.0, 0.0, 80.0, 40.0) },
        ..Default::default()
    };
    let outer_sibling = rect(7004, 30.0, 10.0, 10.0, 10.0, solid(0, 0, 220));
    let outer = Shape {
        id: ShapeId(7005),
        xfrm: Some(Xfrm::new(20.0, 20.0, 160.0, 80.0)),
        fill: Some(solid(0, 180, 0)),
        kind: ShapeKind::Group { children: vec![inner, outer_sibling], child: Xfrm::new(0.0, 0.0, 80.0, 40.0) },
        ..Default::default()
    };
    let caption = rect(7006, 120.0, 40.0, 20.0, 20.0, solid(220, 180, 0));
    let mut doc = Presentation { slide_size: deckcraft_geom::Size::new(200.0, 120.0), ..Default::default() };
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![outer, caption];
    let skip = below_playing_video(&doc, 0, &[ShapeId(7001)]);
    assert!(skip.contains(&ShapeId(7000)) && skip.contains(&ShapeId(7001)), "lower sibling and video stay below the overlay");
    assert!(!skip.contains(&ShapeId(7003)) && !skip.contains(&ShapeId(7005)), "ancestors must retain their later descendants");
    let overlay = super::render::render_overlay(&doc, 0, Timeline::default(), 0, 0.0, (200, 120), vec![], &skip, &[], 0, &[], &[], None);
    let pixel = |x, y| overlay.pixels[y * overlay.size[0] + x];
    assert_eq!(pixel(30, 30).a(), 0, "the lower sibling must not be redrawn over the video");
    let green = pixel(50, 50);
    assert!(green.g() > green.r() && green.g() > green.b() && green.a() > 0, "inner sibling retains the group's fill and scale: {green:?}");
    let blue = pixel(90, 50);
    assert!(blue.b() > blue.r() && blue.b() > blue.g() && blue.a() > 0, "outer sibling stays above the video: {blue:?}");
    let caption = pixel(130, 50);
    assert!(caption.r() > caption.b() && caption.g() > caption.b() && caption.a() > 0, "caption above the group stays visible: {caption:?}");
}

/// #968: idle hiding also applies to the pointing hand over a clickable link or clip.
#[test]
fn a_still_cursor_hides_over_a_clickable_shape() {
    let mut session = deckcraft_engine::Session::with_new();
    let size = session.active().unwrap().doc.slide_size;
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, size.width, size.height]})).unwrap();
    session.execute("insert.hyperlink", &json!({"url": "https://example.org", "ids": [r["id"]]})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness.hover_at(pos2(500.0, 350.0));
    harness.run_steps(2);
    assert_eq!(craft::ui::runtime::cursor::current(&harness.ctx), Some(Cursor::System(CursorIcon::PointingHand)));
    harness.run_steps(12);
    assert_eq!(craft::ui::runtime::cursor::current(&harness.ctx), Some(Cursor::Painted(PaintedCursor::Hidden)), "still for 3 s: hidden");
}

/// `ui.show.hold {t}` reads every clock `t` seconds after the show's start, the page's included: held past the idle
/// time, the bar a moved pointer woke hides however little frame time has passed.
#[test]
fn a_held_show_hides_its_bar_by_the_held_clock() {
    use egui_kittest::kittest::Queryable;
    let session = deckcraft_engine::Session::with_new();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness.hover_at(pos2(500.0, 350.0));
    harness.run_steps(2);
    assert!(harness.query_by_label("Slide show controls").is_some(), "a moved pointer shows the bar");
    harness.state_mut().show.as_mut().unwrap().set_hold(Some(2.0 * super::POINTER_IDLE));
    harness.run_steps(2);
    assert!(harness.query_by_label("Slide show controls").is_none(), "held past the idle time, the bar hides");
}

/// The bands a window of another shape leaves around the slide are black, as a projector shows them, not the editor's
/// canvas surface.
#[test]
fn the_show_letterboxes_the_slide_in_black() {
    fn fills(shapes: &[egui::Shape], at: Pos2, out: &mut Vec<egui::Color32>) {
        for shape in shapes {
            match shape {
                egui::Shape::Vec(nested) => fills(nested, at, out),
                egui::Shape::Rect(r) if r.rect.contains(at) => out.push(r.fill),
                egui::Shape::Path(p) if p.closed && egui::Rect::from_points(&p.points).contains(at) => out.push(p.fill),
                egui::Shape::Mesh(m) if m.calc_bounds().contains(at) => out.extend(m.vertices.first().map(|v| v.color)),
                _ => {}
            }
        }
    }
    let session = deckcraft_engine::Session::with_new();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(3);
    // A 16:9 slide in a 10:7 window leaves a band above it.
    let band = pos2(500.0, 8.0);
    let shapes: Vec<egui::Shape> = harness.output().shapes.iter().map(|clipped| clipped.shape.clone()).collect();
    let mut painted = Vec::new();
    fills(&shapes, band, &mut painted);
    let top = painted.into_iter().rev().find(|fill| fill.a() == 255).expect("something opaque is painted over the band");
    assert!(top.r().max(top.g()).max(top.b()) < 16, "the band above the slide is {top:?}");
}

/// #1445: Keep mouse cursor visible leaves a still pointer showing over a link, so a branching
/// deck's choices stay targetable; the setting outlives the show and the link still follows.
#[test]
fn keep_cursor_visible_leaves_a_still_cursor_over_a_link() {
    let mut session = deckcraft_engine::Session::with_new();
    let size = session.active().unwrap().doc.slide_size;
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.go", &json!({"index": 0})).unwrap();
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, size.width, size.height]})).unwrap();
    session.execute("insert.hyperlink", &json!({"slide": 1, "ids": [r["id"]]})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.state_mut().run("show.keepCursor", json!({"on": true})).unwrap();
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness.hover_at(pos2(500.0, 350.0));
    harness.run_steps(14);
    assert_eq!(craft::ui::runtime::cursor::current(&harness.ctx), Some(Cursor::System(CursorIcon::PointingHand)), "still for 3 s: kept");
    click_at(&mut harness, pos2(500.0, 350.0));
    harness.run_steps(2);
    assert_eq!(harness.state().show.as_ref().map(|s| s.state.slide), Some(1), "the link still follows");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(harness.state().show.is_none());
    assert!(harness.state().ui.show_keep_cursor, "the setting is kept for the next show");
}

/// #1445: Set Up Slide Show turns Keep mouse cursor visible on and off.
#[test]
fn set_up_slide_show_keeps_the_cursor_visible() {
    use egui_kittest::kittest::Queryable;

    let mut harness = harness_with(
        deckcraft_engine::Session::with_new(),
        Services::default(),
        egui_kittest::Harness::builder().with_size(vec2(1200.0, 800.0)),
        |_| {},
    );
    for on in [true, false] {
        harness.state_mut().run("app.dialog", json!({"id": "setupShow"})).unwrap();
        harness.run_steps(6);
        harness.get_by_label("Keep mouse cursor visible").click();
        harness.run_steps(3);
        harness.get_by_label("OK").click();
        harness.run_steps(2);
        assert!(crate::dialogs::open_keys(&harness.ctx).is_empty());
        assert_eq!(harness.state().ui.show_keep_cursor, on);
    }
}

/// #1130: the Presenter View's All slides button opens the grid in that window, not on the audience screen.
#[test]
fn presenter_all_slides_does_not_cover_the_audience_screen() {
    use egui_kittest::kittest::Queryable;

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    harness.state_mut().show = Some(Show::new(&doc, 0, false, true));
    harness.run_steps(2);
    harness.get_by_label("All slides").click();
    harness.run_steps(2);
    assert!(harness.state().show.as_ref().unwrap().presenter_grid, "the grid opens in the Presenter View");
    assert!(!harness.state().show.as_ref().unwrap().grid, "the audience screen keeps showing the slide");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(!harness.state().show.as_ref().unwrap().presenter_grid, "Esc closes the Presenter View grid");
    assert!(harness.state().show.is_some(), "and does not end the show");
    harness.key_press(egui::Key::G);
    harness.run_steps(2);
    assert!(harness.state().show.as_ref().unwrap().presenter_grid, "G in Presenter View opens its own grid");
    assert!(!harness.state().show.as_ref().unwrap().grid, "G in Presenter View leaves the audience screen alone");
    harness.key_press(egui::Key::G);
    harness.run_steps(2);
    assert!(!harness.state().show.as_ref().unwrap().presenter_grid, "G again closes it");
}

/// #3360: with All slides open in the Presenter View, the buttons that don't need the slide still work, and the
/// others are disabled instead of doing nothing.
#[test]
fn presenter_buttons_work_or_are_disabled_while_all_slides_is_open() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT;

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.first", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut h = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    h.state_mut().show = Some(Show::new(&doc, 0, false, true));
    h.run_steps(2);
    // The audience's own bar has buttons of the same names.
    fn button<'h>(h: &'h egui_kittest::Harness<'_, SlideApp>, label: &'h str) -> egui_kittest::Node<'h> {
        let presenter = h.get_by(|node| node.role() == Role::Dialog && node.label().is_some_and(|l| l.contains("Presenter View")));
        presenter.get_by_role_and_label(Role::Button, label)
    }
    let click = |h: &mut egui_kittest::Harness<'_, SlideApp>, label: &str| {
        button(h, label).click();
        h.run_steps(2);
    };
    let blocked =
        |h: &egui_kittest::Harness<'_, SlideApp>| ["◀ Previous", "Next ▶", "Zoom"].map(|label| button(h, label).accesskit_node().is_disabled());
    assert_eq!(blocked(&h), [false; 3], "every button works over the slide");
    click(&mut h, "All slides");
    assert_eq!(blocked(&h), [true; 3], "these need the slide");
    click(&mut h, "Pause");
    assert!(h.state().show.as_ref().unwrap().timer.paused(), "Pause");
    click(&mut h, "Reset");
    assert_eq!(h.state().show.as_ref().unwrap().timer.elapsed(h.ctx.input(|i| i.time)), 0.0, "Reset");
    click(&mut h, "Resume");
    assert!(!h.state().show.as_ref().unwrap().timer.paused(), "Resume");
    for (label, blank) in [("Black", Blank::Black), ("White", Blank::White)] {
        click(&mut h, label);
        assert_eq!(h.state().show.as_ref().unwrap().blank, Some(blank), "{label}");
    }
    let page_down = |h: &mut egui_kittest::Harness<'_, SlideApp>| {
        h.key_press(egui::Key::PageDown);
        h.run_steps(2);
        h.state().session.active().unwrap().selection.slide
    };
    assert_eq!(page_down(&mut h), 0, "the editor behind the show takes no keys");
    assert!(h.state().show.as_ref().unwrap().presenter_grid, "none of them closes the grid");
    click(&mut h, "All slides");
    assert_eq!(blocked(&h), [false; 3], "back with the slide");
    click(&mut h, "All slides");
    click(&mut h, "End Show");
    assert!(h.state().show.is_none(), "End Show");
    assert_eq!(page_down(&mut h), 1, "the editor takes the key without the show");
}

/// The All slides cells the control channel reports are the tiles the sheet draws, padding and heading included, so a
/// driver's click on a reported cell lands on its slide.
#[test]
fn the_reported_grid_cells_are_the_drawn_tiles() {
    use egui_kittest::kittest::Queryable;

    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..5 {
        session.execute("slide.new", &json!({})).unwrap();
    }
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    let mut show = Show::new(&doc, 0, false, false);
    show.grid = true;
    harness.state_mut().show = Some(show);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    let value =
        harness.state().show.as_ref().unwrap().showing_value(&ctx, doc.slides.len(), super::zoom::slide_aspect(&doc), ctx.content_rect(), 0.0);
    let cells = value["cells"].as_array().expect("the grid reports its cells");
    assert_eq!(cells.len(), doc.slides.len());
    for cell in cells {
        let slide = cell["slide"].as_u64().unwrap();
        let at = pos2(cell["x"].as_f64().unwrap() as f32, cell["y"].as_f64().unwrap() as f32);
        let tile = harness.get_by_label(&(slide + 1).to_string()).rect();
        assert!(tile.contains(at) && tile.center().distance(at) < 1.0, "slide {}: reported {at:?}, drawn {tile:?}", slide + 1);
    }
}

/// A silent mono 8 kHz WAV, so the clip has a real duration to seek in.
fn silent_wav(secs: u32) -> Vec<u8> {
    let rate = 8_000u32;
    let data = vec![0u8; (rate * secs * 2) as usize];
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

/// Generate and import the three-slide timing control with original, synthesized silence.
fn show_with_imported_audio_timing(with_stop: bool) -> (egui_kittest::Harness<'static, SlideApp>, ShapeId) {
    let mut session = deckcraft_engine::Session::with_new();
    let audio = deckcraft_engine::cmd::base64_encode(&silent_wav(3));
    let inserted = session.execute("insert.audio", &json!({"name": "silence.wav", "data": audio})).unwrap();
    session
        .execute("animation.add", &json!({"effect": "play", "class": "media", "ids": [inserted["id"]], "start": "withPrevious", "duration": 3000}))
        .unwrap();
    for index in 0..2 {
        session.execute("transition.timing", &json!({"index": index, "after": 1000, "onClick": false})).unwrap();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    }
    let saved = session.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap();
    session.execute("file.openBytes", &json!({"name": "audio-timing.pptx", "data": saved["data"]})).unwrap();
    let doc = &session.active().unwrap().doc;
    let clips = crate::media::slide_media(doc, 0);
    let [(id, _, clip)] = clips.as_slice() else { panic!("expected one imported audio clip") };
    let id = *id;
    assert!(!clip.video);
    assert!(doc.slides[0].animations.iter().any(|anim| anim.shape == id && anim.effect == "play"));
    assert_eq!(ShowState::start_at(doc, 0).advance_after(doc), Some(1.0));
    assert!(crate::media::slide_media(doc, 1).is_empty());
    if with_stop {
        session.execute("animation.add", &json!({"effect": "stop", "class": "media", "ids": [id.0], "start": "onClick", "delay": 500})).unwrap();
    }

    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, true);
    harness.run_steps(2);
    assert!(harness.state().media.wait_for_audio(id), "the embedded PCM decodes");
    assert_eq!(harness.state().media.status(id).unwrap().state, deckcraft_media::PlayState::Playing);
    (harness, id)
}

#[test]
fn imported_audio_timing_waits_until_playback_ends() {
    use deckcraft_media::PlayState;

    let (mut harness, id) = show_with_imported_audio_timing(false);
    let app = harness.state_mut();
    let doc = app.session.active().unwrap().doc.clone();
    let show = app.show.as_mut().unwrap();
    assert!(!show.state.playing, "the media cue has completed its animation step");
    let idle_start = show.step_end.max(show.slide_start);
    let media_start = app.clock.now();
    assert_eq!(show.next_wake(&doc, &app.media, idle_start + 0.5), Some(idle_start + 1.0), "the future After wake stays scheduled");

    // Advance the real, device-free player in the same intervals as the show clock.
    for step in 1..=5 {
        app.media.tick_clock(media_start + f64::from(step) * 0.25);
    }
    assert_eq!(app.media.status(id).unwrap().state, PlayState::Playing);
    let held_at = idle_start + 1.25;
    assert!(show.advance_hidden(&mut None, &app.media, &doc, held_at));
    assert_eq!(show.state.slide, 0, "the After timing elapsed while the audio was still playing");
    assert!(show.next_wake(&doc, &app.media, held_at).is_none_or(|deadline| deadline > held_at), "the expired After wake does not spin");
    assert!(app.media.publish_status(&mut app.session), "the media clock still schedules its wake");

    for step in 6..=13 {
        let elapsed = f64::from(step) * 0.25;
        app.media.tick_clock(media_start + elapsed);
        let ended = app.media.status(id).is_none_or(|status| status.state == PlayState::Ended);
        if ended {
            assert_eq!(show.next_wake(&doc, &app.media, idle_start + elapsed), Some(idle_start + elapsed));
        }
        assert!(show.advance_hidden(&mut None, &app.media, &doc, idle_start + elapsed));
        assert_eq!(show.state.slide, if ended { 1 } else { 0 }, "the elapsed timing advances on the first tick at playback end");
        if ended {
            break;
        }
    }
    assert_eq!(show.state.slide, 1);
    let no_media_start = show.slide_start;
    assert!(show.advance_hidden(&mut None, &app.media, &doc, no_media_start + 0.75));
    assert_eq!(show.state.slide, 1, "the no-media slide still gets its own full delay");
    assert!(show.advance_hidden(&mut None, &app.media, &doc, no_media_start + 1.0));
    assert_eq!(show.state.slide, 2, "the no-media slide advances at its authored time");
}

#[test]
fn imported_audio_timing_keeps_manual_next_available() {
    let (mut harness, id) = show_with_imported_audio_timing(false);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(1);
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
    assert!(harness.state().media.status(id).is_none(), "manual departure still stops the slide's audio");
}

#[test]
fn hidden_show_applies_authored_stop_before_timed_departure() {
    let (mut harness, id) = show_with_imported_audio_timing(true);
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    let doc = app.session.active().unwrap().doc.clone();
    let show = app.show.as_mut().unwrap();
    let idle_start = show.step_end.max(show.slide_start);
    let anchor = web_time::Instant::now();
    show.observe_visible_frame(idle_start, anchor);
    assert_eq!(show.next_wake(&doc, &app.media, idle_start + 1.0), Some(idle_start + 1.0), "the pending authored step still wakes immediately");

    let mut raw = egui::RawInput::default();
    raw.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo { minimized: Some(true), occluded: Some(false), native_pixels_per_point: Some(1.0), ..Default::default() },
    );
    let tick = |app: &mut SlideApp, ms| {
        let _ = ctx.run_logic(&raw, |ctx| app.tick_hidden_show(ctx, anchor + std::time::Duration::from_millis(ms)));
    };
    tick(app, 1000);
    assert!(app.show.as_ref().unwrap().state.playing, "After starts the next authored step");
    tick(app, 1250);
    assert!(app.media.is_playing(id), "the delayed Stop is not applied early");
    tick(app, 1500);
    assert!(app.media.status(id).is_none(), "the hidden step applies the authored Stop");
    assert!(app.show.as_ref().unwrap().media_cues.is_empty(), "the cue was consumed in the hidden pass");
    assert!(!app.media.publish_status(&mut app.session), "stopped audio no longer needs a wake");
    tick(app, 2250);
    assert_eq!(app.show.as_ref().unwrap().state.slide, 0, "After still gives the completed step its normal delay");
    tick(app, 2500);
    assert_eq!(app.show.as_ref().unwrap().state.slide, 1, "the elapsed timer advances before natural audio completion");
}

/// A running show with a seekable clip and a point on its seek track.
fn show_with_clip() -> (egui_kittest::Harness<'static, SlideApp>, ShapeId, Pos2) {
    let size = vec2(1000.0, 700.0);
    let mut session = deckcraft_engine::Session::with_new();
    let id = ShapeId(4000);
    session
        .edit(|doc, _| {
            let media = doc.add_media("clip.wav", "audio/wav", silent_wav(10)).unwrap();
            let (w, h) = (doc.slide_size.width, doc.slide_size.height);
            let clip = deckcraft_model::MediaClip { media, video: true, volume: 1.0, duration_ms: 10_000, ..Default::default() };
            let xfrm = deckcraft_geom::Xfrm::new(w * 0.2, h * 0.2, w * 0.6, h * 0.6);
            let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
            slide.shapes.push(deckcraft_model::Shape { id, xfrm: Some(xfrm), kind: deckcraft_model::ShapeKind::Media(clip), ..Default::default() });
            Ok(())
        })
        .unwrap();
    // Presenter view opens an embedded window over the whole screen here, which takes the clicks.
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(size).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    let doc = harness.state().session.active().unwrap().doc.clone();
    let view = harness.state().show.as_ref().unwrap().view;
    let height = media_bar_height(&harness.ctx, &craft::ui::runtime::env::Env::of_root(&harness.ctx));
    let bar = slide_media_bars(view, &doc, 0, height, &[])[0].3;
    let track = pos2(bar.min.x + bar.width() * 0.8, bar.center().y);
    (harness, id, track)
}

/// Press and release the primary button at `p`.
fn click_at(harness: &mut egui_kittest::Harness<'static, SlideApp>, p: Pos2) {
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
}

/// #967: hovering a clip shows its bar and a click on the bar seeks. After 3 s without moving
/// the bar is gone, and a click where it was acts on the clip itself (play), not on the bar.
#[test]
fn media_controls_hide_when_pointer_is_idle() {
    use egui_kittest::kittest::Queryable;

    // Awake: the bar is there and a click on its timeline seeks, leaving the clip paused.
    let (mut harness, id, track) = show_with_clip();
    harness.hover_at(track);
    harness.run_steps(2);
    assert!(harness.state().show.as_ref().unwrap().pointer_awake(harness.ctx.input(|i| i.time)));
    assert!(harness.query_by_label("Media controls").is_some(), "the bar is under a pointer that just moved");
    click_at(&mut harness, track);
    harness.run_steps(2);
    let status = harness.state().media.status(id).expect("the click on the bar cued the clip");
    assert!(!harness.state().media.is_playing(id), "a bar click seeks, it does not play");
    assert!(status.position > 1.0, "seeked along the timeline, at {}", status.position);

    // Idle: same spot, no movement for 3 s.
    let (mut harness, id, track) = show_with_clip();
    harness.hover_at(track);
    harness.run_steps(2);
    assert!(harness.query_by_label("Media controls").is_some());
    harness.run_steps(12);
    assert!(!harness.state().show.as_ref().unwrap().pointer_awake(harness.ctx.input(|i| i.time)));
    assert!(harness.query_by_label("Media controls").is_none(), "the bar is hidden once the pointer is idle");
    click_at(&mut harness, track);
    harness.run_steps(2);
    assert!(harness.state().media.is_playing(id), "the click reached the clip");
    let at = harness.state().media.status(id).map_or(0.0, |s| s.position);
    assert!(at < 5.0, "the click did not seek along the timeline, position {at}");
}

/// Two 1×1 frames (black, then white), 100 ms each.
fn two_frame_gif() -> Vec<u8> {
    let mut b = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
    for pixel in [b"\x44\x01", b"\x4c\x01"] {
        b.extend_from_slice(b"\x21\xf9\x04\x00\x0a\x00\x00\x00");
        b.extend_from_slice(b"\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02");
        b.extend_from_slice(pixel);
        b.push(0);
    }
    b.push(0x3b);
    b
}

/// A running show on the first of two slides; slide 1 holds a large animated GIF. Returns the
/// harness, the GIF, and its play/pause button's centre.
fn show_with_gif() -> (egui_kittest::Harness<'static, SlideApp>, ShapeId, Pos2) {
    let mut session = deckcraft_engine::Session::with_new();
    // The GIF is on slide 1, the slide the editor has selected, with a slide after it.
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("slide.go", &json!({"index": 1})).unwrap();
    let id = ShapeId(4100);
    session
        .edit(|doc, _| {
            let media = doc.add_media("a.gif", "image/gif", two_frame_gif()).unwrap();
            let (w, h) = (doc.slide_size.width, doc.slide_size.height);
            let slide = std::sync::Arc::make_mut(&mut doc.slides[1]);
            slide.shapes.push(deckcraft_model::Shape {
                id,
                xfrm: Some(deckcraft_geom::Xfrm::new(w * 0.2, h * 0.2, w * 0.6, h * 0.6)),
                kind: deckcraft_model::ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, ..Default::default() } },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(1, false);
    harness.run_steps(2);
    let doc = harness.state().session.active().unwrap().doc.clone();
    let view = harness.state().show.as_ref().unwrap().view;
    let rect = doc.slides[1].shapes.last().unwrap().xfrm.unwrap();
    let screen = Rect::from_two_pos(view.to_screen(Point::new(rect.x, rect.y)), view.to_screen(Point::new(rect.x + rect.w, rect.y + rect.h)));
    let button = crate::media::gif_button_rect(screen).center();
    (harness, id, button)
}

/// The GIF's play/pause button is drawn only while the pointer is awake, so a click on its
/// spot after 2.5 s without movement advances the show instead of pausing the GIF.
#[test]
fn gif_button_click_needs_an_awake_pointer() {
    let (mut harness, id, button) = show_with_gif();
    harness.hover_at(button);
    harness.run_steps(2);
    click_at(&mut harness, button);
    harness.run_steps(2);
    assert!(harness.state().session.gif_paused.contains(&id), "an awake pointer's click pauses the GIF");
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);

    let (mut harness, id, button) = show_with_gif();
    harness.hover_at(button);
    harness.run_steps(2);
    harness.run_steps(12);
    assert!(!harness.state().show.as_ref().unwrap().pointer_awake(harness.ctx.input(|i| i.time)));
    click_at(&mut harness, button);
    harness.run_steps(2);
    assert!(!harness.state().session.gif_paused.contains(&id), "the hidden button is not clickable");
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 2, "the click advanced the show");
}

/// Presenter keys navigate once, including when the Next button has focus.
#[test]
fn presenter_navigation_uses_its_own_keyboard_events() {
    use egui_kittest::kittest::Queryable;

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    harness.state_mut().show = Some(Show::new(&doc, 0, false, true));
    harness.ctx.options_mut(|options| options.max_passes = 2.try_into().unwrap());
    harness.ctx.on_begin_pass(
        "presenter input rerun",
        Arc::new(|ui| {
            if ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("exercise show input on a second pass with no events");
            }
        }),
    );
    harness.run_steps(2);
    harness.get_by_label("Next ▶").click();
    harness.run_steps(2);
    harness.key_press(egui::Key::Home);
    harness.run_steps(2);
    for (key, slide) in [
        (egui::Key::ArrowRight, 1),
        (egui::Key::ArrowLeft, 0),
        (egui::Key::Space, 1),
        (egui::Key::PageDown, 2),
        (egui::Key::PageUp, 1),
        (egui::Key::Home, 0),
        (egui::Key::End, 2),
    ] {
        harness.key_press(key);
        harness.run_steps(2);
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, slide, "presenter key {key:?}");
    }
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(2);
    assert!(harness.state().show.as_ref().unwrap().ended);
    harness.key_press(egui::Key::ArrowLeft);
    harness.run_steps(2);
    assert!(!harness.state().show.as_ref().unwrap().ended);
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 2, "back from the end screen restores the last slide");
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(2);
    assert!(harness.state().show.as_ref().unwrap().ended);
    harness.get_by_label("◀ Previous").click();
    harness.run_steps(2);
    assert!(!harness.state().show.as_ref().unwrap().ended, "the presenter Previous button also leaves the end screen");
    harness.key_press(egui::Key::Home);
    harness.run_steps(2);
    harness.get_by_label("Next ▶").click();
    harness.run_steps(2);
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
    harness.key_press(egui::Key::Space);
    harness.run_steps(2);
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 2);
    assert!(!harness.state().show.as_ref().unwrap().ended, "Space must not also activate the focused Next button");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(harness.state().show.is_none(), "Escape from Presenter View ends the show");
}

#[test]
fn slideshow_navigation_advances_once_with_presenter_view() {
    use egui_kittest::kittest::Queryable;

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
    harness.state_mut().ui.presenter_view = true;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(2);
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "one key advances one slide");
    harness.key_press(egui::Key::End);
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(2);
    assert!(harness.state().show.as_ref().unwrap().ended);
    assert!(harness.query_by_label("End Show").is_some(), "the presenter remains available at the end screen");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(harness.state().show.is_none());
}

#[test]
fn the_prefetched_frame_is_the_frame_shown_on_entry() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({"title": "Second"})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let size = (96, 54);
    let h = harness(s, Services::default());
    let ctx = &h.ctx;
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(size.0 as f32, size.1 as f32) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let enter = show.state.goto(&doc, 1);
    assert!(show.apply(enter, &doc, 1.0));
    let _ = prepare(&mut show, &doc, &media, ctx, 1.0, &[], room);
    assert_eq!(show.frames.shown_slide(), Some(1));
    let got = show.frames.current_source(ctx).expect("the prefetched slide is shown");
    let got = &got.image;
    let want = render_frame(&doc, 1, ShowState::timeline(&doc, 1), 0, 0.0, size, vec![], &[], 0, &[], &[], None, None);
    assert_eq!(got.size, want.size);
    assert_eq!(got.pixels, want.pixels);
}

fn initialize_inline_frames(show: &mut Show, ctx: &egui::Context, host: &craft::host::Host) {
    use craft::host::queue::QueueOptions;

    show.frames.initialize(
        ctx,
        host,
        ShowFrameOptions {
            next: QueueOptions { lanes: 0, ..Default::default() },
            backdrops: QueueOptions { lanes: 0, ..Default::default() },
            previews: QueueOptions { lanes: 0, ..Default::default() },
        },
    );
}

/// A glowing layout is expensive to render; reusing its backdrop must preserve the animation's pixels.
#[test]
fn an_animation_frame_over_the_kept_backdrop_matches_a_full_render() {
    let mut s = deckcraft_engine::Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "star5", "rect": [100.0, 100.0, 300.0, 200.0]})).unwrap();
    s.execute("animation.set", &json!({"effect": "fade", "ids": [r["id"]]})).unwrap();
    let mut doc = (*s.active().unwrap().doc).clone();
    // A glowing master graphic under the animated star.
    let mut deco = doc.slides[0].shapes.last().unwrap().clone();
    deco.id = ShapeId(9000);
    deco.xfrm = deco.xfrm.map(|x| deckcraft_geom::Xfrm { x: x.x - 60.0, y: x.y + 40.0, ..x });
    deco.effects = Some(deckcraft_model::Effects {
        glow: Some(deckcraft_model::style::Glow {
            color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 120, 255)),
            radius: 12.0,
        }),
        ..Default::default()
    });
    std::sync::Arc::make_mut(&mut doc.masters[0]).shapes.push(deco);
    let doc = std::sync::Arc::new(doc);
    let size = (480, 270);
    let key = BackKey { slide: 0, size, doc: std::sync::Arc::as_ptr(&doc) as usize };
    let mut show = Show::new(&doc, 0, false, false);
    let h = harness(s, Services::default());
    let ctx = &h.ctx;
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    show.frames.prefetch_backdrop(ctx, &doc, key);
    show.frames.run_inline(16);
    let back = show.frames.backdrop(ctx, &doc, key);
    let tl = ShowState::timeline(&doc, 0);
    assert!(!tl.is_empty());
    // Half-way through the fade, the star half see-through over the glow.
    let fast = render_frame(&doc, 0, tl.clone(), 0, 0.25, size, vec![], &[], 0, &[], &[], None, Some(&back));
    let full = render_frame(&doc, 0, tl, 0, 0.25, size, vec![], &[], 0, &[], &[], None, None);
    assert_eq!(fast.size, full.size);
    let worst =
        fast.pixels.iter().zip(&full.pixels).map(|(a, b)| a.to_array().iter().zip(b.to_array()).map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0)).max();
    assert!(worst.is_some_and(|d| d <= 2), "frames differ by up to {worst:?}");
    // The backdrop is kept, not rendered again.
    assert!(std::sync::Arc::ptr_eq(&back, &show.frames.backdrop(ctx, &doc, key)));
    // Another document under the same key (an edit whose copy reused the old address) gets
    // its own backdrop.
    let edited = std::sync::Arc::new((*doc).clone());
    assert!(!std::sync::Arc::ptr_eq(&back, &show.frames.backdrop(ctx, &edited, key)));
}

#[test]
fn a_transition_keeps_the_old_slide_in_its_own_texture() {
    // #33: the incoming render must not overwrite the transition's old picture.
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "fade", "index": 1})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let h = harness(s, Services::default());
    let ctx = &h.ctx;
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(96.0, 54.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, ctx, 0.0, &[], room);
    let old = *show.frames.current_texture().expect("the slide left is shown");
    let enter = show.state.goto(&doc, 1);
    assert_eq!(enter, ShowAction::Slide(1));
    assert!(show.apply(enter, &doc, 0.0));
    let tr = show.trans.as_ref().expect("the fade plays");
    assert_eq!(tr.from, Some(0));
    assert_eq!(show.frames.current_texture(), Some(&old), "the transition keeps the frame left on screen");
    assert_eq!(show.frames.shown_slide(), Some(0));
    let _ = prepare(&mut show, &doc, &media, ctx, 0.1, &[], room);
    let new = show.frames.current_texture().expect("the new slide has a frame");
    // Store pages share texture ids; a picture is its page and its place on it.
    assert_ne!(*new, old, "the new slide cannot overwrite the transition's old picture");
}

/// #2089: a slide's With Previous entrance waits for the slide's transition to finish, as in
/// PowerPoint, instead of playing under it.
#[test]
fn animations_start_after_the_slides_transition() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 400})).unwrap();
    let id = s.active().unwrap().doc.slides[1].shapes[0].id;
    s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "withPrevious", "duration": 500})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::Slide(1));
    assert!(show.apply(a, &doc, 10.0));
    assert!(show.trans.is_some(), "the fade plays");
    assert!(show.state.playing, "the With Previous step is under way");
    assert!((show.clock_snapshot().step_start - 10.4).abs() < 1e-9, "its clock starts when the 0.4 s fade ends");
    let tl = ShowState::timeline(&doc, 1);
    let at = |now: f64| state_for(&tl, id, show.state.step, now - show.clock_snapshot().step_start, &[], &[]);
    assert!(!at(10.3).visible, "hidden while the transition plays");
    assert!(at(10.6).visible && at(10.6).opacity < 1.0, "fading in after it");
    // The step is not cut short by the time the transition took.
    let mut actions = Vec::new();
    assert!(show.queue_clock_actions(&doc, &crate::media::MediaHost::new(None), 10.8, &mut actions));
    assert!(actions.is_empty(), "0.4 s into a 0.5 s step: still playing");

    // Without a transition the step starts at once, as before.
    s.execute("transition.set", &json!({"kind": "none", "index": 1})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    let a = show.state.next(&doc);
    assert!(show.apply(a, &doc, 10.0));
    assert_eq!(show.clock_snapshot().step_start, 10.0);
}

#[test]
fn paragraph_animations_follow_the_order_their_triggers_were_clicked() {
    use deckcraft_model::{AnimClass, Animation, Shape, Slide, TextBody};

    let text = ShapeId(1);
    let reveal = ShapeId(2);
    let hide = ShapeId(3);
    let effect = |class, trigger| Animation { shape: text, paragraph: Some(0), class, trigger: Some(trigger), ..Default::default() };
    let slide = Slide {
        shapes: vec![
            Shape { id: text, text: Some(TextBody::from_text("A paragraph")), ..Default::default() },
            Shape { id: reveal, ..Default::default() },
            Shape { id: hide, ..Default::default() },
        ],
        animations: vec![effect(AnimClass::Entrance, reveal), effect(AnimClass::Exit, hide)],
        ..Default::default()
    };
    let tl = Timeline::new(&slide, 960.0, 540.0);
    let visible = |plays: &[TriggerPlay], stamps: &[StepStamp]| {
        state_for(&tl, text, 0, 0.0, plays, stamps).paras.iter().find(|(paragraph, _)| *paragraph == 0).unwrap().1.visible
    };
    let plays = [reveal, hide].map(|trigger| TriggerPlay { trigger, step: 1, t: 0.0 });
    let clicked = |first, second| [StepStamp { trigger: first, step: 0, at: 1 }, StepStamp { trigger: second, step: 0, at: 2 }];

    assert!(!visible(&[], &[]), "the paragraph waits for its entrance trigger");
    assert!(visible(&plays[..1], &[]), "the entrance trigger reveals the paragraph");
    assert!(!visible(&plays, &clicked(reveal, hide)), "the later exit hides the paragraph");
    assert!(visible(&plays, &clicked(hide, reveal)), "the later entrance reveals the paragraph again");
}

#[test]
fn a_slow_first_frame_does_not_use_up_the_transition() {
    // #1385: the clock started at the key press, so rendering the new slide for longer than the
    // transition's duration showed the next slide with no transition at all.
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let duration_ms = 500;
    s.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": duration_ms})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    let keypress = 10.0;
    let duration = f64::from(duration_ms) / 1000.0;
    assert!(show.apply(ShowAction::Slide(1), &doc, keypress));
    let tr = show.trans.as_mut().expect("the fade plays");
    assert!((tr.dur - duration).abs() < 1e-9);
    // Rendering the first frame takes longer than the entire fade.
    let next_frame = keypress + duration * 4.0;
    assert_eq!(tr.progress(keypress), 0.0);
    assert_eq!(tr.progress(next_frame), 0.0);
    let early = tr.progress(next_frame + duration * 0.25);
    let late = tr.progress(next_frame + duration * 0.75);
    assert!(0.0 < early && early < late && late < 1.0);
    assert_eq!(tr.progress(next_frame + duration), 1.0);
    assert_eq!(tr.progress(next_frame + duration * 2.0), 1.0);
    // A hidden show still expires it from the key press.
    assert_eq!(tr.start, 10.0);
}

#[test]
fn the_timed_fade_frame_defers_entrance_and_media_until_natural_completion() {
    use deckcraft_model::{AnimClass, Animation, MediaClip, Shape, ShapeKind, anim::AnimStart};

    let mut doc = deck_with_first_animation(AnimStart::AfterPrevious);
    let sound = ShapeId(doc.alloc_id().unwrap());
    let slide = Arc::make_mut(&mut doc.slides[1]);
    let id = slide.animations[0].shape;
    slide.transition = Some(deckcraft_model::anim::Transition { kind: "fade".into(), duration_ms: 500, ..Default::default() });
    slide.animations[0] = Animation {
        shape: id,
        class: AnimClass::Entrance,
        effect: "fade".into(),
        start: AnimStart::AfterPrevious,
        duration_ms: 500,
        delay_ms: 250,
        ..Default::default()
    };
    slide.shapes.push(Shape { id: sound, kind: ShapeKind::Media(MediaClip::default()), ..Default::default() });
    slide.animations.push(Animation {
        shape: sound,
        class: AnimClass::Media,
        effect: "play".into(),
        start: AnimStart::WithPrevious,
        duration_ms: 5000,
        ..Default::default()
    });

    let doc = Arc::new(doc);
    let h = harness(deckcraft_engine::Session::with_new(), Services::default());
    let ctx = &h.ctx;
    let media = crate::media::MediaHost::default();
    let room = vec2(96.0, 54.0) / ctx.pixels_per_point();
    let wall = web_time::Instant::now();
    let frame = |show: &mut Show, now: f64| {
        show.observe_visible_frame(now, wall);
        let mut actions = Vec::new();
        assert!(show.queue_clock_actions(&doc, &media, now, &mut actions));
        assert!(actions.is_empty(), "the first entrance must still be playing at {now}, queued {actions:?}");
        let elapsed = now - show.step_start;
        show.cue_media(&doc, show.state.step, elapsed);
        let _ = prepare(show, &doc, &media, ctx, now, &[], room);
        elapsed
    };
    let timeline = ShowState::timeline(&doc, 1);
    let at = |elapsed| state_for(&timeline, id, 0, elapsed, &[], &[]);

    for (first_draw, first_timed) in [(0.0, 0.0), (0.195, 0.2), (1.95, 2.0)] {
        let mut show = Show::new(&doc, 0, false, false);
        initialize_inline_frames(&mut show, ctx, &h.state().host);
        let enter = show.state.next(&doc);
        assert_eq!(enter, ShowAction::Slide(1));
        assert!(show.apply(enter, &doc, 0.0));

        assert!(!at(frame(&mut show, first_draw)).visible);
        let trans = show.trans.as_ref().unwrap();
        assert!(trans.primed && trans.clock.is_none(), "the first draw does not start the Fade clock");
        assert!(!at(frame(&mut show, first_timed)).visible);
        assert_eq!(show.trans.as_ref().unwrap().clock, Some(first_timed));

        let fade_end = first_timed + 0.5;
        assert!(!at(frame(&mut show, fade_end - 0.2)).visible, "the entrance stays hidden at 60% Fade");
        assert!(show.media_cues.is_empty(), "no cue runs under the Fade");
        assert_eq!(show.slide_start, 0.0);
        assert_eq!(frame(&mut show, fade_end), 0.0);
        assert_eq!(std::mem::take(&mut show.media_cues), [(sound, "play".to_string())], "the Play cue runs once at Fade completion");
        assert!(!at(frame(&mut show, fade_end + 0.125)).visible, "the authored entrance delay still applies");
        let partial = at(frame(&mut show, fade_end + 0.375));
        assert!(partial.visible && (0.0..1.0).contains(&partial.opacity), "the entrance is now fading in");
        assert!(show.media_cues.is_empty(), "later frames do not replay the cue");
    }
}

#[test]
fn a_hidden_show_keeps_the_press_deadline_before_the_first_timed_frame() {
    use deckcraft_model::anim::{AnimStart, Transition};

    let mut doc = deck_with_first_animation(AnimStart::WithPrevious);
    Arc::make_mut(&mut doc.slides[1]).transition = Some(Transition { kind: "fade".into(), duration_ms: 500, ..Default::default() });
    let mut show = Show::new(&doc, 0, false, false);
    let enter = show.state.next(&doc);
    assert!(show.apply(enter, &doc, 10.0));
    show.observe_visible_frame(11.95, web_time::Instant::now());
    show.trans.as_mut().unwrap().progress(11.95);
    assert!(show.step_start > 12.0, "the untimed visible draw still holds the entrance");

    assert!(show.advance_hidden(&mut None, &crate::media::MediaHost::default(), &doc, 12.0));
    assert!(show.trans.is_none());
    assert_eq!(show.step_start, 10.5, "without a timed draw, hidden playback uses the press deadline");
    assert!(show.state.playing);
}

#[test]
fn a_bound_fade_keeps_its_deadline_when_the_show_is_hidden() {
    use deckcraft_model::anim::{AnimStart, Transition};

    let mut doc = deck_with_first_animation(AnimStart::WithPrevious);
    Arc::make_mut(&mut doc.slides[1]).transition = Some(Transition { kind: "fade".into(), duration_ms: 500, ..Default::default() });
    let mut show = Show::new(&doc, 0, false, false);
    let enter = show.state.next(&doc);
    assert!(show.apply(enter, &doc, 0.0));

    let wall = web_time::Instant::now();
    show.observe_visible_frame(1.95, wall);
    assert_eq!(show.trans.as_mut().unwrap().progress(1.95), 0.0);
    show.observe_visible_frame(2.0, wall);
    assert_eq!(show.trans.as_mut().unwrap().progress(2.0), 0.0);

    let deadline = show.step_start;
    assert_eq!(deadline, 2.5);
    assert!(show.advance_hidden(&mut None, &crate::media::MediaHost::default(), &doc, 2.1));
    assert_eq!(show.trans.as_ref().expect("hidden tick keeps the bound Fade").clock, Some(2.0));
    assert_eq!(show.step_start, deadline);

    show.observe_visible_frame(2.25, wall);
    assert_eq!(show.trans.as_mut().unwrap().progress(2.25), 0.5, "the visible Fade resumes from its bound clock");
    assert!(show.advance_hidden(&mut None, &crate::media::MediaHost::default(), &doc, deadline - 0.01));
    assert!(show.trans.is_some());
    assert!(show.advance_hidden(&mut None, &crate::media::MediaHost::default(), &doc, deadline));
    assert!(show.trans.is_none(), "the hidden tick settles the Fade at the bound deadline");
    assert_eq!(show.step_start, deadline);
}

#[test]
fn a_late_drawn_fade_can_still_be_finished() {
    use deckcraft_model::anim::{AnimStart, Transition};

    let mut doc = deck_with_first_animation(AnimStart::WithPrevious);
    Arc::make_mut(&mut doc.slides[1]).transition = Some(Transition { kind: "fade".into(), duration_ms: 500, ..Default::default() });
    // The input comes long after the press, before and after the Fade's clock is bound.
    for first_timed in [None, Some(2.0)] {
        let mut show = Show::new(&doc, 0, false, false);
        let enter = show.state.next(&doc);
        assert!(show.apply(enter, &doc, 0.0));
        show.trans.as_mut().unwrap().progress(1.95);
        if let Some(now) = first_timed {
            show.observe_visible_frame(now, web_time::Instant::now());
        }
        assert!(show.finish_transition(2.1), "the Fade is still on screen with its clock at {first_timed:?}");
        assert!(show.trans.is_none());
    }
}

#[test]
fn a_subminimum_fade_queues_pause_once_when_the_show_becomes_visible() {
    use deckcraft_model::{
        AnimClass, Animation, MediaClip, Shape, ShapeKind,
        anim::{AnimStart, Transition},
    };

    let mut doc = deck_with_first_animation(AnimStart::WithPrevious);
    let sound = ShapeId(doc.alloc_id().unwrap());
    let slide = Arc::make_mut(&mut doc.slides[1]);
    slide.transition = Some(Transition { kind: "fade".into(), duration_ms: 5, ..Default::default() });
    slide.shapes.push(Shape { id: sound, kind: ShapeKind::Media(MediaClip::default()), ..Default::default() });
    slide.animations.push(Animation {
        shape: sound,
        class: AnimClass::Media,
        effect: "pause".into(),
        start: AnimStart::WithPrevious,
        ..Default::default()
    });

    let mut show = Show::new(&doc, 0, false, false);
    let enter = show.state.next(&doc);
    assert!(show.apply(enter, &doc, 0.0));
    let initial_deadline = show.step_start;
    assert!(show.advance_hidden(&mut None, &crate::media::MediaHost::default(), &doc, 0.006));
    assert!(show.trans.is_some());
    assert!(show.media_cues.is_empty(), "a hidden tick past the authored duration is still under the Fade");
    assert_eq!(initial_deadline, 0.01);
    assert_eq!(show.step_start, initial_deadline);

    let wall = web_time::Instant::now();
    let first_timed = 0.008;
    for now in [0.007, first_timed] {
        show.observe_visible_frame(now, wall);
        show.cue_media(&doc, show.state.step, now - show.step_start);
        assert_eq!(show.trans.as_mut().unwrap().progress(now), 0.0);
        assert!(show.media_cues.is_empty());
    }
    assert_eq!(show.trans.as_ref().unwrap().clock, Some(first_timed));

    let fade_end = first_timed + 0.01;
    show.observe_visible_frame(fade_end, wall);
    show.cue_media(&doc, show.state.step, fade_end - show.step_start);
    assert_eq!(std::mem::take(&mut show.media_cues), [(sound, "pause".to_string())]);
    show.cue_media(&doc, show.state.step, fade_end + 0.001 - show.step_start);
    assert!(show.media_cues.is_empty(), "later frames must not toggle Pause again");
}

#[test]
fn going_back_plays_the_left_slides_transition_reversed() {
    // #1531: Back plays the transition of the slide being left, in reverse.
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "fade", "index": 0})).unwrap();
    s.execute("transition.set", &json!({"kind": "push", "index": 1})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let h = harness(s, Services::default());
    let ctx = &h.ctx;
    let media = crate::media::MediaHost::default();
    let room = vec2(96.0, 54.0) / ctx.pixels_per_point();
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let _ = prepare(&mut show, &doc, &media, ctx, 0.0, &[], room);
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::Slide(1));
    assert!(show.apply(a, &doc, 0.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    let _ = prepare(&mut show, &doc, &media, ctx, 1.0, &[], room);
    let a = show.state.prev(&doc);
    assert_eq!(a, ShowAction::Slide(0));
    assert!(show.apply(a, &doc, 1.0));
    let tr = show.trans.as_ref().expect("going back plays a transition");
    assert_eq!((tr.kind.as_str(), tr.reverse, tr.from), ("push", true, Some(1)), "B's push, reversed, not A's fade");

    // Forward again: B's own transition, forward.
    let _ = prepare(&mut show, &doc, &media, ctx, 2.0, &[], room);
    let a = show.state.next(&doc);
    assert!(show.apply(a, &doc, 2.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    // A jump to an earlier slide is not Back: the slide's own transition plays.
    let _ = prepare(&mut show, &doc, &media, ctx, 3.0, &[], room);
    let a = show.state.goto(&doc, 0);
    assert!(show.apply(a, &doc, 3.0));
    let tr = show.trans.as_ref().expect("A's fade plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("fade", false));
}

#[test]
fn media_in_the_click_sequence_plays_with_its_step() {
    // #116: media set to play in the click sequence never started; only a click on it did.
    let s = deckcraft_engine::Session::with_new();
    let mut doc = s.active().unwrap().doc.clone();
    let id = doc.slides[0].shapes[0].id;
    let play = |delay_ms| deckcraft_model::Animation {
        shape: id,
        class: deckcraft_model::AnimClass::Media,
        effect: "play".into(),
        duration_ms: 5000,
        delay_ms,
        ..Default::default()
    };
    std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut doc).slides[0]).animations = vec![play(0), play(2000)];
    let mut show = Show::new(&doc, 0, false, false);
    assert!(show.apply(ShowAction::Slide(0), &doc, 0.0));
    // Next: the first step plays and sets off its Play once.
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::PlayStep(0));
    assert!(show.apply(a, &doc, 1.0));
    show.cue_media(&doc, 0, 0.0);
    show.cue_media(&doc, 0, 0.5);
    assert_eq!(std::mem::take(&mut show.media_cues), [(id, "play".to_string())]);
    // The step doesn't wait for the video: the step clock ends it at once.
    assert_eq!(show.timeline(&doc).step_duration(0), 0.0);
    let a = show.state.step_done(&doc);
    assert!(show.apply(a, &doc, 1.0));
    assert!(show.media_cues.is_empty(), "set off once");
    // Next again, before the second Play's delay: cutting the step short still sets it off.
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::PlayStep(1));
    assert!(show.apply(a, &doc, 2.0));
    show.cue_media(&doc, 1, 0.5);
    assert!(show.media_cues.is_empty());
    let a = show.state.step_done(&doc);
    assert!(show.apply(a, &doc, 2.6));
    assert_eq!(std::mem::take(&mut show.media_cues), [(id, "play".to_string())]);
    // Going back doesn't set anything off.
    let a = show.state.prev(&doc);
    assert!(show.apply(a, &doc, 3.0));
    show.cue_media(&doc, 1, 9.0);
    assert!(show.media_cues.is_empty());
}

fn deck_with_first_animation(start: deckcraft_model::anim::AnimStart) -> Presentation {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let mut doc = Presentation::clone(&s.active().unwrap().doc);
    let slide = std::sync::Arc::make_mut(&mut doc.slides[1]);
    let shape = slide.shapes[0].id;
    slide.animations = vec![deckcraft_model::anim::Animation { shape, start, duration_ms: 3000, ..Default::default() }];
    doc
}

#[test]
fn a_first_animation_after_or_with_previous_plays_when_the_slide_appears() {
    // #631: it was started twice and the second start finished it, so the slide appeared
    // fully built.
    use deckcraft_model::anim::AnimStart;
    for start in [AnimStart::AfterPrevious, AnimStart::WithPrevious] {
        let doc = deck_with_first_animation(start);
        // Starting the show on the slide.
        let mut show = Show::new(&doc, 1, false, false);
        show.after_enter(&doc, 5.0);
        assert_eq!((show.state.step, show.state.playing), (0, true), "{start:?} from the start");
        assert_eq!(show.step_start, 5.0);
        // Arriving from the slide before.
        let mut show = Show::new(&doc, 0, false, false);
        let a = show.state.next(&doc);
        assert!(matches!(a, ShowAction::Slide(1)));
        assert!(show.apply(a, &doc, 7.0));
        assert_eq!((show.state.step, show.state.playing), (0, true), "{start:?} on arrival");
    }
    // On Click still waits for the click.
    let doc = deck_with_first_animation(AnimStart::OnClick);
    let mut show = Show::new(&doc, 1, false, false);
    show.after_enter(&doc, 5.0);
    assert_eq!((show.state.step, show.state.playing), (0, false));
    assert!(matches!(show.state.next(&doc), ShowAction::PlayStep(0)));
}

#[test]
fn cutting_a_transition_starts_the_deferred_entrance_and_media_clock() {
    use deckcraft_model::{AnimClass, Animation, MediaClip, Shape, ShapeKind, anim::AnimStart};

    let entered = 10.0;
    let cut = 10.5;
    for (start, delay_ms) in [(AnimStart::WithPrevious, 0), (AnimStart::AfterPrevious, 250)] {
        let mut doc = deck_with_first_animation(start);
        let sound = ShapeId(doc.alloc_id().unwrap());
        let slide = std::sync::Arc::make_mut(&mut doc.slides[1]);
        slide.transition = Some(deckcraft_model::anim::Transition { kind: "fade".into(), duration_ms: 3000, ..Default::default() });
        let id = slide.animations[0].shape;
        slide.animations[0] =
            Animation { shape: id, class: AnimClass::Entrance, effect: "fade".into(), start, duration_ms: 500, delay_ms, ..Default::default() };
        slide.shapes.push(Shape { id: sound, kind: ShapeKind::Media(MediaClip::default()), ..Default::default() });
        slide.animations.push(Animation {
            shape: sound,
            class: AnimClass::Media,
            effect: "play".into(),
            start: AnimStart::WithPrevious,
            duration_ms: 5000,
            ..Default::default()
        });

        let mut show = Show::new(&doc, 0, false, false);
        let enter = show.state.next(&doc);
        assert_eq!(enter, ShowAction::Slide(1));
        assert!(show.apply(enter, &doc, entered));
        assert_eq!(show.step_start, 13.0);
        show.cue_media(&doc, 0, 10.25 - show.step_start);
        assert!(show.media_cues.is_empty(), "the cue waits while the transition plays");

        assert!(show.finish_transition(cut));
        assert!(show.trans.is_none(), "the slide is revealed in the cut pass");
        assert_eq!((show.state.slide, show.state.step, show.state.playing), (1, 0, true));
        assert_eq!(show.step_start, cut);
        assert_eq!(show.slide_start, entered);
        show.cue_media(&doc, 0, cut - show.step_start);
        assert_eq!(std::mem::take(&mut show.media_cues), [(sound, "play".to_string())], "the due cue fires in the cut pass");

        let tl = ShowState::timeline(&doc, 1);
        let at = |now: f64| state_for(&tl, id, show.state.step, now - show.step_start, &[], &[]);
        let starts_at = cut + f64::from(delay_ms) / 1000.0;
        assert!(!at(starts_at - 0.125).visible, "the authored delay still belongs to this step");
        let partial = at(starts_at + 0.125);
        assert!(partial.visible && (0.0..1.0).contains(&partial.opacity), "the entrance is in progress before the original deadline");
        let done = show.state.step_done(&doc);
        assert!(show.apply(done, &doc, starts_at + 0.5));
        assert!(show.media_cues.is_empty(), "reaching the end of the step does not replay the cue");
        assert!(!show.state.playing);
    }
}

/// A running show on the first of three slides, with presenter view off.
fn show_of_three() -> egui_kittest::Harness<'static, SlideApp> {
    show_of_with_hidden(3, &[])
}

/// A running show on the first of `slides`, with `hidden` slides hidden.
fn show_of_with_hidden(slides: usize, hidden: &[usize]) -> egui_kittest::Harness<'static, SlideApp> {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    for &i in hidden {
        session.execute("slide.hide", &json!({"index": i, "hidden": true})).unwrap();
    }
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness
}

fn show_wheel(harness: &mut egui_kittest::Harness<'static, SlideApp>, at: Pos2, y: f32, modifiers: egui::Modifiers) {
    harness.input_mut().events.push(egui::Event::PointerMoved(at));
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers,
    });
    harness.run_steps(40);
}

/// #1286: in the show, Ctrl+wheel (Cmd+wheel on a Mac) zooms the slide and does not turn the
/// page; the plain wheel still turns it.
#[test]
fn ctrl_wheel_zooms_the_show_and_the_plain_wheel_turns_the_page() {
    for held in [egui::Modifiers::CTRL, egui::Modifiers::COMMAND] {
        let mut h = show_of_three();
        let centre = pos2(500.0, 350.0);
        let fit = h.state().show.as_ref().unwrap().view.zoom;
        h.key_press(egui::Key::Z);
        h.run_steps(2);
        assert!(h.state().show.as_ref().unwrap().zoom_arm);
        show_wheel(&mut h, centre, 4.0, held);
        let show = h.state().show.as_ref().expect("still showing");
        assert_eq!(show.state.slide, 0, "{held:?}: the zoom wheel does not turn the page");
        assert!(show.zoomed && show.view.zoom > fit, "{held:?}: wheel zooms above fit");
        assert!(show.zoom_window().is_some());
        assert!(!show.zoom_arm, "wheel zoom takes over the armed click");

        show_wheel(&mut h, centre, -4.0, held);
        let show = h.state().show.as_ref().expect("still showing");
        assert_eq!(show.state.slide, 0, "{held:?}: zooming out does not go back a page either");
        assert!(!show.zoomed && show.zoom_window().is_none(), "{held:?}: back to the whole slide");
        assert!((show.view.zoom - fit).abs() < fit * 1e-3);

        show_wheel(&mut h, centre, -3.0, egui::Modifiers::NONE);
        // #1724: a -3.0 wheel event is three lines, so three slides (clamped to the last of three).
        assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 2, "the plain wheel turns the page");
    }
}

/// #1724: two discrete wheel notches inside the trackpad's old 0.35 s cooldown turn two slides.
/// One notch is one slide; the second notch must not be dropped by a gesture gate.
#[test]
fn two_wheel_notches_inside_the_trackpad_cooldown_turn_two_slides() {
    let mut h = show_of_three();
    let centre = pos2(500.0, 350.0);
    let notch = |harness: &mut egui_kittest::Harness<'static, SlideApp>, steps: usize| {
        harness.input_mut().events.push(egui::Event::PointerMoved(centre));
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, -1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(steps);
    };
    notch(&mut h, 4);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 1, "one notch turns one slide");
    notch(&mut h, 4);
    assert_eq!(
        h.state().show.as_ref().expect("still showing").state.slide,
        2,
        "a second notch inside the old trackpad cooldown still turns the next slide"
    );
}

/// #1724: on the end screen a discrete wheel notch keeps the old semantics: forward exits
/// the show, back resumes the last slide instead of jumping.
#[test]
fn wheel_on_the_end_screen_exits_forward_and_resumes_back() {
    let mut h = show_of_three();
    let centre = pos2(500.0, 350.0);
    let line = |harness: &mut egui_kittest::Harness<'static, SlideApp>, y: f32| {
        harness.input_mut().events.push(egui::Event::PointerMoved(centre));
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(4);
    };
    line(&mut h, -1.0);
    line(&mut h, -1.0);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 2);
    line(&mut h, -1.0);
    assert!(h.state().show.as_ref().expect("still showing").ended, "past the last slide: the end screen");
    // Back resumes the last slide instead of jumping to the one before it.
    line(&mut h, 1.0);
    let show = h.state().show.as_ref().expect("still showing");
    assert!(!show.ended, "a backward notch leaves the end screen");
    assert_eq!(show.state.slide, 2, "it resumes the last slide");
    // Forward past the end again, then a forward notch exits.
    line(&mut h, -1.0);
    assert!(h.state().show.as_ref().expect("still showing").ended);
    line(&mut h, -1.0);
    assert!(h.state().show.is_none(), "a forward notch on the end screen exits the show");
}

/// Backward from an end screen reached on a hidden tail resumes the last visible slide, not the
/// hidden slide the show was left on.
#[test]
fn wheel_back_on_an_end_screen_from_a_hidden_tail_resumes_the_last_visible_slide() {
    let mut h = show_of_with_hidden(4, &[3]);
    let doc = h.state().session.active().unwrap().doc.clone();
    h.state_mut().show.as_mut().unwrap().state.goto(&doc, 3);
    h.run_steps(2);
    show_wheel(&mut h, pos2(500.0, 350.0), -1.0, egui::Modifiers::NONE);
    assert!(h.state().show.as_ref().expect("still showing").ended, "the hidden tail has no forward slide");
    show_wheel(&mut h, pos2(500.0, 350.0), 1.0, egui::Modifiers::NONE);
    let show = h.state().show.as_ref().expect("still showing");
    assert!(!show.ended, "a backward notch leaves the end screen");
    assert_eq!(show.state.slide, 2, "it resumes the last visible slide, not the hidden one");
}

/// A looping show wraps a forward wheel notch from the last visible slide to the first instead
/// of entering the end screen.
#[test]
fn wheel_forward_on_the_last_slide_wraps_in_a_looping_show() {
    let mut h = show_of_three();
    let st = h.state_mut().session.active_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).show.loop_until_esc = true;
    let centre = pos2(500.0, 350.0);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 2);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    let show = h.state().show.as_ref().expect("still showing");
    assert!(!show.ended, "the looping show does not end");
    assert_eq!(show.state.slide, 0, "it wraps to the first visible slide");
}

/// The wheel turns slides through the show's visible order, so a hidden slide is skipped as
/// ←/→ skip it instead of opening it through `ShowState::goto`.
#[test]
fn a_wheel_notch_skips_a_hidden_slide() {
    let mut h = show_of_with_hidden(3, &[1]);
    let centre = pos2(500.0, 350.0);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 2, "the hidden middle slide is skipped");
    show_wheel(&mut h, centre, 1.0, egui::Modifiers::NONE);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 0, "back also skips it");
}

/// Two notches in one frame are applied in the order they arrived: a backward then a forward
/// notch at the first slide still moves forward (a signed net would cancel them out).
#[test]
fn a_backward_then_forward_notch_in_one_frame_still_moves_forward() {
    let mut h = show_of_three();
    let centre = pos2(500.0, 350.0);
    h.input_mut().events.push(egui::Event::PointerMoved(centre));
    for y in [1.0_f32, -1.0] {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.run_steps(4);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 1, "the forward notch still moves one slide");
}

/// A backward notch with two lines on the end screen resumes the last slide and still steps one
/// more back, matching the per-line contract of the ordinary-slide path.
#[test]
fn two_backward_lines_on_the_end_screen_reach_the_penultimate_slide() {
    let mut h = show_of_three();
    let centre = pos2(500.0, 350.0);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    assert!(h.state().show.as_ref().expect("still showing").ended, "at the end screen");
    show_wheel(&mut h, centre, 2.0, egui::Modifiers::NONE);
    let show = h.state().show.as_ref().expect("still showing");
    assert!(!show.ended, "two backward lines leave the end screen");
    assert_eq!(show.state.slide, 1, "the last slide then one more back");
}

/// A hidden slide after the last visible one has no forward neighbour; a notch there still shows
/// the end screen instead of doing nothing.
#[test]
fn a_forward_notch_on_a_hidden_slide_after_the_last_visible_ones_ends_the_show() {
    let mut h = show_of_with_hidden(4, &[3]);
    let doc = h.state().session.active().unwrap().doc.clone();
    h.state_mut().show.as_mut().unwrap().state.goto(&doc, 3);
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 3);
    show_wheel(&mut h, pos2(500.0, 350.0), -1.0, egui::Modifiers::NONE);
    assert!(h.state().show.as_ref().expect("still showing").ended, "no visible slide ahead: the end screen");
}

/// A completed forward wheel notch past the last slide reaches the end screen and then exits,
/// the same way a trackpad flick does; a partial line still does nothing.
#[test]
fn a_forward_wheel_notch_past_the_last_slide_reaches_the_end_screen() {
    let mut h = show_of_three();
    let centre = pos2(500.0, 350.0);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 2);
    // A partial line on the last slide does not end the show.
    show_wheel(&mut h, centre, -0.4, egui::Modifiers::NONE);
    assert!(!h.state().show.as_ref().expect("still showing").ended, "a partial notch does not reach the end screen");
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    assert!(h.state().show.as_ref().expect("still showing").ended, "a completed forward notch reaches the end screen");
    show_wheel(&mut h, centre, -1.0, egui::Modifiers::NONE);
    assert!(h.state().show.is_none(), "forward on the end screen exits the show");
}

/// A zoom at the top of the letterboxed slide keeps the slide over the fitted picture, as production's zoom window
/// stays on the slide: its top edge stays at the picture's, not pushed up to the window's.
#[test]
fn a_zoom_at_the_slides_top_stays_over_the_fitted_picture() {
    use craft::behavior::kurbo::Point;
    let mut h = show_of_three();
    let fitted = h.state().show.as_ref().unwrap().view;
    let top = fitted.to_screen(Point::ZERO).y;
    assert!(top > fitted.rect.top() + 1.0, "premise: the slide is letterboxed: {top} in {:?}", fitted.rect);
    show_wheel(&mut h, pos2(fitted.rect.center().x, top + 1.0), 4.0, egui::Modifiers::CTRL);
    h.run_steps(2);
    let show = h.state().show.as_ref().expect("still showing");
    assert!(show.zoomed, "the wheel zooms in");
    let zoomed = show.view.to_screen(Point::ZERO).y;
    assert!(zoomed <= top + 0.5, "the zoomed slide still covers the picture's top: {zoomed} against {top}");
    assert!(zoomed > fitted.rect.top() + 1.0, "the slide is not pushed up to the window's top: {zoomed}");
}

/// Number keys pressed in the audience window, or in the presenter window when `presenter`, type a slide number
/// that Escape clears and Enter goes to.
fn typed_digits_go_to_a_slide(presenter: bool) {
    use egui_kittest::kittest::Queryable;

    let mut h = show_of_three();
    if presenter {
        let doc = h.state().session.active().unwrap().doc.clone();
        h.state_mut().show = Some(Show::new(&doc, 0, false, true));
        h.run_steps(2);
        h.get_by_label("Next ▶").click();
    } else {
        click_at(&mut h, pos2(500.0, 350.0));
    }
    h.key_press(egui::Key::Home);
    h.run_steps(2);
    for (number, key) in [
        egui::Key::Num0,
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
        egui::Key::Num5,
        egui::Key::Num6,
        egui::Key::Num7,
        egui::Key::Num8,
        egui::Key::Num9,
    ]
    .into_iter()
    .enumerate()
    {
        h.key_press(key);
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().goto.parse::<usize>().unwrap(), number, "{key:?}, presenter={presenter}");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.state().show.as_ref().unwrap().goto.is_empty());
    }
    h.key_press(egui::Key::Num3);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert_eq!(show.state.slide, 2, "typed slide 3 is zero-based slide 2");
    assert!(show.goto.is_empty());
}

/// A window backs out of its own modes; typed navigation has one command owner.
#[test]
fn show_keys_move_the_show_state_in_order() {
    use ShowCommands::*;
    use craft::ui::canvas::{CanvasTool, ToolContext, ToolKey};

    #[derive(Clone, Debug, Default, PartialEq)]
    struct State {
        slide: usize,
        typed: String,
        own_grid: bool,
        other_grid: bool,
        zoomed: bool,
        armed: bool,
        ended: bool,
        blank: Option<Blank>,
    }
    let base = State { slide: 1, ..Default::default() };
    let zoomed = State { zoomed: true, ..base.clone() };
    let grid = State { own_grid: true, ..zoomed.clone() };
    let typed = State { typed: "3".into(), ..grid.clone() };
    let rows = [
        ("Cancel clears typed input first", typed.clone(), Cancel, grid.clone(), true),
        ("Cancel closes only its grid", grid.clone(), Cancel, zoomed.clone(), true),
        ("Cancel leaves zoom", zoomed.clone(), Cancel, base.clone(), true),
        ("Cancel ends", base.clone(), Cancel, base.clone(), false),
        ("Cancel leaves armed zoom", State { armed: true, ..base.clone() }, Cancel, base.clone(), true),
        ("Back skips typed clearing", typed.clone(), Back, State { typed: "3".into(), ..zoomed.clone() }, true),
        ("Back leaves zoom", zoomed.clone(), Back, base.clone(), true),
        ("Back ends", base.clone(), Back, base.clone(), false),
        ("Cancel leaves the other grid", State { other_grid: true, ..base.clone() }, Cancel, State { other_grid: true, ..base.clone() }, false),
        ("Back leaves the other grid", State { other_grid: true, ..base.clone() }, Back, State { other_grid: true, ..base.clone() }, false),
        ("Enter goes to the typed slide", State { typed: "3".into(), ..zoomed.clone() }, GoToTyped, State { slide: 2, ..base.clone() }, true),
        ("empty Enter advances", base.clone(), GoToTyped, State { slide: 2, ..base.clone() }, true),
        // PLAN: plan error: nonempty invalid Enter stays on the slide, including the end screen; only empty Enter is Next.
        ("zero is invalid", State { typed: "0".into(), ..base.clone() }, GoToTyped, base.clone(), true),
        ("out of range is invalid", State { typed: "99".into(), ..base.clone() }, GoToTyped, base.clone(), true),
        (
            "invalid Enter keeps the end screen",
            State { typed: "99".into(), ended: true, ..base.clone() },
            GoToTyped,
            State { ended: true, ..base.clone() },
            true,
        ),
        ("Backspace removes one digit", State { typed: "23".into(), ..base.clone() }, EraseTyped, State { typed: "2".into(), ..base.clone() }, true),
        ("empty Backspace goes back", base.clone(), EraseTyped, State { slide: 0, ..base.clone() }, true),
        ("Next clears zoom", zoomed.clone(), Next, State { slide: 2, ..base.clone() }, true),
        ("Previous clears zoom", zoomed.clone(), Previous, State { slide: 0, ..base.clone() }, true),
        ("Next on the end screen ends", State { ended: true, ..base.clone() }, Next, State { ended: true, ..base.clone() }, false),
        ("empty Enter on the end screen ends", State { ended: true, ..base.clone() }, GoToTyped, State { ended: true, ..base.clone() }, false),
        ("grid blocks navigation", grid.clone(), Next, grid.clone(), true),
        ("grid blocks digits", grid.clone(), Digit3, grid.clone(), true),
        ("G closes its grid", grid.clone(), Grid, zoomed.clone(), true),
        ("black turns on", base.clone(), Black, State { blank: Some(Blank::Black), ..base.clone() }, true),
        ("black toggles off", State { blank: Some(Blank::Black), ..base.clone() }, Black, base.clone(), true),
        (
            "white replaces black",
            State { blank: Some(Blank::Black), ..base.clone() },
            White,
            State { blank: Some(Blank::White), ..base.clone() },
            true,
        ),
        ("white toggles off", State { blank: Some(Blank::White), ..base.clone() }, White, base.clone(), true),
    ];
    let h = show_of_three();
    let doc = h.state().session.active().unwrap().doc.clone();
    let view = h.state().show.as_ref().unwrap().view;
    let pixels_per_point = h.ctx.pixels_per_point();
    let scheme = craft::ui::runtime::env::Env::of_root(&h.ctx)
        .view()
        .get::<craft::behavior::ZoomScheme>()
        .with_hundred(view.zoom * f64::from(pixels_per_point));
    let zoom = ShowZoomInputs { size: Size::new(doc.slide_size.width, doc.slide_size.height), pixels_per_point, scheme: &scheme };
    let digits = [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9];
    for presenter in [false, true] {
        for (name, before, command, after, keep) in &rows {
            let mut show = Show::new(&doc, before.slide, false, true);
            show.view = view;
            for digit in before.typed.chars() {
                let command = digits[digit.to_digit(10).unwrap() as usize];
                assert!(run_command(&mut show, &doc, 0.0, command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom));
            }
            if before.zoomed {
                show.zoom_at(view.center, &zoom);
            }
            show.zoom_arm = before.armed;
            show.grid = if presenter { before.other_grid } else { before.own_grid };
            show.presenter_grid = if presenter { before.own_grid } else { before.other_grid };
            show.ended = before.ended;
            show.blank = before.blank;
            let read = |show: &Show| State {
                slide: show.state.slide,
                typed: show.goto.clone(),
                own_grid: if presenter { show.presenter_grid } else { show.grid },
                other_grid: if presenter { show.grid } else { show.presenter_grid },
                zoomed: show.zoomed,
                armed: show.zoom_arm,
                ended: show.ended,
                blank: show.blank,
            };
            assert_eq!(read(&show), *before, "{name}, presenter={presenter}: premise");
            let mut out = Out { keep: true, actions: vec![] };
            let mut cx = ToolContext::new(view.rect, None);
            let mut mic = None;
            let mut tool = ShowTool { show: &mut show, doc: &doc, mic: &mut mic, under: None, out: &mut out };
            for key in [ToolKey::Submit, ToolKey::Cancel, ToolKey::delete(false)] {
                assert!(!tool.key(&key, &mut cx), "the show scope owns {key:?}");
            }
            assert!(out.keep && out.actions.is_empty(), "tool keys cannot enqueue navigation beside the scope's command");
            assert_eq!(read(&show), *before, "tool keys leave command state alone");
            assert_eq!(
                run_command(&mut show, &doc, 1.0, *command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom),
                *keep,
                "{name}, presenter={presenter}"
            );
            assert_eq!(read(&show), *after, "{name}, presenter={presenter}");
        }
        for (number, command) in digits.into_iter().enumerate() {
            let mut show = Show::new(&doc, 0, false, true);
            assert!(run_command(&mut show, &doc, 1.0, command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom));
            assert_eq!(show.goto.parse::<usize>().unwrap(), number, "digit command in either window");
        }
        typed_digits_go_to_a_slide(presenter);
    }
    for key in [egui::Key::B, egui::Key::W] {
        let mut h = show_of_three();
        h.key_press(key);
        h.run_steps(2);
        assert!(h.state().show.as_ref().unwrap().blank.is_some());
        click_at(&mut h, pos2(500.0, 350.0));
        h.run_steps(2);
        let show = h.state().show.as_ref().unwrap();
        assert!(show.blank.is_none(), "a slide click clears blanking");
        assert_eq!(show.state.slide, 0, "clearing blanking does not advance");
    }
}

/// Hidden logic keeps playing from wall time even though `run_logic` leaves egui's input
/// time at the last visible frame. A visible pass re-anchors instead of shifting a pause.
#[test]
fn hidden_logic_advances_the_show_and_visible_frames_reanchor() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, true);
    show.started = true;
    show.step_start = 10.0;
    show.slide_start = 10.0;
    show.step_end = 10.0;
    show.show_start = 10.0;
    show.last_move = 10.0;
    show.timer = PresenterTimer::start(10.0);
    let t0 = web_time::Instant::now();
    show.observe_visible_frame(10.0, t0);
    assert_eq!(show.hidden_logic_time(10.0, t0), 10.0, "the first hidden tick starts at the last visible time");
    let hidden = show.hidden_logic_time(10.0, t0 + std::time::Duration::from_secs(2));
    assert!((hidden - 12.0).abs() < 1e-9, "hidden logic advances the show time: {hidden}");
    assert!((show.presenter_elapsed(hidden) - 2.0).abs() < 1e-9, "presenter time keeps running");
    assert!((show.clock_snapshot().step_start - 10.0).abs() < 1e-9, "the clock origin is not shifted");
    let later = show.hidden_logic_time(10.0, t0 + std::time::Duration::from_secs(5));
    assert!((later - 15.0).abs() < 1e-9, "repeated hidden ticks do not stack a pause: {later}");
    show.observe_visible_frame(20.0, t0 + std::time::Duration::from_secs(10));
    assert_eq!(show.hidden_logic_time(20.0, t0 + std::time::Duration::from_secs(10)), 20.0, "a visible frame re-anchors");
}

#[test]
fn presenter_timer_pauses_resets_and_notes_size_clamps() {
    let mut t = PresenterTimer::start(10.0);
    assert!((t.elapsed(12.5) - 2.5).abs() < 1e-9);
    t.toggle(15.0);
    assert!(t.paused());
    assert!((t.elapsed(100.0) - 5.0).abs() < 1e-9);
    t.reset(100.0);
    assert!(t.paused());
    assert_eq!(t.elapsed(200.0), 0.0);
    t.toggle(200.0);
    assert!(!t.paused());
    assert!((t.elapsed(203.0) - 3.0).abs() < 1e-9);
    t.reset(203.0);
    assert!(!t.paused());
    assert!((t.elapsed(204.0) - 1.0).abs() < 1e-9);
    let bad = PresenterTimer::start(f64::NAN);
    assert_eq!(bad.elapsed(f64::INFINITY), 0.0);
}

#[test]
fn a_typed_slide_number_jumps_and_then_expires() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.push_slide_number('1', 10.0);
    show.push_slide_number('2', 10.2);
    assert_eq!(show.goto, "12");
    assert_eq!(show.take_goto(), Some(11));
    assert!(show.goto.is_empty());
    show.push_slide_number('0', 1.0);
    assert_eq!(show.take_goto(), None, "slide 0 is not a slide");
    show.push_slide_number('4', 5.0);
    show.expire_goto(7.0);
    assert_eq!(show.goto, "4");
    show.expire_goto(8.1);
    assert!(show.goto.is_empty());
    show.push_slide_number('9', 0.0);
    assert!(show.clear_goto());
    assert!(!show.clear_goto());
    for _ in 0..6 {
        show.push_slide_number('9', 1.0);
    }
    assert_eq!(show.goto.len(), GOTO_DIGITS);
    show.push_slide_number('a', 1.0);
    assert!(show.goto.chars().all(|c| c.is_ascii_digit()));
}

#[test]
fn back_leaves_a_slide_whose_first_animation_is_with_previous() {
    // #844: Back on such a slide undid its first step, and the next frame played that step
    // again by itself, so Back never reached the slide before.
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let id = session.active().unwrap().doc.slides[1].shapes[0].id;
    session
        .execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "withPrevious", "duration": 500}))
        .unwrap();
    // PLAN: plan error: the kept Back animation trial needs 0.25 s steps to finish its entrance in eight steps.
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowRight);
    // The first step plays by itself and ends (0.5 s; a frame is 0.25 s).
    harness.run_steps(8);
    let st = &harness.state().show.as_ref().unwrap().state;
    assert_eq!((st.slide, st.step, st.playing), (1, 1, false), "on slide 2, fully built");
    for _ in 0..5 {
        harness.key_press(egui::Key::ArrowLeft);
        harness.run_steps(2);
    }
    let st = &harness.state().show.as_ref().unwrap().state;
    assert_eq!(st.slide, 0, "five Backs leave slide 2 (step {}, playing {})", st.step, st.playing);
}

/// Click-target state follows show instance, reading/presenter modes, grid, and other layout
/// changes instead of retaining a stale target.
#[test]
fn input_state_tracks_the_modes_that_move_show_click_targets() {
    let h = show_of_three();
    let doc = &h.state().session.active().unwrap().doc;
    let mut show = Show::new(doc, 0, false, false);
    show.view = h.state().show.as_ref().unwrap().view;
    let base = show.input_state();
    assert_eq!(show.input_state(), base);

    show.instance += 1;
    assert_ne!(show.input_state(), base, "a new show instance is a new input target");
    show.instance = base.instance;

    show.reading = true;
    assert_ne!(show.input_state(), base, "the reading layout moves the slide");
    show.reading = false;

    show.presenter = true;
    assert_ne!(show.input_state(), base, "presenter view changes the available area");
    show.presenter = false;

    show.grid = true;
    assert_ne!(show.input_state(), base, "See All Slides replaces the slide with thumbnails");
    show.grid = false;

    show.pen = true;
    assert_ne!(show.input_state(), base, "the pen changes what a drag means");
    show.pen = false;

    show.laser = true;
    assert_ne!(show.input_state(), base, "the laser changes what a drag means");
    show.laser = false;

    show.zoom_arm = true;
    assert_ne!(show.input_state(), base, "armed zoom changes what a click means");
    show.zoom_arm = false;

    let view = show.view;
    show.view.zoom *= 2.0;
    show.zoomed = true;
    assert_ne!(show.input_state(), base, "a zoomed slide has a different click mapping");
    assert!(show.zoom_window().is_some());
    show.view = view;
    show.zoomed = false;

    show.blank = Some(Blank::Black);
    assert_ne!(show.input_state(), base, "a blank screen has no slide click targets");
}

/// Steps the app, at most two seconds of frames, until `done`.
fn step_until(h: &mut egui_kittest::Harness<'static, SlideApp>, done: impl Fn() -> bool) {
    for _ in 0..120 {
        h.step();
        if done() {
            break;
        }
    }
}

#[derive(Default)]
struct PresenterBridge {
    opens: usize,
    closes: usize,
    commands: Vec<Command>,
    last: Option<Snapshot>,
    posts: Vec<(bool, bool, bool, bool, bool)>,
    gone: bool,
    ready: bool,
}
struct MockPresenterWindow(Rc<RefCell<PresenterBridge>>);
impl WindowLink for MockPresenterWindow {
    fn open(&mut self) -> Result<(), LinkError> {
        let mut bridge = self.0.borrow_mut();
        bridge.opens += 1;
        bridge.gone = false;
        bridge.ready = true;
        Ok(())
    }
    fn state(&self) -> LinkState {
        if self.0.borrow().gone { LinkState::Closed } else { LinkState::Open }
    }
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0.borrow_mut().commands).into_iter().map(|command| command.to_payload()).collect()
    }
    fn take_ready(&mut self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().ready)
    }
    fn post(&mut self, payload: &str) -> Result<(), LinkError> {
        let delta = SnapshotDelta::from_payload(payload).expect("the audience posts a bounded presenter delta");
        let mut bridge = self.0.borrow_mut();
        bridge.posts.push((
            delta.snapshot.grid,
            delta.current_changed,
            delta.next_changed,
            delta.snapshot.current.is_some(),
            delta.snapshot.next.is_some(),
        ));
        bridge.last = Some(merge(bridge.last.take(), delta));
        Ok(())
    }
    fn close(&mut self) {
        let mut bridge = self.0.borrow_mut();
        bridge.closes += 1;
        bridge.gone = true;
    }
}

#[test]
fn disabling_presenter_view_keeps_the_audience_show_available() {
    use egui_kittest::kittest::Queryable as _;

    let bridge = Rc::new(RefCell::new(PresenterBridge::default()));
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut embedded = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
    embedded.state_mut().services.presenter = Some(Box::new(MockPresenterWindow(bridge.clone())));
    embedded.state_mut().ui.presenter_view = true;
    embedded.state_mut().disable_presenter_view();
    embedded.state_mut().ui.tab = "Slide Show".into();
    embedded.run_steps(3);
    assert!(embedded.query_by_label("Play from Start").is_some());
    assert!(embedded.query_by_label("Presenter View").is_none());
    let result = embedded.state_mut().run("show.presenter", json!({"on": true})).unwrap();
    assert_eq!(result, json!({"on": false, "window": false}));

    for forced in [false, true] {
        if forced {
            embedded.state_mut().try_start_show_with(0, false, super::PresenterStart::Forced).unwrap();
        } else {
            embedded.state_mut().start_show(0, false);
        }
        embedded.run_steps(2);
        let show = embedded.state().show.as_ref().unwrap();
        assert!(!show.presenter && show.presenter_viewport.is_none());
        assert_eq!(bridge.borrow().opens, 0);
        assert!(embedded.query_by_label("Open presenter window").is_none());
        embedded.key_press(egui::Key::ArrowRight);
        embedded.run_steps(2);
        assert_eq!(embedded.state().show.as_ref().unwrap().state.slide, 1);
    }
}

#[test]
fn remote_presenter_uses_the_audience_state_and_closes_with_the_show() {
    use craft::ui::runtime::commands::CommandSet;
    let bridge = Rc::new(RefCell::new(PresenterBridge::default()));
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let services = Services { presenter: Some(Box::new(MockPresenterWindow(bridge.clone()))), mic: None, camera: None };
    let mut h = harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
    h.state_mut().ui.presenter_view = true;
    h.run_steps(3);
    h.state_mut().start_show(0, false);
    let ctx = h.ctx.clone();
    let host = h.state().host.clone();
    initialize_inline_frames(h.state_mut().show.as_mut().unwrap(), &ctx, &host);
    h.run_steps(2);
    assert_eq!(bridge.borrow().opens, 1);
    let run = |command: ShowCommands| Command::Run { command: command.id().into() };
    for (command, slide) in [(ShowCommands::Next, 1), (ShowCommands::Previous, 0), (ShowCommands::Last, 2), (ShowCommands::First, 0)] {
        bridge.borrow_mut().commands.push(run(command));
        h.run_steps(2);
        assert_eq!(h.state().show.as_ref().unwrap().state.slide, slide);
    }
    bridge.borrow_mut().commands.extend([run(ShowCommands::Digit2), run(ShowCommands::GoToTyped)]);
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 1, "popup digits run the audience's commands");
    for _ in 0..240 {
        h.state_mut().show.as_mut().unwrap().frames.run_inline(16);
        h.step();
        if bridge.borrow().last.as_ref().is_some_and(|snapshot| snapshot.slide == 1 && snapshot.current.is_some() && snapshot.next.is_some()) {
            break;
        }
    }
    assert!(bridge.borrow().last.as_ref().is_some_and(|snapshot| snapshot.current.is_some() && snapshot.next.is_some()));
    let posted = bridge.borrow().posts.len();
    // Every accepted ready handshake is emitted by WindowLink, including a popup reload.
    bridge.borrow_mut().ready = true;
    step_until(&mut h, || bridge.borrow().posts.len() > posted);
    assert_eq!(bridge.borrow().posts.get(posted), Some(&(false, true, true, true, true)), "the first post after reload resends both previews");
    // A popup whose full inbox dropped a delta asks again; the images it may have lost come back.
    let posted = bridge.borrow().posts.len();
    step_until(&mut h, || bridge.borrow().posts.len() > posted);
    assert_eq!(bridge.borrow().posts.last(), Some(&(false, false, false, false, false)), "unchanged previews are left out");
    let posted = bridge.borrow().posts.len();
    bridge.borrow_mut().commands.push(Command::Resync);
    step_until(&mut h, || bridge.borrow().posts.len() > posted);
    assert_eq!(bridge.borrow().posts.get(posted), Some(&(false, true, true, true, true)), "a resync resends both previews");
    // #1866: All slides opens in the web Presenter View, as on desktop; the audience keeps its slide.
    let posted = bridge.borrow().posts.len();
    bridge.borrow_mut().commands.push(run(ShowCommands::Grid));
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert!(show.presenter_grid && !show.grid, "G from the popup opens its own grid, not the audience's");
    for _ in 0..240 {
        h.state_mut().show.as_mut().unwrap().frames.run_inline(16);
        h.step();
        if bridge.borrow().last.as_ref().is_some_and(|snapshot| snapshot.grid && snapshot.slides.as_ref().is_some_and(|slides| slides.len() == 3)) {
            break;
        }
    }
    let last = bridge.borrow().last.clone().unwrap();
    assert!(last.grid);
    assert_eq!(last.slides.as_ref().map(Vec::len), Some(3), "the popup gets a thumbnail per slide");
    assert!(last.slides.iter().flatten().all(|p| p.width.max(p.height) <= 96), "thumbnails stay small enough for one message");
    assert!(last.current.is_none() && last.next.is_none(), "the grid replaces both previews");
    assert!(bridge.borrow().posts[posted..].contains(&(true, true, true, false, false)), "grid entry explicitly clears both previews");
    bridge.borrow_mut().commands.push(Command::Goto { slide: 2 });
    h.run_steps(2);
    let show = h.state().show.as_ref().unwrap();
    assert!(!show.presenter_grid && !show.grid);
    assert_eq!(show.state.slide, 2);
    // Closing the popup with its grid open must not hold auto-advance for the rest of the show.
    bridge.borrow_mut().commands.push(run(ShowCommands::Grid));
    h.run_steps(2);
    assert!(h.state().show.as_ref().unwrap().presenter_grid);
    bridge.borrow_mut().gone = true;
    h.run_steps(2);
    assert!(!h.state().show.as_ref().unwrap().presenter_grid);
    bridge.borrow_mut().gone = false;
    bridge.borrow_mut().commands.push(run(ShowCommands::End));
    h.run_steps(2);
    assert!(h.state().show.is_none());
    assert_eq!(bridge.borrow().closes, 1);
    h.run_steps(3);
    assert_eq!(bridge.borrow().closes, 1, "ending closes the link once");
    h.state_mut().start_show(1, false);
    h.run_steps(2);
    assert_eq!(bridge.borrow().opens, 2);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 1);
}

/// A preview rendered from a presentation that has since been edited (replaced) is dropped,
/// and the preview is rendered again from the new one.
#[test]
fn a_preview_of_an_edited_presentation_is_rendered_again() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    let ctx = harness.ctx.clone();
    let host = harness.state().host.clone();
    let mut show = Show::new(&doc, 0, false, true);
    initialize_inline_frames(&mut show, &ctx, &host);
    harness.state_mut().show = Some(show);
    harness.step();
    harness.state_mut().show.as_mut().unwrap().frames.run_inline(16);
    harness.step();
    let original = harness.state().show.as_ref().unwrap().next_preview.as_ref().expect("the original preview lands");
    assert!(Arc::ptr_eq(&original.0, &doc));
    assert_eq!(original.1, 1);
    harness.state_mut().session.execute("shape.insert", &json!({"preset": "star5", "rect": [10.0, 10.0, 60.0, 60.0]})).unwrap();
    let edited = harness.state().session.active().unwrap().doc.clone();
    assert!(!Arc::ptr_eq(&doc, &edited));
    for _ in 0..120 {
        harness.state_mut().show.as_mut().unwrap().frames.run_inline(16);
        harness.step();
        if harness.state().show.as_ref().unwrap().next_preview.as_ref().is_some_and(|(doc, slide)| Arc::ptr_eq(doc, &edited) && *slide == 1) {
            break;
        }
    }
    let landed = harness.state().show.as_ref().unwrap().next_preview.as_ref().map(|(doc, slide)| (Arc::ptr_eq(doc, &edited), *slide));
    assert_eq!(landed, Some((true, 1)), "the preview comes from the edited presentation");
    assert!(harness.state().show.as_ref().unwrap().frames.next_texture().is_some());
}

/// The presenter's Next picture shows the whole next slide, with the shapes that build in on a click, not the frame
/// the slide enters with.
#[test]
fn the_next_preview_shows_the_shapes_that_build_in() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 300.0, 200.0]})).unwrap();
    session.execute("animation.set", &json!({"effect": "fade", "duration": 500})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    let ctx = harness.ctx.clone();
    let host = harness.state().host.clone();
    let mut show = Show::new(&doc, 0, false, true);
    initialize_inline_frames(&mut show, &ctx, &host);
    harness.state_mut().show = Some(show);
    for _ in 0..60 {
        harness.state_mut().show.as_mut().unwrap().frames.run_inline(16);
        harness.step();
        if harness.state().show.as_ref().unwrap().frames.next_texture().is_some() {
            break;
        }
    }
    let preview = harness.state().show.as_ref().unwrap().frames.next_source(&ctx).expect("the preview lands").image.clone();
    let [w, h] = preview.size;
    let inside = |image: &egui::ColorImage| {
        let (x, y) = ((200.0 / doc.slide_size.width * w as f64) as usize, (150.0 / doc.slide_size.height * h as f64) as usize);
        image.pixels[y * image.size[0] + x]
    };
    let entry = super::render::prefetch_job(doc.clone(), 1, (w as u32, h as u32), None)(&craft::host::queue::Cancel::default());
    assert_eq!(inside(&entry), entry.pixels[0], "the slide enters without its shape");
    assert_ne!(inside(&preview), preview.pixels[0], "the preview shows the shape that builds in");
}

/// #1654: Preview on the Transitions ribbon plays the current slide's transition from the
/// previous slide into the current slide, and exits when finished.
#[test]
fn transition_preview_plays_from_the_previous_slide() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "push", "index": 1, "duration": 1000})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 1, true, false);
    show.start_transition_preview(&doc, 10.0);
    assert!(show.preview_only);
    let tr = show.trans.as_ref().expect("transition preview is playing");
    assert_eq!(tr.kind, "push");
    assert_eq!(tr.from, Some(0), "enters from slide 0 into slide 1");
    assert_eq!(tr.dur, 1.0);
    assert!(!tr.reverse);
    assert_eq!(tr.start, 10.0);
}

/// #1654: Transition preview for slide 0 plays with from = None (transitioning from black).
#[test]
fn transition_preview_for_first_slide_transitions_from_black() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("transition.set", &json!({"kind": "fade", "index": 0, "duration": 500})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, true, false);
    show.start_transition_preview(&doc, 5.0);
    assert!(show.preview_only);
    let tr = show.trans.as_ref().expect("fade transition preview is playing");
    assert_eq!(tr.kind, "fade");
    assert_eq!(tr.from, None, "slide 0 transitions from black (None)");
    assert_eq!(tr.dur, 0.5);
}

/// #1655: both transition galleries start a transition-only preview.
#[test]
fn selecting_transition_in_gallery_auto_previews_when_enabled() {
    use egui::accesskit::Role;

    for expanded in [false, true] {
        let mut s = deckcraft_engine::Session::with_new();
        s.execute("slide.new", &json!({})).unwrap();
        let mut h = harness(s, Services::default());
        h.state_mut().ui.tab = "Transitions".into();
        h.run_steps(3);
        if expanded {
            let tile = h.get_by_role_and_label(Role::RadioButton, "Push").rect();
            h.query_all_by_role_and_label(Role::Button, "More")
                .min_by(|a, b| {
                    let distance = |n: &egui_kittest::Node<'_>| (n.rect().center().y - tile.center().y).abs();
                    distance(a).total_cmp(&distance(b))
                })
                .expect("the transition gallery has a More button")
                .click();
            h.run_steps(3);
            h.get_by_role_and_label(Role::ListItem, "Push").click();
        } else {
            h.get_by_role_and_label(Role::RadioButton, "Push").click();
        }
        h.run_steps(2);
        let show = h.state().show.as_ref().expect("auto-preview started show");
        assert!(show.preview_only);
        assert_eq!(show.trans.as_ref().expect("transition preview is playing").kind, "push");
    }
}

/// #1655 review: an automatic preview leaves the editor as it was. With slides 1 and 2 selected,
/// picking a transition (applied to both) previews it and, once the preview has played out, the
/// two slides are still selected, so the next Effect Options change still reaches both. And a
/// preview never auto-advances, whatever "After" timing the slide carries.
#[test]
fn auto_preview_keeps_the_slide_selection_and_never_auto_advances() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    s.execute("slide.selectSlides", &json!({"indices": [0, 1]})).unwrap();
    // A 50 ms "After" timing on both: a real show would advance almost at once.
    s.execute("transition.timing", &json!({"after": 50})).unwrap();
    let id = s.active().unwrap().doc.slides[0].shapes[0].id;
    s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "onClick", "duration": 500})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.tab = "Transitions".into();
    h.run_steps(3);
    let start = h.state().session.active().unwrap().selection.slide;
    h.get_by_label("Push").click();
    h.run_steps(2);
    let show = h.state().show.as_ref().expect("auto-preview started");
    assert!(show.preview_only, "a preview, not a show");
    assert_eq!(show.state.slide, start, "previewed on the current slide");
    // Let the preview run well past the transition and the 50 ms timing.
    let mut advanced = false;
    for _ in 0..240 {
        h.step();
        if let Some(show) = h.state().show.as_ref() {
            advanced |= show.state.slide != start;
        } else {
            break;
        }
    }
    assert!(!advanced, "a preview never auto-advances");
    assert!(h.state().show.is_none(), "the preview exited on its own");
    let st = h.state().session.active().unwrap();
    assert_eq!(st.selection.slide, start, "the current slide is unchanged");
    assert_eq!(st.selection.slides.len(), 2, "both slides are still selected: {:?}", st.selection.slides);
    // The real Effect Options popup must preview again without reducing the selection.
    h.run_steps(2);
    h.get_by_label("Effect Options").click();
    h.run_steps(3);
    h.get_by_label("From Right").click();
    h.run_steps(2);
    let show = h.state().show.as_ref().expect("effect option starts another preview");
    assert!(show.preview_only);
    assert_eq!(show.state.slide, start);
    assert_eq!(show.trans.as_ref().expect("the option preview is playing").option, "l");
    let st = h.state().session.active().unwrap();
    assert!(
        st.doc.slides[..2].iter().all(|sl| sl.transition.as_ref().is_some_and(|t| t.kind == "push" && t.option == "l")),
        "both slides took the option"
    );
}

/// #1655: when auto_preview_transitions is disabled, selecting a transition does not play preview.
#[test]
fn selecting_transition_does_not_auto_preview_when_disabled() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.tab = "Transitions".into();
    h.state_mut().open_dialog("preferences", json!({}));
    h.run_steps(3);
    h.get_by_label("Automatically preview transitions when selecting them").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    assert!(!h.state().ui.auto_preview_transitions);

    // Click "Push" in the transitions gallery.
    h.get_by_label("Push").click();
    h.run_steps(2);

    // Transition is set on the slide, but show is NOT started.
    assert!(h.state().show.is_none());
    let doc = h.state().session.active().unwrap().current_slide().unwrap();
    assert_eq!(doc.transition.as_ref().unwrap().kind, "push");
    h.get_by_label("Effect Options").click();
    h.run_steps(3);
    h.get_by_label("From Right").click();
    h.run_steps(2);
    assert!(h.state().show.is_none(), "effect options respect the disabled preference too");
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().transition.as_ref().unwrap().option, "l");
}

/// #1655: a transition preview ends when the transition does, even if the slide has an animation
/// waiting for a click or still playing; a normal show keeps the slide's click sequence.
#[test]
fn transition_preview_closes_with_pending_or_playing_animation_steps() {
    for start in ["onClick", "withPrevious"] {
        let mut s = deckcraft_engine::Session::with_new();
        let id = s.active().unwrap().doc.slides[0].shapes[0].id;
        s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": start, "duration": 10000})).unwrap();
        s.execute("transition.set", &json!({"kind": "push", "duration": 1000})).unwrap();
        let doc = s.active().unwrap().doc.clone();
        let mut show = Show::new(&doc, 0, true, false);
        show.start_transition_preview(&doc, 10.0);
        let media = crate::media::MediaHost::default();
        assert!(show.advance_hidden(&mut None, &media, &doc, 10.5), "the transition is still playing");
        assert!(!show.advance_hidden(&mut None, &media, &doc, 11.1), "pending or long-running animations must not hold the preview");
        assert_eq!(show.state.slide, 0);

        let mut normal = Show::new(&doc, 0, true, false);
        assert!(normal.advance_hidden(&mut None, &media, &doc, 1.1), "normal shows retain their click sequence");
        assert_eq!(normal.state.slide, 0);
    }
}

/// Reading previews must request the next frame themselves when drawing clears the transition.
#[test]
fn reading_transition_completion_schedules_its_exit_frame() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("transition.set", &json!({"kind": "push", "duration": 1000})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut h = harness(s, Services::default());
    let ctx = h.ctx.clone();
    let host = h.state().host.clone();
    let mut show = Show::new(&doc, 0, true, false);
    show.start_transition_preview(&doc, 0.0);
    initialize_inline_frames(&mut show, &ctx, &host);
    h.state_mut().show = Some(show);
    let mut frame = |time| {
        let output = ctx.run_ui(
            egui::RawInput { time: Some(time), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() },
            |ui| h.state_mut().ui(ui),
        );
        if let Some(show) = h.state_mut().show.as_mut() {
            show.frames.run_inline(16);
        }
        output
    };
    for time in [0.0, 0.1, 0.2, 0.3] {
        frame(time).textures_delta.clear();
    }
    let completed = frame(1.1);
    assert_eq!(completed.viewport_output[&egui::ViewportId::ROOT].repaint_delay, std::time::Duration::ZERO);
    assert!(h.state().show.as_ref().is_some_and(|show| show.trans.is_none()), "drawing cleared the transition");
    ctx.run_ui(egui::RawInput { time: Some(1.2), ..Default::default() }, |ui| h.state_mut().ui(ui)).textures_delta.clear();
    assert!(h.state().show.is_none(), "the requested next frame closes the preview without input");
}

/// Transition-only previews play their sound, never slide autoplay or queued animation media effects.
#[test]
fn transition_preview_suppresses_slide_media_but_keeps_transition_sound() {
    use super::media::TRANSITION_SOUND;
    use deckcraft_model::{MediaClip, Shape, ShapeKind};

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("transition.set", &json!({"kind": "push", "duration": 1000})).unwrap();
    let autoplay = ShapeId(4000);
    let cued = ShapeId(4001);
    session
        .edit(|doc, _| {
            let media = doc.add_media("preview.wav", "audio/wav", silent_wav(2)).unwrap();
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.transition.as_mut().unwrap().sound = Some(media);
            for (id, auto) in [(autoplay, true), (cued, false)] {
                slide.shapes.push(Shape {
                    id,
                    xfrm: Some(deckcraft_geom::Xfrm::new(20.0, 20.0, 100.0, 100.0)),
                    kind: ShapeKind::Media(MediaClip { media, autoplay: auto, volume: 1.0, duration_ms: 2000, ..Default::default() }),
                    ..Default::default()
                });
            }
            Ok(())
        })
        .unwrap();
    let mut h = harness(session, Services::default());
    let doc = h.state().session.active().unwrap().doc.clone();
    let uid = h.state().session.active().unwrap().uid;
    for (preview, autoplay_steps) in [(true, false), (false, false), (true, true)] {
        let mut show = Show::new(&doc, 0, true, false);
        if preview {
            show.start_transition_preview(&doc, 0.0);
        }
        show.autoplay = autoplay_steps;
        show.media_cues.push((cued, "play".into()));
        show.sync_media(&mut h.state_mut().media, uid, &doc, 0.0);
        assert!(h.state().media.clip(TRANSITION_SOUND).is_some(), "transition sound stays available");
        assert!(show.media_cues.is_empty(), "cues are consumed, not deferred until after preview");
        let slide_media_expected = !preview || autoplay_steps;
        assert_eq!(h.state().media.clip(autoplay).is_some(), slide_media_expected);
        assert_eq!(h.state().media.clip(cued).is_some(), slide_media_expected);
        h.state_mut().media.stop_owned(crate::media::Owner::Show);
    }
}

/// #1659: an audio clip with "Hide during show" is hidden during the presentation,
/// does not show a playback bar on hover, and stays hidden in presenter view previews.
#[test]
fn audio_with_hide_during_show_stays_hidden_in_presentation_mode() {
    let size = vec2(1000.0, 700.0);
    let mut session = deckcraft_engine::Session::with_new();
    let id = ShapeId(5000);
    session
        .edit(|doc, _| {
            let media = doc.add_media("audio.wav", "audio/wav", silent_wav(5)).unwrap();
            let (w, h) = (doc.slide_size.width, doc.slide_size.height);
            let clip = deckcraft_model::MediaClip {
                media,
                video: false,
                hide_while_not_playing: true,
                autoplay: true,
                loop_play: true,
                volume: 1.0,
                duration_ms: 5000,
                ..Default::default()
            };
            let xfrm = deckcraft_geom::Xfrm::new(w * 0.4, h * 0.4, 48.0, 48.0);
            let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
            slide.shapes.push(deckcraft_model::Shape { id, xfrm: Some(xfrm), kind: deckcraft_model::ShapeKind::Media(clip), ..Default::default() });
            let grouped = deckcraft_model::Shape {
                id: ShapeId(5001),
                xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 24.0, 24.0)),
                kind: slide.shapes.last().unwrap().kind.clone(),
                ..Default::default()
            };
            slide.shapes.push(deckcraft_model::Shape {
                id: ShapeId(5002),
                xfrm: Some(xfrm),
                kind: deckcraft_model::ShapeKind::Group { children: vec![grouped], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 24.0, 24.0) },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(size), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);

    let show = harness.state().show.as_ref().unwrap();
    let hidden = show.frames.hidden(0).expect("frame rendered");
    assert!(hidden.contains(&id), "audio clip must be hidden in the frame key");
    assert!(hidden.contains(&ShapeId(5001)), "grouped audio must be hidden too");
    assert!(harness.state().media.is_playing(id), "autoplay audio is playing while hidden");
    assert!(harness.state().media.is_playing(ShapeId(5001)), "grouped autoplay audio is playing while hidden");

    let shape_pos = pos2(size.x * 0.4 + 24.0, size.y * 0.4 + 24.0);
    harness.hover_at(shape_pos);
    harness.run_steps(2);
    let show = harness.state().show.as_ref().unwrap();
    let at = show.view.to_doc(shape_pos);
    let height = media_bar_height(&harness.ctx, &craft::ui::runtime::env::Env::of_root(&harness.ctx));
    assert!(super::media::media_bar_target(&doc, show, show.view, at, height).is_none(), "hidden audio has no active media bar under the cursor");
    assert!(super::media::media_hit(&doc, show, at).is_none(), "hidden audio cannot intercept media clicks");
    let now = harness.ctx.input(|input| input.time);
    let show = harness.state_mut().show.as_mut().unwrap();
    let under = super::media::shapes_under_pointer(show, &doc, at, now).unwrap();
    assert!(!under.visible(id) && !under.visible(ShapeId(5001)), "hidden audio must not be visible in ordinary shape hit-testing");
    let preview = super::render::preview_job(doc.clone(), 0, (480, 270))(&craft::host::queue::Cancel::default());
    assert_eq!(preview.size, [480, 270]);
    let mut without_audio = (*doc).clone();
    std::sync::Arc::make_mut(&mut without_audio.slides[0]).shapes.retain(|shape| shape.id != id && shape.id != ShapeId(5002));
    let no_audio_preview = super::render::preview_job(Arc::new(without_audio), 0, (480, 270))(&craft::host::queue::Cancel::default());
    assert_eq!(preview.pixels, no_audio_preview.pixels, "hidden audio must not paint the presenter preview");
}

/// Paused video with "hide while not playing" stays visible and targetable so it can be resumed.
#[test]
fn paused_video_with_hide_stays_targetable() {
    let size = vec2(1000.0, 700.0);
    let mut session = deckcraft_engine::Session::with_new();
    let id = ShapeId(6000);
    session
        .edit(|doc, _| {
            let media = doc.add_media("clip.wav", "audio/wav", silent_wav(10)).unwrap();
            let (w, h) = (doc.slide_size.width, doc.slide_size.height);
            let clip = deckcraft_model::MediaClip {
                media,
                video: true,
                hide_while_not_playing: true,
                volume: 1.0,
                duration_ms: 10_000,
                ..Default::default()
            };
            let xfrm = deckcraft_geom::Xfrm::new(w * 0.2, h * 0.2, w * 0.6, h * 0.6);
            let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
            let video = deckcraft_model::Shape {
                id,
                xfrm: Some(deckcraft_geom::Xfrm::new(10.0, 10.0, 30.0, 30.0)),
                kind: deckcraft_model::ShapeKind::Media(clip),
                ..Default::default()
            };
            let inner = deckcraft_model::Shape {
                id: ShapeId(6001),
                xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 50.0, 50.0)),
                kind: deckcraft_model::ShapeKind::Group { children: vec![video], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 50.0, 50.0) },
                ..Default::default()
            };
            slide.shapes.push(deckcraft_model::Shape {
                id: ShapeId(6002),
                xfrm: Some(xfrm),
                kind: deckcraft_model::ShapeKind::Group { children: vec![inner], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 50.0, 50.0) },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(size), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);

    // Unstarted: video is hidden.
    let show = harness.state().show.as_ref().unwrap();
    assert!(show.frames.hidden(0).unwrap().contains(&id));

    // Simulate paused state (mid-playback).
    let doc_uid = harness.state().session.active().unwrap().uid;
    let doc = harness.state().session.active().unwrap().doc.clone();
    let clip = crate::media::find_clip(&doc, id, Some(0)).unwrap();
    harness.state_mut().media.play(doc_uid, &doc, id, &clip, Some(2.0), crate::media::Owner::Show);
    harness.state_mut().media.pause(id);
    harness.hover_at(pos2(size.x * 0.5, size.y * 0.5));
    harness.run_steps(2);

    // Paused: video is not hidden, can be targeted and resumed.
    let show = harness.state().show.as_ref().unwrap();
    let hidden = show.frames.hidden(0).unwrap();
    assert!(!hidden.contains(&id));
    let at = show.view.to_doc(pos2(size.x * 0.5, size.y * 0.5));
    assert!(
        super::media::media_hit(&doc, show, at).is_some_and(|(hit_id, _)| hit_id == id),
        "paused video must remain targetable to resume playback"
    );
    let height = media_bar_height(&harness.ctx, &craft::ui::runtime::env::Env::of_root(&harness.ctx));
    let bars = slide_media_bars(show.view, &doc, 0, height, hidden);
    assert!(
        bars.iter().any(|(bar_id, _, shape, _)| *bar_id == id && shape.contains(pos2(size.x * 0.5, size.y * 0.5))),
        "paused grouped video keeps its playback bar in slide coordinates"
    );
    click_at(&mut harness, pos2(size.x * 0.5, size.y * 0.5));
    harness.run_steps(2);
    assert!(harness.state().media.is_playing(id), "clicking the paused grouped video resumes playback");
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "resume must not advance the slide");
    harness.state_mut().media.stop(id);
    harness.run_steps(2);
    let show = harness.state().show.as_ref().unwrap();
    assert!(show.frames.hidden(0).unwrap().contains(&id), "stopped grouped video is hidden again");
    assert!(super::media::media_hit(&doc, show, at).is_none(), "stopped video is no longer targetable");
}

/// A two-slide show whose second slide comes in with a 3 s fade, played at 0.25 s a frame.
fn show_with_slow_fade(after_ms: Option<u32>) -> egui_kittest::Harness<'static, SlideApp> {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 3000})).unwrap();
    session.execute("transition.timing", &json!({"index": 1, "after": after_ms})).unwrap();
    let id = session.active().unwrap().doc.slides[1].shapes[0].id;
    session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "onClick", "duration": 500})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.25), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness
}

/// (slide, step, playing, transition still playing) of the running show.
fn fade_state(harness: &egui_kittest::Harness<'static, SlideApp>) -> (usize, usize, bool, bool) {
    let show = harness.state().show.as_ref().unwrap();
    (show.state.slide, show.state.step, show.state.playing, show.trans.is_some())
}

/// #2084: a click, →/Space or the wheel while the slide's transition plays finishes the
/// transition and does not start the slide's first On Click animation; the next one does.
#[test]
fn a_click_during_a_transition_only_finishes_it() {
    let mut harness = show_with_slow_fade(None);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(1);
    assert_eq!(fade_state(&harness), (1, 0, false, true), "slide 2 comes in with its 3 s fade");
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(1);
    assert_eq!(fade_state(&harness), (1, 0, false, false), "→ finishes the fade, the animation waits");
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(1);
    assert_eq!(fade_state(&harness), (1, 0, true, false), "the next → plays the animation");

    // A mouse click does the same.
    let mut harness = show_with_slow_fade(None);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(1);
    assert_eq!(fade_state(&harness), (1, 0, false, true));
    let center = pos2(500.0, 350.0);
    harness.hover_at(center);
    harness.run_steps(1);
    click_at(&mut harness, center);
    assert_eq!(fade_state(&harness), (1, 0, false, false), "a click finishes the fade, the animation waits");
    click_at(&mut harness, center);
    assert_eq!(fade_state(&harness), (1, 0, true, false), "the next click plays the animation");

    // So does a wheel notch forward.
    let mut harness = show_with_slow_fade(None);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(1);
    harness.hover_at(center);
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
    });
    harness.run_steps(1);
    assert_eq!(fade_state(&harness), (1, 0, false, false), "the wheel finishes the fade, the animation waits");
}

/// #2084: with Use Timings and an After timing shorter than the time the fade has run, the
/// input that cuts the fade short draws the revealed slide before the timing moves on.
#[test]
fn finishing_a_transition_holds_an_elapsed_after_timing_for_that_pass() {
    let mut harness = show_with_slow_fade(Some(500));
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(4);
    assert_eq!(fade_state(&harness), (1, 0, false, true), "a second into the 3 s fade");
    let doc = harness.state().session.active().unwrap().doc.clone();
    let show = harness.state_mut().show.as_mut().unwrap();
    let now = show.trans.as_ref().unwrap().start + 1.0;
    assert!(show.finish_transition(now));
    let media = crate::media::MediaHost::new(None);
    let mut actions = Vec::new();
    assert!(show.queue_clock_actions(&doc, &media, now, &mut actions));
    assert!(actions.is_empty(), "the pass that finished the fade queues no timed step: {actions:?}");
    assert!(show.queue_clock_actions(&doc, &media, now + 0.25, &mut actions));
    assert!(!actions.is_empty(), "a later pass takes the elapsed After timing");
}

struct ScriptedMic {
    rate: u32,
    samples: Vec<f32>,
}

impl MicIn for ScriptedMic {
    fn start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn take(&mut self) -> (u32, Vec<f32>) {
        (self.rate, std::mem::take(&mut self.samples))
    }
    fn stop(&mut self) {}
}

/// A microphone toggled off and on again keeps every later segment at its recording-clock
/// position: the muted stretch is silence, not a removed gap.
#[test]
fn narration_pads_microphone_off_gaps_on_the_recording_clock() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.mic_ok = true;
    show.slide_start = 0.0;
    let mut mic = ScriptedMic { rate: 8_000, samples: vec![0.25; 16_000] };
    super::take_narration(Some(&mut mic), &mut show, 0, 2.0);
    assert_eq!(show.narration.len(), 1);
    assert_eq!(show.narration[0].2.len(), 16_000, "the first two seconds are kept");

    // Microphone was off from 2 s to 7 s, then captures two more seconds.
    mic.samples = vec![0.75; 16_000];
    super::take_narration(Some(&mut mic), &mut show, 0, 9.0);
    let (_, rate, samples) = &show.narration[0];
    assert_eq!(*rate, 8_000);
    assert_eq!(samples.len(), 72_000, "the second segment stays at 7–9 s");
    assert!(samples[..16_000].iter().all(|s| *s == 0.25), "first speech segment");
    assert!(samples[16_000..56_000].iter().all(|s| *s == 0.0), "muted interval is silence");
    assert!(samples[56_000..].iter().all(|s| *s == 0.75), "second speech segment");

    // A take that starts with the microphone already off also begins at the right clock time.
    let mut first_off = Show::new(&doc, 0, false, false);
    first_off.mic_ok = true;
    first_off.slide_start = 0.0;
    let mut mic = ScriptedMic { rate: 8_000, samples: vec![0.5; 16_000] };
    super::take_narration(Some(&mut mic), &mut first_off, 0, 9.0);
    let samples = &first_off.narration[0].2;
    assert_eq!(samples.len(), 72_000);
    assert!(samples[..56_000].iter().all(|s| *s == 0.0));
    assert!(samples[56_000..].iter().all(|s| *s == 0.5));
}

struct DroppingMic {
    rate: u32,
    samples: Vec<f32>,
    dropped: usize,
}

impl MicIn for DroppingMic {
    fn start(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn take(&mut self) -> (u32, Vec<f32>) {
        self.dropped = 0;
        (self.rate, std::mem::take(&mut self.samples))
    }
    fn dropped(&self) -> bool {
        self.dropped > 0
    }
    fn dropped_samples(&self) -> usize {
        self.dropped
    }
    fn stop(&mut self) {}
}

/// A device that filled its buffer kept the start of the take: the prefix stays at its capture
/// time (not one minute before now) and the storage horizon keeps all ten minutes of it.
#[test]
fn narration_places_a_truncated_prefix_at_its_capture_time() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.mic_ok = true;
    show.slide_start = 0.0;
    let rate = 8_000u32;
    let cap = 600 * rate as usize;
    let dropped = 60 * rate as usize;
    let mut mic = DroppingMic { rate, samples: vec![0.25; cap], dropped };
    super::take_narration(Some(&mut mic), &mut show, 0, 660.0);
    let (_, rate_out, samples) = &show.narration[0];
    assert_eq!(*rate_out, rate);
    assert_eq!(samples.len(), cap, "the ten-minute prefix keeps its full length");
    assert!(samples.iter().all(|s| *s == 0.25), "no minute of the prefix was cut or shifted");
}

/// Recording Preview hides recorded ink until its slide-relative timestamp is reached, changes
/// its cache key when the next stroke becomes due, and schedules a wakeup for it.
#[test]
fn preview_ink_cutoff_changes_the_frame_and_schedules_a_wakeup() {
    let mut session = deckcraft_engine::Session::with_new();
    session
        .execute("ink.stroke", &json!({"index": 0, "points": [[10.0, 10.0], [80.0, 80.0]], "width": 8.0, "color": [220, 0, 0], "at": 5000}))
        .unwrap();
    let doc = session.active().unwrap().doc.clone();
    assert_eq!(super::preview_ink_until_ms(&doc, 0, 0), 0);
    assert_eq!(super::preview_ink_until_ms(&doc, 0, 5_000), 5_000);
    assert_eq!(super::preview_next_ink_ms(&doc, 0, 0), Some(5_000));
    assert_eq!(super::preview_next_ink_ms(&doc, 0, 5_000), None);

    let tl = ShowState::timeline(&doc, 0);
    let early = render_frame(&doc, 0, tl.clone(), 0, 0.0, (96, 54), vec![], &[], 0, &[], &[], Some(0), None);
    let due = render_frame(&doc, 0, tl, 0, 0.0, (96, 54), vec![], &[], 0, &[], &[], Some(5_000), None);
    assert_ne!(early.pixels, due.pixels, "the due stroke changes the rendered frame");

    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.slide_start = 0.0;
    show.last_move = -100.0;
    assert_eq!(show.next_wake(&doc, &crate::media::MediaHost::default(), 4.0), Some(5.0), "the preview wakes when the stroke is drawn");

    let harness = harness(session, Services::default());
    let ctx = harness.ctx.clone();
    let host = harness.state().host.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.slide_start = 0.0;
    show.last_move = -100.0;
    initialize_inline_frames(&mut show, &ctx, &host);
    let media = crate::media::MediaHost::default();
    let room = vec2(96.0, 54.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let early_frame = show.frames.current_source(&ctx).expect("early preview frame").image.clone();
    let _ = prepare(&mut show, &doc, &media, &ctx, 5.1, &[], room);
    show.frames.run_inline(16);
    let due_frame = show.frames.current_source(&ctx).expect("due preview frame").image.clone();
    assert_ne!(early_frame.pixels, due_frame.pixels, "the preview cache key notices the new ink cutoff");
}

/// A forward wheel notch and Next in one kept frame both advance (A to C); A's dwell stays on A.
#[test]
fn a_wheel_notch_and_next_in_one_frame_advance_twice() {
    let mut h = show_of_three();
    {
        let now = h.ctx.input(|i| i.time);
        let show = h.state_mut().show.as_mut().unwrap();
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(now);
    }
    h.run_steps(3);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::ArrowRight,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    let show = h.state().show.as_ref().expect("showing");
    assert_eq!(show.state.slide, 2, "both inputs advanced from A to C");
    assert!(show.timings.iter().any(|(i, secs)| *i == 0 && *secs > 0.0), "A's dwell stays on slide A: {:?}", show.timings);
    assert!(
        show.timings.iter().filter(|(i, _)| *i == 1).all(|(_, secs)| *secs < 0.5),
        "the second slide does not inherit A's dwell: {:?}",
        show.timings
    );
}

/// Clicking an empty slide with the eraser does not advance the show.
#[test]
fn clicking_with_the_eraser_does_not_advance_the_slide() {
    let mut h = show_of_three();
    h.state_mut().show.as_mut().unwrap().set_ink_mode(super::InkMode::Eraser);
    h.run_steps(2);
    click_at(&mut h, pos2(500.0, 350.0));
    h.run_steps(2);
    assert_eq!(h.state().show.as_ref().unwrap().state.slide, 0, "an eraser tap does not navigate");
}

/// The show eraser removes whole strokes touching the pointer and leaves distant ones.
#[test]
fn the_eraser_removes_strokes_near_the_pointer() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let (w, hgt) = (doc.slide_size.width, doc.slide_size.height);
    let mut show = Show::new(&doc, 0, false, false);
    show.set_ink_mode(super::InkMode::Eraser);
    assert!(!show.pen, "the eraser is not the pen capture path");
    show.strokes.push(crate::show::LiveStroke {
        points: vec![Point::new(10.0, 10.0), Point::new(100.0, 10.0)],
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
    });
    show.strokes.push(crate::show::LiveStroke {
        points: vec![Point::new(10.0, 200.0), Point::new(100.0, 200.0)],
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
    });
    show.ink_strokes.push(crate::show::InkStroke {
        points: vec![pos2((10.0 / w) as f32, (10.0 / hgt) as f32), pos2((100.0 / w) as f32, (10.0 / hgt) as f32)],
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 0),
        width: 2.0,
        at_ms: Some(0),
        in_take: true,
    });
    assert!(show.erase_ink_at(&doc, Point::new(50.0, 11.0), 6.0), "the near stroke is erased");
    assert_eq!(show.strokes.len(), 1, "the whole near stroke is gone, the far one stays");
    assert!(show.ink_strokes.is_empty(), "the recorded copy is gone too");
    assert!(!show.erase_ink_at(&doc, Point::new(50.0, 50.0), 6.0), "nothing is near an empty spot");
}

/// Preview hides the laser at an off event and wakes at it, then shows a later visible sample.
#[test]
fn preview_hides_the_laser_at_an_off_event() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("show.laser", &json!({"index": 0, "points": [[10.0, 20.0, 1000], [0.0, 0.0, 2000, true], [30.0, 40.0, 3000]]})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.slide_start = 0.0;
    show.last_move = -100.0;
    assert!(show.preview_laser(&doc, 1.5).is_some());
    assert!(show.preview_laser(&doc, 2.5).is_none(), "the dot is hidden after its off event");
    assert!(show.preview_laser(&doc, 3.5).is_some(), "a later visible sample shows again");
    assert_eq!(show.next_wake(&doc, &crate::media::MediaHost::default(), 1.5), Some(2.0), "Preview wakes when the dot disappears");
}

/// Record Preview replays the saved laser trace at its slide-relative times, independent of the
/// live pointer toggle, and wakes when the active trace sample changes.
#[test]
fn preview_replays_saved_laser_with_sample_wakeups() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("show.laser", &json!({"index": 0, "points": [[100.0, 120.0, 1500], [200.0, 240.0, 5000]], "color": [10, 20, 30]})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.slide_start = 0.0;
    show.last_move = -100.0;
    assert!(show.preview_laser(&doc, 1.0).is_none(), "no sample before its timestamp");
    let (x, y, color) = show.preview_laser(&doc, 2.0).expect("first sample is active");
    assert_eq!((x, y), (100.0, 120.0));
    assert_eq!((color.r, color.g, color.b), (10, 20, 30));
    let (x, y, _) = show.preview_laser(&doc, 6.0).expect("second sample replaces the first");
    assert_eq!((x, y), (200.0, 240.0));
    show.laser = true;
    assert!(show.preview_laser(&doc, 2.0).is_some(), "the live laser toggle is independent");
    show.laser = false;
    assert!(show.preview_laser(&doc, 2.0).is_some(), "the saved trace replays with the live laser off");
    assert_eq!(show.next_wake(&doc, &crate::media::MediaHost::default(), 1.0), Some(1.5));
    assert_eq!(show.next_wake(&doc, &crate::media::MediaHost::default(), 2.0), Some(5.0));
    assert_eq!(show.next_wake(&doc, &crate::media::MediaHost::default(), 6.0), None, "no wakeup remains after the last sample");

    show.recording_preview = false;
    assert!(show.preview_laser(&doc, 2.0).is_none(), "ordinary playback does not replay the trace");
}

/// Erasing a captured stroke while the take is paused marks the take unsaved, so finalizing it
/// writes the deletion instead of dropping it as an unchanged checkpoint.
#[test]
fn erasing_captured_ink_while_paused_marks_the_take_unsaved() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let (w, h) = (doc.slide_size.width, doc.slide_size.height);
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.begin_recording(10.0);
    show.recorded.push((0, vec![(w * 0.1, h * 0.1), (w * 0.5, h * 0.1)], super::InkMode::Pen, deckcraft_color::Rgba::rgb(0, 0, 0), 2.0, 0));
    show.pause_recording(11.0);
    show.committed_version = Some(show.capture_version);
    show.committed_at = Some(11.0);
    assert!(!show.has_unsaved_take(), "the checkpointed take is not dirty");

    assert!(show.erase_ink_at(&doc, Point::new(w * 0.3, h * 0.1), 6.0), "the captured stroke is erased");
    assert!(show.recorded.is_empty(), "the erased stroke is gone from the take");
    assert!(show.has_unsaved_take(), "the deletion marks the paused take unsaved");
}

/// A folder-confined agent request cannot open the show microphone; the person's app still can.
#[test]
fn a_confined_agent_cannot_start_the_show_microphone() {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    use std::cell::Cell;
    use std::rc::Rc;

    struct SpyMic(Rc<Cell<bool>>);
    impl MicIn for SpyMic {
        fn start(&mut self) -> Result<(), String> {
            self.0.set(true);
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, Vec::new())
        }
        fn stop(&mut self) {}
    }

    let dir = std::env::temp_dir().join(format!("deckcraft-agent-show-mic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("in")).expect("temp folder");
    let roots = AutomationRoots::new(&[dir.join("in")], &[]).expect("roots").expect("some roots");
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.begin_recording(1.0);
    show.mic_tried = false;

    let started = Rc::new(Cell::new(false));
    let mut mic: super::MicSlot = Some(Box::new(SpyMic(started.clone())));
    file_access::confine(Some(&roots), || super::start_show_mic(&mut mic, &mut show));
    assert!(!started.get(), "a folder-confined agent request did not open the microphone");
    assert!(!show.mic_ok, "the microphone is not marked live");
    assert!(show.mic_tried, "the refusal is recorded so a later frame does not retry it");
    assert!(show.mic_error.as_deref().is_some_and(|e| e.contains("agent requests")), "{:?}", show.mic_error);

    // The person's own app (unconfined) still starts it.
    let started = Rc::new(Cell::new(false));
    let mut mic: super::MicSlot = Some(Box::new(SpyMic(started.clone())));
    show.mic_tried = false;
    super::start_show_mic(&mut mic, &mut show);
    assert!(started.get() && show.mic_ok, "the person can still start the microphone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An unsaved take refuses slide-order changes that arrive as children of an engine batch, whether
/// direct or nested, while saving the take itself still runs.
#[test]
fn an_unsaved_take_refuses_slide_order_changes_inside_a_batch() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    let order = |app: &SlideApp| app.session.active().unwrap().doc.slides.iter().map(|s| s.id).collect::<Vec<_>>();
    let before = order(&app);
    for commands in [
        vec![json!({"id": "slide.move", "params": {"from": 0, "to": 1}})],
        vec![json!({"id": "slide.delete", "params": {"index": 2}})],
        vec![json!({"id": "slide.new", "params": {"layout": "blank"}})],
        vec![json!({"id": "edit.batch", "params": {"commands": [{"id": "slide.move", "params": {"from": 0, "to": 1}}]}})],
    ] {
        let err = app.run("edit.batch", json!({"commands": commands, "atomic": true})).unwrap_err();
        assert!(err.contains("changing the slide order"), "{err}");
        assert_eq!(order(&app), before, "the deck order is unchanged");
    }
    app.run("show.end", json!({})).expect("show.end saves the take");
    assert!(app.show.is_none(), "the take was saved and the show closed");
    assert_eq!(order(&app), before);
}

/// The take guard only covers the presentation that owns the take: another tab stays editable.
#[test]
fn an_unsaved_take_guard_does_not_block_another_document() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let owner = session.active().unwrap().uid;
    session.execute("file.new", &json!({})).unwrap();
    let other = session.active().unwrap().uid;
    session.set_active(0);
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    app.session.set_active(1);
    assert_eq!(app.session.active().unwrap().uid, other);
    app.run("slide.new", json!({"layout": "blank"})).expect("the other tab stays editable");
    app.session.set_active(0);
    assert_eq!(app.session.active().unwrap().uid, owner);
    let err = app.run("slide.new", json!({"layout": "blank"})).unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
}

/// Reuse Slides is blocked only for the deck that owns the unsaved take, not another tab.
#[test]
fn reuse_slides_is_not_blocked_by_another_documents_take() {
    let mut session = deckcraft_engine::Session::with_new();
    let owner = session.active().unwrap().uid;
    session.execute("file.new", &json!({})).unwrap();
    let other = session.active().unwrap().uid;
    session.set_active(0);
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    app.session.set_active(1);
    assert_eq!(app.session.active().unwrap().uid, other);
    let err = app.reuse_slides(&json!({}), false, &[0]).unwrap_err();
    assert!(!err.contains("finish the recording"), "the other deck may reuse slides: {err}");
    app.session.set_active(0);
    assert_eq!(app.session.active().unwrap().uid, owner);
    let err = app.reuse_slides(&json!({}), false, &[0]).unwrap_err();
    assert!(err.contains("finish the recording"), "the take owner is still protected: {err}");
}

/// A Record preview replays the recorded After timing even when the deck turns Use Timings off;
/// ordinary playback still honours the deck setting.
#[test]
fn record_preview_replays_recorded_timings_with_use_timings_off() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("transition.timing", &json!({"index": 0, "after": 1000})).unwrap();
    session.execute("show.setup", &json!({"useTimings": false})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.slide_start = 0.0;
    show.last_move = -100.0;
    assert_eq!(show.next_wake(&doc, &crate::media::MediaHost::default(), 0.5), Some(1.0), "the preview wakes at the recorded timing");
    let mut actions = Vec::new();
    assert!(show.queue_clock_actions(&doc, &crate::media::MediaHost::default(), 1.1, &mut actions));
    assert!(!actions.is_empty(), "the preview advances at the recorded timing");

    // Ordinary playback keeps the deck's Use Timings setting.
    let mut ordinary = Show::new(&doc, 0, false, false);
    ordinary.slide_start = 0.0;
    ordinary.last_move = -100.0;
    assert_eq!(ordinary.next_wake(&doc, &crate::media::MediaHost::default(), 0.5), None, "Use Timings off keeps ordinary playback manual");
}

/// An unsaved take refuses slide deletion through resolved commands (`edit.delete`/`edit.cut`
/// with slide scope, nested batches), structural review acceptance and slide-clipboard paste,
/// while shape-only Cut/Delete stay allowed; Undo/Redo are refused because they can move the recorded slide.
#[test]
fn an_unsaved_take_refuses_slide_mutations_but_allows_shape_edits() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let shape1 = session.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    let shape2 = session.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 10.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    let shape3 = session.execute("shape.insert", &json!({"preset": "rect", "rect": [150.0, 10.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    let slides = |app: &SlideApp| app.session.active().unwrap().doc.slides.len();
    let before = slides(&app);
    let refused = |app: &mut SlideApp, id: &str, params: serde_json::Value| {
        let err = app.run(id, params).unwrap_err();
        assert!(err.contains("changing the slide order"), "{id}: {err}");
    };
    refused(&mut app, "edit.delete", json!({"scope": "slides"}));
    refused(&mut app, "edit.cut", json!({"scope": "slides"}));
    refused(&mut app, "edit.batch", json!({"commands": [{"id": "edit.delete", "params": {"scope": "slides"}}]}));
    refused(
        &mut app,
        "edit.batch",
        json!({"commands": [{"id": "edit.batch", "params": {"commands": [{"id": "edit.cut", "params": {"scope": "slides"}}]}}]}),
    );
    // A child that changes the selection first resolves the next child against that selection.
    refused(&mut app, "edit.batch", json!({"commands": [{"id": "edit.selectAll", "params": {"scope": "slides"}}, {"id": "edit.delete"}]}));
    assert_eq!(slides(&app), before, "no slide was deleted");

    // A slide clipboard paste would insert slides into the take.
    app.run("edit.copy", json!({"scope": "slides"})).expect("copy slides");
    refused(&mut app, "edit.paste", json!({}));
    refused(&mut app, "edit.pasteSpecial", json!({"as": "destinationTheme"}));

    // A structural review acceptance can add or delete slides.
    {
        let revised = (*app.session.active().unwrap().doc).clone();
        app.session.active_mut().unwrap().compare = Some(deckcraft_engine::compare::Compare {
            name: "revised".into(),
            revised: std::sync::Arc::new(revised),
            by_position: true,
            rejected: Default::default(),
        });
    }
    refused(&mut app, "review.accept", json!({"all": true}));
    refused(
        &mut app,
        "edit.batch",
        json!({"commands": [{"id": "edit.selectAll", "params": {"scope": "slides"}}, {"id": "edit.copy"}, {"id": "edit.paste"}]}),
    );
    // A toggle that leaves the slide selected, and notes deselection, still resolve to slides.
    app.run("edit.select", json!({"ids": [shape3]})).expect("select shape");
    refused(&mut app, "edit.batch", json!({"commands": [{"id": "edit.select", "params": {"id": shape3, "toggle": true}}, {"id": "edit.delete"}]}));
    app.run("edit.selectAll", json!({"scope": "slides"})).expect("select slides");
    refused(
        &mut app,
        "edit.batch",
        json!({"commands": [{"id": "text.edit", "params": {"notes": true}}, {"id": "edit.deselect"}, {"id": "edit.delete"}]}),
    );
    // Shape text editing keeps the shape selected, so deleting it is not a slide change.
    app.run("edit.batch", json!({"commands": [{"id": "text.edit", "params": {"id": shape3}}, {"id": "text.exit"}, {"id": "edit.delete"}]}))
        .expect("shape-only text batch");

    // Shape-only Delete and Cut still work; Undo can move the recorded slide, so the take refuses it.
    app.run("edit.batch", json!({"commands": [{"id": "edit.select", "params": {"ids": [shape1]}}, {"id": "edit.delete"}]}))
        .expect("shape-only batch");
    app.run("edit.select", json!({"ids": [shape2]})).expect("select shape");
    app.run("edit.cut", json!({})).expect("shape-only cut");
    let doc = app.session.active().unwrap().doc.clone();
    assert!(
        doc.slides.iter().all(|slide| slide.shapes.iter().all(|s| s.id.0 != shape1 as u32 && s.id.0 != shape2 as u32 && s.id.0 != shape3 as u32)),
        "the shapes were removed"
    );
    refused(&mut app, "edit.undo", json!({}));
}

/// A batch that deletes a shape, selects the same id again and then deletes with no ids is a
/// slide deletion in the engine: the preflight resolves the select against what the Delete left.
#[test]
fn a_batch_selecting_a_deleted_shape_then_deleting_is_refused_during_a_take() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let shape = session.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    app.run("edit.select", json!({"ids": [shape]})).expect("select the shape");
    let err = app
        .run(
            "edit.batch",
            json!({"commands": [
                {"id": "edit.delete", "params": {"ids": [shape]}},
                {"id": "edit.select", "params": {"ids": [shape]}},
                {"id": "edit.delete"}
            ]}),
        )
        .unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(doc.slides.len(), 2, "the recorded slide is intact");
}

/// A shape Delete clears the text selection in the engine: a following Paste targets the slide
/// clipboard, and that order change is refused while a take is recording.
#[test]
fn a_batch_pasting_slides_after_deleting_the_edited_shape_is_refused() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let shape = session.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    session.execute("edit.selectAll", &json!({"scope": "slides"})).unwrap();
    session.execute("edit.copy", &json!({})).unwrap();
    session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    let err = app
        .run(
            "edit.batch",
            json!({"commands": [
                {"id": "text.edit", "params": {"id": shape}},
                {"id": "edit.delete", "params": {"ids": [shape]}},
                {"id": "edit.paste"}
            ]}),
        )
        .unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(doc.slides.len(), 2, "paste did not insert slides");
}

/// A take whose material was committed but is merely paused keeps its slide identities: a
/// slide-order change would move the material recorded after Resume to another slide.
#[test]
fn a_paused_take_holds_its_slide_identities_against_a_reorder() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    app.start_show(0, false);
    {
        let doc = app.session.active().unwrap().doc.clone();
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
        show.remember_slide(&doc, 0);
        show.committed_version = Some(show.capture_version);
        show.capturing = false;
        show.record_paused_at = Some(1.0);
    }
    let uid = app.session.active().unwrap().uid;
    let show = app.show.as_ref().unwrap();
    assert!(!show.has_unsaved_take_for(uid), "the saved take is not unsaved");
    assert!(show.paused_take_holds_slides_for(uid));
    let err = app.run("edit.delete", json!({"scope": "slides"})).unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
    assert_eq!(app.session.active().unwrap().doc.slides.len(), 2, "no slide was deleted");
}

/// Batch resolution follows the selection and clipboard the engine will see, not only the state at
/// preflight: navigation, blank-slide select-all, and copied slide titles are resolved in order.
#[test]
fn batch_resolution_tracks_navigation_and_copied_slide_text() {
    let mut session = deckcraft_engine::Session::with_new();
    let shape = session.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 50.0, 50.0]})).unwrap()["id"].as_u64().unwrap();
    session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let titles: Vec<String> = session.active().unwrap().doc.slides.iter().map(|slide| slide.title()).collect();
    session.clipboard.plain = "a previous clipboard".into();
    let mut app = crate::test_harness::test_app(session, crate::Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    // Navigation clears the shape selection and selects the target slide.
    app.session.active_mut().unwrap().selection.slide = 1;
    app.session.active_mut().unwrap().selection.shapes.clear();
    let err = app.run("edit.batch", json!({"commands": [{"id": "slide.go", "params": {"index": 0}}, {"id": "edit.delete"}]})).unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
    // A blank slide's select-all leaves no shape selected, so Delete is a slide deletion.
    let blank = app.session.active().unwrap().doc.slides[1].id;
    let err = app
        .run("edit.batch", json!({"commands": [{"id": "slide.go", "params": {"id": blank}}, {"id": "edit.selectAll"}, {"id": "edit.delete"}]}))
        .unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
    // Copying slides inside the batch changes the clipboard plain text Paste compares against.
    app.run("edit.selectAll", json!({"scope": "slides"})).expect("select every slide");
    let copied = titles.join("\n");
    let err = app
        .run(
            "edit.batch",
            json!({"commands": [
                {"id": "edit.copy", "params": {"scope": "slides"}},
                {"id": "edit.paste", "params": {"text": copied}}
            ]}),
        )
        .unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
}

/// A take starts with a fresh slide-id map: a reorder done while the Record view was idle must not
/// make the slide now at index 0 inherit the earlier slide's identity.
#[test]
fn a_new_take_seeds_slide_identity_from_the_slide_it_starts_on() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.remember_slide(&doc, 0);
    let first = doc.slides[0].id;
    assert_eq!(show.take_slide_ids.get(&0), Some(&first));
    // Move the original slide after the other one while the Record view is idle.
    let mut moved = (*doc).clone();
    moved.slides.swap(0, 1);
    show.begin_recording(0.0);
    assert!(show.take_slide_ids.is_empty(), "the old take's identities are gone");
    show.remember_slide(&moved, 0);
    assert_eq!(show.take_slide_ids.get(&0), Some(&moved.slides[0].id), "the take seeds the slide it starts on");
    assert_eq!(super::resolve_take_slide(&moved, &show, 0), Ok(0));
}

/// A revisit's ink and laser timestamps continue the slide's combined timeline instead of
/// restarting at the second visit's clock.
#[test]
fn a_revisited_slide_offsets_its_ink_and_laser_clock() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 1, false, false);
    show.record = true;
    show.begin_recording(0.0);
    show.timings.push((0, 5.0));
    show.apply_with_source(ShowAction::Slide(0), &doc, 6.0, Some(1));
    assert_eq!(show.visit_offset_ms, 5_000, "the second visit starts after the first one's five seconds");
    let at_ms = ((7.0 - show.slide_start).max(0.0) * 1000.0) as u32 + show.visit_offset_ms;
    assert_eq!(at_ms, 6_000, "a second into the revisit is six seconds into the slide's timeline");
}

/// Home returns the current slide; it still begins a new visit, so later ink and laser on the
/// same slide continue after the finished visit's time instead of restarting at zero.
#[test]
fn navigating_to_the_current_slide_offsets_the_next_visit() {
    let doc = deckcraft_engine::Session::with_new().active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.begin_recording(0.0);
    show.apply_with_source(ShowAction::Slide(0), &doc, 5.0, Some(0));
    assert_eq!(show.visit_offset_ms, 5_000, "the finished visit counts before the new one");
    assert!((show.slide_start - 5.0).abs() < 1e-9, "the new visit starts at now");
}

/// Inserted mute padding in front of a late narration segment is not captured audio; it must not
/// push a real segment below the silence threshold.
#[test]
fn narration_silence_check_ignores_inserted_mute_padding() {
    let mut samples = vec![0.0f32; 8_000 * 60];
    samples.extend(std::iter::repeat_n(0.05f32, 8_000));
    let wav = super::narration_wav(8_000, &samples).expect("one second of speech survives 60 s of padding");
    assert!(wav.wav.len() > samples.len() / 2);
    assert!(super::narration_wav(8_000, &vec![0.0f32; 16_000]).is_none(), "all-zero audio is still silent");
}

/// A batch that leaves text editing before pasting slides is still a structural mutation.
#[test]
fn a_batch_that_exits_text_before_pasting_slides_is_refused() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let text_box = session.execute("insert.textBox", &json!({"rect": [40.0, 40.0, 300.0, 40.0], "text": "note"})).unwrap()["id"].as_u64().unwrap();
    session.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
    session.execute("text.edit", &json!({"id": text_box})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.start_show(0, false);
    {
        let show = app.show.as_mut().expect("show");
        show.record = true;
        show.record_view.captured = true;
        show.begin_recording(0.0);
    }
    let err = app.run("edit.batch", json!({"commands": [{"id": "text.exit"}, {"id": "edit.paste"}]})).unwrap_err();
    assert!(err.contains("changing the slide order"), "{err}");
    assert_eq!(app.session.active().unwrap().doc.slides.len(), 2, "no slide was pasted");
}
