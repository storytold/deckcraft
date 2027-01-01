//! The floating command bar of the Record view: Edit, the capture clock, Reset/Undo,
//! Record/Stop, Pause/Resume, camera, microphone, screen recording, More and Export.
//!
//! Every button acts on [`RecordView`] or [`Show`] itself. Device controls call the
//! [`super::devices`] hooks, and Export leaves an explicit [`RecordCommand`] for the section that
//! eventually owns video export: nothing here reports success it did not have.
//!
//! The bar also owns the Record view's shortcuts. They are chosen so they cannot shadow the
//! show's own navigation: Ctrl/⌘R records, Ctrl/⌘Shift+P pauses, Ctrl/⌘Z undoes a Reset,
//! Ctrl/⌘E asks for Export, and Escape closes the view (asking first while a take is running).

mod edit;
mod export;
mod more;
mod pause;
mod record;
mod reset;
mod timer;

use egui::{Align, Color32, CornerRadius, Layout as EguiLayout, Rect, RichText, Ui, UiBuilder, vec2};

use super::devices;
use super::{Layout, RecordStatus, RecordView};
use crate::show::Show;
use crate::{SlideApp, theme};

pub(super) struct Out {
    pub close: bool,
}

const FG: Color32 = Color32::from_gray(226);
const DIM: Color32 = Color32::from_gray(150);
const RED: Color32 = Color32::from_rgb(224, 62, 62);
/// Text needs 4.5:1 on the `(30, 30, 34)` toolbar; the darker dot colour is too low for labels.
const RED_TEXT: Color32 = Color32::from_rgb(255, 130, 130);

/// What a top-bar shortcut asks for. Kept apart from the widgets so the mapping is testable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    Record,
    Pause,
    UndoReset,
    Close,
    Export,
}

/// The shortcut a key press means in the Record view, if any.
///
/// `command` is Ctrl on Windows/Linux and ⌘ on macOS. Plain keys are deliberately not taken:
/// they stay with the show (Space/arrows advance, R resets the show's own timer).
fn shortcut(key: egui::Key, m: egui::Modifiers, status: RecordStatus) -> Option<Shortcut> {
    let command = m.command && !m.alt && !m.shift;
    let command_shift = m.command && !m.alt && m.shift;
    match key {
        egui::Key::Escape if !m.command && !m.ctrl && !m.alt && !m.shift => Some(Shortcut::Close),
        egui::Key::R if command => Some(Shortcut::Record),
        egui::Key::P if command_shift => (status != RecordStatus::Idle).then_some(Shortcut::Pause),
        egui::Key::Z if command => Some(Shortcut::UndoReset),
        egui::Key::E if command => Some(Shortcut::Export),
        _ => None,
    }
}

/// Whether the Record shortcuts are read this frame. The notes editor owns the keyboard while it
/// is focused (including the frame that leaves it on Escape); a focused button must not swallow
/// Ctrl+R, Ctrl+Shift+P or Ctrl+Z.
fn reads_shortcuts(rec: &RecordView, ctx: &egui::Context) -> bool {
    !rec.close_confirm && !super::notes::owns_escape(ctx)
}

/// Draw the top bar. Returns `close` when Edit (or Escape, confirmed) asked to leave.
pub(super) fn ui(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, rec: &mut RecordView, now: f64, layout: &Layout) -> Out {
    let rect = layout.top;
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(30, 30, 34));
    painter.rect_stroke(rect, CornerRadius::same(10), egui::Stroke::new(1.0, Color32::from_gray(64)), egui::StrokeKind::Inside);

    let mut out = Out { close: false };
    // Shortcuts are read before the widgets so a focused button does not also act on the key.
    // While the close confirmation is up the modal owns Escape.
    let mut close_requested = false;
    // A focused button must not swallow Ctrl+R / Ctrl+Shift+P / Ctrl+Z; only the notes editor
    // owns the keyboard.
    if reads_shortcuts(rec, ui.ctx()) {
        let presses: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (key, modifiers) in presses {
            let Some(action) = shortcut(key, modifiers, rec.status) else { continue };
            ui.ctx().input_mut(|i| i.consume_key(modifiers, key));
            match action {
                Shortcut::Record => rec.toggle_record(show, now),
                Shortcut::Pause => match rec.status {
                    RecordStatus::Recording => rec.pause(show, now),
                    RecordStatus::Paused => rec.resume(show, now),
                    RecordStatus::Idle => {}
                },
                Shortcut::UndoReset => {
                    rec.undo(now);
                }
                Shortcut::Close => close_requested = true,
                Shortcut::Export => {
                    export::request(rec);
                    app.notify(crate::tl!("Export did not run: the recording export pipeline is not wired yet."));
                }
            }
        }
    }

    let inner = rect.shrink2(vec2(10.0, 6.0));
    let row_gap = 4.0;
    let row_h = ((inner.height() - row_gap) / 2.0).max(16.0);
    let row1 = Rect::from_min_max(inner.min, egui::pos2(inner.max.x, inner.min.y + row_h));
    let row2 = Rect::from_min_max(egui::pos2(inner.min.x, inner.max.y - row_h), inner.max);

    let mut left = ui.new_child(UiBuilder::new().max_rect(row1).layout(EguiLayout::left_to_right(Align::Center)));
    left.spacing_mut().item_spacing.x = 6.0;
    left.visuals_mut().override_text_color = Some(FG);
    let edit_clicked = edit::ui(&mut left, rec);
    if (edit_clicked || close_requested) && close_now(show, rec, now) {
        out.close = true;
    }

    // The clock sits in the middle of the first row, between Edit and the capture controls.
    timer::paint(&painter, row1, rec, now);

    // Row 1 right-hand group: Pause, Record, Reset and Undo. At narrow widths it stays clear of
    // the clock; the devices and Export sit on row 2.
    let right1 = Rect::from_min_max(egui::pos2(row1.center().x + 60.0, row1.min.y), row1.max);
    let mut right1_ui = ui.new_child(UiBuilder::new().max_rect(right1).layout(EguiLayout::right_to_left(Align::Center)));
    right1_ui.spacing_mut().item_spacing.x = 6.0;
    right1_ui.visuals_mut().override_text_color = Some(FG);
    let ui_caller = app.session.ui_caller();
    pause::ui(&mut right1_ui, show, rec, now, ui_caller);
    record::ui(&mut right1_ui, show, rec, now, ui_caller);
    if rec.awaiting_retry {
        if button(&mut right1_ui, crate::tl!("Discard take"), true)
            .on_hover_text(crate::tl!("Throw away the retained recording that could not be saved; nothing from that failed save was kept"))
            .clicked()
        {
            rec.pending_discard = true;
        }
    }
    reset::ui(&mut right1_ui, rec, now, ui_caller);

    // Row 2 right-hand group: Export, More and the device controls. The long device labels fit
    // their own row even at the minimum window width.
    let mut right2_ui = ui.new_child(UiBuilder::new().max_rect(row2).layout(EguiLayout::right_to_left(Align::Center)));
    right2_ui.spacing_mut().item_spacing.x = 6.0;
    right2_ui.visuals_mut().override_text_color = Some(FG);
    if export::ui(&mut right2_ui, rec) {
        app.notify(crate::tl!("Export did not run: the recording export pipeline is not wired yet."));
    }
    more::ui(&mut right2_ui, rec, now);
    if devices::screen_button(&mut right2_ui, rec, now) {
        if app.session.screen.host_installed() {
            let slide_id = show
                .doc_uid
                .and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid))
                .or_else(|| app.session.active())
                .and_then(|d| d.doc.slides.get(show.state.slide).map(|s| s.id.0));
            crate::screen::pick_for_show(app, show.doc_uid, slide_id);
        } else {
            app.notify(crate::tl!("Screen recording is not available here."));
        }
    }
    // A refused microphone that the user asks for again gets a new start attempt. Read the
    // failure first: the click clears it.
    let mic_failed = rec.devices.mic.failed;
    if devices::mic_button(&mut right2_ui, rec, now, app.session.ui_caller()) && mic_failed {
        show.mic_tried = false;
    }
    if devices::camera_button(&mut right2_ui, rec, now) {
        rec.camera_bubble = rec.devices.camera.is_on();
    }

    // Semantically expose the capture clock and state to assistive tools; announce state changes
    // only, not every timer tick.
    let clock_text = timer::text(rec, now);
    let elapsed = rec.elapsed(now);
    let clock_rect = Rect::from_min_max(egui::pos2(row1.center().x - 70.0, row1.min.y), egui::pos2(row1.center().x + 50.0, row1.max.y));
    let clock_resp = ui.interact(clock_rect, ui.scope_id().with("record_capture_clock"), egui::Sense::hover());
    clock_resp.widget_info(|| egui::WidgetInfo {
        role: egui::Role::Timer,
        enabled: true,
        label: Some(format!("{}: {clock_text}", tl!("Capture clock"))),
        current_text_value: Some(clock_text.clone()),
        value: Some(elapsed),
        ..egui::WidgetInfo::new(egui::Role::Timer)
    });
    let status_text = if rec.awaiting_retry { crate::tl!("Retained") } else { status_label(rec.status) };
    painter.text(egui::pos2(row2.min.x + 2.0, row2.max.y - 4.0), egui::Align2::LEFT_BOTTOM, status_text, theme::font(10.0), FG);
    // The show never draws the editor's status bar, so a microphone that stopped mid-take and a
    // notes script that could not be saved say why here: the switch alone only reads unavailable
    // and the Record toolbar otherwise shows only microphone errors. Keep the visible and
    // accessible error text high contrast and announce each new failure once.
    let notes_error = super::notes::error(rec).map(str::to_string);
    if let Some(e) = &show.mic_error {
        painter.text(
            egui::pos2(row2.min.x + 2.0, row2.min.y + 1.0),
            egui::Align2::LEFT_TOP,
            format!("{}: {e}", tl!("Microphone")),
            theme::font(10.0),
            FG,
        );
    }
    if let Some(e) = &notes_error {
        // A second line: both failures can be present, and neither may hide behind the other.
        painter.text(
            egui::pos2(row2.min.x + 130.0, row2.min.y + 13.0),
            egui::Align2::LEFT_TOP,
            format!("{}: {e}", tl!("Notes")),
            theme::font(10.0),
            FG,
        );
    }
    let status_rect = Rect::from_min_size(row2.min, vec2(120.0, row_h));
    let status_resp = ui.interact(status_rect, ui.scope_id().with("record_capture_status"), egui::Sense::hover());
    let mut status_accessible = format!("{}: {status_text}", tl!("Recording status"));
    if let Some(error) = &show.mic_error {
        status_accessible.push_str(&format!(". {}: {error}", tl!("Microphone")));
    }
    if let Some(error) = &notes_error {
        status_accessible.push_str(&format!(". {}: {error}", tl!("Notes")));
    }
    status_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status_accessible.clone()));
    if let Some(error) = &show.mic_error {
        let error_accessible = format!("{}: {error}", tl!("Microphone"));
        let error_rect = Rect::from_min_size(row2.min, vec2(320.0, row_h * 0.5));
        let error_resp = ui.interact(error_rect, ui.scope_id().with("record_mic_error"), egui::Sense::hover());
        error_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Alert, true, error_accessible.clone()));
    }
    if let Some(error) = &notes_error {
        let error_accessible = format!("{}: {error}", tl!("Notes"));
        let error_rect = Rect::from_min_size(row2.min, vec2(320.0, row_h * 0.5));
        let error_resp = ui.interact(error_rect, ui.scope_id().with("record_notes_error"), egui::Sense::hover());
        error_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Alert, true, error_accessible.clone()));
    }
    if rec.announced_status != Some(rec.status) {
        let first = rec.announced_status.is_none();
        rec.announced_status = Some(rec.status);
        if !first {
            craft::ui::runtime::access::announce(
                ui.ctx(),
                format!("{} {}", tl!("Recording status"), status_text),
                craft::ui::contract::Politeness::Polite,
            );
        }
    }
    if let Some(error) = &show.mic_error {
        if !show.mic_tried {
            // A new attempt starts: the failure it reports must be announced even when the message
            // matches the previous attempt's, and the previous error must not be repeated now.
            rec.announced_mic_error = None;
        } else if rec.announced_mic_error.as_deref() != Some(error.as_str()) {
            craft::ui::runtime::access::announce(ui.ctx(), format!("{}: {error}", tl!("Microphone")), craft::ui::contract::Politeness::Polite);
            rec.announced_mic_error = Some(error.clone());
        }
    } else {
        rec.announced_mic_error = None;
    }
    if let Some(error) = &notes_error {
        if rec.announced_notes_error.as_deref() != Some(error.as_str()) {
            craft::ui::runtime::access::announce(ui.ctx(), format!("{}: {error}", tl!("Notes")), craft::ui::contract::Politeness::Polite);
            rec.announced_notes_error = Some(error.clone());
        }
    } else {
        rec.announced_notes_error = None;
    }

    if let Some(verdict) = edit::confirm(ui, rec, now)
        && verdict == edit::Verdict::End
    {
        end_and_close(show, rec, now);
        out.close = true;
    }
    out
}

/// Handle Edit/Escape. Returns whether the view can close now; otherwise it raises the
/// confirmation for a running or paused take.
fn close_now(show: &mut Show, rec: &mut RecordView, now: f64) -> bool {
    match edit::intent(rec) {
        edit::Closing::Now => {
            end_and_close(show, rec, now);
            true
        }
        edit::Closing::Confirm => {
            rec.close_confirm = true;
            false
        }
    }
}

/// Stop the take (freezing the clock) and hand the save decision back to the show: only a take
/// that actually captured something is kept.
fn end_and_close(show: &mut Show, rec: &mut RecordView, now: f64) {
    rec.stop(show, now);
    rec.close_confirm = false;
    show.record = rec.captured;
}

fn status_label(status: RecordStatus) -> &'static str {
    match status {
        RecordStatus::Idle => tl!("Ready"),
        RecordStatus::Recording => tl!("Recording"),
        RecordStatus::Paused => tl!("Paused"),
    }
}

fn button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(enabled, egui::Button::new(RichText::new(label).size(13.0)).frame(false))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn plain() -> egui::Modifiers {
        egui::Modifiers::NONE
    }

    fn command() -> egui::Modifiers {
        egui::Modifiers { command: true, ..egui::Modifiers::NONE }
    }

    fn command_shift() -> egui::Modifiers {
        egui::Modifiers { command: true, shift: true, ..egui::Modifiers::NONE }
    }

    fn show() -> Show {
        let session = deckcraft_engine::Session::with_new();
        let doc = session.active().unwrap().doc.clone();
        Show::new(&doc, 0, false, false)
    }

    /// A focused button does not stop the Record shortcuts; the notes editor does.
    #[test]
    fn a_focused_button_keeps_the_record_shortcuts() {
        let ctx = egui::Context::default();
        let rec = RecordView::default();
        let button = egui::Id::unique("a-record-button");
        ctx.memory_mut(|m| m.request_focus(button));
        assert!(reads_shortcuts(&rec, &ctx), "a focused button is not the script");
        // The script editor's id, reached through the module that owns it.
        let editor = super::super::notes::editor_id_for_tests();
        ctx.memory_mut(|m| m.request_focus(editor));
        assert!(!reads_shortcuts(&rec, &ctx), "the script editor owns the keyboard");
        ctx.memory_mut(|m| m.surrender_focus(editor));
        let confirming = RecordView { close_confirm: true, ..Default::default() };
        assert!(!reads_shortcuts(&confirming, &ctx), "the confirmation owns the keyboard");
    }

    /// Ctrl/⌘R is the only Record shortcut; plain R stays with the show's timer reset.
    #[test]
    fn record_shortcuts_do_not_shadow_the_show_keys() {
        assert_eq!(shortcut(egui::Key::R, command(), RecordStatus::Idle), Some(Shortcut::Record));
        assert_eq!(shortcut(egui::Key::R, plain(), RecordStatus::Idle), None);
        assert_eq!(shortcut(egui::Key::P, command_shift(), RecordStatus::Recording), Some(Shortcut::Pause));
        assert_eq!(shortcut(egui::Key::P, command_shift(), RecordStatus::Idle), None, "nothing to pause");
        assert_eq!(shortcut(egui::Key::P, command(), RecordStatus::Recording), None, "Ctrl+P is the show's pen");
        assert_eq!(shortcut(egui::Key::Z, command(), RecordStatus::Idle), Some(Shortcut::UndoReset));
        assert_eq!(shortcut(egui::Key::Z, plain(), RecordStatus::Idle), None, "plain Z is the show's zoom");
        assert_eq!(shortcut(egui::Key::E, command(), RecordStatus::Idle), Some(Shortcut::Export));
        assert_eq!(shortcut(egui::Key::Escape, plain(), RecordStatus::Recording), Some(Shortcut::Close));
        assert_eq!(shortcut(egui::Key::Escape, command(), RecordStatus::Recording), None);
        assert_eq!(shortcut(egui::Key::Space, plain(), RecordStatus::Recording), None);
    }

    /// Edit/Escape closes at once when idle, and raises the confirmation while a take runs.
    #[test]
    fn close_asks_first_only_for_a_running_take() {
        let mut idle = show();
        let mut rec = RecordView::default();
        assert!(close_now(&mut idle, &mut rec, 1.0));
        assert!(!rec.captured, "an idle view never claims a recording");

        let mut show = show();
        let mut rec = RecordView::default();
        rec.start(&mut show, 0.0);
        assert!(!close_now(&mut show, &mut rec, 2.0), "a running take asks first");
        assert!(rec.close_confirm);
        assert_eq!(rec.status, RecordStatus::Recording);
    }

    /// Ending from the confirmation stops the clock and closes; the take is marked captured.
    #[test]
    fn ending_a_confirmed_take_stops_and_closes() {
        let mut show = show();
        let mut rec = RecordView::default();
        rec.start(&mut show, 0.0);
        rec.close_confirm = true;
        end_and_close(&mut show, &mut rec, 5.0);
        assert_eq!(rec.status, RecordStatus::Idle);
        assert!(!rec.close_confirm);
        assert!(rec.captured);
        assert!(show.record, "a captured take is handed to the save path");
    }

    #[test]
    fn the_record_shell_owns_escape_while_a_take_or_its_confirmation_is_live() {
        let mut show = show();
        let ctx = egui::Context::default();
        show.record = true;
        assert!(!crate::show::ui::record_owns_escape(&show, &ctx), "an idle Record view closes at once");
        show.record_view.status = RecordStatus::Recording;
        assert!(crate::show::ui::record_owns_escape(&show, &ctx), "a running take asks before closing");
        show.record_view.status = RecordStatus::Paused;
        assert!(crate::show::ui::record_owns_escape(&show, &ctx), "a paused take asks before closing");
        show.record_view.status = RecordStatus::Idle;
        show.record_view.close_confirm = true;
        assert!(crate::show::ui::record_owns_escape(&show, &ctx), "Escape keeps an open confirmation");
    }
}
