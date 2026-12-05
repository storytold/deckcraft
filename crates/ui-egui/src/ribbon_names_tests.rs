use crate::{Services, Session};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use serde_json::json;

/// The ribbon's controls answer to the names a screen reader user or an agent reaches them by: a split button's arrow
/// part is "<label> options", a stacked two-line label reads as one line, and the Insert tab's picture button is
/// "Pictures". Each name is one button on its tab, so a lookup by name finds exactly that control.
#[test]
fn ribbon_controls_answer_to_their_spoken_names() {
    for (tab, names) in [
        ("Home", &["Paste options", "Font Color options", "Bullets options"][..]),
        ("Insert", &["Pictures"][..]),
        ("Design", &["Background Styles"][..]),
        ("Transitions", &["Effect Options"][..]),
        ("Animations", &["Effect Options", "Add Animation"][..]),
    ] {
        let mut session = Session::new();
        deckcraft_engine::sample::open_sample(&mut session).unwrap();
        let mut h = crate::test_harness::harness_with(
            session,
            Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            |_| {},
        );
        h.state_mut().run("shape.insert", json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
        h.state_mut().ui.tab = tab.into();
        h.run_steps(4);
        for name in names {
            let found = h.query_all_by_role_and_label(Role::Button, name).count();
            assert_eq!(found, 1, "{tab}: one button named {name:?}");
        }
    }
}
