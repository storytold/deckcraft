//! Device controls for the Record view. A section agent owns this file; the shell only provides
//! the slots and the state it reads each frame.
//!
//! Nothing here invents a device: with no backend the state stays [`DeviceStatus::Unavailable`]
//! and the button reports why it cannot change anything.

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
        self.status == DeviceStatus::On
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
pub(super) fn connect(rec: &mut RecordView, services: &crate::Services, camera_available: bool) {
    let mic = &mut rec.devices.mic;
    if services.mic.is_none() {
        mic.status = DeviceStatus::Unavailable;
    } else if mic.status == DeviceStatus::Unavailable && !mic.failed {
        mic.status = DeviceStatus::On;
    }
    let camera = &mut rec.devices.camera;
    if !camera_available {
        camera.status = DeviceStatus::Unavailable;
    } else if camera.status == DeviceStatus::Unavailable && !camera.failed {
        camera.status = DeviceStatus::Off;
    }
}

pub(super) fn camera_button(ui: &mut Ui, rec: &mut RecordView, _now: f64) -> bool {
    // The Record view paints a placeholder bubble, not camera frames: keep the control disabled
    // and say why instead of reporting a capture that never starts.
    toggle(ui, &mut rec.devices.camera, "Camera", false, Some("Camera capture in the Record view is not available yet"))
}

pub(super) fn mic_button(ui: &mut Ui, rec: &mut RecordView, _now: f64, allow_on: bool) -> bool {
    toggle(ui, &mut rec.devices.mic, "Microphone", allow_on, None)
}

pub(super) fn screen_button(ui: &mut Ui, rec: &mut RecordView, _now: f64) -> bool {
    toggle(ui, &mut rec.devices.screen, "Screen recording", true, None)
}

/// One status-capable toggle. Returns whether the requested state changed; an unavailable,
/// denied or busy device never flips to a fake "on".
fn toggle(ui: &mut Ui, state: &mut DeviceState, name: &str, allow_on: bool, blocked: Option<&str>) -> bool {
    let name = crate::tl!(name);
    let label = match state.status {
        DeviceStatus::On => crate::i18n::fmt(crate::tl!("{name} on"), &[("name", name)]),
        DeviceStatus::Off => crate::i18n::fmt(crate::tl!("{name} off"), &[("name", name)]),
        DeviceStatus::Unavailable => crate::i18n::fmt(crate::tl!("{name} — unavailable"), &[("name", name)]),
    };
    let color = if state.status == DeviceStatus::On { Color32::from_rgb(120, 200, 140) } else { Color32::from_gray(200) };
    // A refused device is still clickable: the click asks it to open again. A control whose
    // integration is not wired yet stays disabled and explains the limitation.
    let usable = (state.can_toggle() || state.failed) && blocked.is_none();
    let resp = ui.add_enabled(usable, egui::Button::new(RichText::new(label.clone()).size(12.0).color(color)).frame(false));
    // The enabled flag is `usable`, not the on/off state: an Off or refused device is still a
    // working control, and the state itself rides along as `selected`. The accessible name is
    // the visible label ("Microphone on") so screen readers announce what the user sees.
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, usable, state.is_on(), label.clone()));
    let detail = blocked.map(|text| crate::tl!(text)).unwrap_or(match state.status {
        DeviceStatus::Unavailable if state.failed => crate::tl!("The device could not be opened"),
        DeviceStatus::Unavailable => crate::tl!("No device found"),
        DeviceStatus::On | DeviceStatus::Off => crate::tl!("Device is available"),
    });
    // A disabled control shows no tooltip from `on_hover_text`, so the explanation of a blocked
    // or missing device rides along as the disabled hover text instead.
    let resp = if usable { resp.on_hover_text(detail) } else { resp.on_disabled_hover_text(detail) };
    if resp.clicked() {
        if !allow_on {
            return false;
        }
        state.failed = false;
        state.status = if state.status == DeviceStatus::On { DeviceStatus::Off } else { DeviceStatus::On };
        return true;
    }
    false
}
