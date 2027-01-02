//! App selection mapping, section fold identity, rename isolation and Outline placeholders.

use craft::behavior::PartKey;
use craft::ui::runtime::inspect;
use deckcraft_engine::Session;
use egui::{Pos2, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::json;

use crate::Services;
use crate::test_harness::Framed;

fn harness(with_sections: bool) -> Harness<'static, Framed> {
    let mut s = Session::with_new();
    for _ in 0..3 {
        s.execute("slide.new", &json!({})).unwrap();
    }
    if with_sections {
        s.execute("section.add", &json!({"name": "Alpha", "at": 0})).unwrap();
        s.execute("section.add", &json!({"name": "Beta", "at": 2})).unwrap();
    }
    let mut h = crate::test_harness::harness_framed(
        s,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        |app, ui| {
            let rerun = ui.input(|input| !input.events.is_empty());
            app.logic(ui.ctx());
            let _ = inspect::record(ui, egui::Id::unique("sorter-trial"), |ui| app.ui(ui));
            // egui supplies events to the first pass only; rerunning that frame must not repeat them.
            if rerun {
                craft::ui::runtime::frame::discard_pass(ui.ctx(), "exercise the input frame's second pass");
            }
        },
    );
    h.state_mut().ui.view = crate::ViewMode::Sorter;
    h.run_steps(3);
    h
}

fn section_names(h: &Harness<'_, Framed>) -> Vec<String> {
    h.state().session.active().unwrap().doc.sections.iter().map(|s| s.name.clone()).collect()
}

fn section_slides(h: &Harness<'_, Framed>) -> Vec<Vec<u32>> {
    h.state().session.active().unwrap().doc.sections.iter().map(|s| s.slides.iter().map(|id| id.0).collect()).collect()
}

fn double_click(h: &mut Harness<'_, Framed>, p: Pos2) {
    h.hover_at(p);
    h.run_steps(1);
    for _ in 0..2 {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
    }
    h.run_steps(2);
}

/// Presses at `from`, moves to `to` in a few steps and releases there.
pub(crate) fn drag(h: &mut Harness<'_, Framed>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(1);
    h.drag_at(from);
    h.run_steps(1);
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        h.hover_at(from + (to - from) * t);
        h.run_steps(1);
    }
    h.drop_at(to);
    h.run_steps(3);
}

fn fold(h: &mut Harness<'_, Framed>, group: usize) {
    let record = inspect::recorded(&h.ctx, egui::Id::unique("sorter-trial")).unwrap();
    let disclosure = record.hits.iter().find(|hit| hit.part == Some(PartKey::new("group_toggle").at(group as u64))).unwrap().rect.center();
    h.hover_at(disclosure);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: disclosure, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(2);
}

fn header_rect(h: &Harness<'_, Framed>, index: usize) -> egui::Rect {
    let names = section_names(h);
    let record = inspect::recorded(&h.ctx, egui::Id::unique("sorter-trial")).unwrap();
    let label = record
        .elements
        .iter()
        .filter_map(|element| element.facts.as_ref())
        .filter_map(|facts| facts.name.as_ref())
        .find(|label| label.starts_with(&names[index]))
        .unwrap();
    h.get_by_role_and_label(Role::Heading, label).rect()
}

fn slide_order(h: &Harness<'_, Framed>) -> Vec<u32> {
    h.state().session.active().unwrap().doc.slides.iter().map(|s| s.id.0).collect()
}

fn selected_slides(h: &Harness<'_, Framed>) -> Vec<u32> {
    h.state().session.active().unwrap().selection.slides.iter().map(|s| s.0).collect()
}

fn selected(h: &Harness<'_, Framed>) -> Vec<usize> {
    let st = h.state().session.active().unwrap();
    let mut v: Vec<usize> = st.selection.slides.iter().filter_map(|id| st.doc.slide_index(*id)).collect();
    v.sort_unstable();
    v
}

#[test]
fn collapse_hides_that_sections_slides_and_expand_brings_them_back() {
    let mut h = harness(true);
    let names = section_names(&h);
    let before = section_slides(&h);
    let alpha: Vec<_> = (1..=before[0].len()).map(|n| n.to_string()).collect();
    let beta: Vec<_> = (before[0].len() + 1..=slide_order(&h).len()).map(|n| n.to_string()).collect();
    for label in alpha.iter().chain(&beta) {
        assert!(h.query_by_label(label).is_some());
    }
    fold(&mut h, 1);
    for label in &alpha {
        assert!(h.query_by_label(label).is_some(), "the other section remains visible");
    }
    for label in &beta {
        assert!(h.query_by_label(label).is_none(), "folding hides this section's tiles");
    }
    assert_eq!(section_names(&h), names);
    assert_eq!(section_slides(&h), before);
    h.run_steps(40);
    fold(&mut h, 1);
    for label in &beta {
        assert!(h.query_by_label(label).is_some(), "expanding restores every tile");
    }
}

#[test]
fn double_click_renames_and_switching_documents_drops_the_draft() {
    let mut h = harness(true);
    let mut names = section_names(&h);
    let beta = header_rect(&h, 1).center();
    double_click(&mut h, beta);
    assert!(h.query_all_by_role(Role::TextInput).any(|node| node.is_focused()));
    let renamed = "Gamma";
    h.event(egui::Event::Text(renamed.into()));
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    names[1] = renamed.to_owned();
    assert_eq!(section_names(&h), names);

    h.run_steps(40);
    let gamma = header_rect(&h, 1).center();
    double_click(&mut h, gamma);
    h.event(egui::Event::Text("Cancelled title".into()));
    h.run_steps(1);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(section_names(&h), names, "Escape leaves the section unchanged");

    h.run_steps(40);
    let gamma = header_rect(&h, 1).center();
    double_click(&mut h, gamma);
    h.event(egui::Event::Text("Draft".into()));
    h.run_steps(1);
    h.state_mut().run("file.new", json!({})).unwrap();
    h.run_steps(2);
    let other = section_names(&h);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(section_names(&h), other, "a draft cannot rename another document");
    h.state_mut().session.set_active(0);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(section_names(&h), names, "returning cannot commit an abandoned draft");
}

#[test]
fn dragging_a_section_moves_it_and_keeps_it_collapsed() {
    let mut h = harness(true);
    let before = section_slides(&h);
    let names = section_names(&h);
    fold(&mut h, 1);
    let (alpha, beta) = (header_rect(&h, 0), header_rect(&h, 1));
    assert!(beta.top() > alpha.bottom());
    drag(&mut h, beta.center(), alpha.center_top());
    assert_eq!(section_names(&h), names.into_iter().rev().collect::<Vec<_>>());
    let after = section_slides(&h);
    assert_eq!(after, before.into_iter().rev().collect::<Vec<_>>());
    assert_eq!(slide_order(&h), after.iter().flatten().copied().collect::<Vec<_>>(), "slides follow their sections");
    let st = h.state().session.active().unwrap();
    let fold_key = (st.uid, after[0][0]);
    assert!(h.state().sorter.collapsed.contains(&fold_key), "fold state follows the first slide");
    for n in 1..=after[0].len() {
        assert!(h.query_by_label(&n.to_string()).is_none(), "the moved section stays folded");
    }
    for n in after[0].len() + 1..=slide_order(&h).len() {
        assert!(h.query_by_label(&n.to_string()).is_some(), "the other section stays open");
    }
}

#[test]
fn ctrl_a_selects_every_slide() {
    let mut h = harness(false);
    let all = slide_order(&h);
    assert!(selected_slides(&h).len() < all.len());
    h.key_combination_modifiers(egui::Modifiers::COMMAND, &[egui::Key::A]);
    h.run_steps(2);
    let mut selected = selected_slides(&h);
    selected.sort_unstable();
    let mut all = all;
    all.sort_unstable();
    assert_eq!(selected, all, "Select All reaches the Sorter before any click");
}

#[test]
fn shift_and_ctrl_shift_clicks_select_ranges() {
    use egui::Modifiers;
    let mut h = harness(false);
    let click = |h: &mut Harness<'_, Framed>, n: usize, modifiers: Modifiers| {
        h.get_by_label(&n.to_string()).click_modifiers(modifiers);
        h.run_steps(2);
    };
    click(&mut h, 2, Modifiers::NONE);
    click(&mut h, 4, Modifiers::SHIFT);
    assert_eq!(selected(&h), (1..4).collect::<Vec<_>>());
    assert_eq!(h.state().session.active().unwrap().selection.slide, 3);
    click(&mut h, 1, Modifiers::SHIFT);
    assert_eq!(selected(&h), (0..2).collect::<Vec<_>>(), "a later range retains the original anchor");
    h.run_steps(40);
    click(&mut h, 1, Modifiers::NONE);
    click(&mut h, 3, Modifiers::COMMAND);
    assert_eq!(selected(&h), vec![0, 2]);
    assert_eq!(h.state().session.active().unwrap().selection.slide, 2);
    click(&mut h, 4, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(selected(&h), vec![0, 2, 3]);
    assert_eq!(h.state().session.active().unwrap().selection.slide, 3);
}

#[test]
fn the_outline_view_leaves_footer_date_and_slide_number_out() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Agenda", "body": "First point\nSecond point"})).unwrap();
    s.execute(
        "design.headerFooter",
        &json!({"footer": true, "footerText": "Company Confidential", "slideNumber": true, "date": true, "dateText": "1 May 2026"}),
    )
    .unwrap();
    let st = s.active().unwrap();
    let slide = &st.doc.slides[st.selection.slide];
    let excluded: Vec<_> = slide
        .shapes
        .iter()
        .filter(|shape| shape.ph_type().is_some_and(|kind| kind.is_footer_kind()))
        .filter_map(|shape| shape.text.as_ref())
        .map(|text| text.text())
        .filter(|text| !text.is_empty())
        .collect();
    assert!(!excluded.is_empty(), "the slide contains footer placeholders");
    let included: Vec<_> = slide
        .shapes
        .iter()
        .filter(|shape| !shape.ph_type().is_some_and(|kind| kind.is_footer_kind()))
        .filter_map(|shape| shape.text.as_ref())
        .map(|text| text.text())
        .filter(|text| !text.is_empty())
        .collect();
    let mut h = crate::test_harness::harness_framed(s, Services::default(), Harness::builder().with_size(egui::vec2(1400.0, 900.0)), |app, ui| {
        app.logic(ui.ctx());
        crate::panels::show_editor(app, ui);
    });
    h.state_mut().ui.view = crate::ViewMode::Outline;
    h.run_steps(3);
    let words = craft::ui::runtime::env::Env::of_root(&h.ctx).words::<super::SorterWords>();
    let values: Vec<_> =
        h.query_all_by_role(Role::TextInput).chain(h.query_all_by_role(Role::MultilineTextInput)).filter_map(|node| node.value()).collect();
    assert!(h.query_all_by_role_and_label(Role::TextInput, words.slide_title.as_str()).next().is_some());
    // The body is a multi-line field, which the framework exposes with its own role.
    assert!(h.query_all_by_role_and_label(Role::MultilineTextInput, words.slide_text.as_str()).next().is_some());
    for text in included {
        assert!(values.contains(&text), "title and body belong in the Outline");
    }
    for text in excluded {
        assert!(!values.contains(&text), "footer, date and slide number stay out of Outline fields");
    }
}

/// A command that puts another slide in the current place (a delete, its undo) reveals that slide in the thumbnails
/// pane and the sorter, as a move to another place does, so the pane never keeps an offset with the current slide out
/// of view.
#[test]
fn a_new_current_slide_at_the_same_place_is_revealed() {
    let mut h = harness(false);
    let current = |h: &Harness<'static, Framed>| h.state().session.active().and_then(|d| d.current_slide().map(|slide| slide.id));
    h.state_mut().run("slide.go", json!({"index": 0})).unwrap();
    h.state_mut().slide_reveal = None;
    h.state_mut().run("slide.delete", json!({})).unwrap();
    assert_eq!(h.state().session.active().unwrap().selection.slide, 0, "the next slide takes the deleted one's place");
    assert_eq!(h.state_mut().slide_reveal.take(), current(&h), "the slide now at the place is revealed");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state_mut().slide_reveal.take(), current(&h), "the slide the undo puts back is revealed");
}

/// Every Outline slide has a title field, also a slide whose layout has no title placeholder, and a long body
/// paragraph wraps over several lines of the pane instead of being cut on one.
#[test]
fn the_outline_gives_every_slide_a_title_field_and_wraps_long_paragraphs() {
    let mut s = Session::with_new();
    let long = "Aurora forms where charged particles from the sun meet the magnetic field and the upper air. ".repeat(4);
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Aurora", "body": long.trim()})).unwrap();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let slides = s.active().unwrap().doc.slides.len();
    let mut h = crate::test_harness::harness_framed(s, Services::default(), Harness::builder().with_size(egui::vec2(1400.0, 900.0)), |app, ui| {
        app.logic(ui.ctx());
        crate::panels::show_editor(app, ui);
    });
    h.state_mut().ui.view = crate::ViewMode::Outline;
    h.run_steps(3);
    let words = craft::ui::runtime::env::Env::of_root(&h.ctx).words::<super::SorterWords>();
    let titles: Vec<_> = h.query_all_by_role_and_label(Role::TextInput, words.slide_title.as_str()).collect();
    assert_eq!(titles.len(), slides, "each slide has its title field, with or without a title placeholder");
    let line = titles[0].rect().height();
    let body = h
        .query_all_by_role_and_label(Role::MultilineTextInput, words.slide_text.as_str())
        .find(|node| node.value().is_some_and(|value| value == long.trim()))
        .expect("the long body shows in the Outline");
    assert!(body.rect().height() > 2.0 * line, "the long paragraph wraps: {} against a title line of {line}", body.rect().height());
}

fn click(h: &mut Harness<'_, Framed>, p: Pos2, button: egui::PointerButton) {
    h.hover_at(p);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: p, button, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
}

fn menu_item(h: &Harness<'_, Framed>, wanted: &str) -> Option<Pos2> {
    h.query_all_by_role(Role::MenuItem)
        .find(|node| node.accesskit_node().label().is_some_and(|label| label == wanted))
        .map(|node| node.rect().center())
}

/// #934: a right click on a slide offers New Slide, which adds one after the clicked slide.
#[test]
fn a_right_click_on_a_slide_offers_new_slide() {
    let mut h = harness(false);
    let before = slide_order(&h);
    let at = h.get_by_label("2").rect().center();
    click(&mut h, at, egui::PointerButton::Secondary);
    let new = menu_item(&h, "New Slide").expect("the slide menu offers New Slide");
    click(&mut h, new, egui::PointerButton::Primary);
    let after = slide_order(&h);
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!((&after[..2], &after[3..]), (&before[..2], &before[2..]), "the new slide follows the clicked one");
}

/// #934: a right click on a section header opens that section's menu, and its rows act on that section.
#[test]
fn a_right_click_on_a_section_header_opens_its_menu() {
    let mut h = harness(true);
    let header = header_rect(&h, 1).center();
    click(&mut h, header, egui::PointerButton::Secondary);
    assert!(menu_item(&h, "Rename Section…").is_some());
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(menu_item(&h, "Rename Section…").is_none(), "Escape closes the menu for good");

    click(&mut h, header, egui::PointerButton::Secondary);
    let up = menu_item(&h, "Move Section Up").expect("the menu opens again");
    click(&mut h, up, egui::PointerButton::Primary);
    assert_eq!(section_names(&h), ["Beta", "Alpha"]);
    assert!(menu_item(&h, "Move Section Up").is_none(), "a chosen row closes the menu");
}

/// Asks for a section's menu as an automation client does.
fn request_section_menu(h: &mut Harness<'_, Framed>, index: usize) {
    let ctx = h.ctx.clone();
    let params = json!({"part": "sorter-section", "key": index});
    let (request, _) = craft::automation::control::ControlRequest::new("ui.contextMenu", params);
    let _ = crate::control::handle(h.state_mut(), &ctx, &request);
    h.run_steps(4);
}

/// The menu the control protocol asks for with `ui.contextMenu` hangs from the section it names.
#[test]
fn a_requested_section_menu_opens_at_its_header() {
    let mut h = harness(true);
    request_section_menu(&mut h, 1);
    let menu = h.get_by_role(Role::Menu).rect();
    let (own, other) = (header_rect(&h, 1), header_rect(&h, 0));
    assert!((menu.top() - own.bottom()).abs() < (menu.top() - other.bottom()).abs(), "{menu:?} hangs from {own:?}");
}

/// An open section menu acts on the section it was opened for, so it closes when its index comes to mean another one.
#[test]
fn a_section_menu_closes_when_its_section_moves_away() {
    let mut h = harness(true);
    request_section_menu(&mut h, 1);
    assert!(menu_item(&h, "Remove Section & Slides").is_some());
    h.state_mut().run("section.move", json!({"index": 1, "to": 0})).unwrap();
    h.run_steps(4);
    assert_eq!(section_names(&h), ["Beta", "Alpha"]);
    assert!(menu_item(&h, "Remove Section & Slides").is_none(), "the menu would remove Alpha's slides");

    request_section_menu(&mut h, 1);
    assert!(menu_item(&h, "Remove Section & Slides").is_some(), "a new request opens the menu of the section now there");
}

/// Leaving the Sorter drops its open section menu, so it does not reopen on the way back.
#[test]
fn a_section_menu_request_does_not_outlive_the_sorter_view() {
    let mut h = harness(true);
    request_section_menu(&mut h, 1);
    assert!(menu_item(&h, "Rename Section…").is_some());
    h.state_mut().ui.view = crate::ViewMode::Normal;
    h.run_steps(4);
    h.state_mut().ui.view = crate::ViewMode::Sorter;
    h.run_steps(4);
    assert!(h.query_by_role(Role::Menu).is_none(), "the old request stays gone");
    h.state_mut().pane_menu = Some(("thumbs".into(), 0));
    h.state_mut().ui.view = crate::ViewMode::NotesPage;
    h.run_steps(3);
    assert_eq!(h.state().pane_menu, Some(("thumbs".into(), 0)), "other panes' requests stay");
}

/// The File view covers the Sorter without changing its view, and a view left and returned to between two frames is
/// not seen by the Sorter at all: neither brings back a menu that was asked for before.
#[test]
fn a_section_menu_request_does_not_survive_the_file_view_or_a_round_trip_between_frames() {
    let mut h = harness(true);
    request_section_menu(&mut h, 1);
    assert!(menu_item(&h, "Rename Section…").is_some());
    h.state_mut().open_backstage(crate::backstage::Page::Info);
    h.run_steps(4);
    h.state_mut().close_backstage();
    h.run_steps(4);
    assert!(h.query_by_role(Role::Menu).is_none(), "the File view dropped the request");

    request_section_menu(&mut h, 1);
    assert!(menu_item(&h, "Rename Section…").is_some());
    h.state_mut().run("view.normal", json!({})).unwrap();
    h.state_mut().run("view.sorter", json!({})).unwrap();
    h.run_steps(4);
    assert!(h.query_by_role(Role::Menu).is_none(), "the round trip dropped the request");
}

/// The printable Notes Page editor uses light paper surface and dark ink even in Dark Mode,
/// while the surrounding canvas keeps following the active Dark theme.
#[test]
fn notes_page_uses_light_paper_colors_in_dark_mode() {
    use egui::{Color32, Shape};

    fn luma(color: Color32) -> f32 {
        0.2126 * f32::from(color.r()) + 0.7152 * f32::from(color.g()) + 0.0722 * f32::from(color.b())
    }
    fn collect_shapes(shapes: &[Shape], rects: &mut Vec<egui::epaint::RectShape>, texts: &mut Vec<egui::epaint::TextShape>) {
        for shape in shapes {
            match shape {
                Shape::Rect(rect) => rects.push(rect.clone()),
                Shape::Text(text) => texts.push(text.clone()),
                Shape::Vec(nested) => collect_shapes(nested, rects, texts),
                _ => {}
            }
        }
    }

    let mut s = Session::with_new();
    s.execute("slide.notes", &json!({"index": 0, "text": "Speaker notes text"})).unwrap();
    let mut h = crate::test_harness::harness(s, Services::default());
    h.state_mut().ui.brightness = crate::Brightness::Dark;
    h.state_mut().ui.view = crate::ViewMode::NotesPage;
    h.run_steps(4);

    let editor = h.get_by_role_and_label(Role::MultilineTextInput, "Notes").rect();
    let shapes: Vec<Shape> = h.output().shapes.iter().map(|clipped| clipped.shape.clone()).collect();
    let (mut rects, mut texts) = (Vec::new(), Vec::new());
    collect_shapes(&shapes, &mut rects, &mut texts);

    let editor_fill = rects
        .iter()
        .filter(|rect| rect.fill.a() == 255 && rect.rect.expand(2.0).contains_rect(editor) && rect.rect.area() <= editor.area() * 1.5)
        .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
        .map(|rect| rect.fill)
        .expect("the Notes Page editor paints an opaque background");
    assert!(luma(editor_fill) > 200.0, "Notes Page editor should stay light in Dark Mode, got {editor_fill:?}");

    let editor_ink = texts
        .iter()
        .find(|text| editor.expand(2.0).contains(text.pos) && text.galley.text() == "Speaker notes text")
        .map(|text| text.fallback_color)
        .expect("the Notes Page editor paints the note text");
    assert!(luma(editor_ink) < 100.0, "Notes Page editor text should stay dark in Dark Mode, got {editor_ink:?}");

    let canvas_fill = rects
        .iter()
        .filter(|rect| rect.fill.a() == 255 && rect.rect.contains_rect(editor))
        .max_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
        .map(|rect| rect.fill)
        .expect("the Notes Page view paints a surrounding canvas");
    assert!(luma(canvas_fill) < 120.0, "surrounding canvas should stay dark in Dark Mode, got {canvas_fill:?}");
}
