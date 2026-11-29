//! Split controls on real ribbon callers: Group and Rotate keep a real main action beside
//! their options arrow.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_model::ShapeId;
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
<<<<<<< HEAD
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 900.0)), |_| {});
    h.state_mut().ui.tab = tab.into();
=======
    let mut app = SlideApp::new(s, Services::default());
    app.ui.tab = tab.into();
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1800.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
