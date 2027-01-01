#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{ShowFrameOptions, prepare, splits_around_live};
use super::media::{media_bar_height, slide_media_bars};
use super::presenter::PresenterTimer;
use super::render::{band_skip, base_skip, overlay_skip, render_frame};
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
    assert_eq!(overlay_skip(&doc, 0, &[ids[1]], ids[1]), Some(vec![ids[0], ids[1]]));
    // Video on top: nothing above it, the frame is painted last as before.
    std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.swap(1, 2);
    assert_eq!(overlay_skip(&doc, 0, &[ids[1]], ids[1]), None);
    // A target that is not on the slide has no overlay either.
    assert_eq!(overlay_skip(&doc, 0, &[ids[1]], ShapeId(99_999)), None);
}

/// Two overlapping live frames: the overlay for the top frame only carries the content above it,
/// while the shape between the frames stays in the bottom frame's overlay and is not painted over
/// the top frame.
#[test]
fn a_shape_between_two_live_frames_belongs_only_to_the_lower_overlay() {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..5 {
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap();
    }
    let mut doc = (*session.active().unwrap().doc).clone();
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let keep = slide.shapes.len() - 5;
    slide.shapes.drain(..keep);
    let ids: Vec<ShapeId> = slide.shapes.iter().map(|s| s.id).collect();
    let live = [ids[1], ids[3]];
    let lower = overlay_skip(&doc, 0, &live, ids[1]).expect("content above the lower frame");
    assert!(lower.contains(&ids[0]) && lower.contains(&ids[1]) && lower.contains(&ids[3]), "{lower:?}");
    assert!(!lower.contains(&ids[2]), "the shape between the frames is in the lower overlay: {lower:?}");
    assert!(!lower.contains(&ids[4]), "the shape above both frames is in the lower overlay: {lower:?}");
    let upper = overlay_skip(&doc, 0, &live, ids[3]).expect("content above the upper frame");
    assert!(upper.contains(&ids[0]) && upper.contains(&ids[1]) && upper.contains(&ids[2]) && upper.contains(&ids[3]), "{upper:?}");
    assert!(!upper.contains(&ids[4]), "the shape above the top frame stays in its overlay: {upper:?}");
}

/// The base picture leaves out everything stacked above the lowest live layer; each band after
/// a live layer carries the shapes between it and the next live layer (the next layer's own
/// shape included), so translucent content above a fading frame composites once in stack order.
#[test]
fn live_layer_bands_split_stacked_content_out_of_the_base() {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..5 {
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap();
    }
    let mut doc = (*session.active().unwrap().doc).clone();
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let keep = slide.shapes.len() - 5;
    slide.shapes.drain(..keep);
    let ids: Vec<ShapeId> = slide.shapes.iter().map(|s| s.id).collect();
    let live = [ids[1], ids[3]];
    let split = |_: &deckcraft_model::Shape| true;
    // Shapes stacked above the lowest live layer leave the base picture.
    assert_eq!(base_skip(&doc, 0, &live, &split), vec![ids[2], ids[3], ids[4]]);
    // The lower band paints the shapes between the two frames and the upper live shape's own
    // decorations; the lower live shape, the shapes below it and the top band stay out.
    assert_eq!(band_skip(&doc, 0, &live, 0, &split), Some(vec![ids[0], ids[1], ids[4]]));
    // The top band paints only what is above the top live layer.
    assert_eq!(band_skip(&doc, 0, &live, 1, &split), Some(vec![ids[0], ids[1], ids[2], ids[3]]));
    // With no live layers the base keeps the whole slide; a live layer on top has no band.
    assert!(base_skip(&doc, 0, &[], &split).is_empty());
    assert_eq!(band_skip(&doc, 0, &[ids[4]], 0, &split), None);
}

/// A translucent group is drawn as its own opacity layer, so its children are not split around a
/// live child: the whole group stays in the base (overlapping siblings inside it composite in one
/// layer instead of showing through each other), while shapes outside the group above it still
/// paint in the band over the live frame.
#[test]
fn a_translucent_group_is_not_split_around_its_live_child() {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..3 {
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap();
    }
    let mut doc = (*session.active().unwrap().doc).clone();
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let keep = slide.shapes.len() - 3;
    slide.shapes.drain(..keep);
    let ids: Vec<ShapeId> = slide.shapes.iter().map(|s| s.id).collect();
    let group_id = ShapeId(700);
    let children = slide.shapes.clone();
    slide.shapes = vec![
        deckcraft_model::Shape {
            id: group_id,
            xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Group { children, child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            ..Default::default()
        },
        deckcraft_model::Shape { id: ShapeId(701), xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)), ..Default::default() },
    ];
    let live = [ids[1]];
    // Opaque group: the sibling after the live child inside the group joins the outer shape in the
    // band above the live layer.
    let opaque = |_: &deckcraft_model::Shape| true;
    assert_eq!(base_skip(&doc, 0, &live, &opaque), vec![ids[2], ShapeId(701)]);
    // Translucent group: only the shape outside the group is split off; the group's children stay
    // in the base frame together.
    let translucent = |shape: &deckcraft_model::Shape| shape.id != group_id;
    assert_eq!(base_skip(&doc, 0, &live, &translucent), vec![ShapeId(701)]);
    let band = band_skip(&doc, 0, &live, 0, &translucent).expect("the outer shape above the group still forms a band");
    // `band` is the band's skip list: shapes left out of the band texture.
    assert!(band.contains(&ids[2]), "the group's later child stays in the base, not in the band: {band:?}");
    assert!(band.contains(&group_id), "the group is not re-rendered in the band: {band:?}");
    assert!(!band.contains(&ShapeId(701)), "the outer shape above the group is in the band: {band:?}");
}

/// A group that casts an outer shadow still splits around a live child so later children stay
/// above the live frame; the base shadow pass casts the whole group once and the band suppresses
/// the repeated group shadow.
#[test]
fn a_group_with_an_outer_shadow_still_splits_around_its_live_child() {
    let mut session = deckcraft_engine::Session::with_new();
    for _ in 0..3 {
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 100.0, 100.0]})).unwrap();
    }
    let mut doc = (*session.active().unwrap().doc).clone();
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    let keep = slide.shapes.len() - 3;
    slide.shapes.drain(..keep);
    let ids: Vec<ShapeId> = slide.shapes.iter().map(|s| s.id).collect();
    let group_id = ShapeId(700);
    let children = slide.shapes.clone();
    let mut group = deckcraft_model::Shape {
        id: group_id,
        xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)),
        kind: deckcraft_model::ShapeKind::Group { children, child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0) },
        ..Default::default()
    };
    group.effects = Some(deckcraft_model::style::Effects {
        outer_shadow: Some(deckcraft_model::style::Shadow {
            color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::BLACK),
            blur: 4.0,
            dist: 2.0,
            dir: 45.0,
            inner: false,
            sx: 1.0,
            sy: 1.0,
            kx: 0.0,
            ky: 0.0,
            align: String::new(),
            rotate_with_shape: true,
        }),
        ..Default::default()
    });
    slide.shapes =
        vec![group, deckcraft_model::Shape { id: ShapeId(701), xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)), ..Default::default() }];
    let live = [ids[1]];
    let split = |shape: &deckcraft_model::Shape| splits_around_live(shape, &deckcraft_render::ShapeState::default());
    assert!(split(&doc.slides[0].shapes[0]), "a group with an outer shadow splits around its live child");
    let base = base_skip(&doc, 0, &live, &split);
    assert!(base.contains(&ids[2]), "the later overlapping child moves above the live frame: {base:?}");
    assert!(base.contains(&ShapeId(701)));
    let band = band_skip(&doc, 0, &live, 0, &split).expect("the later children form a band");
    assert!(!band.contains(&ids[2]), "the overlapping label is in its band, above the camera: {band:?}");
    assert!(!band.contains(&group_id), "the group ancestor is kept so the band can render the label");
    // The group casts its shadow once, in the first pass that draws it: the base frame here, so
    // the band suppresses it.
    let mut cast: std::collections::HashSet<ShapeId> = vec![group_id].into_iter().collect();
    assert_eq!(
        crate::show::frames::suppress_cast_shadows(&mut cast, &doc, 0, &band),
        vec![group_id],
        "the band suppresses the group's outer shadow because the base pass already casts it once"
    );
    // A group that only a band draws casts its shadow in that band and in no later one.
    let mut cast: std::collections::HashSet<ShapeId> = std::collections::HashSet::new();
    assert!(crate::show::frames::suppress_cast_shadows(&mut cast, &doc, 0, &band).is_empty(), "the first band that draws the group casts its shadow");
    assert_eq!(crate::show::frames::suppress_cast_shadows(&mut cast, &doc, 0, &band), vec![group_id], "a later band does not cast it again");
}

/// A paused recording holds the animation pose: the frame drawn six seconds into the pause is
/// the pose the recording paused on, not the one the wall clock has reached.
#[test]
fn a_paused_recording_holds_the_animation_pose() {
    use deckcraft_model::anim::AnimStart;
    let doc = deck_with_first_animation(AnimStart::OnClick);
    let tl = ShowState::timeline(&doc, 1);
    let shape = doc.slides[1].shapes[0].id;
    let opacity = |t: f64| state_for(&tl, shape, 0, t, &[], &[]).opacity;
    let mut show = Show::new(&doc, 1, false, false);
    show.step_start = 0.0;
    show.pause_recording(2.0);
    let held = show.animation_now(8.0) - show.step_start;
    assert_eq!(held, 2.0, "the pose holds while the recording is paused");
    assert_eq!(opacity(held), opacity(2.0), "the held pose is the one the recording paused on");
    assert_ne!(opacity(held), opacity(8.0), "the pose does not run ahead while the recording is paused");
    // The trigger clock stands still and continues where it stopped.
    assert_eq!(show.trigger_now(8.0), 2.0, "the trigger clock stands still");
    show.resume_recording(8.0);
    assert_eq!(show.step_start, 6.0, "the slide clock is shifted by the pause");
    assert_eq!(show.trigger_now(9.0), 3.0, "the trigger clock continues where it stopped");
}

/// A translucent live Cameo paints its camera frame over the slide: its poster (the picture fill)
/// must not sit behind it, or the poster shows through the frame instead of the slide.
#[test]
fn a_translucent_live_cameo_leaves_its_poster_out_of_the_base_frame() {
    use deckcraft_media::camera::testing::FakeCamera;
    let mut session = deckcraft_engine::Session::with_new();
    let cameo = session.execute("insert.cameo", &json!({})).expect("cameo");
    let cameo_id = ShapeId(cameo["id"].as_u64().expect("id") as u32);
    let mut doc = (*session.active().unwrap().doc).clone();
    let pixels = (0..4).flat_map(|_| [220, 40, 40, 255]).collect();
    let png = deckcraft_render::Image { width: 2, height: 2, pixels }.to_png();
    let poster = doc.add_media("poster.png", "image/png", png).expect("poster");
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shape_mut(cameo_id).expect("the Cameo");
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut shape.kind {
            fill.media = poster;
            fill.alpha = Some(0.5);
        }
    }
    let xfrm = doc.slides[0].shape(cameo_id).expect("the Cameo").xfrm.expect("a box");
    let slide_size = doc.slide_size;
    let doc = std::sync::Arc::new(doc);
    let fake = FakeCamera::default().sized(32, 32);
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(fake.clone())));
    camera.set_preview(true);
    let h = harness(session, Services::default());
    let ctx = &h.ctx;
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera provides a live frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(160.0, 90.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let base = show.frames.current_source(ctx).expect("the base frame");
    let w = base.image.size[0] as f64;
    let height = base.image.size[1] as f64;
    let cx = ((xfrm.x + xfrm.w / 2.0) / slide_size.width * w) as usize;
    let cy = ((xfrm.y + xfrm.h / 2.0) / slide_size.height * height) as usize;
    let p = base.image.pixels[cy * base.image.size[0] + cx];
    assert!(!(p.r() > 180 && p.g() < 80 && p.b() < 80), "the poster shows through the translucent camera frame: {p:?}");
}

/// A stacked shape above a live Cameo is not in the base frame texture, so a translucent frame
/// cannot show a second copy of it through itself; it is painted once in the band after the cameo.
#[test]
fn stacked_content_above_a_live_cameo_is_not_composited_in_the_base() {
    use deckcraft_media::camera::testing::FakeCamera;

    let mut session = deckcraft_engine::Session::with_new();
    let cameo = session.execute("insert.cameo", &json!({})).expect("cameo");
    let cameo_id = ShapeId(cameo["id"].as_u64().expect("id") as u32);
    let rect = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 960.0, 540.0]})).expect("rect");
    let rect_id = ShapeId(rect["id"].as_u64().expect("id") as u32);
    let mut doc = (*session.active().unwrap().doc).clone();
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        slide.shape_mut(rect_id).expect("the rect").fill =
            Some(deckcraft_model::Fill::Solid { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0)) });
    }
    let doc = std::sync::Arc::new(doc);
    let fake = FakeCamera::default().sized(32, 32);
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(fake.clone())));
    camera.set_preview(true);
    let h = harness(session, Services::default());
    let ctx = &h.ctx;
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera provides a live frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(160.0, 90.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let base = show.frames.current_source(ctx).expect("the base frame");
    let w = base.image.size[0];
    // The red rect covered the whole slide above the cameo, but must not be in the base texture;
    // the corner is outside the cameo, so only the slide background should be there.
    let p = base.image.pixels[2 * w + 2];
    assert!(!(p.r() > 180 && p.g() < 80 && p.b() < 80), "stacked content leaked into the base picture: {p:?}");
    let split = |_: &deckcraft_model::Shape| true;
    assert_eq!(base_skip(&doc, 0, &[cameo_id], &split), vec![rect_id]);
    let band = band_skip(&doc, 0, &[cameo_id], 0, &split).expect("the stacked rect forms a band after the cameo");
    assert!(!band.contains(&rect_id), "the band keeps the stacked rect: {band:?}");
    assert!(band.contains(&cameo_id), "the band skips the cameo itself: {band:?}");
}

/// Presenter View previews the complete current slide: the split base omits content above a live
/// layer for audience painting, so presenter consumers get the complete image instead.
#[test]
fn the_presenter_gets_the_complete_current_slide_image() {
    use deckcraft_media::camera::testing::FakeCamera;

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("insert.cameo", &json!({})).expect("cameo");
    let rect = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 960.0, 540.0]})).expect("rect");
    let rect_id = ShapeId(rect["id"].as_u64().expect("id") as u32);
    let mut doc = (*session.active().unwrap().doc).clone();
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        slide.shape_mut(rect_id).expect("the rect").fill =
            Some(deckcraft_model::Fill::Solid { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0)) });
    }
    let doc = std::sync::Arc::new(doc);
    let fake = FakeCamera::default().sized(32, 32);
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(fake.clone())));
    camera.set_preview(true);
    let h = harness(session, Services::default());
    let ctx = &h.ctx;
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera provides a live frame");
    let mut show = Show::new(&doc, 0, false, true);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(160.0, 90.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let base = show.frames.current_source(ctx).expect("the split base");
    let w = base.image.size[0];
    let p = base.image.pixels[2 * w + 2];
    assert!(!(p.r() > 180 && p.g() < 80 && p.b() < 80), "the split base omits content above the live Cameo: {p:?}");
    let complete = show.frames.presenter_source(ctx).expect("the complete presenter image");
    let w = complete.image.size[0];
    let p = complete.image.pixels[2 * w + 2];
    assert!(p.r() > 180 && p.g() < 80 && p.b() < 80, "the presenter sees the complete slide: {p:?}");
    assert!(show.frames.presenter_texture().is_some(), "the presenter texture is the complete image");
}

/// A recorded Cameo hidden by its entrance animation is not painted as a live layer, so it must
/// not own a band: the static content stacked above it stays in the base frame instead of
/// disappearing behind a band that is never painted.
#[test]
fn a_hidden_recorded_cameo_leaves_the_foreground_in_the_base() {
    use crate::media::{MediaHost, Owner, slide_media};
    let fixture = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4");
    let mut doc = Presentation::default();
    let clip_media = doc.add_media("take.mp4", "video/mp4", fixture.to_vec()).expect("take");
    let poster = doc.add_media("poster.png", "image/png", vec![0u8; 8]).expect("poster");
    let cameo_id = ShapeId(41);
    let rect_id = ShapeId(42);
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.clear();
        slide.shapes.push(deckcraft_model::Shape {
            id: cameo_id,
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 200.0, 150.0)),
            kind: deckcraft_model::ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media: poster, ..Default::default() } },
            geom: deckcraft_model::Geom::Preset { name: "rect".into(), adj: vec![] },
            cameo: Some(deckcraft_model::Cameo::recorded(clip_media)),
            ..Default::default()
        });
        slide.shapes.push(deckcraft_model::Shape {
            id: rect_id,
            xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 960.0, 540.0)),
            kind: deckcraft_model::ShapeKind::Shape,
            fill: Some(deckcraft_model::Fill::Solid { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0)) }),
            ..Default::default()
        });
        slide.animations.push(deckcraft_model::Animation { shape: cameo_id, start: deckcraft_model::AnimStart::WithPrevious, ..Default::default() });
    }
    let doc = std::sync::Arc::new(doc);
    let tl = ShowState::timeline(&doc, 0);
    assert!(!state_for(&tl, cameo_id, 0, 0.0, &[], &[]).visible, "the entrance hides the Cameo on the first frame");
    let clip = slide_media(&doc, 0).into_iter().find(|m| m.id == cameo_id).expect("the recorded Cameo plays").clip;
    let h = harness(deckcraft_engine::Session::with_new(), Services::default());
    let ctx = &h.ctx;
    let mut host = MediaHost::new(None);
    host.play(0, &doc, cameo_id, &clip, None, Owner::Show);
    let mut clock_session = deckcraft_engine::Session::with_new();
    let mut now = 0.0;
    for _ in 0..600 {
        host.tick_clock(now, &mut clock_session);
        host.sync_video_textures(ctx);
        if host.texture_in(0, cameo_id).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        now += 0.005;
    }
    assert!(host.texture_in(0, cameo_id).is_some(), "the take decoded a frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let room = vec2(160.0, 90.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &host, &mut crate::camera::CameraHost::default(), ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let base = show.frames.current_source(ctx).expect("the base frame");
    let w = base.image.size[0];
    let p = base.image.pixels[2 * w + 2];
    assert!(p.r() > 180 && p.g() < 80 && p.b() < 80, "the foreground rect above the hidden Cameo is missing from the base: {p:?}");
}

/// During a transition the incoming layer is the complete slide: foreground content that the
/// split base moves into a band above a live Cameo stays visible through the transition instead
/// of popping in when it ends.
#[test]
fn a_transition_incoming_image_keeps_the_band_above_a_live_cameo() {
    use deckcraft_media::camera::testing::FakeCamera;
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.go", &json!({"index": 1})).unwrap();
    session.execute("transition.set", &json!({"kind": "fade", "index": 1})).unwrap();
    session.execute("insert.cameo", &json!({})).expect("cameo");
    let rect = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 960.0, 540.0]})).expect("rect");
    let rect_id = ShapeId(rect["id"].as_u64().expect("id") as u32);
    let mut doc = (*session.active().unwrap().doc).clone();
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[1]);
        slide.shape_mut(rect_id).expect("the rect").fill =
            Some(deckcraft_model::Fill::Solid { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0)) });
    }
    let doc = std::sync::Arc::new(doc);
    let fake = FakeCamera::default().sized(32, 32);
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(fake.clone())));
    camera.set_preview(true);
    let h = harness(session, Services::default());
    let ctx = &h.ctx;
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera provides a live frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(160.0, 90.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.0, &[], room);
    let enter = show.state.goto(&doc, 1);
    assert_eq!(enter, ShowAction::Slide(1));
    assert!(show.apply(enter, &doc, 0.0));
    assert!(show.trans.is_some(), "the fade plays");
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.1, &[], room);
    show.frames.run_inline(16);
    let base = show.frames.current_source(ctx).expect("the split base");
    let w = base.image.size[0];
    let p = base.image.pixels[2 * w + 2];
    assert!(!(p.r() > 180 && p.g() < 80 && p.b() < 80), "the foreground rect is in a band, not the split base: {p:?}");
    let incoming = show.frames.incoming_source(ctx).expect("the transition's incoming slide image");
    let w = incoming.image.size[0];
    let p = incoming.image.pixels[2 * w + 2];
    assert!(p.r() > 180 && p.g() < 80 && p.b() < 80, "the transition's incoming image keeps the foreground rect: {p:?}");
}

/// A slow first frame must not expire the transition's complete incoming image: the drawn
/// transition primes its clock on the second rendered frame, so even after more than the
/// transition's duration since the key press, the incoming layer keeps the complete slide until
/// the drawn transition actually finishes (#1385).
#[test]
fn a_slow_first_transition_frame_keeps_the_complete_incoming_image() {
    use deckcraft_media::camera::testing::FakeCamera;
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.go", &json!({"index": 1})).unwrap();
    session.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 500})).unwrap();
    session.execute("insert.cameo", &json!({})).expect("cameo");
    let rect = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 960.0, 540.0]})).expect("rect");
    let rect_id = ShapeId(rect["id"].as_u64().expect("id") as u32);
    let mut doc = (*session.active().unwrap().doc).clone();
    {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[1]);
        slide.shape_mut(rect_id).expect("the rect").fill =
            Some(deckcraft_model::Fill::Solid { color: deckcraft_model::style::ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0)) });
    }
    let doc = std::sync::Arc::new(doc);
    let fake = FakeCamera::default().sized(32, 32);
    let mut camera = crate::camera::CameraHost::new(Some(Box::new(fake.clone())));
    camera.set_preview(true);
    let h = harness(session, Services::default());
    let ctx = &h.ctx;
    camera.tick(ctx);
    assert!(camera.texture().is_some(), "the fake camera provides a live frame");
    let mut show = Show::new(&doc, 0, false, false);
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(160.0, 90.0) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.0, &[], room);
    let enter = show.state.goto(&doc, 1);
    assert_eq!(enter, ShowAction::Slide(1));
    assert!(show.apply(enter, &doc, 0.0));
    assert!(show.trans.is_some(), "the fade plays");
    // The fade's first frame primes it at 0.1; the next preparation happens two seconds later,
    // longer than the 0.5 s fade, while the drawn transition's clock still reads zero.
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 0.1, &[], room);
    let _ = prepare(&mut show, &doc, &media, &mut camera, ctx, 2.0, &[], room);
    show.frames.run_inline(16);
    let incoming = show.frames.incoming_source(ctx).expect("the incoming slide image is kept until the drawn fade finishes");
    let w = incoming.image.size[0];
    let p = incoming.image.pixels[2 * w + 2];
    assert!(p.r() > 180 && p.g() < 80 && p.b() < 80, "the incoming image keeps the complete slide: {p:?}");
}

/// A take is saved into the presentation it was recorded in, even when another deck is active
/// when the show ends; the active view is restored afterwards.
#[test]
fn a_take_saves_into_its_own_deck_when_another_is_active() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc_a = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc_a, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.session.execute("file.new", &json!({})).expect("second deck");
    let other = app.session.documents().iter().position(|d| d.uid != uid).expect("a second document");
    app.session.set_active(other);
    let active_uid = app.session.active().unwrap().uid;
    assert_eq!(super::save_take(&mut app, &mut show, 1.0), super::TakeSave::Saved, "the take saves to its own deck");
    let original = app.session.documents().iter().find(|d| d.uid == uid).expect("original deck");
    assert_eq!(
        original.doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1000),
        "the take reached the deck it was recorded in"
    );
    let active = app.session.documents().iter().find(|d| d.uid == active_uid).expect("active deck");
    assert!(active.doc.slides[0].transition.is_none(), "the active deck received nothing from the take");
    assert_eq!(app.session.active().unwrap().uid, active_uid, "the active view is restored");
}

/// A failed save keeps the take open instead of silently dropping the capture.
#[test]
fn a_failed_take_save_keeps_the_take_open() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::new(), Services::default());
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    assert_eq!(super::save_take(&mut app, &mut show, 1.0), super::TakeSave::Failed, "no active deck can hold the take");
    assert!(show.record_view.captured, "the take stays staged for a retry");
    assert!(show.take_save_failed(), "the failed save is remembered for the close guard");
    assert!(app.status.as_ref().is_some_and(|s| s.0.contains("not saved")), "{:?}", app.status);
}

/// A slide structure change during a take discards it with a distinct outcome instead of
/// reporting a normal save.
/// Saving after a staged take's slides changed reports the discard instead of saving silently.
#[test]
fn saving_a_changed_take_refuses_and_reports_the_discard() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.session.execute("slide.new", &json!({"at": 0})).expect("the deck's slides changed");
    app.show = Some(show);
    assert!(app.commit_take_before_save(Some(uid)).is_err(), "a discarded take refuses the save");
    assert!(app.status.as_ref().is_some_and(|status| status.0.contains("discarded")), "{:?}", app.status);
}

/// A take bound to a slide instance cannot attach to a replacement with the same numeric ID.
#[test]
fn take_binding_rejects_a_replacement_slide_with_a_reused_id() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    show.bind_take_slide(&doc, 0);
    let mut edited_slide = (*doc.slides[0]).clone();
    edited_slide.name = "script edit".into();
    let mut edited = (*doc).clone();
    edited.slides[0] = std::sync::Arc::new(edited_slide);
    assert!(super::take_slides_match(&show, &edited), "normal content edits keep the slide identity");
    let replacement = deckcraft_model::Slide { id: doc.slides[0].id, ..Default::default() };
    let mut changed = (*doc).clone();
    changed.slides[0] = std::sync::Arc::new(replacement);
    assert!(!super::take_slides_match(&show, &changed), "a replacement slide with the same id does not match");
}

/// Rehearsal binds its current slide and destinations so a same-ID replacement is refused.
#[test]
fn rehearsal_take_binding_rejects_a_replacement_slide() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.rehearse = true;
    show.refresh_take_slides(&doc);
    let replacement = deckcraft_model::Slide { id: doc.slides[0].id, ..Default::default() };
    let mut changed = (*doc).clone();
    changed.slides[0] = std::sync::Arc::new(replacement);
    assert!(!super::take_slides_match(&show, &changed), "a replacement slide is refused during rehearsal");
}

/// A close request holds and keeps the show when the staged take is discarded.
#[test]
fn close_holds_when_a_staged_take_is_discarded() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.session.execute("slide.new", &json!({"at": 0})).expect("the deck's slides changed");
    app.show = Some(show);
    assert_eq!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold);
    assert!(app.show.is_some(), "the show stays open after the discarded take");
    assert!(app.status.as_ref().is_some_and(|status| status.0.contains("discarded")), "{:?}", app.status);
}

/// An image export renders the existing presentation without settling a staged take.
#[test]
fn exporting_a_png_keeps_a_staged_take_open() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.show = Some(show);
    let _ = app.export_as("png", json!({}));
    assert!(app.show.is_some(), "an image export leaves the take staged");
    assert!(app.session.active().unwrap().doc.slides[0].transition.is_none(), "the image export does not commit the take");
}

/// An export that would open a cancellable picker leaves a staged take and its Record session
/// open, even when the scripted picker is configured to accept the suggested name.
#[test]
fn a_staged_take_survives_a_refused_export_picker() {
    let files = Arc::new(craft::host::ScriptedFiles::new().saving_suggested());
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let uid = session.active().unwrap().uid;
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    show.slide_start = 0.0;
    show.last_now = 1.0;
    let mut h = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 900.0)), |platform| {
        platform.host = platform.host.with_files(files.clone())
    });
    h.run_steps(2);
    h.state_mut().show = Some(show);
    assert!(!h.state_mut().export_as("deckcraft", json!({})), "a non-image export refuses while the take is staged");
    h.run_steps(4);
    assert!(files.written().is_empty(), "no export picker ran");
    assert!(h.state().show.is_some(), "the Record session stays open");
    assert_eq!(
        h.state().session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        None,
        "the staged take was not committed"
    );
}

/// The close dialog preserves a staged take before opening its prompt.
#[test]
fn close_dialog_commits_a_staged_take_before_prompting() {
    let mut h = harness(deckcraft_engine::Session::with_new(), Services::default());
    h.run_steps(2);
    // A saved document settles the take without asking for a Save As picker first.
    h.state_mut().session.active_mut().expect("deck").path = Some("/tmp/deckcraft-close-dialog.deckcraft".into());
    h.state_mut().session.execute("slide.new", &json!({})).unwrap();
    let doc = h.state().session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    show.slide_start = 0.0;
    show.last_now = 1.0;
    h.state_mut().show = Some(show);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "close"})).expect("close dialog").expect("dialog opened");
    h.run_steps(4);
    assert!(h.state().show.is_none(), "the staged take was committed, not dropped");
    assert_eq!(
        h.state().session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1000),
        "the prompt asks about the document holding the take"
    );
    assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the dirty document still prompts");
}

/// The Quit dialog preserves a staged take before opening its prompt.
#[test]
fn quit_dialog_commits_a_staged_take_before_prompting() {
    let mut h = harness(deckcraft_engine::Session::with_new(), Services::default());
    h.run_steps(2);
    // A saved document settles the take without asking for a Save As picker first.
    h.state_mut().session.active_mut().expect("deck").path = Some("/tmp/deckcraft-quit-dialog.deckcraft".into());
    let doc = h.state().session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    show.slide_start = 0.0;
    show.last_now = 1.0;
    h.state_mut().show = Some(show);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "quit"})).expect("quit dialog").expect("dialog opened");
    h.run_steps(4);
    assert!(h.state().show.is_none(), "the staged take was committed, not dropped");
    assert_eq!(
        h.state().session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1000),
        "the Quit prompt asks about the document holding the take"
    );
    assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the take makes the document prompt");
}

/// A staged take keeps the Record session when Save, Save All or a non-image export would open
/// a cancellable picker.
#[test]
fn a_staged_take_survives_a_refused_picker_save() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    app.session.execute("slide.new", &json!({})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.show = Some(show);
    assert!(matches!(app.save_document(uid), crate::app::files::SaveOutcome::Failed(_)), "Save refuses an untitled picker");
    assert!(app.show.is_some(), "the Record session stays open after Save is refused");
    assert!(!app.save_all(), "Save All refuses the same picker");
    assert!(app.show.is_some(), "the Record session stays open after Save All is refused");
    assert!(!app.export_as("pdf", json!({})), "a non-image export refuses the picker");
    assert!(app.show.is_some(), "the Record session stays open after export is refused");
    assert!(app.session.active().unwrap().doc.slides[0].transition.is_none(), "the take was not committed");
}

/// Save All refuses to lose a staged take while its document already has a save pending.
#[test]
fn save_all_refuses_while_the_take_documents_save_is_pending() {
    let files = Arc::new(craft::host::ScriptedFiles::held().in_browser());
    let session = deckcraft_engine::Session::with_new();
    let mut h = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 900.0)), |platform| {
        platform.host = platform.host.with_files(files.clone())
    });
    h.run_steps(2);
    h.state_mut().session.execute("slide.new", &json!({})).unwrap();
    let uid = h.state().session.active().unwrap().uid;
    assert!(matches!(h.state_mut().save_document(uid), crate::app::files::SaveOutcome::Pending), "the older save waits");
    let doc = h.state().session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    h.state_mut().show = Some(show);
    assert!(!h.state_mut().save_all(), "save all refuses while the take owner has a pending save");
    assert!(h.state().show.is_some(), "the staged take stays open");
    assert!(h.state().status.as_ref().is_some_and(|status| status.0.contains("still waiting")), "{:?}", h.state().status);
    assert!(h.state().session.active().unwrap().doc.slides[0].transition.is_none(), "the take was not committed");
}

/// A completed Quit discard decision drops an active take rather than trying to commit it.
#[test]
fn closing_with_a_finished_quit_discard_drops_the_active_take() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    app.start_closing(craft::quit::CloseScope::Quit, Vec::new());
    assert!(app.quit_allowed());
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.capturing = true;
    show.timings = vec![(0, 1.0)];
    app.show = Some(show);
    assert_eq!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Close);
    assert!(app.show.is_none(), "the discard decision drops the show");
    assert!(app.session.active().unwrap().doc.slides[0].transition.is_none(), "no take is committed");
}

/// Muted microphone time stays as leading/gap silence on the slide's narration timeline.
#[test]
fn narration_pads_muted_intervals_on_the_capture_clock() {
    struct FakeMic {
        rate: u32,
        samples: Vec<f32>,
        started: bool,
        latency: u32,
    }
    impl deckcraft_media::MicIn for FakeMic {
        fn start(&mut self) -> Result<(), String> {
            self.started = true;
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            if self.started { (self.rate, std::mem::take(&mut self.samples)) } else { (0, vec![]) }
        }
        fn start_latency_ms(&self) -> u32 {
            self.latency
        }
        fn stop(&mut self) {
            self.started = false;
        }
    }
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.capturing = true;
    show.begin_recording(0.0);
    let mut mic = FakeMic { rate: 8_000, samples: vec![0.25; 800], started: false, latency: 200 };
    show.open_mic(Some(&mut mic), 5.0);
    super::take_narration(Some(&mut mic), &mut show, 0);
    let (_, rate, samples) = &show.narration[0];
    assert_eq!((*rate, samples.len()), (8_000, 5_200 * 8 + 800), "muted seconds and open latency lead the clip");
    assert!(samples[..5_200 * 8].iter().all(|s| *s == 0.0));
    show.close_mic(Some(&mut mic));
    show.mic_tried = false;
    mic.samples = vec![0.5; 800];
    show.open_mic(Some(&mut mic), 8.0);
    super::take_narration(Some(&mut mic), &mut show, 0);
    let (_, _, samples) = &show.narration[0];
    assert_eq!(samples.len(), 8_200 * 8 + 800, "the off interval and second open latency are silent gaps");
    assert!(samples[5_200 * 8 + 800..8_200 * 8].iter().all(|s| *s == 0.0));
    assert_eq!(samples[8_200 * 8], 0.5);
}

/// Navigating to the same slide during a take keeps the narration sealed for that visit.
#[test]
fn same_slide_navigation_keeps_the_takes_narration() {
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.rehearse = true;
    show.current_slide = 0;
    show.slide_start = 2.0;
    show.narration = vec![(0, 8_000, vec![0.1, 0.2])];
    assert!(show.apply(ShowAction::Slide(0), &doc, 5.0));
    assert!(show.narration.iter().any(|(slide, _, samples)| *slide == 0 && samples.len() == 2), "the visit's narration stays");
    assert_eq!(show.slide_start, 2.0, "the narration and timing share one capture interval");
    assert!(show.timings.is_empty(), "a same-slide jump adds no split timing");
}

/// A take's staged narration is capped across slides, not only per slide, so saving a long
/// multi-slide take cannot exhaust process memory and lose the only copy of the take.
#[test]
fn a_take_caps_narration_across_slides() {
    struct SampleMic(u32, Vec<f32>);
    impl deckcraft_media::MicIn for SampleMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (self.0, std::mem::take(&mut self.1))
        }
        fn stop(&mut self) {}
    }
    let session = deckcraft_engine::Session::with_new();
    let doc = session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.mic_ok = true;
    // Another slide already holds all but five samples of the take-wide budget.
    show.narration = vec![(3, 48_000, vec![0.0; super::MAX_TAKE_NARRATION_SAMPLES - 5])];
    let mut mic = SampleMic(8_000, vec![0.25; 800]);
    super::take_narration(Some(&mut mic), &mut show, 0);
    let (_, _, samples) = show.narration.iter().find(|(i, _, _)| *i == 0).expect("the slide's narration");
    assert_eq!(samples.len(), 5, "only the take-wide budget left for this slide is staged");
    assert!(show.narration_cut, "the cut narration is reported");
    let total: usize = show.narration.iter().map(|(_, _, kept)| kept.len()).sum();
    assert_eq!(total, super::MAX_TAKE_NARRATION_SAMPLES, "the take stays within its budget");
}

/// Adding a slide after the recorded slide leaves a staged take valid.
#[test]
fn an_unrelated_slide_addition_keeps_a_staged_take() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.session.execute("slide.new", &json!({})).expect("append a slide");
    app.show = Some(show);
    assert!(app.commit_take_before_save(Some(uid)).is_ok(), "unrelated slide addition does not discard the take");
    assert_eq!(app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(1000));
}

#[test]
fn a_take_with_changed_slides_is_discarded_not_saved() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.session.execute("slide.new", &json!({"at": 0})).expect("the deck's slides changed");
    assert_eq!(super::save_take(&mut app, &mut show, 1.0), super::TakeSave::Discarded);
    assert!(!show.record_view.captured, "the take is discarded, not left staged");
    assert!(app.session.active().unwrap().doc.slides[0].transition.is_none(), "nothing was written to the changed deck");
}

/// Closing the active presentation commits a staged take into it first, so the take cannot be
/// removed together with its owner before it is saved or explicitly discarded.
#[test]
fn closing_a_presentation_commits_the_staged_take_first() {
    let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), Services::default());
    let uid = app.session.active().expect("deck").uid;
    let doc = app.session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.doc_uid = uid;
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    app.show = Some(show);
    app.close_presentation();
    assert_eq!(
        app.session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1000),
        "the take lands in the presentation before it closes"
    );
}

/// A close request on a clean document commits the staged take before the dirty guard sees it,
/// so Save and Don't Save both operate on a document that holds the take.
#[test]
fn closing_commits_a_staged_take_before_the_dirty_guard() {
    let mut harness = harness(deckcraft_engine::Session::with_new(), Services::default());
    let doc = harness.state().session.active().unwrap().doc.clone();
    let mut show = Show::new(&doc, 0, false, false);
    show.record = true;
    show.record_view.captured = true;
    show.timings = vec![(0, 1.0)];
    show.slide_start = 0.0;
    show.last_now = 1.0;
    harness.state_mut().show = Some(show);
    let decision = harness.state_mut().close_decision();
    assert_eq!(decision, craft::ui::shell::embed::CloseDecision::Hold, "the committed take makes the document dirty");
    assert_eq!(
        harness.state().session.active().unwrap().doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
        Some(1000),
        "the take is in the document before any close answer"
    );
    assert!(harness.state().show.is_none(), "the committed show leaves the closing guard to the document");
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

/// Presenter commands wait while the Record "End recording?" confirmation owns the decision, so
/// the presenter window cannot navigate or end the take behind the prompt.
#[test]
fn presenter_commands_wait_for_the_recording_confirmation() {
    use egui_kittest::kittest::Queryable;

    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let mut harness = harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1100.0, 700.0)), |_| {});
    let mut show = Show::new(&doc, 0, false, true);
    show.record = true;
    show.record_view.close_confirm = true;
    harness.state_mut().show = Some(show);
    harness.run_steps(2);
    assert!(harness.query_by_label("Next ▶").is_none(), "the presenter view waits while End recording? is open");
    assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 0);
    harness.state_mut().show.as_mut().unwrap().record_view.close_confirm = false;
    harness.run_steps(2);
    assert!(harness.query_by_label("Next ▶").is_some(), "the presenter view returns once the confirmation closes");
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
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let enter = show.state.goto(&doc, 1);
    assert!(show.apply(enter, &doc, 1.0));
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 1.0, &[], room);
    assert_eq!(show.frames.shown_slide(), Some(1));
    let got = show.frames.current_source(ctx).expect("the prefetched slide is shown");
    let got = &got.image;
    let want = render_frame(&doc, 1, ShowState::timeline(&doc, 1), 0, 0.0, size, vec![], &[], &[], &[], 0, &[], &[], None, None);
    assert_eq!(got.size, want.size);
    assert_eq!(got.pixels, want.pixels);
}

/// A recording preview reveals recorded ink on the slide clock, not animation time, and
/// invalidates its cached frame when the cutoff reaches a stroke.
#[test]
fn recording_preview_reveals_recorded_ink_on_the_slide_clock() {
    let session = deckcraft_engine::Session::with_new();
    let mut doc = (*session.active().unwrap().doc).clone();
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    slide.shapes.clear();
    slide.shapes.push(deckcraft_model::Shape {
        id: ShapeId(70),
        xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 960.0, 540.0)),
        kind: deckcraft_model::ShapeKind::Ink {
            strokes: vec![
                deckcraft_model::InkStroke {
                    points: vec![(100.0, 100.0, 1.0), (400.0, 100.0, 1.0)],
                    color: deckcraft_color::Rgba::rgb(0, 0, 0),
                    width: 24.0,
                    highlighter: false,
                    at_ms: Some(0),
                },
                deckcraft_model::InkStroke {
                    points: vec![(100.0, 300.0, 1.0), (400.0, 300.0, 1.0)],
                    color: deckcraft_color::Rgba::rgb(0, 0, 0),
                    width: 24.0,
                    highlighter: false,
                    at_ms: Some(5000),
                },
            ],
        },
        ..Default::default()
    });
    let doc = std::sync::Arc::new(doc);
    let size = (160, 90);
    let h = harness(session, Services::default());
    let ctx = &h.ctx;
    let mut show = Show::new(&doc, 0, false, false);
    show.recording_preview = true;
    show.slide_start = 0.0;
    show.step_start = 2.0;
    initialize_inline_frames(&mut show, ctx, &h.state().host);
    let media = crate::media::MediaHost::default();
    let room = vec2(size.0 as f32, size.1 as f32) / ctx.pixels_per_point();
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 0.5, &[], room);
    show.frames.run_inline(16);
    let got = show.frames.current_source(ctx).expect("frame");
    let tl = ShowState::timeline(&doc, 0);
    let early = render_frame(&doc, 0, tl.clone(), 0, 0.0, size, vec![], &[], &[], &[], 0, &[], &[], None, Some(500));
    let late = render_frame(&doc, 0, tl, 0, 0.0, size, vec![], &[], &[], &[], 0, &[], &[], None, Some(5000));
    assert_ne!(early.pixels, late.pixels, "the cutoff must change ink visibility");
    assert_eq!(got.image.pixels, early.pixels, "the 5 s stroke is hidden at 0.5 s");
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 5.0, &[], room);
    show.frames.run_inline(16);
    let due = show.frames.current_source(ctx).expect("frame");
    assert_eq!(due.image.pixels, late.pixels, "the cached preview reveals the 5 s stroke once due");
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
    let fast = render_frame(&doc, 0, tl.clone(), 0, 0.25, size, vec![], &[], &[], &[], 0, &[], &[], Some(&back), None);
    let full = render_frame(&doc, 0, tl, 0, 0.25, size, vec![], &[], &[], &[], 0, &[], &[], None, None);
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
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 0.0, &[], room);
    let old = *show.frames.current_texture().expect("the slide left is shown");
    let enter = show.state.goto(&doc, 1);
    assert_eq!(enter, ShowAction::Slide(1));
    assert!(show.apply(enter, &doc, 0.0));
    let tr = show.trans.as_ref().expect("the fade plays");
    assert_eq!(tr.from, Some(0));
    assert_eq!(show.frames.current_texture(), Some(&old), "the transition keeps the frame left on screen");
    assert_eq!(show.frames.shown_slide(), Some(0));
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 0.1, &[], room);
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

/// A recorded Cameo that waits for a click takes it only where it is the topmost shown shape: a
/// picture drawn over it keeps the click, and removing that picture gives the click back.
#[test]
fn a_cameo_under_another_shape_does_not_take_the_click() {
    use super::media::{media_hit, shapes_under_pointer};
    use craft::behavior::kurbo::Point;

    let mut doc = Presentation::default();
    let poster = doc.add_media("poster.png", "image/png", vec![0u8; 8]).expect("poster");
    let clip = doc.add_media("cameo.mp4", "video/mp4", vec![0u8; 16]).expect("clip");
    let picture = |id: u32, at: f64, cameo: Option<deckcraft_model::Cameo>| deckcraft_model::Shape {
        id: ShapeId(id),
        xfrm: Some(deckcraft_geom::Xfrm::new(at, at, 200.0, 200.0)),
        kind: deckcraft_model::ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media: poster, ..Default::default() } },
        geom: deckcraft_model::Geom::Preset { name: "rect".into(), adj: vec![] },
        cameo,
        ..Default::default()
    };
    let waiting = deckcraft_model::Cameo { live: false, recorded: Some(clip), autoplay: false, ..Default::default() };
    // Slide point (150, 150) is inside both boxes: the Cameo and the picture over it.
    let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
    slide.shapes.push(picture(1, 100.0, Some(waiting)));
    slide.shapes.push(picture(2, 110.0, None));
    /// Click at slide point (150, 150) of `doc` and report the clip the click would play. The
    /// click position arrives with the pass (`at`), so a release whose pointer is already gone
    /// hits exactly where the touch pressed.
    fn click(doc: &Presentation) -> Option<(ShapeId, deckcraft_model::MediaClip)> {
        let mut show = Show::new(doc, 0, false, false);
        let at = Point::new(150.0, 150.0);
        let under = shapes_under_pointer(&mut show, doc, at, 0.0);
        media_hit(&mut show, doc, at, under.as_ref())
    }
    assert_eq!(click(&doc).map(|(id, _)| id), None, "the picture over the Cameo keeps the click");
    std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.pop();
    assert_eq!(click(&doc).map(|(id, _)| id), Some(ShapeId(1)), "with the cover gone the Cameo is topmost and takes the click");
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
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 0.0, &[], room);
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::Slide(1));
    assert!(show.apply(a, &doc, 0.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 1.0, &[], room);
    let a = show.state.prev(&doc);
    assert_eq!(a, ShowAction::Slide(0));
    assert!(show.apply(a, &doc, 1.0));
    let tr = show.trans.as_ref().expect("going back plays a transition");
    assert_eq!((tr.kind.as_str(), tr.reverse, tr.from), ("push", true, Some(1)), "B's push, reversed, not A's fade");

    // Forward again: B's own transition, forward.
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 2.0, &[], room);
    let a = show.state.next(&doc);
    assert!(show.apply(a, &doc, 2.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    // A jump to an earlier slide is not Back: the slide's own transition plays.
    let _ = prepare(&mut show, &doc, &media, &mut crate::camera::CameraHost::default(), ctx, 3.0, &[], room);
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
    assert_eq!(std::mem::take(&mut show.media_cues), [(id, "play".to_string(), doc.slides[0].id)]);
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
    assert_eq!(std::mem::take(&mut show.media_cues), [(id, "play".to_string(), doc.slides[0].id)]);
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
    let mut mic = None;
    for presenter in [false, true] {
        for (name, before, command, after, keep) in &rows {
            let mut show = Show::new(&doc, before.slide, false, true);
            show.view = view;
            for digit in before.typed.chars() {
                let command = digits[digit.to_digit(10).unwrap() as usize];
                assert!(run_command(
                    &mut show,
                    &mut mic,
                    &doc,
                    0.0,
                    command,
                    if presenter { ShowWindow::Presenter } else { ShowWindow::Audience },
                    &zoom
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
            let mut tool = ShowTool { show: &mut show, mic: &mut mic, doc: &doc, under: None, out: &mut out };
            for key in [ToolKey::Submit, ToolKey::Cancel, ToolKey::delete(false)] {
                assert!(!tool.key(&key, &mut cx), "the show scope owns {key:?}");
            }
            assert!(out.keep && out.actions.is_empty(), "tool keys cannot enqueue navigation beside the scope's command");
            assert_eq!(read(&show), *before, "tool keys leave command state alone");
            assert_eq!(
                run_command(&mut show, &mut mic, &doc, 1.0, *command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom),
                *keep,
                "{name}, presenter={presenter}"
            );
            assert_eq!(read(&show), *after, "{name}, presenter={presenter}");
        }
        for (number, command) in digits.into_iter().enumerate() {
            let mut show = Show::new(&doc, 0, false, true);
            assert!(run_command(
                &mut show,
                &mut mic,
                &doc,
                1.0,
                command,
                if presenter { ShowWindow::Presenter } else { ShowWindow::Audience },
                &zoom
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
