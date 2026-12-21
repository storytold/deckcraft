//! Camera Format ▸ Camera Background: the four modes and the model panel.
//!
//! The mode is a document edit (`cameo.background`, undoable and saved); segmentation needs the
//! user-installed `birefnet-lite-512` model. Without it every mode but Normal is disabled and the
//! panel names what is missing, its licence, size, hash and source. The web build has no native
//! backend, so the same panel says the desktop app is needed.
//!
//! Live capture is issue #1837: this tab sets and saves the background, and the pipeline behind it
//! is exercised by `cameo.backgroundPreview` (control channel and `deckcraft-cli
//! camera-background`) until the capture seam lands.

use std::path::Path;

use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::contract::{Bind, Props as _, Show as _, TooltipSpec};
use craft::ui::runtime::commands;
use deckcraft_matte::service::ModelState;
use deckcraft_model::CameraBackgroundMode;
use egui::Ui;
use serde_json::{Value, json};

use super::super::{Icon, SlideApp};
use super::cameo_ids;
use crate::FileTarget;
use crate::app::FileOperation;
use crate::app::files::CameraPick;

pub(super) fn background_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("cameo.background", "Background", Icon::Cameo.id().into()), |ui| {
        // The panel is the only place the model directory can change under a running app (the user
        // copies the file in). Re-read it when the tab opens and then at most once every few seconds:
        // `refresh()` probes every model root, and the ribbon redraws at animation speed.
        let now = ui.input(|i| i.time);
        let due = app.camera_background_checked.is_none_or(|t| now - t >= MODEL_PROBE_SECONDS);
        if due {
            app.camera_background_checked = Some(now);
            if let Some(matte) = app.matte.as_mut() {
                matte.refresh();
            }
        }
        let state = app.matte.as_mut().map(|m| m.state());
        let ready = state.as_ref().is_some_and(|s| s.is_ready());
        let generation = app.matte.as_ref().map(|m| m.generation());
        // The session loads the model by itself for `cameo.backgroundPreview` and
        // `cameo.background.state`; a model installed, removed or repaired since then must be
        // retried. Synchronize on a real readiness/generation change, not on every `Ready` draw:
        // an unusable but expected-size model stays `Ready` while its loader failure is cached.
        if app.camera_background_ready != Some(ready) || app.camera_background_generation != generation {
            let generation_changed = app.camera_background_generation != generation;
            app.camera_background_ready = Some(ready);
            app.camera_background_generation = generation;
            // A replacement file keeps `Ready` but invalidates the loaded worker: drop the
            // segmenter so the next preview validates the new bytes instead of reusing the old
            // model's cached matte.
            if generation_changed {
                app.session.clear_segmenter();
            }
            app.session.sync_segmenter(ready);
        }
        let can_edit = commands::resolve(ui.ctx(), "cameo.background").enabled;
        let current = current_mode(app);
        for (mode, icon) in [
            (CameraBackgroundMode::Normal, Icon::Cameo),
            (CameraBackgroundMode::Removed, Icon::Eraser),
            (CameraBackgroundMode::Blur, Icon::Video),
            (CameraBackgroundMode::Custom, Icon::Picture),
        ] {
            let gate = mode_gate(can_edit, state.as_ref(), mode);
            let mut button = ToggleButton::new(mode.label(), Bind::given(current == Some(mode)))
                .icon(icon.id())
                .arrangement(Arrangement::Inline)
                .enabled(gate.is_ok());
            if let Err(reason) = &gate {
                button = button.tooltip(TooltipSpec::new(reason.clone()));
            }
            let output = button.show(ui);
            if output.clicks > 0 {
                if mode == CameraBackgroundMode::Custom {
                    // A Custom background needs a replacement: ask for it first and send the mode
                    // and the picture as one edit, so the document never holds a Custom
                    // background with nothing behind it.
                    choose_replacement(app);
                } else {
                    let ids = cameo_ids(app);
                    let p = if ids.is_empty() { json!({"mode": mode.as_str()}) } else { json!({"mode": mode.as_str(), "ids": ids}) };
                    let _ = app.run("cameo.background", p);
                }
            }
        }
        // The replacement picker needs the same model gate as the Custom mode button: a picture with
        // no segmentation would only be stored, never shown.
        if current == Some(CameraBackgroundMode::Custom) {
            let gate = mode_gate(can_edit, state.as_ref(), CameraBackgroundMode::Custom);
            let picker = app.host.files().can_pick();
            let mut button = Button::new("Choose Replacement Image…").enabled(gate.is_ok() && picker);
            if let Err(reason) = &gate {
                button = button.tooltip(TooltipSpec::new(reason.clone()));
            } else if !picker {
                button = button.tooltip(TooltipSpec::new(NO_PICKER.to_owned()));
            }
            if button.show(ui).clicked() {
                choose_replacement(app);
            }
        }
    });
    row.group(RibbonGroup::new("cameo.background.model", "Model", Icon::Folder.id().into()), |ui| {
        let state = app.matte.as_mut().map(|m| m.state());
        let job_error = app.matte.as_ref().and_then(|m| m.job_error());
        model_panel(app, ui, state, job_error);
    });
}

/// How often the panel re-probes the model directory while it is open, in egui's seconds.
const MODEL_PROBE_SECONDS: f64 = 5.0;
/// The status line when the host has no file picker: a disabled button alone would not say why.
const NO_PICKER: &str = "This build cannot pick files: the host has no file picker";

/// Whether a mode button can be pressed, and the sentence to show when it cannot. Pure, so the
/// gating is testable without a frame: every mode against every model state.
pub(super) fn mode_gate(can_edit: bool, state: Option<&ModelState>, mode: CameraBackgroundMode) -> Result<(), String> {
    if !can_edit {
        return Err("Select a Cameo".into());
    }
    if mode == CameraBackgroundMode::Normal {
        return Ok(());
    }
    match state {
        Some(state) if state.is_ready() => Ok(()),
        Some(other) => Err(format!("{} — the background modes need the model", other.message())),
        None => Err("Camera backgrounds need the desktop app and its segmentation model".into()),
    }
}

/// Ask the host for a PNG/JPEG to send inline with the mode. The answer comes back through the
/// file service: [`SlideApp::camera_replacement_pick`] checks its size and header before it is
/// base64-encoded and sends it, so the picture and the mode are one undo step.
fn choose_replacement(app: &mut SlideApp) {
    if !app.host.files().can_pick() {
        app.set_status(NO_PICKER.to_string());
        return;
    }
    let ids = cameo_ids(app);
    let params = if ids.is_empty() { json!({"mode": "custom"}) } else { json!({"mode": "custom", "ids": ids}) };
    app.queue_file_pick("picture", FileOperation::Camera(CameraPick::Replacement { params }));
}

impl SlideApp {
    /// The model pick answered with its path: start the install. The copy and the hash run on
    /// the service's own job — never on this thread — and [`ModelState::Installing`] stays on
    /// screen until it finishes as Ready or Failed. A browser answer carries bytes with no path
    /// to install from, and the panel only offers the pick where the desktop service exists.
    pub(crate) fn camera_model_pick(&mut self, path: Option<&str>) {
        let Some(path) = path else {
            self.set_status("This build cannot install a model: the host returned no file path".to_string());
            return;
        };
        match self.matte.as_mut().map(|m| m.install(path)) {
            Some(Ok(())) => {
                self.camera_background_checked = None;
                self.set_status("Installing the model…".to_string());
            }
            Some(Err(e)) => self.set_status(format!("Cannot install the model: {e}")),
            None => {}
        }
    }

    /// The replacement pick answered: bound it, check its header, and send it inline with the
    /// captured mode to the presentation and slide captured when the picker opened (`target`), so
    /// a later document switch cannot apply it to another deck's shape with the same id. A file
    /// over the engine's limit is refused with the same sentence the command would give, before
    /// it is read or base64-encoded.
    pub(crate) fn camera_replacement_pick(&mut self, target: FileTarget, params: &Value, name: &str, path: Option<&Path>, supplied: Option<&[u8]>) {
        let limit = deckcraft_engine::cmd::cameo_background::MAX_INLINE_IMAGE_BYTES as u64;
        if let Some(path) = path {
            // The metadata check is the cheap bound: a 500 MB file is refused before it is read
            // into memory, and the length is checked again after the read in case it grew.
            if let Ok(meta) = std::fs::metadata(path)
                && meta.len() > limit
            {
                self.set_status(format!("Cannot use {name}: the picture is larger than {} MB", limit / (1024 * 1024)));
                return;
            }
            match self.host.files().read(path) {
                Ok(bytes) => self.camera_replacement_send(target, params, name, limit, &bytes),
                Err(e) => self.set_status(format!("Cannot read {name}: {e}")),
            }
            return;
        }
        if let Some(bytes) = supplied {
            self.camera_replacement_send(target, params, name, limit, bytes);
        }
    }

    fn camera_replacement_send(&mut self, target: FileTarget, params: &Value, name: &str, limit: u64, bytes: &[u8]) {
        if bytes.len() as u64 > limit {
            self.set_status(format!("Cannot use {name}: the picture is larger than {} MB", limit / (1024 * 1024)));
            return;
        }
        let png = bytes.starts_with(&[0x89, b'P', b'N', b'G']);
        let jpeg = bytes.starts_with(&[0xFF, 0xD8]);
        if !png && !jpeg {
            self.set_status(format!("Cannot use {name}: choose a PNG or JPEG picture"));
            return;
        }
        let mut p = params.clone();
        p["imageData"] = json!(deckcraft_engine::cmd::base64_encode(bytes));
        if let Err(e) = self.execute_on_target(&target, name, "cameo.background", &p) {
            self.set_status(e);
        }
        self.camera_background_checked = None;
    }
}

/// The mode every selected Cameo shares, or `None` when the selection mixes modes (or holds no
/// Cameo). A single on-state for a mixed selection would claim one Cameo's mode is the others'.
fn current_mode(app: &SlideApp) -> Option<CameraBackgroundMode> {
    let state = app.session.active()?;
    let mut shared: Option<CameraBackgroundMode> = None;
    let mut cameos = 0usize;
    for shape in state.selected_shapes().iter().filter(|sh| sh.is_cameo()) {
        cameos += 1;
        let mode = shape.cameo.as_ref().and_then(|c| c.background.as_ref()).map(|b| b.mode).unwrap_or_default();
        match shared {
            None => shared = Some(mode),
            Some(seen) if seen != mode => return None,
            Some(_) => {}
        }
    }
    (cameos > 0).then_some(shared).flatten()
}

fn model_panel(app: &mut SlideApp, ui: &mut Ui, state: Option<ModelState>, job_error: Option<String>) {
    let Some(state) = state else {
        ui.label("Camera backgrounds need the desktop app: this build has no segmentation model.");
        return;
    };
    match &state {
        ModelState::Ready { bytes, .. } => {
            let timings = app.matte.as_ref().map(|m| m.timings()).unwrap_or_default();
            ui.label(format!("Background model ready ({:.1} MB)", *bytes as f64 / 1_000_000.0));
            if let Some(error) = job_error.as_deref() {
                ui.label(format!("The last model update failed: {error}"));
            }
            if timings.runs > 0 {
                ui.label(format!("Last matte {} ms; {} reused frames", timings.last_ms, timings.reused));
            }
            // The service can be Ready while the engine rejects the same file; keep the repair
            // actions reachable instead of forcing a file change outside the panel.
            import_button(app, ui);
            download_button(app, ui, deckcraft_matte::manifest::MODEL_BYTES);
        }
        ModelState::Downloading { received, total } => {
            let fraction = if *total == 0 { 0.0 } else { *received as f32 / *total as f32 };
            ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).text(state.message()));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            // A trickling transfer can be stopped; the thread fails on its next read and removes
            // its partial file, and the panel offers the download again.
            if ui.button("Cancel Download").clicked() {
                if let Some(matte) = app.matte.as_mut() {
                    matte.cancel_download();
                }
                app.camera_background_checked = None;
                app.set_status("Download cancelled".to_string());
            }
        }
        ModelState::Installing => {
            ui.label(state.message());
            // The copy and hash run on the install job's thread; repaint so the panel sees the
            // Ready or Failed answer as soon as it lands.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        ModelState::Missing { root, url, bytes, sha256, license } => {
            ui.label("Background model not installed. Camera background removal needs it.");
            ui.collapsing("Model details", |ui| {
                // Constrained and wrapping: a bare label for a 64-character hash and a long URL
                // widened the ribbon, and an unexpectedly wide path could not be copied.
                ui.set_max_width(ui.available_width().min(360.0));
                wrapping_value(ui, &format!("Licence: {license}"));
                wrapping_value(ui, &format!("Size: {:.1} MB", *bytes as f64 / 1_000_000.0));
                wrapping_value(ui, &format!("SHA-256: {sha256}"));
                wrapping_value(ui, &format!("Source: {url}"));
                wrapping_value(ui, &format!("Install directory: {root}"));
            });
            download_button(app, ui, *bytes);
            import_button(app, ui);
        }
        ModelState::Failed { detail } => {
            ui.label(format!("Background model unusable: {detail}"));
            // A failed download leaves no file, and `start_download` accepts a retry (the thread is
            // gone by then), so the same button belongs here; so does a corrupt install, which
            // `download_to` replaces after verifying the new file.
            download_button(app, ui, deckcraft_matte::manifest::MODEL_BYTES);
            import_button(app, ui);
        }
    }
    ui.label(
        "Live camera preview shows the raw camera and does not apply background modes yet (#1837); \
         the offscreen preview composites them, and backgrounds are saved and round-trip now.",
    );
}

/// A wrapping, selectable value: the hash, URL and directory can be read and copied, and a long
/// one does not widen the ribbon.
fn wrapping_value(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).monospace()).wrap().selectable(true));
}

/// The consented download, offered wherever there is no usable model: missing, or present but
/// unusable (a failed download, a corrupt install).
fn download_button(app: &mut SlideApp, ui: &mut Ui, bytes: u64) {
    let tip = format!("Downloads {:.1} MB after this click; nothing is fetched at startup", bytes as f64 / 1_000_000.0);
    let download = Button::new("Download Model…").tooltip(TooltipSpec::new(tip)).show(ui);
    if download.clicked() {
        match app.matte.as_mut().map(|m| m.start_download()) {
            Some(Ok(())) => {
                app.camera_background_checked = None;
                app.set_status("Downloading the background model…");
            }
            Some(Err(e)) => app.set_status(e),
            None => {}
        }
    }
}

fn import_button(app: &mut SlideApp, ui: &mut Ui) {
    let picker = app.host.files().can_pick();
    let mut button = Button::new("Import Model…").enabled(picker);
    if !picker {
        button = button.tooltip(TooltipSpec::new(NO_PICKER.to_owned()));
    }
    if button.show(ui).clicked() {
        app.queue_file_pick("model", FileOperation::Camera(CameraPick::Model));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states() -> Vec<(&'static str, Option<ModelState>)> {
        vec![
            ("no host", None),
            ("ready", Some(ModelState::Ready { path: "model.onnx".into(), root: std::path::PathBuf::new(), bytes: 1 })),
            (
                "missing",
                Some(ModelState::Missing {
                    root: "models".into(),
                    url: "https://example.invalid/model.onnx".into(),
                    bytes: 1,
                    sha256: "0".repeat(64),
                    license: "MIT".into(),
                }),
            ),
            ("downloading", Some(ModelState::Downloading { received: 1, total: 2 })),
            ("installing", Some(ModelState::Installing)),
            ("failed", Some(ModelState::Failed { detail: "hash mismatch".into() })),
        ]
    }

    /// Every mode against every model state: Normal needs no model, the other three need a ready
    /// one, and nothing is enabled without an editable selection.
    #[test]
    fn the_mode_gate_covers_every_mode_and_state() {
        for (label, state) in states() {
            for mode in [CameraBackgroundMode::Normal, CameraBackgroundMode::Removed, CameraBackgroundMode::Blur, CameraBackgroundMode::Custom] {
                let gate = mode_gate(true, state.as_ref(), mode);
                let ready = state.as_ref().is_some_and(ModelState::is_ready);
                if mode == CameraBackgroundMode::Normal || ready {
                    assert!(gate.is_ok(), "{label}/{mode:?} should be usable: {gate:?}");
                } else {
                    let reason = gate.expect_err(&format!("{label}/{mode:?} needs the model"));
                    assert!(reason.contains("model") || reason.contains("desktop"), "{label}/{mode:?}: {reason}");
                }
                if let Some(state) = state.as_ref()
                    && !state.is_ready()
                {
                    assert!(mode_gate(false, Some(state), mode).is_err(), "{label}/{mode:?} without an editable selection");
                }
            }
        }
    }

    #[test]
    fn the_gate_names_the_missing_model() {
        let missing = ModelState::Missing { root: "models".into(), url: String::new(), bytes: 1, sha256: String::new(), license: "MIT".into() };
        let reason = mode_gate(true, Some(&missing), CameraBackgroundMode::Blur).expect_err("needs the model");
        assert!(reason.contains("need the model"), "{reason}");
        let reason = mode_gate(true, None, CameraBackgroundMode::Blur).expect_err("needs the desktop app");
        assert!(reason.contains("desktop app"), "{reason}");
        assert!(mode_gate(true, None, CameraBackgroundMode::Normal).is_ok(), "Normal never needs a model");
    }
}
