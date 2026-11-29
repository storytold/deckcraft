//! Ruler and dialog edits map point positions, indents and tab kinds to one engine undo step.

use craft::text::ui::ruler::TextRulerWords;
use craft::ui::runtime::env::Env;
use deckcraft_engine::Session;
use egui::{Modifiers, PointerButton, Pos2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use std::sync::{Arc, OnceLock};

use crate::{Services, SlideApp};

fn drag(h: &mut Harness<'_, SlideApp>, a: Pos2, b: Pos2) {
    drag_with_modifiers(h, a, b, Modifiers::NONE);
}

fn drag_with_modifiers(h: &mut Harness<'_, SlideApp>, a: Pos2, b: Pos2, modifiers: Modifiers) {
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.hover_at(a);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: a, button: PointerButton::Primary, pressed: true, modifiers });
    h.run_steps(1);
    for i in 1..=8 {
        h.event(egui::Event::PointerMoved(a + (b - a) * (i as f32 / 8.0)));
        h.run_steps(1);
    }
    h.event(egui::Event::PointerButton { pos: b, button: PointerButton::Primary, pressed: false, modifiers });
    h.run_steps(2);
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
}

fn click(h: &mut Harness<'_, SlideApp>, at: Pos2) {
    h.hover_at(at);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn ruler(h: &mut Harness<'_, SlideApp>) -> serde_json::Value {
    h.state_mut().session.execute("format.ruler", &json!({})).unwrap()
}

#[test]
fn drag_indents_add_move_and_remove_tabs_on_the_ruler() {
    let _gpu = crate::gpu_lock::gpu_lock();
<<<<<<< HEAD
    let mut h = editing_harness();
    let words = Arc::new(OnceLock::new());
    let resolved_words = words.clone();
    h.ctx.on_end_pass(
        "ruler words",
        Arc::new(move |ui: &mut egui::Ui| {
            resolved_words.get_or_init(|| Env::of(ui).words::<TextRulerWords>());
        }),
    );
    h.run_steps(1);
    let words = words.get().unwrap();
    let initial = ruler(&mut h);
    let (slide, scale) = (h.state().slide_rect().unwrap(), h.state().canvas_scale());
    let x0 = initial["x"].as_f64().unwrap() as f32;
    let rx = |q: f32| slide.min.x + (x0 + q) * scale;
=======
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.textBox", &json!({"rect": [100, 150, 500, 40]})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("text.insert", &json!({"text": "Name\tRole\tTeam"})).unwrap();
    let mut app = SlideApp::new(s, Services::default());
    app.ui.ruler = true;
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
    h.run_steps(3);
    let (slide, k) = (h.state().slide_rect.unwrap(), h.state().canvas_scale);
    let x0 = ruler(&mut h)["x"].as_f64().unwrap() as f32;
    // The horizontal ruler runs along the top of the canvas.
    let top = h.state().canvas_rect.unwrap().min.y;
    let rx = |q: f32| slide.min.x + (x0 + q) * k;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08

    let first = h.get_by_label(words.first_line_indent.as_str()).rect().center();
    drag(&mut h, first, Pos2::new(rx(36.0), first.y));
    let r = ruler(&mut h);
    let first_line = r["marginLeft"].as_f64().unwrap() + r["indent"].as_f64().unwrap();
    assert!(r["indent"].as_f64().unwrap() > initial["indent"].as_f64().unwrap());
    assert!((first_line - 36.0).abs() <= 1.0, "the first marker follows the drop");
    assert_eq!(r["marginLeft"], initial["marginLeft"]);

    let hanging = h.get_by_label(words.hanging_indent.as_str()).rect().center();
    drag(&mut h, hanging, Pos2::new(rx(18.0), hanging.y));
    let r = ruler(&mut h);
    let (left, indent) = (r["marginLeft"].as_f64().unwrap(), r["indent"].as_f64().unwrap());
    assert!((left - 18.0).abs() <= 1.0 && (left + indent - first_line).abs() <= 1.0, "hanging preserves the absolute first line: {r}");

    let strip_y = h.get_by_label(words.left_indent.as_str()).rect().center().y;
    click(&mut h, Pos2::new(rx(144.0), strip_y));
    let r = ruler(&mut h);
    assert_eq!(r["tabs"].as_array().unwrap().len(), initial["tabs"].as_array().unwrap().len() + 1);
    let added = r["tabs"][0]["pos"].as_f64().unwrap() as f32;
    assert!((added - 144.0).abs() <= 1.0);
    let before_move = r["tabs"].clone();
    drag(&mut h, Pos2::new(rx(added), strip_y), Pos2::new(rx(216.0), strip_y));
    let r = ruler(&mut h);
    let moved = r["tabs"][0]["pos"].as_f64().unwrap() as f32;
    assert!(moved > added && (moved - 216.0).abs() <= 1.0);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(ruler(&mut h)["tabs"], before_move, "a tab move is one undo step across both passes");
    h.state_mut().session.execute("edit.redo", &json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state().session.active().unwrap().selection.text.is_some());
    drag(&mut h, Pos2::new(rx(moved), strip_y), Pos2::new(rx(moved), strip_y + 80.0));
    assert_eq!(ruler(&mut h)["tabs"], initial["tabs"], "dragging off removes the stop");

    h.state_mut().session.execute("format.tabs", &json!({"set": [{"pos": 72}, {"pos": 144, "align": "ctr"}, {"pos": 216, "align": "dec"}]})).unwrap();
    h.run_steps(2);
    let before_all = ruler(&mut h)["tabs"].clone();
    drag_with_modifiers(
        &mut h,
        Pos2::new(rx(72.0), strip_y),
        Pos2::new(rx(108.0), strip_y),
        Modifiers { ctrl: true, command: true, ..Modifiers::NONE },
    );
    let after_all = ruler(&mut h)["tabs"].clone();
    assert_eq!(after_all.as_array().unwrap().len(), before_all.as_array().unwrap().len());
    let shift = after_all[0]["pos"].as_f64().unwrap() - before_all[0]["pos"].as_f64().unwrap();
    assert!(shift > 0.0);
    for (before, after) in before_all.as_array().unwrap().iter().zip(after_all.as_array().unwrap()) {
        assert!((after["pos"].as_f64().unwrap() - before["pos"].as_f64().unwrap() - shift).abs() < 0.01);
        assert_eq!(after["align"], before["align"], "moving all stops preserves each kind");
    }
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(ruler(&mut h)["tabs"], before_all, "moving all stops replaces the final vector in one undo step");
}

fn editing_harness() -> Harness<'static, SlideApp> {
<<<<<<< HEAD
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = session.execute("insert.textBox", &json!({"rect": [100, 150, 500, 40]})).unwrap()["id"].as_u64().unwrap();
    session.execute("text.edit", &json!({"id": id})).unwrap();
    session.execute("text.insert", &json!({"text": "Item\t9.50"})).unwrap();
    let mut h = crate::test_harness::harness_with(
        session,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    h.state_mut().ui.ruler = true;
    h.ctx.on_end_pass(
        "ruler commit rerun",
        std::sync::Arc::new(|ui: &mut egui::Ui| {
            if ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("exercise ruler edits across two passes");
            }
        }),
    );
=======
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("insert.textBox", &json!({"rect": [100, 150, 500, 40]})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.edit", &json!({"id": id})).unwrap();
    s.execute("text.insert", &json!({"text": "Item\t9.50"})).unwrap();
    let mut app = SlideApp::new(s, Services::default());
    app.ui.ruler = true;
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
    h
}

#[test]
fn tabs_dialog_sets_clears_and_applies_on_ok() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let mut h = editing_harness();
    h.state_mut().session.execute("format.tabs", &json!({"add": {"pos": 36}})).unwrap();
    let before = ruler(&mut h);
    h.state_mut().open_dialog("tabs", json!({}));
    h.run_steps(3);
    let ctx = h.ctx.clone();
    let new_stop = json!({"position": 144.0, "align": "center", "leader": "none"});
    let default_interval = 36.0;
    crate::dialogs::control(
        h.state_mut(),
        &ctx,
        "ui.dialog.set",
        &json!({"dialog": "top", "field": "stops", "value": [
            {"position": 36.0, "align": "left", "leader": "none"}, new_stop.clone()
        ]}),
    )
    .unwrap()
    .unwrap();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "default_interval", "value": default_interval}))
        .unwrap()
        .unwrap();
    h.run_steps(1);
    assert_eq!(ruler(&mut h), before, "draft stops stay in the dialog until OK");
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "stops", "value": [new_stop.clone()]}))
        .unwrap()
        .unwrap();
    h.run_steps(1);
    h.get_by_label("OK").click();
    h.run_steps(2);
    assert!(!crate::dialogs::modal_open(&ctx));
    let r = ruler(&mut h);
    assert_eq!(r["tabs"].as_array().unwrap().len(), before["tabs"].as_array().unwrap().len());
    assert_eq!(r["tabs"][0]["pos"], new_stop["position"], "dialog point positions survive the app mapping");
    assert_eq!(r["tabs"][0]["align"], "ctr", "the framework Center maps to the engine's center code");
    assert!(r["defaultTab"].as_f64().unwrap() < before["defaultTab"].as_f64().unwrap());
    assert_eq!(r["defaultTab"], json!(default_interval));
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(ruler(&mut h), before, "one undo restores both the stops and the default interval");
}
