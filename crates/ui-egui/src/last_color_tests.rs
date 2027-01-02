//! Shape Fill and Shape Outline remember the last colour picked from their menu, and a click on
//! the button itself applies it again to the next selection, as in PowerPoint (#1080).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::{ColorBase, ColorRef, Fill, ShapeId};
use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// Two rectangles, the first selected; the second starts red with a blue outline.
fn harness(tab: &str) -> (Harness<'static, SlideApp>, [ShapeId; 2]) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut ids = [ShapeId(0); 2];
    for (i, x) in [100.0, 300.0].iter().enumerate() {
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100.0, 80.0, 60.0]})).unwrap();
        ids[i] = ShapeId(r["id"].as_u64().unwrap() as u32);
    }
    s.execute("selection.select", &json!({"ids": [ids[1].0]})).unwrap();
    s.execute("shape.fill", &json!({"color": "#FF0000"})).unwrap();
    s.execute("shape.line", &json!({"color": "#0000FF", "width": 3})).unwrap();
    s.execute("selection.select", &json!({"ids": [ids[0].0]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = tab.into();
    h.run_steps(3);
    (h, ids)
}

fn select(h: &mut Harness<'static, SlideApp>, id: ShapeId) {
    h.state_mut().session.execute("selection.select", &json!({"ids": [id.0]})).unwrap();
    h.run_steps(3);
}

/// Open the drop-down arrow of a split button, type a hex colour into "More Colors…" and press Enter.
fn pick_hex(h: &mut Harness<'static, SlideApp>, button: &str, hex: &str) {
    // The split button exposes its main and arrow targets separately, named for this command.
    let arrow = h.get_by_role_and_label(egui::accesskit::Role::Button, &format!("{button} options")).rect().center();
    h.input_mut().events.push(Event::PointerMoved(arrow));
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos: arrow, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(2);
    let field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "More Colors…").rect().center();
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos: field, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.input_mut().events.push(Event::Text(hex.into()));
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(2);
}

fn fill_rgb(h: &Harness<'static, SlideApp>, id: ShapeId) -> Option<String> {
    let sh = h.state().session.active().unwrap().shape(id).unwrap();
    match sh.fill.as_ref()? {
        Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, .. } } => Some(rgb.hex()),
        _ => None,
    }
}

fn line_rgb(h: &Harness<'static, SlideApp>, id: ShapeId) -> Option<String> {
    let sh = h.state().session.active().unwrap().shape(id).unwrap();
    match sh.line.as_ref()?.fill.as_ref()? {
        Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, .. } } => Some(rgb.hex()),
        _ => None,
    }
}

fn line_width(h: &Harness<'static, SlideApp>, id: ShapeId) -> Option<f64> {
    h.state().session.active().unwrap().shape(id).unwrap().line.as_ref()?.width
}

fn chart_fill(h: &Harness<'static, SlideApp>, id: ShapeId) -> Option<Fill> {
    match &h.state().session.active().unwrap().shape(id).unwrap().kind {
        deckcraft_model::ShapeKind::Chart(chart) => chart.chart_fill.clone(),
        _ => None,
    }
}

#[test]
fn home_shape_fill_palette_formats_a_classic_chart() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = ShapeId(s.execute("insert.chart", &json!({"type": "column"})).unwrap()["id"].as_u64().unwrap() as u32);
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Home".into();
    h.run_steps(3);

    h.get_by_label("Shape Fill").click();
    h.run_steps(3);
    assert!(matches!(chart_fill(&h, id), Some(Fill::Solid { .. })), "the Home split-button applies its last fill to the chart");

    let arrow = h.get_by_role_and_label(egui::accesskit::Role::Button, "Shape Fill options").rect().center();
    h.input_mut().events.push(Event::PointerMoved(arrow));
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos: arrow, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(2);
    h.get_by_label("No Fill").click();
    h.run_steps(3);
    assert_eq!(chart_fill(&h, id), Some(Fill::None), "the Home palette's No Fill action applies to the chart");
}

fn fill_reapplies(tab: &str) {
    let (mut h, [a, b]) = harness(tab);
    pick_hex(&mut h, "Shape Fill", "00AA55");
    assert_eq!(fill_rgb(&h, a).as_deref(), Some("00AA55"), "the menu pick applies to the selection");
    let picked = fill_rgb(&h, a);
    let before = fill_rgb(&h, b);
    select(&mut h, b);
    assert_eq!(fill_rgb(&h, b), before, "selecting alone changes nothing");
    h.get_by_label("Shape Fill").click();
    h.run_steps(3);
    assert_eq!(fill_rgb(&h, b), picked, "the button applies the last colour");
    assert_ne!(fill_rgb(&h, b), before);
}

fn outline_reapplies(tab: &str) {
    let (mut h, [a, b]) = harness(tab);
    pick_hex(&mut h, "Shape Outline", "AA5500");
    assert_eq!(line_rgb(&h, a).as_deref(), Some("AA5500"), "the menu pick applies to the selection");
    let picked = line_rgb(&h, a);
    let before = line_rgb(&h, b);
    let width = line_width(&h, b);
    select(&mut h, b);
    assert_eq!(line_rgb(&h, b), before, "selecting alone changes nothing");
    h.get_by_label("Shape Outline").click();
    h.run_steps(3);
    assert_eq!(line_rgb(&h, b), picked, "the button applies the last colour");
    assert_ne!(line_rgb(&h, b), before);
    assert_eq!(line_width(&h, b), width, "recolouring leaves the weight alone");
}

#[test]
fn home_shape_fill_button_reapplies_the_last_colour() {
    for tab in ["Home", "Shape Format"] {
        for outline in [false, true] {
            if outline {
                outline_reapplies(tab);
            } else {
                fill_reapplies(tab);
            }
            let (mut h, [a, _]) = harness(tab);
            let command = if outline { "shape.line" } else { "shape.fill" };
            h.state_mut().run(command, json!({"none": true})).unwrap();
            let uncoloured = h.state().session.active().unwrap().shape(a).unwrap().clone();
            h.get_by_label(if outline { "Shape Outline" } else { "Shape Fill" }).click();
            h.run_steps(3);
            let coloured = h.state().session.active().unwrap().shape(a).unwrap();
            if outline {
                assert_ne!(coloured.line, uncoloured.line, "a press before a pick supplies an outline");
                assert!(coloured.line.as_ref().and_then(|line| line.fill.as_ref()).is_some_and(|fill| matches!(fill, Fill::Solid { .. })));
            } else {
                assert_ne!(coloured.fill, uncoloured.fill, "a press before a pick supplies a fill");
                assert!(matches!(coloured.fill, Some(Fill::Solid { .. })));
            }
        }
    }
}

/// The colour of the first run of a shape's text, as hex when it is a plain RGB colour.
fn text_rgb(h: &Harness<'static, SlideApp>, id: ShapeId) -> Option<String> {
    let sh = h.state().session.active().unwrap().shape(id).unwrap();
    match sh.text.as_ref()?.paragraphs[0].runs[0].props.fill.as_ref()? {
        Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, .. } } => Some(rgb.hex()),
        _ => None,
    }
}

/// Font Color's button applies the colour last picked from its menu to the next selection, not a fixed
/// colour (#2130).
#[test]
fn font_color_button_reapplies_the_last_colour() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut ids = [ShapeId(0); 2];
    for (i, x) in [100.0, 300.0].iter().enumerate() {
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100.0, 80.0, 60.0], "text": "Hi"})).unwrap();
        ids[i] = ShapeId(r["id"].as_u64().unwrap() as u32);
    }
    s.execute("selection.select", &json!({"ids": [ids[0].0]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Home".into();
    h.run_steps(3);

    pick_hex(&mut h, "Font Color", "00AA55");
    assert_eq!(text_rgb(&h, ids[0]).as_deref(), Some("00AA55"), "the menu pick applies to the selection");
    select(&mut h, ids[1]);
    assert_ne!(text_rgb(&h, ids[1]).as_deref(), Some("00AA55"), "selecting alone changes nothing");
    h.get_by_label("Font Color").click();
    h.run_steps(3);
    assert_eq!(text_rgb(&h, ids[1]).as_deref(), Some("00AA55"), "the button applies the last colour");
}

/// Font Color's bar shows the last pick as the slide's text will show it: through the slide's own master, not the
/// first one (CodeRabbit on #2663).
#[test]
fn font_color_bar_resolves_through_the_slides_master() {
    use deckcraft_model::{LayoutId, MasterId, SchemeSlot};
    use std::sync::Arc;

    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.edit(|doc, _| {
        let mut second = (*doc.masters[0]).clone();
        second.id = MasterId(999);
        second.layouts[0].id = LayoutId(9999);
        second.theme.colors.set(SchemeSlot::Accent1, deckcraft_color::Rgba::rgb(1, 2, 3));
        doc.masters.push(Arc::new(second));
        let slides = doc.slides.iter_mut().collect::<Vec<_>>();
        for slide in slides {
            Arc::make_mut(slide).layout = LayoutId(9999);
        }
        Ok(())
    })
    .unwrap();
    let h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    let accent = |scheme: deckcraft_color::ColorScheme| scheme.get(SchemeSlot::Accent1);
    assert_eq!(accent(h.state().slide_color_scheme()), deckcraft_color::Rgba::rgb(1, 2, 3), "the slide's master");
    assert_ne!(accent(h.state().color_scheme()), accent(h.state().slide_color_scheme()), "the first master differs");
}
