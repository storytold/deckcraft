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
pub(crate) fn open(app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    let shapes = app.session.active().map(|state| state.selected_shapes()).unwrap_or_default();
    let mut fields = DialogFields::new();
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
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let mut params = json!({});
    if let Some(text) = result.fields.text("text") {
        params["text"] = json!(text);
    }
    if let Some(decorative) = result.fields.bool("decorative") {
        params["decorative"] = json!(decorative);
    }
    app.run("shape.altText", params).map(|_| ())
}

#[cfg(test)]
mod alt_text_tests {
    use deckcraft_engine::Session;
    use deckcraft_model::ShapeId;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use serde_json::json;

    use crate::{Services, SlideApp};

    /// Camera Format ▸ Accessibility opens the shared Alt Text dialog on a Cameo; confirming
    /// writes `shape.altText` as one undo step, and decorative is a separate flag in the same
    /// dialog. (The pane this tab used to open was never registered; the dialog is the UI.)
    #[test]
    fn the_camera_format_button_opens_the_dialog_and_writes_a_cameo_description() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        let mut h = crate::test_harness::harness_with(
            s,
            Services::default(),
            Harness::builder().with_size(egui::vec2(3400.0, 900.0)).with_step_dt(1.0 / 60.0),
            |_| {},
        );
        h.state_mut().ui.tab = "Camera Format".into();
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "Alt Text").click();
        h.run_steps(3);
        let ctx = h.ctx.clone();
        let opening = crate::dialogs::inspect(&ctx);
        let fields = &opening.as_array().unwrap().iter().find(|dialog| dialog["key"] == "altText").unwrap()["fields"];
        assert_eq!(fields["text"], json!("Camera preview"));
        assert_eq!(fields["decorative"], json!(false));
        crate::dialogs::control(
            h.state_mut(),
            &ctx,
            "ui.dialog.set",
            &json!({"dialog": "top", "field": "text", "value": "A webcam view of the speaker"}),
        )
        .unwrap()
        .unwrap();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        let shape_id = ShapeId(u32::try_from(id).unwrap());
        assert_eq!(h.state().session.doc().unwrap().shape(shape_id).unwrap().descr, "A webcam view of the speaker");
        h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(h.state().session.doc().unwrap().shape(shape_id).unwrap().descr, "Camera preview");

        // Marking the Cameo decorative keeps its description and is one undo step.
        h.state_mut().open_dialog("altText", json!({}));
        h.run_steps(2);
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "decorative", "value": true}))
            .unwrap()
            .unwrap();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        let shape = h.state().session.doc().unwrap().shape(shape_id).unwrap().clone();
        assert!(shape.decorative);
        assert_eq!(shape.descr, "Camera preview", "ticking decorative keeps the description for when it is unticked");
        h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
        assert!(!h.state().session.doc().unwrap().shape(shape_id).unwrap().decorative);
    }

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
}
