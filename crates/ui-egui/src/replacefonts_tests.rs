//! Replace Fonts updates explicit families, reports its result and remains open for another edit.

use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::json;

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
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(run_font(&h).as_deref(), Some(from.as_str()));
}
