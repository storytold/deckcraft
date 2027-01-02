use craft::behavior::Mixed;
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

const PROMPT: &str = "How would you describe this object and its context to someone who is blind or has low vision?";

fn shared<T: Eq>(values: impl IntoIterator<Item = T>, empty: T) -> Mixed<T> {
    let mut values = values.into_iter();
    let first = values.next().unwrap_or(empty);
    if values.all(|value| value == first) { Mixed::Same(first) } else { Mixed::Mixed }
}

/// Opens independently mixed description and decorative parts for the selection.
///
/// `params.ids` limits the dialog to the shapes it names: the Camera Format tab opens it for the
/// selected Cameos, so an ordinary shape in the same selection is not edited.
pub(crate) fn open(app: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
    let shapes = app.session.active().map(|state| state.selected_shapes()).unwrap_or_default();
    let wanted: Vec<u32> = match params.get("ids").and_then(Value::as_array) {
        Some(ids) => ids.iter().filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok())).collect(),
        None => Vec::new(),
    };
    let shapes = if wanted.is_empty() { shapes } else { shapes.into_iter().filter(|s| wanted.contains(&s.id.0)).collect() };
    let mut fields = DialogFields::new();
    // The ids travel with the fields: the commit runs after the dialog closed and must reach the
    // same shapes the dialog showed.
    if !wanted.is_empty() {
        fields.set("ids", wanted.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(","));
        if let Some(state) = app.session.active() {
            fields.set("idsDoc", state.uid.to_string());
            fields.set("idsSlide", state.selection.slide.to_string());
        }
    }
    match shared(shapes.iter().map(|shape| shape.descr.clone()), String::new()) {
        Mixed::Same(text) => fields.set("text", text),
        Mixed::Mixed => fields.set_mixed("text"),
    }
    match shared(shapes.iter().map(|shape| shape.decorative), false) {
        Mixed::Same(decorative) => fields.set("decorative", decorative),
        Mixed::Mixed => fields.set_mixed("decorative"),
    }
    // The instruction over the description, which spans the dialog, and the labelled check under it; a decorative
    // object's description keeps its text and does not edit.
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "altText", fields, move |fields| {
        let rows = vec![
            Param::read_only_text("prompt", "", tl!(PROMPT)).full_width(),
            Param::new("text", tl!(PROMPT), ParamKind::text("")).multiline(6).full_width().enabled_when("decorative", false),
            Param::new("decorative", tl!("Mark as decorative"), ParamKind::bool(false)),
        ];
        ParamDialog::new("altText", tl!("Alt Text"), rows).values(Bind::bound(fields)).layout(ParamLayout::Document)
    })
}

/// Applies only the shared or edited parts, preserving each untouched mixed part.
///
/// The ids the dialog opened with are the shapes it edits: without them the command would reach
/// the whole selection.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let mut params = json!({});
    if let Some(text) = result.fields.text("text") {
        params["text"] = json!(text);
    }
    if let Some(decorative) = result.fields.bool("decorative") {
        params["decorative"] = json!(decorative);
    }
    // Without the ids the command would edit the whole selection, including the ordinary shapes
    // the Camera Format tab did not offer.
    if let Some(ids) = result.fields.text("ids") {
        let ids: Vec<u32> = ids.split(',').filter_map(|id| id.trim().parse::<u32>().ok()).collect();
        if !ids.is_empty() {
            // Bind the stored ids to their original document and slide.
            if let (Some(stored_doc), Some(stored_slide)) = (result.fields.text("idsDoc"), result.fields.text("idsSlide")) {
                let active = app.session.active().ok_or_else(|| "no document is open".to_string())?;
                if stored_doc != active.uid.to_string() || stored_slide != active.selection.slide.to_string() {
                    return Err("the selection changed; reopen Alt Text".to_string());
                }
            }
            params["ids"] = json!(ids);
        }
    }
    app.run("shape.altText", params).map(|_| ())
}

#[cfg(test)]
mod alt_text_tests {
    use deckcraft_engine::Session;
    use egui_kittest::Harness;
    use serde_json::json;

    use crate::{Services, SlideApp};

    #[test]
    fn ok_leaves_a_mixed_description_alone_and_applies_the_decorative_flag() {
        let descriptions = ["A circle above the title", "A line joining the two panels"];
        let mut session = Session::with_new();
        let mut ids = Vec::new();
        for (i, description) in descriptions.iter().enumerate() {
            let inserted = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 50, 50]})).unwrap();
            ids.push(deckcraft_model::ShapeId(u32::try_from(inserted["id"].as_u64().unwrap()).unwrap()));
            session.execute("shape.altText", &json!({"text": description, "decorative": i == 0})).unwrap();
        }
        session.execute("edit.select", &json!({"ids": ids})).unwrap();
        let mut h = crate::test_harness::harness_with(
            session,
            Services::default(),
            Harness::<SlideApp>::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |_| {},
        );
        h.run_steps(2);
        let ctx = h.ctx.clone();
        h.state_mut().open_dialog("altText", json!({}));
        h.run_steps(2);
        let opening = crate::dialogs::inspect(&ctx);
        let fields = &opening.as_array().unwrap().iter().find(|dialog| dialog["key"] == "altText").unwrap()["fields"];
        assert!(fields.get("text").is_none());
        assert!(fields.get("decorative").is_none());
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "decorative", "value": true}))
            .unwrap()
            .unwrap();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        assert!(!crate::dialogs::modal_open(&ctx));
        for (id, description) in ids.iter().zip(descriptions) {
            let shape = h.state().session.doc().unwrap().shape(*id).unwrap();
            assert_eq!(shape.descr, description);
            assert!(shape.decorative);
        }

        let shared = "The same description";
        let replacement = "A description for both objects";
        h.state_mut().run("shape.altText", json!({"text": shared, "decorative": false})).unwrap();
        h.state_mut().open_dialog("altText", json!({}));
        h.run_steps(2);
        let opening = crate::dialogs::inspect(&ctx);
        let fields = &opening.as_array().unwrap().iter().find(|dialog| dialog["key"] == "altText").unwrap()["fields"];
        assert_eq!(fields["text"], json!(shared));
        assert_eq!(fields["decorative"], json!(false));
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "text", "value": replacement}))
            .unwrap()
            .unwrap();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        assert!(!crate::dialogs::modal_open(&ctx));
        for id in ids {
            let shape = h.state().session.doc().unwrap().shape(id).unwrap();
            assert_eq!(shape.descr, replacement);
            assert!(!shape.decorative);
        }
    }

    /// The Camera Format tab opens the dialog for the selected Cameos only: an ordinary shape
    /// in the same selection must not be edited by it.
    #[test]
    fn the_dialog_edits_only_the_shapes_it_was_opened_for() {
        let mut session = Session::with_new();
        let cameo = session.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap() as u32;
        let picture = session.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 50, 50]})).unwrap()["id"].as_u64().unwrap() as u32;
        session.execute("edit.select", &json!({"ids": [cameo, picture]})).unwrap();
        let mut h = crate::test_harness::harness_with(
            session,
            Services::default(),
            Harness::<SlideApp>::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |_| {},
        );
        h.run_steps(2);
        let ctx = h.ctx.clone();
        // The launcher names the Cameos; the dialog must reach those and nothing else.
        h.state_mut().open_dialog("altText", json!({"ids": [cameo]}));
        h.run_steps(2);
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "text", "value": "A camera"}))
            .unwrap()
            .unwrap();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        let doc = h.state().session.doc().unwrap();
        assert_eq!(doc.shape(deckcraft_model::ShapeId(cameo)).unwrap().descr, "A camera", "the Cameo is edited");
        assert_eq!(doc.shape(deckcraft_model::ShapeId(picture)).unwrap().descr, "", "the ordinary shape is not");
    }
}
