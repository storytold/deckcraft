//! The notice that names where a take recorded into a closing show was saved, shown before the
//! app exits so the presenter sees the location and can restore the take later.

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamResult};
use egui::Context;
use serde_json::Value;

use crate::SlideApp;

/// Opens the read-only notice over `params["path"]`: one OK button and the saved location.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
    let path = params.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
    // A recovery presentation is restored by the app when it sits in the recovery directory; a
    // presentation staged in a temporary directory and the command-file fallback are not.
    let recovery = params.get("recovery").and_then(Value::as_bool).unwrap_or(false);
    let presentation = params.get("presentation").and_then(Value::as_bool).unwrap_or(false);
    let mut fields = DialogFields::new();
    fields.set("path", path.clone());
    fields.set("recovery", recovery);
    fields.set("presentation", presentation);
    HostedParamDialog::command(ctx, "takeSaved", fields, move |fields| {
        ParamDialog::command(
            "takeSaved",
            tl!("Recording saved"),
            vec![
                Param::read_only_text("path", tl!("Saved to"), path.clone()).full_width(),
                Param::read_only_text(
                    "note",
                    "",
                    if recovery {
                        tl!("The recording is kept as its own presentation and opens the next time DeckCraft starts, or from File › Recover Unsaved Presentations.")
                    } else if presentation {
                        tl!("The recording is kept as its own presentation in a temporary folder that DeckCraft does not scan on the next start: open it with File › Open… to get the recording.")
                    } else {
                        tl!("The recording exists only in the command log above: it is not included in a normal presentation save and is not restored automatically.")
                    },
                )
                .full_width(),
            ],
        )
        .values(Bind::bound(fields))
        .read_only(true)
    })
}

/// OK acknowledges the notice; the app then closes the window it was holding open.
pub(crate) fn finish(app: &mut SlideApp, _result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    app.take_notice = None;
    Ok(())
}
