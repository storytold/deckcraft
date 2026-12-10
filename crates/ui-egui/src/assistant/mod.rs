//! Built-in AI Assistant: multi-API profiles, auto-failover, file/image attachments, and presentation command loop.

pub mod client;
pub mod context;
pub mod discovery;

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{self, Receiver, Sender};

#[cfg(not(target_arch = "wasm32"))]
use serde_json::Value;
use serde_json::json;
#[cfg(not(target_arch = "wasm32"))]
use web_time::Instant;

use crate::SlideApp;
use crate::i18n::fmt;

use client::AttachmentPayload;
#[cfg(not(target_arch = "wasm32"))]
use client::PromptMessage;
use discovery::{
    ApiConnection, AssistantConfig, CandidateTarget, DetectedEndpoint, ModelEntry, ProviderKind, ResolvedTarget, pick_best_model,
    resolve_candidate_chain, resolve_connection,
};
#[cfg(not(target_arch = "wasm32"))]
use discovery::{fetch_live_models, scan_device};

#[cfg(not(target_arch = "wasm32"))]
use context::{PlannerTurn, build_snapshot, parse_planner_turn, system_prompt};

#[cfg(not(target_arch = "wasm32"))]
const MAX_AGENT_STEPS: usize = 4;
#[cfg(not(target_arch = "wasm32"))]
const MAX_TEXT_ATTACHMENT_BYTES: usize = 64 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_IMAGE_ATTACHMENT_BYTES: usize = 12 * 1024 * 1024;

/// Role of a message in the assistant chat log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRole {
    User,
    Assistant,
    Notice,
}

/// One DeckCraft command executed by the assistant and its outcome.
#[derive(Clone, Debug)]
pub struct ActionLog {
    pub id: String,
    pub params_summary: String,
    pub ok: bool,
    pub detail: String,
}

/// A single chat entry displayed in the AI Assistant panel.
#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
    pub attachment_names: Vec<String>,
    pub actions: Vec<ActionLog>,
    pub actions_expanded: bool,
    pub undo_steps: usize,
}

/// Draft editor state inside the "AI Connections & Models" modal window.
#[derive(Clone, Debug)]
pub struct ConnectionDraft {
    pub editing_id: Option<u64>,
    pub edit_nonce: u64,
    pub name: String,
    pub provider: ProviderKind,
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub custom_cli_path: String,
    pub show_key: bool,
    pub custom_model_mode: bool,
    pub model_filter: String,
}

impl Default for ConnectionDraft {
    fn default() -> Self {
        Self {
            editing_id: None,
            edit_nonce: 0,
            name: String::new(),
            provider: ProviderKind::Gemini,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            custom_cli_path: String::new(),
            show_key: false,
            custom_model_mode: false,
            model_filter: String::new(),
        }
    }
}

impl ConnectionDraft {
    /// Populates the editor from an existing saved connection with a fresh widget identity nonce.
    pub fn from_connection(c: &ApiConnection, nonce: u64) -> Self {
        Self {
            editing_id: Some(c.id),
            edit_nonce: nonce,
            name: c.name.clone(),
            provider: c.provider,
            api_key: c.api_key.clone(),
            base_url: c.base_url.clone(),
            model: c.model.clone(),
            custom_cli_path: c.custom_cli_path.clone(),
            show_key: false,
            custom_model_mode: false,
            model_filter: String::new(),
        }
    }

    /// Converts the draft into an `ApiConnection` using `id`.
    pub fn to_connection(&self, id: u64, enabled: bool) -> ApiConnection {
        ApiConnection {
            id,
            name: self.name.trim().to_owned(),
            provider: self.provider,
            api_key: self.api_key.trim().to_owned(),
            base_url: self.base_url.trim().to_owned(),
            model: self.model.trim().to_owned(),
            custom_cli_path: self.custom_cli_path.trim().to_owned(),
            enabled,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum WorkerEvent {
    DiscoveryDone(Vec<DetectedEndpoint>),
    ModelsFetched { cache_key: String, result: Result<Vec<ModelEntry>, String> },
    TestDone(Result<String, String>),
    LlmReply { step: usize, resolved_target: ResolvedTarget, failovers: Vec<String>, result: Result<PlannerTurn, String> },
}

#[cfg(not(target_arch = "wasm32"))]
struct ActiveRun {
    step: usize,
    conversation: Vec<PromptMessage>,
    attachments: Vec<AttachmentPayload>,
    actions: Vec<ActionLog>,
    undo_steps: usize,
    started_at: Instant,
}

/// State owned by `SlideApp` for the built-in AI Assistant.
pub struct AssistantState {
    pub config: AssistantConfig,
    pub detected: Vec<DetectedEndpoint>,
    pub model_cache: Vec<(String, Vec<ModelEntry>)>,
    pub fetching_models: bool,
    pub models_error: Option<String>,
    pub scan_in_progress: bool,
    pub has_scanned: bool,
    pub api_window_open: bool,
    pub history_window_open: bool,
    pub priority_help_open: bool,
    pub draft: ConnectionDraft,
    pub test_result: Option<Result<String, String>>,
    pub input: String,
    pub attachments: Vec<AttachmentPayload>,
    pub focus_on_selection: bool,
    pub messages: Vec<ChatMessage>,
    pub busy: bool,
    pub status_text: String,
    #[cfg(not(target_arch = "wasm32"))]
    active_run: Option<ActiveRun>,
    #[cfg(not(target_arch = "wasm32"))]
    tx: Sender<WorkerEvent>,
    #[cfg(not(target_arch = "wasm32"))]
    rx: Receiver<WorkerEvent>,
}

impl Default for AssistantState {
    fn default() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let (tx, rx) = mpsc::channel();
        let config = load_config().migrate_legacy();
        Self {
            config,
            detected: Vec::new(),
            model_cache: Vec::new(),
            fetching_models: false,
            models_error: None,
            scan_in_progress: false,
            has_scanned: false,
            api_window_open: false,
            history_window_open: false,
            priority_help_open: false,
            draft: ConnectionDraft::default(),
            test_result: None,
            input: String::new(),
            attachments: Vec::new(),
            focus_on_selection: true,
            messages: Vec::new(),
            busy: false,
            status_text: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            active_run: None,
            #[cfg(not(target_arch = "wasm32"))]
            tx,
            #[cfg(not(target_arch = "wasm32"))]
            rx,
        }
    }
}

impl AssistantState {
    /// Ordered candidate targets for requests and header badge display.
    pub fn candidates(&self) -> Vec<CandidateTarget> {
        resolve_candidate_chain(&self.config, &self.detected, &self.model_cache)
    }

    /// Cached models for a given resolved target's cache key, or detected CLI/Ollama models.
    pub fn cached_models_for(&self, target: &ResolvedTarget) -> Vec<ModelEntry> {
        let key = target.cache_key();
        if let Some((_, list)) = self.model_cache.iter().find(|(k, _)| k == &key)
            && !list.is_empty()
        {
            return list.clone();
        }
        if let ResolvedTarget::OpenCodeCli { .. } = target
            && let Some(oc) = self.detected.iter().find(|d| d.kind == ProviderKind::OpenCodeCli)
        {
            return oc.models.iter().map(ModelEntry::simple).collect();
        }
        if matches!(target.provider_kind(), ProviderKind::Ollama | ProviderKind::CustomOpenAi)
            && let Some(ep) = self.detected.iter().find(|d| d.kind == target.provider_kind() && !d.models.is_empty())
        {
            return ep.models.iter().map(ModelEntry::simple).collect();
        }
        Vec::new()
    }

    /// Models currently loaded for the connection draft in the API & Models window.
    pub fn draft_models(&self) -> Vec<ModelEntry> {
        let conn = self.draft.to_connection(0, true);
        let Ok(target) = resolve_connection(&conn, &self.detected, &[]) else {
            return Vec::new();
        };
        self.cached_models_for(&target)
    }

    /// Resolved default model preview for the connection draft.
    pub fn draft_default_model(&self) -> String {
        let models = self.draft_models();
        pick_best_model(self.draft.provider, &models).unwrap_or_else(|| self.draft.provider.default_model().to_owned())
    }

    /// Whether at least one AI provider/endpoint is currently ready for requests.
    pub fn has_active_connection(&self) -> bool {
        !self.candidates().is_empty()
    }

    /// Short header badge showing the active connection or auto mode.
    pub fn active_badge(&self) -> String {
        let candidates = self.candidates();
        if let Some(first) = candidates.first() {
            if self.config.active_connection_id.is_none() {
                fmt(tl!("Auto · {target}"), &[("target", &first.target.badge())])
            } else if self.config.auto_failover && candidates.len() > 1 {
                fmt(tl!("{target} (+{count} backup)"), &[("target", &first.target.badge()), ("count", &(candidates.len() - 1).to_string())])
            } else {
                first.target.badge()
            }
        } else {
            tl!("No AI Connected · Click API & Models").to_owned()
        }
    }

    /// Elapsed seconds of the current active run, if busy.
    pub fn elapsed_secs(&self) -> Option<f32> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active_run.as_ref().map(|r| r.started_at.elapsed().as_secs_f32())
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    /// Persists the current AI assistant settings to disk.
    pub fn save(&self) {
        save_config(&self.config);
    }

    /// Scans the device for OpenCode CLI, Ollama, LM Studio, and env API keys.
    pub fn start_scan(&mut self, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            self.has_scanned = true;
            self.scan_in_progress = false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.scan_in_progress {
                return;
            }
            self.scan_in_progress = true;
            self.has_scanned = true;
            let custom_path = self.draft.custom_cli_path.clone();
            let tx = self.tx.clone();
            let wake = ctx.clone();
            spawn_job(move || {
                let found = scan_device(&custom_path);
                let _ = tx.send(WorkerEvent::DiscoveryDone(found));
                wake.request_repaint();
            });
        }
    }

    /// Fetches all accessible models for the current draft inside the API & Models window.
    pub fn fetch_draft_models(&mut self, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            self.fetching_models = false;
            self.models_error = Some(tl!("Live model fetching is available in the desktop app.").to_owned());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let conn = self.draft.to_connection(0, true);
            let target = match resolve_connection(&conn, &self.detected, &[]) {
                Ok(t) => t,
                Err(e) => {
                    self.models_error = Some(e);
                    return;
                }
            };
            if self.fetching_models {
                return;
            }
            self.fetching_models = true;
            self.models_error = None;
            let cache_key = target.cache_key();
            let tx = self.tx.clone();
            let wake = ctx.clone();
            spawn_job(move || {
                let result = fetch_live_models(&target);
                let _ = tx.send(WorkerEvent::ModelsFetched { cache_key, result });
                wake.request_repaint();
            });
        }
    }

    /// Tests the current draft connection (fetching live models first if Default is selected).
    pub fn test_draft_connection(&mut self, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            self.test_result = Some(Err(tl!("AI connection testing is available in the desktop app.").to_owned()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let conn = self.draft.to_connection(0, true);
            let target = match resolve_connection(&conn, &self.detected, &self.draft_models()) {
                Ok(t) => t,
                Err(e) => {
                    self.test_result = Some(Err(e));
                    return;
                }
            };
            let use_auto_best = self.draft.model.trim().is_empty();
            let cached = self.cached_models_for(&target);
            self.test_result = Some(Ok(tl!("Fetching live models and testing connection…").to_owned()));
            let tx = self.tx.clone();
            let wake = ctx.clone();
            spawn_job(move || {
                let effective = resolve_live_target(target, use_auto_best, &cached, &tx);
                let msgs = vec![PromptMessage {
                    role: "user",
                    content: "Reply with ONLY the JSON object: {\"ok\": true}".to_owned(),
                    attachments: Vec::new(),
                }];
                let res = client::complete(&effective, "Return only valid JSON.", &msgs)
                    .map(|_| fmt(tl!("Connected to {target}"), &[("target", &effective.badge())]))
                    .map_err(|e| e.message);
                let _ = tx.send(WorkerEvent::TestDone(res));
                wake.request_repaint();
            });
        }
    }

    /// Saves the current draft as a new or updated connection, then resets the form back to Add mode.
    pub fn save_draft_connection(&mut self) -> u64 {
        let id = match self.draft.editing_id {
            Some(existing) => existing,
            None => self.config.alloc_id(),
        };
        let enabled = self.config.connections.iter().find(|c| c.id == id).is_none_or(|c| c.enabled);
        let conn = self.draft.to_connection(id, enabled);
        if let Some(slot) = self.config.connections.iter_mut().find(|c| c.id == id) {
            *slot = conn;
        } else {
            self.config.connections.push(conn);
        }
        let next_nonce = self.draft.edit_nonce.wrapping_add(1);
        self.draft = ConnectionDraft { edit_nonce: next_nonce, ..Default::default() };
        self.test_result = None;
        self.models_error = None;
        self.save();
        id
    }

    /// Resets the editor draft to a blank "Add New API Connection" state with a fresh field nonce.
    pub fn reset_draft(&mut self) {
        let next_nonce = self.draft.edit_nonce.wrapping_add(1);
        self.draft = ConnectionDraft { edit_nonce: next_nonce, ..Default::default() };
        self.test_result = None;
        self.models_error = None;
    }

    /// Path on this PC where the user's APIs are stored locally.
    pub fn local_storage_path() -> String {
        #[cfg(not(target_arch = "wasm32"))]
        {
            config_file_path().map(|p| p.display().to_string()).unwrap_or_else(|| tl!("Local app data").to_owned())
        }
        #[cfg(target_arch = "wasm32")]
        {
            tl!("Browser web session (settings stay local in memory)").to_owned()
        }
    }

    /// Opens a native file dialog to attach an image, text, markdown, CSV, or JSON file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn attach_via_dialog(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .set_title(tl!("Attach Images or Files for DeckCraft AI"))
            .add_filter(tl!("Images & Documents"), &["png", "jpg", "jpeg", "webp", "gif", "txt", "md", "csv", "json", "xml"])
            .pick_files()
        else {
            return;
        };
        for path in paths {
            if let Ok(att) = read_attachment(&path) {
                self.attachments.push(att);
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn attach_via_dialog(&mut self) {}

    /// Cancels the currently running assistant turn.
    pub fn stop_run(&mut self) {
        self.busy = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active_run = None;
        }
        self.status_text.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_attachment(path: &Path) -> Result<AttachmentPayload, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_owned());
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    };
    let bytes = std::fs::read(path).map_err(|e| format!("Failed reading {name}: {e}"))?;
    if let Some(mime) = mime {
        if bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
            return Err(format!("{name} exceeds 12 MB image limit"));
        }
        Ok(AttachmentPayload {
            name,
            mime: mime.to_owned(),
            is_image: true,
            base64_data: deckcraft_engine::cmd::base64_encode(&bytes),
            text_excerpt: String::new(),
        })
    } else {
        let slice = &bytes[..bytes.len().min(MAX_TEXT_ATTACHMENT_BYTES)];
        let mut text = String::from_utf8_lossy(slice).into_owned();
        if bytes.len() > MAX_TEXT_ATTACHMENT_BYTES {
            text.push_str("\n…[truncated]");
        }
        Ok(AttachmentPayload { name, mime: "text/plain".to_owned(), is_image: false, base64_data: String::new(), text_excerpt: text })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_live_target(target: ResolvedTarget, use_auto_best: bool, cached_models: &[ModelEntry], tx: &Sender<WorkerEvent>) -> ResolvedTarget {
    let cache_key = target.cache_key();
    if !cached_models.is_empty() {
        if use_auto_best && let Some(best) = pick_best_model(target.provider_kind(), cached_models) {
            return target.with_model(best);
        }
        return target;
    }
    if let Ok(live) = fetch_live_models(&target) {
        let chosen = if use_auto_best { pick_best_model(target.provider_kind(), &live) } else { None };
        let _ = tx.send(WorkerEvent::ModelsFetched { cache_key, result: Ok(live) });
        if let Some(best) = chosen {
            return target.with_model(best);
        }
    }
    target
}

/// Starts a user prompt against the active presentation (creating one if none is open).
pub(crate) fn submit_prompt(app: &mut SlideApp, ctx: &egui::Context, prompt_text: String) {
    let prompt = prompt_text.trim().to_owned();
    if (prompt.is_empty() && app.assistant.attachments.is_empty()) || app.assistant.busy {
        return;
    }
    if app.session.active().is_none() {
        let _ = app.run("file.new", json!({}));
        app.close_backstage();
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        let attachments = std::mem::take(&mut app.assistant.attachments);
        let attachment_names: Vec<String> = attachments.iter().map(|a| a.name.clone()).collect();
        let display_prompt = if prompt.is_empty() { fmt(tl!("Attached: {names}"), &[("names", &attachment_names.join(", "))]) } else { prompt };
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: display_prompt,
            attachment_names,
            actions: Vec::new(),
            actions_expanded: false,
            undo_steps: 0,
        });
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::Assistant,
            text: tl!("AI Assistant network requests are available in the desktop app.").to_owned(),
            attachment_names: Vec::new(),
            actions: Vec::new(),
            actions_expanded: false,
            undo_steps: 0,
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let candidates = app.assistant.candidates();
        let Some(first) = candidates.first().cloned() else {
            app.assistant.messages.push(ChatMessage {
                role: ChatRole::Assistant,
                text: tl!(
                    "No AI connection is configured yet. Click 'API & Models' to add Gemini, OpenRouter, Groq, OpenAI, or use OpenCode/Ollama."
                )
                .to_owned(),
                attachment_names: Vec::new(),
                actions: Vec::new(),
                actions_expanded: false,
                undo_steps: 0,
            });
            app.assistant.api_window_open = true;
            return;
        };

        let attachments = std::mem::take(&mut app.assistant.attachments);
        let attachment_names: Vec<String> = attachments.iter().map(|a| a.name.clone()).collect();
        let display_prompt =
            if prompt.is_empty() { fmt(tl!("Attached: {names}"), &[("names", &attachment_names.join(", "))]) } else { prompt.clone() };

        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: display_prompt,
            attachment_names,
            actions: Vec::new(),
            actions_expanded: false,
            undo_steps: 0,
        });

        let snapshot = build_snapshot(&mut app.session, app.assistant.focus_on_selection, &attachments);
        let mut conversation = build_history(&app.assistant.messages);
        conversation.push(PromptMessage {
            role: "user",
            content: format!("USER REQUEST:\n{prompt}\n\nPRESENTATION STATE (JSON):\n{snapshot}"),
            attachments: attachments.clone(),
        });

        app.assistant.busy = true;
        app.assistant.status_text = fmt(tl!("Thinking with {target}…"), &[("target", &first.target.badge())]);
        let model_cache = app.assistant.model_cache.clone();
        app.assistant.active_run = Some(ActiveRun {
            step: 0,
            conversation: conversation.clone(),
            attachments,
            actions: Vec::new(),
            undo_steps: 0,
            started_at: Instant::now(),
        });

        dispatch_llm_step(&app.assistant.tx, ctx, candidates, model_cache, 0, conversation);
    }
}

/// Polls background AI events on each frame and applies returned DeckCraft commands on the UI thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn tick(app: &mut SlideApp, ctx: &egui::Context) {
    while let Ok(ev) = app.assistant.rx.try_recv() {
        match ev {
            WorkerEvent::DiscoveryDone(found) => {
                app.assistant.detected = found;
                app.assistant.scan_in_progress = false;
            }
            WorkerEvent::ModelsFetched { cache_key, result } => {
                app.assistant.fetching_models = false;
                match result {
                    Ok(models) => {
                        if let Some(slot) = app.assistant.model_cache.iter_mut().find(|(k, _)| k == &cache_key) {
                            slot.1 = models;
                        } else {
                            app.assistant.model_cache.push((cache_key, models));
                        }
                        app.assistant.models_error = None;
                    }
                    Err(err) => {
                        app.assistant.models_error = Some(err);
                    }
                }
            }
            WorkerEvent::TestDone(res) => {
                app.assistant.test_result = Some(res);
            }
            WorkerEvent::LlmReply { step, resolved_target, failovers, result } => {
                for notice in failovers {
                    app.assistant.messages.push(ChatMessage {
                        role: ChatRole::Notice,
                        text: notice,
                        attachment_names: Vec::new(),
                        actions: Vec::new(),
                        actions_expanded: false,
                        undo_steps: 0,
                    });
                }
                handle_llm_reply(app, ctx, step, resolved_target, result);
            }
        }
    }
    if app.assistant.busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn tick(_app: &mut SlideApp, _ctx: &egui::Context) {}

#[cfg(not(target_arch = "wasm32"))]
fn handle_llm_reply(app: &mut SlideApp, ctx: &egui::Context, step: usize, resolved_target: ResolvedTarget, result: Result<PlannerTurn, String>) {
    let Some(mut active) = app.assistant.active_run.take() else {
        return;
    };
    if active.step != step {
        app.assistant.active_run = Some(active);
        return;
    }

    match result {
        Err(err) => {
            app.assistant.busy = false;
            app.assistant.status_text.clear();
            app.assistant.messages.push(ChatMessage {
                role: ChatRole::Assistant,
                text: fmt(tl!("AI Error: {error}"), &[("error", &err)]),
                attachment_names: Vec::new(),
                actions: active.actions,
                actions_expanded: false,
                undo_steps: active.undo_steps,
            });
        }
        Ok(turn) => {
            let exec_report = execute_turn_commands(app, &turn, &mut active);
            let mut inspected = Vec::new();
            for slide_idx in &turn.inspect_slides {
                if let Ok(detail) = app.session.execute("slide.inspect", &json!({"index": slide_idx})) {
                    inspected.push(json!({"slide": slide_idx, "detail": detail}));
                }
            }

            let needs_followup = (!turn.done || !turn.inspect_slides.is_empty() || exec_report.had_error) && step + 1 < MAX_AGENT_STEPS;
            if needs_followup {
                let next_step = step + 1;
                active.step = next_step;
                let summary_json = serde_json::to_string_pretty(&json!({
                    "executed_commands": exec_report.results,
                    "inspected_slides": inspected,
                    "current_slide": app.session.active().map(|d| d.selection.slide).unwrap_or(0),
                }))
                .unwrap_or_default();
                active.conversation.push(PromptMessage { role: "assistant", content: turn.message.clone(), attachments: Vec::new() });
                active.conversation.push(PromptMessage {
                    role: "user",
                    content: format!("EXECUTION RESULTS:\n{summary_json}\n\nFinish or issue follow-up commands."),
                    attachments: Vec::new(),
                });
                let candidates = vec![CandidateTarget { target: resolved_target.clone(), auto_select_best_model: false }];
                let conv = active.conversation.clone();
                let cache = app.assistant.model_cache.clone();
                app.assistant.status_text =
                    fmt(tl!("Running step {step} with {target}…"), &[("step", &(next_step + 1).to_string()), ("target", &resolved_target.badge())]);
                app.assistant.active_run = Some(active);
                #[cfg(not(target_arch = "wasm32"))]
                dispatch_llm_step(&app.assistant.tx, ctx, candidates, cache, next_step, conv);
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (ctx, candidates, conv, cache);
                }
            } else {
                app.assistant.busy = false;
                app.assistant.status_text.clear();
                let final_text = if turn.message.trim().is_empty() {
                    if active.actions.is_empty() {
                        tl!("Done.").to_owned()
                    } else {
                        fmt(tl!("Applied {count} changes."), &[("count", &active.actions.len().to_string())])
                    }
                } else {
                    turn.message
                };
                app.assistant.messages.push(ChatMessage {
                    role: ChatRole::Assistant,
                    text: final_text,
                    attachment_names: Vec::new(),
                    actions: active.actions,
                    actions_expanded: false,
                    undo_steps: active.undo_steps,
                });
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct ExecReport {
    results: Vec<Value>,
    had_error: bool,
}

#[cfg(not(target_arch = "wasm32"))]
fn execute_turn_commands(app: &mut SlideApp, turn: &PlannerTurn, active: &mut ActiveRun) -> ExecReport {
    let mut results = Vec::new();
    let mut had_error = false;
    for cmd in &turn.commands {
        let mut params = if cmd.params.is_null() { json!({}) } else { cmd.params.clone() };
        inject_attachment_data(&cmd.id, &mut params, &active.attachments);
        let summary = summarize_params(&params);
        match app.run(&cmd.id, params) {
            Ok(val) => {
                if is_mutating_command(&cmd.id) {
                    active.undo_steps += 1;
                }
                let detail = summarize_value(&val);
                active.actions.push(ActionLog { id: cmd.id.clone(), params_summary: summary, ok: true, detail });
                results.push(json!({"id": cmd.id, "ok": true, "result": val}));
            }
            Err(err) => {
                had_error = true;
                active.actions.push(ActionLog { id: cmd.id.clone(), params_summary: summary, ok: false, detail: err.clone() });
                results.push(json!({"id": cmd.id, "ok": false, "error": err}));
            }
        }
    }
    ExecReport { results, had_error }
}

#[cfg(not(target_arch = "wasm32"))]
fn inject_attachment_data(cmd_id: &str, params: &mut Value, attachments: &[AttachmentPayload]) {
    if let Some(idx) = params.get("attach_index").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok())
        && let Some(att) = attachments.get(idx)
        && att.is_image
        && let Some(obj) = params.as_object_mut()
    {
        obj.remove("attach_index");
        if cmd_id == "shape.fill" {
            obj.insert("picture".to_owned(), json!(att.base64_data));
        } else {
            obj.insert("data".to_owned(), json!(att.base64_data));
            obj.entry("name").or_insert_with(|| json!(att.name));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_mutating_command(id: &str) -> bool {
    !matches!(
        id,
        "file.info"
            | "slide.inspect"
            | "slide.go"
            | "slide.next"
            | "slide.previous"
            | "slide.first"
            | "slide.last"
            | "design.themes"
            | "transition.list"
            | "animation.list"
            | "shape.presets"
            | "insert.icons"
            | "text.get"
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn summarize_params(v: &Value) -> String {
    let mut sanitized = v.clone();
    if let Some(obj) = sanitized.as_object_mut()
        && obj.contains_key("data")
    {
        obj.insert("data".to_owned(), json!("<image bytes>"));
    }
    let raw = serde_json::to_string(&sanitized).unwrap_or_default();
    truncate_chars(&raw, 72)
}

#[cfg(not(target_arch = "wasm32"))]
fn summarize_value(v: &Value) -> String {
    if v.is_null() {
        return "OK".to_owned();
    }
    let raw = serde_json::to_string(v).unwrap_or_default();
    truncate_chars(&raw, 96)
}

#[cfg(not(target_arch = "wasm32"))]
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let head: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn build_history(messages: &[ChatMessage]) -> Vec<PromptMessage> {
    let recent: Vec<&ChatMessage> = messages.iter().filter(|m| m.role != ChatRole::Notice).rev().take(7).collect();
    let mut out = Vec::new();
    for msg in recent.into_iter().rev().skip_last_one() {
        let role = match msg.role {
            ChatRole::User => "user",
            ChatRole::Assistant | ChatRole::Notice => "assistant",
        };
        out.push(PromptMessage { role, content: msg.text.clone(), attachments: Vec::new() });
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
trait SkipLastOne<T> {
    fn skip_last_one(self) -> Vec<T>;
}

#[cfg(not(target_arch = "wasm32"))]
impl<I, T> SkipLastOne<T> for I
where
    I: Iterator<Item = T>,
{
    fn skip_last_one(self) -> Vec<T> {
        let mut v: Vec<T> = self.collect();
        let _ = v.pop();
        v
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn dispatch_llm_step(
    tx: &Sender<WorkerEvent>,
    ctx: &egui::Context,
    candidates: Vec<CandidateTarget>,
    model_cache: Vec<(String, Vec<ModelEntry>)>,
    step: usize,
    conversation: Vec<PromptMessage>,
) {
    let tx = tx.clone();
    let wake = ctx.clone();
    spawn_job(move || {
        let mut failovers = Vec::new();
        let mut last_err = tl!("No available AI providers.").to_owned();
        let mut chosen_target = candidates.first().map(|c| c.target.clone()).unwrap_or(ResolvedTarget::OpenAiCompatible {
            display_name: "AI".to_owned(),
            base_url: String::new(),
            api_key: None,
            model: String::new(),
            is_openrouter: false,
        });

        for idx in 0..candidates.len() {
            let cand = &candidates[idx];
            let cached = model_cache.iter().find(|(k, _)| k == &cand.target.cache_key()).map(|(_, list)| list.as_slice()).unwrap_or(&[]);
            let effective = resolve_live_target(cand.target.clone(), cand.auto_select_best_model, cached, &tx);
            chosen_target = effective.clone();
            match client::complete(&effective, system_prompt(), &conversation) {
                Ok(raw) => {
                    let turn = parse_planner_turn(&raw);
                    let _ = tx.send(WorkerEvent::LlmReply { step, resolved_target: effective, failovers, result: Ok(turn) });
                    wake.request_repaint();
                    return;
                }
                Err(err) => {
                    last_err = err.message.clone();
                    if err.failover_eligible && idx + 1 < candidates.len() {
                        let next_cand = &candidates[idx + 1];
                        let err_preview = truncate_chars(&err.message, 90);
                        failovers.push(fmt(
                            tl!("⚡ {from} failed ({error}) — automatically switched to {to}."),
                            &[("from", &effective.badge()), ("error", &err_preview), ("to", &next_cand.target.badge())],
                        ));
                        continue;
                    }
                    break;
                }
            }
        }

        let _ = tx.send(WorkerEvent::LlmReply { step, resolved_target: chosen_target, failovers, result: Err(last_err) });
        wake.request_repaint();
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_job(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("deckcraft-ai".into()).spawn(f);
}

#[cfg(not(target_arch = "wasm32"))]
fn config_file_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"));
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    base.map(|dir| dir.join("DeckCraft").join("ai_assistant.json"))
}

#[cfg(not(target_arch = "wasm32"))]
fn load_config() -> AssistantConfig {
    let Some(path) = config_file_path() else {
        return AssistantConfig::default();
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return AssistantConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn save_config(cfg: &AssistantConfig) {
    let Some(path) = config_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(target_arch = "wasm32")]
fn load_config() -> AssistantConfig {
    AssistantConfig::default()
}

#[cfg(target_arch = "wasm32")]
fn save_config(_cfg: &AssistantConfig) {}

#[cfg(test)]
mod tests {
    use super::context::parse_planner_turn;
    use super::discovery::{
        ApiConnection, AssistantConfig, DetectedEndpoint, ModelEntry, ProviderKind, infer_provider_from_key, pick_best_model, resolve_candidate_chain,
    };

    #[test]
    fn parses_fenced_planner_json() {
        let raw = "Here you go:\n```json\n{\"message\":\"Added fade\",\"commands\":[{\"id\":\"transition.set\",\"params\":{\"kind\":\"fade\"}}],\"done\":true}\n```";
        let turn = parse_planner_turn(raw);
        assert_eq!(turn.message, "Added fade");
        assert_eq!(turn.commands.len(), 1);
        assert_eq!(turn.commands[0].id, "transition.set");
        assert!(turn.done);
    }

    #[test]
    fn recognizes_gemini_aq_and_aiza_keys() {
        assert_eq!(infer_provider_from_key("AQ.Ab8RNtestq3IQ", ""), ProviderKind::Gemini);
        assert_eq!(infer_provider_from_key("AIzaSyTest123", ""), ProviderKind::Gemini);
        assert_eq!(infer_provider_from_key("sk-or-v1-abc", ""), ProviderKind::OpenRouter);
        assert_eq!(infer_provider_from_key("gsk_abc123", ""), ProviderKind::Groq);
    }

    #[test]
    fn candidate_chain_orders_active_then_backups_for_failover() {
        let cfg = AssistantConfig {
            connections: vec![
                ApiConnection {
                    id: 1,
                    name: "Gemini".into(),
                    provider: ProviderKind::Gemini,
                    api_key: "AQ.123".into(),
                    enabled: true,
                    ..Default::default()
                },
                ApiConnection {
                    id: 2,
                    name: "Groq".into(),
                    provider: ProviderKind::Groq,
                    api_key: "gsk_123".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            active_connection_id: Some(1),
            auto_failover: true,
            ..Default::default()
        };
        let detected = vec![DetectedEndpoint {
            label: "OpenCode".into(),
            kind: ProviderKind::OpenCodeCli,
            detail: "C:\\opencode-cli.exe".into(),
            models: vec!["opencode/deepseek-v4.1-flash-free".into()],
            recommended_model: "opencode/deepseek-v4.1-flash-free".into(),
        }];
        let chain = resolve_candidate_chain(&cfg, &detected, &[]);
        assert_eq!(chain.len(), 3);
        assert!(chain[0].target.badge().contains("Gemini"));
        assert!(chain[1].target.badge().contains("Groq"));
        assert!(chain[2].target.badge().contains("OpenCode"));
    }

    #[test]
    fn best_model_prefers_latest_stable_flash_over_retired_or_media() {
        let models = vec![
            ModelEntry::simple("gemini-embedding-001"),
            ModelEntry::simple("imagen-4.0-generate-001"),
            ModelEntry::simple("gemini-2.5-pro"),
            ModelEntry::simple("gemini-3.8-flash"),
            ModelEntry::simple("gemini-3.8-flash-preview"),
        ];
        assert_eq!(pick_best_model(ProviderKind::Gemini, &models).as_deref(), Some("gemini-3.8-flash"));
    }

    #[test]
    fn assistant_labels_follow_interface_language() {
        let de = crate::i18n::fixture_lang(
            "de",
            "\tNo AI Connected · Click API & Models\tKeine KI verbunden · API & Modelle öffnen\n\tAuto (Best Available)\tAutomatisch (Beste verfügbar)\n",
        );
        crate::i18n::set_current(de);
        let empty = super::AssistantState { config: AssistantConfig::default(), ..Default::default() };
        assert_eq!(empty.active_badge(), "Keine KI verbunden · API & Modelle öffnen");
        assert_eq!(ProviderKind::Auto.label(), "Automatisch (Beste verfügbar)");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }
}
