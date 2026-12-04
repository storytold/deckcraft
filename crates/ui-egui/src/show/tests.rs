#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{ShowFrameOptions, prepare};
use super::media::{media_bar_height, slide_media_bars};
use super::presenter::PresenterTimer;
use super::render::{below_playing_video, render_frame};
use super::tool::{Out, ShowTool};
use super::zoom::GOTO_DIGITS;
use super::{BackKey, Blank, Show, ShowZoomInputs, state_for};
use crate::test_harness::{harness, harness_with};
use crate::{Services, SlideApp};
use craft::behavior::kurbo::{Point, Size};
use craft::behavior::{Cursor, CursorIcon, PaintedCursor};
use deckcraft_anim::{ShowAction, ShowState};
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
    assert_eq!(below_playing_video(&doc, 0, &[ids[1]]), vec![ids[0], ids[1]]);
    // Video on top: nothing above it, the frame is painted last as before.
    std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.swap(1, 2);
    assert!(below_playing_video(&doc, 0, &[ids[1]]).is_empty());
    // No video playing.
    assert!(below_playing_video(&doc, 0, &[]).is_empty());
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

/// A running show of `session` from its first slide, with presenter view off.
fn show_of(session: deckcraft_engine::Session) -> egui_kittest::Harness<'static, SlideApp> {
    let mut harness =
        harness_with(session, Services::default(), egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)).with_step_dt(1.0 / 60.0), |_| {});
    harness.state_mut().ui.presenter_view = false;
    harness.run_steps(3);
    harness.state_mut().start_show(0, false);
    harness.run_steps(2);
    harness
}

/// Move the pointer to slide point `at` for one frame: the slide the show is then on.
fn point_at(harness: &mut egui_kittest::Harness<'static, SlideApp>, at: Point) -> Option<usize> {
    let p = harness.state().show.as_ref().unwrap().view.to_screen(at);
    harness.hover_at(p);
    harness.step();
    harness.state().show.as_ref().map(|s| s.state.slide)
}

/// #2125: a Mouse Over action runs when the pointer moves onto its shape, with no click, as in
/// PowerPoint. It does not run again while the pointer moves inside, nor for a shape that is under
/// the pointer when its slide appears; leaving and entering again runs it. A click action does
/// not run on Mouse Over.
#[test]
fn a_mouse_over_action_runs_when_the_pointer_enters_its_shape() {
    let mut session = deckcraft_engine::Session::with_new();
    let size = session.active().unwrap().doc.slide_size;
    let (w, h) = (size.width, size.height);
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let mut action = |slide: usize, rect: [f64; 4], on: &str, to: usize| {
        session.execute("slide.go", &json!({"index": slide})).unwrap();
        let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": rect})).unwrap();
        session.execute("shape.action", &json!({"on": on, "action": "slide", "slide": to, "ids": [r["id"]]})).unwrap();
    };
    // Slide 1: pointing at the left half goes to slide 3; clicking the right half goes to slide 2.
    action(0, [0.0, 0.0, w / 2.0, h], "hover", 2);
    action(0, [w / 2.0, 0.0, w / 2.0, h], "click", 1);
    // Slide 3: pointing at the same left half goes to slide 2.
    action(2, [0.0, 0.0, w / 2.0, h], "hover", 1);
    let mut harness = show_of(session);
    let (left, right) = (Point::new(w * 0.25, h * 0.5), Point::new(w * 0.75, h * 0.5));

    assert_eq!(point_at(&mut harness, right), Some(0), "a click action does not run on Mouse Over");
    assert_eq!(point_at(&mut harness, left), Some(2), "entering the shape runs its Mouse Over action");
    // The pointer moves on in the frame right after the jump, as a moving hand does.
    for y in [0.4, 0.3, 0.6] {
        assert_eq!(point_at(&mut harness, Point::new(w * 0.2, h * y)), Some(2), "the pointer was inside when the slide appeared");
    }
    assert_eq!(point_at(&mut harness, right), Some(2));
    assert_eq!(point_at(&mut harness, left), Some(1), "leaving and entering again runs it");
}

/// The first run of `shapes`, in a group or not, whose text is "Next".
fn next_run(shapes: &mut [deckcraft_model::Shape]) -> Option<&mut deckcraft_model::text::RunProps> {
    shapes.iter_mut().find_map(|s| match &mut s.kind {
        deckcraft_model::ShapeKind::Group { children, .. } => next_run(children),
        _ => s.text.as_mut()?.paragraphs.first_mut()?.runs.first_mut().filter(|r| r.text == "Next").map(|r| &mut r.props),
    })
}

/// A jump to slide `to` of `doc`, as a text action.
fn jump_to(doc: &deckcraft_model::Presentation, to: usize) -> deckcraft_model::text::Hyperlink {
    deckcraft_model::text::Hyperlink {
        action: deckcraft_model::text::Action::Slide { slide: doc.slides[to].id },
        tooltip: String::new(),
        highlight_click: true,
        sound: None,
        stop_sound: false,
        zoom_return: None,
    }
}

/// Give the text "Next" on the first slide a Mouse Over jump to slide `to`: the slide point in
/// the middle of that text.
fn hover_on_next(session: &mut deckcraft_engine::Session, to: usize) -> Point {
    session
        .edit(|doc, _| {
            let link = jump_to(doc, to);
            let run = next_run(&mut Arc::make_mut(&mut doc.slides[0]).shapes).unwrap();
            run.hover = Some(link);
            Ok(())
        })
        .unwrap();
    let placed = deckcraft_render::place_slide(&session.active().unwrap().doc, 0);
    let text = placed.texts.iter().find(|t| t.body.paragraphs.first().and_then(|p| p.runs.first()).is_some_and(|r| r.text == "Next")).unwrap();
    let line = &text.layout.lines[0];
    text.transform * Point::new((line.caret_x[0] + line.caret_x[line.caret_x.len() - 1]) / 2.0, (line.top + line.bottom) / 2.0)
}

/// A new presentation of `slides` slides, with its slide width and height.
fn deck_of(slides: usize) -> (deckcraft_engine::Session, f64, f64) {
    let mut session = deckcraft_engine::Session::with_new();
    let size = session.active().unwrap().doc.slide_size;
    for _ in 1..slides {
        session.execute("slide.new", &json!({})).unwrap();
    }
    session.execute("slide.go", &json!({"index": 0})).unwrap();
    (session, size.width, size.height)
}

/// #2125: a Mouse Over action on text runs when the pointer moves onto that text, not elsewhere on
/// its shape.
#[test]
fn a_mouse_over_action_on_text_runs_when_the_pointer_enters_the_text() {
    let (mut session, w, h) = deck_of(2);
    session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w, h], "text": "Next"})).unwrap();
    let on_text = hover_on_next(&mut session, 1);
    let mut harness = show_of(session);

    assert_eq!(point_at(&mut harness, Point::new(w * 0.05, h * 0.05)), Some(0), "the shape away from the text has no action");
    assert_eq!(point_at(&mut harness, on_text), Some(1), "entering the text runs its Mouse Over action");
}

/// #2125: separate pieces of text with the same Mouse Over action are separate targets, so moving
/// straight from one onto the other runs it. One piece split into runs, as a formatting change
/// does, stays one target.
#[test]
fn separate_text_pieces_with_one_mouse_over_action_are_separate_targets() {
    let (mut session, w, h) = deck_of(3);
    for slide in [0, 1] {
        session.execute("slide.go", &json!({"index": slide})).unwrap();
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w, h], "text": "Next"})).unwrap();
    }
    // On both slides: "Ne" and "xt" (one piece in two runs), a gap, then "More", all jumping on.
    session
        .edit(|doc, _| {
            for (slide, to) in [(0, 1), (1, 2)] {
                let link = jump_to(doc, to);
                let shapes = &mut Arc::make_mut(&mut doc.slides[slide]).shapes;
                let para = shapes
                    .iter_mut()
                    .filter_map(|s| s.text.as_mut()?.paragraphs.first_mut())
                    .find(|p| p.runs.first().is_some_and(|r| r.text == "Next"))
                    .unwrap();
                let run = |text: &str, hover: Option<&deckcraft_model::text::Hyperlink>| {
                    let mut r = para.runs[0].clone();
                    r.text = text.into();
                    r.props.hover = hover.cloned();
                    r
                };
                para.runs = vec![run("Ne", Some(&link)), run("xt", Some(&link)), run("      ", None), run("More", Some(&link))];
            }
            Ok(())
        })
        .unwrap();
    let placed = deckcraft_render::place_slide(&session.active().unwrap().doc, 1);
    let at: Vec<Point> = placed.hovers.iter().map(|l| Point::new(l.rect.center().x, l.rect.center().y)).collect();
    assert_eq!(at.len(), 3, "a box for each run with the action");
    let mut harness = show_of(session);

    assert_eq!(point_at(&mut harness, at[0]), Some(1), "entering the first piece runs it");
    // The second slide has the same text in the same place: the pointer is on its first piece.
    assert_eq!(point_at(&mut harness, at[1]), Some(1), "crossing into the second run of the piece runs nothing");
    assert_eq!(point_at(&mut harness, at[2]), Some(2), "moving straight onto the other piece runs it");
}

/// #2125: a shape's own Mouse Over action wins over one on its text, as in PowerPoint.
#[test]
fn a_shapes_own_mouse_over_action_wins_over_its_texts() {
    let (mut session, w, h) = deck_of(3);
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w, h], "text": "Next"})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 2, "ids": [r["id"]]})).unwrap();
    let on_text = hover_on_next(&mut session, 1);
    let mut harness = show_of(session);

    assert_eq!(point_at(&mut harness, on_text), Some(2));
}

/// #2125: Mouse Over goes from the innermost shape out, as clicks do: text in a grouped shape wins
/// over the group's own action.
#[test]
fn a_mouse_over_action_on_text_wins_over_the_group_around_its_shape() {
    let (mut session, w, h) = deck_of(3);
    let a = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w / 2.0, h], "text": "Next"})).unwrap();
    let b = session.execute("shape.insert", &json!({"preset": "rect", "rect": [w / 2.0, 0.0, w / 2.0, h]})).unwrap();
    let group = session.execute("arrange.group", &json!({"ids": [a["id"], b["id"]]})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 2, "ids": [group["id"]]})).unwrap();
    let on_text = hover_on_next(&mut session, 1);
    let mut harness = show_of(session);

    assert_eq!(point_at(&mut harness, on_text), Some(1));
}

/// #2125: a shape without a Mouse Over action on top of one with it blocks it, as for clicks.
#[test]
fn a_shape_on_top_blocks_a_mouse_over_action_below_it() {
    let (mut session, w, h) = deck_of(3);
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w / 2.0, h]})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 2, "ids": [r["id"]]})).unwrap();
    session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w / 2.0, h / 2.0]})).unwrap();
    let mut harness = show_of(session);

    assert_eq!(point_at(&mut harness, Point::new(w * 0.75, h * 0.5)), Some(0));
    assert_eq!(point_at(&mut harness, Point::new(w * 0.25, h * 0.25)), Some(0), "the covered part runs nothing");
    assert_eq!(point_at(&mut harness, Point::new(w * 0.25, h * 0.75)), Some(2), "the part that can be seen runs it");
}

/// #2125: a Mouse Over target under the pointer when the pen is put away counts as entered, as
/// when its slide appears: it runs only after the pointer leaves and comes back.
#[test]
fn a_mouse_over_target_under_the_pointer_when_the_pen_is_put_away_waits_for_a_new_entry() {
    let (mut session, w, h) = deck_of(3);
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w / 2.0, h]})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 2, "ids": [r["id"]]})).unwrap();
    let mut harness = show_of(session);
    let pen = |harness: &mut egui_kittest::Harness<'static, SlideApp>, on: bool| harness.state_mut().show.as_mut().unwrap().pen = on;

    assert_eq!(point_at(&mut harness, Point::new(w * 0.75, h * 0.5)), Some(0));
    pen(&mut harness, true);
    assert_eq!(point_at(&mut harness, Point::new(w * 0.25, h * 0.5)), Some(0), "the pen runs no actions");
    pen(&mut harness, false);
    assert_eq!(point_at(&mut harness, Point::new(w * 0.2, h * 0.4)), Some(0), "the pointer was inside when the pen was put away");
    assert_eq!(point_at(&mut harness, Point::new(w * 0.75, h * 0.5)), Some(0));
    assert_eq!(point_at(&mut harness, Point::new(w * 0.25, h * 0.5)), Some(2), "leaving and entering again runs it");
}

/// #2125: after a Mouse Over jump, the destination's targets count from where the pointer landed:
/// moving straight from a clear spot onto one runs it on the first move.
#[test]
fn a_mouse_over_target_entered_on_the_first_move_after_a_jump_runs() {
    let (mut session, w, h) = deck_of(3);
    for (slide, x, to) in [(0, 0.0, 1), (1, w / 2.0, 2)] {
        session.execute("slide.go", &json!({"index": slide})).unwrap();
        let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 0.0, w / 2.0, h]})).unwrap();
        session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": to, "ids": [r["id"]]})).unwrap();
    }
    let mut harness = show_of(session);

    assert_eq!(point_at(&mut harness, Point::new(w * 0.75, h * 0.5)), Some(0));
    assert_eq!(point_at(&mut harness, Point::new(w * 0.25, h * 0.5)), Some(1), "the second slide's left half is clear");
    assert_eq!(point_at(&mut harness, Point::new(w * 0.75, h * 0.5)), Some(2), "the next move enters the right half");
}

/// Move the pointer to slide point `at` and send `buttons` (true for a press) in the same frame:
/// the slide the show is then on.
fn point_and_click(harness: &mut egui_kittest::Harness<'static, SlideApp>, at: Point, buttons: &[bool]) -> Option<usize> {
    let p = harness.state().show.as_ref().unwrap().view.to_screen(at);
    harness.event(egui::Event::PointerMoved(p));
    for &pressed in buttons {
        harness.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    harness.step();
    harness.state().show.as_ref().map(|s| s.state.slide)
}

/// #2125: a click that arrives with the move that runs a Mouse Over jump stays with the slide it
/// was aimed at: it does not act on the slide the jump shows, whether the button went down there
/// too or before. The next click acts as usual.
#[test]
fn a_click_with_the_move_that_runs_a_mouse_over_jump_does_not_reach_the_destination() {
    let (mut session, w, h) = deck_of(3);
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w / 2.0, h]})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 1, "ids": [r["id"]]})).unwrap();
    session.execute("slide.go", &json!({"index": 1})).unwrap();
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, w / 2.0, h]})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 0, "ids": [r["id"]]})).unwrap();
    let mut harness = show_of(session);
    let (left, right) = (Point::new(w * 0.25, h * 0.5), Point::new(w * 0.75, h * 0.5));

    assert_eq!(point_at(&mut harness, right), Some(0));
    assert_eq!(point_and_click(&mut harness, left, &[true, false]), Some(1), "a press and release with the move");
    assert_eq!(point_at(&mut harness, right), Some(1));
    assert_eq!(point_and_click(&mut harness, right, &[true]), Some(1));
    assert_eq!(point_and_click(&mut harness, left, &[false]), Some(0), "a release with the move, after a press before it");
    assert_eq!(point_at(&mut harness, right), Some(0));
    assert_eq!(point_and_click(&mut harness, right, &[true, false]), Some(1), "a later click advances");
}

/// #2125: a Mouse Over target runs only on the slide: the part of a shape out in the black bars
/// around a letterboxed slide is not shown, so pointing there runs nothing.
#[test]
fn a_mouse_over_target_outside_the_slide_runs_nothing() {
    let (mut session, w, h) = deck_of(2);
    let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, -h * 0.25, w / 2.0, h * 0.5]})).unwrap();
    session.execute("shape.action", &json!({"on": "hover", "action": "slide", "slide": 1, "ids": [r["id"]]})).unwrap();
    let mut harness = show_of(session);
    let above = Point::new(w * 0.25, -h * 0.05);
    assert!(harness.state().show.as_ref().unwrap().view.to_screen(above).y > 0.0, "the point is on the canvas, above the slide");

    assert_eq!(point_at(&mut harness, Point::new(w * 0.75, h * 0.5)), Some(0));
    assert_eq!(point_at(&mut harness, above), Some(0), "the part outside the slide runs nothing");
    assert_eq!(point_at(&mut harness, Point::new(w * 0.25, h * 0.1)), Some(1), "moving onto the slide enters the shape");
}

/// #2125: only the slide takes clicks. A click on the part of a shape out in the bars around a
/// letterboxed slide does not run the shape's action, and the pointer shows no hand there: it
/// is a click on empty space, which goes on to the next slide.
#[test]
fn a_click_on_a_shape_outside_the_slide_is_a_click_on_empty_space() {
    let (mut session, w, h) = deck_of(3);
    for slide in [0, 1] {
        session.execute("slide.go", &json!({"index": slide})).unwrap();
        let r = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, -h * 0.25, w / 2.0, h * 0.5]})).unwrap();
        session.execute("shape.action", &json!({"on": "click", "action": "slide", "slide": 2, "ids": [r["id"]]})).unwrap();
    }
    let mut harness = show_of(session);
    let view = harness.state().show.as_ref().unwrap().view;
    let (above, inside) = (view.to_screen(Point::new(w * 0.25, -h * 0.05)), view.to_screen(Point::new(w * 0.25, h * 0.1)));
    assert!(above.y > 0.0, "the point is on the canvas, above the slide");
    let cursor = |harness: &mut egui_kittest::Harness<'static, SlideApp>, p: Pos2| {
        harness.hover_at(p);
        harness.run_steps(2);
        craft::ui::runtime::cursor::current(&harness.ctx)
    };

    assert_eq!(cursor(&mut harness, inside), Some(Cursor::System(CursorIcon::PointingHand)));
    assert_eq!(cursor(&mut harness, above), Some(Cursor::System(CursorIcon::Default)), "no hand outside the slide");
    click_at(&mut harness, above);
    assert_eq!(harness.state().show.as_ref().map(|s| s.state.slide), Some(1), "the click outside the slide goes on to the next slide");
    click_at(&mut harness, inside);
    assert_eq!(harness.state().show.as_ref().map(|s| s.state.slide), Some(2), "a click on the slide runs the action");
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
    show_with_clip_at(0.2)
}

/// A running show of two slides with a seekable clip on the first, its top `top` slide heights
/// down, and a point on its seek track.
fn show_with_clip_at(top: f64) -> (egui_kittest::Harness<'static, SlideApp>, ShapeId, Pos2) {
    let size = vec2(1000.0, 700.0);
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let id = ShapeId(4000);
    session
        .edit(|doc, _| {
            let media = doc.add_media("clip.wav", "audio/wav", silent_wav(10)).unwrap();
            let (w, h) = (doc.slide_size.width, doc.slide_size.height);
            let clip = deckcraft_model::MediaClip { media, video: true, volume: 1.0, duration_ms: 10_000, ..Default::default() };
            let xfrm = deckcraft_geom::Xfrm::new(w * 0.2, h * top, w * 0.6, h * 0.6);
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

/// #2125: only the slide takes the pointer. The part of a clip out in the bars around a
/// letterboxed slide shows no media controls, and a click there is a click on empty space,
/// which goes on to the next slide; on the slide, the clip takes both.
#[test]
fn a_clip_outside_the_slide_takes_no_pointer() {
    use egui_kittest::kittest::Queryable;

    let (mut harness, id, _) = show_with_clip_at(-0.2);
    let size = harness.state().session.active().unwrap().doc.slide_size;
    let view = harness.state().show.as_ref().unwrap().view;
    let above = view.to_screen(Point::new(size.width * 0.5, -size.height * 0.05));
    assert!(above.y > 0.0, "the point is on the canvas, above the slide");
    harness.hover_at(above);
    harness.run_steps(2);
    assert!(harness.query_by_label("Media controls").is_none(), "no controls outside the slide");
    click_at(&mut harness, above);
    harness.run_steps(2);
    assert!(!harness.state().media.is_playing(id), "the click outside the slide did not reach the clip");
    assert_eq!(harness.state().show.as_ref().map(|s| s.state.slide), Some(1), "it went on to the next slide");

    let (mut harness, id, _) = show_with_clip_at(-0.2);
    let inside = view.to_screen(Point::new(size.width * 0.5, size.height * 0.3));
    harness.hover_at(inside);
    harness.run_steps(2);
    assert!(harness.query_by_label("Media controls").is_some(), "the clip on the slide shows its controls");
    click_at(&mut harness, inside);
    harness.run_steps(2);
    assert!(harness.state().media.is_playing(id), "a click on the slide reaches the clip");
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
    let _ = prepare(&mut show, &doc, &media, ctx, 0.0, &[], room);
    show.frames.run_inline(16);
    let enter = show.state.goto(&doc, 1);
    assert!(show.apply(enter, &doc, 1.0));
    let _ = prepare(&mut show, &doc, &media, ctx, 1.0, &[], room);
    assert_eq!(show.frames.shown_slide(), Some(1));
    let got = show.frames.current_source(ctx).expect("the prefetched slide is shown");
    let got = &got.image;
    let want = render_frame(&doc, 1, ShowState::timeline(&doc, 1), 0, 0.0, size, vec![], &[], 0, &[], &[], None);
    assert_eq!(got.size, want.size);
    assert_eq!(got.pixels, want.pixels);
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
    let fast = render_frame(&doc, 0, tl.clone(), 0, 0.25, size, vec![], &[], 0, &[], &[], Some(&back));
    let full = render_frame(&doc, 0, tl, 0, 0.25, size, vec![], &[], 0, &[], &[], None);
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
    let _ = prepare(&mut show, &doc, &media, ctx, 0.0, &[], room);
    let old = *show.frames.current_texture().expect("the slide left is shown");
    let enter = show.state.goto(&doc, 1);
    assert_eq!(enter, ShowAction::Slide(1));
    assert!(show.apply(enter, &doc, 0.0));
    let tr = show.trans.as_ref().expect("the fade plays");
    assert_eq!(tr.from, Some(0));
    assert_eq!(show.frames.current_texture(), Some(&old), "the transition keeps the frame left on screen");
    assert_eq!(show.frames.shown_slide(), Some(0));
    let _ = prepare(&mut show, &doc, &media, ctx, 0.1, &[], room);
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
    let _ = prepare(&mut show, &doc, &media, ctx, 0.0, &[], room);
    let a = show.state.next(&doc);
    assert_eq!(a, ShowAction::Slide(1));
    assert!(show.apply(a, &doc, 0.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    let _ = prepare(&mut show, &doc, &media, ctx, 1.0, &[], room);
    let a = show.state.prev(&doc);
    assert_eq!(a, ShowAction::Slide(0));
    assert!(show.apply(a, &doc, 1.0));
    let tr = show.trans.as_ref().expect("going back plays a transition");
    assert_eq!((tr.kind.as_str(), tr.reverse, tr.from), ("push", true, Some(1)), "B's push, reversed, not A's fade");

    // Forward again: B's own transition, forward.
    let _ = prepare(&mut show, &doc, &media, ctx, 2.0, &[], room);
    let a = show.state.next(&doc);
    assert!(show.apply(a, &doc, 2.0));
    let tr = show.trans.as_ref().expect("B's push plays");
    assert_eq!((tr.kind.as_str(), tr.reverse), ("push", false));

    // A jump to an earlier slide is not Back: the slide's own transition plays.
    let _ = prepare(&mut show, &doc, &media, ctx, 3.0, &[], room);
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
    assert_eq!(std::mem::take(&mut show.media_cues), [(id, "play".to_string())]);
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
    assert_eq!(std::mem::take(&mut show.media_cues), [(id, "play".to_string())]);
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
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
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
        assert_eq!(h.state().show.as_ref().expect("still showing").state.slide, 1, "the plain wheel turns the page");
    }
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
    for presenter in [false, true] {
        for (name, before, command, after, keep) in &rows {
            let mut show = Show::new(&doc, before.slide, false, true);
            show.view = view;
            for digit in before.typed.chars() {
                let command = digits[digit.to_digit(10).unwrap() as usize];
                assert!(run_command(&mut show, &doc, 0.0, command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom));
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
            let mut tool = ShowTool { show: &mut show, doc: &doc, under: None, out: &mut out };
            for key in [ToolKey::Submit, ToolKey::Cancel, ToolKey::delete(false)] {
                assert!(!tool.key(&key, &mut cx), "the show scope owns {key:?}");
            }
            assert!(out.keep && out.actions.is_empty(), "tool keys cannot enqueue navigation beside the scope's command");
            assert_eq!(read(&show), *before, "tool keys leave command state alone");
            assert_eq!(
                run_command(&mut show, &doc, 1.0, *command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom),
                *keep,
                "{name}, presenter={presenter}"
            );
            assert_eq!(read(&show), *after, "{name}, presenter={presenter}");
        }
        for (number, command) in digits.into_iter().enumerate() {
            let mut show = Show::new(&doc, 0, false, true);
            assert!(run_command(&mut show, &doc, 1.0, command, if presenter { ShowWindow::Presenter } else { ShowWindow::Audience }, &zoom));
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
    let services = Services { presenter: Some(Box::new(Mock(bridge.clone()))) };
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
