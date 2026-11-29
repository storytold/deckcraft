//! The theme font form saves its name and Latin faces together, preserving the other scripts.

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
<<<<<<< HEAD
    let builder = Harness::builder().with_size(egui::vec2(1800.0, 1100.0));
    let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), builder, |_| {});
=======
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.ui.tab = "Design".into();
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1800.0, 1100.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(3);
    h
}

fn scheme(h: &Harness<'_, SlideApp>) -> deckcraft_model::theme::FontScheme {
    h.state().session.active().unwrap().doc.masters[0].theme.fonts.clone()
}

fn undo_len(h: &Harness<'_, SlideApp>) -> usize {
    h.state().session.active().unwrap().history.undo.len()
}

fn open_dialog(h: &mut Harness<'_, SlideApp>) {
    h.state_mut().run("design.fonts", json!({})).unwrap();
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "themeFonts"));
}

#[test]
fn save_applies_the_name_and_both_faces() {
    let mut h = harness();
    let before = scheme(&h);
    let n = undo_len(&h);
    open_dialog(&mut h);
    {
        let dialog = h.get_by_role(egui::Role::Dialog);
        assert_eq!(dialog.get_by_label("Name").value().as_deref(), Some(before.name.as_str()));
        assert_eq!(dialog.get_by_label("Heading font").value().as_deref(), Some(before.major.latin.as_str()));
        assert_eq!(dialog.get_by_label("Body font").value().as_deref(), Some(before.minor.latin.as_str()));
    }
    let (name, major, minor) = ("Talk", "Lato", "Roboto");
    let ctx = h.ctx.clone();
    crate::dialogs::control(
        h.state_mut(),
        &ctx,
        "ui.dialog.set",
        &json!({"dialog": "top", "fields": [
            {"field": "schemeName", "value": name},
            {"field": "major", "value": major},
            {"field": "minor", "value": minor}
        ]}),
    )
    .unwrap()
    .unwrap();
    h.run_steps(1);
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&ctx).iter().any(|key| key == "themeFonts"));
    let after = scheme(&h);
    assert_eq!(after.name, name);
    assert_eq!(after.major.latin, major);
    assert_eq!(after.minor.latin, minor);
    assert_eq!(after.major.ea, before.major.ea);
    assert_eq!(after.minor.ea, before.minor.ea);
    assert_eq!(undo_len(&h), n + 1);
}
