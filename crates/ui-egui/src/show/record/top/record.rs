//! Record / Stop: the one button that starts and ends a take.
use egui::{RichText, Ui};

use super::super::{RecordStatus, RecordView};
use crate::show::Show;

/// The button's face. Idle offers a new take; a running or paused take offers Stop, so a pause
/// never leaves the red button looking like it would start a second recording.
pub(super) fn label(status: RecordStatus) -> &'static str {
    match status {
        RecordStatus::Idle => crate::tl!("● Record"),
        RecordStatus::Recording | RecordStatus::Paused => crate::tl!("■ Stop"),
    }
}

/// What the button will do, for the hover text.
fn hint(status: RecordStatus) -> &'static str {
    match status {
        RecordStatus::Idle => crate::tl!("Start recording"),
        RecordStatus::Recording | RecordStatus::Paused => crate::tl!("Stop recording"),
    }
}

/// Draw Record/Stop. Returns whether the take changed state this frame.
pub(super) fn ui(ui: &mut Ui, show: &mut Show, rec: &mut RecordView, now: f64, ui_caller: bool) -> bool {
    let enabled = !rec.awaiting_retry;
    let button = ui.add_enabled(enabled, egui::Button::new(RichText::new(label(rec.status)).size(13.0).color(super::RED_TEXT)).frame(false));
    // Screen readers must hear what the button does, not what it used to be called.
    let name = match rec.status {
        RecordStatus::Idle => crate::tl!("Record"),
        RecordStatus::Recording | RecordStatus::Paused => crate::tl!("Stop"),
    };
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let detail = if rec.awaiting_retry { crate::tl!("End the show to retry saving, or discard the retained take first") } else { hint(rec.status) };
    if button.on_hover_text(detail).clicked() && enabled {
        ui_control(show, rec, super::super::RecordControl::Toggle, now, ui_caller);
        return true;
    }
    false
}

/// Apply a Record control from the toolbar/shortcuts through the shared window-only guard.
pub(super) fn ui_control(show: &mut Show, rec: &mut RecordView, cmd: super::super::RecordControl, now: f64, ui_caller: bool) -> bool {
    if !ui_caller && super::super::protected_take(show, rec, cmd) {
        return false;
    }
    match cmd {
        super::super::RecordControl::Toggle => rec.toggle_record(show, now),
        super::super::RecordControl::Pause => rec.pause(show, now),
        super::super::RecordControl::Resume => rec.resume(show, now),
        super::super::RecordControl::Stop => rec.stop(show, now),
        super::super::RecordControl::Reset => rec.reset(now),
        super::super::RecordControl::Undo => {
            rec.undo(now);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn show() -> Show {
        let session = deckcraft_engine::Session::with_new();
        let doc = session.active().unwrap().doc.clone();
        Show::new(&doc, 0, false, false)
    }

    /// The face follows the capture cycle: Record while idle, Stop once a take exists.
    #[test]
    fn the_face_flips_with_the_status() {
        assert_eq!(label(RecordStatus::Idle), "● Record");
        assert_eq!(label(RecordStatus::Recording), "■ Stop");
        assert_eq!(label(RecordStatus::Paused), "■ Stop");
    }

    /// Idle → Recording marks the take captured; a second press ends it.
    #[test]
    fn one_button_starts_and_ends_a_take() {
        let mut show = show();
        let mut rec = RecordView::default();
        assert_eq!(rec.status, RecordStatus::Idle);

        rec.toggle_record(&mut show, 0.0);
        assert_eq!(rec.status, RecordStatus::Recording);
        assert!(rec.captured, "a started take is captured");

        rec.toggle_record(&mut show, 3.0);
        assert_eq!(rec.status, RecordStatus::Idle);
        assert!(rec.pending.is_none(), "Stop queues nothing by itself");
    }

    /// A paused take still stops: Stop must work from Paused, not only while Recording.
    #[test]
    fn stop_works_from_paused() {
        let mut show = show();
        let mut rec = RecordView::default();
        rec.start(&mut show, 0.0);
        rec.pause(&mut show, 5.0);
        assert_eq!(rec.status, RecordStatus::Paused);

        rec.toggle_record(&mut show, 6.0);
        assert_eq!(rec.status, RecordStatus::Idle);
    }
}
