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
    app.dialogs.save_failures.remove(&uid);
}

pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    if let Some(result) = host.take::<SaveFailureDialog>() {
        match result.ok() {
            Some(Action::SaveAs(uid)) => {
                let outcome = app.save_as_outcome_for(uid, "deckcraft", None);
                match outcome {
                    SaveOutcome::Saved | SaveOutcome::Downloaded => clear(app, uid),
                    SaveOutcome::Failed(reason) => record(app, uid, reason),
                    SaveOutcome::Cancelled | SaveOutcome::Pending => {}
                }
            }
            Some(Action::Close(uid)) => clear(app, uid),
            None => {}
        }
    }
    if host.get::<SaveFailureDialog>().is_none()
        && app.dialogs.closing.is_none()
        && let Some((&uid, reason)) = app.dialogs.save_failures.iter().next()
    {
        if app.session.documents().iter().any(|doc| doc.uid == uid) {
            host.open(SaveFailureDialog { uid, reason: reason.clone() });
        } else {
            clear(app, uid);
        }
    }
}
