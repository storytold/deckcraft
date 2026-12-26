//! The Animation Pane's advanced timeline driven with the mouse: dragging a bar changes the
//! delay, dragging its right edge changes the duration, each one undoable command.

use deckcraft_engine::Session;
use egui::{Pos2, accesskit::Role};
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
pub(crate) fn click_row(h: &mut Harness<'_, SlideApp>, n: usize, button: egui::PointerButton) {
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

/// A text box whose three bullets each have a `effect` effect, the Animations tab and the
/// Animation Pane open, nothing selected.
pub(crate) fn bullets_harness(effect: &str) -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let tb = s.execute("insert.textBox", &json!({"rect": [40, 80, 400, 200], "text": "One\nTwo\nThree"})).unwrap()["id"].as_u64().unwrap();
    s.execute("animation.add", &json!({"effect": effect, "ids": [tb], "paragraphs": [0, 1, 2], "duration": 500})).unwrap();
    s.execute("edit.select", &json!({"ids": []})).unwrap();
    let mut h = crate::test_harness::harness_with(
        s,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1800.0, 900.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    h.state_mut().ui.tab = "Animations".into();
    h.state_mut().run("view.pane", json!({"pane": "animation"})).unwrap();
    h.run_steps(3);
    h
}

/// The (paragraph, effect, duration in ms) of every effect on the slide, in order.
fn effects(h: &Harness<'_, SlideApp>) -> Vec<(Option<u32>, String, u32)> {
    let d = h.state().session.active().unwrap();
    d.current_slide().unwrap().animations.iter().map(|a| (a.paragraph, a.effect.clone(), a.duration_ms)).collect()
}

fn bullets_shape(h: &Harness<'_, SlideApp>) -> u64 {
    u64::from(h.state().session.active().unwrap().current_slide().unwrap().animations[0].shape.0)
}

/// Types `text` into the ribbon's number field `name` and commits it.
fn type_into(h: &mut Harness<'_, SlideApp>, name: &str, text: &str) {
    h.get_by_role_and_label(Role::SpinButton, name).focus();
    h.run_steps(1);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::SpinButton, name).type_text(text);
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

#[test]
fn the_ribbon_changes_only_the_clicked_row() {
    let mut h = bullets_harness("fade");
    let before = effects(&h);
    click_row(&mut h, 2, egui::PointerButton::Primary);
    assert_eq!(h.state().anim_row_index(), Some(1));
    type_into(&mut h, "Duration", "2");
    let after = effects(&h);
    assert_ne!(after[1].2, before[1].2, "the clicked row's duration changed");
    assert_eq!((&after[0], &after[2]), (&before[0], &before[2]), "the other bullets keep theirs");
}

#[test]
fn the_ribbon_shows_the_clicked_rows_own_values() {
    let mut h = bullets_harness("fade");
    h.state_mut().session.execute("animation.timing", &json!({"index": 1, "duration": 2000})).unwrap();
    click_row(&mut h, 2, egui::PointerButton::Primary);
    let shown = h.get_by_role_and_label(Role::SpinButton, "Duration").value().unwrap();
    assert!(shown.contains('2'), "{shown}");
}

#[test]
fn add_animation_on_a_clicked_bullet_row_adds_to_that_bullet() {
    let mut h = bullets_harness("fade");
    let before = effects(&h);
    click_row(&mut h, 2, egui::PointerButton::Primary);
    h.get_by_label("Add Animation").click();
    h.run_steps(3);
    h.get_all_by_label("Bounce").next().unwrap().click(); // the entrance one, first in the menu
    h.run_steps(3);
    let after = effects(&h);
    assert_eq!(&after[..before.len()], &before[..], "the existing effects stay");
    assert_eq!(after.get(before.len()).map(|e| (e.0, e.1.as_str())), Some((Some(1), "bounce")), "{after:?}");
}

#[test]
fn the_gallery_replaces_only_the_clicked_row() {
    let mut h = bullets_harness("fade");
    let before = effects(&h);
    click_row(&mut h, 2, egui::PointerButton::Primary);
    h.get_all_by_label("Zoom").next().unwrap().click();
    h.run_steps(3);
    let after = effects(&h);
    assert_eq!(after.len(), before.len());
    assert_eq!((&after[0], &after[2]), (&before[0], &before[2]));
    assert_eq!((after[1].0, after[1].1.as_str()), (Some(1), "zoom"));
    // The row stays picked: the next change lands on the same bullet.
    assert_eq!(h.state().anim_row_index(), Some(1));
}

#[test]
fn clicking_the_slide_ends_the_row() {
    // The pane's first row is a rectangle that stays selected through the click, so only the
    // press itself can end the row.
    let mut h = harness();
    click_row(&mut h, 2, egui::PointerButton::Primary);
    assert_eq!(h.state().anim_row_index(), Some(1));
    let slide = h.state().slide_rect().unwrap();
    // The second rectangle sits at [240, 80, 150, 100] on a 960 pt wide slide.
    let pos = slide.min + egui::vec2(315.0, 130.0) * (slide.width() / 960.0);
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(1);
    // The press alone: a click on a selected shape goes on to other things (text editing).
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::default() });
    h.run_steps(2);
    let st = h.state().session.active().unwrap();
    let second = st.current_slide().unwrap().animations[1].shape;
    assert_eq!((st.selection.shapes.as_slice(), st.selection.text.is_none()), ([second].as_slice(), true), "the press left the shape selected");
    assert_eq!(h.state().anim_row_index(), None);
}

#[test]
fn the_row_does_not_come_back_with_the_shape() {
    let mut h = bullets_harness("fade");
    let tb = bullets_shape(&h);
    let other =
        h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [500, 80, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    click_row(&mut h, 2, egui::PointerButton::Primary);
    assert_eq!(h.state().anim_row_index(), Some(1));
    // Another shape, then back: the row is gone, not just hidden.
    h.state_mut().session.execute("edit.select", &json!({"ids": [other]})).unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().anim_row_index(), None);
}

#[test]
fn the_row_does_not_come_back_with_the_slide() {
    let mut h = bullets_harness("fade");
    let tb = bullets_shape(&h);
    let home = h.state().session.active().unwrap().selection.slide;
    h.state_mut().session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    h.state_mut().session.execute("slide.go", &json!({"index": home})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    h.run_steps(2);
    click_row(&mut h, 2, egui::PointerButton::Primary);
    assert_eq!(h.state().anim_row_index(), Some(1));
    h.state_mut().session.execute("slide.go", &json!({"index": home + 1})).unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("slide.go", &json!({"index": home})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().anim_row_index(), None);
}

#[test]
fn a_hidden_pane_still_drops_the_row() {
    // The drop is the app's, not the pane's: it happens with the pane closed.
    let mut h = bullets_harness("fade");
    let tb = bullets_shape(&h);
    let other =
        h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [500, 80, 100, 100]})).unwrap()["id"].as_u64().unwrap();
    click_row(&mut h, 2, egui::PointerButton::Primary);
    h.state_mut().run("view.pane", json!({"pane": "animation"})).unwrap();
    h.state_mut().session.execute("edit.select", &json!({"ids": [other]})).unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    h.run_steps(2);
    assert!(h.state().anim_pane.picked.is_none());
}

#[test]
fn editing_the_text_ends_the_row() {
    // Deleting "One" renumbers the bullets' effects: the clicked row's index would then name
    // "Three"'s effect, which looks just like "Two"'s did.
    let mut h = bullets_harness("fade");
    click_row(&mut h, 2, egui::PointerButton::Primary);
    assert_eq!(h.state().anim_row_index(), Some(1));
    let tb = bullets_shape(&h);
    h.state_mut().session.execute("text.edit", &json!({"id": tb})).unwrap();
    h.run_steps(1);
    assert!(h.state().anim_pane.picked.is_none(), "the row ends when the text edit starts");
    let s = &mut h.state_mut().session;
    s.execute("text.select", &json!({"anchor": [0, 0], "caret": [1, 0]})).unwrap();
    s.execute("text.delete", &json!({})).unwrap();
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    h.run_steps(2);
    assert_eq!(effects(&h).len(), 2);
    assert_eq!(h.state().anim_row_index(), None);
}

#[test]
fn a_caret_in_a_bullet_targets_that_bullets_effect() {
    let mut h = bullets_harness("fade");
    h.state_mut().session.execute("animation.timing", &json!({"index": 1, "duration": 2000})).unwrap();
    let before = effects(&h);
    let tb = bullets_shape(&h);
    let s = &mut h.state_mut().session;
    s.execute("edit.select", &json!({"ids": [tb]})).unwrap();
    s.execute("text.edit", &json!({"id": tb})).unwrap();
    s.execute("text.select", &json!({"anchor": [1, 1], "caret": [1, 1]})).unwrap();
    h.run_steps(2);
    let shown = h.get_by_role_and_label(Role::SpinButton, "Duration").value().unwrap();
    assert!(shown.contains('2'), "the ribbon shows the caret bullet's duration: {shown}");
    type_into(&mut h, "Duration", "1");
    let after = effects(&h);
    assert_ne!(after[1].2, before[1].2);
    assert_eq!((&after[0], &after[2]), (&before[0], &before[2]));
}
