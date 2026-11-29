//! Textures stay within the renderer's `max_texture_side` (2048 in the test harness, as on many
//! GPUs and software fallbacks): bigger ones panicked in egui. Slide show on a big screen,
//! thumbnails, master views and presenter view of a very tall slide.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use crate::Services;
use crate::show::commands::{ShowCommands, ShowWindow, run_command};
use crate::test_harness::harness_with;
use deckcraft_engine::Session;

<<<<<<< HEAD
=======
fn harness(session: Session, size: egui::Vec2) -> egui_kittest::Harness<'static, SlideApp> {
    egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(size).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        SlideApp::new(session, Services::default()),
    )
}

>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
/// The tallest slide allowed (1 × 56): its thumbnails and presenter-view preview are tens of
/// thousands of pixels high at their usual widths.
fn tall_deck() -> Session {
    let mut s = Session::with_new();
    s.execute("design.slideSize", &json!({"w": 72, "h": 4032})).unwrap();
    s.execute("slide.new", &json!({})).unwrap();
    s
}

#[test]
fn a_slide_show_on_a_screen_wider_than_the_texture_limit() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    let mut h = harness_with(s, Services::default(), egui_kittest::Harness::builder().with_size(egui::vec2(2600.0, 1500.0)), |_| {});
    h.run_steps(2);
    h.state_mut().run("show.start", json!({})).unwrap();
    h.run_steps(4);
    assert!(h.state().show.is_some());
}

#[test]
fn a_very_tall_slide_in_the_editor_views_and_presenter_view() {
    let mut h = harness_with(tall_deck(), Services::default(), egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)), |_| {});
    h.run_steps(3);
    for (cmd, p) in [("view.sorter", json!({})), ("view.normal", json!({})), ("view.slideMaster", json!({})), ("view.closeMaster", json!({}))] {
        let _ = h.state_mut().run(cmd, p);
        h.run_steps(3);
    }
    h.state_mut().run("show.presenter", json!({"on": true})).unwrap();
    h.state_mut().run("show.start", json!({"from": 0})).unwrap();
    h.run_steps(4);
    assert!(h.state().show.is_some());
    let doc = h.state().session.active().unwrap().doc.clone();
    let now = h.ctx.input(|i| i.time);
    let pixels_per_point = h.ctx.pixels_per_point();
    let size = craft::behavior::kurbo::Size::new(doc.slide_size.width, doc.slide_size.height);
    let inherited = craft::ui::runtime::env::Env::of_root(&h.ctx).view().get::<craft::behavior::ZoomScheme>();
    let mut view = craft::behavior::CanvasView::new(h.ctx.content_rect(), size.to_rect().center(), 1.0);
    craft::behavior::canvas::zoom::fit_up_to(&mut view, size, pixels_per_point, inherited.max_device(), 0.0, &inherited);
    let scheme = inherited.with_hundred(view.zoom * f64::from(pixels_per_point));
    let zoom = crate::show::ShowZoomInputs { size, pixels_per_point, scheme: &scheme };
    let show = h.state_mut().show.as_mut().unwrap();
    assert!(run_command(show, &doc, now, ShowCommands::Grid, ShowWindow::Audience, &zoom));
    h.run_steps(4);
    assert!(h.state().show.as_ref().is_some_and(|show| show.grid));
}
