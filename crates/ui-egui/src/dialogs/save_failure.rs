use craft::ui::dialog::{DialogHost, DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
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
        ui.heading(tl!("The file was not saved"));
        ui.label(self.reason.as_str());
        ui.horizontal(|ui| {
            if ui.button(tl!("Save As…")).clicked() {
                return Some(DialogResult::Ok(Action::SaveAs(self.uid)));
            }
            if ui.button(tl!("Close")).clicked() {
                return Some(DialogResult::Ok(Action::Close(self.uid)));
            }
            None
        })
        .inner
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

pub(crate) fn settled(app: &mut SlideApp, uid: u64) {
    app.dialogs.save_retries_pending.remove(&uid);
}

pub(crate) fn pump(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost) {
    if let Some(result) = host.take::<SaveFailureDialog>() {
        match result.ok() {
            Some(Action::SaveAs(uid)) => {
                app.dialogs.save_retries_pending.insert(uid);
                let target = app.session.documents().iter().find(|doc| doc.uid == uid).map(crate::app::files::save_target);
                let Some((name, format, _)) = target else {
                    clear(app, uid);
                    settled(app, uid);
                    return;
                };
                let outcome = app.save_as_outcome_for(uid, format, &name, None);
                match outcome {
                    SaveOutcome::Saved | SaveOutcome::Downloaded => clear(app, uid),
                    SaveOutcome::Failed(reason) => record(app, uid, reason),
                    SaveOutcome::Cancelled => settled(app, uid),
                    SaveOutcome::Pending => {}
                }
            }
            Some(Action::Close(uid)) => clear(app, uid),
            None => {}
        }
    }
    let open_uid = host.get::<SaveFailureDialog>().map(|dialog| dialog.uid);
    if let Some(uid) = open_uid
        && !app.session.documents().iter().any(|doc| doc.uid == uid)
    {
        clear(app, uid);
        let _ = host.cancel::<SaveFailureDialog>(ctx);
    }
    if host.get::<SaveFailureDialog>().is_none()
        && app.dialogs.closing.is_none()
        && let Some((&uid, reason)) = app.dialogs.save_failures.iter().find(|(uid, _)| !app.dialogs.save_retries_pending.contains(uid))
    {
        if app.session.documents().iter().any(|doc| doc.uid == uid) {
            host.open(SaveFailureDialog { uid, reason: reason.clone() });
        } else {
            clear(app, uid);
        }
    }
}
