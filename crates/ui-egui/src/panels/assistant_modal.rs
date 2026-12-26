//! Dedicated "AI Connections & Models" window for adding, prioritizing, testing, and auto-failover of APIs.

use craft::i18n::Word;
use craft::ui::contract::{Bind, Props as _, Show as _, Sizing};
use craft::ui::text::TextField;
use egui::{Color32, CornerRadius, Frame, Label, Margin, RichText, ScrollArea, Stroke, Ui};

use crate::SlideApp;
use crate::assistant::discovery::{ApiConnection, AssistantConfig, DetectedEndpoint, ModelEntry, ProviderKind, resolve_connection};
use crate::assistant::{AssistantState, ConnectionDraft};
use crate::i18n::fmt;

/// Resolved status of one saved connection for clear display in the popup.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ConnectionStatus {
    First,
    Backup(usize),
    DuplicateOf(String),
    NotUsedFailoverOff,
    Disabled,
    Unavailable(String),
}

/// Display metadata computed from the actual saved configuration (never mutating user settings).
#[derive(Clone, Debug)]
struct ConnectionView {
    connection_id: u64,
    is_selected: bool,
    provider_label: &'static str,
    model_label: String,
    is_auto_model: bool,
    status: ConnectionStatus,
    shares_account_with: Option<String>,
}

/// Summary of the real execution order and backup availability.
#[derive(Clone, Debug)]
struct ConnectionOverview {
    views: Vec<ConnectionView>,
    ordered_titles: Vec<String>,
    distinct_backup_count: usize,
}

fn effective_dedup_key(
    conn: &ApiConnection,
    detected: &[DetectedEndpoint],
    model_cache: &[(String, Vec<ModelEntry>)],
) -> Result<(String, String, String, bool), String> {
    let mut target = resolve_connection(conn, detected, &[])?;
    let is_auto_model = conn.model.trim().is_empty();
    let ck = target.cache_key();
    let mut resolved_from_cache = false;
    if is_auto_model
        && let Some((_, cached)) = model_cache.iter().find(|(k, _)| k == &ck)
        && !cached.is_empty()
    {
        resolved_from_cache = true;
        if let Some(best) = crate::assistant::discovery::pick_best_model(conn.provider, cached) {
            target = target.with_model(best);
        }
    }
    let has_live_models_in_detected =
        conn.provider == ProviderKind::OpenCodeCli && detected.iter().any(|d| d.kind == ProviderKind::OpenCodeCli && !d.models.is_empty());
    let dedup = if is_auto_model && !resolved_from_cache && !has_live_models_in_detected { format!("{ck}|auto") } else { target.request_dedup_key() };
    Ok((ck, dedup, target.model_name().to_owned(), is_auto_model))
}

fn inspect_connections(config: &AssistantConfig, detected: &[DetectedEndpoint], model_cache: &[(String, Vec<ModelEntry>)]) -> ConnectionOverview {
    // Walk in the exact same order `resolve_candidate_chain` uses: pinned connection first (if any), then remaining.
    let mut eval_order: Vec<usize> = Vec::with_capacity(config.connections.len());
    if let Some(active_id) = config.active_connection_id
        && let Some(pos) = config.connections.iter().position(|c| c.id == active_id)
    {
        eval_order.push(pos);
    }
    for idx in 0..config.connections.len() {
        if !eval_order.contains(&idx) {
            eval_order.push(idx);
        }
    }

    let mut seen_dedup: Vec<(String, String)> = Vec::new();
    let mut seen_account: Vec<(String, String)> = Vec::new();
    let mut ordered_titles: Vec<String> = Vec::new();
    let mut slots: Vec<Option<ConnectionView>> = vec![None; config.connections.len()];

    for idx in eval_order {
        let conn = &config.connections[idx];
        let is_selected = config.active_connection_id == Some(conn.id);
        let provider_label = conn.provider.short_name();
        let is_auto_model = conn.model.trim().is_empty();
        let fallback_model =
            if is_auto_model { fmt(tl!("Automatic ({model})"), &[("model", conn.provider.default_model())]) } else { conn.model.trim().to_owned() };

        if !conn.enabled {
            slots[idx] = Some(ConnectionView {
                connection_id: conn.id,
                is_selected,
                provider_label,
                model_label: fallback_model,
                is_auto_model,
                status: ConnectionStatus::Disabled,
                shares_account_with: None,
            });
            continue;
        }

        match effective_dedup_key(conn, detected, model_cache) {
            Err(reason) => {
                slots[idx] = Some(ConnectionView {
                    connection_id: conn.id,
                    is_selected,
                    provider_label,
                    model_label: fallback_model,
                    is_auto_model,
                    status: ConnectionStatus::Unavailable(reason),
                    shares_account_with: None,
                });
            }
            Ok((account_key, dedup_key, resolved_model, auto)) => {
                let model_label = if auto { fmt(tl!("Automatic ({model})"), &[("model", &resolved_model)]) } else { resolved_model };
                let dup_of = seen_dedup.iter().find(|(k, _)| k == &dedup_key).map(|(_, name)| name.clone());
                let shares_account_with =
                    if dup_of.is_none() { seen_account.iter().find(|(k, _)| k == &account_key).map(|(_, name)| name.clone()) } else { None };

                let status = if let Some(prev) = dup_of {
                    ConnectionStatus::DuplicateOf(prev)
                } else if ordered_titles.is_empty() {
                    seen_dedup.push((dedup_key, conn.display_title()));
                    seen_account.push((account_key, conn.display_title()));
                    ordered_titles.push(conn.display_title());
                    ConnectionStatus::First
                } else if config.auto_failover {
                    let backup_num = ordered_titles.len();
                    seen_dedup.push((dedup_key, conn.display_title()));
                    seen_account.push((account_key, conn.display_title()));
                    ordered_titles.push(conn.display_title());
                    ConnectionStatus::Backup(backup_num)
                } else {
                    seen_dedup.push((dedup_key, conn.display_title()));
                    seen_account.push((account_key, conn.display_title()));
                    ConnectionStatus::NotUsedFailoverOff
                };

                slots[idx] = Some(ConnectionView {
                    connection_id: conn.id,
                    is_selected,
                    provider_label,
                    model_label,
                    is_auto_model: auto,
                    status,
                    shares_account_with,
                });
            }
        }
    }

    let distinct_backup_count = ordered_titles.len().saturating_sub(1);
    ConnectionOverview { views: slots.into_iter().flatten().collect(), ordered_titles, distinct_backup_count }
}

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
        .default_width(540.0)
        .default_height(600.0)
        .min_width(360.0)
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
    let overview = inspect_connections(&app.assistant.config, &app.assistant.detected, &app.assistant.model_cache);
    let auto_selected = app.assistant.config.active_connection_id.is_none();

    ui.horizontal_wrapped(|ui| {
        if ui.selectable_label(auto_selected, tl!("Priority Order Mode")).clicked()
            && let Err(err) = app.assistant.update_and_save(|cfg| cfg.active_connection_id = None)
        {
            app.assistant.config_error = Some(err.clone());
            app.set_status(err);
        }
        let single_label = if let Some(id) = app.assistant.config.active_connection_id
            && let Some(conn) = app.assistant.config.connections.iter().find(|c| c.id == id)
        {
            fmt(tl!("Selected First: {name}"), &[("name", &conn.display_title())])
        } else {
            tl!("Selected First (choose below)").to_owned()
        };
        ui.add_enabled(!auto_selected, egui::Button::selectable(!auto_selected, single_label));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tl!("Scan Device")).clicked() {
                app.assistant.start_scan(ui.ctx());
            }
            if ui.button(tl!("+ New Connection")).clicked() {
                app.assistant.reset_draft();
            }
        });
    });

    ui.horizontal_wrapped(|ui| {
        let mut failover = app.assistant.config.auto_failover;
        if ui
            .checkbox(&mut failover, tl!("Auto-failover to next distinct saved connection"))
            .on_hover_text(tl!(
                "Tries the next distinct enabled saved connection on rate limits/quota (429), auth/access/not-found errors (401-404), timeouts or server errors (408, 5xx, 529), or malformed replies. Never uses unsaved devices or environment keys."
            ))
            .changed()
            && let Err(err) = app.assistant.update_and_save(|cfg| cfg.auto_failover = failover)
        {
            app.assistant.config_error = Some(err.clone());
            app.set_status(err);
        }
    });

    let mode_summary = if overview.ordered_titles.is_empty() {
        tl!("Active mode: No enabled usable connection is ready.").to_owned()
    } else if app.assistant.config.auto_failover && overview.distinct_backup_count > 0 {
        let chain = overview.ordered_titles.iter().enumerate().map(|(i, name)| format!("{}. {name}", i + 1)).collect::<Vec<_>>().join("  →  ");
        fmt(tl!("Execution order: {chain}"), &[("chain", &chain)])
    } else if app.assistant.config.auto_failover {
        fmt(tl!("Trying first: {name} · Auto-failover is on, but no distinct enabled backup is available."), &[("name", &overview.ordered_titles[0])])
    } else {
        fmt(tl!("Trying only: {name} · Auto-failover is off."), &[("name", &overview.ordered_titles[0])])
    };

    let mode_color = if overview.ordered_titles.is_empty() { Color32::from_rgb(218, 145, 25) } else { ui.visuals().text_color() };
    ui.add(Label::new(RichText::new(mode_summary).small().color(mode_color)).wrap());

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
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tl!("Saved Connections (Priority Order)")).size(12.5).strong());
        let help_label = if app.assistant.priority_help_open { tl!("Hide help") } else { tl!("How ordering & failover work") };
        if ui.small_button(help_label).clicked() {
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
                            "Priority Order tries enabled saved connections from top to bottom. Choosing 'Use This First' pins one connection to try first. Use 'Move up' / 'Move down' to reorder.\n\nAuto-failover switches to the next distinct enabled saved connection only when a request hits a rate limit or quota error (429), auth/access/payment/not-found error (401, 402, 403, 404), timeout or server error (408, 500, 502, 503, 504, 529), overloaded error, or malformed reply. Duplicate connections are skipped and do not count as backups. Discovered local services and environment keys are never used unless you add and save them."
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
                        "No saved connections yet. Follow the steps below to add Gemini, OpenRouter, Groq, OpenAI, Claude, Ollama, or OpenCode."
                    ))
                    .small()
                    .weak(),
                )
                .wrap(),
            );
        });
        return;
    }

    let overview = inspect_connections(&app.assistant.config, &app.assistant.detected, &app.assistant.model_cache);
    let mut action: Option<ConnAction> = None;
    let total = app.assistant.config.connections.len();

    for (idx, conn) in app.assistant.config.connections.iter().enumerate() {
        let Some(view) = overview.views.iter().find(|v| v.connection_id == conn.id) else {
            continue;
        };
        let (border_color, badge_text, badge_color) = match &view.status {
            ConnectionStatus::First => (Color32::from_rgb(46, 163, 111), tl!("TRIED FIRST").to_owned(), Color32::from_rgb(46, 163, 111)),
            ConnectionStatus::Backup(n) => {
                (Color32::from_rgb(46, 111, 216), fmt(tl!("BACKUP #{n}"), &[("n", &n.to_string())]), Color32::from_rgb(46, 111, 216))
            }
            ConnectionStatus::DuplicateOf(_) => {
                (Color32::from_rgb(218, 145, 25), tl!("DUPLICATE (NOT A BACKUP)").to_owned(), Color32::from_rgb(218, 145, 25))
            }
            ConnectionStatus::NotUsedFailoverOff => {
                (ui.visuals().widgets.noninteractive.bg_stroke.color, tl!("NOT USED (FAILOVER OFF)").to_owned(), ui.visuals().weak_text_color())
            }
            ConnectionStatus::Disabled => {
                (ui.visuals().widgets.noninteractive.bg_stroke.color, tl!("DISABLED").to_owned(), ui.visuals().weak_text_color())
            }
            ConnectionStatus::Unavailable(_) => (Color32::from_rgb(218, 145, 25), tl!("UNAVAILABLE").to_owned(), Color32::from_rgb(218, 145, 25)),
        };

        ui.push_id(conn.id, |ui| {
            Frame::NONE
                .fill(ui.visuals().faint_bg_color)
                .stroke(Stroke::new(1.0, border_color))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let mut en = conn.enabled;
                        if ui.checkbox(&mut en, "").on_hover_text(tl!("Enable or disable this saved connection")).changed() {
                            action = Some(ConnAction::Toggle(idx, en));
                        }
                        ui.label(RichText::new(conn.display_title()).strong());
                        ui.label(RichText::new(badge_text).small().strong().color(badge_color));
                        if view.is_selected {
                            ui.label(RichText::new(tl!("SELECTED")).small().strong().color(Color32::from_rgb(46, 163, 111)));
                        }
                    });
                    let details = fmt(
                        tl!("Provider: {provider}  ·  Model: {model}  ·  Key: {key}"),
                        &[("provider", view.provider_label), ("model", &view.model_label), ("key", &conn.key_preview())],
                    );
                    ui.add(Label::new(RichText::new(details).small().weak()).wrap());
                    if view.is_auto_model {
                        ui.add(Label::new(RichText::new(tl!("Automatic picks a model for this provider only.")).small().weak()).wrap());
                    }
                    match &view.status {
                        ConnectionStatus::DuplicateOf(other) => {
                            let note = fmt(
                                tl!("Same destination and model as '{other}'. Skipped during failover because it is not an independent backup."),
                                &[("other", other)],
                            );
                            ui.add(Label::new(RichText::new(note).small().color(Color32::from_rgb(218, 145, 25))).wrap());
                        }
                        ConnectionStatus::Unavailable(reason) => {
                            ui.add(Label::new(RichText::new(reason).small().color(Color32::from_rgb(218, 145, 25))).wrap());
                        }
                        _ => {}
                    }
                    if let Some(other) = &view.shares_account_with {
                        let note = fmt(
                            tl!("Shares the same endpoint and credentials as '{other}' (different model; may share rate limits)."),
                            &[("other", other)],
                        );
                        ui.add(Label::new(RichText::new(note).small().color(Color32::from_rgb(218, 145, 25))).wrap());
                    }
                    ui.horizontal_wrapped(|ui| {
                        if view.is_selected {
                            ui.add_enabled(false, egui::Button::new(tl!("Selected First")).small());
                        } else if ui.small_button(tl!("Use This First")).on_hover_text(tl!("Try this saved connection before others")).clicked() {
                            action = Some(ConnAction::SetActive(conn.id));
                        }
                        if ui.small_button(tl!("Edit")).clicked() {
                            action = Some(ConnAction::Edit(idx));
                        }
                        if idx > 0 && ui.small_button(tl!("Move up")).on_hover_text(tl!("Try earlier in Priority Order")).clicked() {
                            action = Some(ConnAction::Move(idx, idx - 1));
                        }
                        if idx + 1 < total && ui.small_button(tl!("Move down")).on_hover_text(tl!("Try later in Priority Order")).clicked() {
                            action = Some(ConnAction::Move(idx, idx + 1));
                        }
                        if ui.small_button(tl!("Remove")).clicked() {
                            action = Some(ConnAction::Remove(idx));
                        }
                    });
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
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tl!("Detected on This Device (Not Used Until Added)")).size(12.5).strong());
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
    let title = if app.assistant.draft.editing_id.is_some() { tl!("Edit Saved Connection") } else { tl!("Add New Connection") };
    Frame::group(ui.style()).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(title).size(13.0).strong());
            if app.assistant.draft.editing_id.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(tl!("Cancel Edit")).clicked() {
                        app.assistant.reset_draft();
                    }
                });
            }
        });
        ui.add(
            Label::new(
                RichText::new(tl!("1. Choose provider  ·  2. Enter credentials  ·  3. Choose model (or Automatic)  ·  4. Test  ·  5. Save"))
                    .small()
                    .weak(),
            )
            .wrap(),
        );

        draw_editor_provider_and_name(app, ui);
        draw_editor_credentials(app, ui);
        draw_editor_model_picker(app, ui);
        draw_editor_buttons(app, ui);
    });
}

fn draw_editor_provider_and_name(app: &mut SlideApp, ui: &mut Ui) {
    let salt = (app.assistant.draft.editing_id, app.assistant.draft.edit_nonce);
    ui.label(RichText::new(tl!("1. Provider")).small().strong());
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

    ui.label(RichText::new(tl!("Display Name (Optional)")).small().strong());
    let hint = app.assistant.draft.provider.short_name();
    TextField::new(Word::plain(tl!("Display Name")), Bind::bound(&mut app.assistant.draft.name))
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
        ui.label(RichText::new(tl!("2. API Key")).small().strong());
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
        ui.label(RichText::new(tl!("2. OpenCode CLI Path (Optional)")).small().strong());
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

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tl!("3. Model")).small().strong());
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
        fmt(tl!("Automatic ({model})"), &[("model", &best)])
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
        let default_label = fmt(tl!("Automatic (this provider only · {model})"), &[("model", &best)]);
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
            .placeholder(tl!("Leave blank for Automatic"))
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
                "Automatic picks a model for this provider only (using fetched models when available, or the provider's built-in default). It does not compare or rank models across different providers."
            ))
            .small()
            .weak(),
        )
        .wrap(),
    );
}

fn draw_editor_buttons(app: &mut SlideApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("4. Test Connection")).clicked() {
            app.assistant.test_draft_connection(ui.ctx());
        }
        if ui.button(tl!("5. Save Connection")).clicked() {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_conn(id: u64, name: &str, provider: ProviderKind, api_key: &str, model: &str, enabled: bool) -> ApiConnection {
        ApiConnection { id, name: name.into(), provider, api_key: api_key.into(), model: model.into(), enabled, ..Default::default() }
    }

    #[test]
    fn overview_shows_stored_provider_real_order_and_flags_duplicates() {
        let cfg = AssistantConfig {
            connections: vec![
                // Intentionally misleading display name: stored provider is Groq, NOT Gemini.
                dummy_conn(1, "Gemini Label", ProviderKind::Groq, "gsk_primary_1234", "llama-3.3-70b-versatile", true),
                // Exact duplicate of connection 1 (same provider, key, model).
                dummy_conn(2, "Backup Copy", ProviderKind::Groq, "gsk_primary_1234", "llama-3.3-70b-versatile", true),
                // Disabled connection.
                dummy_conn(3, "Disabled OpenAI", ProviderKind::OpenAi, "sk-off-1234", "gpt-4o-mini", false),
                // Distinct enabled backup.
                dummy_conn(4, "Actual Gemini", ProviderKind::Gemini, "AIzaDistinct1234", "", true),
            ],
            active_connection_id: None,
            auto_failover: true,
            ..Default::default()
        };

        let ov = inspect_connections(&cfg, &[], &[]);
        assert_eq!(ov.ordered_titles, vec!["Gemini Label", "Actual Gemini"]);
        assert_eq!(ov.distinct_backup_count, 1);

        assert_eq!(ov.views[0].provider_label, "Groq");
        assert_eq!(ov.views[0].status, ConnectionStatus::First);
        assert_eq!(ov.views[1].status, ConnectionStatus::DuplicateOf("Gemini Label".into()));
        assert_eq!(ov.views[2].status, ConnectionStatus::Disabled);
        assert_eq!(ov.views[3].provider_label, "Gemini");
        assert_eq!(ov.views[3].status, ConnectionStatus::Backup(1));
        assert!(ov.views[3].is_auto_model);
    }

    #[test]
    fn overview_reports_no_backup_when_only_duplicate_or_failover_off() {
        let dup_only = AssistantConfig {
            connections: vec![
                dummy_conn(1, "Primary", ProviderKind::OpenAi, "sk-same-1234", "gpt-4o-mini", true),
                dummy_conn(2, "Twin", ProviderKind::OpenAi, "sk-same-1234", "gpt-4o-mini", true),
            ],
            active_connection_id: None,
            auto_failover: true,
            ..Default::default()
        };
        let ov_dup = inspect_connections(&dup_only, &[], &[]);
        assert_eq!(ov_dup.distinct_backup_count, 0);
        assert_eq!(ov_dup.ordered_titles, vec!["Primary"]);
        assert_eq!(ov_dup.views[1].status, ConnectionStatus::DuplicateOf("Primary".into()));

        let failover_off = AssistantConfig {
            connections: vec![
                dummy_conn(1, "Primary", ProviderKind::OpenAi, "sk-one-1234", "gpt-4o-mini", true),
                dummy_conn(2, "Other", ProviderKind::Groq, "gsk-two-1234", "llama-3.3-70b-versatile", true),
            ],
            active_connection_id: Some(2),
            auto_failover: false,
            ..Default::default()
        };
        let ov_off = inspect_connections(&failover_off, &[], &[]);
        assert_eq!(ov_off.ordered_titles, vec!["Other"]);
        assert_eq!(ov_off.distinct_backup_count, 0);
        assert_eq!(ov_off.views[0].status, ConnectionStatus::NotUsedFailoverOff);
        assert_eq!(ov_off.views[1].status, ConnectionStatus::First);
        assert!(ov_off.views[1].is_selected);
    }

    #[test]
    fn overview_flags_same_account_different_model_and_renders_plain_labels() {
        let cfg = AssistantConfig {
            connections: vec![
                dummy_conn(1, "Fast", ProviderKind::OpenAi, "sk-secret-raw-999999", "gpt-4o-mini", true),
                dummy_conn(2, "Strong", ProviderKind::OpenAi, "sk-secret-raw-999999", "gpt-4.1", true),
            ],
            active_connection_id: None,
            auto_failover: true,
            ..Default::default()
        };
        let ov = inspect_connections(&cfg, &[], &[]);
        assert_eq!(ov.distinct_backup_count, 1);
        assert_eq!(ov.views[1].shares_account_with.as_deref(), Some("Fast"));

        let mut h = crate::test_harness::harness_framed(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(540.0, 680.0)),
            |app, ui| {
                egui::ScrollArea::vertical().id_salt("test_modal_scroll").show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    draw_top_controls(app, ui);
                    ui.separator();
                    draw_saved_connections(app, ui);
                    ui.add_space(6.0);
                    draw_detected_devices(app, ui);
                });
            },
        );
        {
            let app = h.state_mut();
            app.assistant.config = cfg;
            app.assistant.has_scanned = true;
        }
        h.run();

        use egui_kittest::kittest::Queryable as _;
        assert!(h.query_all_by_label_contains("TRIED FIRST").count() >= 1);
        assert!(h.query_all_by_label_contains("BACKUP #1").count() >= 1);
        assert!(h.query_all_by_label_contains("Move up").count() >= 1);
        assert!(h.query_all_by_label_contains("Move down").count() >= 1);
        assert!(h.query_all_by_label_contains("Use This First").count() >= 1);
        assert!(h.query_all_by_label_contains("Provider: OpenAI").count() >= 2);
        assert!(h.query_all_by_label_contains("Execution order:").count() >= 1);
        // Raw API key must never appear anywhere in the rendered popup.
        assert_eq!(h.query_all_by_label_contains("sk-secret-raw-999999").count(), 0);
    }
}
