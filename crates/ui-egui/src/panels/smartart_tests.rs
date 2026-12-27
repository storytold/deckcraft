//! Diagram text edits, outline keys and gallery previews driven through the app.

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::test_harness::{harness, harness_with};
use crate::{Services, SlideApp};

fn levels(h: &Harness<'_, SlideApp>) -> Vec<(String, u8)> {
    let st = h.state().session.active().unwrap();
    let (_, d) = deckcraft_engine::cmd::smartart::selected(st).unwrap();
    d.nodes.into_iter().map(|n| (n.text, n.level)).collect()
}

fn line<'a>(h: &'a Harness<'_, SlideApp>, v: &'a str) -> egui_kittest::Node<'a> {
    h.get_all_by_value(v).find(|n| n.accesskit_node().role() == egui::accesskit::Role::TextInput).unwrap()
}

#[test]
fn text_pane_types_adds_and_demotes() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    assert!(h.query_all_by_label("Text Pane").any(|n| n.accesskit_node().role() != egui::accesskit::Role::Button), "the pane is titled");
    let initial = levels(&h);

    line(&h, "Build").click();
    h.run_steps(2);
    h.key_press(egui::Key::End);
    line(&h, "Build").type_text(" it");
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    let added = levels(&h);
    assert_eq!(added.len(), initial.len() + 1, "Enter adds one node");
    assert_eq!(added[0], initial[0]);
    assert_eq!(added[1].0, format!("{} it", initial[1].0), "Enter commits the acting line before adding its successor");
    assert!(added[2].0.is_empty());
    assert_eq!(added[2].1, added[1].1);

    let typed = "Test";
    h.event(egui::Event::Text(typed.into()));
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(4);
    let demoted = levels(&h);
    assert_eq!(&demoted[..2], &added[..2]);
    assert_eq!(demoted.len(), added.len());
    assert_eq!(demoted[2].0, typed, "the added line takes focus and Tab commits its draft");
    assert!(demoted[2].1 > added[2].1);

    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
    h.run_steps(4);
    let promoted = levels(&h);
    assert_eq!(&promoted[..2], &demoted[..2]);
    assert_eq!(promoted[2].0, demoted[2].0);
    assert_eq!(promoted[2].1, added[2].1, "Tab keeps focus so Shift+Tab promotes the same node");

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    assert_eq!(levels(&h), promoted, "an empty draft cannot remove a node whose engine text is still nonempty");
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    let emptied = levels(&h);
    assert_eq!(emptied.len(), promoted.len());
    assert!(emptied[2].0.is_empty(), "Tab commits the empty draft before changing the outline");
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    assert_eq!(levels(&h), added[..2], "empty Backspace removes one node and preserves its neighbours");

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    let singleton = levels(&h);
    assert_eq!(singleton.len() + 1, initial.len());
    assert!(singleton[0].0.is_empty());
    line(&h, "").click();
    h.run_steps(2);
    h.key_press(egui::Key::Backspace);
    h.run_steps(3);
    assert_eq!(levels(&h), singleton, "empty Backspace keeps the last node");
}

#[test]
fn home_convert_to_smartart_gallery_converts_the_text() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.textBox", &json!({"text": "Goals\nRevenue\nGrowth"})).unwrap();
    let mut h = harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.run_steps(3);
    h.get_by_label("Convert to Diagram").click();
    h.run_steps(3);
    let layout = deckcraft_engine::cmd::smartart::LAYOUTS.iter().find(|(kind, _)| *kind == "blockList").unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::ListItem, layout.1).click();
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    let (_, d) = deckcraft_engine::cmd::smartart::selected(st).expect("the text became a Diagram graphic");
    assert_eq!(d.kind, layout.0);
    assert_eq!(d.nodes.len(), 3);
}

#[test]
fn layout_gallery_shows_cached_pictures_and_previews_on_hover() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "process", "items": ["Plan", "Build", "Ship"]})).unwrap();
    let mut h = harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.state_mut().ui.tab = "SmartArt Design".into();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Layouts").click();
    h.run_steps(3);
    let first = crate::ribbon::diagram_thumbs::thumbnails(&h.ctx).cache().statistics(&h.ctx);
    assert!(first.entries > 0, "gallery pictures were drawn");
    let layout = deckcraft_engine::cmd::smartart::LAYOUTS.iter().find(|(kind, _)| *kind == "verticalBoxList").unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::ListItem, layout.1).hover();
    // The tile's rich tip opens after the pointer rests; each harness step advances 1/60 s.
    h.run_steps(60);
    let hovered = crate::ribbon::diagram_thumbs::thumbnails(&h.ctx).cache().statistics(&h.ctx);
    assert!(hovered.entries > first.entries, "hovering drew a preview of the graphic's own outline");
    let tile = h.get_by_role_and_label(egui::accesskit::Role::ListItem, layout.1).rect();
    let preview = h.get_by_role_and_label(egui::accesskit::Role::Image, layout.1).rect();
    assert!(preview.width() > tile.width() && preview.height() > tile.height(), "the hover picture is larger than its tile");
    assert!(preview.width() <= 312.0 && preview.height() <= 187.0, "the hover picture stays within the preview room");
    assert!(
        h.query_all_by_role_and_label(egui::accesskit::Role::Label, layout.1).any(|title| {
            let title = title.rect();
            title.bottom() <= preview.top() + 2.0
                && preview.top() - title.bottom() < 40.0
                && title.center().x >= preview.left()
                && title.center().x <= preview.right()
        }),
        "the preview displays the layout title above its picture"
    );
    h.run_steps(60);
    let settled = crate::ribbon::diagram_thumbs::thumbnails(&h.ctx).cache().statistics(&h.ctx);
    assert_eq!(settled.entries, hovered.entries, "pictures are cached, not redrawn every frame");
    h.get_by_role_and_label(egui::accesskit::Role::ListItem, layout.1).click();
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    assert_eq!(deckcraft_engine::cmd::smartart::selected(st).unwrap().1.kind, layout.0);
}

/// The layout gallery marks the selected graphic's own layout as the current tile, and no other.
#[test]
fn layout_gallery_marks_the_graphics_current_layout() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "process", "items": ["Plan", "Build", "Ship"]})).unwrap();
    let mut h = harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.state_mut().ui.tab = "SmartArt Design".into();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Layouts").click();
    h.run_steps(3);
    let label = |kind: &str| deckcraft_engine::cmd::smartart::LAYOUTS.iter().find(|(key, _)| *key == kind).unwrap().1;
    let selected = |label: &str| h.get_by_role_and_label(egui::accesskit::Role::ListItem, label).accesskit_node().is_selected();
    assert_eq!(selected(label("process")), Some(true), "the graphic's layout is the current tile");
    assert_ne!(selected(label("list")), Some(true), "another layout is not marked");
}

/// The insertion form reuses the pictured layout catalog without editing the slide until confirmed.
#[test]
fn diagram_chooser_selects_a_layout_by_key_and_inserts_only_on_confirmation() {
    use egui::accesskit::Role;
    use std::sync::Arc;

    let _gpu = crate::gpu_lock::gpu_lock();
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut h = harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.state_mut().ui.tab = "Insert".into();
    h.run_steps(3);
    let before = h.state().session.active().unwrap().doc.clone();

    for (button, items) in [("Cancel", "Keep outside\nThis is cancelled"), ("Insert", "Survey\n\nBuild")] {
        h.get_by_role_and_label(Role::Button, "Diagram").click();
        h.run_steps(4);
        let thumbs = crate::ribbon::diagram_thumbs::thumbnails(&h.ctx);
        assert!(thumbs.cache().statistics(&h.ctx).bytes > 0, "the chooser draws actual diagram thumbnails");
        let default = h.get_by_role_and_label(Role::ListItem, "Basic Process");
        assert_eq!(default.accesskit_node().is_selected(), Some(true), "a fresh chooser defaults to Basic Process");
        default.focus();
        h.run_steps(2);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        let chosen = h.get_by_role_and_label(Role::ListItem, "Basic Chevron Process");
        assert_eq!(chosen.accesskit_node().is_selected(), Some(true), "the arrow key selects a layout beyond the old six");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(Arc::ptr_eq(&before, &h.state().session.active().unwrap().doc), "choosing a tile edits only the dialog");

        h.get_by_role_and_label(Role::MultilineTextInput, "Diagram items").click();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(items.into()));
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, button).click();
        h.run_steps(4);
        if button == "Cancel" {
            assert!(Arc::ptr_eq(&before, &h.state().session.active().unwrap().doc), "Cancel leaves the presentation untouched");
        }
    }

    let st = h.state().session.active().unwrap();
    let (_, diagram) = deckcraft_engine::cmd::smartart::selected(st).expect("Insert creates the chosen diagram");
    assert_eq!(diagram.kind, "chevron");
    assert_eq!(diagram.nodes.iter().map(|node| node.text.as_str()).collect::<Vec<_>>(), ["Survey", "Build"]);
}
