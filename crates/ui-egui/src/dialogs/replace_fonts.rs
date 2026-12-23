use craft::font_manager::picker::FontPicker;
use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::{DialogHost, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens Replace Fonts with the engine's sorted list supplied by the form dispatcher.
pub(crate) fn open(app: &SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let owner = app.session.active().map(|doc| (doc.uid, app.session.active_generation()));
    let used = params.get("used").cloned().unwrap_or_else(|| json!([]));
    let mut fields = DialogFields::new();
    fields.set("from", used.as_array().and_then(|rows| rows.first()).and_then(Value::as_str).unwrap_or_default());
    fields.set("to", "");
    fields.set("used", FieldValue::Json(used));
    HostedParamDialog::new(ctx, "replaceFonts", fields, |fields| {
        let options = match fields.get("used") {
            Some(FieldValue::Json(Value::Array(used))) => {
                used.iter().filter_map(Value::as_str).map(|name| (name.to_owned(), name.to_owned().into())).collect()
            }
            _ => Vec::new(),
        };
        let ready = ["from", "to"].iter().all(|key| !fields.text(key).unwrap_or_default().trim().is_empty());
        ParamDialog::new(
            "replaceFonts",
            tl!("Replace Font"),
            vec![
                Param::new("from", tl!("Replace"), ParamKind::choice(options, Some(String::new()))),
                Param::custom("to", tl!("With"), |ui, fields, custom| {
                    let mut family = fields.text("to").unwrap_or_default().to_owned();
                    let output = FontPicker::new("With", Bind::bound(&mut family), crate::ribbon::fonts::catalog()).show(ui);
                    custom.gesture(&output.edit.events);
                    custom.unparsed(output.edit.unparsed);
                    if fields.text("to") != Some(family.as_str()) {
                        fields.set("to", family);
                    }
                    output.edit.response
                }),
                // PLAN: plan error: no hidden Json row kind in Param; the hidden custom row needs a response without a raw egui allocation
                Param::custom("used", "", |ui, _, _| ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover())).shown(false),
            ],
        )
        .layout(ParamLayout::Document)
        .caption_column(true)
        .ok_label(tl!("Replace").into())
        .ok_enabled(ready)
        .values(Bind::bound(fields))
    })
    // Keep ownership in the hosted instance, never in editable form fields. The activation
    // generation also retires this form if its document is closed and recovered with the same UID.
    .instance(owner)
    .accept_stays_open()
}

/// Replaces one explicit family and refreshes the live form for another replacement.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, host: &mut DialogHost) -> Result<(), String> {
    let owner = app.session.active().map(|doc| (doc.uid, app.session.active_generation()));
    if result.id != dialog_id(("replaceFonts", owner)) {
        return Err(tl!("The presentation changed while Replace Font was open. Close and reopen the dialog.").to_owned());
    }
    let dialog = host.get_mut_by_id::<HostedParamDialog>(result.id).ok_or_else(|| "The Replace Fonts dialog is no longer open.".to_owned())?;
    let from = result.fields.text("from").unwrap_or_default();
    let to = result.fields.text("to").unwrap_or_default().trim();
    let answer = app.run("font.replace", json!({"from": from, "to": to}))?;
    // PLAN: plan error: the app has no Words table or WordTemplate source for these notes; they stay plain strings until one exists
    let note = if answer["replaced"].as_u64().unwrap_or(0) == 0 {
        format!("“{from}” isn't used explicitly.")
    } else {
        format!("Replaced “{from}” with “{to}”.")
    };
    dialog.set_notes(vec![note.into()]);
    // The Replace list is the fonts used now, the replacement among them, and starts on the first as on open.
    let used = app.run("font.used", json!({}))?;
    let first = used.as_array().and_then(|rows| rows.first()).and_then(Value::as_str).unwrap_or_default().to_owned();
    dialog.set_field("used", FieldValue::Json(used));
    dialog.set_field("from", FieldValue::Text(first));
    Ok(())
}
