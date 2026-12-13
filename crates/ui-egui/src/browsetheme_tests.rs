//! Design themes from a picked file or the current presentation.

use std::sync::Arc;

use craft::host::{Picked, ScriptedFiles};

use deckcraft_color::{Rgba, SchemeSlot};
use deckcraft_engine::Session;
use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};

#[test]
fn browse_button_applies_the_picked_files_theme() {
    let mut brand = Session::with_new();
    brand.execute("design.fonts", &json!({"major": "Lato", "minor": "Lato"})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&brand.active().unwrap().doc, "pptx").unwrap();
    let files = Arc::new(ScriptedFiles::answering([Picked::Contents(vec![("Brand.pptx".into(), bytes)])]).hosted());
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "title", "title": "Hello"})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |p| {
        p.host = p.host.clone().with_files(files.clone())
    });
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(3);
    h.get_by_label("Browse for Themes…").click();
    h.run_steps(3);
    assert!(files.requests().iter().any(|request| request.purpose == "theme"));
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, "Lato");
}

#[test]
fn browse_button_applies_a_deferred_ticket_without_a_blocking_picker() {
    let mut brand = Session::with_new();
    brand.execute("design.fonts", &json!({"major": "Lato", "minor": "Lato"})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&brand.active().unwrap().doc, "pptx").unwrap();
    let files = Arc::new(ScriptedFiles::held());
    let mut h =
        crate::test_harness::harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |p| {
            p.host = p.host.clone().with_files(files.clone())
        });
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(3);
    let before = h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin.clone();
    h.get_by_label("Browse for Themes…").click();
    h.run_steps(3);
    assert_eq!(files.requests().last().unwrap().purpose, "theme");
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, before);
    assert!(files.answer(Picked::Contents(vec![("Brand.pptx".into(), bytes)])).is_some());
    h.run_steps(3);
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.fonts.major.latin, "Lato");
}

fn click_themes_more(h: &Harness<'_, SlideApp>, opened_label: &str) {
    let strip = h.get_by_role_and_label(Role::RadioButton, opened_label);
    let mut parent = strip.parent();
    while let Some(node) = parent {
        if let Some(more) = node.query_all_by_role_and_label(Role::Button, "More").next() {
            more.click();
            return;
        }
        parent = node.parent();
    }
    panic!("the Themes gallery has no More button");
}

#[test]
fn opened_theme_can_be_restored_from_design_gallery() {
    check_opened_theme_gallery("Moss Signal", "Moss Signal (opened presentation)");
}

#[test]
fn an_opened_theme_has_a_distinct_caption_even_when_named_like_a_builtin() {
    check_opened_theme_gallery("Ember", "Ember (opened presentation)");
}

fn check_opened_theme_gallery(theme_name: &str, opened_label: &str) {
    // Generate a PPTX with the accent from the Moss Signal reproduction.
    let mut source = Session::with_new();
    source.execute("design.colors", &json!({"name": "Moss Signal Accents", "colors": {"accent1": "#17866B"}})).unwrap();
    source
        .edit(|doc, _| {
            Arc::make_mut(&mut doc.masters[0]).theme.name = theme_name.into();
            Ok(())
        })
        .unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&source.active().unwrap().doc, "pptx").unwrap();
    let mut session = Session::new();
    session.execute("file.openBytes", &json!({"name": "Moss Signal.pptx", "data": deckcraft_engine::cmd::base64_encode(&bytes)})).unwrap();
    let opened = session.active().unwrap().doc.clone();

    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(4);
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, opened_label).accesskit_node().toggled(), Some(Toggled::True));
    assert!(h.query_by_role_and_label(Role::RadioButton, "Moss Signal Accents").is_some());

    h.get_by_role_and_label(Role::RadioButton, "Ember").click();
    h.run_steps(4);
    let switched = h.state().session.active().unwrap().doc.clone();
    assert_eq!(switched.masters[0].theme.name, "Ember");
    assert_ne!(switched.masters[0].theme, opened.masters[0].theme);
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Ember").accesskit_node().toggled(), Some(Toggled::True));

    click_themes_more(&h, opened_label);
    h.run_steps(4);
    let original = h.get_by_role_and_label(Role::ListItem, opened_label);
    assert_ne!(original.accesskit_node().is_selected(), Some(true));
    original.click();
    h.run_steps(4);
    let restored = &h.state().session.active().unwrap().doc;
    assert_eq!(restored.masters, opened.masters);
    assert_eq!(restored.slides, opened.slides);
    assert_eq!(restored.masters[0].theme.colors.get(SchemeSlot::Accent1), Rgba::rgb(0x17, 0x86, 0x6B));
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, opened_label).accesskit_node().toggled(), Some(Toggled::True));

    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(h.state().session.active().unwrap().doc.masters, switched.masters);
}

#[test]
fn opened_color_and_font_schemes_can_be_restored_independently_from_design() {
    let mut source = Session::with_new();
    source.execute("design.colors", &json!({"name": "Moss Signal Accents", "colors": {"accent1": "#17866B"}})).unwrap();
    source.execute("design.fonts", &json!({"name": "Moss Signal Text", "major": "Lato", "minor": "Liberation Serif"})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&source.active().unwrap().doc, "pptx").unwrap();
    let mut session = Session::new();
    session.execute("file.openBytes", &json!({"name": "Moss Signal.pptx", "data": deckcraft_engine::cmd::base64_encode(&bytes)})).unwrap();
    let opened = session.active().unwrap().design_master().unwrap().theme.clone();

    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(4);
    pick_design_scheme(&mut h, "Colors", "Ocean");
    pick_design_scheme(&mut h, "Fonts", "Inter");
    let switched = h.state().session.active().unwrap().design_master().unwrap().theme.clone();
    assert_ne!(switched.colors, opened.colors);
    assert_ne!(switched.fonts, opened.fonts);

    pick_design_scheme(&mut h, "Colors", "Moss Signal Accents (opened presentation)");
    let theme = &h.state().session.active().unwrap().design_master().unwrap().theme;
    assert_eq!(theme.colors, opened.colors);
    assert_eq!(theme.fonts, switched.fonts);

    pick_design_scheme(&mut h, "Fonts", "Moss Signal Text (opened presentation)");
    assert_eq!(h.state().session.active().unwrap().design_master().unwrap().theme, opened);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    let theme = &h.state().session.active().unwrap().design_master().unwrap().theme;
    assert_eq!(theme.fonts, switched.fonts);
    assert_eq!(theme.colors, opened.colors);
}

fn pick_design_scheme(h: &mut Harness<'_, SlideApp>, menu: &str, scheme: &str) {
    h.get_by_label(menu).click();
    h.run_steps(2);
    h.get_by_label(scheme).click();
    h.run_steps(4);
}
