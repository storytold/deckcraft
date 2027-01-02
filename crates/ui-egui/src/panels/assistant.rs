//! Native AI Assistant task pane with compact layout, Undo/Redo, Message History modal, and native TextField.

use craft::i18n::Word;
use craft::ui::contract::{Bind, Props as _, Show as _, Sizing};
use craft::ui::primitives::SubmitKey;
use craft::ui::runtime::commands;
use craft::ui::text::TextField;
use egui::{Color32, CornerRadius, Frame, Label, Margin, RichText, ScrollArea, Stroke, Ui};
use serde_json::json;

use crate::SlideApp;
use crate::assistant::context::describe_selection;
use crate::assistant::{ChatMessage, ChatRole, approval_target_path, run_pending_approval, sanitize_params_for_display, submit_prompt};
use crate::i18n::{fmt, tn};

/// Renders the docked AI Assistant side pane with zero spacer gap above the composer.
pub(super) fn assistant(app: &mut SlideApp, ui: &mut Ui) {
    if !app.assistant.has_scanned {
        app.assistant.start_scan(ui.ctx());
    }

    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
    draw_header(app, ui);
    ui.separator();

    if app.assistant.messages.is_empty() {
        draw_empty_state(app, ui);
    } else {
        draw_compact_latest(app, ui);
    }

    draw_pending_approvals(app, ui);
    ui.separator();
    draw_composer(app, ui);
}

/// Renders the floating small "AI Message History" window when toggled open.
pub(crate) fn show_history_window(app: &mut SlideApp, ctx: &egui::Context) {
    if !app.assistant.history_window_open {
        return;
    }
    let mut open = app.assistant.history_window_open;
    egui::Window::new(tl!("AI Message History"))
        .id(egui::Id::unique("deckcraft_ai_history_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(480.0)
        .default_height(500.0)
        .min_width(340.0)
        .min_height(300.0)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            draw_history_toolbar(app, ui);
            ui.separator();
            ScrollArea::vertical().id_salt("ai_history_window_scroll").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if app.assistant.messages.is_empty() {
                    ui.label(RichText::new(tl!("No messages yet.")).weak());
                } else {
                    draw_all_messages(app, ui);
                }
            });
        });
    app.assistant.history_window_open = open;
}

fn draw_history_toolbar(app: &mut SlideApp, ui: &mut Ui) {
    let count = app.assistant.messages.len();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tn(count as u64, "1 message", "{n} messages")).small().weak());
        draw_undo_redo_buttons(app, ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !app.assistant.messages.is_empty() && ui.small_button(tl!("Clear History")).clicked() {
                app.assistant.messages.clear();
            }
        });
    });
}

fn draw_header(app: &mut SlideApp, ui: &mut Ui) {
    let badge = app.assistant.active_badge();
    let ready = app.assistant.has_active_connection();
    let dot_color = if ready { Color32::from_rgb(46, 163, 111) } else { Color32::from_rgb(230, 150, 30) };

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("●").color(dot_color).size(12.5));
        ui.add(Label::new(RichText::new(badge).size(12.5).strong()).wrap());
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button(tl!("API & Models…")).on_hover_text(tl!("Open AI Connections & Models window")).clicked() {
            app.assistant.api_window_open = !app.assistant.api_window_open;
            if app.assistant.api_window_open {
                app.assistant.fetch_draft_models(ui.ctx());
            }
        }
        draw_undo_redo_buttons(app, ui);
    });
}

fn draw_undo_redo_buttons(app: &mut SlideApp, ui: &mut Ui) {
    let can_undo = commands::resolve(ui.ctx(), "edit.undo").enabled;
    let can_redo = commands::resolve(ui.ctx(), "edit.redo").enabled;
    if ui.add_enabled(can_undo, egui::Button::new(tl!("Undo"))).on_hover_text(tl!("Undo last change")).clicked() {
        let _ = app.run("edit.undo", json!({}));
    }
    if ui.add_enabled(can_redo, egui::Button::new(tl!("Redo"))).on_hover_text(tl!("Redo undone change")).clicked() {
        let _ = app.run("edit.redo", json!({}));
    }
}

fn draw_empty_state(app: &mut SlideApp, ui: &mut Ui) {
    Frame::NONE
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                Label::new(
                    RichText::new(tl!(
                        "Ask DeckCraft AI to create presentations, edit selected text boxes or shapes, change themes, or add slide transitions & animations."
                    ))
                    .size(12.5)
                    .weak(),
                )
                .wrap(),
            );
        });

    ui.label(RichText::new(tl!("Quick Actions")).size(12.0).strong().weak());
    let quick_prompts = [
        (
            tl!("Create a 5-slide presentation"),
            tl!(
                "Create a clean 5-slide presentation introducing Solar Energy with a modern theme, speaker notes, and Fade transitions on all slides."
            ),
        ),
        (tl!("Add Fade transitions to all slides"), tl!("Add a smooth Fade transition (700ms) to all slides in this presentation.")),
        (
            tl!("Polish slide, notes & animations"),
            tl!("Inspect the current slide, improve its layout and text clarity, add helpful speaker notes, and add subtle entrance animations."),
        ),
        (tl!("Insert chart & diagram"), tl!("Add a Process smart diagram and a sample quarterly bar chart cleanly on a new slide.")),
    ];
    for (title, prompt) in quick_prompts {
        let btn = egui::Button::new(RichText::new(title).size(12.0)).min_size(egui::vec2(ui.available_width(), 28.0));
        if ui.add(btn).on_hover_text(prompt).clicked() {
            let ctx = ui.ctx().clone();
            submit_prompt(app, &ctx, prompt.to_owned());
        }
    }
}

fn draw_compact_latest(app: &mut SlideApp, ui: &mut Ui) {
    let total = app.assistant.messages.len();
    let last_user_idx = app.assistant.messages.iter().rposition(|m| m.role == ChatRole::User).unwrap_or(0);
    let recent_notice_idx = app.assistant.messages[last_user_idx..].iter().rposition(|m| m.role == ChatRole::Notice).map(|off| last_user_idx + off);

    let mut undo_msg_idx: Option<usize> = None;

    if let Some(n_idx) = recent_notice_idx
        && n_idx + 1 != total
        && let Some(msg) = app.assistant.messages.get_mut(n_idx)
    {
        draw_one_message(ui, n_idx, msg, false, &mut undo_msg_idx, true);
    }

    let last_idx = total.saturating_sub(1);
    let can_undo_last = app.assistant.messages.get(last_idx).and_then(|m| m.undo_turn.as_ref()).is_some_and(|u| u.can_undo(&app.session));
    if let Some(msg) = app.assistant.messages.get_mut(last_idx) {
        draw_one_message(ui, last_idx, msg, can_undo_last, &mut undo_msg_idx, true);
    }

    if let Some(msg_idx) = undo_msg_idx {
        run_undo_turn(app, msg_idx);
    }

    ui.horizontal_wrapped(|ui| {
        let hist_label = fmt(tl!("See Message History ({count})"), &[("count", &total.to_string())]);
        if ui.button(hist_label).on_hover_text(tl!("Open full scrollable message history in a small window")).clicked() {
            app.assistant.history_window_open = true;
        }
        if ui.small_button(tl!("Clear")).on_hover_text(tl!("Clear chat history")).clicked() {
            app.assistant.messages.clear();
            app.assistant.history_window_open = false;
        }
    });
}

fn draw_all_messages(app: &mut SlideApp, ui: &mut Ui) {
    let mut undo_msg_idx: Option<usize> = None;
    let can_undo_flags: Vec<bool> = app.assistant.messages.iter().map(|m| m.undo_turn.as_ref().is_some_and(|u| u.can_undo(&app.session))).collect();
    for (idx, msg) in app.assistant.messages.iter_mut().enumerate() {
        let can_undo = can_undo_flags.get(idx).copied().unwrap_or(false);
        draw_one_message(ui, idx, msg, can_undo, &mut undo_msg_idx, false);
    }
    if let Some(msg_idx) = undo_msg_idx {
        run_undo_turn(app, msg_idx);
    }
}

fn run_undo_turn(app: &mut SlideApp, msg_idx: usize) {
    let Some(turn_state) = app.assistant.messages.get(msg_idx).and_then(|m| m.undo_turn.as_ref()).cloned() else {
        return;
    };
    if !turn_state.can_undo(&app.session) {
        app.set_status(tl!("Undo Turn is unavailable because the presentation history changed."));
        return;
    }

    let steps = turn_state.committed_entry_docs.len();
    let mut completed = 0usize;
    for _ in 0..steps {
        match app.run("edit.undo", json!({})) {
            Ok(val) if val.get("label").is_some() => completed += 1,
            Ok(_) | Err(_) => break,
        }
    }

    if let Some(u) = app.assistant.messages.get_mut(msg_idx).and_then(|m| m.undo_turn.as_mut()) {
        u.used = true;
    }

    if completed == 0 {
        app.set_status(tl!("Nothing to undo"));
    } else {
        app.set_status(tn(completed as u64, "Undid 1 AI action", "Undid {n} AI actions"));
    }
}

fn compact_preview(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in text.chars().enumerate() {
        if count >= max_chars {
            out.push_str(tl!("… (open Message History for full text)"));
            break;
        }
        out.push(ch);
    }
    out
}

fn draw_one_message(ui: &mut Ui, idx: usize, msg: &mut ChatMessage, can_undo: bool, undo_msg_idx: &mut Option<usize>, compact: bool) {
    if msg.role == ChatRole::Notice {
        let amber = Color32::from_rgb(218, 145, 25);
        Frame::NONE
            .fill(amber.gamma_multiply(0.14))
            .stroke(Stroke::new(1.0, amber.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(&msg.text).size(12.0).color(amber)).wrap());
            });
        return;
    }

    let is_user = msg.role == ChatRole::User;
    let fill = if is_user { ui.visuals().selection.bg_fill.gamma_multiply(0.26) } else { ui.visuals().faint_bg_color };
    let border = if is_user {
        Stroke::new(1.0, ui.visuals().selection.bg_fill.gamma_multiply(0.55))
    } else {
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
    };

    Frame::NONE.fill(fill).stroke(border).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);

        let who = if is_user { tl!("You (latest)") } else { tl!("DeckCraft AI (latest)") };
        let header = if compact {
            who
        } else if is_user {
            tl!("You")
        } else {
            tl!("DeckCraft AI")
        };
        ui.label(RichText::new(header).size(11.5).strong().weak());
        if !msg.attachment_names.is_empty() {
            ui.label(RichText::new(format!("📎 {}", msg.attachment_names.join(", "))).small().weak());
        }
        let body = if compact { compact_preview(&msg.text, 240) } else { msg.text.clone() };
        ui.add(Label::new(RichText::new(body).size(12.5)).wrap().selectable(true));

        if !msg.actions.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let action_count = msg.actions.len() as u64;
                let toggle_text = if msg.actions_expanded {
                    tn(action_count, "Hide 1 action", "Hide {n} actions")
                } else {
                    tn(action_count, "View 1 action", "View {n} actions")
                };
                if ui.small_button(toggle_text).clicked() {
                    msg.actions_expanded = !msg.actions_expanded;
                }
                if msg.undo_turn.as_ref().is_some_and(|u| !u.committed_entry_docs.is_empty()) {
                    let tip = if can_undo {
                        tl!("Undo only the changes applied in this turn")
                    } else {
                        tl!("Unavailable after later edits, undo/redo, or switching presentations")
                    };
                    if ui.add_enabled(can_undo, egui::Button::new(tl!("Undo Turn")).small()).on_hover_text(tip).clicked() {
                        *undo_msg_idx = Some(idx);
                    }
                }
            });
            if msg.actions_expanded {
                draw_action_details(ui, idx, msg);
            }
        }
    });
}

fn draw_action_details(ui: &mut Ui, idx: usize, msg: &ChatMessage) {
    ui.push_id(idx, |ui| {
        for action in &msg.actions {
            let mark = if action.ok { "✓" } else { "✗" };
            let color = if action.ok { Color32::from_rgb(46, 163, 111) } else { Color32::from_rgb(216, 63, 107) };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(mark).small().color(color));
                ui.label(RichText::new(&action.id).small().strong());
                ui.add(Label::new(RichText::new(&action.params_summary).small().weak()).wrap());
            });
            if !action.ok {
                ui.add(Label::new(RichText::new(&action.detail).small().color(color)).wrap());
            }
        }
    });
}

fn draw_pending_approvals(app: &mut SlideApp, ui: &mut Ui) {
    if app.assistant.pending_approvals.is_empty() {
        return;
    }
    let (approval_id, command_id, target_path, target_slide_num, params_summary, sanitized_pretty, mut expanded) = {
        let approval = &app.assistant.pending_approvals[0];
        let target_path = approval_target_path(&approval.params).map(str::to_owned);
        #[cfg(not(target_arch = "wasm32"))]
        let target_slide_num = approval.target_slide.map(|(_, idx)| idx + 1);
        #[cfg(target_arch = "wasm32")]
        let target_slide_num: Option<usize> = None;
        let pretty = serde_json::to_string_pretty(&sanitize_params_for_display(&approval.params)).unwrap_or_else(|_| approval.params_summary.clone());
        (approval.id, approval.command_id.clone(), target_path, target_slide_num, approval.params_summary.clone(), pretty, approval.params_expanded)
    };
    let amber = Color32::from_rgb(218, 145, 25);
    let mut action_choice: Option<bool> = None;
    Frame::NONE
        .fill(amber.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, amber.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = fmt(tl!("Approval required: `{cmd}`"), &[("cmd", &command_id)]);
            ui.add(Label::new(RichText::new(title).small().strong().color(amber)).wrap());
            if let Some(path) = &target_path {
                let target_line = fmt(tl!("Target: {path}"), &[("path", path)]);
                ui.add(Label::new(RichText::new(target_line).small()).wrap().selectable(true));
            } else {
                ui.add(Label::new(RichText::new(&params_summary).small().weak()).wrap().selectable(true));
            }
            if let Some(slide_num) = target_slide_num {
                let slide_line = fmt(tl!("Slide: {num}"), &[("num", &slide_num.to_string())]);
                ui.add(Label::new(RichText::new(slide_line).small().weak()).wrap().selectable(true));
            }
            let toggle_label = if expanded { tl!("Hide parameters") } else { tl!("View parameters") };
            if ui.small_button(toggle_label).clicked() {
                expanded = !expanded;
            }
            if expanded {
                ui.add(Label::new(RichText::new(&sanitized_pretty).small().monospace().weak()).wrap().selectable(true));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(tl!("Approve & Run")).clicked() {
                    action_choice = Some(true);
                }
                if ui.small_button(tl!("Decline")).clicked() {
                    action_choice = Some(false);
                }
            });
        });
    if let Some(first) = app.assistant.pending_approvals.first_mut()
        && first.id == approval_id
    {
        first.params_expanded = expanded;
    }
    if let Some(approve) = action_choice {
        run_pending_approval(app, approval_id, approve);
    }
}

fn draw_composer(app: &mut SlideApp, ui: &mut Ui) {
    if let Some(sel_desc) = describe_selection(&app.session) {
        let accent = Color32::from_rgb(46, 111, 216);
        Frame::NONE
            .fill(accent.gamma_multiply(0.12))
            .stroke(Stroke::new(1.0, accent.gamma_multiply(0.4)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut app.assistant.focus_on_selection, "");
                    let target_text = fmt(tl!("Target selection: {selection}"), &[("selection", &sel_desc)]);
                    ui.add(Label::new(RichText::new(target_text).small().strong()).wrap());
                });
            });
    }

    if !app.assistant.attachments.is_empty() {
        let mut remove_idx: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            for (idx, att) in app.assistant.attachments.iter().enumerate() {
                let kind_icon = if att.is_image { "🖼" } else { "📄" };
                if ui.small_button(format!("{kind_icon} {}  ✕", att.name)).on_hover_text(tl!("Remove attachment")).clicked() {
                    remove_idx = Some(idx);
                }
            }
        });
        if let Some(idx) = remove_idx {
            app.assistant.attachments.remove(idx);
        }
    }

    if app.assistant.pending_attachment_loads > 0 {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.add(Label::new(RichText::new(tl!("Loading attachment…")).small().weak()).wrap());
        });
    }

    if app.assistant.busy {
        let secs = app.assistant.elapsed_secs().unwrap_or(0.0);
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.add(Label::new(RichText::new(format!("{} ({secs:.1}s)", app.assistant.status_text)).small()).wrap());
            if ui.small_button(tl!("Stop")).clicked() {
                app.assistant.stop_run();
            }
        });
    }

    // Native craft TextField registers OwnerClass::Text so typing 'f', Space, Tab, etc.
    // never triggers DeckCraft's fullscreen/chrome shortcuts or slide text editing.
    let out = TextField::new(Word::plain(tl!("Message DeckCraft AI")), Bind::bound(&mut app.assistant.input))
        .id_salt("ai_assistant_prompt_field")
        .placeholder(tl!("Ask AI to create slides, edit selection, add transitions…"))
        .lines(3)
        .max_lines(5)
        .wraps()
        .limit(None)
        .keeps_on_escape()
        .submits()
        .submit_key(SubmitKey::Enter)
        .sizing(Sizing::FillWidth)
        .show(ui);

    let loading_attachments = app.assistant.pending_attachment_loads > 0;
    let submit_via_enter = out.submitted && !out.submit_mods.shift && !app.assistant.busy && !loading_attachments;
    let mut should_send = submit_via_enter;

    ui.horizontal(|ui| {
        let can_attach = cfg!(not(target_arch = "wasm32"));
        let attach_tip = if can_attach {
            tl!("Attach an image, markdown, text, CSV, or JSON file")
        } else {
            tl!("File attachments are available in the desktop app.")
        };
        if ui.add_enabled(can_attach, egui::Button::new(tl!("+ File / Image"))).on_hover_text(attach_tip).clicked() {
            app.assistant.attach_via_dialog(ui.ctx());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let has_content = !app.assistant.input.trim().is_empty() || !app.assistant.attachments.is_empty();
            let can_send = !app.assistant.busy && !loading_attachments && has_content;
            if ui.add_enabled(can_send, egui::Button::new(tl!("Send")).min_size(egui::vec2(64.0, 26.0))).clicked() {
                should_send = true;
            }
        });
    });

    if should_send {
        let prompt = app.assistant.input.clone();
        let ctx = ui.ctx().clone();
        if submit_prompt(app, &ctx, prompt) {
            app.assistant.input.clear();
        }
    }
}
