//! Subtitle Settings: spoken and subtitle language, microphone, position, text size, and the
//! Whisper model (source, size, licence, hashes, download and manual import).

use crate::SlideApp;
use crate::theme;
use craft::host::{PickRequest, Picked};
use deckcraft_asr::caption::{MAX_FONT_PT, MAX_LINES_CAP, MIN_FONT_PT};
use deckcraft_asr::settings::{AUTO_LANGUAGE, SPOKEN_LANGUAGES, SUBTITLE_LANGUAGES};
use deckcraft_asr::{Accelerator, ModelState, Position, SubtitleSettings};
use deckcraft_engine::file_access;
use serde_json::{Value, json};

/// The languages menu label for a tag; an unknown tag shows as itself.
fn language_label(list: &[(&str, &str)], tag: &str) -> String {
    list.iter().find(|(t, _)| *t == tag).map(|(_, l)| (*l).to_string()).unwrap_or_else(|| tag.to_string())
}

fn size_label(bytes: u64) -> String {
    if bytes >= 1_000_000 { format!("{:.1} MB", bytes as f64 / 1_000_000.0) } else { format!("{bytes} bytes") }
}

/// A value the user may want to copy (a hash, a revision): full, wrapping and selectable.
fn selectable(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(text.into()).selectable(true));
}

fn apply_patch(app: &mut SlideApp, patch: Value) -> bool {
    match app.run("show.subtitles", patch) {
        Ok(_) => true,
        Err(e) => {
            app.set_status(e);
            false
        }
    }
}

/// The command fields that differ between two settings snapshots.
fn settings_patch(before: &SubtitleSettings, after: &SubtitleSettings) -> Value {
    let mut fields = serde_json::Map::new();
    if before.on != after.on {
        fields.insert("on".into(), json!(after.on));
    }
    if before.spoken != after.spoken {
        fields.insert("spoken".into(), json!(after.spoken));
    }
    if before.subtitle != after.subtitle {
        fields.insert("subtitle".into(), json!(after.subtitle));
    }
    if before.microphone != after.microphone {
        fields.insert("microphone".into(), json!(after.microphone.clone()));
    }
    if before.position != after.position {
        fields.insert("position".into(), json!(after.position.as_str()));
    }
    if before.font_pt != after.font_pt {
        fields.insert("fontSizePt".into(), json!(after.font_pt));
    }
    if before.max_lines != after.max_lines {
        fields.insert("maxLines".into(), json!(after.max_lines));
    }
    if before.accelerator != after.accelerator {
        fields.insert("accelerator".into(), json!(after.accelerator.as_str()));
    }
    Value::Object(fields)
}

fn apply(app: &mut SlideApp, before: &SubtitleSettings, after: &SubtitleSettings) -> bool {
    let patch = settings_patch(before, after);
    if patch.as_object().is_some_and(|fields| fields.is_empty()) {
        return true;
    }
    apply_patch(app, patch)
}

/// Capture the baseline when the dialog opens, and replace persisted tags the `show.subtitles`
/// command would reject. A hand-edited `pt-br` cannot otherwise block every later dialog edit.
pub(super) fn open(app: &mut SlideApp) -> SubtitleSettings {
    let previous = app.session.prefs.subtitles.clone();
    let mut settings = previous.clone();
    settings.spoken = accepted_spoken(&settings.spoken);
    settings.subtitle = accepted_subtitle(&settings.subtitle);
    if settings != previous {
        apply(app, &previous, &settings);
    }
    // A fresh open re-enumerates the input devices: one connected or removed since the app
    // started must show up without a restart.
    app.subtitles.refresh_microphones();
    app.session.prefs.subtitles.clone()
}

/// The spoken tag the dialog works with: `auto` or any known code, including codes the menu does
/// not list. Keeping those is what stops opening the dialog from resetting a working setting; a
/// tag the command would reject falls back to `auto` so it cannot block later edits.
fn accepted_spoken(tag: &str) -> String {
    if tag.trim().eq_ignore_ascii_case(AUTO_LANGUAGE) || deckcraft_asr::is_known_language(tag) { tag.to_string() } else { AUTO_LANGUAGE.to_string() }
}

/// The subtitle tag the dialog works with: any known code (the menu is a subset); English replaces
/// a tag the command would reject, for the same reason as [`accepted_spoken`].
fn accepted_subtitle(tag: &str) -> String {
    if deckcraft_asr::is_known_language(tag) { tag.to_string() } else { "en".to_string() }
}

/// The Subtitle Settings window. Changes apply as they are made (through `show.subtitles`), so
/// the show and the status line follow without an OK step; Cancel restores the fields the dialog
/// changed (unless another caller changed them since), and Close keeps them.
pub(super) fn show(app: &mut SlideApp, ui: &mut egui::Ui) {
    if !app.subtitles.dialog_open {
        return;
    }
    // The desktop host's picker answers a few passes later; the folder holding the chosen file
    // is the model directory.
    if let Some(ticket) = app.dialogs.model_pick.take() {
        match app.host.files().take_answer(ticket) {
            Some(Picked::Paths(paths)) => {
                if let Some(dir) = paths.first().and_then(|path| path.parent()) {
                    app.subtitles.adopt_dir(dir.to_path_buf());
                }
            }
            Some(Picked::Unavailable(error) | Picked::Failed(error)) => app.set_status(error),
            Some(_) => {}
            None => app.dialogs.model_pick = Some(ticket),
        }
    }
    let ctx = ui.ctx().clone();
    let mut open = true;
    let mut closed = false;
    let mut cancel = false;
    egui::Window::new(tl!("Subtitle Settings"))
        .id(egui::Id::unique(("subtitles", "settings")))
        .collapsible(false)
        .resizable(true)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, -20.0))
        .open(&mut open)
        .show(&ctx, |ui| {
            ui.set_min_width(420.0);
            let current = app.session.prefs.subtitles.clone();
            let mut next = current.clone();
            let mut changed = false;

            ui.label(egui::RichText::new(tl!("Captions")).font(theme::bold(13.0)));
            changed |= ui.checkbox(&mut next.on, tl!("Always use subtitles in the slide show")).changed();

            ui.horizontal(|ui| {
                ui.label(tl!("Spoken language:"));
                egui::ComboBox::from_id_salt("subs_spoken").selected_text(language_label(SPOKEN_LANGUAGES, &next.spoken)).show_ui(ui, |ui| {
                    for (tag, label) in SPOKEN_LANGUAGES {
                        if ui.selectable_label(next.spoken == *tag, *label).clicked() {
                            next.spoken = (*tag).to_string();
                            changed = true;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label(tl!("Subtitle language:"));
                // Translation is not implemented, so the choice has no effect yet: showing it enabled
                // would promise a behaviour the build does not have.
                ui.add_enabled_ui(false, |ui| {
                    egui::ComboBox::from_id_salt("subs_subtitle").selected_text(language_label(SUBTITLE_LANGUAGES, &next.subtitle)).show_ui(
                        ui,
                        |ui| {
                            for (tag, label) in SUBTITLE_LANGUAGES {
                                if ui.selectable_label(next.subtitle == *tag, *label).clicked() {
                                    next.subtitle = (*tag).to_string();
                                    changed = true;
                                }
                            }
                        },
                    );
                });
            });
            ui.label(egui::RichText::new(tl!("Captions are shown in the spoken language; translating them is not implemented yet.")).weak());

            let devices = app.subtitles.microphones().to_vec();
            ui.horizontal(|ui| {
                ui.label(tl!("Microphone:"));
                let selected = match &next.microphone {
                    None => tl!("System default").to_string(),
                    Some(name) if devices.iter().any(|d| d == name) => name.clone(),
                    Some(name) => crate::i18n::fmt(tl!("{name} (not available)"), &[("name", name.as_str())]),
                };
                egui::ComboBox::from_id_salt("subs_mic").selected_text(selected).show_ui(ui, |ui| {
                    if ui.selectable_label(next.microphone.is_none(), tl!("System default")).clicked() {
                        next.microphone = None;
                        changed = true;
                    }
                    if devices.is_empty() {
                        // The selector stays visible with an explanation rather than vanishing.
                        ui.add_enabled(false, egui::Label::new(tl!("No microphones found")));
                    }
                    for name in &devices {
                        if ui.selectable_label(next.microphone.as_deref() == Some(name.as_str()), name).clicked() {
                            next.microphone = Some(name.clone());
                            changed = true;
                        }
                    }
                });
            });
            if let Some(name) = &next.microphone
                && !devices.iter().any(|d| d == name)
            {
                let warn = theme::Tokens::get(ui.ctx()).warning;
                let text = crate::i18n::fmt(tl!("`{name}` is not available; choose System default or connect it."), &[("name", name.as_str())]);
                ui.label(egui::RichText::new(text).color(warn));
            }
            ui.horizontal(|ui| {
                ui.label(tl!("Position:"));
                egui::ComboBox::from_id_salt("subs_position").selected_text(next.position.label()).show_ui(ui, |ui| {
                    for p in Position::ALL {
                        if ui.selectable_label(next.position == p, p.label()).clicked() {
                            next.position = p;
                            changed = true;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label(tl!("Processor:"));
                egui::ComboBox::from_id_salt("subs_accelerator").selected_text(next.accelerator.label()).show_ui(ui, |ui| {
                    for a in Accelerator::ALL {
                        if ui.selectable_label(next.accelerator == a, a.label()).clicked() {
                            next.accelerator = a;
                            changed = true;
                        }
                    }
                });
            });
            let tokens = theme::Tokens::get(ui.ctx());
            if let Some(note) = app.subtitles.runtime_note() {
                ui.label(egui::RichText::new(note).color(tokens.warning));
            } else if !app.subtitles.accelerators().contains(&next.accelerator) {
                let text = crate::i18n::fmt(tl!("runs on CPU; {name} not available"), &[("name", next.accelerator.label())]);
                ui.label(egui::RichText::new(text).color(tokens.warning));
            }
            ui.horizontal(|ui| {
                changed |= ui.add(egui::Slider::new(&mut next.font_pt, MIN_FONT_PT..=MAX_FONT_PT).text(tl!("Text size (pt)"))).changed();
                ui.add_space(8.0);
                ui.label(tl!("Lines:"));
                egui::ComboBox::from_id_salt("subs_lines").selected_text(next.max_lines.to_string()).show_ui(ui, |ui| {
                    for n in 1..=MAX_LINES_CAP {
                        if ui.selectable_label(next.max_lines == n, n.to_string()).clicked() {
                            next.max_lines = n;
                            changed = true;
                        }
                    }
                });
            });

            if changed && apply(app, &current, &next) {
                record_dialog_change(&mut app.subtitles, &current, &next);
            }

            ui.separator();
            model_block(app, ui);

            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(tl!("Cancel")).min_size(egui::vec2(72.0, 24.0))).clicked() {
                    cancel = true;
                }
                if ui.add(egui::Button::new(tl!("Close")).min_size(egui::vec2(72.0, 24.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    closed = true;
                }
            });
        });
    if !open {
        // The window's close box keeps the settings: only Cancel undoes them.
        closed = true;
    }
    if cancel || closed {
        close(app, cancel);
    }
}

/// Remember the fields the dialog itself changed, so Cancel restores those and not a newer
/// decision made elsewhere while the dialog was open.
fn record_dialog_change(subtitles: &mut crate::subtitles::Subtitles, before: &SubtitleSettings, after: &SubtitleSettings) {
    let current = subtitles.subtitle_writes;
    let Some(applied) = subtitles.dialog_applied.as_mut() else { return };
    let Some(writes) = subtitles.dialog_writes.as_mut() else { return };
    macro_rules! record {
        ($field:ident, clone) => {
            if before.$field != after.$field {
                applied.$field.clone_from(&after.$field);
                writes.$field = current.$field;
            }
        };
        ($field:ident, copy) => {
            if before.$field != after.$field {
                applied.$field = after.$field;
                writes.$field = current.$field;
            }
        };
    }
    record!(on, copy);
    record!(spoken, clone);
    record!(subtitle, clone);
    record!(microphone, clone);
    record!(position, copy);
    record!(font_pt, copy);
    record!(max_lines, copy);
    record!(accelerator, copy);
}

/// The fields Cancel puts back: only fields the dialog changed, and only while no other caller
/// has written the field since the dialog's last write.
fn cancel_patch(
    opened: &SubtitleSettings,
    applied: &SubtitleSettings,
    current: &SubtitleSettings,
    writes: &crate::subtitles::SubtitleWrites,
    dialog_writes: &crate::subtitles::SubtitleWrites,
) -> Value {
    let mut patch = serde_json::Map::new();
    macro_rules! restore {
        ($field:ident, $key:literal, $value:expr) => {
            if opened.$field != applied.$field && current.$field == applied.$field && writes.$field == dialog_writes.$field {
                let _ = patch.insert($key.to_owned(), $value);
            }
        };
    }
    restore!(on, "on", json!(opened.on));
    restore!(spoken, "spoken", json!(opened.spoken.clone()));
    restore!(subtitle, "subtitle", json!(opened.subtitle.clone()));
    restore!(microphone, "microphone", json!(opened.microphone.clone()));
    restore!(position, "position", json!(opened.position.as_str()));
    restore!(font_pt, "fontSizePt", json!(opened.font_pt));
    restore!(max_lines, "maxLines", json!(opened.max_lines));
    restore!(accelerator, "accelerator", json!(opened.accelerator.as_str()));
    Value::Object(patch)
}

/// Close the window; Cancel restores the settings the dialog changed, Close keeps them.
pub(super) fn close(app: &mut SlideApp, restore: bool) {
    let baseline = app.subtitles.dialog_baseline.take();
    let applied = app.subtitles.dialog_applied.take();
    let dialog_writes = app.subtitles.dialog_writes.take();
    if restore && let (Some(opened), Some(applied), Some(dialog_writes)) = (baseline, applied, dialog_writes) {
        let current = app.session.prefs.subtitles.clone();
        let patch = cancel_patch(&opened, &applied, &current, &app.subtitles.subtitle_writes, &dialog_writes);
        if patch.as_object().is_some_and(|object| !object.is_empty()) {
            apply_patch(app, patch);
        }
    }
    app.subtitles.dialog_open = false;
    if let Some(ticket) = app.dialogs.model_pick.take() {
        app.host.files().forget(ticket);
    }
}

/// The model: what it is, what it costs, where it goes, and how to get it.
fn model_block(app: &mut SlideApp, ui: &mut egui::Ui) {
    let tokens = theme::Tokens::get(ui.ctx());
    let manifest = app.subtitles.manifest();
    let status = app.subtitles.model().clone();
    let verifying = app.subtitles.is_verifying();
    let verified = status.state == ModelState::Ready && !verifying && app.subtitles.verify_error.is_none();
    let redacted = app.redact_model_path.load(std::sync::atomic::Ordering::Relaxed);
    ui.label(egui::RichText::new(tl!("Speech model")).font(theme::bold(13.0)));
    ui.label(format!("{} · {} · {} · {} files", manifest.name, manifest.license, size_label(manifest.total_bytes()), manifest.files.len()));
    ui.label(crate::i18n::fmt(tl!("Runtime: {runtime}"), &[("runtime", manifest.runtime.as_str())]));
    ui.horizontal_wrapped(|ui| {
        let source = crate::i18n::fmt(tl!("Source: {repo} @"), &[("repo", manifest.repo.as_str())]);
        ui.label(source);
        selectable(ui, manifest.revision.as_str());
    });
    for file in &manifest.files {
        ui.label(format!("{} · {}", file.name, size_label(file.bytes)));
        selectable(ui, format!("SHA-256 {}", file.sha256));
    }
    ui.hyperlink_to(tl!("Model card and licence"), &manifest.license_url);
    let colour = if verified { tokens.text } else { tokens.warning };
    let summary = if redacted && status.state != ModelState::Ready {
        crate::i18n::fmt(tl!("Model {state}"), &[("state", status.state.as_str())])
    } else if status.state == ModelState::Ready && !verified {
        tl!("Model not verified").to_string()
    } else {
        status.summary()
    };
    ui.label(egui::RichText::new(summary).color(colour));
    if verifying {
        // The hash result has not arrived yet: presence is not "installed".
        ui.label(egui::RichText::new(tl!("Checking the files…")).color(tokens.warning));
    }
    if let Some(error) = &app.subtitles.verify_error {
        ui.label(egui::RichText::new(error).color(tokens.error));
    }
    let can_download = app.services.download_model.is_some();
    let can_pick = app.host.files().can_pick();
    let folder = !app.subtitles.model_dir.as_os_str().is_empty();
    // A confined caller must not read the operator's selected folder from the dialog.
    let reveal = !folder || (!redacted && file_access::check_read_path(&app.subtitles.model_dir).is_ok());
    if reveal {
        if let Some(adopted) = app.subtitles.adopted_dir() {
            let shown = adopted.display().to_string();
            let text = crate::i18n::fmt(tl!("Chosen folder (this session only): {folder}"), &[("folder", shown.as_str())]);
            ui.label(text);
        } else if folder {
            let shown = app.subtitles.model_dir.display().to_string();
            ui.label(crate::i18n::fmt(tl!("Folder: {folder}"), &[("folder", shown.as_str())]));
        }
    } else {
        ui.label(tl!("The model folder is not available to this caller."));
    }
    if let Some(job) = &app.subtitles.download {
        let fraction = if job.total == 0 { 0.0 } else { job.done as f32 / job.total as f32 };
        let done = size_label(job.done);
        let total = size_label(job.total);
        let text = crate::i18n::fmt(tl!("{done} of {total}"), &[("done", done.as_str()), ("total", total.as_str())]);
        ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).text(text));
    }
    if let Some(error) = &app.subtitles.download_error {
        let shown = if redacted { tl!("the model download was refused").to_string() } else { error.clone() };
        ui.label(egui::RichText::new(shown).color(tokens.error));
    }
    ui.horizontal(|ui| {
        let hook = app.services.download_model.clone();
        let busy = app.subtitles.download.is_some();
        // Presence alone is not "installed": while the hash check runs, a corrupt directory can
        // still be replaced by a download.
        if ui.add_enabled(!busy && hook.is_some() && !verified, egui::Button::new(tl!("Download"))).clicked()
            && let Some(hook) = hook
        {
            app.subtitles.begin_download(hook);
        }
        let cancelling = app.subtitles.download.as_ref().is_some_and(|job| job.is_cancelling());
        if busy {
            let label = if cancelling { tl!("Cancelling…") } else { tl!("Cancel download") };
            if ui.add_enabled(!cancelling, egui::Button::new(label)).clicked() {
                app.subtitles.cancel_download();
            }
        }
        if ui.add_enabled(!busy && can_pick, egui::Button::new(tl!("Choose Files…"))).clicked() {
            let request = PickRequest::open("model").filter(tl!("Speech model files"), &["safetensors", "json"]);
            app.dialogs.model_pick = Some(app.host.files().pick(request));
        }
        if ui
            .add_enabled(!busy, egui::Button::new(tl!("Check Again")))
            .on_hover_text(tl!("Re-check the folder in use; a folder you chose is kept"))
            .clicked()
        {
            app.subtitles.recheck();
        }
    });
    if !can_download {
        if can_pick {
            ui.label(tl!("Downloading is not available here; choose the files you placed in the model folder."));
        } else {
            ui.label(tl!("Subtitles are not available here: this host can neither download the model nor open a file picker."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{accepted_spoken, accepted_subtitle};

    /// Opening the dialog keeps a language the engine accepts even when the menu only lists a
    /// subset: `ca`, `fi` and `vi` are valid codes, and resetting them on open changed the setting.
    #[test]
    fn opening_keeps_a_valid_language_outside_the_menu() {
        assert_eq!(accepted_spoken("ca"), "ca");
        assert_eq!(accepted_subtitle("fi"), "fi");
        assert_eq!(accepted_subtitle("vi"), "vi");
        assert_eq!(accepted_spoken("auto"), "auto");
        assert_eq!(accepted_spoken("AUTO"), "AUTO", "the command accepts `auto` case-insensitively");
    }

    /// A hand-edited tag the command rejects is replaced, so it cannot make every later edit fail.
    #[test]
    fn opening_replaces_an_unknown_language() {
        assert_eq!(accepted_spoken("pt-br"), "auto");
        assert_eq!(accepted_subtitle("pt-br"), "en");
        assert_eq!(accepted_subtitle("auto"), "en", "translation cannot target detection");
    }
}
