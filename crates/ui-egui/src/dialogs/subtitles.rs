//! Subtitle Settings: spoken and subtitle language, microphone, position, text size, and the
//! Whisper model (source, size, licence, hashes, download and manual import).

use crate::SlideApp;
use crate::theme;
use craft::host::{PickRequest, Picked};
use deckcraft_asr::caption::{MAX_FONT_PT, MAX_LINES_CAP, MIN_FONT_PT};
use deckcraft_asr::settings::{AUTO_LANGUAGE, SPOKEN_LANGUAGES, SUBTITLE_LANGUAGES};
use deckcraft_asr::{Accelerator, ModelState, Position, SubtitleSettings};
use deckcraft_engine::file_access;
use serde_json::json;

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

fn apply(app: &mut SlideApp, settings: &SubtitleSettings) {
    let p = json!({
        "on": settings.on,
        "spoken": settings.spoken,
        "subtitle": settings.subtitle,
        "position": settings.position.as_str(),
        "microphone": settings.microphone,
        "fontSizePt": settings.font_pt,
        "maxLines": settings.max_lines,
        "accelerator": settings.accelerator.as_str(),
    });
    if let Err(e) = app.run("show.subtitles", p) {
        app.set_status(e);
    }
}

/// Capture the baseline when the dialog opens, and replace persisted tags the `show.subtitles`
/// command would reject. A hand-edited `pt-br` cannot otherwise block every later dialog edit.
pub(super) fn open(app: &mut SlideApp) -> String {
    let previous = app.session.prefs.subtitles.clone();
    let mut settings = previous.clone();
    settings.spoken = accepted_spoken(&settings.spoken);
    settings.subtitle = accepted_subtitle(&settings.subtitle);
    let baseline = serde_json::to_string(&settings).unwrap_or_default();
    if settings != app.session.prefs.subtitles {
        apply(app, &settings);
        // Opening normalizes a rejected persisted tag through the command; a confined caller's
        // grant must stay in force for the later provider restart, as it does for a direct
        // command. A cosmetic open leaves any remembered grant alone.
        if !app.session.prefs.subtitles.provider_equivalent(&previous) {
            let roots = file_access::current();
            // Bind to the running show, as synchronization does, not to the cached subtitle
            // instance from the previous frame.
            let show = app.show.as_ref().filter(|show| !show.preview_only).map(|show| show.instance);
            app.subtitles.remember_start_grant_for(roots, show);
        }
    }
    // A fresh open re-enumerates the input devices: one connected or removed since the app
    // started must show up without a restart.
    app.subtitles.refresh_microphones();
    baseline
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
/// the show and the status line follow without an OK step; Cancel restores the settings the
/// dialog opened with, and Close keeps them.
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
    egui::Window::new("Subtitle Settings")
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

            ui.label(egui::RichText::new("Captions").font(theme::bold(13.0)));
            changed |= ui.checkbox(&mut next.on, "Always use subtitles in the slide show").changed();

            ui.horizontal(|ui| {
                ui.label("Spoken language:");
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
                ui.label("Subtitle language:");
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
            ui.label(egui::RichText::new("Captions are shown in the spoken language; translating them is not implemented yet.").weak());

            let devices = app.subtitles.microphones().to_vec();
            ui.horizontal(|ui| {
                ui.label("Microphone:");
                let selected = match &next.microphone {
                    None => "System default".to_string(),
                    Some(name) if devices.iter().any(|d| d == name) => name.clone(),
                    Some(name) => format!("{name} (not available)"),
                };
                egui::ComboBox::from_id_salt("subs_mic").selected_text(selected).show_ui(ui, |ui| {
                    if ui.selectable_label(next.microphone.is_none(), "System default").clicked() {
                        next.microphone = None;
                        changed = true;
                    }
                    if devices.is_empty() {
                        // The selector stays visible with an explanation rather than vanishing.
                        ui.add_enabled(false, egui::Label::new("No microphones found"));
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
                ui.label(egui::RichText::new(format!("`{name}` is not available; choose System default or connect it.")).color(warn));
            }
            ui.horizontal(|ui| {
                ui.label("Position:");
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
                ui.label("Processor:");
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
                ui.label(egui::RichText::new(format!("runs on CPU; {} not available", next.accelerator.label())).color(tokens.warning));
            }
            ui.horizontal(|ui| {
                changed |= ui.add(egui::Slider::new(&mut next.font_pt, MIN_FONT_PT..=MAX_FONT_PT).text("Text size (pt)")).changed();
                ui.label("  Lines:");
                egui::ComboBox::from_id_salt("subs_lines").selected_text(next.max_lines.to_string()).show_ui(ui, |ui| {
                    for n in 1..=MAX_LINES_CAP {
                        if ui.selectable_label(next.max_lines == n, n.to_string()).clicked() {
                            next.max_lines = n;
                            changed = true;
                        }
                    }
                });
            });

            if changed {
                apply(app, &next);
            }

            ui.separator();
            model_block(app, ui);

            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(72.0, 24.0))).clicked() {
                    cancel = true;
                }
                if ui.add(egui::Button::new("Close").min_size(egui::vec2(72.0, 24.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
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

/// Close the window; Cancel restores the settings it opened with, Close keeps them.
pub(super) fn close(app: &mut SlideApp, restore: bool) {
    if restore
        && let Some(raw) = app.subtitles.dialog_baseline.take()
        && let Ok(settings) = serde_json::from_str::<SubtitleSettings>(&raw)
    {
        apply(app, &settings);
    }
    app.subtitles.dialog_baseline = None;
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
    ui.label(egui::RichText::new("Speech model").font(theme::bold(13.0)));
    ui.label(format!("{} · {} · {} · {} files", manifest.name, manifest.license, size_label(manifest.total_bytes()), manifest.files.len()));
    ui.label(format!("Runtime: {}", manifest.runtime));
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Source: {} @", manifest.repo));
        selectable(ui, manifest.revision.as_str());
    });
    for file in &manifest.files {
        ui.label(format!("{} · {}", file.name, size_label(file.bytes)));
        selectable(ui, format!("SHA-256 {}", file.sha256));
    }
    ui.hyperlink_to("Model card and licence", &manifest.license_url);
    let colour = if status.state == ModelState::Ready { tokens.text } else { tokens.warning };
    ui.label(egui::RichText::new(status.summary()).color(colour));
    if verifying {
        // The hash result has not arrived yet: presence is not "installed".
        ui.label(egui::RichText::new("Checking the files…").color(tokens.warning));
    }
    if let Some(error) = &app.subtitles.verify_error {
        ui.label(egui::RichText::new(error).color(tokens.error));
    }
    let can_download = app.services.download_model.is_some();
    let can_pick = app.host.files().can_pick();
    let folder = !app.subtitles.model_dir.as_os_str().is_empty();
    // A confined caller must not read the operator's selected folder from the dialog.
    let reveal = !folder
        || (!app.redact_model_path.load(std::sync::atomic::Ordering::Relaxed) && file_access::check_read_path(&app.subtitles.model_dir).is_ok());
    if reveal {
        if let Some(adopted) = app.subtitles.adopted_dir() {
            ui.label(format!("Chosen folder (this session only): {}", adopted.display()));
        } else if folder {
            ui.label(format!("Folder: {}", app.subtitles.model_dir.display()));
        }
    } else {
        ui.label("The model folder is not available to this caller.");
    }
    if let Some(job) = &app.subtitles.download {
        let fraction = if job.total == 0 { 0.0 } else { job.done as f32 / job.total as f32 };
        ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).text(format!("{} of {}", size_label(job.done), size_label(job.total))));
    }
    if let Some(error) = &app.subtitles.download_error {
        ui.label(egui::RichText::new(error).color(tokens.error));
    }
    ui.horizontal(|ui| {
        let hook = app.services.download_model.clone();
        let busy = app.subtitles.download.is_some();
        // Presence alone is not "installed": while the hash check runs, a corrupt directory can
        // still be replaced by a download.
        let ready = status.state == ModelState::Ready && !verifying && app.subtitles.verify_error.is_none();
        if ui.add_enabled(!busy && hook.is_some() && !ready, egui::Button::new("Download")).clicked()
            && let Some(hook) = hook
        {
            app.subtitles.begin_download(hook);
        }
        let cancelling = app.subtitles.download.as_ref().is_some_and(|job| job.is_cancelling());
        if busy {
            let label = if cancelling { "Cancelling…" } else { "Cancel download" };
            if ui.add_enabled(!cancelling, egui::Button::new(label)).clicked() {
                app.subtitles.cancel_download();
            }
        }
        if ui.add_enabled(!busy && can_pick, egui::Button::new("Choose Files…")).clicked() {
            let request = PickRequest::open("model").filter("Speech model files", &["safetensors", "json"]);
            app.dialogs.model_pick = Some(app.host.files().pick(request));
        }
        if ui.add_enabled(!busy, egui::Button::new("Check Again")).on_hover_text("Re-check the folder in use; a folder you chose is kept").clicked() {
            app.subtitles.recheck();
        }
    });
    if !can_download {
        if can_pick {
            ui.label("Downloading is not available here; choose the files you placed in the model folder.");
        } else {
            ui.label("Subtitles are not available here: this host can neither download the model nor open a file picker.");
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
