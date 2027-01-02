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

/// A shape with a keyframes effect that moves it 300 pt right over 2 s, selected.
fn keyed_harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 80, 150, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.execute("animation.add", &json!({"effect": "keyframes"})).unwrap();
    s.execute("animation.keyframe", &json!({"at": 2000, "x": 300})).unwrap();
    let mut h = crate::test_harness::harness_with(
        s,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    h.state_mut().run("view.pane", json!({"pane": "animation"})).unwrap();
    h.run_steps(3);
    h
}

#[test]
fn scrubbing_the_keyframe_playhead_shows_the_shape_where_it_is_then() {
    let mut h = keyed_harness();
    assert!(!h.state().anim_preview_active(), "the slide shows at rest until the playhead moves");
    let ruler = h.get_by_label("Playhead").rect();
    drag(&mut h, ruler.left_center() + egui::vec2(2.0, 0.0), ruler.center());
    let (_, at, _) = h.state().anim_preview_report().expect("the canvas holds the slide at the playhead");
    assert!(at > 0.0, "held part of the way through the effect: {at}");
    let (tl, t) = h.state().anim_preview_draw().unwrap();
    let id = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape;
    let x = crate::canvas::preview::shape_state_at(&tl, id, t).offset.x;
    assert!(x > 0.0 && x < 300.0, "the shape is on its way: {x}");
}

#[test]
fn the_keyframe_diamond_adds_a_keyframe_at_the_playhead() {
    let mut h = keyed_harness();
    let keys = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().current_slide().unwrap().animations[0].keyframes.len();
    let before = keys(&h);
    let ruler = h.get_by_label("Playhead").rect();
    drag(&mut h, ruler.left_center() + egui::vec2(2.0, 0.0), ruler.center());
    h.get_by_label("Add/Remove Keyframe").click();
    h.run_steps(3);
    assert_eq!(keys(&h), before + 1);
}

#[test]
fn a_value_changed_at_the_playhead_shows_on_the_canvas_at_once() {
    let mut h = keyed_harness();
    let ruler = h.get_by_label("Playhead").rect();
    drag(&mut h, ruler.left_center() + egui::vec2(2.0, 0.0), ruler.center());
    h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Rotation").click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(1);
    h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Rotation").type_text("90");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let (tl, t) = h.state().anim_preview_draw().expect("the canvas still holds the playhead");
    let id = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape;
    assert!(crate::canvas::preview::shape_state_at(&tl, id, t).rotate > 0.0, "the held frame shows the new rotation");
}

/// Right-clicks the last keyframe on the lane.
fn right_click_last_key(h: &mut Harness<'_, SlideApp>) {
    let key = h.query_all_by_role(egui::accesskit::Role::ListBoxOption).map(|n| n.rect()).next_back().expect("a keyframe on the lane");
    h.hover_at(key.center());
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: key.center(), button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
}

#[test]
fn the_keyframe_menu_adds_an_effect_that_plays_at_the_keyframe() {
    let mut h = keyed_harness();
    right_click_last_key(&mut h);
    for row in ["Add Effect Here", "On This Shape", "Pulse"] {
        h.get_by_label(row).click();
        h.run_steps(4);
    }
    let a = &h.state().session.active().unwrap().current_slide().unwrap().animations[0];
    let last = a.keyframes.last().unwrap();
    assert!(last.actions.iter().any(|x| x.effect == "pulse" && x.shape.is_none()), "{:?}", last.actions);
}

#[test]
fn the_keyframe_menu_changes_only_the_effect_its_timeline_shows() {
    let mut h = keyed_harness();
    h.state_mut().run("animation.add", json!({"effect": "keyframes"})).unwrap();
    h.run_steps(3);
    let before = h.state().session.active().unwrap().current_slide().unwrap().animations[1].clone();
    right_click_last_key(&mut h);
    for row in ["To Next Keyframe", "Hold"] {
        h.get_by_label(row).click();
        h.run_steps(4);
    }
    let anims = h.state().session.active().unwrap().current_slide().unwrap().animations.clone();
    assert!(anims[0].keyframes.iter().any(|k| k.ease == deckcraft_model::anim::KeyEase::Hold), "the shown effect changed");
    assert_eq!(anims[1], before, "the other keyframes effect of the shape did not");
}

#[test]
fn keys_retimed_elsewhere_drop_the_timeline_selection_so_delete_spares_them() {
    let mut h = keyed_harness();
    h.state_mut().run("animation.keyframe", json!({"index": 0, "at": 1000, "x": 100})).unwrap();
    h.run_steps(3);
    let keys = |h: &Harness<'_, SlideApp>| h.state().session.active().unwrap().current_slide().unwrap().animations[0].keyframes.len();
    let last = h.query_all_by_role(egui::accesskit::Role::ListBoxOption).map(|n| n.rect()).next_back().expect("a keyframe on the lane");
    h.hover_at(last.center());
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: last.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
    // Doubling puts the key that was at 1 s where the selected one was.
    h.state_mut().run("animation.timing", json!({"index": 0, "duration": 4000})).unwrap();
    h.run_steps(3);
    let before = keys(&h);
    h.key_press(egui::Key::Delete);
    h.run_steps(4);
    assert_eq!(keys(&h), before, "no key was removed in place of the one selected before");
}

fn last_key(h: &Harness<'_, SlideApp>) -> deckcraft_model::anim::Keyframe {
    h.state().session.active().unwrap().current_slide().unwrap().animations[0].keyframes.last().cloned().unwrap()
}

#[test]
fn dragging_a_keyframe_mark_on_the_slide_moves_the_shape_at_that_keyframe() {
    let mut h = keyed_harness();
    let before = last_key(&h);
    let mark = h.get_by_label("Keyframe at 2.00 s (effect 1)").rect().center();
    drag(&mut h, mark, mark + egui::vec2(-40.0, 30.0));
    let after = last_key(&h);
    assert!(after.x < before.x && after.y > before.y, "the key followed the drag left and down: {before:?} → {after:?}");
}

#[test]
fn arrow_keys_nudge_a_focused_keyframe_mark_and_leave_the_shape_alone() {
    let mut h = keyed_harness();
    let shape_before = h.state().session.active().unwrap().current_slide().unwrap().shapes.clone();
    let before = last_key(&h);
    h.get_by_label("Keyframe at 2.00 s (effect 1)").click();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowRight);
    h.run_steps(3);
    let after = last_key(&h);
    assert!(after.y < before.y && after.x > before.x, "up then right: {before:?} → {after:?}");
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes, shape_before, "the shape itself stayed put");
}

/// Left-clicks the keyframe whose lane mark is `n`th from the left.
fn click_key(h: &mut Harness<'_, SlideApp>, n: usize) {
    let key = h.query_all_by_role(egui::accesskit::Role::ListBoxOption).map(|n| n.rect()).nth(n).expect("a keyframe on the lane");
    h.hover_at(key.center());
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: key.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
}

/// Where the canvas shows `id` now: its state in the held preview, if any.
fn shown(h: &Harness<'_, SlideApp>, id: deckcraft_model::ShapeId) -> Option<deckcraft_render::ShapeState> {
    h.state().anim_preview_draw().map(|(tl, t)| crate::canvas::preview::shape_state_at(&tl, id, t))
}

#[test]
fn clicking_a_keyframe_on_the_lane_shows_the_shape_where_that_keyframe_puts_it() {
    let mut h = keyed_harness();
    let id = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape;
    click_key(&mut h, 1);
    let at = shown(&h, id).expect("the canvas holds the slide at the keyframe");
    assert!(at.offset.x > 250.0, "the shape stands where the keyframe at 2 s puts it: {}", at.offset.x);
}

#[test]
fn standing_on_a_keyframe_shows_the_effect_it_starts_on_another_shape() {
    let mut h = keyed_harness();
    let other = h.state_mut().run("shape.insert", json!({"preset": "ellipse", "rect": [400, 80, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    let first = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape;
    h.state_mut().run("edit.select", json!({"ids": [first.0]})).unwrap();
    h.state_mut().run("animation.keyframe", json!({"index": 0, "at": 1000, "x": 150})).unwrap();
    h.state_mut().run("animation.keyframeAction", json!({"index": 0, "at": 1000, "effect": "appear", "shape": other})).unwrap();
    h.run_steps(3);
    let other = deckcraft_model::ShapeId(u32::try_from(other).unwrap());
    click_key(&mut h, 0);
    assert!(shown(&h, other).is_some_and(|s| !s.visible), "before its keyframe the other shape is not in yet");
    click_key(&mut h, 1);
    assert!(shown(&h, other).is_some_and(|s| s.visible), "on its keyframe the other shape has come in");
}

#[test]
fn moving_a_mark_on_the_slide_keeps_showing_the_playhead_and_leaves_the_shape_in_place() {
    let mut h = keyed_harness();
    let shapes = h.state().session.active().unwrap().current_slide().unwrap().shapes.clone();
    click_key(&mut h, 1);
    let mark = h.get_by_label("Keyframe at 2.00 s (effect 1)").rect().center();
    drag(&mut h, mark, mark + egui::vec2(0.0, 40.0));
    assert_eq!(h.state().session.active().unwrap().current_slide().unwrap().shapes, shapes, "the shape itself did not move");
    let id = h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape;
    let at = shown(&h, id).expect("the canvas still holds the playhead");
    assert!(at.offset.y > 10.0, "and shows the moved keyframe: {}", at.offset.y);
}

#[test]
fn clicking_a_mark_of_a_later_keyframes_effect_shows_that_effect_at_its_own_time() {
    let mut h = keyed_harness();
    h.state_mut().run("animation.add", json!({"effect": "keyframes", "start": "afterPrevious"})).unwrap();
    h.state_mut().run("animation.keyframe", json!({"index": 1, "at": 2000, "y": 200})).unwrap();
    h.run_steps(3);
    let mark = h.get_by_label("Keyframe at 2.00 s (effect 2)").rect().center();
    h.hover_at(mark);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: mark, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(4);
    let (_, at, _) = h.state().anim_preview_report().expect("the canvas holds the slide at the keyframe");
    assert!(at > 3.5, "the second effect's 2 s keyframe comes after the first effect: {at}");
}
