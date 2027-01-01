#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{ShowFrameOptions, prepare};
use super::media::{media_bar_height, slide_media_bars};
use super::presenter::PresenterTimer;
use super::render::{below_playing_video, render_frame};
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

/// The recorded slide identity for `id` in `doc`: the id and the instance of the slide it
/// names now, so a take can tell it from a replacement that reuses the id.
fn recorded_slide(doc: &Presentation, id: deckcraft_model::SlideId) -> super::RecordedSlide {
    super::RecordedSlide::from_id(doc, id).expect("the slide is in the presentation")
}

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

/// The arrow pointer puts both pointers away: a laser dot left on after Arrow is drawn over the
/// slide the user is pointing at, and the arrow's own comment promises no dot.
#[test]
fn the_arrow_pointer_turns_the_laser_off() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.set_laser(true);
    show.arrow();
    assert!(!show.laser, "the arrow pointer leaves no laser dot");
    assert!(!show.pen, "and no pen");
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
    let fast = render_frame(&doc, 0, tl.clone(), 0, 0.25, size, vec![], &[], 0, &[], &[], Some(&back), None);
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

/// The Record canvas fit keeps a valid portrait slide's real ratio instead of clamping it to
/// landscape; only invalid dimensions fall back to 16:9.
#[test]
fn fitting_the_record_canvas_keeps_a_valid_portrait_aspect() {
    let s = deckcraft_engine::Session::with_new();
    let mut doc = (*s.active().unwrap().doc).clone();
    let room = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 600.0));
    doc.slide_size = deckcraft_model::Size::new(72.0, 4032.0);
    let fit = super::render::fit(room, &doc);
    let expected = 72.0 / 4032.0;
    assert!((fit.width() / fit.height() - expected).abs() < 1e-4, "portrait aspect kept: {fit:?}");
    assert!(fit.width() <= room.width() + 1e-6 && fit.height() <= room.height() + 1e-6);
    doc.slide_size = deckcraft_model::Size::new(0.0, 0.0);
    let fallback = super::render::fit(room, &doc);
    assert!((fallback.width() / fallback.height() - 16.0 / 9.0).abs() < 1e-4, "invalid dimensions fall back to 16:9");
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
    let mut mic: super::MicSlot = None;
    for presenter in [false, true] {
        for (name, before, command, after, keep) in &rows {
            let mut show = Show::new(&doc, before.slide, false, true);
            show.view = view;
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
            let mut tool = ShowTool { show: &mut show, doc: &doc, under: None, out: &mut out };
            for key in [ToolKey::Submit, ToolKey::Cancel, ToolKey::delete(false)] {
                assert!(!tool.key(&key, &mut cx), "the show scope owns {key:?}");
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
    let services = Services { presenter: Some(Box::new(Mock(bridge.clone()))), mic: None, camera: None, screen_in: None };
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

/// A hidden show's final slide duration comes from the advanced hidden clock, not the last
/// visible frame time; a visible frame re-anchors it.
#[test]
fn a_hidden_show_ends_at_its_advanced_clock() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.started = true;
    show.step_start = 1.0;
    show.slide_start = 1.0;
    show.step_end = 1.0;
    show.show_start = 1.0;
    show.last_move = 1.0;
    show.timer = PresenterTimer::start(1.0);
    let at = web_time::Instant::now();
    show.last_now = 1.0;
    show.observe_visible_frame(1.0, at);
    assert!((show.end_time_at(at) - 1.0).abs() < 1e-6, "a visible show ends at its drawn frame");
    let mut mic: super::MicSlot = None;
    show.advance_hidden(&doc, 1.0, &mut mic);
    let end = show.end_time_at(at + std::time::Duration::from_secs(4));
    assert!((end - 5.0).abs() < 1e-3, "the hidden interval is counted: {end}");
    show.observe_visible_frame(6.0, at + std::time::Duration::from_secs(4));
    show.last_now = 6.0;
    assert!((show.end_time_at(at + std::time::Duration::from_secs(4)) - 6.0).abs() < 1e-6, "a visible frame re-anchors");
}

struct TestMic {
    rate: u32,
    samples: Vec<f32>,
    started: bool,
    stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl TestMic {
    fn new(rate: u32, samples: Vec<f32>) -> (Self, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        (TestMic { rate, samples, started: false, stopped: stopped.clone() }, stopped)
    }
}

impl deckcraft_media::MicIn for TestMic {
    fn start(&mut self) -> Result<(), String> {
        self.started = true;
        Ok(())
    }
    fn take(&mut self) -> (u32, Vec<f32>) {
        if !self.started {
            return (0, Vec::new());
        }
        (self.rate, std::mem::take(&mut self.samples))
    }
    fn stop(&mut self) {
        self.started = false;
        self.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A failure remembered at the start of a take survives a successful retry and is cleared only
/// when the next take begins.
#[test]
fn a_microphone_failure_stays_remembered_for_the_whole_take() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.note_mic_failure("the device was unplugged".into());
    let (mut mic, _) = TestMic::new(8_000, vec![]);
    show.mic_tried = false;
    show.open_mic(Some(&mut mic));
    assert!(show.mic_ok, "the retry opened the microphone");
    assert!(show.mic_error.is_none(), "the current device error clears after a successful retry");
    assert_eq!(show.mic_take_error.as_deref(), Some("the device was unplugged"), "the take still remembers the gap");
    show.begin_recording(1.0);
    assert!(show.mic_take_error.is_none(), "a new take starts with no failure history");
}

/// Narration enabled mid-slide keeps its slide-relative offset: leading and intervening
/// microphone-off intervals are padded with silence, and a late device start is not counted as
/// speech at zero.
#[test]
fn narration_keeps_its_slide_relative_offset_when_the_microphone_turns_on_late() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let rate = 8_000u32;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.slide_visit = 1;
    show.mic_ok = true;
    show.slide_start = 10.0;
    // A device that started 2.5 s after the open request: draining 3 s of samples at 15.5 s puts
    // the buffer's first sample at 2.5 s into the slide.
    let first = vec![0.25f32; 3 * rate as usize];
    let (mut mic, _) = TestMic::new(rate, first.clone());
    deckcraft_media::MicIn::start(&mut mic).unwrap();
    super::take_narration(Some(&mut mic), &mut show, 15.5);
    let kept = &show.narration[0].samples;
    assert_eq!(kept.len(), (2.5 * f64::from(rate)) as usize + first.len(), "leading silence is kept");
    assert!(kept[..(2.5 * f64::from(rate)) as usize].iter().all(|&s| s == 0.0));
    assert_eq!(&kept[(2.5 * f64::from(rate)) as usize..], &first[..]);

    // Microphone off for an interval, then back on: its buffer begins 7.5 s into the slide and
    // the silent gap from 5.5 s to 7.5 s is filled.
    let second = vec![-0.5f32; rate as usize];
    let (mut mic, _) = TestMic::new(rate, second.clone());
    deckcraft_media::MicIn::start(&mut mic).unwrap();
    super::take_narration(Some(&mut mic), &mut show, 18.5);
    let kept = &show.narration[0].samples;
    let gap_start = (2.5 * f64::from(rate)) as usize + first.len();
    let gap_end = (7.5 * f64::from(rate)) as usize;
    assert_eq!(kept.len(), gap_end + second.len(), "the intervening gap is padded up to the second buffer's start");
    assert!(kept[gap_start..gap_end].iter().all(|&s| s == 0.0), "the microphone-off gap is silent");
    assert_eq!(&kept[gap_end..], &second[..]);

    // A paused recording's clock stops: resume shifts slide_start so the offset excludes it.
    show.pause_recording(19.0);
    show.resume_recording(24.0);
    let third = vec![0.1f32; rate as usize];
    let (mut mic, _) = TestMic::new(rate, third.clone());
    deckcraft_media::MicIn::start(&mut mic).unwrap();
    super::take_narration(Some(&mut mic), &mut show, 25.0);
    let kept = &show.narration[0].samples;
    let start = (9.0 * f64::from(rate)) as usize;
    assert_eq!(kept.len(), start + third.len(), "paused time is not counted in the buffer offset");
    assert_eq!(&kept[start..], &third[..]);

    // A later visit to the same slide replaces the earlier visit's samples at the new offset.
    show.slide_visit = 2;
    let revisit = vec![0.75f32; rate as usize];
    let (mut mic, _) = TestMic::new(rate, revisit.clone());
    deckcraft_media::MicIn::start(&mut mic).unwrap();
    show.slide_start = 30.0;
    super::take_narration(Some(&mut mic), &mut show, 31.0);
    let entry = &show.narration[0];
    assert_eq!(entry.visit, 2);
    assert_eq!(entry.samples, revisit, "the new visit replaces the old narration");
}

/// A preview's ink cutoff is the latest reveal already due, and the next reveal becomes the
/// frame's wake deadline; untimed slides never filter ink.
#[test]
fn a_preview_reveal_cutoff_tracks_recorded_stroke_times() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("ink.stroke", &serde_json::json!({"index": 0, "points": [[0.0, 0.0], [10.0, 10.0]], "at": 5000})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let slide = &doc.slides[0];
    assert_eq!(super::frames::ink_reveal(slide, 1000), (Some(0), Some(5000)));
    assert_eq!(super::frames::ink_reveal(slide, 5000), (Some(5000), None));
    let mut plain = deckcraft_engine::Session::with_new();
    plain.execute("ink.stroke", &serde_json::json!({"index": 0, "points": [[0.0, 0.0], [10.0, 10.0]]})).unwrap();
    let plain_doc = plain.active().unwrap().doc.clone();
    assert_eq!(super::frames::ink_reveal(&plain_doc.slides[0], 1000), (None, None), "untimed ink is never filtered");
}

/// An audible short segment followed by a longer captured segment counts every captured sample
/// toward the minimum duration before the narration is accepted.
#[test]
fn an_audible_short_segment_keeps_the_whole_captured_duration_checked() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let rate = 8_000u32;
    let mut entry = super::NarrationTake::new(recorded_slide(&doc, slide), 1, rate);
    let mut cut = false;
    super::push_narration(&mut entry, 0, vec![0.05f32; rate as usize / 10], &mut cut);
    let paused_at = entry.samples.len();
    super::push_narration(&mut entry, paused_at, vec![0.0f32; rate as usize], &mut cut);
    assert!(super::narration_wav(&entry).is_some(), "the total captured duration passes the minimum even after an audible first window");
}

/// Captured microphone silence after audible speech must not dilute the RMS below the threshold.
#[test]
fn captured_silence_after_speech_does_not_discard_the_narration() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let rate = 8_000u32;
    let mut entry = super::NarrationTake::new(recorded_slide(&doc, slide), 1, rate);
    let mut speech = vec![0.05f32; rate as usize];
    speech.extend(vec![0.0f32; 59 * rate as usize]);
    let mut cut = false;
    super::push_narration(&mut entry, 0, speech, &mut cut);
    assert!(!cut);
    assert!(super::narration_wav(&entry).is_some(), "the one second of speech stays audible beside 59 s of silence");
}

/// Pause/Stop segments of one slide visit are one laser trace; a new visit keeps its own entry
/// so `show.laser` replaces the earlier visit's trace.
#[test]
fn laser_segments_of_one_visit_combine() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.slide = Some(recorded_slide(&doc, slide));
    show.begin_recording(0.0);
    show.laser_live = vec![(1.0, 1.0, 0)];
    show.stash_laser(&doc, true);
    show.laser_live = vec![(2.0, 2.0, 100)];
    show.stash_laser(&doc, true);
    assert_eq!(show.laser_saved.len(), 1, "two segments in one visit make one trace");
    assert_eq!(show.laser_saved[0].points.len(), 2);
    show.slide_visit = show.slide_visit.wrapping_add(1);
    show.laser_live = vec![(3.0, 3.0, 200)];
    show.stash_laser(&doc, true);
    assert_eq!(show.laser_saved.len(), 2, "a later visit is a separate entry that replaces the earlier trace");

    // A merged visit larger than the parser's 4096-sample limit is downsampled, not truncated
    // to the first segment.
    let mut big = Show::new(&doc, 0, false, false);
    big.slide = Some(recorded_slide(&doc, slide));
    big.begin_recording(0.0);
    big.laser_live = (0..4096).map(|i| (i as f64, 0.0, i as u32)).collect();
    big.stash_laser(&doc, true);
    big.laser_live = (0..100).map(|i| (5000.0 + i as f64, 0.0, 5000 + i as u32)).collect();
    big.stash_laser(&doc, true);
    assert_eq!(big.laser_saved[0].points.len(), 4096, "the merged trace stays within the parser limit");
    assert_eq!(big.laser_saved[0].points.last().map(|p| p.2), Some(5000 + 99), "the last sample of the visit survives the downsample");
}

/// A recorded ink stroke longer than the parser's 4096-point limit is downsampled across the
/// whole run preserving both endpoints and its capture time instead of losing its tail.
#[test]
fn an_oversized_ink_stroke_is_downsampled_with_its_endpoints_and_time() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.set_ink_mode(super::InkMode::Pen);
    let n = 5_000usize;
    let stroke = super::LiveStroke {
        points: (0..n).map(|i| Point::new(i as f64, 3.0)).collect(),
        in_take: vec![true; n],
        at_ms: (0..n).map(|i| 1_000 + i as u32).collect(),
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(0, 0, 255),
        width: 2.0,
    };
    show.record_live_stroke(&doc, &stroke, 1.0);
    assert_eq!(show.ink_strokes.len(), 1);
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    show.doc_uid = Some(app.session.active().unwrap().uid);
    show.record_view.status = super::record::RecordStatus::Recording;
    assert!(matches!(super::save_take(&mut app, &mut show, 6.0), super::SaveOutcome::Saved));
    let doc = app.session.active().unwrap().doc.clone();
    let saved: Vec<_> = doc.slides[0]
        .shapes
        .iter()
        .filter_map(|sh| match &sh.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => Some(strokes.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let ink = saved.iter().find(|st| st.at_ms == Some(1_000)).expect("the recorded stroke is saved");
    assert_eq!(ink.points.len(), 4096, "the stroke is downsampled to the parser limit, not truncated");
    let first = ink.points.first().unwrap();
    let last = ink.points.last().unwrap();
    assert!(first.0.abs() < 1e-4 && (first.1 - 3.0).abs() < 1e-4, "the first point survives: {first:?}");
    assert!((last.0 - 4_999.0).abs() < 1e-3 && (last.1 - 3.0).abs() < 1e-4, "the last point survives: {last:?}");
    assert_eq!(ink.at_ms, Some(1_000), "the stroke keeps the capture time of its first point");
}

/// A pen drag spanning a stop and restart only records the points collected after the restart.
#[test]
fn restarting_a_take_clears_captured_flags_on_live_strokes() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.slide = Some(recorded_slide(&doc, slide));
    show.record = true;
    show.begin_recording(0.0);
    show.strokes.push(super::LiveStroke {
        points: vec![craft::behavior::kurbo::Point::new(1.0, 1.0), craft::behavior::kurbo::Point::new(2.0, 2.0)],
        in_take: vec![true, true],
        at_ms: vec![0, 0],
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::BLACK,
        width: 2.0,
    });
    show.begin_recording(1.0);
    assert!(show.strokes[0].in_take.iter().all(|captured| !captured), "the previous take's captured points are cleared");
}

/// Microphone-off silence padding does not hide quiet captured speech from the audibility check.
#[test]
fn narration_padding_does_not_hide_captured_speech() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let rate = 8_000u32;
    let mut entry = super::NarrationTake::new(recorded_slide(&doc, slide), 1, rate);
    let pad = 50 * rate as usize;
    let speech = vec![0.05f32; rate as usize / 2];
    let mut cut = false;
    super::push_narration(&mut entry, pad, speech, &mut cut);
    assert!(!cut);
    let wav = super::narration_wav(&entry).expect("quiet speech after long padding is audible");
    assert!(wav.wav.len() > pad * 2, "the zeros are kept in the WAV for alignment");
    let mut silent = super::NarrationTake::new(recorded_slide(&doc, slide), 2, rate);
    super::push_narration(&mut silent, pad, vec![0.0f32; rate as usize * 2], &mut cut);
    assert!(super::narration_wav(&silent).is_none(), "pure silence is skipped");
}

/// A stopped take cannot be committed into the deck by synthetic input or automation; the shared
/// commit boundary refuses before finalizing buffers or touching the document.
#[test]
fn save_take_requires_window_authority_before_committing_a_stopped_take() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, Services::default());
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.record_view.captured = true;
    show.record_view.status = super::record::RecordStatus::Idle;
    show.timings.push((recorded_slide(&doc, slide), 1.5));
    let before = app.session.active().unwrap().doc.clone();
    let problem = match super::save_take(&mut app, &mut show, 2.0) {
        super::SaveOutcome::Retry(problem) => problem,
        _ => panic!("synthetic input cannot commit a stopped take"),
    };
    assert!(problem.contains("DeckCraft window"), "{problem}");
    assert!(!show.capture_finalized, "the refusal happens before finalizing the take");
    assert!(Arc::ptr_eq(&before, &app.session.active().unwrap().doc), "the deck is unchanged");
    assert!(show.record_view.captured, "the take remains available for the window");
    app.session.set_ui_caller(true);
    assert!(matches!(super::save_take(&mut app, &mut show, 2.0), super::SaveOutcome::Saved));
    assert_eq!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1500),
        "the window saves the take after the refused synthetic exit"
    );
}

/// Saving a take into its own presentation while the user is typing in another one keeps that
/// document's open text-edit boundary: Cancel Text still restores the text they typed over.
#[test]
fn save_take_preserves_another_documents_text_edit_session() {
    let mut session = deckcraft_engine::Session::new();
    session.execute("file.new", &json!({})).unwrap();
    let doc_a = session.active().unwrap().uid;
    let slide_a = session.active().unwrap().doc.slides[0].id;
    let doc_a_doc = session.active().unwrap().doc.clone();
    session.execute("file.new", &json!({})).unwrap();
    session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    let doc_b = session.active().unwrap().uid;
    let shape =
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 200, 80], "text": "orig"})).unwrap()["id"].as_u64().unwrap();
    let text = |session: &deckcraft_engine::Session| {
        session
            .active()
            .unwrap()
            .shape(deckcraft_model::ShapeId(u32::try_from(shape).unwrap()))
            .and_then(|sh| sh.text.as_ref())
            .map(|t| t.paragraphs.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default()
    };
    session.execute("text.edit", &json!({"id": shape})).unwrap();
    session.execute("text.selectAll", &json!({})).unwrap();
    session.execute("text.insert", &json!({"text": "changed"})).unwrap();
    let mut show = Show::new(&doc_a_doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.record_view.captured = true;
    show.doc_uid = Some(doc_a);
    show.slide = Some(recorded_slide(&doc_a_doc, slide_a));
    show.timings.push((recorded_slide(&doc_a_doc, slide_a), 2.0));
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    assert_eq!(app.session.active().unwrap().uid, doc_b, "the user is editing document B");
    super::ui::finish(&mut app, show, 2.0, false);
    assert!(app.show.is_none(), "the show closed");
    assert_eq!(app.session.active().unwrap().uid, doc_b, "the user stays in their document");
    assert_eq!(text(&app.session), "changed", "the typed text stays until Cancel Text");
    app.session.finish_text_edit_session(true).unwrap();
    assert_eq!(text(&app.session), "orig", "Cancel Text still restores the text the user was editing");
    let a = app.session.documents().iter().find(|d| d.uid == doc_a).unwrap();
    assert_eq!(a.doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(2_000), "the take's timing landed in its own document");
}

/// A rejected take stays in the show so ending it again can save it; a successful retry consumes
/// it and reports the microphone failure history that a retry had cleared from the device error.
#[test]
fn a_rejected_take_is_kept_for_a_retry() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.timings.push((recorded_slide(&doc, slide), 1.5));
    show.recorded.push(super::RecordedStroke {
        slide: recorded_slide(&doc, slide),
        visit: 0,
        points: vec![(f64::NAN, 1.0), (2.0, 3.0)],
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(255, 0, 0),
        width: 2.0,
        at_ms: 0,
    });
    let problem = match super::save_take(&mut app, &mut show, 2.0) {
        super::SaveOutcome::Retry(problem) => problem,
        _ => panic!("the bad stroke rejects the take"),
    };
    assert!(problem.contains("could not be saved") && problem.contains("retry"), "{problem}");
    assert!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms).is_none(),
        "a rejected save rolls back the parts its batch applied (the timing)"
    );
    assert!(show.record_view.captured, "the take is still marked for saving");
    assert!(show.record_view.awaiting_retry, "the rejected take awaits retry instead of ordinary Idle");
    assert!(show.record, "the show stays a recording");
    assert_eq!(show.recorded.len(), 1, "the recorded strokes are kept");
    assert_eq!(show.timings.len(), 1, "the timings are kept");
    assert!(!show.capturing, "the capture has ended while waiting for a retry");
    assert!(app.status.as_ref().is_some_and(|(m, _)| m.contains("could not be saved")), "{:?}", app.status);

    // The cause is corrected; the take's history now has a cleared current device error but the
    // remembered take failure, and the retry saves everything.
    show.note_mic_failure("the device was unplugged".into());
    show.mic_error = None;
    show.recorded[0].points = vec![(1.0, 1.0), (2.0, 2.0)];
    assert!(matches!(super::save_take(&mut app, &mut show, 2.0), super::SaveOutcome::Saved), "the retry saves the take");
    assert!(!show.record_view.captured && !show.record && !show.record_view.awaiting_retry, "the saved take is consumed");
    assert!(show.recorded.is_empty() && show.timings.is_empty());
    let doc = app.session.active().unwrap().doc.clone();
    let ink: Vec<_> = doc.slides[0]
        .shapes
        .iter()
        .filter(|sh| deckcraft_engine::cmd::is_recorded_ink(sh))
        .filter_map(|sh| match &sh.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => Some(strokes.len()),
            _ => None,
        })
        .collect();
    assert_eq!(ink, vec![1], "the retried stroke is saved once");
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(1_500));
    let status = app.status.as_ref().map(|(m, _)| m.clone()).unwrap_or_default();
    assert!(status.contains("Recording saved") && status.contains("microphone stopped: the device was unplugged"), "{status}");
}

/// A deck reorder during a take is refused: the take records against the slide's identity,
/// while the canvas reads the playback index, so a reorder would send the ink and narration
/// of one slide to another (thread `show.rs:1058`).
#[test]
fn a_slide_move_during_a_take_is_refused() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let first = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, first));
    app.show = Some(show);
    let err = app.run("slide.move", json!({"from": 0, "to": 1})).unwrap_err();
    assert!(err.contains("before moving slides"), "{err}");
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[0].id, first, "the order is unchanged");
}

/// Capture is bound to slide identity, not index: a slide moved during the show gets its own
/// timing after the save resolves the identity against the current order.
#[test]
fn a_take_targets_the_slide_it_recorded_after_a_slide_move() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let recorded = doc.slides[0].id;
    let other = doc.slides[1].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, recorded));
    show.slide_start = 0.0;
    show.timings.push((recorded_slide(&doc, recorded), 3.0));
    app.session.execute("slide.move", &json!({"from": 0, "to": 1})).unwrap();
    let moved_to = app.session.active().unwrap().doc.slide_index(recorded).unwrap();
    assert_eq!(moved_to, 1, "the recorded slide is now second");
    assert!(matches!(super::save_take(&mut app, &mut show, 4.0), super::SaveOutcome::Saved));
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[moved_to].id, recorded);
    assert_eq!(doc.slides[moved_to].transition.as_ref().and_then(|t| t.advance_after_ms), Some(3_000), "the timing follows its slide");
    assert_eq!(doc.slides[0].id, other);
    assert_eq!(doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), None, "the other slide gets no timing");
}

/// Rejecting a take because its destination document closed still stops the microphone.
#[test]
fn a_closed_destination_stops_the_microphone() {
    let session = deckcraft_engine::Session::with_new();
    let (mic, stopped) = TestMic::new(8_000, vec![0.25; 100]);
    let mut app = crate::test_harness::test_app(session, Services { mic: Some(Box::new(mic)), ..Default::default() });
    app.session.set_ui_caller(true);
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = Some(999_999);
    show.record = true;
    show.record_view.captured = true;
    show.mic_tried = true;
    show.mic_ok = true;
    assert!(matches!(super::save_take(&mut app, &mut show, 1.0), super::SaveOutcome::Failed(_)), "a closed destination consumes the take");
    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst), "the microphone was stopped");
    assert!(!show.mic_ok && !show.record_view.captured && !show.record);
}

/// A slide deleted during the take is reported before its material is consumed, and the take
/// stays in the show so restoring the slide and ending again can save it.
#[test]
fn a_deleted_slide_is_reported_before_the_take_is_consumed() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let gone = doc.slides[1].id;
    let mut show = Show::new(&doc, 1, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, gone));
    show.timings.push((recorded_slide(&doc, gone), 2.0));
    app.session.execute("slide.delete", &json!({"index": 1})).unwrap();
    let problem = match super::save_take(&mut app, &mut show, 2.0) {
        super::SaveOutcome::Retry(problem) => problem,
        _ => panic!("a deleted slide rejects the save"),
    };
    assert!(problem.contains("no longer in the presentation"), "{problem}");
    assert!(show.record_view.captured && show.record, "the take stays for a retry");
    assert_eq!(show.timings.len(), 1, "the timing is kept for the missing slide");
    assert!(show.record_view.awaiting_retry);
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(super::save_take(&mut app, &mut show, 2.0), super::SaveOutcome::Saved), "restoring the slide lets the retry save");
}

/// A slide replaced by another one that reuses its id is reported before the take is consumed,
/// so its material is not written into the replacement.
#[test]
fn a_replaced_slide_with_the_same_id_is_reported_before_the_take_is_consumed() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.timings.push((recorded_slide(&doc, slide), 2.0));
    {
        let st = app.session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        doc.slides[0] = Arc::new(deckcraft_model::Slide { id: slide, ..Default::default() });
    }
    let problem = match super::save_take(&mut app, &mut show, 3.0) {
        super::SaveOutcome::Retry(problem) => problem,
        _ => panic!("a replaced slide rejects the save"),
    };
    assert!(problem.contains("replaced"), "{problem}");
    assert!(show.record_view.awaiting_retry, "the take is kept for a retry");
    assert!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms).is_none(),
        "the replacement slide did not receive the old take's timing"
    );
}

/// A rehearsal refused by a missing slide keeps the timing it sampled on the first end; restoring
/// the slide and retrying writes that frozen timing instead of sampling the clock again.
#[test]
fn a_retried_rehearsal_keeps_its_frozen_timings() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let second = doc.slides[1].id;
    let mut show = Show::new(&doc, 1, false, false);
    show.doc_uid = Some(uid);
    show.rehearse = true;
    show.slide = Some(recorded_slide(&doc, second));
    show.slide_start = 0.0;
    app.session.execute("slide.delete", &json!({"index": 1})).unwrap();
    assert!(matches!(super::save_take(&mut app, &mut show, 5.0), super::SaveOutcome::Retry(_)));
    assert_eq!(show.timings, vec![(recorded_slide(&doc, second), 5.0)], "the first end samples the timing once");
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(super::save_take(&mut app, &mut show, 15.0), super::SaveOutcome::Saved), "the retry saves after restoring the slide");
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(doc.slides[1].transition.as_ref().and_then(|t| t.advance_after_ms), Some(5_000), "the frozen timing is written");
    assert!(show.timings.is_empty(), "the saved take is consumed");
}

/// `show.start` validates its destination before finalizing the open take: an invalid from or
/// custom show leaves the recording running and writes nothing.
#[test]
fn an_invalid_show_start_keeps_the_recording_take_running() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    app.start_show(0, false);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    {
        let show = app.show.as_mut().unwrap();
        show.begin_recording(0.0);
        show.doc_uid = Some(uid);
        show.record = true;
        show.record_view.captured = true;
        show.slide = Some(recorded_slide(&doc, slide));
        show.timings.push((recorded_slide(&doc, slide), 2.0));
    }
    assert!(app.run("show.start", json!({"from": -1})).is_err());
    {
        let show = app.show.as_ref().expect("the take's show stays open");
        assert!(show.record && show.capturing && show.record_view.captured, "the take was not finalized");
        assert_eq!(show.timings.len(), 1, "its buffers are kept");
    }
    assert_eq!(app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), None, "nothing was written");
    assert!(app.run("show.start", json!({"custom": "Missing"})).is_err());
    assert!(app.show.as_ref().is_some_and(|s| s.record && s.capturing && s.record_view.captured), "an invalid custom show leaves the take open");
}

/// Starting playback never finalizes an open take: the new show is refused and the take's
/// buffers and presenter link stay untouched.
#[test]
fn a_replacement_start_does_not_finalize_an_open_take() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    app.session.set_ui_caller(true);
    app.start_show(0, false);
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    {
        let show = app.show.as_mut().unwrap();
        show.begin_recording(0.0);
        show.doc_uid = Some(app.session.active().unwrap().uid);
        show.record = true;
        show.record_view.captured = true;
        show.slide = Some(recorded_slide(&doc, slide));
        show.timings.push((recorded_slide(&doc, slide), 1.0));
    }
    app.start_show(0, false);
    assert!(app.status.as_ref().is_some_and(|(m, _)| m.contains("End the current show")), "the refusal is reported: {:?}", app.status);
    let show = app.show.as_ref().expect("the open take's show stays");
    assert!(show.record && show.record_view.captured, "the take stays owned by its show");
    assert_eq!(show.timings, vec![(recorded_slide(&doc, slide), 1.0)], "the take's buffers are untouched");
    assert!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms).is_none(),
        "starting playback did not commit the take to the deck"
    );
}

/// A show stays bound to its own deck while capturing: switching the active tab to another
/// presentation and navigating records the show's slide, not the active deck's slide.
#[test]
fn a_show_keeps_capturing_its_own_deck_after_a_tab_switch() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let a_first = session.active().unwrap().doc.slides[0].id;
    session.execute("file.new", &json!({})).unwrap();
    let b_index = session.active_index().unwrap();
    session.set_active(0);
    let mut h =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(0.05), |_| {});
    h.state_mut().ui.presenter_view = false;
    h.run_steps(2);
    h.state_mut().start_show(0, false);
    h.run_steps(2);
    {
        let show = h.state_mut().show.as_mut().expect("show started");
        show.begin_recording(0.0);
        show.record = true;
        show.record_view.captured = true;
    }
    h.state_mut().session.set_active(b_index);
    h.run_steps(2);
    h.get_by_label("Next slide").click();
    h.run_steps(2);
    let show = h.state().show.as_ref().expect("the show stays on its own deck");
    assert_eq!(show.state.slide, 1, "navigation uses the show's two-slide deck, not the active single-slide deck");
    assert_eq!(show.timings.first().map(|(id, _)| id.id), Some(a_first), "the timing belongs to the show's slide");
    assert_eq!(h.state().session.active_index(), Some(b_index), "the user's active tab is not changed");
}

/// A pen stroke drawn on the Record canvas is captured with its tool and saved on Stop.
#[test]
fn a_pen_drag_is_recorded_and_saved() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, doc.slides[0].id));
    show.set_ink_mode(super::InkMode::Pen);
    let stroke = [craft::behavior::kurbo::Point::new(10.0, 10.0), craft::behavior::kurbo::Point::new(80.0, 60.0)];
    show.record_ink(&doc, &stroke, 1.0);
    assert_eq!(show.ink_strokes.len(), 1, "the completed stroke enters the save buffer");
    assert!(show.ink_strokes[0].in_take && show.ink_strokes[0].mode == super::InkMode::Pen);
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    show.doc_uid = Some(app.session.active().unwrap().uid);
    show.record_view.captured = true;
    show.record_view.status = super::record::RecordStatus::Recording;
    assert!(matches!(super::save_take(&mut app, &mut show, 2.0), super::SaveOutcome::Saved));
    let saved = app.session.active().unwrap().doc.slides[0].shapes.iter().any(deckcraft_engine::cmd::is_recorded_ink);
    assert!(saved, "the recorded pen stroke is saved");
}

/// The ink of a superseded visit is replaced, not duplicated: a slide visited twice keeps the
/// strokes of the last visit only, so the saved ink layer matches the saved timing (thread
/// `show.rs:1371`).
#[test]
fn a_later_visit_replaces_the_ink_of_an_earlier_one() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.record_view.status = super::record::RecordStatus::Recording;
    show.set_ink_mode(super::InkMode::Pen);
    show.apply(ShowAction::Slide(0), &doc, 0.0);
    show.record_ink(&doc, &[craft::behavior::kurbo::Point::new(10.0, 10.0), craft::behavior::kurbo::Point::new(80.0, 60.0)], 1.0);
    show.apply(ShowAction::Slide(1), &doc, 2.0);
    show.apply(ShowAction::Slide(0), &doc, 3.0);
    show.record_ink(&doc, &[craft::behavior::kurbo::Point::new(30.0, 30.0), craft::behavior::kurbo::Point::new(90.0, 70.0)], 4.0);
    assert!(matches!(super::save_take(&mut app, &mut show, 5.0), super::SaveOutcome::Saved));
    let doc = app.session.active().unwrap().doc.clone();
    let strokes: Vec<usize> = doc.slides[0]
        .shapes
        .iter()
        .filter_map(|sh| match &sh.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => Some(strokes.len()),
            _ => None,
        })
        .collect();
    assert_eq!(strokes, vec![1], "the ink layer holds the last visit's stroke only");
    let first_point = doc.slides[0]
        .shapes
        .iter()
        .filter_map(|sh| match &sh.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => strokes.first().and_then(|s| s.points.first()).map(|p| p.0),
            _ => None,
        })
        .next()
        .expect("the saved stroke");
    assert!((first_point - 30.0).abs() < 1e-6, "the saved stroke is the later visit's: {first_point}");
}

/// The Morph ink filter walks group children, not only top-level ink shapes.
#[test]
fn morph_ink_filter_walks_group_children() {
    let stroke = deckcraft_model::InkStroke {
        points: vec![(0.0, 0.0, 0.5), (1.0, 1.0, 0.5)],
        color: deckcraft_model::Rgba::rgb(0, 0, 0),
        width: 2.0,
        highlighter: false,
        at_ms: Some(5_000),
    };
    let mut shape = deckcraft_model::Shape {
        id: ShapeId(1),
        kind: deckcraft_model::ShapeKind::Group {
            children: vec![deckcraft_model::Shape {
                id: ShapeId(2),
                kind: deckcraft_model::ShapeKind::Ink { strokes: vec![stroke] },
                ..Default::default()
            }],
            child: deckcraft_model::Xfrm::default(),
        },
        ..Default::default()
    };
    super::frames::filter_ink_recursive(&mut shape, Some(0));
    let deckcraft_model::ShapeKind::Group { children, .. } = &shape.kind else { panic!("group") };
    let deckcraft_model::ShapeKind::Ink { strokes } = &children[0].kind else { panic!("ink") };
    assert!(strokes.is_empty(), "a future stroke inside a group is hidden by the side cutoff");
}

/// A window close saves an open take before dropping the show or opening the quit guard; the
/// saved take makes the deck dirty and keeps the close held for the dialog.
#[test]
fn a_close_decision_saves_the_open_take_before_the_quit_guard() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    app.session.set_ui_caller(true);
    app.start_show(0, false);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    {
        let show = app.show.as_mut().unwrap();
        show.begin_recording(0.0);
        show.doc_uid = Some(uid);
        show.record = true;
        show.record_view.captured = true;
        show.slide = Some(recorded_slide(&doc, slide));
        show.timings.push((recorded_slide(&doc, slide), 2.0));
    }
    assert!(matches!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold), "the dirty saved deck holds for the dialog");
    assert!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms).is_some_and(|ms| ms == 2_000),
        "the take was saved before the close guard"
    );
}

/// A retryable close save keeps the show and holds the close until the take is saved or discarded.
#[test]
fn a_rejected_close_save_keeps_the_show_for_a_retry() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    app.session.set_ui_caller(true);
    app.start_show(0, false);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    {
        let show = app.show.as_mut().unwrap();
        show.begin_recording(0.0);
        show.doc_uid = Some(uid);
        show.record = true;
        show.record_view.captured = true;
        show.slide = Some(recorded_slide(&doc, slide));
        show.recorded.push(super::RecordedStroke {
            slide: recorded_slide(&doc, slide),
            visit: 0,
            points: vec![(f64::NAN, 1.0)],
            mode: super::InkMode::Pen,
            color: deckcraft_color::Rgba::BLACK,
            width: 2.0,
            at_ms: 0,
        });
    }
    assert!(matches!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold));
    let show = app.show.as_ref().expect("the refused take's show stays");
    assert!(show.record_view.awaiting_retry, "the take stays retained for retry");
    // The user restores the bad stroke and requests close again: the fresh request retries.
    {
        let show = app.show.as_mut().unwrap();
        show.recorded[0].points = vec![(1.0, 1.0), (2.0, 2.0)];
        app.close_take_refused = false;
    }
    assert!(matches!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold), "the saved deck holds for the quit dialog");
    assert!(app.show.is_none(), "the retried close saved and dropped the show");
    assert!(
        app.session.active().unwrap().doc.slides[0].shapes.iter().any(deckcraft_engine::cmd::is_recorded_ink),
        "the retried save committed the take"
    );
}

/// Even a rejected take is never replaced or re-saved by a playback start: the open show and its
/// buffers stay exactly as they were, for an explicit end/retry or discard.
#[test]
fn starting_another_show_never_finalizes_an_open_take() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    app.start_show(0, false);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let show = app.show.as_mut().unwrap();
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.recorded.push(super::RecordedStroke {
        slide: recorded_slide(&doc, slide),
        visit: 0,
        points: vec![(f64::NAN, 1.0)],
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::BLACK,
        width: 2.0,
        at_ms: 0,
    });
    app.start_show(0, false);
    assert!(app.status.as_ref().is_some_and(|(m, _)| m.contains("End the current show")), "the playback start is refused: {:?}", app.status);
    let show = app.show.as_ref().unwrap();
    assert!(show.record && show.record_view.captured, "the open take stays in its show");
    assert_eq!(show.recorded.len(), 1, "its buffers are untouched");
    assert!(
        app.session.active().unwrap().doc.slides[0].shapes.iter().all(|sh| !deckcraft_engine::cmd::is_recorded_ink(sh)),
        "nothing was written to the deck by the refused playback start"
    );
}

/// A capped microphone buffer's real duration aligns its retained samples at the slide start
/// instead of inferring a 601 s offset that consumes the narration budget and drops the speech.
#[test]
fn a_capped_microphone_buffer_keeps_its_real_slide_offset() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let rate = 8_000u32;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.slide_visit = 1;
    show.mic_ok = true;
    show.slide_start = 0.0;
    struct CappedMic {
        rate: u32,
        samples: Vec<f32>,
        span: f64,
    }
    impl deckcraft_media::MicIn for CappedMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (self.rate, std::mem::take(&mut self.samples))
        }
        fn dropped(&self) -> bool {
            true
        }
        fn buffered_seconds(&self) -> Option<f64> {
            Some(self.span)
        }
        fn stop(&mut self) {}
    }
    // One untimed slide for 1201 s: the device kept the first 600 s and dropped the tail.
    let retained = vec![0.25f32; rate as usize * 600];
    let mut mic = CappedMic { rate, samples: retained, span: 1201.0 };
    super::take_narration(Some(&mut mic), &mut show, 1201.0);
    let entry = &show.narration[0];
    assert_eq!(entry.samples.len(), rate as usize * 600, "no 601 s leading silence consumes the budget");
    assert!(entry.samples.iter().all(|s| *s == 0.25), "the retained speech stays at the slide start");
    assert!(show.narration_cut, "dropping the capped tail is reported");
    assert!(super::narration_wav(entry).is_some(), "the retained speech still saves as narration");
}

/// A new visit to a slide supersedes its earlier pending narration even when the new visit has
/// no microphone samples; the deck receives no stale narration timed for the later visit.
#[test]
fn a_new_visit_without_samples_supersedes_the_earlier_pending_narration() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let first = doc.slides[0].id;
    let second = doc.slides[1].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, first));
    show.slide_visit = 1;
    let mut entry = super::NarrationTake::new(recorded_slide(&doc, first), 1, 8_000);
    let mut cut = false;
    super::push_narration(&mut entry, 0, vec![0.25f32; 8_000], &mut cut);
    show.narration.push(entry);
    let mut mic: super::MicSlot = None;
    let to_second = show.state.goto(&doc, 1);
    assert!(show.apply_with_mic(to_second, &doc, 1.0, &mut mic));
    let to_first = show.state.goto(&doc, 0);
    assert!(show.apply_with_mic(to_first, &doc, 3.0, &mut mic));
    show.slide_start = 3.0;
    assert!(show.narration.iter().all(|n| n.slide.id != first), "the earlier visit's pending narration is gone");
    assert_eq!(show.timings.iter().map(|(id, _)| id.id).collect::<Vec<_>>(), vec![first, second], "timings stay bound to their slides");
    assert!(matches!(super::save_take(&mut app, &mut show, 5.0), super::SaveOutcome::Saved));
    let doc = app.session.active().unwrap().doc.clone();
    assert!(
        !doc.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, deckcraft_model::ShapeKind::Media(c) if c.narration)),
        "no stale narration is written"
    );
}

/// Pausing on a slide, visiting another and returning to the same slide before resuming is a new
/// visit: resume resets the slide clock and supersedes the paused visit's pending narration.
#[test]
fn returning_to_the_same_slide_during_a_pause_counts_as_a_new_visit_on_resume() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let first = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, first));
    show.slide_visit = 1;
    show.slide_start = 0.0;
    let mut entry = super::NarrationTake::new(recorded_slide(&doc, first), 1, 8_000);
    let mut cut = false;
    super::push_narration(&mut entry, 0, vec![0.25f32; 8_000], &mut cut);
    show.narration.push(entry);
    show.pause_recording(5.0);
    let mut mic: super::MicSlot = None;
    let to_second = show.state.goto(&doc, 1);
    assert!(show.apply_with_mic(to_second, &doc, 6.0, &mut mic));
    let to_first = show.state.goto(&doc, 0);
    assert!(show.apply_with_mic(to_first, &doc, 8.0, &mut mic));
    show.resume_recording(10.0);
    assert!((show.slide_start - 10.0).abs() < 1e-9, "a new visit resets the slide clock even on the same slide index");
    assert!(show.narration.iter().all(|n| n.slide.id != first), "the paused visit's pending narration is superseded");
    show.end_take_timing(12.0);
    let (slide, secs) = *show.timings.last().expect("the resumed visit records a timing");
    assert_eq!(slide.id, first);
    assert!((secs - 2.0).abs() < 1e-9, "the timing is measured from resume, not negative: {secs}");
}

/// Stopping after entering a slide during a pause resets that new slide's origins to the Stop
/// instant instead of shifting them by the whole pause again; an unchanged visit keeps the shift.
#[test]
fn stopping_after_a_paused_slide_change_rebases_the_new_slide_to_stop() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    show.pause_recording(10.0);
    assert!(show.apply(ShowAction::Slide(1), &doc, 12.0));
    show.media_slide = Some(1);
    show.pending_media.push((doc.slides[1].shapes[0].id, 14.0));
    show.stop_recording_at(20.0);
    assert_eq!(show.step_start, 20.0, "the slide entered during pause is rebased to Stop, not shifted twice");
    assert_eq!(show.slide_start, 20.0);
    assert_eq!(show.media_slide, None, "the next dispatch rebuilds the new slide's delayed media");
    assert!(show.pending_media.is_empty(), "the paused slide's stale pending media is discarded");

    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    show.pause_recording(12.0);
    show.pending_media.push((doc.slides[0].shapes[0].id, 14.0));
    show.stop_recording_at(20.0);
    assert!((show.step_start - 18.0).abs() < 1e-9, "an unchanged visit keeps the full-pause shift");
    assert!((show.pending_media[0].1 - 22.0).abs() < 1e-9, "its delayed media shifts by the pause");

    // A slide entered during the pause with a five-second transition has its animation clock
    // delayed by that transition; Stop keeps the delay while rebasing the slide origin.
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 5000})).unwrap();
    let id = s.active().unwrap().doc.slides[1].shapes[0].id;
    s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "withPrevious", "duration": 500})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    show.pause_recording(10.0);
    let action = show.state.next(&doc);
    assert_eq!(action, ShowAction::Slide(1));
    assert!(show.apply(action, &doc, 12.0));
    assert!((show.step_start - 17.0).abs() < 1e-9, "the entry animation waits for the five-second transition");
    show.stop_recording_at(14.0);
    assert!((show.slide_start - 14.0).abs() < 1e-9, "the slide origin rebases to Stop");
    assert!((show.step_start - 19.0).abs() < 1e-9, "the animation clock keeps its five-second delay after rebasing: {}", show.step_start);
    assert!(
        show.trans.as_ref().is_some_and(|trans| (trans.start - 14.0).abs() < 1e-9 && (trans.start + trans.dur - 19.0).abs() < 1e-9),
        "the rebased transition stays aligned with the animation clock"
    );

    let mut skipped = Show::new(&doc, 0, false, false);
    skipped.begin_recording(10.0);
    skipped.pause_recording(10.0);
    let action = skipped.state.next(&doc);
    assert_eq!(action, ShowAction::Slide(1));
    assert!(skipped.apply(action, &doc, 12.0));
    assert!((skipped.step_start - 17.0).abs() < 1e-9);
    assert!(skipped.finish_transition(13.0), "Next skips the playing transition");
    assert!(skipped.trans.is_none());
    skipped.stop_recording_at(14.0);
    assert!((skipped.step_start - 14.0).abs() < 1e-9, "a skipped transition no longer delays the animation: {}", skipped.step_start);
}

/// Transition scheduling origins and initialized render clocks stay aligned across pause
/// resume/stop, preserving held progress instead of jumping when wall time resumes.
#[test]
fn transition_clocks_rebase_with_held_progress_across_pause_resume_and_stop() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 5000})).unwrap();
    let id = s.active().unwrap().doc.slides[1].shapes[0].id;
    s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "withPrevious", "duration": 500})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let enter = |show: &mut Show, now: f64| {
        let action = show.state.next(&doc);
        assert_eq!(action, ShowAction::Slide(1));
        assert!(show.apply(action, &doc, now));
    };
    let prime = |show: &mut Show, playback: f64| {
        let trans = show.trans.as_mut().expect("transition");
        assert_eq!(trans.progress(playback), 0.0, "the first render primes the transition");
        assert_eq!(trans.progress(playback), 0.0, "the next render starts its clock at held playback");
    };

    // Unchanged visit Resume: paused at 12 after 2 s of a 5 s transition; resume at 20 keeps 40%.
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    enter(&mut show, 10.0);
    prime(&mut show, 10.0);
    show.pause_recording(12.0);
    show.resume_recording(20.0);
    assert!((show.slide_start - 18.0).abs() < 1e-9);
    assert!((show.step_start - 23.0).abs() < 1e-9);
    let trans = show.trans.as_mut().expect("transition");
    assert!((trans.start - 18.0).abs() < 1e-9);
    assert!(trans.clock.is_some_and(|clock| (clock - 18.0).abs() < 1e-9));
    assert!((trans.progress(20.0) - 0.4).abs() < 1e-9, "Resume preserves the held 40% progress");

    // Unchanged visit Stop: paused at 12, stopped at 20 keeps 40% and keeps step_start aligned.
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    enter(&mut show, 10.0);
    prime(&mut show, 10.0);
    show.pause_recording(12.0);
    show.stop_recording_at(20.0);
    assert!((show.slide_start - 18.0).abs() < 1e-9);
    assert!((show.step_start - 23.0).abs() < 1e-9);
    let trans = show.trans.as_mut().expect("transition");
    assert!((trans.start - 18.0).abs() < 1e-9);
    assert!(trans.clock.is_some_and(|clock| (clock - 18.0).abs() < 1e-9));
    assert!((trans.progress(20.0) - 0.4).abs() < 1e-9);

    // Moved-slide Resume: pause at 12, enter B at 14, resume at 20 with the held transition at 0%.
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    show.pause_recording(12.0);
    enter(&mut show, 14.0);
    prime(&mut show, 12.0);
    show.resume_recording(20.0);
    assert!((show.slide_start - 20.0).abs() < 1e-9);
    assert!((show.step_start - 25.0).abs() < 1e-9);
    let trans = show.trans.as_mut().expect("transition");
    assert!((trans.start - 20.0).abs() < 1e-9);
    assert!(trans.clock.is_some_and(|clock| (clock - 20.0).abs() < 1e-9));
    assert_eq!(trans.progress(20.0), 0.0, "the held transition resumes at its preserved progress");

    // Moved-slide Stop: wall time went to 20 while held at 10; the transition must not look
    // finished just because paused wall time passed.
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    show.pause_recording(10.0);
    enter(&mut show, 12.0);
    prime(&mut show, 10.0);
    show.stop_recording_at(20.0);
    assert!((show.slide_start - 20.0).abs() < 1e-9);
    assert!((show.step_start - 25.0).abs() < 1e-9);
    let trans = show.trans.as_mut().expect("the held transition survives Stop");
    assert!((trans.start - 20.0).abs() < 1e-9);
    assert!(trans.clock.is_some_and(|clock| (clock - 20.0).abs() < 1e-9));
    assert_eq!(trans.progress(20.0), 0.0);

    // Slow render: clock starts at 12 after scheduling start 10. Paused at 15.5 the visible
    // transition is 70% complete (clock 12, dur 5), not finished at start + dur = 15.
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    enter(&mut show, 10.0);
    let trans = show.trans.as_mut().expect("transition");
    assert_eq!(trans.progress(10.0), 0.0, "the first render primes the transition");
    assert_eq!(trans.progress(12.0), 0.0, "the slow render starts the clock at 12");
    show.pause_recording(15.5);
    show.resume_recording(20.0);
    let trans = show.trans.as_mut().expect("the unfinished transition survives Resume");
    assert!((trans.start - 14.5).abs() < 1e-9);
    assert!(trans.clock.is_some_and(|clock| (clock - 16.5).abs() < 1e-9));
    assert!((trans.progress(20.0) - 0.7).abs() < 1e-9, "the delayed render clock preserves 70% progress");
}

/// Visible transition progress updates the delayed entry animation when the render clock starts,
/// clears the transition once rendered duration completes, and Next uses the same clock.
#[test]
fn visible_transition_progress_syncs_animation_and_uses_the_render_clock() {
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 5000})).unwrap();
    let id = s.active().unwrap().doc.slides[1].shapes[0].id;
    s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id.0], "start": "withPrevious", "duration": 500})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let enter = |show: &mut Show, now: f64| {
        let action = show.state.next(&doc);
        assert_eq!(action, ShowAction::Slide(1));
        assert!(show.apply(action, &doc, now));
    };
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    enter(&mut show, 10.0);
    assert!((show.step_start - 15.0).abs() < 1e-9);
    assert_eq!(show.advance_transition_frame(10.0), Some(0.0), "first visible frame primes the transition");
    assert_eq!(show.advance_transition_frame(12.0), Some(0.0), "slow render starts the clock at 12");
    assert!((show.step_start - 17.0).abs() < 1e-9, "entry animation starts at the rendered transition end");
    assert!(show.transition_active(15.5), "rendered clock keeps the transition active past start + dur");
    assert!(show.finish_transition(15.5), "Next uses the rendered clock activity check");
    assert!(show.trans.is_none());

    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(10.0);
    enter(&mut show, 10.0);
    assert_eq!(show.advance_transition_frame(10.0), Some(0.0));
    assert_eq!(show.advance_transition_frame(12.0), Some(0.0));
    assert_eq!(show.advance_transition_frame(17.0), None, "rendered duration completed");
    assert!(show.trans.is_none(), "the completed transition is not retained");

    let mut show = Show::new(&doc, 0, false, false);
    show.started = true;
    assert!(show.apply(ShowAction::Slide(1), &doc, 10.0));
    let trans = show.trans.as_mut().expect("transition");
    assert_eq!(trans.progress(10.0), 0.0);
    assert_eq!(trans.progress(12.0), 0.0, "the render clock is 12");
    let mut mic: super::MicSlot = None;
    assert!(show.advance_hidden(&doc, 15.5, &mut mic));
    assert!(show.trans.is_some(), "hidden logic keeps a transition active until its rendered clock ends");
    show.advance_hidden(&doc, 17.0, &mut mic);
    assert!(show.trans.is_none(), "hidden logic expires a transition on its rendered clock");
}

/// A pen drag still held when the slide changes is flushed into the take for the outgoing slide
/// before live ink is cleared.
#[test]
fn leaving_a_slide_flushes_the_active_captured_stroke() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let first = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, first));
    show.set_ink_mode(super::InkMode::Pen);
    show.strokes.push(super::LiveStroke {
        points: vec![Point::new(10.0, 10.0), Point::new(20.0, 20.0), Point::new(30.0, 30.0)],
        in_take: vec![true, true, true],
        at_ms: vec![100, 200, 300],
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::BLACK,
        width: 2.0,
    });
    assert!(show.apply(super::ShowAction::Slide(1), &doc, 1.0));
    assert!(show.strokes.is_empty(), "the slide change clears live ink");
    assert_eq!(show.recorded.len(), 1, "the active captured stroke joined the take before the clear");
    assert_eq!(show.recorded[0].slide.id, first, "the stroke belongs to the slide it was drawn on");
    assert_eq!(show.recorded[0].points.len(), 3);
}

/// A pen drag still held when the show saves is part of the take, and a later release cannot
/// record the same points a second time.
#[test]
fn saving_before_release_keeps_the_active_stroke_once() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.set_ink_mode(super::InkMode::Pen);
    show.strokes.push(super::LiveStroke {
        points: vec![Point::new(10.0, 10.0), Point::new(20.0, 20.0)],
        in_take: vec![true, true],
        at_ms: vec![100, 200],
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::BLACK,
        width: 2.0,
    });
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    show.doc_uid = Some(app.session.active().unwrap().uid);
    show.record_view.status = super::record::RecordStatus::Recording;
    assert!(matches!(super::save_take(&mut app, &mut show, 2.0), super::SaveOutcome::Saved));
    let saved = app.session.active().unwrap().doc.slides[0].shapes.iter().any(deckcraft_engine::cmd::is_recorded_ink);
    assert!(saved, "the stroke held at save time is recorded on the slide");
    let stroke = show.strokes[0].clone();
    assert_eq!(stroke.recorded, 2, "the flush consumed the held points");
    let before = show.ink_strokes.len();
    show.record_live_stroke(&doc, &stroke, 2.1);
    assert_eq!(show.ink_strokes.len(), before, "a later release cannot save the flushed points twice");
}

/// A Morph between two slides with the same named ink shape filters each side's reveal state
/// before pairing, so the departing slide's visible stroke does not vanish at the start.
#[test]
fn morph_keeps_each_slides_ink_reveal_state() {
    use deckcraft_model::{ShapeId, ShapeKind};
    let mut s = deckcraft_engine::Session::with_new();
    s.execute("ink.stroke", &serde_json::json!({"index": 0, "points": [[10.0, 10.0], [20.0, 20.0]], "at": 5000})).unwrap();
    let doc_arc = s.active().unwrap().doc.clone();
    let mut doc = (*doc_arc).clone();
    let mut other = (*doc.slides[0]).clone();
    other.id = deckcraft_model::SlideId(9999);
    for (i, shape) in other.shapes.iter_mut().enumerate() {
        shape.id = ShapeId(1000 + i as u32);
        if matches!(shape.kind, ShapeKind::Ink { .. }) {
            shape.name = "Recorded Ink".into();
        }
    }
    for shape in &mut std::sync::Arc::make_mut(&mut doc.slides[0]).shapes {
        if matches!(shape.kind, ShapeKind::Ink { .. }) {
            shape.name = "Recorded Ink".into();
        }
    }
    doc.slides.push(std::sync::Arc::new(other));
    let (a, b) = (&doc.slides[0], &doc.slides[1]);
    let frame = super::frames::morph_frame_filtered(&doc, a, b, 0.0, Some(5000), Some(0), &|_| false);
    let ink = |from_old: bool| -> Vec<usize> {
        frame
            .shapes
            .iter()
            .filter(|(sh, old)| *old == from_old && matches!(sh.kind, ShapeKind::Ink { .. }))
            .map(|(sh, _)| match &sh.kind {
                ShapeKind::Ink { strokes } => strokes.len(),
                _ => 0,
            })
            .collect()
    };
    assert_eq!(ink(true), vec![1], "the departing slide keeps its already-revealed stroke");
    assert_eq!(ink(false), vec![0], "the arriving slide's cutoff hides its not-yet-due stroke");
}

/// A captured ink run uses the timestamp of its points when collected, not the time the pen is
/// released after a pause.
#[test]
fn captured_ink_keeps_its_collection_time_across_a_pause() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.set_ink_mode(super::InkMode::Pen);
    let stroke = super::LiveStroke {
        points: vec![Point::new(10.0, 10.0), Point::new(20.0, 20.0), Point::new(30.0, 30.0)],
        in_take: vec![true, true, false],
        at_ms: vec![100, 200, 5_000],
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::BLACK,
        width: 2.0,
    };
    show.record_live_stroke(&doc, &stroke, 5.0);
    assert_eq!(show.ink_strokes.len(), 1);
    assert_eq!(show.ink_strokes[0].at_ms, Some(100), "the captured run keeps its first point's time");
}

/// A stroke captured before Pause and released while paused is stashed and saved even when the
/// take stops from Paused without resuming; points drawn during the pause stay out.
#[test]
fn ink_captured_before_pause_is_saved_when_released_while_paused() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.set_ink_mode(super::InkMode::Pen);
    let stroke = super::LiveStroke {
        points: vec![Point::new(10.0, 10.0), Point::new(20.0, 20.0), Point::new(30.0, 30.0)],
        in_take: vec![true, true, false],
        at_ms: vec![100, 200, 300],
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::BLACK,
        width: 2.0,
    };
    show.record_live_stroke(&doc, &stroke, 1.0);
    show.pause_recording(1.0);
    show.end_recording();
    show.record_view.status = super::record::RecordStatus::Idle;
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    show.doc_uid = Some(app.session.active().unwrap().uid);
    assert!(matches!(super::save_take(&mut app, &mut show, 2.0), super::SaveOutcome::Saved));
    let saved = app.session.active().unwrap().doc.slides[0].shapes.iter().any(deckcraft_engine::cmd::is_recorded_ink);
    assert!(saved, "captured ink is saved when the take stops from Paused");
}

/// A show opened from a deck starts its ink from the deck's pen colour; the Record toolbar can
/// then change it per stroke without recolouring earlier strokes.
#[test]
fn a_show_starts_its_ink_from_the_decks_pen_colour() {
    let session = deckcraft_engine::Session::with_new();
    let mut doc = (*session.active().unwrap().doc).clone();
    let blue = deckcraft_color::Rgba::rgb(0, 0, 255);
    doc.show.pen_color = blue;
    let show = Show::new(&doc, 0, false, false);
    assert_eq!(show.ink_color(), blue, "the deck's pen colour seeds live ink");
}

/// Each live ink stroke keeps the tool, colour and width selected when it began: changing the
/// selection afterwards leaves earlier strokes in their own style, and the saved take matches.
#[test]
fn live_ink_strokes_keep_their_own_style() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.set_ink_mode(super::InkMode::Pen);
    show.set_ink_color(deckcraft_color::Rgba::rgb(255, 0, 0));
    let red = super::LiveStroke {
        points: vec![Point::new(10.0, 10.0), Point::new(20.0, 20.0)],
        in_take: vec![true, true],
        at_ms: vec![100, 200],
        recorded: 0,
        mode: super::InkMode::Pen,
        color: deckcraft_color::Rgba::rgb(255, 0, 0),
        width: 2.0,
    };
    show.record_live_stroke(&doc, &red, 1.0);
    // The user now selects the highlighter in green: the first stroke keeps its own style.
    show.set_ink_mode(super::InkMode::Highlighter);
    show.set_ink_color(deckcraft_color::Rgba::rgb(0, 255, 0));
    let green = super::LiveStroke {
        points: vec![Point::new(30.0, 30.0), Point::new(40.0, 40.0)],
        in_take: vec![true, true],
        at_ms: vec![300, 400],
        recorded: 0,
        mode: super::InkMode::Highlighter,
        color: deckcraft_color::Rgba::rgb(0, 255, 0),
        width: 6.0,
    };
    show.record_live_stroke(&doc, &green, 2.0);
    assert_eq!(show.ink_strokes.len(), 2);
    assert_eq!(show.ink_strokes[0].mode, super::InkMode::Pen);
    assert_eq!(show.ink_strokes[0].color, deckcraft_color::Rgba::rgb(255, 0, 0));
    assert!((show.ink_strokes[0].width - 2.0).abs() < 1e-9);
    assert_eq!(show.ink_strokes[1].mode, super::InkMode::Highlighter);
    assert_eq!(show.ink_strokes[1].color, deckcraft_color::Rgba::rgb(0, 255, 0));
    assert!((show.ink_strokes[1].width - 6.0).abs() < 1e-9);
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    show.doc_uid = Some(app.session.active().unwrap().uid);
    show.record_view.status = super::record::RecordStatus::Recording;
    assert!(matches!(super::save_take(&mut app, &mut show, 2.5), super::SaveOutcome::Saved));
    let doc = app.session.active().unwrap().doc.clone();
    let saved: Vec<_> = doc.slides[0]
        .shapes
        .iter()
        .filter_map(|sh| match &sh.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => Some(strokes.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let pen = saved.iter().find(|st| st.at_ms == Some(100)).expect("the pen stroke is saved");
    let highlighter = saved.iter().find(|st| st.at_ms == Some(300)).expect("the highlighter stroke is saved");
    assert!(
        !pen.highlighter && pen.color == deckcraft_color::Rgba::rgb(255, 0, 0) && (pen.width - 2.0).abs() < 1e-9,
        "the pen stroke keeps its colour and width: {pen:?}"
    );
    assert!(
        highlighter.highlighter && highlighter.color == deckcraft_color::Rgba::rgb(0, 255, 0) && (highlighter.width - 6.0).abs() < 1e-9,
        "the highlighter keeps its tool, colour and width: {highlighter:?}"
    );
}

/// A saved narration reaches the deck through a staged token: the command journal keeps no copy
/// of the WAV bytes.
#[test]
fn saved_narration_is_not_kept_in_the_command_journal() {
    let session = deckcraft_engine::Session::with_new();
    let mut app = crate::test_harness::test_app(session, Services::default());
    app.session.set_ui_caller(true);
    let uid = app.session.active().unwrap().uid;
    let doc = app.session.active().unwrap().doc.clone();
    let slide = doc.slides[0].id;
    let mut show = Show::new(&doc, 0, false, false);
    show.begin_recording(0.0);
    show.doc_uid = Some(uid);
    show.record = true;
    show.record_view.captured = true;
    show.slide = Some(recorded_slide(&doc, slide));
    show.slide_visit = 1;
    let mut entry = super::NarrationTake::new(recorded_slide(&doc, slide), 1, 8_000);
    let mut cut = false;
    super::push_narration(&mut entry, 0, vec![0.25f32; 8_000], &mut cut);
    show.narration.push(entry);
    assert!(matches!(super::save_take(&mut app, &mut show, 1.0), super::SaveOutcome::Saved));
    let doc = app.session.active().unwrap().doc.clone();
    assert!(
        doc.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, deckcraft_model::ShapeKind::Media(c) if c.narration)),
        "the narration clip is saved"
    );
    let blob = serde_json::to_string(&app.session.journal).unwrap();
    assert!(!blob.contains("\"data\""), "the journal holds no base64 narration payload");
    assert!(blob.contains("\"token\""), "the journal keeps only the staged token");
}
