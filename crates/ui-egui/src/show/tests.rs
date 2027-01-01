#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{ShowFrameOptions, prepare};
use super::frames::{band_ids, band_skip};
use super::media::{media_bar_height, slide_media_bars};
use super::presenter::PresenterTimer;
use super::render::{below_live, below_playing_video, render_frame};
use super::tool::{Out, ShowTool};
use super::zoom::GOTO_DIGITS;
use super::{BackKey, Blank, Show, ShowZoomInputs, state_for};
use crate::test_harness::{harness, harness_with};
use crate::{Services, SlideApp};
use craft::behavior::kurbo::{Point, Size};
use craft::behavior::{Cursor, CursorIcon, PaintedCursor};
use deckcraft_anim::{ShowAction, ShowState, StepStamp, Timeline, TriggerPlay};
use deckcraft_model::{Presentation, ShapeId};
use egui::{Pos2, Rect, pos2, vec2};
use serde_json::json;
use std::sync::Arc;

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
    let bar = slide_media_bars(view, &doc, 0, height)[0].3;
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
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 0.0, &[], room, false);
    show.frames.run_inline(16);
    let enter = show.state.goto(&doc, 1);
    assert!(show.apply(enter, &doc, 1.0));
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 1.0, &[], room, false);
    assert_eq!(show.frames.shown_slide(), Some(1));
    let got = show.frames.current_source(ctx).expect("the prefetched slide is shown");
    let got = &got.image;
    let want = render_frame(&doc, 1, ShowState::timeline(&doc, 1), 0, 0.0, size, vec![], &[], 0, &[], &[], None, None, &[], &[], &[]);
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
    let fast = render_frame(&doc, 0, tl.clone(), 0, 0.25, size, vec![], &[], 0, &[], &[], None, Some(&back), &[], &[], &[]);
    let full = render_frame(&doc, 0, tl, 0, 0.25, size, vec![], &[], 0, &[], &[], None, None, &[], &[], &[]);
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
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 0.0, &[], room, false);
    let old = *show.frames.current_texture().expect("the slide left is shown");
    let enter = show.state.goto(&doc, 1);
    assert_eq!(enter, ShowAction::Slide(1));
    assert!(show.apply(enter, &doc, 0.0));
    let tr = show.trans.as_ref().expect("the fade plays");
    assert_eq!(tr.from, Some(0));
    assert_eq!(show.frames.current_texture(), Some(&old), "the transition keeps the frame left on screen");
    assert_eq!(show.frames.shown_slide(), Some(0));
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 0.1, &[], room, false);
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
    assert!(show.queue_clock_actions(&doc, 10.8, &mut actions));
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
    s.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 500})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    assert!(show.apply(ShowAction::Slide(1), &doc, 10.0));
    let tr = show.trans.as_mut().expect("the fade plays");
    assert!((tr.dur - 0.5).abs() < 1e-9);
    // The first frame renders for two seconds; it still shows the start of the transition.
    assert_eq!(tr.progress(10.0), 0.0);
    // The frame after it starts the clock.
    assert_eq!(tr.progress(12.0), 0.0);
    assert!((tr.progress(12.25) - 0.5).abs() < 1e-9);
    assert_eq!(tr.progress(12.5), 1.0);
    assert_eq!(tr.progress(20.0), 1.0);
    // A hidden show still expires it from the key press.
    assert_eq!(tr.start, 10.0);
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
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 0.0, &[], room, false);
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::Slide(1));
    assert!(show.apply(a, &doc, 0.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 1.0, &[], room, false);
    let a = show.state.prev(&doc);
    assert_eq!(a, ShowAction::Slide(0));
    assert!(show.apply(a, &doc, 1.0));
    let tr = show.trans.as_ref().expect("going back plays a transition");
    assert_eq!((tr.kind.as_str(), tr.reverse, tr.from), ("push", true, Some(1)), "B's push, reversed, not A's fade");

    // Forward again: B's own transition, forward.
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 2.0, &[], room, false);
    let a = show.state.next(&doc);
    assert!(show.apply(a, &doc, 2.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    // A jump to an earlier slide is not Back: the slide's own transition plays.
    let _ = prepare(&mut show, &doc, &media, &crate::camera::CameraHost::default(), ctx, 3.0, &[], room, false);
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
    assert_eq!(std::mem::take(&mut show.media_cues).into_iter().map(|(i, e, _)| (i, e)).collect::<Vec<_>>(), [(id, "play".to_string())]);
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
    assert_eq!(std::mem::take(&mut show.media_cues).into_iter().map(|(i, e, _)| (i, e)).collect::<Vec<_>>(), [(id, "play".to_string())]);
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
            let mut mic: super::MicSlot = None;
            for digit in before.typed.chars() {
                let command = digits[digit.to_digit(10).unwrap() as usize];
                assert!(run_command(
                    &mut show,
                    &doc,
                    0.0,
                    command,
                    if presenter { ShowWindow::Presenter } else { ShowWindow::Audience },
                    &zoom,
                    &mut mic
                ));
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
            {
                let mut tool = ShowTool { show: &mut show, doc: &doc, under: None, out: &mut out, mic: &mut mic };
                for key in [ToolKey::Submit, ToolKey::Cancel, ToolKey::delete(false)] {
                    assert!(!tool.key(&key, &mut cx), "the show scope owns {key:?}");
                }
            }
            assert!(out.keep && out.actions.is_empty(), "tool keys cannot enqueue navigation beside the scope's command");
            assert_eq!(read(&show), *before, "tool keys leave command state alone");
            assert_eq!(
                run_command(&mut show, &doc, 1.0, *command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom, &mut mic),
                *keep,
                "{name}, presenter={presenter}"
            );
            assert_eq!(read(&show), *after, "{name}, presenter={presenter}");
        }
        for (number, command) in digits.into_iter().enumerate() {
            let mut show = Show::new(&doc, 0, false, true);
            let mut mic: super::MicSlot = None;
            assert!(run_command(
                &mut show,
                &doc,
                1.0,
                command,
                if presenter { ShowWindow::Presenter } else { ShowWindow::Audience },
                &zoom,
                &mut mic
            ));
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

#[test]
fn remote_presenter_uses_the_audience_state_and_closes_with_the_show() {
    use crate::presenter::{Command, Snapshot, SnapshotDelta, merge};
    use craft::ui::runtime::commands::CommandSet;
    use craft::web_host::link::{LinkError, LinkState, WindowLink};
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Bridge {
        opens: usize,
        closes: usize,
        commands: Vec<Command>,
        last: Option<Snapshot>,
        posts: Vec<(bool, bool, bool, bool, bool)>,
        gone: bool,
        ready: bool,
    }
    struct Mock(Rc<RefCell<Bridge>>);
    impl WindowLink for Mock {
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
            bridge.last = Some(merge(bridge.last.as_ref(), delta));
            Ok(())
        }
        fn close(&mut self) {
            let mut bridge = self.0.borrow_mut();
            bridge.closes += 1;
            bridge.gone = true;
        }
    }
    let bridge = Rc::new(RefCell::new(Bridge::default()));
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let services = Services { presenter: Some(Box::new(Mock(bridge.clone()))), mic: None, camera_in: None };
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
    let entry = super::render::prefetch_job(doc.clone(), 1, (w as u32, h as u32))(&craft::host::queue::Cancel::default());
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
    let mut actions = Vec::new();
    assert!(show.queue_clock_actions(&doc, now, &mut actions));
    assert!(actions.is_empty(), "the pass that finished the fade queues no timed step: {actions:?}");
    assert!(show.queue_clock_actions(&doc, now + 0.25, &mut actions));
    assert!(!actions.is_empty(), "a later pass takes the elapsed After timing");
}

/// A shape between two live frames is one band: strictly after A and before B.
#[test]
fn a_band_holds_the_shapes_between_two_live_frames() {
    use serde_json::json;
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("insert.cameo", &json!({})).expect("cameo A");
    let a = s.active().expect("doc").selected_shapes().first().expect("A selected").id;
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).expect("shape T");
    let t = s.active().expect("doc").selected_shapes().first().expect("T selected").id;
    s.execute("insert.cameo", &json!({})).expect("cameo B");
    let b = s.active().expect("doc").selected_shapes().first().expect("B selected").id;
    let doc = s.active().expect("doc").doc.clone();
    let band = band_ids(&doc, 0, a, Some(b));
    assert!(band.contains(&t), "T is between A and B: {band:?}");
    assert!(!band.contains(&a) && !band.contains(&b), "the live frames are not band content: {band:?}");
    assert!(band_ids(&doc, 0, b, None).is_empty(), "nothing is above B: {:?}", band_ids(&doc, 0, b, None));
}

/// A producer can move `state.slide` before `advance` sees its action. Narration must still be
/// stored under the slide that was displayed when the take was made.
#[test]
fn narration_uses_the_departing_slide() {
    use deckcraft_media::MicIn;
    struct TestMic;
    impl MicIn for TestMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn take(&mut self) -> (u32, Vec<f32>) {
            (48_000, vec![0.25; 480])
        }
    }
    use serde_json::json;
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).expect("slide 2");
    s.execute("slide.new", &json!({})).expect("slide 3");
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 1, false, false);
    show.mic_ok = true;
    show.record = true;
    show.capturing = true;
    show.narration_slide = 1;
    show.state.slide = 2;
    let mut mic: super::MicSlot = Some(Box::new(TestMic));
    super::before_slide_change_with(&mut mic, &mut show, &ShowAction::Slide(2));
    assert!(
        show.narration.iter().any(|(i, _, _)| *i == 1),
        "the take belongs to the departing slide: {:?}",
        show.narration.iter().map(|n| n.0).collect::<Vec<_>>()
    );
    assert!(!show.narration.iter().any(|(i, _, _)| *i == 2), "not the destination slide");
}

/// A band member inside a group must keep that group traversable: a skipped group would make the
/// renderer return before the band child (crates/render/src/renderer.rs:415).
#[test]
fn a_band_keeps_its_ancestor_groups() {
    use deckcraft_model::{Cameo, Geom, Shape, ShapeId, ShapeKind, style::PictureFill};
    let cameo = Shape {
        id: ShapeId(1),
        name: "Camera".into(),
        xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 50.0, 50.0)),
        kind: ShapeKind::Picture { fill: PictureFill::default() },
        geom: Geom::preset("ellipse"),
        cameo: Some(Cameo::live()),
        ..Shape::default()
    };
    let rect = Shape {
        id: ShapeId(2),
        name: "above".into(),
        xfrm: Some(deckcraft_geom::Xfrm::new(50.0, 0.0, 50.0, 50.0)),
        kind: ShapeKind::Picture { fill: PictureFill::default() },
        geom: Geom::preset("rect"),
        ..Shape::default()
    };
    let group = Shape {
        id: ShapeId(3),
        name: "group".into(),
        xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)),
        kind: ShapeKind::Group { children: vec![cameo, rect], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0) },
        geom: Geom::preset("rect"),
        ..Shape::default()
    };
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).expect("slide");
    let doc = s.active().unwrap().doc.clone();
    let mut slide = (*doc.slides[0]).clone();
    slide.shapes = vec![group];
    let mut pres = (*doc).clone();
    pres.slides[0] = std::sync::Arc::new(slide);
    let band = band_ids(&pres, 0, ShapeId(1), None);
    assert_eq!(band, vec![ShapeId(2)], "only the rectangle is in the band: {band:?}");
    let skip = band_skip(&pres, 0, &band);
    assert!(!skip.contains(&ShapeId(3)), "the ancestor group stays traversable: {skip:?}");
    assert!(skip.contains(&ShapeId(1)), "the live frame itself is skipped: {skip:?}");
}

/// Presenter View and transition `Source::New` read the complete, camera-free slide frame,
/// not the live-layer underlay: shapes above a live Cameo stay in that frame.
#[test]
fn the_current_frame_includes_shapes_above_a_live_cameo() {
    use deckcraft_media::camera::testing::FakeCamera;
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [400.0, 100.0, 200.0, 100.0]})).unwrap();
    s.execute("insert.cameo", &json!({"rect": [40.0, 100.0, 100.0, 100.0]})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let h = harness(s, Services::default());
    let ctx = &h.ctx;
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(FakeCamera::default().sized(64, 48))));
    camera.set_preview(true);
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera uploaded a frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let size = (480, 270);
    let room = vec2(size.0 as f32, size.1 as f32) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &camera, ctx, 0.0, &[], room, false);
    let got = show.frames.current_source(ctx).expect("the current slide frame").image.clone();
    let want = render_frame(&doc, 0, ShowState::timeline(&doc, 0), 0, 0.0, size, vec![], &[], 0, &[], &[], None, None, &[], &[], &[]);
    assert_eq!(got.size, want.size);
    assert_eq!(got.pixels, want.pixels, "the current frame is the complete camera-free slide, including shapes above the Cameo");
}

/// A Cameo inside a group fading on the show timeline is baked into the slide render for the
/// fade, so the group's opacity composites the camera with its static children in one layer.
#[test]
fn a_cameo_in_a_fading_group_is_baked_into_the_show_frame() {
    use deckcraft_media::camera::testing::FakeCamera;
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 100.0, 200.0, 100.0]})).unwrap()["id"].as_u64().unwrap();
    let cameo = s.execute("insert.cameo", &json!({"rect": [40.0, 100.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [rect, cameo]})).unwrap();
    let group = s.execute("arrange.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [group], "start": "withPrevious", "duration": 1000})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let h = harness(s, Services::default());
    let ctx = &h.ctx;
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(FakeCamera::default().sized(64, 48))));
    camera.set_preview(true);
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera uploaded a frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    show.after_enter(&doc, 5.0);
    assert!(show.state.playing, "the automatic entrance plays");
    let media = crate::media::MediaHost::default();
    let room = vec2(480.0, 270.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &camera, ctx, 5.5, &[], room, false);
    assert!(show.frames.prepared_live_cameos().is_empty(), "the Cameo in the fading group is baked into the slide frame");
    let _ = prepare(&mut show, &doc, &media, &camera, ctx, 6.5, &[], room, false);
    assert_eq!(show.frames.prepared_live_cameos(), vec![ShapeId(cameo as u32)], "an opaque group's Cameo paints live again");
}

/// The base frame bakes in nothing from the lowest live shape upward: the band overlays paint it
/// once over the live frames, so a translucent live layer never blends an upper shape twice.
#[test]
fn the_base_frame_leaves_upper_shapes_to_the_overlays() {
    use deckcraft_engine::Session;
    use deckcraft_model::ShapeId;
    let mut s = Session::with_new();
    let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap() as u32;
    let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap() as u32;
    let pres = s.active().unwrap().doc.clone();
    let skip = super::frames::base_skip(&pres, 0, &[ShapeId(a)]);
    assert!(skip.contains(&ShapeId(b)), "the shape above the live layer is left to the overlay: {skip:?}");
    assert!(!skip.contains(&ShapeId(a)), "the live shape stays for skip_fill, keeping its outline and effects");
    let size = (200, 200);
    let tl = ShowState::timeline(&pres, 0);
    let base = render_frame(&pres, 0, tl.clone(), 0, 0.0, size, vec![], &[], 0, &[], &[], None, None, &skip, &[ShapeId(a)], &[]);
    let full = render_frame(&pres, 0, tl, 0, 0.0, size, vec![], &[], 0, &[], &[], None, None, &[], &[], &[]);
    assert_ne!(base.pixels, full.pixels, "the base frame omitted the upper shape and the live fill");
}

/// A live shape nested in a group above an earlier live layer still needs its ancestor group
/// traversed by the base pass, so the renderer reaches the live shape's outline; the group's
/// other, non-live descendants stay skipped.
#[test]
fn base_skip_keeps_ancestors_of_retained_live_shapes() {
    use deckcraft_model::{Shape, ShapeKind, Xfrm};
    let mut p = Presentation::default();
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    let shape = |id: u32| Shape { id: ShapeId(id), xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)), ..Default::default() };
    let live_b = shape(2);
    let other = shape(3);
    let group = Shape {
        id: ShapeId(4),
        xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
        kind: ShapeKind::Group { children: vec![live_b, other], child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
        ..Default::default()
    };
    // Stack: live A, group G(live B, other T).
    slide.shapes = vec![shape(1), group];
    let skip = super::frames::base_skip(&p, 0, &[ShapeId(1), ShapeId(2)]);
    assert!(!skip.contains(&ShapeId(4)), "the ancestor group of retained live B stays traversable: {skip:?}");
    assert!(skip.contains(&ShapeId(3)), "the ancestor's non-live child T is still skipped: {skip:?}");
    assert!(!skip.contains(&ShapeId(1)) && !skip.contains(&ShapeId(2)), "live shapes stay for skip_fill: {skip:?}");
}

/// A shape between two live frames is not overlay content for the final overlay: it belongs to
/// the prefix overlay after the lower live frame and must not paint over the upper one.
#[test]
fn a_shape_between_two_live_frames_is_not_in_the_final_overlay_skip() {
    use serde_json::json;
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..3 {
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap();
    }
    let mut doc = (*session.active().unwrap().doc).clone();
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let keep = slide.shapes.len() - 3;
    slide.shapes.drain(..keep);
    let ids: Vec<ShapeId> = slide.shapes.iter().map(|s| s.id).collect();
    slide.shapes[0].kind = deckcraft_model::ShapeKind::Media(deckcraft_model::MediaClip { video: true, ..Default::default() });
    slide.shapes[2].kind = deckcraft_model::ShapeKind::Media(deckcraft_model::MediaClip { video: true, ..Default::default() });
    // Nothing is above the topmost live frame, so the final overlay is empty: T belongs to the
    // prefix overlay after A and must not be painted over B.
    assert!(below_live(&doc, 0, &[ids[0], ids[2]]).is_empty(), "no content above the topmost live frame");
    let prefix = below_live(&doc, 0, &[ids[0]]);
    assert!(prefix.contains(&ids[0]), "the live frame is UI-painted");
    assert!(!prefix.contains(&ids[1]), "T is overlay content after A: {prefix:?}");
}

/// Switching the microphone back on inserts the muted interval as silence, so speech after the
/// mute keeps its place on the recording clock.
#[test]
fn unmuting_preserves_the_muted_interval_as_silence() {
    use serde_json::json;
    let s = deckcraft_engine::Session::with_new();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.narration.push((0, 48_000, vec![0.0; 100]));
    show.mute_narration(1.0);
    show.unmute_narration(0, 2.0);
    assert_eq!(show.narration[0].2.len(), 100 + 48_000, "one muted second at the take's rate");
    assert!(show.narration[0].2[100..].iter().all(|v| *v == 0.0), "the inserted interval is silence");
    let _ = json!({});
}

/// A slide move while a take runs must not redirect the take: captured indices resolve through
/// the slide identities snapshotted at show start.
#[test]
fn captured_slides_follow_their_identities_after_a_move() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let ids: Vec<deckcraft_model::SlideId> = before.slides.iter().map(|sl| sl.id).collect();
    s.execute("slide.move", &json!({"from": 2, "to": 0})).unwrap();
    let after = s.active().unwrap().doc.clone();
    let map = super::resolve_take_slides(&ids, &after);
    assert_eq!(map.len(), 3);
    assert_eq!(map[2], Some(0), "the moved slide keeps its identity at the new index");
    assert_eq!(map[0], Some(1), "the old first slide shifted down, not replaced");
    let mut seen: Vec<usize> = map.iter().flatten().copied().collect();
    seen.sort_unstable();
    assert_eq!(seen, vec![0, 1, 2], "every captured slide still resolves uniquely");
}

/// A refused take keeps a replayable command file instead of vanishing with the Show.
#[test]
fn a_refused_take_is_staged_to_a_recovery_file() {
    let dir = std::env::temp_dir().join(format!("deckcraft-take-recovery-test-{}", std::process::id()));
    let commands = vec![json!({"id": "ink.stroke", "params": {"index": 0}})];
    let ids = vec![deckcraft_model::SlideId(42)];
    let path = super::stage_take_recovery(&dir, 7, &ids, &commands).expect("recovery file");
    let body = std::fs::read_to_string(&path).expect("kept");
    assert!(body.contains("\"docUid\": 7"), "deck identity is preserved: {body}");
    assert!(body.contains("ink.stroke"), "the captured commands are preserved: {body}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_slide_move_remaps_captured_take_content_by_identity() {
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    show.take_slide_ids = vec![a, b];
    show.state.slide = 0;
    show.media_slide = Some(0);
    show.media_clock = Some((0, 1.5));
    show.timings.push((0, 2.0));
    show.narration.push((0, 48_000, vec![0.1]));
    show.remap_slide_order(&[a, b], &[b, a], &Presentation::default(), 0.0);
    assert_eq!(show.timings[0].0, 1, "timing follows the moved slide");
    assert_eq!(show.narration[0].0, 1, "narration follows the moved slide");
    assert_eq!(show.take_slide_ids, vec![b, a], "snapshot tracks the new order");
    assert_eq!(show.state.slide, 1, "displayed slide follows its identity");
    assert_eq!(show.media_slide, Some(1), "media ownership follows the displayed slide");
    assert_eq!(show.media_clock, Some((0, 1.5)), "animation step clock is not a slide index");
}

/// Deleting the slide a take is recording finalizes what was captured for it: the narration and
/// the timing keep the deleted slide's identity, so they can never be written over the
/// surviving slide, while the capture owners move to the slide on screen.
#[test]
fn deleting_the_captured_slide_keeps_pending_content_unresolved() {
    use serde_json::json;
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let ids: Vec<deckcraft_model::SlideId> = before.slides.iter().map(|sl| sl.id).collect();
    let (a, b) = (ids[0], ids[1]);
    s.execute("slide.delete", &json!({"ids": [a]})).unwrap();
    let after = s.active().unwrap().doc.clone();
    let mut show = Show::new(&before, 0, false, false);
    show.record = true;
    show.capturing = true;
    show.state.slide = 0;
    show.timing_slide = 0;
    show.narration_slide = 0;
    show.mic_first_samples = Some((0, 5.0));
    show.narration_muted = Some((0, 1.0));
    show.slide_start = 0.0;
    show.timing_base = 0.0;
    // The pending capture is finalized before the ownership moves.
    let mut mic: super::MicSlot = None;
    show.finalize_deleted_capture(&ids, &[b], &mut mic, 3.0);
    show.remap_slide_order(&ids, &[b], &after, 3.0);
    assert_eq!(show.take_slide_ids, vec![b, a], "the deleted slide keeps its take identity in the unresolved slot");
    assert_eq!(show.state.slide, 0, "the display moves to the surviving slide");
    assert_eq!(show.narration_slide, 0, "the narration owner follows the slide on screen");
    assert_eq!(show.timing_slide, 0, "the timing owner follows the slide on screen");
    assert_eq!(show.mic_first_samples, None, "the deleted slide's startup silence was recorded with it");
    assert_eq!(show.narration_muted, Some((0, 0.0)), "the mute interval moves to the surviving slide, whose visit starts at zero");
    assert!(show.narration.iter().all(|(i, _, _)| *i != 0), "the survivor gets none of the deleted slide's silence");
    let narration = show.narration.first().expect("the deleted slide's narration");
    assert_eq!(narration.0, 1, "the deleted slide's narration keeps its take identity");
    assert_eq!(narration.2.len(), 7 * 48_000, "the deleted slide's startup silence (5 s) and muted seconds (2 s) stay with it");
    assert!(narration.2.iter().all(|v| *v == 0.0), "both are silence");
    assert_eq!(show.timings.last().map(|(i, secs)| (*i, *secs)), Some((1, 3.0)), "pending timing is stored against the deleted slide");
    let remap = super::resolve_take_slides(&show.take_slide_ids, &after);
    assert_eq!(remap, [Some(0), None], "the deleted slide's pending content cannot be written to the survivor");
}

/// A take whose captured slide is deleted mid-take keeps the audio captured for it — with the
/// startup silence it was owed — and the audio that follows belongs to the surviving slide.
#[test]
fn a_deleted_slide_keeps_its_audio_and_the_survivor_gets_the_rest() {
    use deckcraft_media::MicIn;
    /// A microphone that hands out one second of speech per read.
    struct TestMic {
        reads: std::cell::Cell<usize>,
    }
    impl MicIn for TestMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn take(&mut self) -> (u32, Vec<f32>) {
            self.reads.set(self.reads.get() + 1);
            (48_000, vec![0.25; 48_000])
        }
        fn captured(&self) -> usize {
            if self.reads.get() == 0 { 48_000 } else { 0 }
        }
        fn sample_rate(&self) -> u32 {
            48_000
        }
    }
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.capturing = true;
    show.mic_ok = true;
    show.slide_start = 0.0;
    show.timing_base = 0.0;
    show.narration_slide = 0;
    show.timing_slide = 0;
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    show.take_slide_ids = vec![a, b];
    // One second of speech captured while the first slide was on screen.
    let mic = TestMic { reads: std::cell::Cell::new(0) };
    super::observe_mic_start(&mut show, Some(&mic), 6.0);
    assert_eq!(show.mic_first_samples, Some((0, 5.0)), "five seconds of startup silence are pending");
    let mut slot: super::MicSlot = Some(Box::new(mic));
    // The captured slide is deleted while the take runs.
    show.finalize_deleted_capture(&[a, b], &[b], &mut slot, 6.0);
    show.remap_slide_order(&[a, b], &[b], &Presentation::default(), 6.0);
    let deleted = show.narration.iter().find(|(i, _, _)| *i == 1).expect("the deleted slide's narration");
    assert_eq!(deleted.2.len(), 6 * 48_000, "the deleted slide keeps its speech and the silence before it");
    assert!(deleted.2[..5 * 48_000].iter().all(|v| *v == 0.0), "the startup silence comes first");
    assert!(deleted.2[5 * 48_000..].iter().all(|v| (*v - 0.25).abs() < 1e-6), "the speech follows the silence");
    assert_eq!(show.narration_slide, 0, "the narration owner is the surviving slide");
    assert_eq!(show.timing_slide, 0, "the timing owner is the surviving slide");
    assert_eq!(show.timings.last().map(|(i, secs)| (*i, *secs)), Some((1, 6.0)), "the deleted slide keeps the time it was on screen");
    // The audio that follows the deletion belongs to the surviving slide.
    let owner = show.narration_slide;
    super::take_narration(slot.as_deref_mut(), &mut show, owner);
    let survivor = show.narration.iter().find(|(i, _, _)| *i == 0).expect("the surviving slide's narration");
    assert_eq!(survivor.2.len(), 48_000, "the audio after the deletion belongs to the surviving slide");
}

/// Pause stores the elapsed time and Resume keeps `slide_start` as the ink timestamp clock, so the
/// stop entry must add only the new active time instead of counting the paused prefix again.
#[test]
fn resume_does_not_overlap_the_pause_timing_segment() {
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.begin_recording(0.0);
    show.pause_recording(2.0);
    show.end_take_timing(2.0);
    show.resume_recording(12.0);
    show.end_take_timing(13.0);
    let segments: Vec<(usize, f64)> = show.timings.clone();
    assert_eq!(segments, [(0, 2.0), (0, 1.0)], "the paused prefix and the resumed time are disjoint");
    let total: f64 = segments.iter().map(|(_, s)| *s).sum();
    assert!((total - 3.0).abs() < 1e-9, "3 s of active recording, got {total}");
    assert!((show.slide_start - 10.0).abs() < 1e-9, "the ink timestamp clock stays cumulative");
    // A second pause/resume cycle adds only its own active time too.
    show.pause_recording(13.0);
    show.end_take_timing(13.0);
    show.resume_recording(20.0);
    show.end_take_timing(21.0);
    let total: f64 = show.timings.iter().map(|(_, s)| *s).sum();
    assert!((total - 4.0).abs() < 1e-9, "0-2, 12-13 and 20-21 sum to 4 s, got {total}");
}

/// Startup silence belongs to the narration owner (the departing slide), not the slide the
/// navigation already moved `state.slide` to, so `take_narration` accepts the padding.
#[test]
fn startup_silence_is_padded_under_the_narration_owner() {
    use deckcraft_media::MicIn;
    struct TestMic;
    impl MicIn for TestMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn take(&mut self) -> (u32, Vec<f32>) {
            (48_000, vec![0.25; 48_000])
        }
        fn captured(&self) -> usize {
            48_000
        }
        fn sample_rate(&self) -> u32 {
            48_000
        }
    }
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.capturing = true;
    show.mic_ok = true;
    show.slide_start = 0.0;
    show.narration_slide = 0;
    // A navigation producer already advanced state.slide to the destination.
    show.state.slide = 1;
    let mic = TestMic;
    super::observe_mic_start(&mut show, Some(&mic), 6.0);
    assert_eq!(show.mic_first_samples, Some((0, 5.0)), "5 s of startup silence belongs to the departing slide");
    let mut slot: super::MicSlot = Some(Box::new(TestMic));
    super::take_narration(slot.as_deref_mut(), &mut show, 0);
    let (slide, _, samples) = show.narration.first().expect("the departing slide's take");
    assert_eq!(*slide, 0, "narration stays with the departing slide");
    assert_eq!(samples.len(), 6 * 48_000, "the 5 s startup silence is prepended to the 1 s of captured speech");
    assert!(samples[..5 * 48_000].iter().all(|v| *v == 0.0), "the startup silence comes before the speech");
    assert!(samples[5 * 48_000..].iter().all(|v| (*v - 0.25).abs() < 1e-6), "the captured speech follows the silence");
}

/// A stopped take leaves its stored timing untouched when a slide is deleted: the deleted slide's
/// inspection time must not become an unresolved captured reference that refuses the whole take.
#[test]
fn a_stopped_take_does_not_collect_deleted_slide_timing() {
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.capturing = false;
    show.take_slide_ids = vec![a, b];
    show.timing_slide = 1;
    show.narration_slide = 1;
    show.slide_start = 1.0;
    let mut mic: super::MicSlot = None;
    show.finalize_deleted_capture(&[a, b], &[a], &mut mic, 6.0);
    show.remap_slide_order(&[a, b], &[a], &Presentation::default(), 6.0);
    assert!(show.timings.is_empty(), "a stopped take records no timing for the deleted slide");
}

/// A reorder keeps the timed slide's visit: the paused prefix and the resumed time stay disjoint
/// because the visit is matched by slide identity, not by its index.
#[test]
fn reordering_the_timed_slide_preserves_its_paused_visit() {
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.take_slide_ids = vec![a, b];
    show.state.slide = 0;
    show.narration_slide = 0;
    show.timing_slide = 0;
    show.slide_start = 0.0;
    show.timing_base = 0.0;
    show.begin_recording(0.0);
    show.pause_recording(2.0);
    show.end_take_timing(2.0);
    show.remap_slide_order(&[a, b], &[b, a], &Presentation::default(), 10.0);
    assert_eq!(show.timing_slide, 1, "the moved slide still owns the timing");
    assert!((show.timing_base - 2.0).abs() < 1e-9, "a reorder preserves the stored visit prefix");
    show.resume_recording(12.0);
    show.end_take_timing(13.0);
    let total: f64 = show.timings.iter().map(|(_, s)| *s).sum();
    assert!((total - 3.0).abs() < 1e-9, "2 s before the pause and 1 s after the move, got {total}");
    assert!(show.timings.iter().all(|(i, _)| *i == 1), "every segment follows the moved slide's identity");
}

/// Deleting the timed slide starts the survivor's visit at the deletion moment: its clock does not
/// inherit the deleted slide's elapsed time.
#[test]
fn deleting_the_timed_slide_starts_the_survivors_visit_at_zero() {
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.capturing = true;
    show.take_slide_ids = vec![a, b];
    show.state.slide = 1;
    show.narration_slide = 1;
    show.timing_slide = 1;
    show.slide_start = 0.0;
    show.timing_base = 0.0;
    let mut mic: super::MicSlot = None;
    show.finalize_deleted_capture(&[a, b], &[a], &mut mic, 6.0);
    show.remap_slide_order(&[a, b], &[a], &Presentation::default(), 6.0);
    show.end_take_timing(7.0);
    assert_eq!(show.timings, vec![(1, 6.0), (0, 1.0)], "the deleted slide keeps its 6 s and the survivor gets only the 1 s after it");
}

/// Deleting a muted slide keeps its muted seconds as silence with that slide's take content (so
/// an undo restores its silence), and reopens the mute interval on the survivor at 0 s on the
/// survivor's own visit clock: narration, timing and ink on the survivor share one offset.
#[test]
fn deleting_the_muted_slide_keeps_its_silence_with_the_deleted_slide() {
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.capturing = true;
    show.take_slide_ids = vec![a, b];
    show.state.slide = 0;
    show.narration_slide = 0;
    show.timing_slide = 0;
    show.slide_start = 0.0;
    show.timing_base = 0.0;
    // The survivor already holds three seconds of narration from an earlier visit.
    show.narration.push((1, 48_000, vec![0.5; 3 * 48_000]));
    // The microphone is muted on the first slide for its two-second visit.
    show.narration_muted = Some((0, 0.0));
    show.remap_slide_order(&[a, b], &[b], &Presentation::default(), 2.0);
    let lengths = |show: &Show, slide: usize| show.narration.iter().find(|(i, _, _)| *i == slide).map(|(_, _, s)| s.len());
    assert_eq!(show.narration_muted, Some((0, 0.0)), "the muted interval reopens on the survivor at 0 s");
    assert_eq!(lengths(&show, 0), Some(3 * 48_000), "the survivor keeps only its earlier narration: no silence from the deleted slide");
    assert_eq!(lengths(&show, 1), Some(2 * 48_000), "the deleted slide keeps its muted two seconds as silence in its take content");
    assert_eq!(show.slide_start, 2.0, "the survivor's visit (timing, ink and laser) starts at the deletion");
    // The survivor stays muted for its first second: unmuting pads that second on the survivor,
    // the same one second of timing its visit gets.
    show.unmute_narration(0, 3.0 - show.slide_start);
    show.end_take_timing(3.0);
    assert_eq!(lengths(&show, 0), Some(4 * 48_000), "only the second muted on the survivor is padded there");
    assert_eq!(show.timings.last().map(|(i, secs)| (*i, *secs)), Some((0, 1.0)), "the survivor's visit is the one second after the deletion");
    // Undoing the deletion restores the slide with its own silence; the survivor keeps its visit.
    show.remap_slide_order(&[b], &[a, b], &Presentation::default(), 3.0);
    assert_eq!(lengths(&show, 0), Some(2 * 48_000), "the restored slide brings back its silence");
    assert_eq!(lengths(&show, 1), Some(4 * 48_000), "the survivor keeps its narration");
}

/// A take that cannot be stored keeps the show open, and the command says so: a generic caller
/// must not read success while the show is still running with its take.
#[test]
fn the_show_end_command_reports_a_take_that_cannot_be_stored() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    // A recovery folder that cannot be written: the take has nowhere to be kept.
    let blocked = std::env::temp_dir().join(format!("deckcraft-blocked-recovery-{}", std::process::id()));
    let _ = std::fs::remove_file(&blocked);
    std::fs::write(&blocked, b"this is a file, not a folder").unwrap();
    session.recovery_dir = Some(blocked.join("recovery"));
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.slide_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    // The slide the visit was recorded on is deleted: its timing cannot be written into the deck.
    let first = harness.state().session.active().unwrap().doc.slides[0].id;
    harness.state_mut().run("slide.delete", json!({"ids": [first]})).unwrap();
    harness.run_steps(2);
    let err = harness.state_mut().run("show.end", json!({})).expect_err("the end is refused");
    assert!(err.contains("close is held"), "{err}");
    assert!(harness.state().show.is_some(), "the show stays open with its take");
    let _ = std::fs::remove_file(&blocked);
}

/// The show that shows a deleted slide starts the survivor over: the deleted slide's animation
/// state does not apply to it.
#[test]
fn deleting_the_shown_slide_starts_the_survivor_over() {
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.state.slide = 0;
    show.state.step = 2;
    show.state.playing = false;
    show.remap_slide_order(&[a, b], &[b], &Presentation::default(), 0.0);
    assert_eq!(show.state.slide, 0, "the show shows the surviving slide");
    assert_eq!(show.state.step, 0, "the deleted slide's step does not apply to the survivor");
    assert!(!show.state.playing, "the survivor does not inherit a running animation");
}

/// Deleting the shown slide starts the survivor's automatic entrance at the replacement boundary:
/// its step clock and media cues restart instead of keeping the deleted slide's.
#[test]
fn deleting_the_shown_slide_starts_the_survivors_entrance_at_the_deletion() {
    use deckcraft_model::anim::AnimStart;
    let doc = deck_with_first_animation(AnimStart::AfterPrevious);
    let (a, b) = (doc.slides[0].id, doc.slides[1].id);
    let mut after = doc.clone();
    after.slides.remove(0);
    let mut show = Show::new(&doc, 0, false, false);
    show.take_slide_ids = vec![a, b];
    show.state.slide = 0;
    show.slide_start = 0.0;
    show.step_start = 0.0;
    show.step_end = 0.0;
    show.media_cues.push((ShapeId(77), "play".into(), 11.0));
    show.pending_media.push((ShapeId(78), 12.0));
    // Ten seconds on the animation-free first slide, then it is deleted.
    show.remap_slide_order(&[a, b], &[b], &after, 10.0);
    assert_eq!(show.state.slide, 0, "the show now shows the survivor");
    assert_eq!((show.state.step, show.state.playing), (0, true), "the survivor's automatic entrance plays");
    assert_eq!(show.step_start, 10.0, "the entrance clock starts at the replacement boundary");
    assert_eq!(show.media_clock, Some((0, f64::NEG_INFINITY)), "the entrance's media cues are armed from its start");
    assert!(show.media_cues.is_empty(), "the deleted slide's queued media cues are dropped");
    assert!(show.pending_media.is_empty(), "the deleted slide's pending media starts are dropped");
    let mut actions = Vec::new();
    show.queue_clock_actions(&after, 10.0, &mut actions);
    assert!(actions.is_empty(), "the entrance is not overdue at the replacement: {actions:?}");
}

/// Deleting the slide on screen while the end screen is up leaves the replacement inactive: its
/// automatic entrance and Play media do not start behind the end screen.
#[test]
fn deleting_the_last_slide_on_the_end_screen_keeps_the_replacement_inactive() {
    use deckcraft_model::anim::AnimStart;
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let mut doc = Presentation::clone(&s.active().unwrap().doc);
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shapes[0].id;
        slide.animations = vec![deckcraft_model::Animation {
            shape,
            class: deckcraft_model::AnimClass::Media,
            effect: "play".into(),
            start: AnimStart::AfterPrevious,
            duration_ms: 1000,
            ..Default::default()
        }];
    }
    let (a, b) = (doc.slides[0].id, doc.slides[1].id);
    let mut after = doc.clone();
    after.slides.remove(1);
    // Start on the final slide B, advance to the end screen, then delete B: A is the replacement.
    let mut show = Show::new(&doc, 1, false, false);
    let end = show.state.next(&doc);
    assert_eq!(end, ShowAction::End);
    assert!(show.apply(end, &doc, 2.0));
    assert!(show.ended, "the end screen is up");
    show.remap_slide_order(&[a, b], &[a], &after, 3.0);
    assert_eq!(show.state.slide, 0, "the show points at the survivor");
    assert!(show.ended, "the end screen remains active");
    assert!(show.state.ended, "the replacement state stays ended");
    assert!(!show.state.playing, "the survivor's automatic entrance does not play behind the end screen");
    assert_eq!(show.media_clock, None, "no automatic media cues are armed behind the end screen");
    assert!(show.media_cues.is_empty(), "no media cues are queued behind the end screen");
    let mut actions = Vec::new();
    assert!(show.queue_clock_actions(&after, 3.0, &mut actions));
    assert!(actions.is_empty(), "the replacement does not advance behind the end screen: {actions:?}");
}

/// A take narrates the slide on screen: starting a take resets the owner even when a direct command
/// moved the display without a visible advance pass.
#[test]
fn a_take_started_after_direct_navigation_narrates_the_displayed_slide() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.state.slide = 1;
    show.narration_slide = 0;
    show.begin_recording(0.0);
    assert_eq!(show.narration_slide, 1, "a take narrates the slide on screen");
    assert_eq!(show.timing_slide, 1, "timing starts on the same slide");
}

/// A direct key/command navigation during a take drains the microphone to the departing slide and
/// moves the narration owner to the landing slide, like the page's advance pass.
#[test]
fn direct_navigation_drains_narration_to_the_departing_slide() {
    use deckcraft_media::MicIn;
    struct TestMic;
    impl MicIn for TestMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn take(&mut self) -> (u32, Vec<f32>) {
            (48_000, vec![0.25; 48_000])
        }
        fn captured(&self) -> usize {
            48_000
        }
        fn sample_rate(&self) -> u32 {
            48_000
        }
    }
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.begin_recording(0.0);
    show.mic_ok = true;
    show.mic_tried = true;
    // The presenter types "2" and Enter without any frame draining the microphone first.
    show.push_slide_number('2', 1.9);
    let scheme = craft::behavior::ZoomScheme::PHOTOSHOP.with_hundred(1.0);
    let zoom = ShowZoomInputs { size: Size::new(doc.slide_size.width, doc.slide_size.height), pixels_per_point: 1.0, scheme: &scheme };
    let mut mic: super::MicSlot = Some(Box::new(TestMic));
    assert!(super::commands::run_command(&mut show, &doc, 2.0, ShowCommands::GoToTyped, ShowWindow::Audience, &zoom, &mut mic));
    assert_eq!(show.state.slide, 1, "Enter goes to slide 2");
    assert_eq!(show.narration_slide, 1, "the narration owner is the displayed slide");
    let departing = show.narration.iter().find(|(i, _, _)| *i == 0).expect("the departing slide's narration");
    assert!(departing.2.len() >= 48_000, "the buffered speech stays with the slide it was spoken on");
    assert!(show.narration.iter().all(|(i, _, _)| *i != 1), "no narration is filed on the landing slide");
    assert_eq!(show.timings, vec![(0, 2.0)], "the departing slide's visit is stored before the move");
    assert_eq!(show.timing_slide, 1, "the visit moves to the landing slide");
}

/// The generic `show.end` command completes a take the way Escape does: it saves the captured
/// timing into the deck and closes the show instead of dropping the take with Show.
#[test]
fn the_show_end_command_saves_the_take_before_closing() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.slide_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    harness.state_mut().run("show.end", json!({})).unwrap();
    assert!(harness.state().show.is_none(), "the show ended");
    let doc = harness.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(2500), "the 2.5 s visit was saved into the deck");
}

/// A recording that starts while the quit prompt is open is still staged before the window
/// closes: the take reaches its deck and the exit waits for the guard.
#[test]
fn a_take_started_during_the_quit_prompt_is_staged_before_the_window_closes() {
    use craft::ui::shell::embed::CloseDecision;
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    // The quit prompt opens and asks about the presentation.
    let uid = harness.state().session.active().unwrap().uid;
    harness.state_mut().start_closing(craft::quit::CloseScope::Quit, vec![uid]);
    harness.run_steps(2);
    assert!(harness.state().dialogs.closing.is_some(), "the quit prompt is open");
    // A control client starts a recording while the prompt is up.
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.timings.clear();
        show.slide_start = 0.0;
        show.show_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    assert_eq!(harness.state_mut().close_decision(), CloseDecision::Hold);
    let doc = harness.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(2500), "the take started during the prompt reached the deck");
}

/// A take whose captured slide was deleted is retained instead of dropped: the show keeps it, so
/// undoing the deletion writes the whole take into the deck.
#[test]
fn a_take_with_a_deleted_slide_is_retained_instead_of_dropped() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.capturing = true;
    show.timings = vec![(0, 2.0), (1, 3.0)];
    // The first slide is deleted while the take runs.
    let ids: Vec<deckcraft_model::SlideId> = doc.slides.iter().map(|sl| sl.id).collect();
    s.execute("slide.delete", &json!({"ids": [ids[0]]})).unwrap();
    let after = s.active().unwrap().doc.clone();
    let mut app = crate::test_harness::test_app(s, Services::default());
    let saved = crate::show::save_take(&mut app, &mut show, &after, 5.0);
    assert!(!saved, "the take is not written while a captured slide is gone");
    assert!(show.save_memory_only, "the show keeps the take until the deleted slide comes back");
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(
        doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        None,
        "the deck keeps its own recording until the take can be written"
    );
}

/// A take that quits with its own deck is written into that deck before the save guard asks, so a
/// Save keeps it and a Cancel leaves it applied.
#[test]
fn quitting_during_a_take_writes_it_into_the_deck_before_the_save_guard() {
    use craft::ui::shell::embed::CloseDecision;
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.timings.clear();
        show.slide_start = 0.0;
        show.show_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    assert_eq!(harness.state_mut().close_decision(), CloseDecision::Hold);
    let doc = harness.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(2500), "the take was written into its deck");
    assert!(harness.state().session.active().unwrap().is_dirty(), "so the deck has unsaved changes");
    assert!(harness.state().dialogs.closing.is_some(), "the save guard asks about the presentation");
    assert!(harness.state().take_notice.is_none(), "the take needed no recovery file");
}

/// A take whose deck is no longer the active presentation cannot be written into it: the take is
/// kept as its own recovery presentation, its location is shown before the exit, and the next
/// start opens it with the take applied.
#[test]
fn a_take_whose_deck_is_no_longer_active_is_kept_as_a_recovery_presentation() {
    use craft::ui::shell::embed::CloseDecision;
    let dir = std::env::temp_dir().join(format!("deckcraft-quit-take-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.recovery_dir = Some(dir.clone());
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.timings.clear();
        show.slide_start = 0.0;
        show.show_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    // Another presentation becomes active: the take's deck can no longer take it.
    harness.state_mut().session.execute("file.new", &json!({})).unwrap();
    assert_eq!(harness.state_mut().close_decision(), CloseDecision::Hold);
    let notice = harness.state().take_notice.clone().expect("the take location is held for the notice");
    let path = notice.path.clone();
    assert!(std::path::Path::new(&path).is_file(), "the take presentation was written: {path}");
    assert!(notice.recovery, "the take is a recovery presentation the app restores");
    assert!(notice.presentation, "and it is a presentation, not a command log");
    harness.run_steps(3);
    assert!(crate::dialogs::open_keys(&harness.ctx).iter().any(|key| key == "takeSaved"), "the location notice is shown");
    let dialogs = crate::dialogs::inspect(&harness.ctx);
    let shown = dialogs.as_array().unwrap().iter().find(|d| d["key"] == "takeSaved").expect("takeSaved dialog");
    assert_eq!(shown["fields"]["path"].as_str(), Some(path.as_str()), "the notice names the saved take");
    // Acknowledge the notice: the held close completes on the next decision.
    let ctx = harness.ctx.clone();
    crate::dialogs::control(harness.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    harness.run_steps(3);
    assert!(harness.state().take_notice.is_none(), "the notice was acknowledged");
    // The saved take is a recovery presentation the next start opens with the take applied.
    let entries = deckcraft_engine::recovery::list(&dir);
    assert_eq!(entries.len(), 1, "one recovery entry was written: {entries:?}");
    assert!(entries[0].1["title"].as_str().is_some_and(|t| t.ends_with("(Recorded Take)")), "{:?}", entries[0].1);
    let mut next = deckcraft_engine::Session::new();
    next.recovery_dir = Some(dir.clone());
    let opened = next.execute("file.recovery.open", &json!({})).unwrap();
    let index = opened["opened"][0].as_u64().expect("the take presentation opened") as usize;
    next.set_active(index);
    let doc = next.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(2500), "the take's 2.5 s slide timing was applied");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A take batch that fails leaves the original recording alone: the batch is validated on a copy
/// of the deck first, so its cleanup never reaches the real one. A batch the engine refuses is a
/// failed preflight, not a silent success; a clean commit clears the pending recovery slot.
#[test]
fn a_failed_take_batch_keeps_the_original_recording() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("ink.stroke", &json!({"index": 0, "points": [[10.0, 10.0, 0.5], [50.0, 50.0, 0.5]], "color": [255, 0, 0], "width": 2.0})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut app = crate::test_harness::test_app(s, Services::default());
    let mut show = Show::new(&doc, 0, false, false);
    let strokes = |app: &crate::SlideApp| {
        app.session
            .active()
            .map(|d| {
                d.doc.slides[0]
                    .shapes
                    .iter()
                    .filter_map(|sh| match &sh.kind {
                        deckcraft_model::ShapeKind::Ink { strokes } => Some(strokes.len()),
                        _ => None,
                    })
                    .sum::<usize>()
            })
            .unwrap_or_default()
    };
    assert_eq!(strokes(&app), 1, "the slide carries the recording the take would replace");
    // A batch the engine refuses (no `id`) cannot pass preflight: the scratch error is a
    // failure, not a successful preflight that runs the real batch.
    let malformed = vec![json!({"params": {}})];
    assert!(super::validate_take_batch(&app, &malformed).is_err(), "a refused batch is not a successful preflight");
    let failed = super::run_take_batch(&mut app, &mut show, &malformed);
    assert!(!failed.is_empty(), "the malformed batch failed: {failed:?}");
    assert_eq!(strokes(&app), 1, "the original recording is untouched");
    let commands = vec![
        json!({"id": "show.clearRecording", "params": {"scope": "current", "index": 0, "cameo": false}}),
        json!({"id": "show.thisCommandDoesNotExist", "params": {}}),
    ];
    let slot = {
        let mut pending = super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.push(commands.clone());
        pending.len() - 1
    };
    show.detached_pending = Some(slot);
    let failed = super::run_take_batch(&mut app, &mut show, &commands);
    assert!(!failed.is_empty(), "the batch failed: {failed:?}");
    assert_eq!(strokes(&app), 1, "the original recording is untouched");
    assert_eq!(show.detached_pending, Some(slot), "a failed preflight keeps the pending take");
    assert!(!super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[slot].is_empty(), "and its payload");
    // The cleanup command does clear the recording when the batch itself succeeds, and a clean
    // commit clears the pending recovery slot.
    let cleared = super::run_take_batch(
        &mut app,
        &mut show,
        &[json!({"id": "show.clearRecording", "params": {"scope": "current", "index": 0, "cameo": false}})],
    );
    assert!(cleared.is_empty(), "{cleared:?}");
    assert_eq!(strokes(&app), 0, "the recording is cleared by a batch that succeeds");
    assert_eq!(show.detached_pending, None, "a clean commit clears the pending slot");
    assert!(super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[slot].is_empty(), "and its payload");
    super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[slot].clear();
}

/// A replacement command that cannot allocate an id fails preflight: the batch's earlier cleanup
/// never reaches the real deck, so the original recording survives.
#[test]
fn an_exhausted_id_space_leaves_a_take_batch_unapplied() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("ink.stroke", &json!({"index": 0, "points": [[10.0, 10.0, 0.5], [50.0, 50.0, 0.5]], "color": [255, 0, 0], "width": 2.0})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).next_id = u32::MAX;
    let doc = s.active().unwrap().doc.clone();
    let mut app = crate::test_harness::test_app(s, Services::default());
    let mut show = Show::new(&doc, 0, false, false);
    let commands = vec![
        json!({"id": "show.clearRecording", "params": {"scope": "current", "index": 0, "cameo": false}}),
        json!({"id": "ink.stroke", "params": {"index": 0, "points": [[10.0, 10.0, 0.5], [20.0, 20.0, 0.5]], "color": [0, 0, 255], "width": 2.0}}),
    ];
    let failed = super::run_take_batch(&mut app, &mut show, &commands);
    assert!(!failed.is_empty(), "the exhausted id space fails preflight: {failed:?}");
    let strokes: usize = app
        .session
        .active()
        .map(|d| {
            d.doc.slides[0]
                .shapes
                .iter()
                .filter_map(|sh| match &sh.kind {
                    deckcraft_model::ShapeKind::Ink { strokes } => Some(strokes.len()),
                    _ => None,
                })
                .sum()
        })
        .unwrap_or_default();
    assert_eq!(strokes, 1, "the original recording survives the refused replacement");
}

/// A live commit that reports a failed command (or an engine refusal) keeps the pending recovery
/// slot; only a clean commit clears it.
#[test]
fn a_failed_commit_keeps_the_pending_take() {
    let doc = deckcraft_model::Presentation::default();
    let mut show = Show::new(&doc, 0, false, false);
    let slot = {
        let mut pending = super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.push(vec![json!({"id": "transition.timing", "params": {}})]);
        pending.len() - 1
    };
    show.detached_pending = Some(slot);
    let failed = super::take_batch_result(&mut show, Ok(json!({"ran": 1, "failed": ["ink.stroke: no id space"]})));
    assert_eq!(failed, vec!["ink.stroke: no id space"]);
    assert_eq!(show.detached_pending, Some(slot), "a failed commit keeps the pending slot");
    assert!(!super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[slot].is_empty(), "and its payload");
    let failed = super::take_batch_result(&mut show, Err("engine refused".into()));
    assert_eq!(failed, vec!["engine refused"]);
    assert_eq!(show.detached_pending, Some(slot), "an engine refusal keeps the pending slot too");
    let failed = super::take_batch_result(&mut show, Ok(json!({"ran": 1, "failed": []})));
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(show.detached_pending, None, "a clean commit clears the pending slot");
    assert!(super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[slot].is_empty(), "and its payload");
    super::PENDING_TAKES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[slot].clear();
}

/// A generic `show.end` while the window is hidden includes the quiet interval since the last
/// visible tick, instead of holding the stale `last_now` as the close time.
#[test]
fn the_show_end_command_saves_hidden_time_since_the_last_tick() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.slide_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.0;
        show.observe_visible_frame(2.0, web_time::Instant::now() - std::time::Duration::from_secs(3));
    }
    harness.state_mut().run("show.end", json!({})).unwrap();
    let doc = harness.state().session.active().unwrap().doc.clone();
    let after = doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms).unwrap_or(0);
    assert!(after >= 5000, "the hidden interval from 2 s to the 5 s close is saved, got {after} ms");
    assert!(after < 6000, "no extra time beyond the close, got {after} ms");
}

/// A take kept as a command-file fallback is not a recovery presentation: the notice says it is
/// not restored automatically and never promises the restart or Recover Unsaved Presentations path.
#[test]
fn a_take_kept_as_a_command_file_is_not_reported_as_a_recovery_presentation() {
    use craft::ui::shell::embed::CloseDecision;
    let dir = std::env::temp_dir().join(format!("deckcraft-command-file-take-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    session.recovery_dir = Some(dir.clone());
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.timings.clear();
        show.slide_start = 0.0;
        show.show_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    // Delete the captured slide: the take cannot be applied by identity, so only the
    // command-file fallback can be written.
    let first = harness.state().session.active().unwrap().doc.slides[0].id;
    harness.state_mut().run("slide.delete", json!({"ids": [first]})).unwrap();
    harness.run_steps(2);
    assert_eq!(harness.state_mut().close_decision(), CloseDecision::Hold);
    let notice = harness.state().take_notice.clone().expect("the take location is held for the notice");
    assert!(notice.path.ends_with(".json"), "the command-file fallback was written: {}", notice.path);
    assert!(!notice.presentation, "a command file is not a recovery presentation");
    assert!(!notice.recovery, "a command file is not restored automatically");
    harness.run_steps(3);
    let dialogs = crate::dialogs::inspect(&harness.ctx);
    let shown = dialogs.as_array().unwrap().iter().find(|d| d["key"] == "takeSaved").expect("takeSaved dialog");
    assert_eq!(shown["fields"]["recovery"].as_bool(), Some(false), "the notice is told the file is not a recovery presentation");
    assert_eq!(shown["fields"]["presentation"].as_bool(), Some(false), "and not a presentation");
    assert_eq!(shown["fields"]["path"].as_str(), Some(notice.path.as_str()), "the notice names the saved file");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without a recovery directory the take presentation is staged in the temporary folder, which
/// startup does not scan: the notice must not promise automatic restoration, and the dialog
/// offers manual opening instead of the command-log message.
#[test]
fn a_take_staged_in_the_temporary_folder_is_not_reported_as_a_recovery_presentation() {
    use craft::ui::shell::embed::CloseDecision;
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    assert!(session.recovery_dir.is_none(), "no recovery directory: the temporary folder is the fallback");
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.timings.clear();
        show.slide_start = 0.0;
        show.show_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.5;
    }
    // Another presentation becomes active: the take's deck can no longer take it.
    harness.state_mut().session.execute("file.new", &json!({})).unwrap();
    assert_eq!(harness.state_mut().close_decision(), CloseDecision::Hold);
    let notice = harness.state().take_notice.clone().expect("the take location is held for the notice");
    assert!(notice.path.ends_with(".deckcraft"), "the take was staged as a presentation: {}", notice.path);
    assert!(std::path::Path::new(&notice.path).is_file(), "the temporary presentation exists: {}", notice.path);
    assert!(notice.presentation, "the file is a presentation");
    assert!(!notice.recovery, "but startup does not scan the temporary folder");
    harness.run_steps(3);
    let dialogs = crate::dialogs::inspect(&harness.ctx);
    let shown = dialogs.as_array().unwrap().iter().find(|d| d["key"] == "takeSaved").expect("takeSaved dialog");
    assert_eq!(shown["fields"]["recovery"].as_bool(), Some(false), "not restored automatically");
    assert_eq!(shown["fields"]["presentation"].as_bool(), Some(true), "a presentation to open by hand");
    let _ = std::fs::remove_file(&notice.path);
}

/// Detached recovery commands aggregate timing segments per slide, matching normal saving.
#[test]
fn a_detached_take_aggregates_timing_segments_per_slide() {
    let dir = std::env::temp_dir().join(format!("deckcraft-detached-timing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = crate::test_harness::test_app(crate::Session::new(), Services::default());
    app.session.recovery_dir = Some(dir.clone());
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.take_saved = false;
    show.capturing = false;
    show.record_view.captured = true;
    show.timings = vec![(0, 2.0), (0, 1.0), (1, 4.0)];
    let kept = super::stage_detached_take(&mut app, &mut show, 3.0);
    let path = kept.rsplit_once("the take was kept at ").map(|(_, path)| path.trim().to_string()).expect("the recovery path is reported");
    let body = std::fs::read_to_string(&path).expect("recovery file");
    let json: serde_json::Value = serde_json::from_str(&body).expect("recovery json");
    let timings: Vec<(u64, u64)> = json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .filter(|c| c["id"] == "transition.timing")
        .map(|c| (c["params"]["index"].as_u64().expect("index"), c["params"]["after"].as_u64().expect("after")))
        .collect();
    assert_eq!(
        timings.iter().filter(|(i, _)| *i == 0).map(|(_, ms)| *ms).collect::<Vec<_>>(),
        vec![3000],
        "paused segments sum to one timing command"
    );
    assert_eq!(timings.iter().filter(|(i, _)| *i == 1).map(|(_, ms)| *ms).collect::<Vec<_>>(), vec![4000]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stroke on a revisited slide is offset by the earlier visits' active durations, while a
/// pause inside one visit never becomes an offset for that same visit.
#[test]
fn ink_on_a_later_visit_is_offset_by_earlier_visits() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.begin_recording(0.0);
    let leave = show.state.goto(&doc, 1);
    assert!(show.apply(leave, &doc, 2.0), "leave slide 1 after 2 s");
    let back = show.state.goto(&doc, 0);
    assert!(show.apply(back, &doc, 2.5), "return to slide 1 after a visit to slide 2");
    show.ink_strokes.push(super::InkStroke {
        slide: 0,
        points: vec![pos2(0.1, 0.1), pos2(0.5, 0.5)],
        mode: super::InkMode::Pen,
        color: deckcraft_model::Rgba::rgb(255, 0, 0),
        width: 2.25,
        at_ms: Some(500),
        in_take: true,
    });
    show.stash_ink(&doc, 0, true, 3.0);
    let entry = show.recorded.last().expect("the stroke was saved");
    assert_eq!(entry.0, 0);
    assert_eq!(entry.5, 2500, "the second visit's stroke is offset by the first visit's 2 s");

    let mut paused = Show::new(&doc, 0, false, false);
    paused.record = true;
    paused.begin_recording(0.0);
    paused.pause_recording(2.0);
    paused.end_take_timing(2.0);
    paused.resume_recording(12.0);
    paused.ink_strokes.push(super::InkStroke {
        slide: 0,
        points: vec![pos2(0.2, 0.2), pos2(0.6, 0.6)],
        mode: super::InkMode::Pen,
        color: deckcraft_model::Rgba::rgb(255, 0, 0),
        width: 2.25,
        at_ms: Some(2500),
        in_take: true,
    });
    paused.stash_ink(&doc, 0, true, 12.5);
    assert_eq!(paused.recorded.last().expect("the resumed stroke").5, 2500, "a pause segment is not an earlier visit");
}

/// A recording preview schedules a repaint at the next recorded-ink timestamp, even on a static
/// slide with no media, animation or pointer input.
#[test]
fn a_recording_preview_schedules_a_repaint_at_the_next_ink_stamp() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("ink.stroke", &json!({"index": 0, "points": [[10.0, 10.0], [50.0, 50.0]], "at": 8000})).unwrap();
    s.execute("ink.stroke", &json!({"index": 0, "points": [[20.0, 20.0], [60.0, 60.0]], "at": 12000})).unwrap();
    s.execute("transition.timing", &json!({"index": 0, "after": 30000})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.state.set_force_timings(true);
    show.slide_start = 0.0;
    show.step_start = 0.0;
    show.step_end = 0.0;
    assert_eq!(show.next_wake(&doc, 7.0), Some(8.0), "the next stroke schedules a repaint before the slide advances");
    assert_eq!(show.next_wake(&doc, 9.0), Some(12.0), "and later strokes are scheduled in order");
    assert_eq!(show.next_wake(&doc, 12.5), Some(30.0), "with every stroke shown only the slide's after timing remains");
}

/// Display ink stays with its slide's identity across a deletion: deleting A moves A's display
/// ink out of the survivor's way (hidden while the deck has one slide), and Undo restores it to A.
#[test]
fn deleted_slides_display_ink_stays_with_its_identity_until_undo() {
    let (a, b) = (deckcraft_model::SlideId(1), deckcraft_model::SlideId(2));
    let mut show = Show::new(&Presentation::default(), 0, false, false);
    show.record = true;
    show.take_slide_ids = vec![a, b];
    let stroke = |slide: usize| super::InkStroke {
        slide,
        points: vec![pos2(0.1, 0.1), pos2(0.5, 0.5)],
        mode: super::InkMode::Pen,
        color: deckcraft_model::Rgba::rgb(255, 0, 0),
        width: 2.25,
        at_ms: None,
        in_take: true,
    };
    show.ink_display.push(stroke(0));
    show.ink_strokes.push(stroke(0));
    // Delete A from [A, B]: the survivor B is at index 0, and A's ink is kept in its own slot.
    show.remap_slide_order(&[a, b], &[b], &Presentation::default(), 0.0);
    assert_eq!(show.state.slide, 0, "the show points at the survivor");
    assert_eq!(show.ink_display[0].slide, 1, "A's display ink is not handed to B");
    assert_ne!(show.ink_display[0].slide, show.state.slide, "so B does not paint it");
    assert_eq!(show.ink_strokes[0].slide, 1, "the recorded buffer matches");
    // Undo restores A before B: the display ink returns to A's index, not to whatever is shown.
    show.remap_slide_order(&[b], &[a, b], &Presentation::default(), 0.0);
    assert_eq!(show.state.slide, 1, "B stays on screen");
    assert_eq!(show.ink_display[0].slide, 0, "A's display ink follows A's identity");
    assert_eq!(show.ink_strokes[0].slide, 0);
}

/// A slide deleted while it is on screen keeps its visit: after Undo restores the slide, ink
/// drawn on a later visit is offset by the time it was on screen before the deletion.
#[test]
fn ink_on_a_slide_restored_by_undo_is_offset_by_the_deleted_visit() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let ids: Vec<deckcraft_model::SlideId> = before.slides.iter().map(|sl| sl.id).collect();
    let (a, b) = (ids[0], ids[1]);
    s.execute("slide.delete", &json!({"ids": [a]})).unwrap();
    let after = s.active().unwrap().doc.clone();
    let mut show = Show::new(&before, 0, false, false);
    show.record = true;
    show.capturing = true;
    show.state.slide = 0;
    show.timing_slide = 0;
    show.narration_slide = 0;
    show.slide_start = 0.0;
    show.timing_base = 0.0;
    // Record slide A for two seconds, then delete it.
    let mut mic: super::MicSlot = None;
    show.finalize_deleted_capture(&ids, &[b], &mut mic, 2.0);
    show.remap_slide_order(&ids, &[b], &after, 2.0);
    assert_eq!(show.ink_visits, vec![(1, 2.0)], "the deleted slide's visit follows its identity");
    // Undo restores the slide.
    s.execute("edit.undo", &json!({})).unwrap();
    let restored = s.active().unwrap().doc.clone();
    assert_eq!(restored.slides.iter().map(|sl| sl.id).collect::<Vec<_>>(), ids);
    show.remap_slide_order(&[b], &ids, &restored, 2.5);
    assert_eq!(show.ink_visits, vec![(0, 2.0)], "the restored slide carries its earlier visit");
    // Return to A and draw 500 ms into the visit.
    let back = show.state.goto(&restored, 0);
    assert!(show.apply(back, &restored, 3.0));
    show.ink_strokes.push(super::InkStroke {
        slide: 0,
        points: vec![pos2(0.1, 0.1), pos2(0.5, 0.5)],
        mode: super::InkMode::Pen,
        color: deckcraft_model::Rgba::rgb(255, 0, 0),
        width: 2.25,
        at_ms: Some(500),
        in_take: true,
    });
    show.stash_ink(&restored, 0, true, 3.5);
    let entry = show.recorded.last().expect("the stroke was saved");
    assert_eq!(entry.0, 0, "the stroke belongs to the restored slide");
    assert_eq!(entry.5, 2500, "offset by the earlier two-second visit");
}

/// A held show closes at the time its own clock reads: `show.end` must not add the wall time
/// that passed while the hold was set.
#[test]
fn the_show_end_command_respects_the_show_hold() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("show.start", json!({"rehearse": true, "from": 0})).unwrap();
    harness.run_steps(2);
    {
        let show = harness.state_mut().show.as_mut().expect("show running");
        show.slide_start = 0.0;
        show.show_start = 0.0;
        show.timing_slide = 0;
        show.timing_base = 0.0;
        show.last_now = 2.0;
        show.set_hold(Some(2.0));
        show.observe_visible_frame(2.0, web_time::Instant::now() - std::time::Duration::from_secs(3));
    }
    harness.state_mut().run("show.end", json!({})).unwrap();
    assert!(harness.state().show.is_none(), "the show ended");
    let doc = harness.state().session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(2000), "the held clock, not the wall time");
}

/// Deleting the slide a paused take was held on still closes its ink visit: after Undo restores
/// the slide, a later stroke keeps its offset by the deleted visit, and Pause's timing segment is
/// not recorded a second time.
#[test]
fn deleting_a_paused_slides_visit_keeps_its_ink_offset_after_undo() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let ids: Vec<deckcraft_model::SlideId> = before.slides.iter().map(|sl| sl.id).collect();
    let (a, b) = (ids[0], ids[1]);
    s.execute("slide.delete", &json!({"ids": [a]})).unwrap();
    let after = s.active().unwrap().doc.clone();
    let mut show = Show::new(&before, 0, false, false);
    show.record = true;
    show.begin_recording(0.0);
    // Record slide A for two seconds, then pause: Pause stores the timing segment.
    show.pause_recording(2.0);
    show.end_take_timing(2.0);
    assert_eq!(show.timings, vec![(0, 2.0)]);
    assert!(!show.keeps_recording(), "the take is paused");
    let mut mic: super::MicSlot = None;
    show.finalize_deleted_capture(&ids, &[b], &mut mic, 2.0);
    show.remap_slide_order(&ids, &[b], &after, 2.0);
    assert_eq!(show.ink_visits, vec![(1, 2.0)], "the deleted paused visit follows its identity");
    let total: f64 = show.timings.iter().map(|(_, secs)| *secs).sum();
    assert!((total - 2.0).abs() < 1e-9, "Pause's segment is not recorded again: {total}");
    // Undo restores A, and the presenter returns to it while still paused.
    s.execute("edit.undo", &json!({})).unwrap();
    let restored = s.active().unwrap().doc.clone();
    show.remap_slide_order(&[b], &ids, &restored, 2.5);
    let back = show.state.goto(&restored, 0);
    assert!(show.apply(back, &restored, 2.0));
    // Resume, then draw 500 ms into the restored visit.
    show.resume_recording(12.0);
    show.ink_strokes.push(super::InkStroke {
        slide: 0,
        points: vec![pos2(0.1, 0.1), pos2(0.5, 0.5)],
        mode: super::InkMode::Pen,
        color: deckcraft_model::Rgba::rgb(255, 0, 0),
        width: 2.25,
        at_ms: Some(500),
        in_take: true,
    });
    show.stash_ink(&restored, 0, true, 12.5);
    let entry = show.recorded.last().expect("the stroke was saved");
    assert_eq!(entry.0, 0, "the stroke belongs to the restored slide");
    assert_eq!(entry.5, 2500, "offset by the two-second paused visit before its deletion");
    assert_eq!(show.recorded.len(), 1, "only the stroke drawn after Resume is recorded");
}

/// Reaching the end screen is not entering another slide: media deferred while a take was paused
/// must not start behind it after Resume.
#[test]
fn ending_the_show_drops_media_deferred_while_paused() {
    let s = deckcraft_engine::Session::with_new();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.begin_recording(0.0);
    show.pause_recording(1.0);
    let clip = deckcraft_model::ShapeId(7);
    show.held_media = true;
    show.held_transition_sound = Some((deckcraft_model::MediaId(0), false));
    show.deferred_media.push(clip);
    assert!(show.apply(ShowAction::End, &doc, 2.0));
    assert!(show.ended);
    assert!(!show.held_media, "no deferred Resume start survives the end screen");
    assert!(show.held_transition_sound.is_none(), "no deferred transition sound survives the end screen");
    assert!(show.deferred_media.is_empty(), "the end screen has no autoplay clips to start");
}

/// A deferred autoplay start belongs to the slide it was deferred on: shape ids are only unique
/// per slide, so a stale id must not start another slide's clip when the show moves on.
#[test]
fn a_deferred_start_does_not_carry_over_to_the_next_slide() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.deferred_media.push(ShapeId(7));
    show.media_slide = Some(0);
    show.state.slide = 1;
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::new(), Services::default());
    super::media::show_media(&mut app, &mut show, 0, &doc, 1.0);
    assert!(show.deferred_media.is_empty(), "the deferred start does not survive the slide change");
    assert!(show.pending_media.is_empty(), "and no pending start is left either");
}

/// A manual media click takes the clip over: its deferred Resume start and any automatic cue
/// still queued for it are dropped, so Resume cannot replay or pause it behind the presenter.
#[test]
fn a_manual_media_click_drops_its_deferred_start_and_queued_cues() {
    let s = deckcraft_engine::Session::with_new();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    let clip = deckcraft_model::ShapeId(7);
    let other = deckcraft_model::ShapeId(9);
    show.deferred_media.push(clip);
    show.media_cues.push((clip, "play".into(), 1.0));
    show.media_cues.push((other, "play".into(), 1.0));
    show.pending_media.push((clip, 3.0));
    super::media::take_manual_control(&mut show, clip);
    assert!(show.deferred_media.is_empty(), "the manually controlled clip is not started on Resume");
    assert_eq!(show.media_cues, vec![(other, "play".into(), 1.0)], "the automatic cue for the clip is cancelled; other clips keep theirs");
    assert!(show.pending_media.is_empty(), "the clip's delayed automatic start is cancelled too");
}
