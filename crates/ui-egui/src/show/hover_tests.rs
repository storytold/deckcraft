//! Mouse Over regressions using original model content, not an external presentation.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::test_harness::harness_with;
use crate::{Services, SlideApp};
use deckcraft_model::text::{Action, Hyperlink, Run, RunProps, TextBody};
use deckcraft_model::{Shape, ShapeKind};
use std::sync::Arc;

fn link(action: Action) -> Hyperlink {
    Hyperlink { action, tooltip: String::new(), highlight_click: false, sound: None, stop_sound: false, zoom_return: None }
}

fn shape(id: u32, action: Option<Action>) -> Shape {
    Shape {
        id: ShapeId(id),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 300.0, 150.0)),
        fill: Some(deckcraft_model::style::Fill::solid(deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(40, 120, 190)))),
        hover: action.map(link),
        ..Default::default()
    }
}

fn show_with(shapes: Vec<Shape>, landing: Vec<Shape>) -> egui_kittest::Harness<'static, SlideApp> {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session
        .edit(|doc, _| {
            Arc::make_mut(&mut doc.slides[0]).shapes = shapes;
            Arc::make_mut(&mut doc.slides[1]).shapes = landing;
            doc.show.show_media_controls = true;
            Ok(())
        })
        .unwrap();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(3);
    harness
}

fn move_to(harness: &mut egui_kittest::Harness<'static, SlideApp>, at: Point) {
    let pos = harness.state().show.as_ref().unwrap().view.to_screen(at);
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
}

#[test]
fn ordinary_text_hover_runs_its_owner_or_ancestor_action_but_not_in_blank_space() {
    for ancestor in [false, true] {
        let mut text = shape(730, (!ancestor).then_some(Action::NextSlide));
        text.fill = None;
        text.line = Some(deckcraft_model::style::Line::none());
        text.text = Some(TextBody::from_text("Visible owner text"));
        let target = if ancestor {
            text.xfrm = Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 300.0, 150.0));
            let mut group = shape(731, Some(Action::NextSlide));
            group.kind = ShapeKind::Group { children: vec![text], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 300.0, 150.0) };
            group
        } else {
            text
        };
        let mut harness = show_with(vec![target], vec![]);
        move_to(&mut harness, Point::new(390.0, 240.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "blank text/group space is not entry");
        let doc = &harness.state().session.active().unwrap().doc;
        let placed = deckcraft_render::place_slide(doc, 0);
        let text = &placed.texts[0];
        let line = &text.layout.lines[0];
        let (left, right) = line.spans(0, 1)[0];
        let at = text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0);
        move_to(&mut harness, at);
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "ordinary text activates its owner/ancestor, not just run links");
    }
}

#[test]
fn picture_paint_blocks_lower_hover_actions_and_can_own_an_action() {
    for (actionable, alpha, background) in [
        (false, None, false),
        (true, None, false),
        (false, Some(0.0), false),
        (true, Some(0.0), false),
        (false, Some(0.0), true),
        (true, Some(0.0), true),
    ] {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({})).unwrap();
        session
            .edit(|doc, _| {
                let bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><path fill="#c81414" d="M0 0H2V2H0Z"/></svg>"##;
                let media = doc.add_media("hover.svg", "image/svg+xml", bytes.to_vec()).unwrap();
                let mut picture = shape(733, actionable.then_some(Action::NextSlide));
                if !background {
                    picture.fill = None;
                }
                picture.line = Some(deckcraft_model::style::Line::none());
                picture.kind = ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, alpha, ..Default::default() } };
                Arc::make_mut(&mut doc.slides[0]).shapes = vec![shape(732, Some(Action::NextSlide)), picture];
                Ok(())
            })
            .unwrap();
        let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        harness.state_mut().ui.presenter_view = false;
        harness.state_mut().start_show(0, false);
        harness.run_steps(3);
        move_to(&mut harness, Point::new(200.0, 150.0));
        assert_eq!(
            harness.state().show.as_ref().unwrap().state.slide,
            usize::from(actionable || (alpha == Some(0.0) && !background)),
            "only a painted top picture/background owns the hit; invisible pictures let the lower target receive entry"
        );
    }
}

#[test]
fn generated_markers_and_ligature_tails_own_hover_before_lower_shapes() {
    use deckcraft_model::text::Bullet;

    for kind in ["glyph", "picture", "ligature"] {
        for actionable in [false, true] {
            let mut session = deckcraft_engine::Session::with_new();
            session.execute("slide.new", &json!({})).unwrap();
            session
                .edit(|doc, _| {
                    let mut text = shape(738, actionable.then_some(Action::NextSlide));
                    text.fill = None;
                    text.line = Some(deckcraft_model::style::Line::none());
                    let mut body = TextBody::from_text(if kind == "ligature" { "لا لا" } else { "Marked paragraph" });
                    let para = &mut body.paragraphs[0];
                    para.runs[0].props.size = Some(32.0);
                    if kind == "ligature" {
                        para.runs[0].props.font = Some("DejaVu Sans".into());
                    } else {
                        para.props.margin_left = Some(60.0);
                        para.props.indent = Some(-40.0);
                        para.props.bullet = Some(if kind == "picture" {
                            let bytes = deckcraft_render::Image { width: 1, height: 1, pixels: vec![200, 20, 20, 255] }.to_png();
                            let media = doc.add_media("owner-marker.png", "image/png", bytes).unwrap();
                            Bullet::Picture { media }
                        } else {
                            Bullet::Char { char: "•".into() }
                        });
                    }
                    text.text = Some(body);
                    Arc::make_mut(&mut doc.slides[0]).shapes = vec![shape(739, Some(Action::NextSlide)), text];
                    Ok(())
                })
                .unwrap();
            let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
            harness.state_mut().ui.presenter_view = false;
            harness.state_mut().start_show(0, false);
            harness.run_steps(3);
            let doc = &harness.state().session.active().unwrap().doc;
            let placed = deckcraft_render::place_slide(doc, 0);
            let text = &placed.texts[0];
            let local = if kind == "picture" {
                text.layout.picture_bullets[0].bounds.center()
            } else if kind == "glyph" {
                use craft::behavior::kurbo::Shape as _;
                let run = text.layout.runs.iter().find(|r| r.cells.is_empty()).unwrap();
                let &(gid, x, y) = &run.glyphs[0];
                let center = deckcraft_fonts::FontDb::global().outline(&run.face, gid).bounding_box().center();
                let k = run.size / run.face.upem;
                Point::new(x + center.x * k, y + center.y * k)
            } else {
                let line = &text.layout.lines[0];
                let (left, right) = line.spans(1, 2)[0];
                Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0)
            };
            let at = text.transform * local;
            assert!(placed.shapes[1].contains(at), "{kind}: the fixture enters visible owner text");
            move_to(&mut harness, at);
            assert_eq!(
                harness.state().show.as_ref().unwrap().state.slide,
                usize::from(actionable),
                "{kind}: a non-action owner blocks lower actions too"
            );
        }
    }
}

#[test]
fn same_slide_grid_dismissal_refreshes_live_pointer_occupancy() {
    for leave in [false, true] {
        let mut harness = show_with(vec![shape(734, Some(Action::Url { url: "https://example.org/grid-hover".into() }))], vec![]);
        move_to(&mut harness, Point::new(200.0, 150.0));
        assert_eq!(url_requests(&harness), 1);
        harness.key_press(egui::Key::G);
        harness.run_steps(2);
        assert!(harness.state().show.as_ref().unwrap().grid);
        if leave {
            move_to(&mut harness, Point::new(500.0, 300.0));
        }
        harness.key_press(egui::Key::Escape);
        harness.step();
        assert!(!harness.state().show.as_ref().unwrap().grid);
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0);
        move_to(&mut harness, Point::new(205.0, 152.0));
        assert_eq!(url_requests(&harness), usize::from(leave), "only a genuine exit during the grid permits re-entry");
    }
}

#[test]
fn fullscreen_video_coverage_suppresses_hover_without_forgetting_occupancy() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session
        .edit(|doc, _| {
            let media = doc.add_media("clip.mp4", "video/mp4", include_bytes!("../../../media/tests/fixtures/clip-h264.mp4").to_vec()).unwrap();
            let clip = deckcraft_model::MediaClip { media, video: true, full_screen: true, loop_play: true, volume: 0.0, ..Default::default() };
            let mut video = shape(736, None);
            video.xfrm = Some(deckcraft_geom::Xfrm::new(700.0, 350.0, 100.0, 100.0));
            video.kind = ShapeKind::Media(clip);
            let mut target = shape(735, Some(Action::Url { url: "https://example.org/covered-hover".into() }));
            target.click = Some(link(Action::Url { url: "https://example.org/covered-click".into() }));
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![target, video];
            doc.show.show_media_controls = false;
            Ok(())
        })
        .unwrap();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.state_mut().start_show(0, false);
    harness.run_steps(3);
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 1, "a full-screen flag without a playing frame does not cover the slide");
    move_to(&mut harness, Point::new(500.0, 300.0));
    let active = harness.state().session.active().unwrap();
    let (uid, doc) = (active.uid, active.doc.clone());
    let clip = crate::media::clip_on(&doc, 0, ShapeId(736)).unwrap();
    harness.state_mut().media.play(uid, &doc, ShapeId(736), &clip, None, crate::media::Owner::Show);
    assert!(harness.state_mut().media.wait_for_video(ShapeId(736)), "the existing authored fixture must decode a real video frame");
    let ctx = harness.ctx.clone();
    harness.state_mut().media.sync_video_textures(&ctx);
    harness.step();
    assert!(harness.state().media.texture(ShapeId(736)).is_some());
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 0, "full-screen video and its opaque letterbox cover authored targets elsewhere on the slide");
    assert!(harness.state().show.as_ref().unwrap().hover.is_some(), "coverage suppresses dispatch, not occupancy");
    let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(200.0, 150.0));
    super::tests::click_at(&mut harness, pos);
    assert_eq!(url_requests(&harness), 0, "a click outside the authored media rectangle must not reach the covered link");
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0);
    harness.state_mut().media.pause(ShapeId(736));
    move_to(&mut harness, Point::new(205.0, 152.0));
    assert_eq!(url_requests(&harness), 0, "uncovering the occupied target is not entry");
    move_to(&mut harness, Point::new(500.0, 300.0));
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 1, "a genuine re-entry after playback resumes normal hover");
}

#[test]
fn wheel_navigation_with_movement_seeds_the_landing_target_in_the_same_pass() {
    for unit in [egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Point] {
        let mut harness = show_with(vec![shape(701, None)], vec![shape(702, Some(Action::PreviousSlide))]);
        move_to(&mut harness, Point::new(200.0, 150.0));
        let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(205.0, 152.0));
        harness.event(egui::Event::PointerMoved(pos));
        harness.event(egui::Event::MouseWheel {
            unit,
            delta: vec2(0.0, if unit == egui::MouseWheelUnit::Line { -1.0 } else { -120.0 }),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "{unit:?}: landing occupancy must precede the same-frame movement");
        move_to(&mut harness, Point::new(210.0, 155.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
        move_to(&mut harness, Point::new(500.0, 300.0));
        move_to(&mut harness, Point::new(200.0, 150.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "a genuine re-entry still runs the landing action");
    }
}

#[test]
fn wheel_and_pointer_entry_cannot_dispatch_before_the_incoming_transition_is_installed() {
    for unit in [egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Point] {
        let mut harness = show_with(vec![shape(736, None)], vec![shape(737, Some(Action::PreviousSlide))]);
        harness
            .state_mut()
            .session
            .edit(|doc, _| {
                Arc::make_mut(&mut doc.slides[1]).transition =
                    Some(deckcraft_model::anim::Transition { kind: "fade".into(), duration_ms: 1000, ..Default::default() });
                Ok(())
            })
            .unwrap();
        move_to(&mut harness, Point::new(500.0, 300.0));
        let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(200.0, 150.0));
        harness.event(egui::Event::PointerMoved(pos));
        harness.event(egui::Event::MouseWheel {
            unit,
            delta: vec2(0.0, if unit == egui::MouseWheelUnit::Line { -1.0 } else { -120.0 }),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        let show = harness.state().show.as_ref().unwrap();
        assert_eq!(show.state.slide, 1, "{unit:?}: newly entered incoming target cannot navigate before its transition exists");
        assert!(show.trans.is_some());
        move_to(&mut harness, Point::new(205.0, 152.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
        harness.run_steps(75);
        assert!(harness.state().show.as_ref().unwrap().trans.is_none(), "natural visible completion releases the gate");
        move_to(&mut harness, Point::new(210.0, 155.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "completion preserves occupancy");
        move_to(&mut harness, Point::new(500.0, 300.0));
        move_to(&mut harness, Point::new(200.0, 150.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "a later real re-entry navigates normally");
    }
}

#[test]
fn navigation_from_zoom_seeds_the_fit_view_before_same_frame_movement() {
    let mut landing = shape(702, Some(Action::PreviousSlide));
    landing.xfrm = Some(deckcraft_geom::Xfrm::new(175.0, 125.0, 50.0, 50.0));
    let mut harness = show_with(vec![shape(701, None)], vec![landing]);
    let fit = harness.state().show.as_ref().unwrap().view;
    let center = fit.to_screen(Point::new(480.0, 270.0));
    harness.event(egui::Event::PointerMoved(center));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 4.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::CTRL,
    });
    harness.run_steps(4);
    assert!(harness.state().show.as_ref().unwrap().zoomed);
    let pos = fit.to_screen(Point::new(200.0, 150.0));
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
    let old = harness.state().show.as_ref().unwrap().hover_at.unwrap();
    assert!((old - Point::new(200.0, 150.0)).hypot() > 50.0, "the old zoomed and landing fit coordinates are genuinely different");
    harness.key_press(egui::Key::ArrowRight);
    harness.event(egui::Event::PointerMoved(pos + vec2(1.0, 1.0)));
    harness.step();
    assert_eq!(
        harness.state().show.as_ref().unwrap().state.slide,
        1,
        "same-frame movement inside the fit-view landing target must not navigate back"
    );
    move_to(&mut harness, Point::new(205.0, 152.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
    move_to(&mut harness, Point::new(500.0, 300.0));
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0);
}

#[test]
fn transition_and_held_gesture_suppress_dispatch_without_forgetting_occupancy() {
    let mut harness = show_with(vec![shape(701, Some(Action::Url { url: "https://example.org/suppressed-hover".into() }))], vec![]);
    let now = harness.ctx.input(|input| input.time);
    let show = harness.state_mut().show.as_mut().unwrap();
    show.trans = Some(Transition {
        from: None,
        start: now,
        clock: Some(now),
        primed: true,
        kind: "wipe".into(),
        option: String::new(),
        dur: 0.05,
        reverse: false,
    });
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 0, "unrevealed incoming geometry cannot dispatch");
    harness.run_steps(6);
    assert!(harness.state().show.as_ref().unwrap().trans.is_none(), "visible completion retires the hover gate without an extra click");
    move_to(&mut harness, Point::new(205.0, 152.0));
    assert_eq!(url_requests(&harness), 0, "revealing a transition is not a new entry");
    move_to(&mut harness, Point::new(500.0, 300.0));
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 1);
    let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(200.0, 150.0));
    harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    harness.step();
    move_to(&mut harness, Point::new(205.0, 152.0));
    assert_eq!(url_requests(&harness), 0, "held gestures do not dispatch entry actions");
    // A window focus loss cancels the gesture without moving the pointer out of the target.
    harness.event(egui::Event::WindowFocused(false));
    harness.step();
    harness.event(egui::Event::WindowFocused(true));
    move_to(&mut harness, Point::new(210.0, 155.0));
    assert_eq!(url_requests(&harness), 0, "movement after cancellation inside the occupied target is not re-entry");
}

#[test]
fn wheel_turn_and_release_cannot_open_a_link_on_the_incoming_slide() {
    let mut target = shape(701, None);
    target.click = Some(link(Action::Url { url: "https://example.org/landing".into() }));
    let mut harness = show_with(vec![shape(700, None)], vec![target]);
    move_to(&mut harness, Point::new(200.0, 150.0));
    let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(200.0, 150.0));
    harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    harness.step();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    harness.step();
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
    assert_eq!(url_requests(&harness), 0, "the incoming slide has not been presented to the user");
    super::tests::click_at(&mut harness, pos);
    assert_eq!(url_requests(&harness), 1, "a fresh click belongs to the landing slide");
}

#[test]
fn show_click_urls_reach_platform_output_too() {
    let mut target = shape(701, None);
    target.click = Some(link(Action::Url { url: "https://example.org/click-regression".into() }));
    let mut harness = show_with(vec![target], vec![]);
    move_to(&mut harness, Point::new(200.0, 150.0));
    let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(200.0, 150.0));
    super::tests::click_at(&mut harness, pos);
    assert_eq!(url_requests(&harness), 1);
}

#[test]
fn hover_jump_does_not_bounce_under_a_stationary_pointer_or_swallow_the_next_click() {
    let mut landing = shape(702, Some(Action::PreviousSlide));
    landing.click = Some(link(Action::PreviousSlide));
    let mut harness = show_with(vec![shape(701, Some(Action::NextSlide))], vec![landing]);
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "entering executes the shape action without a press");
    move_to(&mut harness, Point::new(205.0, 152.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "continuous movement must not require an intervening stationary frame");
    harness.run_steps(5);
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "the landing target must not navigate back");
    move_to(&mut harness, Point::new(210.0, 155.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "movement inside the landing target is not another entry");
    let pos = harness.state().show.as_ref().unwrap().view.to_screen(Point::new(210.0, 155.0));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "the first ordinary click after a hover jump follows its click action");
    harness.run_steps(2);
    move_to(&mut harness, Point::new(500.0, 300.0));
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "exiting and re-entering can execute the hover again");
}

#[test]
fn hover_only_targets_do_not_request_a_hand_and_modes_cover_them() {
    let mut harness = show_with(vec![shape(701, Some(Action::NextSlide))], vec![]);
    harness.state_mut().show.as_mut().unwrap().pen = true;
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0);
    harness.state_mut().show.as_mut().unwrap().pen = false;
    harness.run_steps(2);
    move_to(&mut harness, Point::new(210.0, 155.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "uncovering a target is not entry");
    assert_ne!(craft::ui::runtime::cursor::current(&harness.ctx), Some(craft::behavior::Cursor::System(craft::behavior::CursorIcon::PointingHand)));
    for mode in [0, 1, 2] {
        move_to(&mut harness, Point::new(500.0, 300.0));
        let show = harness.state_mut().show.as_mut().unwrap();
        match mode {
            0 => show.zoom_arm = true,
            1 => show.laser = true,
            _ => show.blank = Some(Blank::Black),
        }
        move_to(&mut harness, Point::new(200.0, 150.0));
        assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0);
        let show = harness.state_mut().show.as_mut().unwrap();
        show.zoom_arm = false;
        show.laser = false;
        show.blank = None;
        harness.run_steps(2);
    }
}

#[test]
fn hover_uses_topmost_transformed_shape_and_shape_action_precedes_text() {
    let mut body = TextBody::from_text("Text hover");
    body.paragraphs[0].runs[0].props.hover = Some(link(Action::EndShow));
    let mut lower = shape(701, Some(Action::NextSlide));
    lower.text = Some(body);
    let mut cover = shape(702, None);
    cover.xfrm.as_mut().unwrap().rot = 35.0;
    let mut harness = show_with(vec![lower, cover], vec![]);
    move_to(&mut harness, Point::new(250.0, 175.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "an overlaid shape without an action blocks lower actions");
    move_to(&mut harness, Point::new(105.0, 105.0));
    assert_eq!(
        harness.state().show.as_ref().unwrap().state.slide,
        1,
        "an empty corner of the rotated overlay's bounding box does not block the actual lower shape"
    );

    let mut text_shape = shape(703, Some(Action::NextSlide));
    let mut body = TextBody::from_text("Text hover");
    body.paragraphs[0].runs[0].props.hover = Some(link(Action::EndShow));
    text_shape.text = Some(body);
    let mut harness = show_with(vec![text_shape], vec![]);
    let doc = &harness.state().session.active().unwrap().doc;
    let placed = deckcraft_render::place_slide(doc, 0);
    let text = placed.hovers.first().unwrap();
    move_to(&mut harness, text.transform * text.rect.center());
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "shape Mouse Over overrides its text Mouse Over");
}

#[test]
fn text_hover_ids_distinguish_same_action_spans_but_not_formatting_or_line_wraps() {
    let props = RunProps {
        size: Some(24.0),
        hover: Some(link(Action::Url { url: "https://example.org/text-hover-regression".into() })),
        ..Default::default()
    };
    let mut body = TextBody::from_text("");
    body.paragraphs[0].runs = vec![
        Run::with("First hover span that wraps ", props.clone()),
        Run::with("and changes weight", RunProps { bold: Some(true), ..props.clone() }),
        Run::new(" gap "),
        Run::with("second hover span", props),
    ];
    let mut text = shape(701, None);
    text.xfrm = Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 180.0, 320.0));
    text.text = Some(body);
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![text];
    let placed = deckcraft_render::place_slide(&doc, 0);
    let mut show = Show::new(&doc, 0, false, false);
    let target_at = |show: &mut Show, h: &deckcraft_render::PlacedHover| {
        super::media::shapes_under_pointer(show, &doc, h.transform * h.rect.center(), 0.0).unwrap().hover.unwrap()
    };
    let first = &placed.hovers[0];
    let a = target_at(&mut show, first);
    for part in placed.hovers.iter().filter(|h| h.span == first.span) {
        assert_eq!(target_at(&mut show, part), a, "wrapping and shaping do not create another logical entry");
    }
    let b = target_at(&mut show, placed.hovers.last().unwrap());
    assert_ne!(a, b, "identical actions separated by ordinary text remain distinct entry targets");
    assert!(show.hover_entry(Some(a), true));
    assert!(!show.hover_entry(Some(a), true), "movement within the logical span fires only once");
    assert!(show.hover_entry(Some(b), true));
    assert!(!show.hover_entry(None, true));
    assert!(show.hover_entry(Some(b), true), "exit and re-entry fires again");
    let mut harness = show_with(doc.slides[0].shapes.clone(), vec![]);
    for (i, part) in placed.hovers.iter().filter(|h| h.span == first.span).enumerate() {
        move_to(&mut harness, part.transform * part.rect.center());
        assert_eq!(url_requests(&harness), usize::from(i == 0), "formatting and wraps keep one real UI entry");
    }
    let last = placed.hovers.last().unwrap();
    move_to(&mut harness, last.transform * last.rect.center());
    assert_eq!(url_requests(&harness), 1, "a separate same-action text span executes on its own entry");
}

#[test]
fn grouped_hover_follows_the_containing_action_and_hidden_groups_do_not_receive_it() {
    let child = shape(701, None);
    let group = Shape {
        id: ShapeId(702),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 600.0, 300.0)),
        kind: ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 600.0, 300.0) },
        hover: Some(link(Action::NextSlide)),
        ..Default::default()
    };
    let mut hidden = group.clone();
    hidden.hidden = true;
    let mut harness = show_with(vec![hidden], vec![]);
    move_to(&mut harness, Point::new(300.0, 250.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "a hidden ancestor also hides its child's hover target");
    let mut harness = show_with(vec![group], vec![]);
    move_to(&mut harness, Point::new(300.0, 250.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "a child's entry can activate the containing group's hover action");
}

fn url_requests(harness: &egui_kittest::Harness<'static, SlideApp>) -> usize {
    harness.output().platform_output.commands.iter().filter(|command| matches!(command, egui::OutputCommand::OpenUrl(_))).count()
}

#[test]
fn hover_url_is_delivered_once_per_entry_through_the_existing_output_route() {
    // Kittest captures output commands; no URL is opened by this test.
    let mut harness = show_with(vec![shape(701, Some(Action::Url { url: "https://example.org/hover-regression".into() }))], vec![]);
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 1, "hover requests reach the platform output, not a discarded ToolHost response");
    harness.step();
    assert_eq!(url_requests(&harness), 0, "a resting pointer does not repeat the URL");
    move_to(&mut harness, Point::new(210.0, 160.0));
    assert_eq!(url_requests(&harness), 0, "movement inside one shape does not repeat the URL");
    move_to(&mut harness, Point::new(500.0, 300.0));
    move_to(&mut harness, Point::new(200.0, 150.0));
    assert_eq!(url_requests(&harness), 1, "exit/re-entry can open the same URL again");
}

#[test]
fn media_controls_cover_mouse_over_targets_without_changing_shape_clicks() {
    use egui_kittest::kittest::Queryable;
    let mut media = shape(701, Some(Action::NextSlide));
    media.kind = ShapeKind::Media(deckcraft_model::MediaClip::default());
    let mut harness = show_with(vec![media], vec![]);
    // Wake/place the playback bar without entering the target while the pen is on.
    harness.state_mut().show.as_mut().unwrap().pen = true;
    move_to(&mut harness, Point::new(250.0, 175.0));
    harness.state_mut().show.as_mut().unwrap().pen = false;
    harness.run_steps(2);
    let bar = harness.get_by_label("Media controls").rect();
    harness.event(egui::Event::PointerMoved(bar.center()));
    harness.step();
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0, "the actual playback bar owns this hover");
    move_to(&mut harness, Point::new(500.0, 300.0));
    // Audio paints the speaker, not the empty corners of its authored frame.
    move_to(&mut harness, Point::new(230.0, 170.0));
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1, "uncovered media-shape hover still follows its action");
}

#[test]
fn navigation_seeds_landing_occupancy_before_any_subsequent_input_pass() {
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![shape(701, Some(Action::NextSlide))];
    let mut landing = (*doc.slides[0]).clone();
    landing.id = deckcraft_model::SlideId(702);
    let mut separate = shape(703, Some(Action::FirstSlide));
    separate.xfrm.as_mut().unwrap().x = 500.0;
    landing.shapes = vec![shape(702, Some(Action::PreviousSlide)), separate];
    doc.slides.push(Arc::new(landing));
    let mut show = Show::new(&doc, 0, false, false);
    show.hover_at = Some(Point::new(200.0, 150.0));
    let at = show.hover_at.unwrap();
    let target = super::media::shapes_under_pointer(&mut show, &doc, at, 0.0).unwrap().hover.unwrap();
    assert!(show.hover_entry(Some(target), true));
    let jump = show.follow_hover(&doc, target);
    assert!(matches!(jump, LinkJump::Show(_)), "hover navigation: {jump:?}");
    let LinkJump::Show(action) = jump else { return };
    assert!(show.apply(action, &doc, 0.0));
    let landing = super::media::shapes_under_pointer(&mut show, &doc, Point::new(205.0, 152.0), 0.0).unwrap().hover;
    assert!(!show.hover_entry(landing, true), "no stationary pass occurred between the jump and this real movement");
    let separate = super::media::shapes_under_pointer(&mut show, &doc, Point::new(550.0, 150.0), 0.0).unwrap().hover;
    assert!(show.hover_entry(separate, true), "the guard must not suppress entry into a different landing-slide target");
}

#[test]
fn paragraph_hover_follows_entrance_visibility_opacity_and_motion() {
    use deckcraft_model::{AnimClass, Animation};
    let mut text = shape(701, None);
    let mut body = TextBody::from_text("Entrance paragraph\nMoving paragraph");
    for para in &mut body.paragraphs {
        para.runs[0].props.hover = Some(link(Action::NextSlide));
        para.runs[0].props.link = Some(link(Action::Url { url: "https://example.org/paragraph".into() }));
    }
    text.text = Some(body);
    let mut doc = Presentation::default();
    let slide = Arc::make_mut(&mut doc.slides[0]);
    slide.shapes = vec![text];
    slide.animations = vec![
        Animation {
            shape: ShapeId(701),
            paragraph: Some(0),
            class: AnimClass::Entrance,
            effect: "fade".into(),
            duration_ms: 500,
            ..Default::default()
        },
        Animation {
            shape: ShapeId(701),
            paragraph: Some(1),
            class: AnimClass::Path,
            effect: "lines".into(),
            path: Some("M 0 0 L 0.6 0 E".into()),
            duration_ms: 1000,
            ..Default::default()
        },
    ];
    let placed = deckcraft_render::place_slide(&doc, 0);
    let first = placed.hovers.iter().find(|h| h.para == 0).unwrap();
    let moving = placed.hovers.iter().find(|h| h.para == 1).unwrap();
    let first_at = first.transform * first.rect.center();
    let moving_at = moving.transform * moving.rect.center();
    let mut show = Show::new(&doc, 0, false, false);
    let hover_at = |show: &mut Show, point, now| super::media::shapes_under_pointer(show, &doc, point, now).unwrap().hover;
    let clickable = |show: &mut Show, point, now| {
        matches!(super::media::shapes_under_pointer(show, &doc, point, now).unwrap().pick, Some(super::media::Pick::Text(_)))
    };
    assert!(!clickable(&mut show, first_at, 0.0), "an unrevealed paragraph cannot open its URL");
    assert!(clickable(&mut show, moving_at, 0.0), "another paragraph on the same shape is already clickable");
    assert!(hover_at(&mut show, first_at, 0.0).is_none(), "an unrevealed paragraph is not a hover target");
    assert!(hover_at(&mut show, moving_at, 0.0).is_some(), "other paragraphs retain independent visibility");
    let action = show.state.next(&doc);
    show.apply(action, &doc, 0.0);
    assert!(hover_at(&mut show, first_at, 0.0).is_none(), "zero-opacity entrance text must not activate");
    assert!(!clickable(&mut show, first_at, 0.0));
    assert!(clickable(&mut show, first_at, 0.25), "visible text can open its URL");
    assert!(hover_at(&mut show, first_at, 0.25).is_some(), "a visible entrance paragraph can be hovered");
    let action = show.state.next(&doc);
    show.apply(action, &doc, 1.0);
    let action = show.state.next(&doc);
    show.apply(action, &doc, 2.0);
    let tl = ShowState::timeline(&doc, 0);
    let ps = ParaState::from(tl.state_ordered(ShapeId(701), Some(1), show.state.step, 0.5, &[], &[]));
    assert!(ps.offset.hypot() > moving.rect.width(), "the original and moving text boxes must not overlap");
    let shifted = moving.transform * (moving.rect.center() + ps.offset);
    assert!(hover_at(&mut show, moving_at, 2.5).is_none(), "moving paragraph text leaves its original target behind");
    assert!(hover_at(&mut show, shifted, 2.5).is_some(), "the actual moved text receives the action, even outside the shape box");
}
