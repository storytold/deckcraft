//! Ribbon popups: what they open with and how they name their rows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use deckcraft_color::ColorTransform;
use deckcraft_engine::Session;
use deckcraft_model::style::Shadow;
use deckcraft_model::text::{LevelStyle, RunProps};
use deckcraft_model::{ColorRef, Line, Rgba, ShapeId, ShapeKind};
use egui::accesskit::{Role, Toggled};
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use super::picture_styles_tests::picture_format;
use crate::{Services, SlideApp};

const WIDTH: f32 = 1440.0;

#[test]
fn compress_options_open_with_the_print_resolution_chosen() {
    let mut h = picture_format(WIDTH);
    h.get_by_label("Compress Pictures").click();
    h.run_steps(4);
    let print = h.get_by_role_and_label(Role::RadioButton, "Print (220 ppi): excellent quality on most printers and screens");
    assert_eq!(print.accesskit_node().toggled(), Some(Toggled::True), "the session's resolution is chosen when the options open");
}

/// The Animations popup tiles stand no taller than about twice the ribbon strip's, and the last animation in
/// the list can be scrolled into the window and picked there (#2692: at the card size only a few rows stood
/// in the window and the rest of the list was off screen).
#[test]
fn animation_popup_tiles_match_strip_size_and_the_last_one_can_be_picked() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    let strip_tile = h.get_by_role_and_label(Role::RadioButton, "Appear").rect();
    // The gallery's More button stands in the strip's row; another group may offer a More of its own.
    let more = h
        .query_all_by_role_and_label(Role::Button, "More")
        .min_by(|a, b| {
            let dist = |n: &egui_kittest::Node<'_>| (n.rect().center().y - strip_tile.center().y).abs();
            dist(a).partial_cmp(&dist(b)).unwrap_or(std::cmp::Ordering::Equal)
        })
        .expect("the Animations gallery has a More button");
    more.click();
    h.run_steps(4);
    let first_popup_tile = h.get_by_role_and_label(Role::ListItem, "Appear").rect();
    assert!(
        first_popup_tile.height() < strip_tile.height() * 2.0,
        "popup tiles ({} tall) are strip-sized ({} tall), so rows of the list stand in the window",
        first_popup_tile.height(),
        strip_tile.height()
    );
    // Wheel over the popup until the list's last tile stands in the window, then pick it there.
    h.input_mut().events.push(egui::Event::PointerMoved(first_popup_tile.center()));
    for _ in 0..8 {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.run_steps(6);
    let last = h.get_by_role_and_label(Role::ListItem, "Custom Path");
    let window = h.ctx.content_rect();
    assert!(
        last.rect().max.y <= window.max.y && last.rect().min.y >= window.min.y,
        "the last tile stands inside the window at {:?}, after scrolling",
        last.rect()
    );
    last.click();
    h.run_steps(4);
    let picked = {
        let active = h.state().session.active().expect("the sample deck is active");
        active.doc.slides[active.selection.slide].animations.iter().any(|a| a.effect == "customPath")
    };
    assert!(picked, "picking the scrolled-to tile applies its animation");
}

#[test]
fn add_animation_shows_effect_names_as_written() {
    let mut h = picture_format(WIDTH);
    h.state_mut().ui.tab = "Animations".into();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Add Animation").click();
    h.run_steps(4);
    assert!(h.query_by_label("Grow & Turn").is_some(), "the ampersand of an effect name is taken as a mnemonic marker");
}

fn open_text_effect_menu(h: &mut Harness<'_, SlideApp>, menu: &str, slider: &str) {
    assert!(h.query_by_role_and_label(Role::Slider, slider).is_none());
    h.get_by_role_and_label(Role::Button, menu).focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, menu).is_focused());
    h.key_press(Key::Space);
    h.run_steps(3);
}

fn type_text_effect_value(h: &mut Harness<'_, SlideApp>, label: &str, value: &str) {
    h.get_by_role_and_label(Role::SpinButton, label).focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::SpinButton, label).is_focused());
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_role_and_label(Role::SpinButton, label).type_text(value);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::SpinButton, label).value().is_some_and(|text| text.starts_with(value)));
}

fn assert_text_effect_value(h: &Harness<'_, SlideApp>, label: &str, expected: f64) {
    let shown = h.get_by_role_and_label(Role::Slider, label).accesskit_node().numeric_value().unwrap();
    assert!((shown - expected).abs() < 1e-6, "{label} shows {shown}, expected the inherited value {expected}");
}

#[test]
fn ribbon_keyboard_text_effects_show_inherited_cell_values_and_keep_the_document_clean() {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let table =
        session.execute("insert.table", &json!({"rows": 1, "cols": 2, "rect": [100, 100, 300, 80], "data": [["Other", "Selected"]]})).unwrap();
    let table = ShapeId(u32::try_from(table["id"].as_u64().unwrap()).unwrap());
    let cell = (0, 1);
    let outline_width = 3.0;
    let shadow = Shadow {
        color: ColorRef::rgb(Rgba::BLACK).with(ColorTransform::Alpha(75_000)),
        blur: 3.0,
        dist: 2.0,
        dir: 45.0,
        inner: false,
        sx: 1.0,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: String::new(),
        rotate_with_shape: false,
    };
    let shadow_transparency = (1.0 - shadow.color.alpha()) * 100.0;
    {
        let state = session.doc_mut().unwrap();
        let shapes = deckcraft_engine::shapes_mut(Arc::make_mut(&mut state.doc), &state.selection).unwrap();
        let shape = deckcraft_model::find_shape_mut(shapes, table).unwrap();
        let ShapeKind::Table(table) = &mut shape.kind else { panic!("the fixture has a table") };
        // The selected cell inherits both effects from its own list style; the first cell has neither.
        let body = &mut table.cell_mut(cell.0, cell.1).unwrap().text;
        body.list_style.set(
            body.paragraphs[0].level,
            LevelStyle {
                run: RunProps { outline: Some(Line::solid(ColorRef::rgb(Rgba::BLACK), outline_width)), shadow: Some(shadow), ..Default::default() },
                ..Default::default()
            },
        );
    }
    session.execute("text.edit", &json!({"id": table.0, "cell": cell})).unwrap();
    session.execute("text.selectAll", &json!({})).unwrap();
    deckcraft_engine::cmd::file::mark_saved(&mut session, None).unwrap();

    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Shape Format".into();
    h.run_steps(3);
    let state = h.state().session.active().unwrap();
    let document = Arc::clone(&state.doc);
    let selection = state.selection.text.clone().unwrap();
    assert_eq!(selection.cell, Some(cell));
    assert_eq!(selection.shape, table);
    assert!(selection.is_range());
    let undo = state.history.undo.len();
    let revision = state.revision;
    let assert_unedited = |h: &Harness<'_, SlideApp>, action: &str| {
        let state = h.state().session.active().unwrap();
        assert!(Arc::ptr_eq(&state.doc, &document) && !state.is_dirty(), "{action} preserves the saved presentation");
        assert_eq!(state.history.undo.len(), undo, "{action} adds no undo step");
        assert_eq!(state.selection.text.as_ref(), Some(&selection), "{action} preserves the selected table text");
    };

    for (menu, slider, expected) in [("Text Outline", "Width", outline_width), ("Text Effects", "Transparency", shadow_transparency)] {
        open_text_effect_menu(&mut h, menu, slider);
        assert_text_effect_value(&h, slider, expected);

        type_text_effect_value(&mut h, slider, "9");
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert_unedited(&h, "cancelling a changed draft");

        if h.query_by_role_and_label(Role::Slider, slider).is_none() {
            open_text_effect_menu(&mut h, menu, slider);
        } else {
            assert!(h.get_by_role_and_label(Role::SpinButton, slider).value().is_some_and(|text| !text.starts_with('9')));
        }
        assert_text_effect_value(&h, slider, expected);

        // The draft has a different spelling from the inherited value, so accepting it can be observed.
        let unchanged_draft = format!("0{expected}");
        type_text_effect_value(&mut h, slider, &unchanged_draft);
        h.key_press(Key::Enter);
        h.run_steps(3);
        assert_unedited(&h, "committing the inherited value unchanged");

        if h.query_by_role_and_label(Role::Slider, slider).is_some() {
            assert!(h.get_by_role_and_label(Role::SpinButton, slider).value().is_some_and(|text| !text.starts_with(unchanged_draft.as_str())));
            assert_text_effect_value(&h, slider, expected);
            h.key_press(Key::Escape);
            h.run_steps(3);
        }
        assert!(h.query_by_role_and_label(Role::Slider, slider).is_none(), "{menu} closes through the keyboard");
        assert_unedited(&h, "closing the menu");
        assert_eq!(h.state().session.active().unwrap().revision, revision, "{menu} leaves the document revision unchanged");
    }

    // A changed value takes the same route and creates one real, undoable edit.
    open_text_effect_menu(&mut h, "Text Effects", "Transparency");
    let changed_transparency = 35.0;
    type_text_effect_value(&mut h, "Transparency", &changed_transparency.to_string());
    h.key_press(Key::Enter);
    h.run_steps(3);
    let state = h.state().session.active().unwrap();
    assert!(state.is_dirty());
    assert_eq!(state.history.undo.len(), undo + 1);
    let ShapeKind::Table(table) = &state.shape(table).unwrap().kind else { panic!("the edited shape is still a table") };
    let shadow = table.cell(cell.0, cell.1).unwrap().text.paragraphs[0].runs[0].props.shadow.as_ref().unwrap();
    assert!(((1.0 - shadow.color.alpha()) * 100.0 - changed_transparency).abs() < 1e-6);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_unedited(&h, "undoing a changed value");
}
