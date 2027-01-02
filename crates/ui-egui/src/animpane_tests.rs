//! The Animation Pane's advanced timeline driven with the mouse: dragging a bar changes the
//! delay, dragging its right edge changes the duration, each one undoable command.

use craft::automation::control::{ControlChannel, ControlRequest};
use deckcraft_engine::Session;
use egui::Pos2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// A blank slide with two shapes: Fade on click (1 s), then Zoom after previous (2 s).
fn harness() -> Harness<'static, SlideApp> {
    harness_on(None)
}

/// [`harness`], taking requests from a control channel when given one.
fn harness_on(control: Option<std::sync::mpsc::Receiver<ControlRequest>>) -> Harness<'static, SlideApp> {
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
        |app| app.control = control.map(ControlChannel::new),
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
    click_row_with(h, n, button, egui::Modifiers::default());
}

fn click_row_with(h: &mut Harness<'_, SlideApp>, n: usize, button: egui::PointerButton, modifiers: egui::Modifiers) {
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, &format!("Timing bar {n}")).rect();
    let pos = egui::pos2(bar.left() - 20.0, bar.center().y);
    // Separate this click from the last one so it is not a double click.
    h.run_steps(30);
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
        h.run_steps(1);
    }
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::default()));
    h.run_steps(2);
}

#[test]
fn a_moved_effect_stays_picked() {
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
    assert!((at - 4.0).abs() < 0.1, "from the pulse in its new row, after fade, zoom and spin: {at}");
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

/// Fade, zoom, pulse, spin: two effects on each of the two shapes, interleaved.
fn four_effects() -> Harness<'static, SlideApp> {
    let mut h = harness();
    for (n, effect) in ["pulse", "spin"].into_iter().enumerate() {
        let id = h.state().session.active().unwrap().current_slide().unwrap().animations[n].shape.0;
        h.state_mut().session.execute("animation.add", &json!({"effect": effect, "ids": [id], "start": "afterPrevious"})).unwrap();
    }
    h.run_steps(2);
    h
}

fn effects(h: &Harness<'_, SlideApp>) -> Vec<String> {
    h.state().session.active().unwrap().current_slide().unwrap().animations.iter().map(|a| a.effect.clone()).collect()
}

fn shape_count(h: &Harness<'_, SlideApp>) -> usize {
    h.state().session.active().unwrap().current_slide().unwrap().shapes.len()
}

fn press(h: &mut Harness<'_, SlideApp>, key: egui::Key) {
    h.key_press(key);
    h.run_steps(2);
}

fn undo(h: &mut Harness<'_, SlideApp>) {
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    h.run_steps(2);
}

const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;

#[test]
fn ctrl_click_adds_and_drops_effects_and_delete_removes_them_in_one_step() {
    let mut h = four_effects();
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    click_row_with(&mut h, 2, PRIMARY, egui::Modifiers::COMMAND);
    click_row_with(&mut h, 4, PRIMARY, egui::Modifiers::COMMAND);
    click_row_with(&mut h, 2, PRIMARY, egui::Modifiers::COMMAND);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["zoom", "pulse"], "the fade and the spin were selected, not the dropped zoom");
    assert_eq!(shape_count(&h), shapes);
    undo(&mut h);
    assert_eq!(effects(&h), ["fade", "zoom", "pulse", "spin"]);
}

#[test]
fn shift_click_selects_a_range_and_backspace_removes_it() {
    let mut h = four_effects();
    let shapes = shape_count(&h);
    click_row(&mut h, 2, PRIMARY);
    click_row_with(&mut h, 4, PRIMARY, egui::Modifiers::SHIFT);
    press(&mut h, egui::Key::Backspace);
    assert_eq!(effects(&h), ["fade"]);
    assert_eq!(shape_count(&h), shapes);
    undo(&mut h);
    assert_eq!(effects(&h).len(), 4);
}

#[test]
fn a_plain_click_selects_one_effect_of_its_object() {
    let mut h = four_effects();
    click_row(&mut h, 3, PRIMARY);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["fade", "zoom", "spin"], "the object's other effect stays");
}

#[test]
fn removing_the_last_effects_leaves_the_objects_after_another_delete() {
    let mut h = four_effects();
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    click_row_with(&mut h, 4, PRIMARY, egui::Modifiers::SHIFT);
    press(&mut h, egui::Key::Delete);
    press(&mut h, egui::Key::Delete);
    assert!(effects(&h).is_empty());
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn right_click_remove_acts_on_the_selection_or_on_the_row_outside_it() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    click_row_with(&mut h, 3, PRIMARY, egui::Modifiers::COMMAND);
    click_row(&mut h, 3, egui::PointerButton::Secondary);
    h.get_by_label("Remove").click();
    h.run_steps(3);
    assert_eq!(effects(&h), ["zoom", "spin"]);
    undo(&mut h);
    assert_eq!(effects(&h), ["fade", "zoom", "pulse", "spin"]);

    click_row(&mut h, 1, PRIMARY);
    click_row_with(&mut h, 3, PRIMARY, egui::Modifiers::COMMAND);
    click_row(&mut h, 2, egui::PointerButton::Secondary);
    h.get_by_label("Remove").click();
    h.run_steps(3);
    assert_eq!(effects(&h), ["fade", "pulse", "spin"]);
}

#[test]
fn a_second_delete_removes_no_effect_that_was_not_picked() {
    let mut h = four_effects();
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    press(&mut h, egui::Key::Delete);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["zoom", "pulse", "spin"]);
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn a_row_picked_before_the_objects_were_deselected_does_not_come_back() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    let id = h.state().session.active().unwrap().selection.shapes[0].0;
    h.state_mut().session.execute("edit.deselect", &json!({})).unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.run_steps(2);
    press(&mut h, egui::Key::Delete);
    // Selected on the slide again, the object stands for both of its effects.
    assert_eq!(effects(&h), ["zoom", "spin"]);
}

#[test]
fn delete_after_a_move_removes_only_the_moved_effect() {
    let mut h = four_effects();
    let shapes = shape_count(&h);
    // Right-click moves a row other than the picked one: the moved row is what stays picked.
    click_row(&mut h, 1, PRIMARY);
    click_row(&mut h, 3, egui::PointerButton::Secondary);
    h.get_by_label("Move Up").click();
    h.run_steps(3);
    assert_eq!(effects(&h), ["fade", "pulse", "zoom", "spin"]);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["fade", "zoom", "spin"]);
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn removing_during_a_text_edit_leaves_no_shape_selected() {
    let mut h = four_effects();
    let id = h.state().session.active().unwrap().selection.shapes[0].0;
    h.state_mut().session.execute("text.edit", &json!({"id": id})).unwrap();
    h.run_steps(2);
    click_row(&mut h, 2, egui::PointerButton::Secondary);
    h.get_by_label("Remove").click();
    h.run_steps(3);
    assert!(h.state().session.active().unwrap().selection.shapes.is_empty());
}

#[test]
fn a_pick_made_before_the_pane_was_hidden_does_not_come_back() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    let id = h.state().session.active().unwrap().selection.shapes[0].0;
    h.state_mut().run("view.pane", json!({"pane": "animation", "toggle": true})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 1").is_none(), "pane hidden");
    h.state_mut().session.execute("edit.deselect", &json!({})).unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("edit.select", &json!({"ids": [id]})).unwrap();
    h.run_steps(2);
    h.state_mut().run("view.pane", json!({"pane": "animation"})).unwrap();
    h.run_steps(3);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["zoom", "spin"]);
}

#[test]
fn ctrl_clicking_away_the_last_pick_disarms_the_animation_painter() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    h.state_mut().session.execute("animation.painter", &json!({})).unwrap();
    h.run_steps(2);
    click_row_with(&mut h, 1, PRIMARY, egui::Modifiers::COMMAND);
    assert!(h.state().session.active().unwrap().selection.shapes.is_empty());
    assert!(h.state().session.anim_painter.is_none(), "the next click on a shape would overwrite its effects");
}

#[test]
fn ctrl_clicking_away_the_last_pick_during_a_text_edit_leaves_no_shape_selected() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    let id = h.state().session.active().unwrap().selection.shapes[0].0;
    h.state_mut().session.execute("animation.painter", &json!({})).unwrap();
    h.state_mut().session.execute("text.edit", &json!({"id": id})).unwrap();
    h.run_steps(2);
    click_row_with(&mut h, 1, PRIMARY, egui::Modifiers::COMMAND);
    let selection = &h.state().session.active().unwrap().selection;
    assert!(selection.text.is_none() && selection.shapes.is_empty());
    assert!(h.state().session.anim_painter.is_none());
}

#[test]
fn the_pick_follows_one_of_two_like_effects_through_move_and_undo() {
    let mut h = harness();
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    // Two fades on one shape, told apart only by their duration.
    h.state_mut().session.execute("animation.remove", &json!({"index": 1})).unwrap();
    h.state_mut().session.execute("animation.add", &json!({"effect": "fade", "ids": [first], "duration": 500})).unwrap();
    h.run_steps(2);
    let durations = |h: &Harness<'_, SlideApp>| -> Vec<u32> {
        h.state().session.active().unwrap().current_slide().unwrap().animations.iter().map(|a| a.duration_ms).collect()
    };
    click_row(&mut h, 2, PRIMARY);
    click_row(&mut h, 2, egui::PointerButton::Secondary);
    h.get_by_label("Move Up").click();
    h.run_steps(3);
    assert_eq!(durations(&h), [500, 1000]);
    undo(&mut h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(durations(&h), [1000], "the moved fade, back in its old row");

    // A move from elsewhere can't be told from new times, so it drops the pick; its undo brings it back.
    undo(&mut h);
    click_row(&mut h, 1, PRIMARY);
    h.state_mut().session.execute("animation.move", &json!({"index": 0, "to": 1})).unwrap();
    h.run_steps(2);
    press(&mut h, egui::Key::Delete);
    assert_eq!(durations(&h), [500, 1000]);
    undo(&mut h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(durations(&h), [500]);
}

/// The harness with its two effects replaced by fades of 1 s and 0.5 s on the first shape.
fn two_fades(control: Option<std::sync::mpsc::Receiver<ControlRequest>>) -> Harness<'static, SlideApp> {
    let mut h = harness_on(control);
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("animation.remove", &json!({"index": 1})).unwrap();
    h.state_mut().session.execute("animation.add", &json!({"effect": "fade", "ids": [first], "duration": 500})).unwrap();
    h.run_steps(2);
    h
}

fn durations(h: &Harness<'_, SlideApp>) -> Vec<u32> {
    h.state().session.active().unwrap().current_slide().unwrap().animations.iter().map(|a| a.duration_ms).collect()
}

#[test]
fn two_fades_exchanging_their_times_are_not_taken_for_a_move() {
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut h = two_fades(Some(receiver));
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    // Both requests are drained in the same frame.
    let replies: Vec<_> = [(0, 500), (1, 1000)]
        .into_iter()
        .map(|(index, duration)| {
            let params = json!({"command": "animation.timing", "params": {"index": index, "duration": duration}});
            let (request, reply) = ControlRequest::new("engine.execute", params);
            sender.send(request).unwrap();
            reply
        })
        .collect();
    h.run_steps(3);
    for reply in replies {
        assert_eq!(reply.try_recv().unwrap()["ok"], true);
    }
    assert_eq!(durations(&h), [500, 1000]);
    press(&mut h, egui::Key::Delete);
    assert_eq!(durations(&h), [500, 1000], "neither row is known to be the picked one");
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn two_moves_that_exchange_identical_effects_leave_no_row_picked() {
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut h = harness_on(Some(receiver));
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    // Fade, pulse, fade: two identical fades with another effect between them.
    h.state_mut().session.execute("animation.remove", &json!({"index": 1})).unwrap();
    for effect in ["pulse", "fade"] {
        let params = json!({"effect": effect, "ids": [first], "start": "onClick", "duration": 1000});
        h.state_mut().session.execute("animation.add", &params).unwrap();
    }
    h.run_steps(2);
    let animations = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().current_slide().unwrap().animations.clone();
    let before = animations(&h);
    assert_eq!(before[0], before[2]);
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    // Both requests are drained in the same frame. The picked fade ends up last.
    let replies: Vec<_> = [(0, 2), (1, 0)]
        .into_iter()
        .map(|(index, to)| {
            let params = json!({"command": "animation.move", "params": {"index": index, "to": to}});
            let (request, reply) = ControlRequest::new("engine.execute", params);
            sender.send(request).unwrap();
            reply
        })
        .collect();
    h.run_steps(3);
    for reply in replies {
        assert_eq!(reply.try_recv().unwrap()["ok"], true);
    }
    assert_eq!(animations(&h), before);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["fade", "pulse", "fade"], "neither fade is known to be the picked one");
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn a_revert_to_the_same_effects_leaves_no_row_picked() {
    let mut h = four_effects();
    let animations = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().current_slide().unwrap().animations.clone();
    let st = h.state_mut().session.active_mut().unwrap();
    st.saved_doc = st.doc.clone();
    let saved = animations(&h);
    // Moved there and back: the pick is made in a state the saved one only equals.
    for (index, to) in [(0, 3), (3, 0)] {
        h.state_mut().session.execute("animation.move", &json!({"index": index, "to": to})).unwrap();
    }
    h.run_steps(2);
    click_row(&mut h, 1, PRIMARY);
    h.state_mut().session.execute("file.revert", &json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(animations(&h), saved);
    press(&mut h, egui::Key::Delete);
    assert_eq!(animations(&h), saved);
}

#[test]
fn a_move_past_an_identical_effect_does_not_hand_the_pick_to_its_twin() {
    let mut h = harness();
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("animation.remove", &json!({"index": 1})).unwrap();
    for effect in ["fade", "pulse"] {
        let duration = if effect == "fade" { 1000 } else { 500 };
        h.state_mut().session.execute("animation.add", &json!({"effect": effect, "ids": [first], "duration": duration})).unwrap();
    }
    h.run_steps(2);
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    h.state_mut().session.execute("animation.move", &json!({"index": 0, "to": 2})).unwrap();
    h.run_steps(2);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["fade", "pulse", "fade"]);
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn undoing_a_move_made_with_two_objects_selected_keeps_only_the_moved_effect() {
    let mut h = four_effects();
    let ids: Vec<u32> = h.state().session.active().unwrap().current_slide().unwrap().animations.iter().take(2).map(|a| a.shape.0).collect();
    h.state_mut().session.execute("edit.select", &json!({"ids": ids})).unwrap();
    h.run_steps(2);
    click_row(&mut h, 3, egui::PointerButton::Secondary);
    h.get_by_label("Move Down").click();
    h.run_steps(3);
    undo(&mut h);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["fade", "zoom", "spin"]);
}

#[test]
fn a_bar_dragged_in_the_pane_keeps_the_pick_and_so_does_its_undo() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    h.run_steps(60);
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Timing bar 1").rect();
    let before = timing(&h, 0);
    drag(&mut h, bar.center(), bar.center() + egui::vec2(bar.width() * 0.5, 0.0));
    assert_ne!(timing(&h, 0), before);
    undo(&mut h);
    assert_eq!(timing(&h, 0), before);
    // The keyboard stays on the bar after the drag, so Remove comes from the row's menu.
    click_row(&mut h, 1, egui::PointerButton::Secondary);
    h.get_by_label("Remove").click();
    h.run_steps(3);
    assert_eq!(effects(&h), ["zoom", "pulse", "spin"]);
}

#[test]
fn a_menu_left_open_over_an_edit_made_elsewhere_acts_on_nothing() {
    let mut h = four_effects();
    click_row(&mut h, 1, egui::PointerButton::Secondary);
    h.state_mut().session.execute("animation.move", &json!({"index": 0, "to": 3})).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label("Remove").is_none(), "the menu opened on fade is still up over zoom");
    assert_eq!(effects(&h), ["zoom", "pulse", "spin", "fade"]);
    // A new right click opens a menu for the row as it is now.
    click_row(&mut h, 1, egui::PointerButton::Secondary);
    h.get_by_label("Remove").click();
    h.run_steps(2);
    assert_eq!(effects(&h), ["pulse", "spin", "fade"]);
}

#[test]
fn delete_after_undoing_a_delete_removes_only_the_picked_effect() {
    let mut h = four_effects();
    let shapes = shape_count(&h);
    click_row(&mut h, 1, PRIMARY);
    press(&mut h, egui::Key::Delete);
    undo(&mut h);
    assert_eq!(effects(&h), ["fade", "zoom", "pulse", "spin"]);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["zoom", "pulse", "spin"]);
    assert_eq!(shape_count(&h), shapes);
}

#[test]
fn an_edit_that_leaves_the_effects_alone_keeps_the_pick() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    let id = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    h.state_mut().session.execute("shape.rename", &json!({"id": id, "name": "Renamed"})).unwrap();
    h.run_steps(2);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["zoom", "pulse", "spin"]);
}

#[test]
fn undoing_two_moves_of_one_effect_keeps_it_picked() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    for row in [1, 2] {
        h.run_steps(60);
        click_row(&mut h, row, egui::PointerButton::Secondary);
        h.get_by_label("Move Down").click();
        h.run_steps(3);
    }
    assert_eq!(effects(&h), ["zoom", "pulse", "fade", "spin"]);
    undo(&mut h);
    undo(&mut h);
    assert_eq!(effects(&h), ["fade", "zoom", "pulse", "spin"]);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["zoom", "pulse", "spin"]);
}

#[test]
fn an_object_selected_right_after_an_undo_wins_over_the_restored_rows() {
    let mut h = four_effects();
    click_row(&mut h, 1, PRIMARY);
    press(&mut h, egui::Key::Delete);
    // Zoom's object, not the one the removed Fade belongs to.
    let other = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0;
    // Both land before the pane's next frame.
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [other]})).unwrap();
    h.run_steps(3);
    press(&mut h, egui::Key::Delete);
    assert_eq!(effects(&h), ["fade", "pulse"]);
}
