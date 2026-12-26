//! Replace Fonts updates explicit families, reports its result and remains open for another edit.

use std::sync::Arc;

use craft::automation::control::{ControlRequest, Reply};
use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::{Value, json};

use crate::{Services, SlideApp};

/// Build the standard Replace Fonts UI harness with a fresh session.
fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    s.execute("insert.textBox", &json!({"rect": [40, 40, 400, 80], "text": "Hello fonts"})).unwrap();
    s.execute("text.exit", &json!({})).unwrap();
    s.execute("format.font", &json!({"family": "Comic Neue"})).unwrap();
    s.execute("format.size", &json!({"size": 40})).unwrap();
    let builder = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(s, Services::default(), builder, |_| {});
    h.run_steps(3);
    h
}

fn run_font(h: &Harness<'_, SlideApp>) -> Option<String> {
    let st = h.state().session.active().unwrap();
    st.current_slide()
        .unwrap()
        .shapes
        .iter()
        .find_map(|s| s.text.as_ref())
        .and_then(|b| b.paragraphs.first())
        .and_then(|p| p.runs.first())
        .and_then(|r| r.props.font.clone())
}

fn request(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) {
    let (request, _reply) = ControlRequest::new(method, params);
    let ctx = h.ctx.clone();
    let Reply::Done(answer) = crate::control::handle(h.state_mut(), &ctx, &request) else { panic!("{method} must reply") };
    assert_eq!(answer["ok"], true, "{method}: {answer}");
}

fn command(h: &mut Harness<'_, SlideApp>, id: &str, params: Value) {
    request(h, "engine.execute", json!({"command": id, "params": params}));
}

fn add_font_document(h: &mut Harness<'_, SlideApp>) {
    command(h, "file.new", json!({}));
    command(h, "slide.new", json!({"layout": "blank"}));
    command(h, "insert.textBox", json!({"rect": [40, 40, 400, 80], "text": "Another original font document"}));
    command(h, "text.exit", json!({}));
    command(h, "format.font", json!({"family": "Comic Neue"}));
}

fn open_replace(h: &mut Harness<'_, SlideApp>, from: &str, to: &str) {
    request(h, "ui.dialog.open", json!({"id": "replaceFonts", "fields": {"from": from, "to": to}}));
    h.run_steps(3);
}

#[test]
fn replace_fonts_refuses_a_stale_owner_without_changing_any_document_or_history() {
    for departure in ["switch", "return", "close", "replace"] {
        let mut h = harness();
        let from = run_font(&h).unwrap();
        add_font_document(&mut h);
        // Give each document a nonempty Redo stack so the snapshot can detect a stale change to it.
        // Undo a later size edit, never the font edit, so each document still uses `from` and a
        // redirected replacement would visibly change it.
        for index in [0, 1] {
            command(&mut h, "window.next", json!({"index": index}));
            command(&mut h, "format.size", json!({"size": 36}));
            command(&mut h, "edit.undo", json!({}));
            assert_eq!(run_font(&h).as_deref(), Some(from.as_str()), "{departure}");
        }
        command(&mut h, "window.next", json!({"index": 0}));
        assert!(h.state().session.documents().iter().all(|doc| !doc.history.redo.is_empty()), "{departure}");
        open_replace(&mut h, &from, "Lato");
        match departure {
            "switch" => {
                // A nested form must not displace the original Replace Font's ownership.
                request(&mut h, "ui.dialog.open", json!({"id": "gridOptions"}));
                command(&mut h, "window.next", json!({"index": 1}));
                request(&mut h, "ui.dialog.cancel", json!({"dialog": "top"}));
                h.run_steps(3);
            }
            "return" => {
                // The same document is active again, but the form's activation generation is retired.
                command(&mut h, "window.next", json!({"index": 1}));
                command(&mut h, "window.next", json!({"index": 0}));
                h.run_steps(3);
            }
            "close" => command(&mut h, "file.close", json!({})),
            _ => {
                command(&mut h, "file.close", json!({}));
                add_font_document(&mut h);
            }
        }
        let before: Vec<_> =
            h.state().session.documents().iter().map(|doc| (doc.uid, doc.doc.clone(), doc.history.undo.len(), doc.history.redo.len())).collect();
        request(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
        h.run_steps(3);
        assert_eq!(h.state().session.documents().len(), before.len(), "{departure}");
        for (doc, (uid, model, undo, redo)) in h.state().session.documents().iter().zip(before) {
            assert_eq!(doc.uid, uid, "{departure}");
            assert!(Arc::ptr_eq(&doc.doc, &model), "{departure} redirected the replacement");
            assert_eq!(doc.history.undo.len(), undo, "{departure} added an Undo step");
            assert_eq!(doc.history.redo.len(), redo, "{departure} changed Redo");
        }
        assert!(
            crate::dialogs::open_keys(&h.ctx).iter().all(|key| key != "replaceFonts")
                || h.get_by_role(egui::Role::Dialog).query_by_label_contains("presentation").is_some(),
            "{departure} must cancel or visibly refuse the stale form"
        );
    }
}

#[test]
fn reopening_and_cancelling_replace_fonts_preserves_each_instances_owner() {
    let mut h = harness();
    let from = run_font(&h).unwrap();
    open_replace(&mut h, &from, "Lato");
    add_font_document(&mut h);
    let other = &h.state().session.documents()[0];
    let (other_before, other_undo, other_redo) = (other.doc.clone(), other.history.undo.len(), other.history.redo.len());
    let undo = h.state().session.active().unwrap().history.undo.len();
    // Reopening replaces the old held form and belongs to the newly active document.
    open_replace(&mut h, &from, "Lato");
    request(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(3);
    assert_eq!(run_font(&h).as_deref(), Some("Lato"));
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), undo + 1);
    assert!(Arc::ptr_eq(&h.state().session.documents()[0].doc, &other_before));
    assert_eq!(h.state().session.documents()[0].history.undo.len(), other_undo);
    assert_eq!(h.state().session.documents()[0].history.redo.len(), other_redo);
    request(&mut h, "ui.dialog.cancel", json!({"dialog": "top"}));
    h.run_steps(3);
    command(&mut h, "window.next", json!({"index": 0}));
    let other = &h.state().session.documents()[1];
    let (other_before, other_undo, other_redo) = (other.doc.clone(), other.history.undo.len(), other.history.redo.len());
    let undo = h.state().session.active().unwrap().history.undo.len();
    open_replace(&mut h, &from, "Lato");
    request(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(3);
    assert_eq!(run_font(&h).as_deref(), Some("Lato"));
    assert!(Arc::ptr_eq(&h.state().session.documents()[1].doc, &other_before));
    assert_eq!(h.state().session.documents()[1].history.undo.len(), other_undo);
    assert_eq!(h.state().session.documents()[1].history.redo.len(), other_redo);
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn ribbon_button_opens_the_dialog_and_replaces() {
    let mut h = harness();
    let from = run_font(&h).unwrap();
    let to = "Lato";
    let n = h.state().session.active().unwrap().history.undo.len();
    h.state_mut().open_dialog("replaceFonts", json!({}));
    h.run_steps(3);
    let ctx = h.ctx.clone();
    crate::dialogs::control(
        h.state_mut(),
        &ctx,
        "ui.dialog.set",
        &json!({"dialog": "top", "fields": [
            {"field": "from", "value": from},
            {"field": "to", "value": to}
        ]}),
    )
    .unwrap()
    .unwrap();
    h.run_steps(2);
    h.get_by_role(egui::Role::Dialog).get_by_role_and_label(egui::Role::Button, "Replace").click();
    h.run_steps(3);
    assert_eq!(run_font(&h).as_deref(), Some(to));
    assert!(crate::dialogs::open_keys(&ctx).iter().any(|key| key == "replaceFonts"));
    let quoted_from = format!("“{from}”");
    let quoted_to = format!("“{to}”");
    assert!(
        h.get_by_role(egui::Role::Dialog)
            .query_all_by_label_contains(&quoted_from)
            .any(|node| { node.accesskit_node().label().is_some_and(|label| label.contains(&quoted_to)) })
    );
    // The Replace list is rebuilt from the fonts now used, and picks one of them for the next replacement.
    let used = h.state_mut().session.execute("font.used", &json!({})).unwrap();
    let fields = crate::dialogs::inspect(&ctx).as_array().unwrap().iter().find(|dialog| dialog["key"] == "replaceFonts").unwrap()["fields"].clone();
    assert!(used.as_array().unwrap().contains(&fields["from"]), "Replace holds a used font: {fields}");
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), n + 1);
    // The same held instance can replace its refreshed font again without becoming stale.
    request(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "from", "value": to}));
    request(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "to", "value": from}));
    request(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(3);
    assert_eq!(run_font(&h).as_deref(), Some(from.as_str()));
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), n + 2);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(run_font(&h).as_deref(), Some(to));
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(run_font(&h).as_deref(), Some(from.as_str()));
}
