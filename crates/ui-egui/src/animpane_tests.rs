//! The Animation Pane's advanced timeline driven with the mouse: dragging a bar changes the
//! delay, dragging its right edge changes the duration, each one undoable command.

use deckcraft_engine::Session;
use egui::Pos2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// A blank slide with two shapes: Fade on click (1 s), then Zoom after previous (2 s).
fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    for (i, (effect, start, dur)) in [("fade", "onClick", 1000), ("zoom", "afterPrevious", 2000)].iter().enumerate() {
        let id =
            s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0 + 200.0 * i as f64, 80, 150, 100]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        s.execute("animation.add", &json!({"effect": effect, "start": start, "duration": dur})).unwrap();
    }
    let mut h = crate::test_harness::harness_with(
        s,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    // The command opens Pane::Task("animation") through the editor's pane host.
    h.state_mut().run("view.pane", json!({"pane": "animation"})).unwrap();
    h.run_steps(3);
    h
}

fn timing(h: &Harness<'_, SlideApp>, i: usize) -> (u32, u32) {
    let a = &h.state().session.active().unwrap().current_slide().unwrap().animations[i];
    (a.delay_ms, a.duration_ms)
}

fn drag(h: &mut Harness<'_, SlideApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
    h.drop_at(to);
    h.run_steps(3);
}

#[test]
fn after_previous_bar_starts_where_the_first_ends() {
    let h = harness();
    let a = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 1").rect();
    let b = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2").rect();
    assert!((b.left() - a.right()).abs() < 1.5, "{a:?} {b:?}");
    assert!((b.width() - 2.0 * a.width()).abs() < 1.5, "2 s bar twice the 1 s bar");
}

#[test]
fn a_long_name_keeps_the_timeline_column() {
    let mut h = harness();
    let before = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 1").rect();
    let id = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().run("shape.rename", json!({"id": id, "name": "Aurora borealis over the northern lakes at midnight in winter"})).unwrap();
    h.run_steps(3);
    let after = h.query_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 1").map(|node| node.rect());
    assert!(after.is_some_and(|after| after.width() >= before.width() - 0.5), "{before:?} {after:?}");
}

#[test]
fn dragging_a_bar_sets_the_delay_and_undoes() {
    let mut h = harness();
    let before = timing(&h, 0);
    let a = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 1").rect();
    // A click without a drag is not a timing edit.
    drag(&mut h, a.center(), a.center());
    assert_eq!(timing(&h, 0), before);
    // Separate the click from the next press so it is not a double click.
    h.run_steps(60);
    let fraction = 0.5;
    drag(&mut h, a.center(), a.center() + egui::vec2(a.width() * fraction, 0.0));
    let changed = timing(&h, 0);
    assert_eq!(changed.0 - before.0, (before.1 as f32 * fraction) as u32);
    assert_eq!(changed.1, before.1);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(timing(&h, 0), before);
}

#[test]
fn dragging_the_edge_sets_the_duration() {
    let mut h = harness();
    let before = timing(&h, 1);
    let b = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2").rect();
    let edge = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2 end").rect().center();
    drag(&mut h, edge, edge - egui::vec2(b.width() / 2.0, 0.0));
    assert_eq!(timing(&h, 1), (before.0, before.1 / 2));

    h.state_mut().session.execute("animation.timing", &json!({"index": 1, "duration": before.1, "repeat": 2})).unwrap();
    h.run_steps(2);
    let repeated = timing(&h, 1);
    let b = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2").rect();
    let edge = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2 end").rect().center();
    // Half the displayed four-second span is one second per iteration.
    drag(&mut h, edge, edge - egui::vec2(b.width() / 2.0, 0.0));
    assert_eq!(timing(&h, 1), (repeated.0, repeated.1 / 2));

    let shortened = timing(&h, 1);
    let b = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2").rect();
    let edge = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 2 end").rect().center();
    let least = crate::animtimeline::MIN_DURATION_MS;
    let span_ms = shortened.1 * 2;
    let target = egui::pos2(b.left() + b.width() * least as f32 / span_ms as f32, edge.y);
    drag(&mut h, edge, target);
    assert_eq!(timing(&h, 1), (before.0, least));
}

/// Seconds on the play-all clock where the canvas preview is, right after the pane's play button.
fn play(h: &mut Harness<'_, SlideApp>, label: &str) -> f64 {
    h.get_by_label(label).click();
    h.run_steps(2);
    let (_, at, _) = h.state().anim_preview_report().expect("preview running");
    h.state_mut().stop_anim_preview();
    h.run_steps(1);
    at
}

#[test]
fn play_from_starts_at_the_selected_effect() {
    let mut h = harness();
    // The harness leaves the zoomed shape selected: its effect starts once the 1 s fade is over.
    let at = play(&mut h, "▶ Play From");
    assert!((1.0..1.1).contains(&at), "{at}");
    let (shape, tl) = {
        let st = h.state().session.active().unwrap();
        let slide = st.current_slide().unwrap();
        (slide.animations[0].shape, deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height))
    };
    assert!(tl.state_at(shape, None, at).visible, "the faded-in shape is already on the slide");

    h.state_mut().session.execute("edit.deselect", &json!({})).unwrap();
    h.run_steps(2);
    assert!(play(&mut h, "▶ Play All") < 0.1);
}

#[test]
fn play_from_follows_the_effect_clicked_in_the_pane() {
    let mut h = harness();
    // A second effect on the first shape, after the zoom: 3 s into the sequence.
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("edit.select", &json!({"ids": [first]})).unwrap();
    h.state_mut().session.execute("animation.add", &json!({"effect": "pulse", "start": "afterPrevious", "duration": 1000})).unwrap();
    h.run_steps(2);
    // The row of the pulse, left of its bar.
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 3").rect();
    let row = egui::pos2(bar.left() - 20.0, bar.center().y);
    h.hover_at(row);
    h.run_steps(1);
    h.drag_at(row);
    h.run_steps(1);
    h.drop_at(row);
    h.run_steps(2);
    let at = play(&mut h, "▶ Play From");
    assert!((3.0..3.1).contains(&at), "plays from the clicked row, not the shape's first effect: {at}");
}

/// Clicks the pane row of effect `n` (1-based), left of its timing bar, with `button`.
fn click_row(h: &mut Harness<'_, SlideApp>, n: usize, button: egui::PointerButton) {
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, &format!("Timing bar {n}")).rect();
    let pos = egui::pos2(bar.left() - 20.0, bar.center().y);
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::default() });
        h.run_steps(1);
    }
    h.run_steps(2);
}

#[test]
fn moving_an_effect_forgets_the_clicked_row() {
    let mut h = harness();
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("edit.select", &json!({"ids": [first]})).unwrap();
    for effect in ["pulse", "spin"] {
        h.state_mut().session.execute("animation.add", &json!({"effect": effect, "start": "afterPrevious", "duration": 1000})).unwrap();
    }
    h.run_steps(2);
    // Fade, zoom, pulse, spin: pick the pulse, then move it below the spin.
    click_row(&mut h, 3, egui::PointerButton::Primary);
    click_row(&mut h, 3, egui::PointerButton::Secondary);
    h.get_by_label("Move Down").click();
    h.run_steps(3);
    let effects: Vec<String> = h.state().session.active().unwrap().current_slide().unwrap().animations.iter().map(|a| a.effect.clone()).collect();
    assert_eq!(effects[2..], ["spin", "pulse"]);
    let at = play(&mut h, "▶ Play From");
    assert!(at < 0.1, "back to the shape's first effect, not the spin now in that row: {at}");
}

#[test]
fn play_from_skips_a_triggered_effect() {
    let mut h = harness();
    // The zoomed shape's first effect becomes triggered by the faded shape; its second effect,
    // after the 1 s fade, is still on the click sequence.
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("animation.timing", &json!({"index": 1, "trigger": first})).unwrap();
    h.state_mut().session.execute("animation.add", &json!({"effect": "pulse", "start": "afterPrevious", "duration": 1000})).unwrap();
    h.run_steps(2);
    let at = play(&mut h, "▶ Play From");
    assert!((1.0..1.1).contains(&at), "from the shape's first effect on the click sequence: {at}");
    // A clicked triggered row falls back the same way.
    click_row(&mut h, 2, egui::PointerButton::Primary);
    let at = play(&mut h, "▶ Play From");
    assert!((1.0..1.1).contains(&at), "{at}");
}

#[test]
fn preview_rejects_a_from_that_is_not_an_effect_index() {
    let mut h = harness();
    for from in [json!("1"), json!(-1), json!(1.5)] {
        assert!(h.state_mut().run("animation.preview", json!({"from": from})).is_err(), "{from}");
        assert!(h.state().anim_preview_report().is_none(), "{from}");
    }
    assert_eq!(h.state_mut().run("animation.preview", json!({"from": 1})).unwrap()["from"], 1.0);
}

/// #1725: deleting an animation in the Animation Pane removes the animation effect,
/// never deleting the underlying shape on the slide.
#[test]
fn deleting_an_animation_in_the_pane_removes_animation_and_keeps_shape() {
    let mut h = harness();
    let shape_count_before = h.state().session.active().unwrap().current_slide().unwrap().shapes.len();
    let anim_count_before = h.state().session.active().unwrap().current_slide().unwrap().animations.len();
    assert_eq!(anim_count_before, 2);

    // Click effect 1 in the Animation Pane to select it.
    click_row(&mut h, 1, egui::PointerButton::Primary);

    // Press Delete on the keyboard.
    h.key_press(egui::Key::Delete);
    h.run_steps(2);

    let slide = h.state().session.active().unwrap().current_slide().unwrap();
    // The animation is removed.
    assert_eq!(slide.animations.len(), 1);
    // The shape itself is NOT deleted!
    assert_eq!(slide.shapes.len(), shape_count_before);
}

/// #1725: consecutive Delete keypresses in the Animation Pane remove remaining animations
/// sequentially and keep the shape intact.
#[test]
fn consecutive_delete_in_the_pane_removes_all_animations_and_keeps_shape() {
    let mut h = harness();
    let shape_count_before = h.state().session.active().unwrap().current_slide().unwrap().shapes.len();
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().animations.len(), 2);

    // Select the first animation.
    click_row(&mut h, 1, egui::PointerButton::Primary);

    // First delete removes effect 1.
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().animations.len(), 1);
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), shape_count_before);

    // Second delete removes the second effect.
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().animations.len(), 0);
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), shape_count_before);
}

/// #1725 review: a held Delete keeps repeating after the last effect is removed. Those repeats
/// stay with the pane until the key is released; they never reach the slide and delete the shape.
#[test]
fn held_delete_repeats_after_the_last_animation_do_not_delete_the_shape() {
    let mut h = harness();
    // The framework suppresses shortcut repeats by default; exercise its repeat-enabled route.
    h.state_mut().root.shortcuts_repeat = true;
    let shapes = h.state().session.active().unwrap().current_slide().unwrap().shapes.len();
    click_row(&mut h, 1, egui::PointerButton::Primary);
    let key = |pressed, repeat| egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat, modifiers: egui::Modifiers::NONE };
    // Press, then repeats while held: two effects go, the rest of the repeats are swallowed.
    h.event(key(true, false));
    h.run_steps(1);
    for _ in 0..4 {
        h.event(key(true, true));
        h.run_steps(1);
    }
    let slide = h.state().session.active().unwrap().current_slide().unwrap();
    assert_eq!(slide.animations.len(), 0, "both effects removed");
    assert_eq!(slide.shapes.len(), shapes, "the shape survived the repeats");
    assert!(!h.state().session.active().unwrap().selection.shapes.is_empty(), "and stays selected");
    // Release then fresh presses, including the other deletion key, still belong to the empty pane.
    h.event(key(false, false));
    h.run_steps(1);
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        h.key_press(key);
        h.run_steps(2);
        assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), shapes, "the empty pane keeps ownership");
    }
}

/// The sole effect's removal cannot hand a fresh deletion press to the selected object.
#[test]
fn fresh_delete_after_removing_the_sole_effect_keeps_the_object() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut h = harness();
        h.state_mut().run("animation.remove", json!({"index": 1})).unwrap();
        h.run_steps(2);
        click_row(&mut h, 1, egui::PointerButton::Primary);
        let id = h.state().session.active().unwrap().selection.shapes[0];
        for _ in 0..3 {
            h.key_press(key);
            h.run_steps(2);
            let st = h.state().session.active().unwrap();
            assert!(st.current_slide().unwrap().animations.is_empty());
            assert!(st.shape(id).is_some(), "press/release/fresh press stays in the empty pane: {key:?}");
        }
        // An explicit same-object selection on another surface relinquishes pane ownership.
        h.state_mut().run("edit.select", json!({"ids": [id.0]})).unwrap();
        h.key_press(key);
        h.run_steps(2);
        assert!(h.state().session.active().unwrap().shape(id).is_none());
    }
}

/// Raw presses let regressions keep a key held across input-route changes.
fn delete_event(key: egui::Key, pressed: bool, repeat: bool) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed, repeat, modifiers: egui::Modifiers::NONE }
}

/// A fast tap may arrive as a press and release in one input pass, with no later release event.
#[test]
fn batched_delete_taps_do_not_keep_ownership_after_leaving_the_pane() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut h = harness();
        click_row(&mut h, 1, egui::PointerButton::Primary);
        let shapes = h.state().session.active().unwrap().current_slide().unwrap().shapes.len();
        h.event(delete_event(key, true, false));
        h.event(delete_event(key, false, false));
        h.run_steps(2);
        let slide = h.state().session.active().unwrap().current_slide().unwrap();
        assert_eq!(slide.animations.len(), 1, "the tap removes one effect");
        assert_eq!(slide.shapes.len(), shapes, "the tap keeps the object");
        h.state_mut().run("view.pane", json!({"pane": "selection"})).unwrap();
        h.key_press(key);
        h.run_steps(2);
        assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), shapes - 1, "{key:?}: a fresh press reaches the slide");
    }
}

/// App-scope commands can share a pass with a different deletion key's press or repeat.
#[test]
fn fired_delete_latches_only_its_own_key() {
    use craft::ui::runtime::commands::{CommandRef, FirePhase, FireSource, Fired};

    for (key, other) in [(egui::Key::Delete, egui::Key::Backspace), (egui::Key::Backspace, egui::Key::Delete), (egui::Key::K, egui::Key::Backspace)] {
        let mut h = harness();
        click_row(&mut h, 1, egui::PointerButton::Primary);
        let shapes = h.state().session.active().unwrap().current_slide().unwrap().shapes.len();
        let ctx = egui::Context::default();
        let mut fired = Fired::new(CommandRef::new("edit.delete"), FireSource::Key, FirePhase::Press, 0.0);
        fired.place = Some(0);
        ctx.run_ui(egui::RawInput { events: vec![delete_event(key, true, false), delete_event(other, true, true)], ..Default::default() }, |ui| {
            let ctx = ui.ctx();
            // The runtime withdraws consumed shortcuts from egui's mutable event list.
            ctx.input_mut(|input| input.events.clear());
            h.state_mut().fire(ctx, &fired);
        })
        .drop_without_applying_deltas();
        assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().animations.len(), 1, "the command removes an effect");
        h.state_mut().run("view.pane", json!({"pane": "selection"})).unwrap();
        if key != egui::Key::K {
            fired.phase = FirePhase::Repeat;
            ctx.run_ui(egui::RawInput { events: vec![delete_event(key, true, true)], ..Default::default() }, |ui| {
                ui.ctx().input_mut(|input| input.events.clear());
                h.state_mut().fire(ui.ctx(), &fired);
            })
            .drop_without_applying_deltas();
            assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), shapes, "{key:?}: its repeat stays with the pane");
        }
        fired.phase = FirePhase::Press;
        ctx.run_ui(egui::RawInput { events: vec![delete_event(other, true, false)], ..Default::default() }, |ui| {
            ui.ctx().input_mut(|input| input.events.clear());
            h.state_mut().fire(ui.ctx(), &fired);
        })
        .drop_without_applying_deltas();
        assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), shapes - 1, "{key:?}: the other key was not latched");
    }
}

/// A release belongs to the held key even when a different UI surface owns input.
#[test]
fn routed_away_releases_allow_fresh_delete_presses() {
    #[derive(Debug)]
    enum Route {
        Field,
        Modal,
        Palette,
        File,
    }
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        for route in [Route::Field, Route::Modal, Route::Palette, Route::File] {
            let mut h = harness();
            // This scenario removes both effects before routing the held key's release away.
            h.state_mut().root.shortcuts_repeat = true;
            click_row(&mut h, 1, egui::PointerButton::Primary);
            h.event(delete_event(key, true, false));
            h.run_steps(1);
            h.event(delete_event(key, true, true));
            h.run_steps(1);
            assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().animations.len(), 0);
            match route {
                Route::Field => {
                    h.state_mut().ui.pane = None;
                    h.run_steps(2);
                    h.get_by_role_and_label(egui::accesskit::Role::MultilineTextInput, "Notes").click();
                    h.run_steps(2);
                    assert!(craft::ui::runtime::focus::has_any(&h.ctx));
                }
                Route::Modal => h.state_mut().open_dialog("about", json!({})),
                Route::Palette => h.state_mut().palette_open = true,
                Route::File => h.state_mut().open_backstage(crate::backstage::Page::Home),
            }
            h.event(delete_event(key, false, false));
            h.run_steps(1);
            if crate::dialogs::modal_open(&h.ctx) {
                let ctx = h.ctx.clone();
                crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.close", &json!({})).unwrap().unwrap();
            }
            h.state_mut().palette_open = false;
            h.state_mut().close_backstage();
            h.state_mut().ui.pane = None;
            // DialogHost queues close_by_id; let it close before sending a fresh canvas key.
            h.run_steps(2);
            assert!(!crate::dialogs::modal_open(&h.ctx));
            if let Some(id) = h.ctx.memory(|m| m.focused()) {
                h.ctx.memory_mut(|m| m.surrender_focus(id));
            }
            h.key_press(key);
            h.run_steps(2);
            assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), 1, "{route:?}: {key:?}");
        }
    }
}

/// Releasing Delete must not relinquish a Backspace that is still held (and vice versa).
#[test]
fn releasing_one_delete_key_keeps_the_other_keys_repeats_in_the_pane() {
    for routed_away in [false, true] {
        for (released, held) in [(egui::Key::Delete, egui::Key::Backspace), (egui::Key::Backspace, egui::Key::Delete)] {
            let mut h = harness();
            click_row(&mut h, 1, egui::PointerButton::Primary);
            for key in [released, held] {
                h.event(delete_event(key, true, false));
                h.run_steps(1);
            }
            if routed_away {
                h.state_mut().palette_open = true;
            }
            h.event(delete_event(released, false, false));
            h.run_steps(1);
            h.state_mut().ui.pane = None;
            h.state_mut().palette_open = false;
            if let Some(id) = h.ctx.memory(|m| m.focused()) {
                h.ctx.memory_mut(|m| m.surrender_focus(id));
            }
            h.event(delete_event(held, true, true));
            h.run_steps(1);
            assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), 2);
            h.event(delete_event(held, false, false));
            h.run_steps(1);
            h.key_press(held);
            h.run_steps(2);
            assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes.len(), 1);
        }
    }
}

/// An invalid pane pick must not steal a fresh Delete from the canvas selection.
#[test]
fn stale_animation_pick_does_not_consume_canvas_delete() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut h = harness();
        click_row(&mut h, 1, egui::PointerButton::Primary);
        let other = h.state().session.active().unwrap().current_slide().unwrap().animations[1].shape;
        h.state_mut().session.execute("edit.select", &json!({"ids": [other.0]})).unwrap();
        h.key_press(key);
        h.run_steps(2);
        let st = h.state().session.active().unwrap();
        assert!(st.shape(other).is_none(), "the first fresh press deletes the canvas selection");
        assert_eq!(st.current_slide().unwrap().animations.len(), 1);
    }
}

#[test]
fn clicking_same_shape_on_canvas_returns_delete_ownership_to_canvas() {
    for key in [egui::Key::Delete, egui::Key::Backspace] {
        let mut h = harness();
        click_row(&mut h, 1, egui::PointerButton::Primary);
        let id = h.state().session.active().unwrap().selection.shapes[0];
        // A text box's frame selects the whole object; its interior intentionally edits text.
        h.state_mut()
            .session
            .edit(|doc, sel| {
                let slide = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]);
                slide.shapes.iter_mut().find(|shape| shape.id == id).unwrap().text_box = true;
                Ok(())
            })
            .unwrap();
        let p = h.state().slide_rect().unwrap().min + egui::vec2(70.0, 80.0) * h.state().canvas_scale();
        h.hover_at(p);
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
        assert_eq!(h.state().session.active().unwrap().selection.shapes, vec![id]);
        assert!(h.state().session.active().unwrap().selection.text.is_none(), "the frame selects the object without editing");
        h.key_press(key);
        h.run_steps(2);
        assert!(h.state().session.active().unwrap().shape(id).is_none());
    }
}

/// #1725 review: while slide text is being edited, Delete and Backspace edit the text even with
/// an effect picked in the pane.
#[test]
fn delete_while_editing_text_edits_the_text_not_the_animation() {
    let mut h = harness();
    click_row(&mut h, 1, egui::PointerButton::Primary);
    let id = h.state().session.active().unwrap().selection.shapes[0];
    h.state_mut().run("text.edit", json!({"id": id.0})).unwrap();
    h.state_mut().run("text.insert", json!({"text": "ab"})).unwrap();
    h.run_steps(1);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    let st = h.state().session.active().unwrap();
    assert_eq!(st.current_slide().unwrap().animations.len(), 2, "the animation stays");
    assert!(st.shape(id).and_then(|s| s.text.as_ref()).is_some_and(|t| t.text().ends_with('a')), "Backspace edited the text");
}

/// #1725: selecting "None" in the animations gallery removes the shape's animations and keeps the shape.
#[test]
fn selecting_none_in_animations_gallery_removes_animation_and_keeps_shape() {
    let mut h = harness();
    let shape_count_before = h.state().session.active().unwrap().current_slide().unwrap().shapes.len();

    // Select the first shape which has an animation.
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    let other = h.state().session.active().unwrap().current_slide().unwrap().animations[1].clone();
    h.state_mut().session.execute("edit.select", &json!({"ids": [first]})).unwrap();
    h.run_steps(2);

    // Switch to Animations tab ribbon.
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(2);

    // Click the "None" tile in the animations gallery.
    h.get_by_label("None").click();
    h.run_steps(2);

    let slide = h.state().session.active().unwrap().current_slide().unwrap();
    // Shape still exists on the slide.
    assert_eq!(slide.shapes.len(), shape_count_before);
    // Shape's animation is removed.
    assert!(!slide.animations.iter().any(|a| a.shape.0 == first));
    assert_eq!(slide.animations, vec![other], "None preserves effects on unselected shapes");
}

#[test]
#[ignore = "writes a screenshot for review"]
fn screenshot() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let mut h = harness();
    h.run_steps(2);
    let img = h.render().unwrap();
    img.save("/tmp/animpane.png").unwrap();
}
