//! Picture Format ▸ Picture Styles: the ribbon row follows the window width.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_engine::cmd::picture_style::STYLES;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// A blank slide with one selected picture, on the Picture Format tab, in a `width` px window.
fn picture_format(width: f32) -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    // This fixture's pixels are generated here and belong to this test.
    let pixels = (0..4).flat_map(|_| [40, 120, 200, 255]).collect();
    let png = deckcraft_render::Image { width: 2, height: 2, pixels }.to_png();
    let data = deckcraft_engine::cmd::base64_encode(&png);
    let id = s.execute("insert.picture", &json!({"data": data, "name": "a.png", "rect": [200, 100, 400, 250]})).unwrap()["id"].clone();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
<<<<<<< HEAD
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(width, 900.0)), |_| {});
    h.state_mut().ui.tab = "Picture Format".into();
=======
    let mut app = SlideApp::new(s, Services::default());
    app.ui.tab = "Picture Format".into();
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(width, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(4);
    h
}

/// Picture Styles tiles in the ribbon row (the More menu is closed).
fn inline_styles(h: &Harness<'_, SlideApp>) -> usize {
    STYLES.iter().filter(|(_, label)| h.query_by_label(label).is_some()).count()
}

/// Whether the ribbon row overflows the window and shows its scroll arrow.
fn scrolls(h: &Harness<'_, SlideApp>) -> bool {
    h.query_by_label("Scroll ribbon right").is_some()
}

/// The right edge of the rightmost Picture Styles tile in the row.
fn styles_end(h: &Harness<'_, SlideApp>) -> f32 {
    STYLES.iter().filter_map(|(_, label)| h.query_by_label(label)).map(|node| node.rect().max.x).fold(f32::NEG_INFINITY, f32::max)
}

#[test]
fn a_resize_alone_settles_the_styles_row() {
    // No pointer event follows the resize, so only the app's own frames can bring the row to the new width. The row
    // scrolls rather than giving up styles (`RibbonFit::Scroll`, a fixed `tiles(6, 2)` strip), so the settled layout
    // shows in the scroll arrow and in where the styles sit.
    const NARROW: f32 = 1280.0;
    const WIDE: f32 = 2600.0;
    let mut h = picture_format(NARROW);
    h.run_ok();
    assert!(inline_styles(&h) > 0, "the row shows styles");
    assert!(scrolls(&h), "the Picture Format row overflows a {NARROW} px window");
    h.set_size(egui::vec2(WIDE, 900.0));
    assert!(h.run_ok().is_some(), "the app settles after a resize");
    assert!(!scrolls(&h), "the row still scrolls after growing to {WIDE} px");
    assert!(styles_end(&h) <= WIDE, "every style sits inside the {WIDE} px window");
    h.set_size(egui::vec2(NARROW, 900.0));
    h.run_ok();
    assert!(scrolls(&h), "the row does not scroll again after shrinking to {NARROW} px");
}
