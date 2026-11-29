//! Date and Time inserts the picked field as one undoable edit through the hosted form.

use deckcraft_engine::Session;
use deckcraft_model::text::RunKind;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
<<<<<<< HEAD
    let builder = Harness::builder().with_size(egui::vec2(1800.0, 1100.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), builder, |_| {});
=======
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.ui.tab = "Insert".into();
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

fn date_run(h: &Harness<'_, SlideApp>) -> Option<deckcraft_model::Run> {
    h.state()
        .session
        .active()
        .unwrap()
        .current_slide()
        .unwrap()
        .shapes
        .iter()
        .find(|x| x.ph_type() == Some(deckcraft_model::PhType::Date))
        .and_then(|x| x.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .and_then(|p| p.runs.first())
        .cloned()
}

/// Accepting the hosted form inserts the chosen field in one undo step.
#[test]
fn insert_opens_the_dialog_and_ok_inserts_one_field() {
    let mut h = harness();
    assert!(date_run(&h).is_none());
    let before = h.state().session.active().unwrap().history.undo.len();
    h.state_mut().run("insert.dateTime", json!({})).unwrap();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "dateTime"));
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), before);
    let now = deckcraft_text::datetime::DateTime::now_local().unwrap();
    let sample = deckcraft_text::datetime::field_text("datetime2", Some("en-US"), now).unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time").get_by_label(&sample).click();
    h.run_steps(1);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time").get_by_label("OK").click();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
    let run = date_run(&h).unwrap();
    assert!(matches!(run.kind, RunKind::Field { ref field } if field == "datetime2"), "{run:?}");
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), before + 1);
    // A double insert within one undo step would leave an extra field.
    let fields = h
        .state()
        .session
        .active()
        .unwrap()
        .current_slide()
        .unwrap()
        .shapes
        .iter()
        .filter_map(|shape| shape.text.as_ref())
        .flat_map(|text| &text.paragraphs)
        .flat_map(|paragraph| &paragraph.runs)
        .filter(|run| matches!(run.kind, RunKind::Field { .. }))
        .count();
    assert_eq!(fields, 1);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    h.run_steps(1);
    assert!(date_run(&h).is_none());
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), before);
}
