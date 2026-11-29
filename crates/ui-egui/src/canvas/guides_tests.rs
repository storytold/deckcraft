//! Guide commits preserve engine indices, round moved positions and ignore hidden guides.

use craft::ui::canvas_controls::CanvasControlWords;
use craft::ui::runtime::env::Env;
use deckcraft_engine::Session;
use egui::{Modifiers, PointerButton, Pos2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use std::sync::{Arc, OnceLock};

use crate::{Services, SlideApp};

fn drag(h: &mut Harness<'_, SlideApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    for step in 1..=10 {
        h.event(egui::Event::PointerMoved(from.lerp(to, step as f32 / 10.0)));
        h.run_steps(1);
    }
    h.event(egui::Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

#[test]
fn turn_guides_on_drag_one_and_drop_it_off_the_slide() {
    let _gpu = crate::gpu_lock::gpu_lock();
<<<<<<< HEAD
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.prefs.snap_to_grid = true;
    let mut h = crate::test_harness::harness_with(
        session,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    let words = Arc::new(OnceLock::new());
    let resolved_words = words.clone();
    h.ctx.on_end_pass(
        "guide commit rerun",
        Arc::new(move |ui: &mut egui::Ui| {
            resolved_words.get_or_init(|| Env::of(ui).words::<CanvasControlWords>());
            if ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("exercise guide commits across two passes");
            }
        }),
    );
=======
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let app = SlideApp::new(s, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1400.0, 900.0))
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
    let words = words.get().unwrap();
    h.state_mut().run("view.guides", json!({"on": true})).unwrap();
    h.run_steps(2);
    let guides = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().doc.guides.clone();
    let before = guides(&h);
    let vertical = before.iter().position(|guide| guide.vertical).unwrap();
    let horizontal = before.iter().position(|guide| !guide.vertical).unwrap();
    let (slide, scale) = (h.state().slide_rect().unwrap(), h.state().canvas_scale());
    let at = |x: f64, y: f64| slide.min + egui::vec2(x as f32 * scale, y as f32 * scale);
    let target = before[vertical].pos - 179.6;
    drag(&mut h, at(before[vertical].pos, 100.0), at(target, 100.0));
    let moved = guides(&h);
    assert!(moved[vertical].pos < before[vertical].pos);
    assert!((moved[vertical].pos - target.round()).abs() < 0.01, "the committed position rounds the drop to whole points");
    assert_eq!(moved[horizontal], before[horizontal], "the key moves only its own engine index");
    assert_eq!(h.state().guide_selection.guides.as_slice(), &[vertical]);

    drag(&mut h, at(700.0, before[horizontal].pos), at(700.0, -30.0));
    let remaining = guides(&h);
    assert_eq!(remaining.len(), before.len() - 1);
    assert!(remaining.iter().all(|guide| guide.vertical));
    assert!(h.query_by_label(words.vertical.as_str()).is_some());
    let on_guide = at(remaining[0].pos, 100.0);
    drag(&mut h, on_guide, on_guide);
    assert_eq!(h.state().guide_selection.guides.as_slice(), &[0]);

    // A click has no geometry edit, even when the stored guide is between whole points.
    h.state_mut().run("guide.move", json!({"index": 0, "pos": target.round() + 0.25})).unwrap();
    h.run_steps(30);
    assert!(h.state().guide_selection.guides.is_empty(), "an external guide edit invalidates the old selection identity");
    let before_click = guides(&h);
    let press = at(before_click[0].pos, 100.0);
    h.event(egui::Event::PointerButton { pos: press, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: press, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(guides(&h), before_click);
    assert_eq!(h.state().guide_selection.guides.as_slice(), &[0]);

    h.state_mut().run("view.guides", json!({"on": false})).unwrap();
    h.run_steps(2);
    assert!(!h.state().session.tool.guides_visible);
    assert!(h.state().guide_selection.guides.is_empty());
    assert!(h.query_by_label(words.vertical.as_str()).is_none());
    drag(&mut h, at(before_click[0].pos, 100.0), at(before_click[0].pos - 80.0, 100.0));
    assert_eq!(guides(&h), before_click, "a hidden guide cannot be grabbed");
}
