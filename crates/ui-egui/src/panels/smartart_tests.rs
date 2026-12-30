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

/// A key press and its release, queued as one input batch.
fn press_and_release(key: egui::Key, modifiers: egui::Modifiers) -> [egui::Event; 2] {
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers })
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
    h.key_press_modifiers(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::ArrowRight);
    h.run_steps(4);
    let demoted = levels(&h);
    assert_eq!(&demoted[..2], &added[..2]);
    assert_eq!(demoted.len(), added.len());
    assert_eq!(demoted[2].0, typed, "the added line takes focus and Alt+Shift+Right commits its draft");
    assert!(demoted[2].1 > added[2].1);

    h.key_press_modifiers(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    h.run_steps(4);
    let promoted = levels(&h);
    assert_eq!(&promoted[..2], &demoted[..2]);
    assert_eq!(promoted[2].0, demoted[2].0);
    assert_eq!(promoted[2].1, added[2].1, "Alt+Shift+Right keeps focus so Alt+Shift+Left promotes the same node");

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    assert_eq!(levels(&h), promoted, "an empty draft cannot remove a node whose engine text is still nonempty");
    h.key_press_modifiers(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::ArrowRight);
    h.run_steps(3);
    let emptied = levels(&h);
    assert_eq!(emptied.len(), promoted.len());
    assert!(emptied[2].0.is_empty(), "Alt+Shift+Right commits the empty draft before changing the outline");
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    assert_eq!(levels(&h), added[..2], "empty Backspace removes one node and preserves its neighbours");

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::ArrowRight);
    h.run_steps(3);
    h.key_press(egui::Key::Backspace);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::ArrowRight);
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
fn tab_moves_focus_out_of_text_pane_field_and_buttons_promote_demote() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let before = levels(&h);

    line(&h, "Plan").click();
    h.run_steps(2);
    assert!(line(&h, "Plan").is_focused(), "clicking the first line focuses it");

    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
    h.run_steps(3);
    assert!(!line(&h, "Plan").is_focused(), "Shift+Tab leaves the first diagram text field");
    assert_eq!(levels(&h), before, "Shift+Tab out of the first line does not promote the node");

    line(&h, "Plan").click();
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert!(!line(&h, "Plan").is_focused(), "Tab leaves the first diagram text field");
    assert!(line(&h, "Build").is_focused(), "Tab moves focus to the next diagram text field");
    assert_eq!(levels(&h), before, "Tab does not demote the node");

    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert!(!line(&h, "Build").is_focused(), "Tab leaves the last diagram text field");
    assert!(
        h.get_by_role_and_label(egui::accesskit::Role::Button, "+ Add").is_focused(),
        "Tab from the last line moves focus to the next control, the + Add button"
    );
    assert_eq!(levels(&h), before, "Tab does not demote the last node");

    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
    h.run_steps(3);
    assert!(line(&h, "Build").is_focused(), "Shift+Tab moves focus back into the last diagram text field");
    assert_eq!(levels(&h), before, "Shift+Tab does not promote the node");

    h.key_press(egui::Key::End);
    line(&h, "Build").type_text(" x");
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert_eq!(levels(&h)[1].0, "Build x", "the changed draft commits when focus leaves the line");
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "+ Add").is_focused(), "Tab after the draft moves focus to + Add");
    let before = levels(&h);

    h.get_by_role_and_label(egui::accesskit::Role::Button, "Demote").click();
    h.run_steps(3);
    assert_eq!(levels(&h)[1].1, 1, "Demote button demotes the active diagram node");
    assert!(!line(&h, "Build x").is_focused(), "Demote button does not reclaim focus into the text field");

    h.get_by_role_and_label(egui::accesskit::Role::Button, "Promote").click();
    h.run_steps(3);
    assert_eq!(levels(&h)[1].1, 0, "Promote button promotes the active diagram node");

    // Keyboard reaches the buttons too (macOS relies on them). Promote is disabled at level 0, so
    // from the line, Tab goes + Add, Remove, Demote.
    line(&h, "Build x").click();
    h.run_steps(2);
    for _ in 0..3 {
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
    }
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "Demote").is_focused(), "Tab reaches the Demote button");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(levels(&h)[1].1, before[1].1 + 1, "Enter on the focused Demote button demotes the active node");

    // Build is now at the deepest level, so Demote is disabled. Focus moves to the enabled Promote button rather
    // than being dropped.
    assert!(
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Promote").is_focused(),
        "Demote disabled itself at its deepest level, so focus moves to Promote (focused: +Add={}, Remove={}, Demote={}, line={})",
        h.get_by_role_and_label(egui::accesskit::Role::Button, "+ Add").is_focused(),
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Remove").is_focused(),
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Demote").is_focused(),
        line(&h, "Build x").is_focused()
    );
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "Remove").is_focused(), "Shift+Tab from Promote reaches Remove");
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "Promote").is_focused(), "Tab returns from Remove to Promote");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(levels(&h)[1].1, 0, "Enter on the focused Promote button promotes the active node");
}

#[test]
fn outline_shortcuts_run_every_chord_in_order_and_keep_mac_option_shift() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build", "Test"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    // Demote Build to level 1 first so Test can legally reach level 2.
    line(&h, "Build").click();
    h.run_steps(2);
    h.key_press_modifiers(mods, egui::Key::ArrowRight);
    h.run_steps(3);
    assert_eq!(levels(&h)[1].1, 1);

    line(&h, "Test").click();
    h.run_steps(2);
    for key in [egui::Key::ArrowRight, egui::Key::ArrowLeft] {
        h.input_mut().events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: mods });
        h.input_mut().events.push(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: mods });
    }
    h.run_steps(3);
    assert_eq!(levels(&h)[2].1, 0, "Alt+Shift+Right then Alt+Shift+Left in one batch returns Test to level 0");

    // Two demotes in one batch confirm extra matching chords are not discarded.
    for _ in 0..2 {
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: Some(egui::Key::ArrowRight),
            pressed: true,
            repeat: false,
            modifiers: mods,
        });
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: Some(egui::Key::ArrowRight),
            pressed: false,
            repeat: false,
            modifiers: mods,
        });
    }
    h.run_steps(3);
    assert_eq!(levels(&h)[2].1, 2, "two Alt+Shift+Right presses in one batch both apply");

    // On macOS, Option+Shift+Arrow stays with the text field for word selection.
    h.ctx.set_os(egui::os::OperatingSystem::Mac);
    h.run_steps(1);
    h.key_press_modifiers(mods, egui::Key::ArrowLeft);
    h.run_steps(3);
    assert_eq!(levels(&h)[2].1, 2, "macOS leaves Option+Shift+Left to word selection");
}

/// Enter and an outline chord for the same focused row in one input batch both apply: the chord
/// demotes the row, and Enter still adds the line after it.
#[test]
fn enter_and_outline_chord_in_one_batch_both_apply() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build", "Test"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let before = levels(&h);

    line(&h, "Build").click();
    h.run_steps(2);
    let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    h.input_mut().events.extend(press_and_release(egui::Key::Enter, egui::Modifiers::NONE));
    h.input_mut().events.extend(press_and_release(egui::Key::ArrowRight, mods));
    h.run_steps(4);

    let after = levels(&h);
    assert_eq!(after.len(), before.len() + 1, "Enter adds one line");
    assert_eq!(after[1].1, before[1].1 + 1, "the Alt+Shift+Right chord in the same batch demotes the row");
    assert!(after[2].0.is_empty(), "the added line follows the row Enter submitted");
    assert_eq!(after[3], before[2], "the rest of the outline is unchanged");
}

/// The same batch in reverse order (chord first, then Enter) gives the same outcome: the draft is
/// committed once on the row it was typed in, that row is demoted, one line is added, and focus
/// lands on the new line.
#[test]
fn chord_then_enter_in_one_batch_commits_once_and_focuses_new_row() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build", "Test"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let before = levels(&h);

    line(&h, "Build").click();
    h.run_steps(2);
    line(&h, "Build").type_text(" it");
    h.run_steps(2);
    let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    h.input_mut().events.extend(press_and_release(egui::Key::ArrowRight, mods));
    h.input_mut().events.extend(press_and_release(egui::Key::Enter, egui::Modifiers::NONE));
    h.run_steps(4);

    let after = levels(&h);
    assert_eq!(after.len(), before.len() + 1, "exactly one node is added");
    assert_eq!(after[1].0, "Build it", "the draft is committed once, on the row it was typed in");
    assert_eq!(after[1].1, before[1].1 + 1, "the chord demotes the existing row");
    assert!(after[2].0.is_empty(), "the added line follows the row Enter submitted");
    assert_eq!(after[3], before[2], "the rest of the outline is unchanged");
    assert!(line(&h, "").is_focused(), "focus lands on the new line");
}

/// Shift+Tab moves focus from `+ Add` back into a row and an Alt+Shift+Right chord arrives in the same
/// input batch. The row gains focus in that frame, so the chord must still demote the row.
#[test]
fn shift_tab_into_row_and_outline_chord_in_one_batch_demotes_the_row() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    // Build is the last row, so one Tab from it lands on + Add.
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let before = levels(&h);

    line(&h, "Build").click();
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "+ Add").is_focused(), "Tab moves focus to + Add");

    let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    h.input_mut().events.extend(press_and_release(egui::Key::Tab, egui::Modifiers::SHIFT));
    h.input_mut().events.extend(press_and_release(egui::Key::ArrowRight, mods));
    h.run_steps(4);

    assert!(line(&h, "Build").is_focused(), "Shift+Tab moves focus back into the Build row");
    assert_eq!(levels(&h)[1].1, before[1].1 + 1, "the chord in the same batch demotes the row that just gained focus");
    assert_eq!(levels(&h).len(), before.len(), "no line is added or removed");
}

/// The promote direction of the same batch: Build is demoted first, Tab lands on `+ Add`, then Shift+Tab
/// returns focus to Build and an Alt+Shift+Left chord in that batch promotes the row it just reached.
#[test]
fn shift_tab_into_row_and_promote_chord_in_one_batch_promotes_the_row() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;

    line(&h, "Build").click();
    h.run_steps(2);
    h.key_press_modifiers(mods, egui::Key::ArrowRight);
    h.run_steps(3);
    assert_eq!(levels(&h)[1].1, 1, "Build starts one level down, so the promote has something to undo");

    line(&h, "Build").click();
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "+ Add").is_focused(), "Tab moves focus to + Add");
    let before = levels(&h);

    h.input_mut().events.extend(press_and_release(egui::Key::Tab, egui::Modifiers::SHIFT));
    h.input_mut().events.extend(press_and_release(egui::Key::ArrowLeft, mods));
    h.run_steps(4);

    assert!(line(&h, "Build").is_focused(), "Shift+Tab moves focus back into the Build row");
    assert_eq!(levels(&h)[1].1, before[1].1 - 1, "the chord in the same batch promotes the row that just gained focus");
    assert_eq!(levels(&h).len(), before.len(), "no line is added or removed");
}

/// Documents the non-macOS disposition: Alt+Shift+Arrow is the outline chord here, and Ctrl+Shift+Arrow
/// is left to the text field for word selection.
#[test]
fn ctrl_shift_arrow_is_left_to_the_text_field_on_non_mac() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let before = levels(&h);

    line(&h, "Build").click();
    h.run_steps(2);
    h.input_mut().events.extend(press_and_release(egui::Key::ArrowRight, egui::Modifiers::CTRL | egui::Modifiers::SHIFT));
    h.run_steps(3);
    assert_eq!(levels(&h), before, "Ctrl+Shift+Right is not an outline chord, so the node keeps its level");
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

/// Tab from the last row moves focus to `+ Add` and an Alt+Shift+Right chord arrives in the same batch.
/// Focus ends outside the text pane, so the chord must not demote the row it left.
#[test]
fn tab_to_add_and_outline_chord_in_one_batch_leaves_the_row_alone() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.smartArt", &json!({"kind": "list", "items": ["Plan", "Build"]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("smartart".into());
    h.run_steps(3);
    let before = levels(&h);

    line(&h, "Build").click();
    h.run_steps(2);
    let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    h.input_mut().events.extend(press_and_release(egui::Key::Tab, egui::Modifiers::NONE));
    h.input_mut().events.extend(press_and_release(egui::Key::ArrowRight, mods));
    h.run_steps(4);

    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "+ Add").is_focused(), "Tab moves focus to + Add");
    assert_eq!(levels(&h), before, "the chord does not demote the row focus left");
}
