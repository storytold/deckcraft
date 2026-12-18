use craft::ui::dialog::{DialogHost, DialogId, DialogResult, DialogStack, Prompt, StackDialog, dialog_id};
use craft::ui::sections::{DialogRole, FooterButton};
use egui::{Context, Ui};

use crate::SlideApp;
use crate::app::files::SaveOutcome;

#[derive(Clone, Copy)]
enum Action {
    SaveAs(u64),
    Close(u64),
}

struct SaveFailureDialog {
    uid: u64,
    reason: String,
}

impl StackDialog for SaveFailureDialog {
    type Result = Action;

    fn id(&self) -> DialogId {
        dialog_id("saveFailure")
    }

    fn key(&self) -> Option<&str> {
        Some("saveFailure")
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Action>> {
        let picked = Prompt::new(tl!("The file was not saved"), self.reason.as_str())
            .alert()
            .answers([
                FooterButton::new(tl!("Save As…"), DialogRole::Accept),
                FooterButton::new(tl!("Close"), DialogRole::Cancel),
            ])
            .show(ui)
            .picked?;
        let action = match picked {
            0 => Action::SaveAs(self.uid),
            1 => Action::Close(self.uid),
            _ => return None,
        };
        Some(DialogResult::Ok(action))
    }
}

pub(crate) fn record(app: &mut SlideApp, uid: u64, reason: String) {
    app.dialogs.save_failures.insert(uid, reason);
}

pub(crate) fn clear(app: &mut SlideApp, uid: u64) {
    if let Some(reason) = app.dialogs.save_failures.remove(&uid)
        && app.status.as_ref().is_some_and(|(message, _)| message == &reason)
    {
        app.status = None;
    }
}

pub(crate) fn pump(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost) {
    if let Some(result) = host.take::<SaveFailureDialog>() {
        match result.ok() {
            Some(Action::SaveAs(uid)) => {
                let target = app.session.documents().iter().find(|doc| doc.uid == uid).map(crate::app::files::save_target);
                let Some((name, format, _)) = target else {
                    clear(app, uid);
                    return;
                };
                let outcome = app.save_as_outcome_for(uid, format, &name, None);
                match outcome {
                    SaveOutcome::Saved | SaveOutcome::Downloaded => {
                        clear(app, uid);
                    }
                    SaveOutcome::Failed(reason) => {
                        record(app, uid, reason);
                    }
                    SaveOutcome::Cancelled => {}
                    SaveOutcome::Pending => {}
                }
            }
            Some(Action::Close(uid)) => clear(app, uid),
            None => {}
        }
    }
    let open_uid = host.get::<SaveFailureDialog>().map(|dialog| dialog.uid);
    if let Some(uid) = open_uid
        && (!app.session.documents().iter().any(|doc| doc.uid == uid) || !app.dialogs.save_failures.contains_key(&uid))
    {
        clear(app, uid);
        let _ = host.cancel::<SaveFailureDialog>(ctx);
    }
    if host.get::<SaveFailureDialog>().is_none()
        && app.dialogs.closing.is_none()
        && let Some((&uid, reason)) = app.dialogs.save_failures.iter().find(|(uid, _)| !app.document_save_pending(**uid))
    {
        if app.session.documents().iter().any(|doc| doc.uid == uid) {
            host.open(SaveFailureDialog { uid, reason: reason.clone() });
        } else {
            clear(app, uid);
        }
    }
}
