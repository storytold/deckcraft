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
<<<<<<< HEAD
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
=======
    let mut app = SlideApp::new(s, Services::default());
    app.ui.pane = Some("smartart".into());
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
<<<<<<< HEAD
    let mut h = harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
=======
    let app = SlideApp::new(s, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1600.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
<<<<<<< HEAD
    let mut h = harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {});
    h.state_mut().ui.tab = "SmartArt Design".into();
=======
    let mut app = SlideApp::new(s, Services::default());
    app.ui.tab = "SmartArt Design".into();
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1600.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
    h.run_steps(60);
    let settled = crate::ribbon::diagram_thumbs::thumbnails(&h.ctx).cache().statistics(&h.ctx);
    assert_eq!(settled.entries, hovered.entries, "pictures are cached, not redrawn every frame");
    h.get_by_role_and_label(egui::accesskit::Role::ListItem, layout.1).click();
    h.run_steps(3);
    let st = h.state().session.active().unwrap();
    assert_eq!(deckcraft_engine::cmd::smartart::selected(st).unwrap().1.kind, layout.0);
}
