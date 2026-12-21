//! Dedicated "AI Connections & Models" window for adding, prioritizing, testing, and auto-failover of APIs.

use craft::i18n::Word;
use craft::ui::contract::{Bind, Props as _, Show as _, Sizing};
use craft::ui::text::TextField;
use egui::{Color32, CornerRadius, Frame, Label, Margin, RichText, ScrollArea, Stroke, Ui};

use crate::SlideApp;
use crate::assistant::discovery::ProviderKind;
use crate::assistant::{AssistantState, ConnectionDraft};
use crate::i18n::fmt;

/// Renders the floating "AI Connections & Models" small window when `app.assistant.api_window_open` is true.
pub(crate) fn show(app: &mut SlideApp, ctx: &egui::Context) {
    if !app.assistant.api_window_open {
        return;
    }
    let mut open = app.assistant.api_window_open;
    egui::Window::new(tl!("AI Connections & Models"))
        .id(egui::Id::unique("deckcraft_ai_connections_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(520.0)
        .default_height(560.0)
        .min_width(400.0)
        .min_height(420.0)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            draw_top_controls(app, ui);
            ui.separator();
            ScrollArea::vertical().id_salt("ai_modal_scroll").show(ui, |ui| {
                ui.set_width(ui.available_width());
                draw_saved_connections(app, ui);
                ui.add_space(6.0);
                draw_detected_devices(app, ui);
                ui.add_space(6.0);
                draw_connection_editor(app, ui);
            });
        });
    app.assistant.api_window_open = open;
}

fn draw_top_controls(app: &mut SlideApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        let mut failover = app.assistant.config.auto_failover;
        if ui
            .checkbox(&mut failover, tl!("Auto-failover on limit / error"))
            .on_hover_text(tl!("Automatically tries the next enabled API if rate limits, quota, or connection errors occur."))
            .changed()
            && let Err(err) = app.assistant.update_and_save(|cfg| cfg.auto_failover = failover)
        {
            app.assistant.config_error = Some(err.clone());
            app.set_status(err);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tl!("Scan Device")).clicked() {
                app.assistant.start_scan(ui.ctx());
            }
            if ui.button(tl!("+ New API")).clicked() {
                app.assistant.reset_draft();
            }
        });
    });

    ui.horizontal_wrapped(|ui| {
        let auto_selected = app.assistant.config.active_connection_id.is_none();
        if ui.selectable_label(auto_selected, tl!("Auto Mode (Use saved connections in priority order)")).clicked()
            && let Err(err) = app.assistant.update_and_save(|cfg| cfg.active_connection_id = None)
        {
            app.assistant.config_error = Some(err.clone());
            app.set_status(err);
        }
    });

    if let Some(err) = &app.assistant.config_error {
        let red = Color32::from_rgb(216, 63, 107);
        Frame::NONE
            .fill(red.gamma_multiply(0.12))
            .stroke(Stroke::new(1.0, red.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(err).small().color(red)).wrap());
            });
    }
}

fn draw_saved_connections(app: &mut SlideApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Connected & Saved APIs (Priority Order)")).size(12.5).strong());
        if ui.small_button("?").on_hover_text(tl!("What Priority Order & Auto-Failover do")).clicked() {
            app.assistant.priority_help_open = !app.assistant.priority_help_open;
        }
    });
    if app.assistant.priority_help_open {
        let info = Color32::from_rgb(46, 111, 216);
        Frame::NONE
            .fill(info.gamma_multiply(0.10))
            .stroke(Stroke::new(1.0, info.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    Label::new(
                        RichText::new(tl!(
                            "Priority Order & Auto-Failover: DeckCraft uses your selected ('Use First') or top-most enabled saved API first. Use ▲ / ▼ to set fallback order. When Auto-failover is enabled and an API hits a rate limit, quota, or connection error, DeckCraft switches only to the next enabled saved API and logs the switch in chat. Discovered local services and environment keys are never used unless you add and save them."
                        ))
                        .small(),
                    )
                    .wrap(),
                );
            });
    }
    let storage_path = AssistantState::local_storage_path();
    let storage_label = fmt(tl!("Saved locally on your PC only: {path}"), &[("path", &storage_path)]);
    ui.add(Label::new(RichText::new(storage_label).small().weak()).wrap());
    if app.assistant.config.connections.is_empty() {
        Frame::NONE.fill(ui.visuals().faint_bg_color).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                Label::new(
                    RichText::new(tl!(
                        "No saved API keys yet. Add Gemini, OpenRouter, Groq, OpenAI, or Claude below—or use OpenCode/Ollama detected on your device."
                    ))
                    .small()
                    .weak(),
                )
                .wrap(),
            );
        });
        return;
    }

    let mut action: Option<ConnAction> = None;
    let total = app.assistant.config.connections.len();
    let active_id = app.assistant.config.active_connection_id;
    let resolved_primary_id = app.assistant.candidates().first().and_then(|c| c.connection_id);

    for (idx, conn) in app.assistant.config.connections.iter().enumerate() {
        let is_active_used = resolved_primary_id == Some(conn.id);
        let is_pinned_unusable = active_id == Some(conn.id) && !is_active_used;
        let border_color = if is_active_used {
            Color32::from_rgb(46, 163, 111)
        } else if is_pinned_unusable {
            Color32::from_rgb(218, 145, 25)
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        Frame::NONE
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(1.0, border_color))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let mut en = conn.enabled;
                    if ui.checkbox(&mut en, "").on_hover_text(tl!("Enable / disable this API")).changed() {
                        action = Some(ConnAction::Toggle(idx, en));
                    }
                    let model_label = if conn.model.trim().is_empty() { tl!("Default (Auto-Best)") } else { conn.model.as_str() };
                    ui.label(RichText::new(conn.display_title()).strong());
                    ui.label(RichText::new(format!("· {} · {}", conn.key_preview(), model_label)).small().weak());
                    if is_active_used {
                        ui.label(RichText::new(tl!("ACTIVE")).small().strong().color(Color32::from_rgb(46, 163, 111)));
                    } else if is_pinned_unusable {
                        let pinned_label = if !conn.enabled { tl!("PINNED (DISABLED)") } else { tl!("PINNED (UNAVAILABLE)") };
                        ui.label(RichText::new(pinned_label).small().strong().color(Color32::from_rgb(218, 145, 25)));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button(tl!("Use First")).clicked() {
                        action = Some(ConnAction::SetActive(conn.id));
                    }
                    if ui.small_button(tl!("Edit")).clicked() {
                        action = Some(ConnAction::Edit(idx));
                    }
                    if idx > 0 && ui.small_button("▲").on_hover_text(tl!("Higher priority")).clicked() {
                        action = Some(ConnAction::Move(idx, idx - 1));
                    }
                    if idx + 1 < total && ui.small_button("▼").on_hover_text(tl!("Lower priority")).clicked() {
                        action = Some(ConnAction::Move(idx, idx + 1));
                    }
                    if ui.small_button(tl!("Remove")).clicked() {
                        action = Some(ConnAction::Remove(idx));
                    }
                });
            });
    }

    apply_conn_action(app, ui.ctx(), action);
}

enum ConnAction {
    Toggle(usize, bool),
    SetActive(u64),
    Edit(usize),
    Move(usize, usize),
    Remove(usize),
}

fn apply_conn_action(app: &mut SlideApp, ctx: &egui::Context, action: Option<ConnAction>) {
    let Some(action) = action else { return };
    let res = match action {
        ConnAction::Toggle(idx, enabled) => app.assistant.update_and_save(|cfg| {
            if let Some(c) = cfg.connections.get_mut(idx) {
                c.enabled = enabled;
            }
        }),
        ConnAction::SetActive(id) => app.assistant.activate_connection(id),
        ConnAction::Edit(idx) => {
            if let Some(c) = app.assistant.config.connections.get(idx).cloned() {
                let next_nonce = app.assistant.draft.edit_nonce.wrapping_add(1);
                let next_rev = app.assistant.draft.revision.wrapping_add(1);
                app.assistant.replace_draft(ConnectionDraft::from_connection(&c, next_nonce, next_rev));
                app.assistant.fetch_draft_models(ctx);
            }
            Ok(())
        }
        ConnAction::Move(from, to) => app.assistant.update_and_save(|cfg| {
            if from < cfg.connections.len() && to < cfg.connections.len() {
                cfg.connections.swap(from, to);
            }
        }),
        ConnAction::Remove(idx) => {
            let editing_id = app.assistant.draft.editing_id;
            let mut removed_editing = false;
            let save_res = app.assistant.update_and_save(|cfg| {
                if idx < cfg.connections.len() {
                    let removed = cfg.connections.remove(idx);
                    if cfg.active_connection_id == Some(removed.id) {
                        cfg.active_connection_id = None;
                    }
                    removed_editing = editing_id == Some(removed.id);
                }
            });
            if save_res.is_ok() && removed_editing {
                app.assistant.reset_draft();
            }
            save_res
        }
    };
    if let Err(err) = res {
        app.assistant.config_error = Some(err.clone());
        app.set_status(err);
    }
}

fn draw_detected_devices(app: &mut SlideApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Available on This Device")).size(12.5).strong());
        if app.assistant.scan_in_progress {
            ui.spinner();
        }
    });
    if app.assistant.detected.is_empty() {
        let msg = if cfg!(target_arch = "wasm32") {
            tl!("Local CLI/server discovery is available in the desktop app.")
        } else {
            tl!("No local OpenCode/Ollama servers detected right now.")
        };
        ui.label(RichText::new(msg).small().weak());
        return;
    }
    let detected = app.assistant.detected.clone();
    for ep in detected {
        ui.horizontal_wrapped(|ui| {
            if ui.small_button(tl!("+ Add / Configure")).clicked() {
                let mut draft = ConnectionDraft::default();
                draft.edit_nonce = app.assistant.draft.edit_nonce.wrapping_add(1);
                draft.revision = app.assistant.draft.revision.wrapping_add(1);
                draft.provider = ep.kind;
                draft.name = ep.label.clone();
                if matches!(ep.kind, ProviderKind::Ollama | ProviderKind::CustomOpenAi) {
                    draft.base_url = ep.detail.clone();
                } else if ep.kind == ProviderKind::OpenCodeCli {
                    draft.custom_cli_path = ep.detail.clone();
                }
                if let Some(env_name) = &ep.env_var {
                    draft.env_var = env_name.clone();
                }
                app.assistant.replace_draft(draft);
                if ep.kind != ProviderKind::OpenCodeCli {
                    app.assistant.fetch_draft_models(ui.ctx());
                }
            }
            ui.add(Label::new(RichText::new(&ep.label).small()).wrap()).on_hover_text(&ep.detail);
        });
    }
}

fn draw_connection_editor(app: &mut SlideApp, ui: &mut Ui) {
    let title = if app.assistant.draft.editing_id.is_some() { tl!("Edit API Connection") } else { tl!("Add New API Connection") };
    Frame::group(ui.style()).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(13.0).strong());
            if app.assistant.draft.editing_id.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(tl!("Cancel Edit")).clicked() {
                        app.assistant.reset_draft();
                    }
                });
            }
        });

        draw_editor_provider_and_name(app, ui);
        draw_editor_credentials(app, ui);
        draw_editor_model_picker(app, ui);
        draw_editor_buttons(app, ui);
    });
}

fn draw_editor_provider_and_name(app: &mut SlideApp, ui: &mut Ui) {
    let salt = (app.assistant.draft.editing_id, app.assistant.draft.edit_nonce);
    ui.label(RichText::new(tl!("Service")).small().strong());
    let current = app.assistant.draft.provider;
    let mut chosen = current;
    egui::ComboBox::from_id_salt(("ai_modal_provider_combo", salt)).width(ui.available_width()).selected_text(current.label()).show_ui(ui, |ui| {
        for &kind in ProviderKind::CONNECTABLE {
            if ui.selectable_value(&mut chosen, kind, kind.label()).clicked() && kind != current {
                app.assistant.switch_draft_provider(kind);
                let has_key =
                    !kind.uses_api_key() || !app.assistant.draft.api_key.trim().is_empty() || !app.assistant.draft.env_var.trim().is_empty();
                if has_key {
                    app.assistant.fetch_draft_models(ui.ctx());
                }
            }
        }
    });

    ui.label(RichText::new(tl!("Label (Optional)")).small().strong());
    let hint = app.assistant.draft.provider.short_name();
    TextField::new(Word::plain(tl!("Label")), Bind::bound(&mut app.assistant.draft.name))
        .id_salt(("ai_modal_label", salt))
        .placeholder(hint)
        .sizing(Sizing::FillWidth)
        .keeps_on_escape()
        .show(ui);
}

fn draw_editor_credentials(app: &mut SlideApp, ui: &mut Ui) {
    let salt = (app.assistant.draft.editing_id, app.assistant.draft.edit_nonce);
    let kind = app.assistant.draft.provider;
    if kind.uses_api_key() {
        ui.label(RichText::new(tl!("API Key")).small().strong());
        let prev_key = app.assistant.draft.api_key.clone();
        let mut field = TextField::new(Word::plain(tl!("API Key")), Bind::bound(&mut app.assistant.draft.api_key))
            .id_salt(("ai_modal_api_key", salt))
            .placeholder(tl!("Paste API key…"))
            .limit(None)
            .sizing(Sizing::FillWidth)
            .keeps_on_escape();
        if !app.assistant.draft.show_key {
            field = field.masked();
        }
        let out = field.show(ui);
        if app.assistant.draft.api_key != prev_key || out.events.iter().next().is_some() {
            app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
            app.assistant.test_result = None;
            if app.assistant.draft.api_key != prev_key {
                app.assistant.invalidate_draft_fetch();
            }
        }
        if !app.assistant.draft.env_var.trim().is_empty() && app.assistant.draft.api_key.trim().is_empty() {
            let env_hint = fmt(tl!("Using environment variable: {var}"), &[("var", app.assistant.draft.env_var.trim())]);
            ui.label(RichText::new(env_hint).small().weak());
        }
        if out.text_lost_focus && !app.assistant.draft.api_key.trim().is_empty() {
            app.assistant.fetch_draft_models(ui.ctx());
        }
        ui.checkbox(&mut app.assistant.draft.show_key, tl!("Show API key"));
    }

    if kind.uses_base_url() {
        ui.label(RichText::new(tl!("Base URL")).small().strong());
        let prev_url = app.assistant.draft.base_url.clone();
        TextField::new(Word::plain(tl!("Base URL")), Bind::bound(&mut app.assistant.draft.base_url))
            .id_salt(("ai_modal_base_url", salt))
            .placeholder(kind.default_base_url())
            .limit(None)
            .sizing(Sizing::FillWidth)
            .keeps_on_escape()
            .show(ui);
        if app.assistant.draft.base_url != prev_url {
            app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
            app.assistant.test_result = None;
            app.assistant.invalidate_draft_fetch();
        }
    }

    if kind == ProviderKind::OpenCodeCli {
        ui.label(RichText::new(tl!("OpenCode CLI Path (Optional)")).small().strong());
        let prev_cli = app.assistant.draft.custom_cli_path.clone();
        TextField::new(Word::plain(tl!("OpenCode CLI Path")), Bind::bound(&mut app.assistant.draft.custom_cli_path))
            .id_salt(("ai_modal_cli_path", salt))
            .placeholder(tl!("Auto-detected opencode executable"))
            .limit(None)
            .sizing(Sizing::FillWidth)
            .keeps_on_escape()
            .show(ui);
        if app.assistant.draft.custom_cli_path != prev_cli {
            app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
            app.assistant.test_result = None;
            app.assistant.invalidate_draft_fetch();
        }
        let amber = Color32::from_rgb(218, 145, 25);
        Frame::NONE
            .fill(amber.gamma_multiply(0.12))
            .stroke(Stroke::new(1.0, amber.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    Label::new(
                        RichText::new(tl!(
                            "OpenCode runs as a local process under your desktop account. DeckCraft's command allowlist, approval gate, and automation file-access roots do not confine what OpenCode can access."
                        ))
                        .small()
                        .color(amber),
                    )
                    .wrap(),
                );
            });
        let prev_auth = app.assistant.draft.opencode_authorized;
        ui.checkbox(&mut app.assistant.draft.opencode_authorized, tl!("Authorize DeckCraft to run the local OpenCode process"));
        if app.assistant.draft.opencode_authorized != prev_auth {
            app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
            app.assistant.test_result = None;
            app.assistant.invalidate_draft_fetch();
            if app.assistant.draft.opencode_authorized {
                app.assistant.models_error = None;
            }
        }
    }
}

fn draw_editor_model_picker(app: &mut SlideApp, ui: &mut Ui) {
    let salt = (app.assistant.draft.editing_id, app.assistant.draft.edit_nonce);
    let models = app.assistant.draft_models();
    let best = app.assistant.draft_default_model();

    ui.horizontal(|ui| {
        ui.label(RichText::new(tl!("Model")).small().strong());
        if app.assistant.fetching_models {
            ui.spinner();
        } else if !models.is_empty() {
            let count_label = fmt(tl!("({count} available)"), &[("count", &models.len().to_string())]);
            ui.label(RichText::new(count_label).small().weak());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(tl!("Fetch Live Models")).clicked() {
                app.assistant.fetch_draft_models(ui.ctx());
            }
        });
    });

    let selected_text = if app.assistant.draft.model.trim().is_empty() {
        fmt(tl!("★ Default (Auto-Best: {model})"), &[("model", &best)])
    } else {
        app.assistant.draft.model.clone()
    };

    egui::ComboBox::from_id_salt(("ai_modal_model_combo", salt)).width(ui.available_width()).selected_text(selected_text).show_ui(ui, |ui| {
        if models.len() > 8 {
            TextField::search(Word::plain(tl!("Filter models")), Bind::bound(&mut app.assistant.draft.model_filter))
                .id_salt(("ai_modal_model_filter", salt))
                .placeholder(tl!("Filter models…"))
                .sizing(Sizing::FillWidth)
                .keeps_on_escape()
                .show(ui);
            ui.separator();
        }

        let is_default = app.assistant.draft.model.trim().is_empty();
        let default_label = fmt(tl!("★ Default (Auto-Best · {model})"), &[("model", &best)]);
        if ui.selectable_label(is_default, default_label).clicked() {
            app.assistant.draft.model.clear();
            app.assistant.draft.custom_model_mode = false;
            app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
            app.assistant.test_result = None;
        }
        ui.separator();

        let q = app.assistant.draft.model_filter.trim().to_ascii_lowercase();
        for entry in &models {
            if !q.is_empty() && !entry.id.to_ascii_lowercase().contains(&q) && !entry.display_name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            let label = if entry.display_name == entry.id || entry.display_name.is_empty() {
                entry.id.clone()
            } else {
                format!("{}  ({})", entry.display_name, entry.id)
            };
            let selected = app.assistant.draft.model == entry.id;
            let resp = ui.selectable_label(selected, label);
            if !entry.description.is_empty() {
                resp.clone().on_hover_text(&entry.description);
            }
            if resp.clicked() {
                app.assistant.draft.model = entry.id.clone();
                app.assistant.draft.custom_model_mode = false;
                app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
                app.assistant.test_result = None;
            }
        }
        if models.is_empty() {
            ui.label(RichText::new(tl!("Click 'Fetch Live Models' to load compatible chat models accessible with this key.")).small().weak());
        }
    });

    ui.checkbox(&mut app.assistant.draft.custom_model_mode, tl!("Enter custom model ID manually"));
    if app.assistant.draft.custom_model_mode {
        let prev_model = app.assistant.draft.model.clone();
        TextField::new(Word::plain(tl!("Model ID")), Bind::bound(&mut app.assistant.draft.model))
            .id_salt(("ai_modal_custom_model", salt))
            .placeholder(tl!("Leave blank for Default (Auto-Best)"))
            .limit(None)
            .sizing(Sizing::FillWidth)
            .keeps_on_escape()
            .show(ui);
        if app.assistant.draft.model != prev_model {
            app.assistant.draft.revision = app.assistant.draft.revision.wrapping_add(1);
            app.assistant.test_result = None;
        }
    }

    if let Some(err) = &app.assistant.models_error {
        ui.add(Label::new(RichText::new(err).small().color(Color32::from_rgb(216, 63, 107))).wrap());
    }

    if app.assistant.draft_models_truncated() {
        let amber = Color32::from_rgb(218, 145, 25);
        ui.add(
            Label::new(
                RichText::new(tl!("Showing the first 10 pages of compatible chat models; some later-page models may not appear."))
                    .small()
                    .color(amber),
            )
            .wrap(),
        );
    }

    ui.add(
        Label::new(
            RichText::new(tl!(
                "Lists compatible chat models returned by your API key (now & future). Models appear when your key has access and pagination completes."
            ))
            .small()
            .weak(),
        )
        .wrap(),
    );
}

fn draw_editor_buttons(app: &mut SlideApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("Test Connection")).clicked() {
            app.assistant.test_draft_connection(ui.ctx());
        }
        if ui.button(tl!("Save Connection")).clicked() {
            match app.assistant.save_draft_connection(false) {
                Ok(_) => app.set_status(tl!("Saved AI connection")),
                Err(err) => app.set_status(err),
            }
        }
        if ui.button(tl!("Save & Use First")).clicked() {
            match app.assistant.save_draft_connection(true) {
                Ok(_) => app.set_status(tl!("Saved and activated AI connection")),
                Err(err) => app.set_status(err),
            }
        }
    });

    if let Some(res) = &app.assistant.test_result {
        let (color, msg) = match res {
            Ok(msg) => (Color32::from_rgb(46, 163, 111), msg.as_str()),
            Err(err) => (Color32::from_rgb(216, 63, 107), err.as_str()),
        };
        Frame::NONE
            .fill(color.gamma_multiply(0.12))
            .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(msg).small().color(color)).wrap());
            });
    }
}
