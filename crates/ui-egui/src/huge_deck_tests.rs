//! Large presentations in the editor: views that list every slide lay out only what is in view.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};
use deckcraft_engine::Session;

fn harness(n: usize) -> egui_kittest::Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    for _ in 1..n {
        s.execute("slide.new", &json!({})).unwrap();
    }
<<<<<<< HEAD
    crate::test_harness::harness(s, Services::default())
}

/// Thumbnails rendered since the harness began: each one is a held entry or an evicted one. The store's per-frame
/// `uploads` count is rolled over when a frame ends, so it reads zero between harness steps.
fn renders(h: &egui_kittest::Harness<'_, SlideApp>) -> usize {
    let stats = crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx);
    stats.entries + stats.evicted
}

/// The thumbnails rendered by `frames` more frames.
fn step_uploads(h: &mut egui_kittest::Harness<'_, SlideApp>, frames: usize) -> usize {
    let before = renders(h);
    h.run_steps(frames);
    renders(h) - before
=======
    egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        SlideApp::new(s, Services::default()),
    )
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
}

/// Outline view of 2000 slides lays out the slides in view (and the current one), not all 2000
/// title editors every frame (40 ms a frame in a release build, growing with the text).
#[test]
fn the_outline_of_a_huge_deck_lays_out_only_what_is_in_view() {
    let mut h = harness(2000);
    h.state_mut().run("view.outline", json!({})).unwrap();
    h.run_steps(3);
    let editors = h.query_all_by_role(Role::TextInput).count();
    assert!(editors > 5 && editors < 200, "{editors} text editors laid out");
    // The current slide is always laid out, wherever it is.
    h.state_mut().run("slide.go", json!({"index": 1500})).unwrap();
    h.run_steps(3);
    assert!(h.query_all_by_role(Role::TextInput).count() < 200);
    assert_eq!(h.state().session.doc().unwrap().selection.slide, 1500);
}

/// The thumbnail pane of an 800-slide deck renders only the thumbnails in view. When every row
/// asked for one, a deck bigger than the 600-entry thumbnail cache evicted its own thumbnails before
/// the pane was done, so the pane kept rendering and flashing white forever (#969).
#[test]
fn the_thumbnail_pane_of_a_huge_deck_renders_only_the_slides_in_view() {
    let mut h = harness(800);
    h.run_steps(60);
    let settled = crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries;
    assert!(settled > 3 && settled < 60, "{settled} thumbnails rendered");
    // The visible thumbnails are done: more frames render nothing new.
    h.run_steps(10);
    assert_eq!(crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries, settled);
    // Scrolled far down, the slides now in view get their thumbnails, and only those.
    h.hover_at(egui::pos2(100.0, 450.0));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -40_000.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
    });
    h.run_steps(60);
    let scrolled = crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries;
    assert!(scrolled > settled && scrolled < 2 * settled + 10, "{scrolled} thumbnails after scrolling (was {settled})");
}

/// The same in the Slide Sorter: only the cells in view render a thumbnail (#969).
#[test]
fn the_sorter_of_a_huge_deck_renders_only_the_slides_in_view() {
    let mut h = harness(800);
    h.state_mut().ui.view = crate::ViewMode::Sorter;
    h.run_steps(60);
    let settled = crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries;
    assert!(settled > 3 && settled < 80, "{settled} thumbnails rendered");
    h.run_steps(10);
    assert_eq!(crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries, settled);
}

/// Uploads distinguish a settled cache from one that keeps rendering the same rows.
#[test]
fn a_settled_thumbnail_pane_renders_nothing_more() {
    let mut h = harness(800);
    let initial = renders(&h);
    let rendered = initial + step_uploads(&mut h, 60);
    let held = crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries;
    // Every thumbnail held was rendered, and the pane did not render many it then threw away:
    // this is the assertion a count of held thumbnails cannot make, and it comes first so that a
    // thrashing pane is reported as thrashing rather than as holding too few.
    assert!(rendered >= held, "{rendered} renders for {held} thumbnails");
    assert!(rendered < held * 2, "{rendered} renders for {held} thumbnails: the pane is re-rendering");
    assert!(held > 3 && held < 60, "{held} thumbnails held");

    // Ten more frames of the same view: not one more render.
    assert_eq!(step_uploads(&mut h, 10), 0, "a settled pane renders nothing more");
    assert_eq!(crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries, held);

    // Scrolled far down: the slides now in view are rendered, and only those -- the renders go up
    // by about a screen's worth, not by the whole deck.
    h.hover_at(egui::pos2(100.0, 450.0));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -40_000.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
    });
    let after = rendered + step_uploads(&mut h, 60);
    // Measured: 8 held and 8 rendered at rest, 24 rendered after the scroll -- the rows it
    // landed on plus the ones it passed over, not the 800 slides of the deck.
    assert!(after > rendered, "the slides now in view are rendered: {after} vs {rendered}");
    assert!(after < 100, "{after} renders after one scroll of an 800-slide deck (was {rendered})");
    // And it settles again.
    assert_eq!(step_uploads(&mut h, 10), 0, "settled again");
}

/// The same for the Slide Sorter: it settles, and stays settled.
#[test]
fn a_settled_sorter_renders_nothing_more() {
    let mut h = harness(800);
    h.state_mut().ui.view = crate::ViewMode::Sorter;
    let initial = renders(&h);
    let rendered = initial + step_uploads(&mut h, 60);
    let held = crate::thumb_source::thumbnails(&h.ctx).cache().statistics(&h.ctx).entries;
    assert!(rendered >= held && rendered < held * 2, "{rendered} renders for {held} thumbnails");
    assert!(held > 3 && held < 80, "{held} thumbnails held");
    assert_eq!(step_uploads(&mut h, 10), 0, "a settled sorter renders nothing more");
}
