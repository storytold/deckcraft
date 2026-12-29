//! Media-bar presses belong to the editor controls through release, and canvas clipping keeps
//! those controls from painting or taking input in the speaker notes.

use std::sync::Arc;

// PLAN: plan error: crates/ui-egui/Cargo.toml lacks the craft timeline feature required by TransportWords (shell-w11).
use craft::timeline::ui::TransportWords;
use craft::ui::runtime::env::Env;
use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
use egui::{Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp, test_harness};

/// 16-bit mono WAV of silence, `secs` long at 8 kHz.
fn wav(secs: f64) -> Vec<u8> {
    let data = vec![0u8; (8_000.0 * secs) as usize * 2];
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32.to_le_bytes(), [1, 0, 1, 0], 8_000u32.to_le_bytes(), 16_000u32.to_le_bytes(), [2, 0, 16, 0]] {
        b.extend_from_slice(&v);
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    b
}

fn click(h: &mut Harness<'_, SlideApp>, p: Pos2) {
    h.hover_at(p);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

#[test]
fn play_on_the_editor_media_bar_plays_the_selected_clip() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let r = s.execute("insert.audio", &json!({"name": "tone.wav", "data": deckcraft_engine::cmd::base64_encode(&wav(2.0))})).unwrap();
    let id = ShapeId(r["id"].as_u64().unwrap() as u32);
    let mut h =
        test_harness::harness_with(s, Services::default(), Harness::builder().with_size(vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.run_steps(3);
    let d = h.state().session.active().unwrap();
    assert_eq!(d.selection.shapes, vec![id], "the inserted clip is selected");
    let name = d.doc.slides[d.selection.slide].shape(id).unwrap().name.clone();
    let words = h.ctx.root_ui(|ui| Env::of(ui).words::<TransportWords>());
    let play = h.get_by_role_and_label(egui::accesskit::Role::Button, words.play_pause_media.as_str()).rect().center();
    assert!(h.state().media.status(id).is_none());

    // Replaying layout in the release frame must not replay Play as Pause.
    h.ctx.on_end_pass(
        "media bar second pass",
        Arc::new(|ui| {
            if ui.ctx().current_pass_index() == 0 && ui.input(|i| i.pointer.any_released()) {
                ui.ctx().request_discard("media bar activation with a second layout pass");
            }
        }),
    );
    h.hover_at(play);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: play, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![id], "the Play press belongs to the controls");
    assert!(!h.state().session.tool.dragging(), "the Play press must not begin a canvas gesture");
    h.event(egui::Event::PointerButton { pos: play, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!(h.state().media.status(id).is_some(), "Play starts the clip");
    assert!(h.state().media.is_playing(id), "a second pass did not toggle playback back off");
    assert_eq!(h.state().media.owner(id), Some(crate::media::Owner::Editor));
    let d = h.state().session.active().unwrap();
    assert_eq!(d.selection.shapes, vec![id], "the click did not reach the slide behind the bar");
    assert!(!h.state().session.tool.dragging());

    let bar = h.get_by_role_and_label(egui::accesskit::Role::Toolbar, name.as_str()).rect();
    let forward = h.get_by_role_and_label(egui::accesskit::Role::Button, words.forward_quarter.as_str()).rect();
    let track = h.get_by_role_and_label(egui::accesskit::Role::Slider, words.seek.as_str()).rect();
    let gap = pos2((forward.max.x + track.min.x) / 2.0, bar.center().y);
    assert!(forward.max.x < gap.x && gap.x < track.min.x && bar.contains(gap), "the click is on empty bar space");
    click(&mut h, gap);
    assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![id]);
    assert!(!h.state().session.tool.dragging(), "the bar background owns its press through release");
}

/// #1922: a bar below a clip at the slide's bottom edge must respect the canvas clip so that
/// speaker notes retain their paint and input area.
#[test]
fn the_media_bar_never_paints_or_clicks_into_the_notes_pane() {
    use egui::accesskit::Role;
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let r = s.execute("insert.audio", &json!({"name": "tone.wav", "data": deckcraft_engine::cmd::base64_encode(&wav(2.0))})).unwrap();
    let id = ShapeId(r["id"].as_u64().unwrap() as u32);
    // Dragged across the bottom edge of the slide, onto the pasteboard.
    let h_slide = s.doc().unwrap().doc.slide_size.height;
    s.execute("shape.setBounds", &json!({"ids": [id.0], "x": 300.0, "y": h_slide - 10.0, "w": 120.0, "h": 60.0})).unwrap();
    let mut h =
        test_harness::harness_with(s, Services::default(), Harness::builder().with_size(vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.state_mut().ui.notes = true;
    h.state_mut().ui.notes_height = 140.0;
    h.run_steps(3);
    let notes = h.query_all_by_role(Role::MultilineTextInput).next().map(|n| n.rect()).expect("the notes field");
    let canvas = h.state().canvas_rect().unwrap();
    assert!(canvas.max.y <= notes.min.y + 1.0, "the notes pane sits under the canvas: {canvas:?} / {notes:?}");
    let d = h.state().session.active().unwrap();
    let x = d.doc.slides[d.selection.slide].shape(id).unwrap().xfrm.unwrap();
    let name = d.doc.slides[d.selection.slide].shape(id).unwrap().name.clone();
    let (slide, k) = (h.state().slide_rect().unwrap(), h.state().canvas_scale());
    let clip_top = slide.min + vec2((x.x + x.w / 2.0) as f32, x.y as f32) * k;
    assert!(canvas.contains(clip_top), "the clip's top {clip_top:?} should be visible in {canvas:?}");

    let toolbar = h.get_by_role_and_label(Role::Toolbar, name.as_str());
    let bar = test_harness::layout_rect(&h.ctx, toolbar);
    let visible = toolbar.rect();
    // An empty parent clip collapses the accessible bounds to the centre of the laid-out bar.
    let overlap = bar.intersect(canvas);
    let expected = if overlap.is_positive() { overlap } else { egui::Rect::from_center_size(bar.center(), egui::Vec2::ZERO) };
    assert_eq!(visible, expected, "accessible bounds for bar {bar:?} clipped by {canvas:?}");
    // Match the bar's own paint before clipping, excluding the notes and window backgrounds.
    let shapes: Vec<_> = h.output().shapes.iter().filter(|cs| bar.expand(1.0).contains_rect(cs.shape.visual_bounding_rect())).collect();
    assert!(
        shapes.iter().any(|cs| cs.shape.visual_bounding_rect().is_positive()),
        "expected paint for the selected clip's bar {bar:?}, visible bounds {visible:?}"
    );
    assert!(shapes.iter().all(|cs| cs.clip_rect.max.y <= canvas.max.y + 0.5), "the bar is painted into the notes pane: {shapes:?}");

    // Press where Play itself would be without the canvas clip.
    let words = h.ctx.root_ui(|ui| Env::of(ui).words::<TransportWords>());
    let play = test_harness::layout_rect(&h.ctx, h.get_by_role_and_label(Role::Button, words.play_pause_media.as_str())).center();
    assert!(bar.contains(play) && notes.contains(play), "Play at {play:?} must overlap the bar {bar:?} and notes {notes:?}");
    click(&mut h, play);
    assert!(h.state().media.status(id).is_none(), "Play was not hit through the notes pane");
    assert!(h.query_all_by_role(Role::MultilineTextInput).any(|n| n.is_focused()), "the notes field took the click");
}

/// A blank slide holding a 2 s audio clip (selected, as inserted) and a rectangle beside it.
fn clip_and_rect() -> (Harness<'static, SlideApp>, ShapeId, ShapeId) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [600.0, 60.0, 120.0, 80.0]})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("insert.audio", &json!({"name": "tone.wav", "data": deckcraft_engine::cmd::base64_encode(&wav(2.0))})).unwrap();
    let id = ShapeId(r["id"].as_u64().unwrap() as u32);
    let mut h =
        test_harness::harness_with(s, Services::default(), Harness::builder().with_size(vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.run_steps(3);
    (h, id, ShapeId(rect as u32))
}

/// Where the clip's bar's Play button is on screen (the bar must be showing).
fn play_button(h: &Harness<'_, SlideApp>) -> Pos2 {
    let words = h.ctx.root_ui(|ui| Env::of(ui).words::<TransportWords>());
    h.get_by_role_and_label(egui::accesskit::Role::Button, words.play_pause_media.as_str()).rect().center()
}

fn select(h: &mut Harness<'_, SlideApp>, ids: &[ShapeId]) {
    let ids: Vec<u32> = ids.iter().map(|i| i.0).collect();
    h.state_mut().run("edit.select", json!({"ids": ids})).unwrap();
    h.run_steps(2);
}

fn bar_shown(h: &Harness<'_, SlideApp>) -> bool {
    let words = h.ctx.root_ui(|ui| Env::of(ui).words::<TransportWords>());
    h.query_by_role_and_label(egui::accesskit::Role::Button, words.play_pause_media.as_str()).is_some()
}

/// #2328: as in PowerPoint, clicking off a playing clip stops it and its bar goes; a clip kept
/// in a larger selection plays on; selecting it again doesn't resume it.
#[test]
fn deselecting_a_playing_clip_stops_it_and_hides_its_bar() {
    let (mut h, id, rect) = clip_and_rect();
    let play = play_button(&h);
    click(&mut h, play);
    assert!(h.state().media.is_playing(id), "Play starts the clip");
    select(&mut h, &[id, rect]);
    assert!(h.state().media.is_playing(id), "still selected along with another shape: it plays on");
    // Away from the clip, so the bar would show only because the clip has a voice.
    h.hover_at(pos2(5.0, 895.0));
    select(&mut h, &[rect]);
    assert!(h.state().media.status(id).is_none(), "deselected: stopped");
    assert!(!bar_shown(&h), "and its bar is gone");
    select(&mut h, &[id]);
    assert!(h.state().media.status(id).is_none(), "selecting it again does not resume a paused position");
}

/// #2328: a clip played without selecting it (media.play from the CLI or MCP) plays on until the
/// selection changes.
#[test]
fn a_clip_played_without_selecting_it_plays_until_the_selection_changes() {
    let (mut h, id, rect) = clip_and_rect();
    select(&mut h, &[]);
    h.state_mut().run("media.play", json!({"id": id.0})).unwrap();
    h.run_steps(3);
    assert!(h.state().media.is_playing(id), "plays with nothing selected");
    select(&mut h, &[rect]);
    assert!(h.state().media.status(id).is_none(), "a selection change stops it");
}

/// #2328: the bar of a clip under the pointer plays it, and selects it, so clicking off it then
/// stops it as for a clip selected first.
#[test]
fn the_bar_of_an_unselected_clip_selects_it() {
    let (mut h, id, _) = clip_and_rect();
    // Wider than its bar, so the bar's Play button is under the clip: the hover bar shows only
    // while the pointer is within the clip's width.
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let sh = deckcraft_model::find_shape_mut(&mut std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shapes, id).unwrap();
            sh.xfrm = Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 100.0));
            Ok(())
        })
        .unwrap();
    select(&mut h, &[]);
    // The bar shows for the clip under the pointer.
    let d = h.state().session.active().unwrap();
    let x = d.doc.slides[d.selection.slide].shape(id).unwrap().xfrm.unwrap();
    let (slide, k) = (h.state().slide_rect().unwrap(), h.state().canvas_scale());
    h.hover_at(pos2(slide.min.x + (x.x + x.w / 2.0) as f32 * k, slide.min.y + (x.y + x.h / 2.0) as f32 * k));
    h.run_steps(2);
    let play = play_button(&h);
    click(&mut h, play);
    assert!(h.state().media.is_playing(id), "the bar plays the clip");
    assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![id], "and selects it");
}

/// #2329: leaving the slide stops the clip, also when the next slide has a clip with the same
/// shape id (shape ids of a .pptx repeat from slide to slide). Played with nothing selected, so
/// the slide change alone has to stop it: moving to another slide also clears the selection,
/// which stops a selected clip anyway (#2328).
#[test]
fn changing_slides_stops_a_clip_even_with_the_same_id_on_the_next_slide() {
    let (mut h, id, _) = clip_and_rect();
    select(&mut h, &[]);
    h.state_mut().run("media.play", json!({"id": id.0})).unwrap();
    h.run_steps(3);
    assert!(h.state().media.is_playing(id));
    h.state_mut().run("slide.new", json!({"layout": "blank"})).unwrap();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let same = doc.slides[sel.slide - 1].shapes.iter().find(|x| x.id == id).cloned().unwrap();
            std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shapes.push(same);
            Ok(())
        })
        .unwrap();
    h.run_steps(3);
    assert!(h.state().session.active().unwrap().selection.shapes.is_empty(), "the selection stayed empty");
    assert!(h.state().media.status(id).is_none(), "the first slide's clip stopped");
}

/// A script or MCP client that changes the slide and starts a clip before the next frame keeps
/// that playback: a clip is judged against the slide and selection it started with.
#[test]
fn a_clip_played_in_the_same_batch_as_a_slide_change_keeps_playing() {
    let (mut h, id, _) = clip_and_rect();
    h.state_mut().run("slide.new", json!({"layout": "blank"})).unwrap();
    h.run_steps(2);
    // Back to the clip's slide and play it, with no frame in between.
    let back = h.state().session.active().unwrap().selection.slide - 1;
    h.state_mut().run("slide.go", json!({"index": back})).unwrap();
    h.state_mut().run("media.play", json!({"id": id.0})).unwrap();
    h.run_steps(3);
    assert!(h.state().media.is_playing(id), "the clip plays");
}

/// A script or MCP client that starts a clip and then changes slide before the UI handles the
/// play: the play is measured from the slide it was issued on, so the clip stops, and a clip with
/// the same shape id on the new slide isn't started in its place. Through the session, as the
/// control channel's keys run, so the play is still queued when the slide changes.
#[test]
fn a_clip_played_then_left_in_the_same_batch_stops() {
    let (mut h, id, _) = clip_and_rect();
    select(&mut h, &[]);
    h.state_mut().session.execute("media.play", &json!({"id": id.0})).unwrap();
    h.state_mut().session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let same = doc.slides[sel.slide - 1].shapes.iter().find(|x| x.id == id).cloned().unwrap();
            std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shapes.push(same);
            Ok(())
        })
        .unwrap();
    h.run_steps(3);
    assert!(h.state().media.status(id).is_none(), "nothing plays after leaving the clip's slide");
}

/// A script that plays the selected clip and then selects another shape before the UI handles
/// the play: the play is measured from the selection it was issued with, so the clip stops.
#[test]
fn a_clip_played_then_deselected_in_the_same_batch_stops() {
    let (mut h, id, rect) = clip_and_rect();
    select(&mut h, &[id]);
    h.state_mut().session.execute("media.play", &json!({"id": id.0})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [rect.0]})).unwrap();
    h.run_steps(3);
    assert!(h.state().media.status(id).is_none(), "deselected before the play was handled: stopped");
}

/// A clip played with nothing selected, then selected and deselected, stops at the deselection,
/// although the selection is back where it was when the clip started.
#[test]
fn selecting_then_deselecting_a_clip_played_unselected_stops_it() {
    let (mut h, id, _) = clip_and_rect();
    select(&mut h, &[]);
    h.state_mut().run("media.play", json!({"id": id.0})).unwrap();
    h.run_steps(3);
    select(&mut h, &[id]);
    assert!(h.state().media.is_playing(id), "selecting it keeps it playing");
    select(&mut h, &[]);
    assert!(h.state().media.status(id).is_none(), "deselecting it stops it");
}

/// A clip started from its bar, then a slide change before the next frame's media tick: the clip
/// is measured from the slide it was started on, so it stops even when the new slide has a clip
/// with the same shape id.
#[test]
fn a_clip_started_from_its_bar_stops_on_a_slide_change_in_the_same_frame() {
    let (mut h, id, _) = clip_and_rect();
    let play = play_button(&h);
    h.hover_at(play);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: play, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: play, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    // This frame's ui() starts the clip; the slide changes before the next frame's media tick.
    h.run_steps(1);
    assert!(h.state().media.status(id).is_some(), "the bar started the clip");
    h.state_mut().run("slide.new", json!({"layout": "blank"})).unwrap();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let same = doc.slides[sel.slide - 1].shapes.iter().find(|x| x.id == id).cloned().unwrap();
            std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shapes.push(same);
            Ok(())
        })
        .unwrap();
    h.run_steps(3);
    assert!(h.state().media.status(id).is_none(), "leaving its slide stopped it");
}
