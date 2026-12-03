//! Date and Time inserts the picked field as one undoable edit through the hosted form.

use deckcraft_engine::Session;
use deckcraft_model::text::RunKind;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let builder = Harness::builder().with_size(egui::vec2(1800.0, 1100.0)).with_step_dt(1.0 / 60.0).allow_missing_glyphs();
    let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), builder, |_| {});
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

#[test]
fn choosing_japanese_lists_and_inserts_a_japanese_date() {
    let mut h = harness();
    h.state_mut().run("insert.dateTime", json!({})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time")
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Language")
        .click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::ListBoxOption, "Japanese").click();
    h.run_steps(2);
    // `datetime2` is the system long date even in Japanese (measured: en-US Windows showed
    // "Tuesday, October 27, 2026"), so pick the Gregorian Japanese date.
    let now = deckcraft_text::datetime::DateTime::now_local().unwrap();
    let sample = deckcraft_text::datetime::field_text("datetime4", Some("ja-JP"), now).unwrap();
    assert!(sample.ends_with('日'), "the dialog lists the Japanese date: {sample}");
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time").get_by_label(&sample).click();
    h.run_steps(1);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time").get_by_label("OK").click();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
    let run = date_run(&h).unwrap();
    assert!(matches!(run.kind, RunKind::Field { ref field } if field == "datetime4"), "{run:?}");
    assert_eq!(run.text, sample);
    assert_eq!(run.props.lang.as_deref(), Some("ja-JP"));
}

#[test]
fn japanese_formats_are_listed_and_distinct() {
    let mut h = harness();
    h.state_mut().run("insert.dateTime", json!({})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time")
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Language")
        .click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::ListBoxOption, "Japanese").click();
    h.run_steps(2);
    // The measured Japanese list has no two kinds reading the same text: the era, the Gregorian
    // date and the English-style `27-Oct-26` all differ, so no row needs its kind appended.
    let now = deckcraft_text::datetime::DateTime::now_local().unwrap();
    let samples: Vec<String> =
        deckcraft_text::datetime::DATE_KINDS.iter().map(|k| deckcraft_text::datetime::field_text(k, Some("ja-JP"), now).unwrap()).collect();
    let mut seen = std::collections::HashSet::new();
    for sample in &samples {
        assert!(seen.insert(sample.as_str()), "two Japanese kinds read the same: {sample}");
    }
    let kanji = deckcraft_text::datetime::field_text("datetime7", Some("ja-JP"), now).unwrap();
    assert!(kanji.starts_with("令和") && kanji.ends_with('日'), "the dialog lists the kanji era date: {kanji}");
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time").get_by_label(&kanji).click();
    h.run_steps(1);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time").get_by_label("OK").click();
    h.run_steps(2);
    let run = date_run(&h).unwrap();
    assert!(matches!(run.kind, RunKind::Field { ref field } if field == "datetime7"), "{run:?}");
}

#[test]
fn cancel_closes_the_dialog_without_a_date() {
    let mut h = harness();
    h.state_mut().run("insert.dateTime", json!({})).unwrap();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "dateTime"));
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Date and Time")
        .get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
        .click();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
    assert!(date_run(&h).is_none());
    assert!(h.state().session.active().unwrap().history.undo.is_empty());
}
