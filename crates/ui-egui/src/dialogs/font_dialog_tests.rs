//! The font form applies all formatting in one undo step and preserves scheme colours.

use deckcraft_engine::Session;
use deckcraft_model::RunProps;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 320.0, 80.0], "text": "Hello"})).unwrap();
    // A selected shape, not a caret: the dialog then formats the text that is already there.
<<<<<<< HEAD
    s.execute("text.exit", &json!({})).unwrap();
    let builder = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(s, Services::default(), builder, |_| {});
=======
    let _ = s.execute("text.exit", &json!({}));
    let app = SlideApp::new(s, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1440.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(4);
    h
}

fn props(h: &Harness<'_, SlideApp>) -> RunProps {
    let st = h.state().session.active().unwrap();
    st.selected_shapes()
        .first()
        .and_then(|sh| sh.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .and_then(|p| p.runs.first())
        .unwrap()
        .props
        .clone()
}

#[test]
fn font_button_applies_bold_from_the_dialog() {
    let mut h = harness();
    let before = props(&h);
    let n = h.state().session.active().unwrap().history.undo.len();
    h.get_by_label("Font…").click();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    h.get_by_role(egui::Role::Dialog).get_by_label("Bold").click_accesskit();
    h.run_steps(1);
    h.get_by_role(egui::Role::Dialog).get_by_label("OK").click();
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    let after = props(&h);
    assert_eq!(after.bold, Some(true));
    assert!(after.font.as_deref().is_some_and(|family| !family.is_empty()));
    assert!(after.size.is_some_and(|size| size > 0.0));
    assert_eq!(after.italic, Some(false));
    assert_eq!(after.underline.as_deref(), Some("none"));
    assert_eq!(after.strike, Some(deckcraft_model::text::Strike::None));
    assert_eq!(after.baseline, Some(0.0));
    assert_eq!(after.caps, Some(deckcraft_model::text::Caps::None));
    assert_eq!(after.spacing, Some(0.0));
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), n + 1);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(props(&h), before);
}

#[test]
fn ok_keeps_a_scheme_colour_that_the_colour_box_still_shows_unchanged() {
    let mut h = harness();
    h.state_mut().session.execute("format.color", &json!({"color": {"scheme": "accent2", "lumMod": 65000}})).unwrap();
    let before = props(&h);
    h.state_mut().run("format.fontDialog", json!({})).unwrap();
    h.run_steps(3);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "bold", "value": true})).unwrap().unwrap();
    h.run_steps(1);
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    let after = props(&h);
    assert_eq!(after.fill, before.fill);
    assert!(matches!(
        after.fill,
        Some(deckcraft_model::Fill::Solid { color: deckcraft_model::ColorRef { base: deckcraft_model::ColorBase::Scheme { .. }, .. } })
    ));
    assert_eq!(after.bold, Some(true));
    assert_ne!(after.italic, before.italic);
    assert_eq!(after.italic, Some(false));
}
