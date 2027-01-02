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

/// Two selected pictures with Picture Format open.
fn two_pictures() -> (Harness<'static, SlideApp>, [u64; 2]) {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let ids = [100.0, 400.0].map(|x| {
        let r = s.execute("insert.picture", &json!({"name": "a.png", "data": data, "rect": [x, 100.0, 200.0, 100.0]})).unwrap();
        r["id"].as_u64().unwrap()
    });
    s.execute("edit.select", &json!({"ids": ids})).unwrap();
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = "Picture Format".into();
    h.run_steps(3);
    (h, ids)
}

fn crop_of(h: &Harness<'static, SlideApp>, id: u64) -> [f64; 4] {
    match &h.state().session.active().unwrap().shape(ShapeId(id as u32)).unwrap().kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.crop,
        _ => panic!("not a picture"),
    }
}

/// Click the upper half of the stacked Crop button, its main part: the label below belongs to the arrow.
fn click_crop(h: &mut Harness<'static, SlideApp>) {
    let rect = h.get_by_role_and_label(Role::Button, "Crop").rect();
    let pos = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.2);
    h.hover_at(pos);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
}

/// Where crop mode can't start (several pictures, a locked one, one in a group) Crop's main half does nothing, by
/// pointer or by key, while its arrow still opens the menu, by pointer or by key.
#[test]
fn crop_options_open_where_crop_mode_is_unavailable() {
    for case in ["several", "locked", "grouped"] {
        let (mut h, ids) = two_pictures();
        let s = &mut h.state_mut().session;
        if case == "locked" {
            s.execute("edit.select", &json!({"ids": [ids[0]]})).unwrap();
            s.execute("shape.lock", &json!({"id": ids[0], "locked": true})).unwrap();
        } else if case == "grouped" {
            s.execute("arrange.group", &json!({"ids": ids})).unwrap();
            s.execute("edit.select", &json!({"ids": [ids[0]]})).unwrap();
        }
        h.state_mut().ui.tab = "Picture Format".into();
        h.run_steps(3);

        click_crop(&mut h);
        assert!(h.query_by_label("Aspect Ratio").is_none(), "{case}: a click on the main half opens no menu");
        h.get_by_role_and_label(Role::Button, "Crop").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().session.tool.crop, None, "{case}: the main half starts no crop mode");
        assert!(h.query_by_label("Aspect Ratio").is_none(), "{case}: Enter on the main half opens no menu");

        click(&mut h, "Crop options");
        assert!(h.query_by_label("Aspect Ratio").is_some(), "{case}: the arrow opens the menu");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_label("Aspect Ratio").is_none(), "{case}: Escape closes the menu");

        h.get_by_role_and_label(Role::Button, "Crop").focus();
        h.run_steps(2);
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
        assert!(h.query_by_label("Aspect Ratio").is_some(), "{case}: Down opens the menu");
    }
}

/// Fill, run by key from the Crop menu, crops every selected picture; with one picture selected the main half starts
/// crop mode.
#[test]
fn crop_menu_fills_several_pictures_and_its_main_half_crops_one() {
    let (mut h, ids) = two_pictures();
    h.state_mut().session.execute("picture.crop", &json!({"left": 0.5, "keepFrame": true})).unwrap();
    h.run_steps(3);
    let before = ids.map(|id| crop_of(&h, id));
    h.get_by_role_and_label(Role::Button, "Crop").focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    h.get_by_role_and_label(Role::MenuItem, "Fill").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    for (id, before) in ids.into_iter().zip(before) {
        assert_ne!(crop_of(&h, id), before, "picture {id} is cropped to fill its box");
    }

    h.state_mut().session.execute("edit.select", &json!({"ids": [ids[0]]})).unwrap();
    h.run_steps(3);
    click_crop(&mut h);
    assert_eq!(h.state().session.tool.crop, Some(ShapeId(ids[0] as u32)));
    assert!(h.query_by_label("Aspect Ratio").is_none(), "the main half opens no menu");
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
