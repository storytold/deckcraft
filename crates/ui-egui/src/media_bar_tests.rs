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
<<<<<<< HEAD
    let mut h =
        test_harness::harness_with(s, Services::default(), Harness::builder().with_size(vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
=======
    let app = SlideApp::new(s, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
<<<<<<< HEAD
    let mut h =
        test_harness::harness_with(s, Services::default(), Harness::builder().with_size(vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.state_mut().ui.notes = true;
    h.state_mut().ui.notes_height = 140.0;
=======
    let mut app = SlideApp::new(s, Services::default());
    app.ui.notes = true;
    app.ui.notes_height = 140.0;
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(3);
    let notes = h.query_all_by_role(Role::MultilineTextInput).next().map(|n| n.rect()).expect("the notes field");
    let canvas = h.state().canvas_rect().unwrap();
    assert!(canvas.max.y <= notes.min.y + 1.0, "the notes pane sits under the canvas: {canvas:?} / {notes:?}");
    let d = h.state().session.active().unwrap();
    let x = d.doc.slides[d.selection.slide].shape(id).unwrap().xfrm.unwrap();
    let name = d.doc.slides[d.selection.slide].shape(id).unwrap().name.clone();
    let (slide, k) = (h.state().slide_rect().unwrap(), h.state().canvas_scale());
    let bottom = slide.min.y + (x.y + x.h) as f32 * k;
    let bar_y = bottom + 6.0 + 13.0;
    assert!(bar_y > notes.min.y, "the bar's row ({bar_y}) would fall inside the notes pane (top {})", notes.min.y);

    let bar = h.get_by_role_and_label(Role::Toolbar, name.as_str()).rect();
    // PLAN: plan error: the sheet's intersection filter also selects notes and window paint; FullOutput.shapes lacks component ownership for selecting the media bar's shapes (canvas-w5).
    let shapes: Vec<_> = h.output().shapes.iter().filter(|cs| bar.expand(1.0).contains_rect(cs.shape.visual_bounding_rect())).collect();
    assert!(!shapes.is_empty(), "the bar is still laid out for the selected clip");
    assert!(shapes.iter().all(|cs| cs.clip_rect.max.y <= canvas.max.y + 0.5), "the bar is painted into the notes pane: {shapes:?}");

    // A click where the bar would be lands in the notes field, not on the bar.
    click(&mut h, pos2(slide.min.x + (x.x + x.w / 2.0) as f32 * k, bar_y));
    assert!(h.state().media.status(id).is_none(), "Play was not hit through the notes pane");
    assert!(h.query_all_by_role(Role::MultilineTextInput).any(|n| n.is_focused()), "the notes field took the click");
}
