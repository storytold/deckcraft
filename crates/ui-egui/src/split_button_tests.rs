//! Split controls on real ribbon callers: Group and Rotate keep a real main action beside
//! their options arrow.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::{LayoutId, ShapeId};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// Two rectangles selected on a blank slide, so all the arrange controls are enabled.
fn harness(tab: &str) -> (Harness<'static, SlideApp>, [ShapeId; 2]) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut ids = [ShapeId(0); 2];
    for (i, x) in [100.0, 300.0].iter().enumerate() {
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100.0, 80.0, 60.0]})).unwrap();
        ids[i] = ShapeId(r["id"].as_u64().unwrap() as u32);
    }
    s.execute("selection.select", &json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = tab.into();
    h.run_steps(3);
    (h, ids)
}

/// Click the accessible button or chevron with the given name and run three harness steps.
fn click(h: &mut Harness<'static, SlideApp>, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run_steps(3);
}

/// Real main actions group or rotate; only their arrows open the actions menu.
#[test]
fn shape_format_group_main_groups_and_its_arrow_opens_the_group_menu() {
    for (main, item) in [("Group", "Ungroup"), ("Rotate", "Rotate Left 90°")] {
        let (mut h, ids) = harness("Shape Format");
        if main == "Rotate" {
            h.state_mut().session.execute("selection.select", &json!({"ids": [ids[0].0]})).unwrap();
            h.run_steps(2);
        }
        let before = h.state().session.active().unwrap().shape(ids[0]).unwrap().xfrm.unwrap().rot;
        click(&mut h, main);
        let d = h.state().session.active().unwrap();
        if main == "Group" {
            assert!(d.selection.shapes.len() < ids.len());
            assert!(d.shape(d.selection.shapes[0]).unwrap().is_group());
        } else {
            let after = d.shape(ids[0]).unwrap().xfrm.unwrap().rot;
            assert!(after > before, "the main half rotates right: {before} -> {after}");
        }
        assert!(h.query_by_label(item).is_none(), "the action does not open a menu");
        click(&mut h, &format!("{main} options"));
        assert!(h.query_by_label(item).is_some(), "the arrow opens {main}'s menu");
    }
}

/// Build a Home harness whose presentation has `n` layouts total. New layouts are named
/// `Layout 0..`; the returned name and id are the last one in the list.
fn harness_with_layouts(n: usize) -> (Harness<'static, SlideApp>, String, LayoutId) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let have: usize = s.doc().unwrap().doc.masters.iter().map(|m| m.layouts.len()).sum();
    let added = n.saturating_sub(have);
    for i in 0..added {
        s.execute("master.insertLayout", &json!({"name": format!("Layout {i}")})).unwrap();
    }
    let (last_name, last_id) = {
        let last = s.doc().unwrap().doc.masters[0].layouts.last().unwrap();
        (last.name.clone(), last.id)
    };
    let builder = Harness::builder().with_size(egui::vec2(1800.0, 900.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(s, Services::default(), builder, |_| {});
    h.state_mut().ui.tab = "Home".into();
    h.run_steps(3);
    (h, last_name, last_id)
}

/// A layout-rich template scrolls the gallery itself (#2398): the wheel over its first tile brings
/// the last layout on screen, and the last tile can be clicked.
#[test]
fn the_last_of_many_layouts_is_reachable_by_scrolling() {
    let (mut h, last_name, last_id) = harness_with_layouts(76);
    click(&mut h, "Layout");

    // "Title Slide" also labels the used slide's thumbnail in the left pane, and a tile exposes
    // both a container and a list item; the gallery's list item is the right-most copy.
    let first_rect = h
        .query_all_by_role_and_label(Role::ListItem, "Title Slide")
        .map(|n| n.rect())
        .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("the first layout tile is in the tree");
    h.hover_at(first_rect.center());
    // A huge delta is clamped to zero notches by the wheel service; three ordinary notches scroll
    // the 19 rows to the end.
    for _ in 0..3 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2_400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    }
    h.run_steps(5);

    let last = h
        .query_all_by_role_and_label(Role::ListItem, last_name.as_str())
        .map(|n| n.rect())
        .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("the last layout must be in the tree");
    assert!(
        last.min.x >= 0.0 && last.max.x <= 1800.0 && last.min.y >= 0.0 && last.max.y <= 900.0,
        "the last layout is clipped after scrolling: {last:?}"
    );
    let active = h.state().session.active().unwrap().selection.slide;
    h.get_by_role_and_label(Role::ListItem, last_name.as_str()).click();
    h.run_steps(3);
    let d = h.state().session.active().unwrap();
    assert_eq!(d.doc.slides[active].layout, last_id, "the last layout is clickable after scrolling");
}

/// The default layouts take their content height, under the gallery's seven-row cap, and do not
/// scroll.
#[test]
fn a_short_layout_list_fits_without_scrolling() {
    let (mut h, last_name, _) = harness_with_layouts(11);
    click(&mut h, "Layout");
    // The gallery's list items are the right-most copies; the label can also name thumbnails.
    let first = h
        .query_all_by_role_and_label(Role::ListItem, "Title Slide")
        .map(|n| n.rect())
        .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("the first default layout is in the tree");
    let last = h
        .query_all_by_role_and_label(Role::ListItem, last_name.as_str())
        .map(|n| n.rect())
        .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("the last default layout is in the tree");
    let content_height = last.max.y - first.min.y;
    assert!(content_height < 560.0, "the default layouts take {content_height} pt, under the 560 pt cap: {first:?} to {last:?}");
    h.hover_at(first.center());
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -2_400.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    let moved = h
        .query_all_by_role_and_label(Role::ListItem, "Title Slide")
        .map(|n| n.rect())
        .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("the first default layout is still in the tree");
    assert!((moved.min.y - first.min.y).abs() < 1.0, "a short list does not scroll: {first:?} -> {moved:?}");
}

/// The Layout and New Slide galleries offer the layouts of the selected slide's Slide Master, not
/// only the first master's (#2483).
#[test]
fn layout_gallery_follows_the_selected_slides_master() {
    use deckcraft_model::{LayoutId, MasterId};
    use std::sync::Arc;

    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let mut second_layout = LayoutId(0);
    s.edit(|doc, _| {
        let mut second = (*doc.masters[0]).clone();
        second.id = MasterId(999);
        for layout in &mut second.layouts {
            layout.id = LayoutId(layout.id.0 + 1000);
            layout.name = format!("Second Master {}", layout.name);
        }
        let picked = second.layouts.iter().find(|l| l.name == "Second Master Blank").expect("blank layout");
        second_layout = picked.id;
        let current = second.layouts.iter().find(|l| l.id != second_layout).expect("another layout").id;
        doc.masters.push(Arc::new(second));
        for slide in doc.slides.iter_mut() {
            Arc::make_mut(slide).layout = current;
        }
        Ok(())
    })
    .unwrap();
    let builder = Harness::builder().with_size(egui::vec2(1800.0, 900.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(s, Services::default(), builder, |_| {});
    h.state_mut().ui.tab = "Home".into();
    h.run_steps(3);
    for menu in ["Layout", "New Slide"] {
        if menu == "Layout" {
            click(&mut h, "Layout");
        } else {
            click(&mut h, "New Slide options");
        }
        let own = h.query_all_by_role_and_label(Role::ListItem, "Second Master Blank").map(|n| n.rect()).max_by(|a, b| a.min.x.total_cmp(&b.min.x));
        assert!(own.is_some(), "the {menu} menu lists the selected slide's master layouts");
        assert!(
            h.query_all_by_role_and_label(Role::ListItem, "Title Slide").next().is_none(),
            "the {menu} menu does not list the first master's layouts"
        );
        h.run_steps(3);
        if menu == "Layout" {
            h.get_by_role_and_label(Role::ListItem, "Second Master Blank").click();
            h.run_steps(3);
            let after = h.state().session.active().unwrap();
            assert_eq!(after.doc.slides[after.selection.slide].layout, second_layout);
        }
    }
}

/// Open the Layout or New Slide menu of a 76-layout deck in a window `height` points high, wheel over
/// the gallery's first tile, and report whether the last layout ends up on screen.
fn last_layout_reachable_after_wheel(menu: &str, height: f32) -> bool {
    let (mut h, last_name, _) = harness_with_layouts(76);
    h.set_size(egui::vec2(1800.0, height));
    h.run_steps(3);
    if menu == "Layout" {
        click(&mut h, "Layout");
    } else {
        click(&mut h, "New Slide options");
    }
    let first = h
        .query_all_by_role_and_label(Role::ListItem, "Title Slide")
        .map(|n| n.rect())
        .max_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("the first layout tile is in the tree");
    h.hover_at(first.center());
    for _ in 0..40 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -300.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    }
    h.run_steps(5);
    h.query_all_by_role_and_label(Role::ListItem, last_name.as_str()).map(|n| n.rect()).any(|r| r.min.y >= 0.0 && r.max.y <= height)
}

/// In a window shorter than the menu would be at full height, the wheel over the gallery still brings
/// the last layout on screen, from the Layout menu and from New Slide (#2398).
#[test]
fn the_last_layout_is_reachable_by_wheel_in_a_short_window() {
    for menu in ["Layout", "New Slide"] {
        for height in [900.0, 700.0] {
            assert!(last_layout_reachable_after_wheel(menu, height), "the {menu} menu's last layout stays off screen in a {height}-pt window");
        }
    }
}
