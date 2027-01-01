//! Device controls for the Record view. A section agent owns this file; the shell only provides
//! the slots and the state it reads each frame.
//!
//! Nothing here invents a device: with no backend the state stays [`DeviceStatus::Unavailable`]
//! and the button reports why it cannot change anything.

use deckcraft_engine::screen::ScreenState;
use egui::{Color32, RichText, Ui};

use super::RecordView;

/// What a device control knows about its backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::show) enum DeviceStatus {
    /// No backend or no device was found.
    #[default]
    Unavailable,
    /// A device is present and switched off.
    Off,
    /// A device is present and its capture is held.
    Paused,
    /// A device is present and capturing.
    On,
}

/// One selectable device and its current state.
#[derive(Clone, Debug, Default)]
pub(in crate::show) struct DeviceState {
    pub status: DeviceStatus,
    /// The device was asked to open and refused (no device, denied permission): the control says
    /// so until the user asks again, instead of claiming a capture that is not happening.
    pub failed: bool,
}

impl DeviceState {
    pub(in crate::show) fn is_on(&self) -> bool {
        matches!(self.status, DeviceStatus::On | DeviceStatus::Paused)
    }

    pub(super) fn can_toggle(&self) -> bool {
        matches!(self.status, DeviceStatus::Off | DeviceStatus::On)
    }
}

/// Camera, microphone and screen capture as the shell sees them.
#[derive(Clone, Debug, Default)]
pub(in crate::show) struct Devices {
    pub camera: DeviceState,
    pub mic: DeviceState,
    pub screen: DeviceState,
}

/// Attach the presentation services' device hosts to the shell once per frame. The microphone
/// follows the capture service — absent, the control reads unavailable; present, it starts on,
/// as PowerPoint's narration capture does — and the take honours the user's toggle.
pub(super) fn connect(rec: &mut RecordView, services: &crate::Services, screen: &ScreenState) {
    let mic = &mut rec.devices.mic;
    if services.mic.is_none() {
        mic.status = DeviceStatus::Unavailable;
    } else if mic.status == DeviceStatus::Unavailable && !mic.failed {
        mic.status = DeviceStatus::On;
    }
    connect_screen(rec, screen);
}

/// Read the session's actual screen capture: host presence is only availability, while the
/// displayed label follows the active take (including its pause state).
pub(super) fn connect_screen(rec: &mut RecordView, screen: &ScreenState) {
    let shown = &mut rec.devices.screen;
    if !screen.host_installed() {
        shown.status = DeviceStatus::Unavailable;
    } else if screen.is_finishing() || screen.is_recording() {
        shown.status = if screen.is_paused() { DeviceStatus::Paused } else { DeviceStatus::On };
    } else {
        shown.status = DeviceStatus::Off;
    }
}

fn state_label(state: &DeviceState, name: &str) -> String {
    let key = match state.status {
        DeviceStatus::On => "{name} on",
        DeviceStatus::Paused => "{name} paused",
        DeviceStatus::Off => "{name} off",
        DeviceStatus::Unavailable => "{name} — unavailable",
    };
    crate::i18n::fmt(crate::tl!(key), &[("name", name)])
}

fn status_color(status: DeviceStatus) -> Color32 {
    match status {
        DeviceStatus::On => Color32::from_rgb(120, 200, 140),
        DeviceStatus::Paused => Color32::from_rgb(230, 190, 120),
        DeviceStatus::Off | DeviceStatus::Unavailable => Color32::from_gray(200),
    }
}

fn state_detail(state: &DeviceState) -> &'static str {
    match state.status {
        DeviceStatus::Unavailable if state.failed => crate::tl!("The device could not be opened"),
        DeviceStatus::Unavailable => crate::tl!("No device found"),
        DeviceStatus::Paused => crate::tl!("Capture is paused"),
        DeviceStatus::On | DeviceStatus::Off => crate::tl!("Device is available"),
    }
}

pub(super) fn camera_button(ui: &mut Ui, rec: &mut RecordView, _now: f64) -> bool {
    toggle(ui, &mut rec.devices.camera, crate::tl!("Camera"), true)
}

pub(super) fn mic_button(ui: &mut Ui, rec: &mut RecordView, _now: f64, allowed: bool) -> bool {
    toggle(ui, &mut rec.devices.mic, crate::tl!("Microphone"), allowed)
}

/// The screen button reports the session's capture state; a click opens the picker/control
/// window, so the displayed state is never toggled locally.
pub(super) fn screen_button(ui: &mut Ui, rec: &mut RecordView, _now: f64) -> bool {
    let state = &rec.devices.screen;
    let name = crate::tl!("Screen recording");
    let label = state_label(state, name);
    let usable = state.status != DeviceStatus::Unavailable || state.failed;
    let resp = ui.add_enabled(usable, egui::Button::new(RichText::new(label).size(12.0).color(status_color(state.status))).frame(false));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, usable, state.is_on(), name));
    resp.on_hover_text(state_detail(state)).clicked()
}

/// One status-capable toggle. Returns whether the requested state changed; an unavailable,
/// denied or busy device never flips to a fake "on". A toggle a caller may not change (an
/// automation click on the microphone) leaves the state untouched and reports no change.
fn toggle(ui: &mut Ui, state: &mut DeviceState, name: &str, allowed: bool) -> bool {
    let label = state_label(state, name);
    // A refused device is still clickable: the click asks it to open again.
    let usable = state.can_toggle() || state.failed;
    let resp = ui.add_enabled(usable, egui::Button::new(RichText::new(label).size(12.0).color(status_color(state.status))).frame(false));
    // The enabled flag is `usable`, not the on/off state: an Off or refused device is still a
    // working control, and the state itself rides along as `selected`. The accessible name is the
    // device itself, so the control keeps its name while the label shows the state.
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, usable, state.is_on(), name));
    let resp = resp.on_hover_text(state_detail(state));
    if resp.clicked() && allowed {
        state.failed = false;
        state.status = if state.status == DeviceStatus::On { DeviceStatus::Off } else { DeviceStatus::On };
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use deckcraft_screen::{CaptureOptions, CaptureStatus, RecorderConfig, ScreenError, ScreenFrame, ScreenIn};

    struct Fake;
    impl ScreenIn for Fake {
        fn status(&mut self) -> CaptureStatus {
            CaptureStatus::Ready
        }
        fn targets(&mut self) -> Result<Vec<deckcraft_screen::CaptureTarget>, ScreenError> {
            Ok(vec![])
        }
        fn start(&mut self, _o: &CaptureOptions) -> Result<(), ScreenError> {
            Ok(())
        }
        fn frame(&mut self) -> Result<Option<ScreenFrame>, ScreenError> {
            Ok(None)
        }
        fn stop(&mut self) {}
    }

    /// The screen control reads the session's capture state, including pause, rather than only
    /// host availability.
    #[test]
    fn the_screen_label_follows_the_active_capture_and_its_pause() {
        let mut screen = deckcraft_engine::screen::ScreenState::default();
        let mut rec = RecordView::default();
        connect_screen(&mut rec, &screen);
        assert_eq!(rec.devices.screen.status, DeviceStatus::Unavailable);
        screen.set_host(Some(Box::new(Fake)));
        connect_screen(&mut rec, &screen);
        assert_eq!(rec.devices.screen.status, DeviceStatus::Off);
        screen.start(CaptureOptions::default(), RecorderConfig::new(30)).expect("start");
        connect_screen(&mut rec, &screen);
        assert_eq!(rec.devices.screen.status, DeviceStatus::On);
        screen.pause().expect("pause");
        connect_screen(&mut rec, &screen);
        assert_eq!(rec.devices.screen.status, DeviceStatus::Paused);
        screen.resume().expect("resume");
        connect_screen(&mut rec, &screen);
        assert_eq!(rec.devices.screen.status, DeviceStatus::On);
        assert!(screen.cancel());
        connect_screen(&mut rec, &screen);
        assert_eq!(rec.devices.screen.status, DeviceStatus::Off);
    }
}
