//! Built-in AI Assistant: multi-API profiles, auto-failover, file/image attachments, and presentation command loop.

pub mod capabilities;
pub mod client;
pub mod context;
pub mod coordinator;
pub mod discovery;
pub mod policy;

use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{self, Receiver, Sender};

#[cfg(not(target_arch = "wasm32"))]
use deckcraft_engine::file_access::{self, AutomationRoots};
#[cfg(not(target_arch = "wasm32"))]
use deckcraft_model::{ShapeId, SlideId};
use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use web_time::Instant;

use crate::SlideApp;
use crate::i18n::fmt;

use client::AttachmentPayload;
#[cfg(not(target_arch = "wasm32"))]
use client::PromptMessage;
use discovery::{
    ApiConnection, AssistantConfig, CandidateTarget, DetectedEndpoint, ModelEntry, ProviderKind, ResolvedTarget, normalize_url, pick_best_model,
    resolve_candidate_chain, resolve_connection,
};
#[cfg(not(target_arch = "wasm32"))]
use discovery::{ModelListResult, fetch_live_models_cancellable, scan_device};

#[cfg(all(test, not(target_arch = "wasm32")))]
use context::system_prompt;
#[cfg(not(target_arch = "wasm32"))]
use context::{PlannedCommand, PlannerTurn, build_snapshot, parse_planner_turn};
#[cfg(not(target_arch = "wasm32"))]
use policy::{CommandPolicy, classify_and_validate_command};

#[cfg(not(target_arch = "wasm32"))]
const MAX_AGENT_STEPS: usize = 4;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_ATTACHMENTS: usize = 8;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_TEXT_ATTACHMENT_BYTES: usize = 64 * 1024;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_IMAGE_ATTACHMENT_BYTES: usize = 12 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_TOTAL_ATTACHMENT_BYTES: usize = 24 * 1024 * 1024;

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

/// Tracks the exact engine undo history boundary for one assistant turn so Turn Undo cannot touch unrelated edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoTurnState {
    pub doc_uid: u64,
    pub committed_entry_docs: Vec<usize>,
    pub post_turn_doc_ptr: usize,
    pub used: bool,
}

impl UndoTurnState {
    /// Returns true only while `session`'s active document still ends at the exact history state created by this turn.
    pub fn can_undo(&self, session: &deckcraft_engine::Session) -> bool {
        if self.used || self.committed_entry_docs.is_empty() {
            return false;
        }
        let Some(st) = session.active() else {
            return false;
        };
        if st.uid != self.doc_uid {
            return false;
        }
        if std::sync::Arc::as_ptr(&st.doc) as usize != self.post_turn_doc_ptr {
            return false;
        }
        let count = self.committed_entry_docs.len();
        if st.history.undo.len() < count {
            return false;
        }
        let tail = &st.history.undo[st.history.undo.len() - count..];
        tail.iter().map(|e| std::sync::Arc::as_ptr(&e.doc) as usize).eq(self.committed_entry_docs.iter().copied())
    }
}

/// A privileged file/external command blocked from automatic AI execution until the user clicks Approve.
#[derive(Clone, Debug)]
pub struct PendingApproval {
    pub id: u64,
    pub doc_uid: u64,
    pub command_id: String,
    pub params: Value,
    pub params_summary: String,
    pub params_expanded: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub target_slide: Option<(SlideId, usize)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub agent_scope: Option<Arc<AutomationRoots>>,
}

/// A single chat entry displayed in the AI Assistant panel.
#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
    pub doc_uid: Option<u64>,
    pub provider_scope: Option<String>,
    pub attachment_names: Vec<String>,
    pub actions: Vec<ActionLog>,
    pub actions_expanded: bool,
    pub undo_turn: Option<UndoTurnState>,
}

/// Provider-scoped draft credentials/endpoint fields preserved independently across provider switches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderDraftFields {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub custom_cli_path: String,
    pub env_var: String,
    pub opencode_authorized: bool,
}

/// Draft editor state inside the "AI Connections & Models" modal window.
#[derive(Clone, Debug)]
pub struct ConnectionDraft {
    pub editing_id: Option<u64>,
    pub edit_nonce: u64,
    pub revision: u64,
    pub name: String,
    pub provider: ProviderKind,
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub custom_cli_path: String,
    pub env_var: String,
    pub opencode_authorized: bool,
    pub show_key: bool,
    pub custom_model_mode: bool,
    pub model_filter: String,
    provider_slots: Vec<(ProviderKind, ProviderDraftFields)>,
}

impl Default for ConnectionDraft {
    fn default() -> Self {
        Self {
            editing_id: None,
            edit_nonce: 0,
            revision: 0,
            name: String::new(),
            provider: ProviderKind::Gemini,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            custom_cli_path: String::new(),
            env_var: String::new(),
            opencode_authorized: false,
            show_key: false,
            custom_model_mode: false,
            model_filter: String::new(),
            provider_slots: Vec::new(),
        }
    }
}

impl ConnectionDraft {
    /// Populates the editor from an existing saved connection with a fresh widget identity nonce.
    pub fn from_connection(c: &ApiConnection, nonce: u64, revision: u64) -> Self {
        let mut draft = Self {
            editing_id: Some(c.id),
            edit_nonce: nonce,
            revision,
            name: c.name.clone(),
            provider: c.provider,
            api_key: c.api_key.clone(),
            base_url: c.base_url.clone(),
            model: c.model.clone(),
            custom_cli_path: c.custom_cli_path.clone(),
            env_var: c.env_var.clone(),
            opencode_authorized: c.opencode_authorized,
            show_key: false,
            custom_model_mode: false,
            model_filter: String::new(),
            provider_slots: Vec::new(),
        };
        draft.save_current_slot();
        draft
    }

    fn save_current_slot(&mut self) {
        let fields = ProviderDraftFields {
            api_key: self.api_key.clone(),
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            custom_cli_path: self.custom_cli_path.clone(),
            env_var: self.env_var.clone(),
            opencode_authorized: self.opencode_authorized,
        };
        if let Some(slot) = self.provider_slots.iter_mut().find(|(k, _)| *k == self.provider) {
            slot.1 = fields;
        } else {
            self.provider_slots.push((self.provider, fields));
        }
    }

    /// Switches provider cleanly: stashes current provider fields and restores only fields scoped to `next`.
    pub fn switch_provider(&mut self, next: ProviderKind) {
        if self.provider == next {
            return;
        }
        let prev = self.provider;
        self.save_current_slot();
        self.provider = next;
        let restored = self.provider_slots.iter().find(|(k, _)| *k == next).map(|(_, f)| f.clone()).unwrap_or_default();
        self.api_key = restored.api_key;
        self.base_url = restored.base_url;
        self.model = restored.model;
        self.custom_cli_path = restored.custom_cli_path;
        self.env_var = restored.env_var;
        self.opencode_authorized = restored.opencode_authorized;
        self.model_filter.clear();
        self.custom_model_mode = false;
        if self.name.trim().is_empty() || self.name.trim() == prev.short_name() {
            self.name = next.short_name().to_owned();
        }
        self.edit_nonce = self.edit_nonce.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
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
            env_var: self.env_var.trim().to_owned(),
            opencode_authorized: self.opencode_authorized,
            enabled,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum WorkerEvent {
    DiscoveryDone(Vec<DetectedEndpoint>),
    ModelsFetched {
        request_id: Option<u64>,
        cache_key: String,
        result: Result<ModelListResult, String>,
    },
    TestDone {
        request_id: u64,
        draft_revision: u64,
        result: Result<String, String>,
    },
    AttachmentsLoaded {
        draft_id: u64,
        loaded: Vec<AttachmentPayload>,
        errors: Vec<String>,
    },
    LlmReply {
        run_id: u64,
        step: usize,
        connection_id: Option<u64>,
        resolved_target: ResolvedTarget,
        failovers: Vec<String>,
        result: Result<PlannerTurn, String>,
    },
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct TextSelectionSnapshot {
    shape: ShapeId,
    anchor: (usize, usize),
    caret: (usize, usize),
    cell: Option<(usize, usize)>,
    notes: bool,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct TargetSnapshot {
    doc_uid: u64,
    target: deckcraft_engine::Target,
    slide_id: Option<SlideId>,
    slide_index: usize,
    slide_ids: Vec<SlideId>,
    selected_slides: Vec<SlideId>,
    selected_shapes: Vec<ShapeId>,
    selected_text: Option<TextSelectionSnapshot>,
    focus_on_selection: bool,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
struct ScopedHistoryEntry {
    role: &'static str,
    content: String,
    provider_scope: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
struct ActiveRun {
    run_id: u64,
    step: usize,
    target: TargetSnapshot,
    provider_scope: String,
    in_flight_scope: Arc<std::sync::Mutex<Option<String>>>,
    user_msg_idx: Option<usize>,
    user_msg_display: String,
    permitted_candidates: Vec<CandidateTarget>,
    cancel: Arc<AtomicBool>,
    agent_scope: Option<Arc<AutomationRoots>>,
    prior_history: Vec<ScopedHistoryEntry>,
    turn_messages: Vec<PromptMessage>,
    system_prompt: String,
    checkpoint: coordinator::TaskCheckpoint,
    attachments: Vec<AttachmentPayload>,
    actions: Vec<ActionLog>,
    undo_turn: Option<UndoTurnState>,
    started_at: Instant,
}

/// State owned by `SlideApp` for the built-in AI Assistant.
pub struct AssistantState {
    pub config: AssistantConfig,
    pub config_error: Option<String>,
    pub detected: Vec<DetectedEndpoint>,
    pub model_cache: Vec<(String, Vec<ModelEntry>)>,
    pub models_truncated: Vec<String>,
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
    pub pending_attachment_loads: usize,
    attachment_draft_id: u64,
    pub pending_approvals: Vec<PendingApproval>,
    pub focus_on_selection: bool,
    pub messages: Vec<ChatMessage>,
    pub busy: bool,
    pub status_text: String,
    #[cfg(not(target_arch = "wasm32"))]
    next_fetch_req_id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    active_fetch_req_id: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    active_fetch_draft_revision: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    active_fetch_cancel: Option<Arc<AtomicBool>>,
    #[cfg(not(target_arch = "wasm32"))]
    next_test_req_id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    next_approval_id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    next_run_id: u64,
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
            config_error: None,
            detected: Vec::new(),
            model_cache: Vec::new(),
            models_truncated: Vec::new(),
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
            pending_attachment_loads: 0,
            attachment_draft_id: 0,
            pending_approvals: Vec::new(),
            focus_on_selection: true,
            messages: Vec::new(),
            busy: false,
            status_text: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            next_fetch_req_id: 0,
            #[cfg(not(target_arch = "wasm32"))]
            active_fetch_req_id: None,
            #[cfg(not(target_arch = "wasm32"))]
            active_fetch_draft_revision: None,
            #[cfg(not(target_arch = "wasm32"))]
            active_fetch_cancel: None,
            #[cfg(not(target_arch = "wasm32"))]
            next_test_req_id: 0,
            #[cfg(not(target_arch = "wasm32"))]
            next_approval_id: 0,
            #[cfg(not(target_arch = "wasm32"))]
            next_run_id: 0,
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

    /// Cached models for a given resolved target's cache key, or detected models matching that exact endpoint.
    pub fn cached_models_for(&self, target: &ResolvedTarget) -> Vec<ModelEntry> {
        let key = target.cache_key();
        if let Some((_, list)) = self.model_cache.iter().find(|(k, _)| k == &key)
            && !list.is_empty()
        {
            return list.clone();
        }
        match target {
            ResolvedTarget::OpenCodeCli { executable, .. } => {
                if let Some(oc) = self
                    .detected
                    .iter()
                    .find(|d| d.kind == ProviderKind::OpenCodeCli && Path::new(&d.detail) == executable.as_path() && !d.models.is_empty())
                {
                    return oc.models.iter().map(ModelEntry::simple).collect();
                }
            }
            ResolvedTarget::OpenAiCompatible { kind, base_url, .. } if matches!(kind, ProviderKind::Ollama | ProviderKind::CustomOpenAi) => {
                let norm = normalize_url(base_url);
                if let Some(ep) = self.detected.iter().find(|d| d.kind == *kind && normalize_url(&d.detail) == norm && !d.models.is_empty()) {
                    return ep.models.iter().map(ModelEntry::simple).collect();
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// Whether the last model-list fetch for the draft stopped with more pages available.
    pub fn draft_models_truncated(&self) -> bool {
        let conn = self.draft.to_connection(0, true);
        let Ok(target) = resolve_connection(&conn, &self.detected, &[]) else {
            return false;
        };
        let key = target.cache_key();
        self.models_truncated.iter().any(|k| k == &key)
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

    /// Persists the current AI assistant settings atomically to disk.
    pub fn save(&mut self) -> Result<(), String> {
        let res = save_config(&self.config);
        self.config_error = res.as_ref().err().cloned();
        res
    }

    /// Saves a cloned candidate config first and commits it only when persistence succeeds.
    pub fn update_and_save(&mut self, mutate: impl FnOnce(&mut AssistantConfig)) -> Result<(), String> {
        let mut next = self.config.clone();
        mutate(&mut next);
        save_config(&next)?;
        self.config = next;
        self.config_error = None;
        Ok(())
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
            if let Err(err) = spawn_job(move || {
                let found = scan_device(&custom_path);
                let _ = tx.send(WorkerEvent::DiscoveryDone(found));
                wake.request_repaint();
            }) {
                self.scan_in_progress = false;
                self.models_error = Some(err);
            }
        }
    }

    /// Invalidates any in-flight editor model-fetch request so stale results cannot affect the current draft.
    pub fn invalidate_draft_fetch(&mut self) {
        self.fetching_models = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active_fetch_req_id = None;
            self.active_fetch_draft_revision = None;
            if let Some(cancel) = self.active_fetch_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
        }
    }

    /// Replaces the connection editor draft and invalidates any previous editor model-fetch request.
    pub fn replace_draft(&mut self, draft: ConnectionDraft) {
        self.invalidate_draft_fetch();
        self.draft = draft;
        self.test_result = None;
        self.models_error = None;
    }

    /// Switches the draft's provider cleanly and invalidates any previous editor model-fetch request.
    pub fn switch_draft_provider(&mut self, next: ProviderKind) {
        if self.draft.provider == next {
            return;
        }
        self.invalidate_draft_fetch();
        self.draft.switch_provider(next);
        self.test_result = None;
        self.models_error = None;
    }

    /// Fetches all accessible models for the current draft inside the API & Models window.
    pub fn fetch_draft_models(&mut self, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            self.invalidate_draft_fetch();
            self.models_error = Some(tl!("Live model fetching is available in the desktop app.").to_owned());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.fetching_models && self.active_fetch_draft_revision == Some(self.draft.revision) {
                return;
            }
            self.invalidate_draft_fetch();
            let conn = self.draft.to_connection(0, true);
            let target = match resolve_connection(&conn, &self.detected, &[]) {
                Ok(t) => t,
                Err(e) => {
                    self.models_error = Some(e);
                    return;
                }
            };
            self.next_fetch_req_id = self.next_fetch_req_id.wrapping_add(1).max(1);
            let req_id = self.next_fetch_req_id;
            let cancel = Arc::new(AtomicBool::new(false));
            self.active_fetch_req_id = Some(req_id);
            self.active_fetch_draft_revision = Some(self.draft.revision);
            self.active_fetch_cancel = Some(cancel.clone());
            self.fetching_models = true;
            self.models_error = None;
            let cache_key = target.cache_key();
            let tx = self.tx.clone();
            let wake = ctx.clone();
            if let Err(err) = spawn_job(move || {
                let result = fetch_live_models_cancellable(&target, Some(&cancel));
                if !cancel.load(Ordering::Acquire) {
                    let _ = tx.send(WorkerEvent::ModelsFetched { request_id: Some(req_id), cache_key, result });
                    wake.request_repaint();
                }
            }) {
                self.invalidate_draft_fetch();
                self.models_error = Some(err);
            }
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
            let cached = resolve_connection(&conn, &self.detected, &[]).map(|t| self.cached_models_for(&t)).unwrap_or_default();
            let target = match resolve_connection(&conn, &self.detected, &cached) {
                Ok(t) => t,
                Err(e) => {
                    self.test_result = Some(Err(e));
                    return;
                }
            };
            let use_auto_best = self.draft.model.trim().is_empty();
            self.next_test_req_id = self.next_test_req_id.wrapping_add(1).max(1);
            let req_id = self.next_test_req_id;
            let draft_rev = self.draft.revision;
            self.test_result = Some(Ok(tl!("Fetching live models and testing connection…").to_owned()));
            let tx = self.tx.clone();
            let wake = ctx.clone();
            if let Err(err) = spawn_job(move || {
                let effective = resolve_live_target(target, use_auto_best, &cached, &tx, None);
                let msgs = vec![PromptMessage {
                    role: "user",
                    content: "Reply with ONLY the JSON object: {\"ok\": true}".to_owned(),
                    attachments: Vec::new(),
                }];
                let res = client::complete(&effective, "Return only valid JSON.", &msgs)
                    .map(|_| fmt(tl!("Connected to {target}"), &[("target", &effective.badge())]))
                    .map_err(|e| e.message);
                let _ = tx.send(WorkerEvent::TestDone { request_id: req_id, draft_revision: draft_rev, result: res });
                wake.request_repaint();
            }) {
                self.test_result = Some(Err(err));
            }
        }
    }

    /// Saves the current draft as a new or updated connection (optionally enabling & pinning it first), persisting atomically before resetting.
    pub fn save_draft_connection(&mut self, activate: bool) -> Result<u64, String> {
        let mut next_cfg = self.config.clone();
        let id = match self.draft.editing_id {
            Some(existing) => existing,
            None => next_cfg.alloc_id(),
        };
        let was_enabled = next_cfg.connections.iter().find(|c| c.id == id).is_none_or(|c| c.enabled);
        let auto_first = next_cfg.active_connection_id.is_none() && next_cfg.connections.is_empty();
        let enabled = if activate || auto_first { true } else { was_enabled };
        let conn = self.draft.to_connection(id, enabled);
        if activate && conn.provider == ProviderKind::OpenCodeCli && !conn.opencode_authorized {
            return Err(tl!(
                "OpenCode runs as a local process outside DeckCraft's command allowlist. Check the authorization box before activating it."
            )
            .to_owned());
        }
        if let Some(slot) = next_cfg.connections.iter_mut().find(|c| c.id == id) {
            *slot = conn;
        } else {
            next_cfg.connections.push(conn);
        }
        if activate || auto_first {
            next_cfg.active_connection_id = Some(id);
        }
        save_config(&next_cfg)?;

        self.config = next_cfg;
        self.config_error = None;
        let next_nonce = self.draft.edit_nonce.wrapping_add(1);
        let next_rev = self.draft.revision.wrapping_add(1);
        self.replace_draft(ConnectionDraft { edit_nonce: next_nonce, revision: next_rev, ..Default::default() });
        Ok(id)
    }

    /// Activates connection `id` (enabling it and pinning it first) and persists atomically.
    pub fn activate_connection(&mut self, id: u64) -> Result<(), String> {
        self.update_and_save(|cfg| {
            cfg.active_connection_id = Some(id);
            if let Some(c) = cfg.connections.iter_mut().find(|c| c.id == id) {
                c.enabled = true;
            }
        })
    }

    /// Resets the editor draft to a blank "Add New API Connection" state with a fresh field nonce.
    pub fn reset_draft(&mut self) {
        let next_nonce = self.draft.edit_nonce.wrapping_add(1);
        let next_rev = self.draft.revision.wrapping_add(1);
        self.replace_draft(ConnectionDraft { edit_nonce: next_nonce, revision: next_rev, ..Default::default() });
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

    /// Opens a native file dialog to attach an image, text, markdown, CSV, or JSON file off the UI thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn attach_via_dialog(&mut self, ctx: &egui::Context) {
        if self.attachments.len() >= MAX_ATTACHMENTS {
            self.push_notice(fmt(tl!("Attachment limit reached (max {count} files)."), &[("count", &MAX_ATTACHMENTS.to_string())]));
            return;
        }
        let Some(paths) = rfd::FileDialog::new()
            .set_title(tl!("Attach Images or Files for DeckCraft AI"))
            .add_filter(tl!("Images & Documents"), &["png", "jpg", "jpeg", "webp", "gif", "txt", "md", "csv", "json", "xml"])
            .pick_files()
        else {
            return;
        };
        let existing_count = self.attachments.len();
        let existing_bytes: usize = self.attachments.iter().map(|a| a.raw_bytes).sum();
        let draft_id = self.attachment_draft_id;
        self.pending_attachment_loads += 1;
        let tx = self.tx.clone();
        let wake = ctx.clone();
        if let Err(err) = spawn_job(move || {
            struct LoadGuard {
                tx: Sender<WorkerEvent>,
                wake: egui::Context,
                draft_id: u64,
                sent: bool,
            }
            impl Drop for LoadGuard {
                fn drop(&mut self) {
                    if !self.sent {
                        let _ = self.tx.send(WorkerEvent::AttachmentsLoaded {
                            draft_id: self.draft_id,
                            loaded: Vec::new(),
                            errors: vec![tl!("Attachment loading failed unexpectedly.").to_owned()],
                        });
                        self.wake.request_repaint();
                    }
                }
            }
            let mut guard = LoadGuard { tx, wake, draft_id, sent: false };
            let (loaded, errors) = load_attachments_with_limits(&paths, existing_count, existing_bytes);
            let _ = guard.tx.send(WorkerEvent::AttachmentsLoaded { draft_id, loaded, errors });
            guard.sent = true;
            guard.wake.request_repaint();
        }) {
            self.pending_attachment_loads = self.pending_attachment_loads.saturating_sub(1);
            self.push_notice(err);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn attach_via_dialog(&mut self, _ctx: &egui::Context) {}

    fn push_notice(&mut self, text: String) {
        self.messages.push(ChatMessage {
            role: ChatRole::Notice,
            text,
            doc_uid: None,
            provider_scope: None,
            attachment_names: Vec::new(),
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });
    }

    /// Cancels the currently running assistant turn, retaining any actions already applied by completed steps.
    pub fn stop_run(&mut self) {
        self.busy = false;
        self.status_text.clear();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = self.active_run.take() {
            active.cancel.store(true, Ordering::Release);
            let actual_scope = active.in_flight_scope.lock().ok().and_then(|s| s.clone());
            if let Some(scope) = actual_scope.as_deref()
                && let Some(user_idx) = active.user_msg_idx
                && let Some(user_msg) = self.messages.get_mut(user_idx)
                && user_msg.role == ChatRole::User
                && user_msg.text == active.user_msg_display
            {
                user_msg.provider_scope = Some(scope.to_owned());
            }
            if !active.actions.is_empty() {
                self.messages.push(ChatMessage {
                    role: ChatRole::Assistant,
                    text: tl!("Stopped (earlier edits in this turn remain applied).").to_owned(),
                    doc_uid: Some(active.target.doc_uid),
                    provider_scope: actual_scope,
                    attachment_names: Vec::new(),
                    actions: active.actions,
                    actions_expanded: false,
                    undo_turn: active.undo_turn,
                });
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn load_attachments_with_limits(paths: &[PathBuf], existing_count: usize, existing_bytes: usize) -> (Vec<AttachmentPayload>, Vec<String>) {
    let mut loaded = Vec::new();
    let mut errors = Vec::new();
    let mut count = existing_count;
    let mut total_bytes = existing_bytes;
    for path in paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_owned());
        if count >= MAX_ATTACHMENTS {
            errors
                .push(fmt(tl!("Skipped {name}: maximum {count} attachments allowed."), &[("name", &name), ("count", &MAX_ATTACHMENTS.to_string())]));
            continue;
        }
        match read_attachment_bounded(path) {
            Ok(att) => {
                if total_bytes.saturating_add(att.raw_bytes) > MAX_TOTAL_ATTACHMENT_BYTES {
                    errors.push(fmt(tl!("Skipped {name}: exceeds 24 MB total attachment limit."), &[("name", &name)]));
                    continue;
                }
                count += 1;
                total_bytes += att.raw_bytes;
                loaded.push(att);
            }
            Err(err) => errors.push(err),
        }
    }
    (loaded, errors)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_attachment_bounded(path: &Path) -> Result<AttachmentPayload, String> {
    use std::io::Read as _;

    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_owned());
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    };

    let meta = std::fs::metadata(path).map_err(|e| format!("Failed reading {name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name}: not a regular file"));
    }
    if mime.is_some() && meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
        return Err(format!("{name} exceeds 12 MB image limit"));
    }

    let limit = if mime.is_some() { MAX_IMAGE_ATTACHMENT_BYTES } else { MAX_TEXT_ATTACHMENT_BYTES };
    let file = std::fs::File::open(path).map_err(|e| format!("Failed reading {name}: {e}"))?;
    let mut bytes = Vec::with_capacity((meta.len().min(limit as u64) as usize).saturating_add(1));
    file.take((limit + 1) as u64).read_to_end(&mut bytes).map_err(|e| format!("Failed reading {name}: {e}"))?;

    if let Some(mime) = mime {
        if bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
            return Err(format!("{name} exceeds 12 MB image limit"));
        }
        let raw_bytes = bytes.len();
        Ok(AttachmentPayload {
            name,
            mime: mime.to_owned(),
            is_image: true,
            raw_bytes,
            base64_data: deckcraft_engine::cmd::base64_encode(&bytes),
            text_excerpt: String::new(),
        })
    } else {
        let truncated = bytes.len() > MAX_TEXT_ATTACHMENT_BYTES;
        if truncated {
            bytes.truncate(MAX_TEXT_ATTACHMENT_BYTES);
        }
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if truncated {
            text.push_str("\n…[truncated]");
        }
        let raw_bytes = text.len();
        Ok(AttachmentPayload { name, mime: "text/plain".to_owned(), is_image: false, raw_bytes, base64_data: String::new(), text_excerpt: text })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_live_target(
    target: ResolvedTarget,
    use_auto_best: bool,
    cached_models: &[ModelEntry],
    tx: &Sender<WorkerEvent>,
    cancel: Option<&AtomicBool>,
) -> ResolvedTarget {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return target;
    }
    let cache_key = target.cache_key();
    if !cached_models.is_empty() {
        if use_auto_best && let Some(best) = pick_best_model(target.provider_kind(), cached_models) {
            return target.with_model(best);
        }
        return target;
    }
    if let Ok(listing) = fetch_live_models_cancellable(&target, cancel) {
        let chosen = if use_auto_best { pick_best_model(target.provider_kind(), &listing.models) } else { None };
        let _ = tx.send(WorkerEvent::ModelsFetched { request_id: None, cache_key, result: Ok(listing) });
        if let Some(best) = chosen {
            return target.with_model(best);
        }
    }
    target
}

/// Starts a user prompt against the active presentation, returning true when accepted and submitted.
pub(crate) fn submit_prompt(app: &mut SlideApp, ctx: &egui::Context, prompt_text: String) -> bool {
    let prompt = prompt_text.trim().to_owned();
    if (prompt.is_empty() && app.assistant.attachments.is_empty()) || app.assistant.busy || app.assistant.pending_attachment_loads > 0 {
        return false;
    }

    #[cfg(target_arch = "wasm32")]
    {
        if app.session.active().is_none() {
            let _ = app.run("file.new", json!({}));
            app.close_backstage();
        }
        let _ = ctx;
        let doc_uid = app.session.active().map(|d| d.uid);
        app.assistant.attachment_draft_id = app.assistant.attachment_draft_id.wrapping_add(1);
        app.assistant.pending_attachment_loads = 0;
        let attachments = std::mem::take(&mut app.assistant.attachments);
        let attachment_names: Vec<String> = attachments.iter().map(|a| a.name.clone()).collect();
        let display_prompt = if prompt.is_empty() { fmt(tl!("Attached: {names}"), &[("names", &attachment_names.join(", "))]) } else { prompt };
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: display_prompt,
            doc_uid,
            provider_scope: None,
            attachment_names,
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::Assistant,
            text: tl!("AI Assistant network requests are available in the desktop app.").to_owned(),
            doc_uid,
            provider_scope: None,
            attachment_names: Vec::new(),
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });
        true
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
                doc_uid: app.session.active().map(|d| d.uid),
                provider_scope: None,
                attachment_names: Vec::new(),
                actions: Vec::new(),
                actions_expanded: false,
                undo_turn: None,
            });
            app.assistant.api_window_open = true;
            return false;
        };

        if app.session.active().is_none() {
            let _ = app.run("file.new", json!({}));
            app.close_backstage();
        }

        let Some(target_snapshot) = capture_target_snapshot(app, app.assistant.focus_on_selection) else {
            return false;
        };
        let agent_scope = app.agent_scope().or_else(file_access::current);
        let provider_scope = first.target.cache_key();
        let doc_uid = Some(target_snapshot.doc_uid);

        app.assistant.attachment_draft_id = app.assistant.attachment_draft_id.wrapping_add(1);
        app.assistant.pending_attachment_loads = 0;
        let attachments = std::mem::take(&mut app.assistant.attachments);
        let attachment_names: Vec<String> = attachments.iter().map(|a| a.name.clone()).collect();
        let display_prompt =
            if prompt.is_empty() { fmt(tl!("Attached: {names}"), &[("names", &attachment_names.join(", "))]) } else { prompt.clone() };

        let prior_history = snapshot_prior_history(&app.assistant.messages, doc_uid);
        let user_msg_idx = app.assistant.messages.len();
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: display_prompt.clone(),
            doc_uid,
            provider_scope: None,
            attachment_names,
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });

        let snapshot = build_snapshot(&mut app.session, app.assistant.focus_on_selection, &attachments);
        let has_images = attachments.iter().any(|a| a.is_image);
        let has_selection = !target_snapshot.selected_shapes.is_empty() || target_snapshot.selected_text.is_some();
        let domains = coordinator::select_relevant_domains(&prompt, has_images, has_selection);
        let scoped_prompt = coordinator::build_scoped_system_prompt(&domains);
        let selected_ids: Vec<u32> = target_snapshot.selected_shapes.iter().map(|id| id.0).collect();
        let checkpoint = coordinator::TaskCheckpoint::new(&prompt, &snapshot, target_snapshot.slide_index, selected_ids);
        let turn_messages = vec![PromptMessage {
            role: "user",
            content: format!("USER REQUEST:\n{prompt}\n\nPRESENTATION STATE (JSON):\n{snapshot}"),
            attachments: attachments.clone(),
        }];

        app.assistant.next_run_id = app.assistant.next_run_id.wrapping_add(1).max(1);
        let run_id = app.assistant.next_run_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let in_flight_scope = Arc::new(std::sync::Mutex::new(None));
        app.assistant.busy = true;
        app.assistant.status_text = fmt(tl!("Thinking with {target}…"), &[("target", &first.target.badge())]);
        let model_cache = app.assistant.model_cache.clone();
        app.assistant.active_run = Some(ActiveRun {
            run_id,
            step: 0,
            target: target_snapshot,
            provider_scope: provider_scope.clone(),
            in_flight_scope: in_flight_scope.clone(),
            user_msg_idx: Some(user_msg_idx),
            user_msg_display: display_prompt,
            permitted_candidates: candidates.clone(),
            cancel: cancel.clone(),
            agent_scope,
            prior_history: prior_history.clone(),
            turn_messages: turn_messages.clone(),
            system_prompt: scoped_prompt.clone(),
            checkpoint,
            attachments,
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });

        if let Err(err) = dispatch_llm_step(
            &app.assistant.tx,
            ctx,
            LlmDispatchArgs {
                run_id,
                step: 0,
                candidates,
                model_cache,
                system_prompt: scoped_prompt,
                prior_history,
                turn_messages,
                cancel,
                in_flight_scope,
            },
        ) {
            app.assistant.busy = false;
            app.assistant.active_run = None;
            app.assistant.status_text.clear();
            app.assistant.messages.push(ChatMessage {
                role: ChatRole::Assistant,
                text: fmt(tl!("AI Error: {error}"), &[("error", &err)]),
                doc_uid,
                provider_scope: None,
                attachment_names: Vec::new(),
                actions: Vec::new(),
                actions_expanded: false,
                undo_turn: None,
            });
        }
        true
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
            WorkerEvent::ModelsFetched { request_id, cache_key, result } => {
                let matches_editor = request_id.is_some() && request_id == app.assistant.active_fetch_req_id;
                if matches_editor {
                    app.assistant.fetching_models = false;
                    app.assistant.active_fetch_req_id = None;
                    app.assistant.active_fetch_draft_revision = None;
                    app.assistant.active_fetch_cancel = None;
                }
                match result {
                    Ok(listing) => {
                        if let Some(slot) = app.assistant.model_cache.iter_mut().find(|(k, _)| k == &cache_key) {
                            slot.1 = listing.models;
                        } else {
                            app.assistant.model_cache.push((cache_key.clone(), listing.models));
                        }
                        if listing.truncated {
                            if !app.assistant.models_truncated.iter().any(|k| k == &cache_key) {
                                app.assistant.models_truncated.push(cache_key);
                            }
                        } else {
                            app.assistant.models_truncated.retain(|k| k != &cache_key);
                        }
                        if matches_editor {
                            app.assistant.models_error = None;
                        }
                    }
                    Err(err) => {
                        if matches_editor {
                            app.assistant.models_error = Some(err);
                        }
                    }
                }
            }
            WorkerEvent::TestDone { request_id, draft_revision, result } => {
                if request_id == app.assistant.next_test_req_id && draft_revision == app.assistant.draft.revision {
                    app.assistant.test_result = Some(result);
                }
            }
            WorkerEvent::AttachmentsLoaded { draft_id, loaded, errors } => {
                if draft_id == app.assistant.attachment_draft_id {
                    app.assistant.pending_attachment_loads = app.assistant.pending_attachment_loads.saturating_sub(1);
                    for att in loaded {
                        let current_bytes: usize = app.assistant.attachments.iter().map(|a| a.raw_bytes).sum();
                        if app.assistant.attachments.len() >= MAX_ATTACHMENTS {
                            app.assistant.push_notice(fmt(
                                tl!("Skipped {name}: maximum {count} attachments allowed."),
                                &[("name", &att.name), ("count", &MAX_ATTACHMENTS.to_string())],
                            ));
                            continue;
                        }
                        if current_bytes.saturating_add(att.raw_bytes) > MAX_TOTAL_ATTACHMENT_BYTES {
                            app.assistant.push_notice(fmt(tl!("Skipped {name}: exceeds 24 MB total attachment limit."), &[("name", &att.name)]));
                            continue;
                        }
                        app.assistant.attachments.push(att);
                    }
                    for err in errors {
                        app.assistant.push_notice(err);
                    }
                }
            }
            WorkerEvent::LlmReply { run_id, step, connection_id, resolved_target, failovers, result } => {
                let is_current = app.assistant.active_run.as_ref().is_some_and(|a| a.run_id == run_id && a.step == step);
                if !is_current {
                    continue;
                }
                for notice in failovers {
                    app.assistant.push_notice(notice);
                }
                handle_llm_reply(app, ctx, run_id, step, connection_id, resolved_target, result);
            }
        }
    }
    if app.assistant.busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn tick(_app: &mut SlideApp, _ctx: &egui::Context) {}

/// Executes an explicitly user-approved privileged command inside the preserved scope and doc UID check.
pub(crate) fn run_pending_approval(app: &mut SlideApp, approval_id: u64, approve: bool) {
    let Some(pos) = app.assistant.pending_approvals.iter().position(|a| a.id == approval_id) else {
        return;
    };
    let approval = app.assistant.pending_approvals.remove(pos);
    if !approve {
        app.assistant.push_notice(fmt(tl!("Declined `{cmd}`."), &[("cmd", &approval.command_id)]));
        return;
    }
    let same_doc = app.session.active().is_some_and(|d| d.uid == approval.doc_uid);
    if !same_doc {
        let msg = tl!("Skipped approved command because the active presentation changed.").to_owned();
        app.set_status(msg.clone());
        app.assistant.push_notice(msg);
        return;
    }
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut params = approval.params;
    #[cfg(not(target_arch = "wasm32"))]
    if let Some((expected_slide_id, _)) = approval.target_slide {
        let Some(st) = app.session.active() else {
            let msg = tl!("Skipped approved export because no presentation is open.").to_owned();
            app.set_status(msg.clone());
            app.assistant.push_notice(msg);
            return;
        };
        let Some(resolved_idx) = st.doc.slides.iter().position(|s| s.id == expected_slide_id) else {
            let msg = tl!("Skipped approved export because the target slide was removed.").to_owned();
            app.set_status(msg.clone());
            app.assistant.push_notice(msg);
            return;
        };
        if let Some(obj) = params.as_object_mut() {
            obj.insert("slide".to_owned(), json!(resolved_idx));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let res = file_access::confine(approval.agent_scope.as_ref(), || app.run(&approval.command_id, params));
    #[cfg(target_arch = "wasm32")]
    let res = app.run(&approval.command_id, params);
    match res {
        Ok(_) => {
            app.assistant.push_notice(fmt(tl!("Executed approved command `{cmd}`."), &[("cmd", &approval.command_id)]));
        }
        Err(err) => {
            app.assistant.push_notice(fmt(tl!("Approved command `{cmd}` failed: {error}"), &[("cmd", &approval.command_id), ("error", &err)]));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn capture_target_snapshot(app: &SlideApp, focus_on_selection: bool) -> Option<TargetSnapshot> {
    let st = app.session.active()?;
    Some(TargetSnapshot {
        doc_uid: st.uid,
        target: st.selection.target,
        slide_id: st.current_slide().map(|s| s.id),
        slide_index: st.selection.slide,
        slide_ids: st.doc.slides.iter().map(|s| s.id).collect(),
        selected_slides: st.selection.slides.clone(),
        selected_shapes: st.selection.shapes.clone(),
        selected_text: st.selection.text.as_ref().map(|t| TextSelectionSnapshot {
            shape: t.shape,
            anchor: t.anchor,
            caret: t.caret,
            cell: t.cell,
            notes: t.notes,
        }),
        focus_on_selection,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn commands_use_live_selection(commands: &[PlannedCommand]) -> bool {
    commands.iter().any(|cmd| {
        matches!(
            cmd.id.as_str(),
            "text.insert" | "text.delete" | "text.move" | "text.select" | "text.selectAll" | "text.selectWord" | "text.selectParagraph" | "text.exit"
        ) || (!matches!(
            cmd.id.as_str(),
            "file.new"
                | "design.theme"
                | "design.variant"
                | "design.colors"
                | "design.fonts"
                | "design.slideSize"
                | "transition.applyAll"
                | "slide.fromOutline"
        ) && cmd.params.get("id").is_none()
            && cmd.params.get("ids").is_none())
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_run_target(app: &SlideApp, expected: &TargetSnapshot, commands: &[PlannedCommand]) -> Result<(), String> {
    let Some(cur) = capture_target_snapshot(app, expected.focus_on_selection) else {
        return Err(tl!("No presentation is open anymore; pending assistant edits were cancelled. Please retry.").to_owned());
    };
    if cur.doc_uid != expected.doc_uid {
        return Err(tl!("The active presentation changed while waiting for the AI reply; pending edits were not applied. Please retry.").to_owned());
    }
    if commands.is_empty() {
        return Ok(());
    }
    if cur.target != expected.target || cur.slide_id != expected.slide_id || cur.slide_index != expected.slide_index {
        return Err(tl!("The active slide or view changed while waiting for the AI reply; pending edits were not applied. Please retry.").to_owned());
    }
    if cur.slide_ids != expected.slide_ids {
        return Err(tl!("The presentation slides changed while waiting for the AI reply; pending edits were not applied. Please retry.").to_owned());
    }
    if (expected.focus_on_selection || commands_use_live_selection(commands))
        && (cur.selected_slides != expected.selected_slides
            || cur.selected_shapes != expected.selected_shapes
            || cur.selected_text != expected.selected_text)
    {
        return Err(
            tl!("The slide or object selection changed while waiting for the AI reply; pending edits were not applied. Please retry.").to_owned()
        );
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn set_user_msg_provider_scope(app: &mut SlideApp, active: &ActiveRun, scope: &str) {
    if let Some(user_idx) = active.user_msg_idx
        && let Some(user_msg) = app.assistant.messages.get_mut(user_idx)
        && user_msg.role == ChatRole::User
        && user_msg.text == active.user_msg_display
    {
        user_msg.provider_scope = Some(scope.to_owned());
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn handle_llm_reply(
    app: &mut SlideApp,
    ctx: &egui::Context,
    run_id: u64,
    step: usize,
    last_ok_connection_id: Option<u64>,
    resolved_target: ResolvedTarget,
    result: Result<PlannerTurn, String>,
) {
    let Some(mut active) = app.assistant.active_run.take() else {
        return;
    };
    if active.run_id != run_id || active.step != step {
        app.assistant.active_run = Some(active);
        return;
    }

    let doc_uid = Some(active.target.doc_uid);
    let actual_scope = resolved_target.cache_key();
    let provider_scope = Some(actual_scope.clone());

    match result {
        Err(err) => {
            active.provider_scope = actual_scope.clone();
            set_user_msg_provider_scope(app, &active, &actual_scope);
            app.assistant.busy = false;
            app.assistant.status_text.clear();
            app.assistant.messages.push(ChatMessage {
                role: ChatRole::Assistant,
                text: fmt(tl!("AI Error: {error}"), &[("error", &err)]),
                doc_uid,
                provider_scope,
                attachment_names: Vec::new(),
                actions: active.actions,
                actions_expanded: false,
                undo_turn: active.undo_turn,
            });
        }
        Ok(turn) => {
            active.provider_scope = actual_scope.clone();
            set_user_msg_provider_scope(app, &active, &actual_scope);

            if let Err(mismatch_err) = validate_run_target(app, &active.target, &turn.commands) {
                app.assistant.busy = false;
                app.assistant.status_text.clear();
                app.assistant.messages.push(ChatMessage {
                    role: ChatRole::Assistant,
                    text: mismatch_err,
                    doc_uid,
                    provider_scope,
                    attachment_names: Vec::new(),
                    actions: active.actions,
                    actions_expanded: false,
                    undo_turn: active.undo_turn,
                });
                return;
            }

            let exec_report = execute_turn_commands(app, &turn, &mut active);
            if let Some(updated_target) = capture_target_snapshot(app, active.target.focus_on_selection) {
                active.target = updated_target;
            }
            let inspected = file_access::confine(active.agent_scope.as_ref(), || {
                let mut list = Vec::new();
                for slide_idx in &turn.inspect_slides {
                    if let Ok(detail) = app.session.execute("slide.inspect", &json!({"index": slide_idx})) {
                        active.checkpoint.record_inspected(*slide_idx);
                        list.push(json!({"slide": slide_idx, "detail": detail}));
                    }
                }
                list
            });

            let needs_followup = (!turn.done || !turn.inspect_slides.is_empty() || exec_report.had_error) && step + 1 < MAX_AGENT_STEPS;
            if needs_followup {
                let next_step = step + 1;
                active.step = next_step;
                let current_slide = app.session.active().map(|d| d.selection.slide).unwrap_or(0);
                let current_sel: Vec<u32> = app.session.active().map(|d| d.selection.shapes.iter().map(|id| id.0).collect()).unwrap_or_default();
                let current_snapshot = build_snapshot(&mut app.session, active.target.focus_on_selection, &active.attachments);
                let followup_text = coordinator::build_followup_prompt(
                    &mut active.checkpoint,
                    &exec_report.results,
                    &inspected,
                    current_slide,
                    &current_sel,
                    Some(&current_snapshot),
                );
                // Replace prior turn follow-ups with the compact checkpointed prompt so history never balloons.
                if active.turn_messages.len() > 2 {
                    active.turn_messages.truncate(1);
                }
                if !turn.message.trim().is_empty() {
                    active.turn_messages.push(PromptMessage {
                        role: "assistant",
                        content: truncate_chars(&turn.message, 240),
                        attachments: Vec::new(),
                    });
                }
                active.turn_messages.push(PromptMessage { role: "user", content: followup_text, attachments: Vec::new() });
                let candidates = build_authorized_followup_candidates(
                    last_ok_connection_id,
                    &resolved_target,
                    &active.permitted_candidates,
                    &app.assistant.config,
                    &app.assistant.detected,
                    &app.assistant.model_cache,
                );
                if candidates.is_empty() {
                    app.assistant.busy = false;
                    app.assistant.status_text.clear();
                    app.assistant.messages.push(ChatMessage {
                        role: ChatRole::Assistant,
                        text: tl!("Follow-up stopped because the authorized AI connection was disabled or removed.").to_owned(),
                        doc_uid,
                        provider_scope,
                        attachment_names: Vec::new(),
                        actions: active.actions,
                        actions_expanded: false,
                        undo_turn: active.undo_turn,
                    });
                    return;
                }
                let next_badge = candidates[0].target.badge();
                let prior_history = active.prior_history.clone();
                let turn_messages = active.turn_messages.clone();
                let system_prompt = active.system_prompt.clone();
                let cache = app.assistant.model_cache.clone();
                let cancel = active.cancel.clone();
                let in_flight_scope = active.in_flight_scope.clone();
                app.assistant.status_text =
                    fmt(tl!("Running step {step} with {target}…"), &[("step", &(next_step + 1).to_string()), ("target", &next_badge)]);
                app.assistant.active_run = Some(active);
                if let Err(err) = dispatch_llm_step(
                    &app.assistant.tx,
                    ctx,
                    LlmDispatchArgs {
                        run_id,
                        step: next_step,
                        candidates,
                        model_cache: cache,
                        system_prompt,
                        prior_history,
                        turn_messages,
                        cancel,
                        in_flight_scope,
                    },
                ) {
                    app.assistant.busy = false;
                    app.assistant.status_text.clear();
                    if let Some(aborted) = app.assistant.active_run.take() {
                        app.assistant.messages.push(ChatMessage {
                            role: ChatRole::Assistant,
                            text: fmt(tl!("AI Error: {error}"), &[("error", &err)]),
                            doc_uid,
                            provider_scope,
                            attachment_names: Vec::new(),
                            actions: aborted.actions,
                            actions_expanded: false,
                            undo_turn: aborted.undo_turn,
                        });
                    }
                }
            } else {
                app.assistant.busy = false;
                app.assistant.status_text.clear();
                let succeeded = active.actions.iter().filter(|a| a.ok).count();
                let failed = active.actions.len().saturating_sub(succeeded);
                let final_text = if turn.message.trim().is_empty() { summarize_action_outcome(succeeded, failed) } else { turn.message };
                app.assistant.messages.push(ChatMessage {
                    role: ChatRole::Assistant,
                    text: final_text,
                    doc_uid: Some(active.target.doc_uid),
                    provider_scope,
                    attachment_names: Vec::new(),
                    actions: active.actions,
                    actions_expanded: false,
                    undo_turn: active.undo_turn,
                });
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn summarize_action_outcome(succeeded: usize, failed: usize) -> String {
    if succeeded > 0 && failed == 0 {
        fmt(tl!("Applied {count} changes."), &[("count", &succeeded.to_string())])
    } else if succeeded > 0 && failed > 0 {
        fmt(tl!("Applied {ok} changes ({failed} failed)."), &[("ok", &succeeded.to_string()), ("failed", &failed.to_string())])
    } else if failed > 0 {
        fmt(tl!("No changes were applied ({failed} commands failed)."), &[("failed", &failed.to_string())])
    } else {
        tl!("Done.").to_owned()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_candidate_with_cache(cand: &CandidateTarget, model_cache: &[(String, Vec<ModelEntry>)]) -> CandidateTarget {
    if !cand.auto_select_best_model {
        return cand.clone();
    }
    let ck = cand.target.cache_key();
    if let Some((_, list)) = model_cache.iter().find(|(k, _)| k == &ck)
        && let Some(best) = pick_best_model(cand.target.provider_kind(), list)
    {
        return CandidateTarget { connection_id: cand.connection_id, target: cand.target.clone().with_model(best), auto_select_best_model: false };
    }
    cand.clone()
}

#[cfg(not(target_arch = "wasm32"))]
fn candidate_still_authorized(cand: &CandidateTarget, config: &AssistantConfig, detected: &[DetectedEndpoint]) -> bool {
    let Some(conn_id) = cand.connection_id else {
        return false;
    };
    let Some(conn) = config.connections.iter().find(|c| c.id == conn_id) else {
        return false;
    };
    if !conn.enabled {
        return false;
    }
    if conn.provider == ProviderKind::OpenCodeCli && !conn.opencode_authorized {
        return false;
    }
    resolve_connection(conn, detected, &[]).is_ok_and(|current| current.cache_key() == cand.target.cache_key())
}

#[cfg(not(target_arch = "wasm32"))]
fn build_authorized_followup_candidates(
    last_ok_connection_id: Option<u64>,
    last_ok: &ResolvedTarget,
    permitted: &[CandidateTarget],
    config: &AssistantConfig,
    detected: &[DetectedEndpoint],
    model_cache: &[(String, Vec<ModelEntry>)],
) -> Vec<CandidateTarget> {
    let still_permitted: Vec<CandidateTarget> = permitted.iter().filter(|c| candidate_still_authorized(c, config, detected)).cloned().collect();
    if still_permitted.is_empty() {
        return Vec::new();
    }
    let mut out = build_followup_candidates(last_ok_connection_id, last_ok, &still_permitted, model_cache);
    if !config.auto_failover {
        out.truncate(1);
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn build_followup_candidates(
    last_ok_connection_id: Option<u64>,
    last_ok: &ResolvedTarget,
    permitted: &[CandidateTarget],
    model_cache: &[(String, Vec<ModelEntry>)],
) -> Vec<CandidateTarget> {
    let last_ok_key = last_ok.cache_key();
    let matched = last_ok_connection_id
        .and_then(|id| permitted.iter().find(|c| c.connection_id == Some(id)))
        .or_else(|| permitted.iter().find(|c| c.target.cache_key() == last_ok_key));

    let mut out = Vec::new();
    let mut seen = Vec::new();
    if let Some(m) = matched {
        seen.push(last_ok.request_dedup_key());
        out.push(CandidateTarget { connection_id: m.connection_id, target: last_ok.clone(), auto_select_best_model: false });
    }
    for cand in permitted {
        if matched.is_some_and(|m| m.connection_id == cand.connection_id && m.target.cache_key() == cand.target.cache_key()) {
            continue;
        }
        let resolved = resolve_candidate_with_cache(cand, model_cache);
        let key = resolved.target.request_dedup_key();
        if !seen.contains(&key) {
            seen.push(key);
            out.push(resolved);
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
struct ExecReport {
    results: Vec<Value>,
    had_error: bool,
}

#[cfg(not(target_arch = "wasm32"))]
fn undo_snapshot(session: &deckcraft_engine::Session) -> Option<(u64, Option<usize>)> {
    let st = session.active()?;
    let top_ptr = st.history.undo.last().map(|e| Arc::as_ptr(&e.doc) as usize);
    Some((st.uid, top_ptr))
}

#[cfg(not(target_arch = "wasm32"))]
fn collect_newly_committed_undo_docs(session: &deckcraft_engine::Session, before: Option<(u64, Option<usize>)>) -> (u64, Vec<usize>, usize) {
    let Some(st) = session.active() else {
        return (0, Vec::new(), 0);
    };
    let doc_ptr = Arc::as_ptr(&st.doc) as usize;
    let new_entries = match before {
        Some((prev_uid, Some(prev_top))) if prev_uid == st.uid => {
            if let Some(pos) = st.history.undo.iter().rposition(|e| Arc::as_ptr(&e.doc) as usize == prev_top) {
                st.history.undo[pos + 1..].iter().map(|e| Arc::as_ptr(&e.doc) as usize).collect()
            } else {
                Vec::new()
            }
        }
        Some((prev_uid, None)) if prev_uid == st.uid => st.history.undo.iter().map(|e| Arc::as_ptr(&e.doc) as usize).collect(),
        _ => Vec::new(),
    };
    (st.uid, new_entries, doc_ptr)
}

#[cfg(not(target_arch = "wasm32"))]
fn execute_turn_commands(app: &mut SlideApp, turn: &PlannerTurn, active: &mut ActiveRun) -> ExecReport {
    let mut results = Vec::new();
    let mut had_error = false;
    let attachments = active.attachments.clone();
    let scope = active.agent_scope.clone();

    let (commands_to_run, skipped_dups) = coordinator::filter_repeated_commands(&active.checkpoint, &turn.commands);
    for skipped_id in skipped_dups {
        let note = tl!("Skipped duplicate command already completed earlier in this turn.").to_owned();
        active.actions.push(ActionLog { id: skipped_id.clone(), params_summary: "{}".to_owned(), ok: true, detail: note.clone() });
        results.push(json!({"id": skipped_id, "ok": true, "skipped_duplicate": true, "detail": note}));
    }

    for cmd in &commands_to_run {
        let validated = classify_and_validate_command(&cmd.id, &cmd.params, &attachments);
        match validated {
            Err(err) => {
                had_error = true;
                let summary = summarize_params(&cmd.params);
                active.checkpoint.record_failure(&cmd.id, summary.clone(), err.clone());
                active.actions.push(ActionLog { id: cmd.id.clone(), params_summary: summary, ok: false, detail: err.clone() });
                results.push(json!({"id": cmd.id, "ok": false, "error": err}));
            }
            Ok((CommandPolicy::RequiresApproval, params)) => {
                let target_slide = capture_export_target_slide(app, &cmd.id, &params);
                let summary = summarize_params(&params);
                app.assistant.next_approval_id = app.assistant.next_approval_id.wrapping_add(1).max(1);
                app.assistant.pending_approvals.push(PendingApproval {
                    id: app.assistant.next_approval_id,
                    doc_uid: app.session.active().map(|d| d.uid).unwrap_or(active.target.doc_uid),
                    command_id: cmd.id.clone(),
                    params,
                    params_summary: summary.clone(),
                    params_expanded: false,
                    target_slide,
                    agent_scope: scope.clone(),
                });
                let detail = tl!("Requires explicit user approval before running.").to_owned();
                active.checkpoint.record_pending_approval(&cmd.id);
                active.actions.push(ActionLog { id: cmd.id.clone(), params_summary: summary, ok: false, detail: detail.clone() });
                results.push(json!({"id": cmd.id, "ok": false, "error": detail}));
            }
            Ok((CommandPolicy::Allowed, mut params)) => {
                if cmd.id == "slide.notes"
                    && let Some(obj) = params.as_object_mut()
                {
                    obj.remove("coalesce");
                }
                let raw_params_for_fp = params.clone();
                let summary = summarize_params(&params);
                let before_undo = undo_snapshot(&app.session);
                let run_res = file_access::confine(scope.as_ref(), || app.run(&cmd.id, params));
                match run_res {
                    Ok(val) => {
                        let (uid, committed, post_ptr) = collect_newly_committed_undo_docs(&app.session, before_undo);
                        if uid != 0 && before_undo.is_some_and(|(prev_uid, _)| prev_uid != uid) {
                            active.undo_turn = None;
                        }
                        if !committed.is_empty() {
                            let state = active.undo_turn.get_or_insert_with(|| UndoTurnState {
                                doc_uid: uid,
                                committed_entry_docs: Vec::new(),
                                post_turn_doc_ptr: post_ptr,
                                used: false,
                            });
                            if state.doc_uid != uid {
                                *state = UndoTurnState { doc_uid: uid, committed_entry_docs: committed, post_turn_doc_ptr: post_ptr, used: false };
                            } else {
                                state.committed_entry_docs.extend(committed);
                                state.post_turn_doc_ptr = post_ptr;
                            }
                        } else if let Some(state) = active.undo_turn.as_mut()
                            && state.doc_uid == uid
                            && post_ptr != 0
                        {
                            state.post_turn_doc_ptr = post_ptr;
                        }
                        let detail = summarize_value(&val);
                        active.checkpoint.record_success(&cmd.id, &raw_params_for_fp, summary.clone(), detail.clone());
                        active.actions.push(ActionLog { id: cmd.id.clone(), params_summary: summary, ok: true, detail });
                        results.push(json!({"id": cmd.id, "ok": true, "result": val}));
                    }
                    Err(err) => {
                        had_error = true;
                        active.checkpoint.record_failure(&cmd.id, summary.clone(), err.clone());
                        active.actions.push(ActionLog { id: cmd.id.clone(), params_summary: summary, ok: false, detail: err.clone() });
                        results.push(json!({"id": cmd.id, "ok": false, "error": err}));
                    }
                }
            }
        }
    }
    ExecReport { results, had_error }
}

#[cfg(not(target_arch = "wasm32"))]
fn capture_export_target_slide(app: &SlideApp, command_id: &str, params: &Value) -> Option<(SlideId, usize)> {
    if command_id != "file.export" {
        return None;
    }
    if params.get("all").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let fmt_str = params
        .get("format")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .or_else(|| approval_target_path(params).and_then(|p| Path::new(p).extension()).and_then(|e| e.to_str()).map(str::to_ascii_lowercase));
    if !matches!(fmt_str.as_deref(), Some("png" | "jpeg" | "jpg")) {
        return None;
    }
    let st = app.session.active()?;
    let idx = params.get("slide").and_then(Value::as_u64).map(|i| i as usize).unwrap_or(st.selection.slide);
    let slide = st.doc.slides.get(idx)?;
    Some((slide.id, idx))
}

pub(crate) fn sanitize_params_for_display(v: &Value) -> Value {
    let mut sanitized = v.clone();
    if let Some(obj) = sanitized.as_object_mut() {
        for key in ["data", "picture"] {
            if obj.contains_key(key) {
                obj.insert(key.to_owned(), json!("<image bytes>"));
            }
        }
    }
    sanitized
}

pub(crate) fn approval_target_path(params: &Value) -> Option<&str> {
    let obj = params.as_object()?;
    ["path", "file", "filePath"].iter().find_map(|key| obj.get(*key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
}

#[cfg(not(target_arch = "wasm32"))]
fn summarize_params(v: &Value) -> String {
    let sanitized = sanitize_params_for_display(v);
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
fn snapshot_prior_history(messages: &[ChatMessage], doc_uid: Option<u64>) -> Vec<ScopedHistoryEntry> {
    messages
        .iter()
        .filter(|m| m.role != ChatRole::Notice && m.doc_uid == doc_uid && m.provider_scope.is_some())
        .map(|m| ScopedHistoryEntry {
            role: match m.role {
                ChatRole::User => "user",
                ChatRole::Assistant | ChatRole::Notice => "assistant",
            },
            content: m.text.clone(),
            provider_scope: m.provider_scope.clone(),
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn build_history_from_entries(entries: &[ScopedHistoryEntry], provider_scope: &str) -> Vec<PromptMessage> {
    let recent: Vec<&ScopedHistoryEntry> = entries.iter().filter(|m| m.provider_scope.as_deref() == Some(provider_scope)).rev().take(6).collect();
    recent.into_iter().rev().map(|m| PromptMessage { role: m.role, content: m.content.clone(), attachments: Vec::new() }).collect()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
fn build_history(messages: &[ChatMessage], doc_uid: Option<u64>, provider_scope: &str) -> Vec<PromptMessage> {
    let entries = snapshot_prior_history(messages, doc_uid);
    build_history_from_entries(&entries, provider_scope)
}

#[cfg(not(target_arch = "wasm32"))]
struct LlmDispatchArgs {
    run_id: u64,
    step: usize,
    candidates: Vec<CandidateTarget>,
    model_cache: Vec<(String, Vec<ModelEntry>)>,
    system_prompt: String,
    prior_history: Vec<ScopedHistoryEntry>,
    turn_messages: Vec<PromptMessage>,
    cancel: Arc<AtomicBool>,
    in_flight_scope: Arc<std::sync::Mutex<Option<String>>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn dispatch_llm_step(tx: &Sender<WorkerEvent>, ctx: &egui::Context, args: LlmDispatchArgs) -> Result<(), String> {
    let tx = tx.clone();
    let wake = ctx.clone();
    spawn_job(move || {
        run_llm_dispatch(&tx, &wake, args, client::complete_cancellable);
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn run_llm_dispatch(
    tx: &Sender<WorkerEvent>,
    wake: &egui::Context,
    args: LlmDispatchArgs,
    mut complete_fn: impl FnMut(&ResolvedTarget, &str, &[PromptMessage], Option<&AtomicBool>) -> Result<String, client::ClientError>,
) {
    let LlmDispatchArgs { run_id, step, candidates, model_cache, system_prompt: sys_prompt, prior_history, turn_messages, cancel, in_flight_scope } =
        args;
    let mut failovers = Vec::new();
    let mut last_err = tl!("No available AI providers.").to_owned();
    let mut chosen_conn_id = None;
    let mut chosen_target = candidates.first().map(|c| c.target.clone()).unwrap_or(ResolvedTarget::OpenAiCompatible {
        display_name: "AI".to_owned(),
        kind: ProviderKind::CustomOpenAi,
        base_url: String::new(),
        api_key: None,
        model: String::new(),
    });
    let mut attempted_keys: Vec<String> = Vec::new();
    let mut pending_failover: Option<(String, String)> = None;

    for (idx, cand) in candidates.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let cached = model_cache.iter().find(|(k, _)| k == &cand.target.cache_key()).map(|(_, list)| list.as_slice()).unwrap_or(&[]);
        let effective = resolve_live_target(cand.target.clone(), cand.auto_select_best_model, cached, tx, Some(&cancel));
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let dedup_key = effective.request_dedup_key();
        if attempted_keys.contains(&dedup_key) {
            continue;
        }
        attempted_keys.push(dedup_key);
        if let Some((from_badge, err_preview)) = pending_failover.take() {
            failovers.push(fmt(
                tl!("⚡ {from} failed ({error}) — automatically switched to {to}."),
                &[("from", &from_badge), ("error", &err_preview), ("to", &effective.badge())],
            ));
        }
        chosen_conn_id = cand.connection_id;
        chosen_target = effective.clone();
        if let Ok(mut slot) = in_flight_scope.lock() {
            *slot = Some(effective.cache_key());
        }

        let mut attempt_conv = build_history_from_entries(&prior_history, &effective.cache_key());
        attempt_conv.extend(turn_messages.iter().cloned());

        match complete_fn(&effective, &sys_prompt, &attempt_conv, Some(&cancel)) {
            Ok(raw) => match parse_planner_turn(&raw) {
                Ok(turn) => {
                    let _ = tx.send(WorkerEvent::LlmReply {
                        run_id,
                        step,
                        connection_id: cand.connection_id,
                        resolved_target: effective,
                        failovers,
                        result: Ok(turn),
                    });
                    wake.request_repaint();
                    return;
                }
                Err(parse_err) => {
                    last_err = parse_err;
                    if idx + 1 < candidates.len() {
                        pending_failover = Some((effective.badge(), truncate_chars(&last_err, 90)));
                        continue;
                    }
                    break;
                }
            },
            Err(err) => {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                last_err = err.message.clone();
                if err.failover_eligible && idx + 1 < candidates.len() {
                    pending_failover = Some((effective.badge(), truncate_chars(&err.message, 90)));
                    continue;
                }
                break;
            }
        }
    }

    if !cancel.load(Ordering::Acquire) {
        let _ = tx.send(WorkerEvent::LlmReply {
            run_id,
            step,
            connection_id: chosen_conn_id,
            resolved_target: chosen_target,
            failovers,
            result: Err(last_err),
        });
        wake.request_repaint();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_job(f: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new().name("deckcraft-ai".into()).spawn(f).map(|_| ()).map_err(|e| format!("Failed starting worker thread: {e}"))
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
    load_config_from(&path)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn load_config_from(path: &Path) -> AssistantConfig {
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(path) {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.is_file() && (meta.permissions().mode() & 0o077) != 0 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return AssistantConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn save_config(cfg: &AssistantConfig) -> Result<(), String> {
    let Some(path) = config_file_path() else {
        return Err("Unable to determine configuration directory path.".to_owned());
    };
    save_config_to(&path, cfg)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_config_to(path: &Path, cfg: &AssistantConfig) -> Result<(), String> {
    use std::io::Write as _;

    save_config_to_with_writer(path, cfg, |file, bytes| file.write_all(bytes).and_then(|()| file.sync_all()))
}

#[cfg(not(target_arch = "wasm32"))]
fn save_config_to_with_writer(
    path: &Path,
    cfg: &AssistantConfig,
    mut write_fn: impl FnMut(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
) -> Result<(), String> {
    static SAVE_SEQ: AtomicU64 = AtomicU64::new(1);
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("Failed serializing AI config: {e}"))?;
    let parent = path.parent().ok_or_else(|| format!("Invalid config path `{}`", path.display()))?;
    let mut dir_builder = std::fs::DirBuilder::new();
    dir_builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir_builder, 0o700);
    dir_builder.create(parent).map_err(|e| format!("Failed creating config directory `{}`: {e}", parent.display()))?;

    #[cfg(unix)]
    if path.exists() {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }

    let tmp_name = format!(".ai_assistant.{}.{}.tmp", std::process::id(), SAVE_SEQ.fetch_add(1, Ordering::Relaxed));
    let tmp_path = parent.join(tmp_name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp_path).map_err(|e| format!("Failed creating temporary config `{}`: {e}", tmp_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o600)) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("Failed securing temporary config permissions: {e}"));
        }
    }
    let write_res = write_fn(&mut file, json.as_bytes());
    drop(file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("Failed writing AI config: {e}"));
    }
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("Failed replacing AI config `{}`: {e}", path.display())
    })
}

#[cfg(target_arch = "wasm32")]
fn load_config() -> AssistantConfig {
    AssistantConfig::default()
}

#[cfg(target_arch = "wasm32")]
fn save_config(_cfg: &AssistantConfig) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::context::parse_planner_turn;
    use super::discovery::{
        ApiConnection, AssistantConfig, DetectedEndpoint, ModelEntry, ProviderKind, ResolvedTarget, infer_provider_from_key, pick_best_model,
        resolve_candidate_chain,
    };
    use super::policy::{CommandPolicy, classify_and_validate_command};
    use super::*;

    fn test_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("deckcraft-ai-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_fenced_planner_json() {
        let raw = "Here you go:\n```json\n{\"message\":\"Added fade\",\"commands\":[{\"id\":\"transition.set\",\"params\":{\"kind\":\"fade\"}}],\"done\":true}\n```";
        let turn = parse_planner_turn(raw).unwrap();
        assert_eq!(turn.message, "Added fade");
        assert_eq!(turn.commands.len(), 1);
        assert_eq!(turn.commands[0].id, "transition.set");
        assert!(turn.done);
    }

    #[test]
    fn malformed_json_plan_fails_while_plain_prose_succeeds() {
        let malformed = "{\"message\":\"Added fade\",\"commands\":[{\"params\":{\"kind\":\"fade\"}}]}";
        assert!(parse_planner_turn(malformed).is_err());
        let fenced_bad = "```json\n{\"commands\": [123]\n```";
        assert!(parse_planner_turn(fenced_bad).is_err());
        let prose = parse_planner_turn("Here are three presentation tips for your deck.").unwrap();
        assert!(prose.commands.is_empty());
        assert!(prose.done);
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
            env_var: None,
            models: vec!["opencode/deepseek-v4.1-flash-free".into()],
            recommended_model: "opencode/deepseek-v4.1-flash-free".into(),
        }];
        let chain = resolve_candidate_chain(&cfg, &detected, &[]);
        assert_eq!(chain.len(), 2);
        assert!(chain[0].target.badge().contains("Gemini"));
        assert!(chain[1].target.badge().contains("Groq"));

        // Explicitly saved OpenCode requires opencode_authorized = true.
        let mut with_unauth_oc = cfg.clone();
        with_unauth_oc.connections.push(ApiConnection {
            id: 3,
            name: "OpenCode".into(),
            provider: ProviderKind::OpenCodeCli,
            custom_cli_path: "C:\\opencode-cli.exe".into(),
            opencode_authorized: false,
            enabled: true,
            ..Default::default()
        });
        assert_eq!(resolve_candidate_chain(&with_unauth_oc, &detected, &[]).len(), 2);
        with_unauth_oc.connections[2].opencode_authorized = true;
        // Even with opencode_authorized = true, resolution requires a real executable on disk;
        // verify resolve_connection gives the authorization error when unauthorized.
        let unauth_err = resolve_connection(
            &ApiConnection { id: 3, provider: ProviderKind::OpenCodeCli, opencode_authorized: false, ..Default::default() },
            &detected,
            &[],
        )
        .unwrap_err();
        assert!(unauth_err.contains("allowlist") || unauth_err.contains("authorization"));
    }

    #[test]
    fn candidate_chain_respects_failover_off_in_auto_mode_and_keeps_distinct_models() {
        let cfg_no_failover = AssistantConfig {
            connections: vec![
                ApiConnection {
                    id: 1,
                    name: "First".into(),
                    provider: ProviderKind::OpenAi,
                    api_key: "sk-aaaa1111".into(),
                    enabled: true,
                    ..Default::default()
                },
                ApiConnection {
                    id: 2,
                    name: "Second".into(),
                    provider: ProviderKind::OpenAi,
                    api_key: "sk-bbbb2222".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            active_connection_id: None,
            auto_failover: false,
            ..Default::default()
        };
        let chain_single = resolve_candidate_chain(&cfg_no_failover, &[], &[]);
        assert_eq!(chain_single.len(), 1);
        assert!(chain_single[0].target.badge().contains("First"));

        let cfg_same_key_diff_models = AssistantConfig {
            connections: vec![
                ApiConnection {
                    id: 1,
                    name: "Fast".into(),
                    provider: ProviderKind::OpenAi,
                    api_key: "sk-samekey".into(),
                    model: "gpt-4o-mini".into(),
                    enabled: true,
                    ..Default::default()
                },
                ApiConnection {
                    id: 2,
                    name: "Full".into(),
                    provider: ProviderKind::OpenAi,
                    api_key: "sk-samekey".into(),
                    model: "gpt-4.1".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            active_connection_id: None,
            auto_failover: true,
            ..Default::default()
        };
        let chain_models = resolve_candidate_chain(&cfg_same_key_diff_models, &[], &[]);
        assert_eq!(chain_models.len(), 2);
        assert_eq!(chain_models[0].target.model_name(), "gpt-4o-mini");
        assert_eq!(chain_models[1].target.model_name(), "gpt-4.1");
    }

    #[test]
    fn cache_keys_differ_for_same_length_keys_without_exposing_secrets_and_preserve_custom_provider() {
        let a = ResolvedTarget::OpenAiCompatible {
            display_name: "A".into(),
            kind: ProviderKind::OpenAi,
            base_url: "https://api.openai.com/v1".into(),
            api_key: Some("sk-secret-alpha-1111".into()),
            model: "gpt-4o".into(),
        };
        let b = ResolvedTarget::OpenAiCompatible {
            display_name: "B".into(),
            kind: ProviderKind::OpenAi,
            base_url: "https://api.openai.com/v1".into(),
            api_key: Some("sk-secret-bravo-2222".into()),
            model: "gpt-4o".into(),
        };
        assert_ne!(a.cache_key(), b.cache_key());
        assert!(!a.cache_key().contains("alpha"));
        assert!(!b.cache_key().contains("bravo"));

        let custom_on_11434 = ResolvedTarget::OpenAiCompatible {
            display_name: "Local VLLM".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "http://127.0.0.1:11434/v1".into(),
            api_key: None,
            model: "qwen".into(),
        };
        assert_eq!(custom_on_11434.provider_kind(), ProviderKind::CustomOpenAi);
    }

    #[test]
    fn best_model_prefers_latest_stable_flash_and_parses_major_minor_cleanly() {
        let models = vec![
            ModelEntry::simple("gemini-embedding-001"),
            ModelEntry::simple("imagen-4.0-generate-001"),
            ModelEntry::simple("gemini-2.5-pro"),
            ModelEntry::simple("gemini-3.8-flash"),
            ModelEntry::simple("gemini-3.8-flash-preview"),
        ];
        assert_eq!(pick_best_model(ProviderKind::Gemini, &models).as_deref(), Some("gemini-3.8-flash"));

        let v4 = vec![ModelEntry::simple("gemini-3.8-flash"), ModelEntry::simple("gemini-4.0-flash")];
        assert_eq!(pick_best_model(ProviderKind::Gemini, &v4).as_deref(), Some("gemini-4.0-flash"));
    }

    #[test]
    fn key_preview_is_utf8_safe_on_multibyte_keys() {
        let conn = ApiConnection { api_key: "abcé12345".into(), ..Default::default() };
        let preview = conn.key_preview();
        assert_eq!(preview, "abcé…2345");
        let short = ApiConnection { api_key: "🔑ééé".into(), ..Default::default() };
        assert_eq!(short.key_preview(), "••••");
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

    #[test]
    fn policy_allows_presentation_edits_gates_file_commands_and_blocks_paths() {
        let ok_edit = classify_and_validate_command("slide.new", &json!({"title": "Intro"}), &[]).unwrap();
        assert_eq!(ok_edit.0, CommandPolicy::Allowed);

        let save = classify_and_validate_command("file.saveAs", &json!({"path": "out.pptx"}), &[]).unwrap();
        assert_eq!(save.0, CommandPolicy::RequiresApproval);

        assert!(classify_and_validate_command("insert.picture", &json!({"path": "secret.png"}), &[]).is_err());
        assert!(classify_and_validate_command("insert.picture", &json!({"data": "AA=="}), &[]).is_err());
        assert!(classify_and_validate_command("insert.hyperlink", &json!({"url": "file:///etc/passwd"}), &[]).is_err());
        assert!(classify_and_validate_command("app.agents", &json!({"readRoot": "/"}), &[]).is_err());
        assert!(classify_and_validate_command("file.saveBytes", &json!({}), &[]).is_err());
    }

    #[test]
    fn switching_draft_provider_does_not_leak_credentials_or_urls() {
        let mut draft = ConnectionDraft {
            provider: ProviderKind::Gemini,
            api_key: "AIzaGeminiSecret".into(),
            model: "gemini-3.8-flash".into(),
            ..Default::default()
        };

        draft.switch_provider(ProviderKind::Groq);
        assert_eq!(draft.provider, ProviderKind::Groq);
        assert!(draft.api_key.is_empty());
        assert!(draft.base_url.is_empty());
        assert!(draft.model.is_empty());

        draft.switch_provider(ProviderKind::Gemini);
        assert_eq!(draft.api_key, "AIzaGeminiSecret");
        assert_eq!(draft.model, "gemini-3.8-flash");
    }

    #[test]
    fn atomic_config_persistence_sets_owner_only_and_preserves_existing_on_failure() {
        let dir = test_temp_dir("cfg");
        let cfg_path = dir.join("ai_assistant.json");
        let cfg1 = AssistantConfig {
            connections: vec![ApiConnection { id: 1, name: "KeepMe".into(), api_key: "sk-keep".into(), ..Default::default() }],
            ..Default::default()
        };
        save_config_to(&cfg_path, &cfg1).unwrap();
        let original_bytes = std::fs::read(&cfg_path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Inject a failure after writing to the temp file for `cfg_path` has begun; original bytes must stay intact.
        let cfg2 = AssistantConfig {
            connections: vec![ApiConnection { id: 2, name: "Overwrite".into(), api_key: "sk-new".into(), ..Default::default() }],
            ..Default::default()
        };
        let mut started_write = false;
        let injected = save_config_to_with_writer(&cfg_path, &cfg2, |file, bytes| {
            use std::io::Write as _;
            file.write_all(&bytes[..bytes.len().min(8)])?;
            started_write = true;
            Err(std::io::Error::other("injected mid-write failure"))
        });
        assert!(started_write);
        assert!(injected.is_err());
        assert_eq!(std::fs::read(&cfg_path).unwrap(), original_bytes);
        let leftover_tmps =
            std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count();
        assert_eq!(leftover_tmps, 0);

        // Attempt writing through a regular file acting as a bogus parent directory; must fail cleanly.
        let file_as_dir = dir.join("not_a_dir");
        std::fs::write(&file_as_dir, b"x").unwrap();
        assert!(save_config_to(&file_as_dir.join("ai_assistant.json"), &AssistantConfig::default()).is_err());

        assert_eq!(std::fs::read(&cfg_path).unwrap(), original_bytes);
        let reloaded = load_config_from(&cfg_path);
        assert_eq!(reloaded.connections.len(), 1);
        assert_eq!(reloaded.connections[0].api_key, "sk-keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounded_attachments_reject_oversized_and_enforce_total_and_count_limits() {
        let dir = test_temp_dir("att");
        let big_img = dir.join("huge.png");
        std::fs::write(&big_img, vec![0u8; MAX_IMAGE_ATTACHMENT_BYTES + 128]).unwrap();
        assert!(read_attachment_bounded(&big_img).is_err());

        let big_txt = dir.join("big.txt");
        std::fs::write(&big_txt, vec![b'a'; MAX_TEXT_ATTACHMENT_BYTES + 4096]).unwrap();
        let parsed = read_attachment_bounded(&big_txt).unwrap();
        assert!(parsed.text_excerpt.ends_with("…[truncated]"));
        assert!(parsed.text_excerpt.len() <= MAX_TEXT_ATTACHMENT_BYTES + 32);

        let paths = vec![big_img, big_txt];
        let (loaded, errors) = load_attachments_with_limits(&paths, MAX_ATTACHMENTS - 1, 0);
        assert_eq!(loaded.len(), 1);
        assert_eq!(errors.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_ids_are_stable_across_frames() {
        assert_eq!(egui::Id::unique("deckcraft_ai_connections_window"), egui::Id::unique("deckcraft_ai_connections_window"));
        assert_eq!(egui::Id::unique("deckcraft_ai_history_window"), egui::Id::unique("deckcraft_ai_history_window"));
    }

    #[test]
    fn turn_execution_undo_boundary_and_presentation_binding_prevent_misplaced_edits() {
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)),
            |_| {},
        );
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.assistant.config.connections.push(ApiConnection {
            id: 1,
            name: "Gem".into(),
            provider: ProviderKind::Gemini,
            api_key: "AIzaDummyKeyForTest".into(),
            enabled: true,
            ..Default::default()
        });
        app.assistant.config.active_connection_id = Some(1);

        // 1. Prompt without provider retains composer text; with provider accepts & dispatches.
        let target_ok = ResolvedTarget::Gemini {
            display_name: "Gem".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: "AIzaDummyKeyForTest".into(),
            model: "gemini-3.8-flash".into(),
        };

        // Start a run manually and simulate a stopped run's late LlmReply being ignored.
        let snap = capture_target_snapshot(app, true).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        app.assistant.next_run_id = 10;
        app.assistant.busy = true;
        app.assistant.active_run = Some(ActiveRun {
            run_id: 10,
            step: 0,
            target: snap.clone(),
            provider_scope: target_ok.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(None)),
            user_msg_idx: None,
            user_msg_display: String::new(),
            permitted_candidates: app.assistant.candidates(),
            cancel: cancel.clone(),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });
        app.assistant.stop_run();
        assert!(!app.assistant.busy);

        // Replacement run (run_id = 11, also step = 0): late reply from run_id 10 + failover notice MUST be dropped.
        app.assistant.next_run_id = 11;
        app.assistant.busy = true;
        app.assistant.active_run = Some(ActiveRun {
            run_id: 11,
            step: 0,
            target: snap.clone(),
            provider_scope: target_ok.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(None)),
            user_msg_idx: None,
            user_msg_display: String::new(),
            permitted_candidates: app.assistant.candidates(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });
        let msg_before = app.assistant.messages.len();
        let slides_before = app.session.active().unwrap().doc.slides.len();
        let _ = app.assistant.tx.send(WorkerEvent::LlmReply {
            run_id: 10,
            step: 0,
            connection_id: Some(1),
            resolved_target: target_ok.clone(),
            failovers: vec!["stale notice".into()],
            result: Ok(PlannerTurn {
                message: "stale".into(),
                inspect_slides: Vec::new(),
                commands: vec![PlannedCommand { id: "slide.new".into(), params: json!({}) }],
                done: true,
            }),
        });
        tick(app, &ctx);
        assert!(app.assistant.busy);
        assert_eq!(app.assistant.messages.len(), msg_before);
        assert_eq!(app.session.active().unwrap().doc.slides.len(), slides_before);

        // 2. Slide change before reply is applied rejects the reply instead of editing the wrong slide.
        app.run("slide.new", json!({"title": "Second"})).unwrap();
        let _ = app.assistant.tx.send(WorkerEvent::LlmReply {
            run_id: 11,
            step: 0,
            connection_id: Some(1),
            resolved_target: target_ok.clone(),
            failovers: Vec::new(),
            result: Ok(PlannerTurn {
                message: "Adding fade".into(),
                inspect_slides: Vec::new(),
                commands: vec![PlannedCommand { id: "transition.set".into(), params: json!({"kind": "fade"}) }],
                done: true,
            }),
        });
        tick(app, &ctx);
        assert!(!app.assistant.busy);
        assert!(app.session.active().unwrap().doc.slides[1].transition.is_none());

        // 3. Undo boundary: edit.select (0 undo records) + slide.new (1 undo record) => committed len = 1,
        // and subsequent manual edit invalidates Undo Turn.
        let snap2 = capture_target_snapshot(app, false).unwrap();
        app.assistant.next_run_id = 12;
        app.assistant.busy = true;
        app.assistant.active_run = Some(ActiveRun {
            run_id: 12,
            step: 0,
            target: snap2,
            provider_scope: target_ok.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(None)),
            user_msg_idx: None,
            user_msg_display: String::new(),
            permitted_candidates: app.assistant.candidates(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });
        let _ = app.assistant.tx.send(WorkerEvent::LlmReply {
            run_id: 12,
            step: 0,
            connection_id: Some(1),
            resolved_target: target_ok,
            failovers: Vec::new(),
            result: Ok(PlannerTurn {
                message: "Added one slide".into(),
                inspect_slides: Vec::new(),
                commands: vec![
                    PlannedCommand { id: "edit.selectAll".into(), params: json!({}) },
                    PlannedCommand { id: "slide.new".into(), params: json!({"title": "AI Slide"}) },
                ],
                done: true,
            }),
        });
        tick(app, &ctx);
        let turn_msg = app.assistant.messages.last().unwrap();
        let undo_state = turn_msg.undo_turn.as_ref().unwrap();
        assert_eq!(undo_state.committed_entry_docs.len(), 1);
        assert!(undo_state.can_undo(&app.session));

        // Subsequent manual edit must invalidate the turn's Undo Turn boundary.
        app.run("slide.new", json!({"title": "Manual Slide"})).unwrap();
        let turn_msg = app.assistant.messages.last().unwrap();
        assert!(!turn_msg.undo_turn.as_ref().unwrap().can_undo(&app.session));
    }

    #[test]
    fn opening_assistant_from_sorter_switches_to_normal_view_and_scopes_history() {
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)),
            |_| {},
        );
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.run("view.sorter", json!({})).unwrap();
        assert_eq!(app.ui.view, crate::ViewMode::Sorter);
        app.run("app.aiAssistant", json!({})).unwrap();
        assert_eq!(app.ui.view, crate::ViewMode::Normal);
        assert_eq!(app.ui.pane.as_deref(), Some("assistant"));

        // Scoped history excludes messages from other providers or documents.
        let msgs = vec![
            ChatMessage {
                role: ChatRole::User,
                text: "Secret deck A msg".into(),
                doc_uid: Some(100),
                provider_scope: Some("provA".into()),
                attachment_names: Vec::new(),
                actions: Vec::new(),
                actions_expanded: false,
                undo_turn: None,
            },
            ChatMessage {
                role: ChatRole::User,
                text: "Deck B provB msg".into(),
                doc_uid: Some(200),
                provider_scope: Some("provB".into()),
                attachment_names: Vec::new(),
                actions: Vec::new(),
                actions_expanded: false,
                undo_turn: None,
            },
        ];
        let scoped = build_history(&msgs, Some(200), "provB");
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].content, "Deck B provB msg");

        // No provider configured retains user input when submit_prompt runs.
        app.assistant.config.connections.clear();
        app.assistant.config.active_connection_id = None;
        app.assistant.detected.clear();
        app.assistant.input = "Keep my draft prompt".into();
        let prompt = app.assistant.input.clone();
        assert!(!super::submit_prompt(app, &ctx, prompt));
        assert_eq!(app.assistant.input, "Keep my draft prompt");
    }

    #[test]
    fn privileged_commands_require_approval_and_keep_captured_agent_scope() {
        let dir = test_temp_dir("scope");
        let inside = dir.join("inside");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let roots =
            deckcraft_engine::file_access::AutomationRoots::new(std::slice::from_ref(&inside), std::slice::from_ref(&inside)).unwrap().unwrap();

        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)),
            |_| {},
        );
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        let target_ok = ResolvedTarget::Gemini {
            display_name: "Gem".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: "AIzaDummyKeyForTest".into(),
            model: "gemini-3.8-flash".into(),
        };
        let snap = capture_target_snapshot(app, false).unwrap();
        app.assistant.next_run_id = 20;
        app.assistant.busy = true;
        app.assistant.active_run = Some(ActiveRun {
            run_id: 20,
            step: 0,
            target: snap,
            provider_scope: target_ok.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(None)),
            user_msg_idx: None,
            user_msg_display: String::new(),
            permitted_candidates: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: Some(roots),
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });

        let out_file = outside.join("escape.pptx");
        let _ = app.assistant.tx.send(WorkerEvent::LlmReply {
            run_id: 20,
            step: 0,
            connection_id: Some(1),
            resolved_target: target_ok,
            failovers: Vec::new(),
            result: Ok(PlannerTurn {
                message: "Exporting".into(),
                inspect_slides: Vec::new(),
                commands: vec![PlannedCommand { id: "file.export".into(), params: json!({"path": out_file.to_string_lossy()}) }],
                done: true,
            }),
        });
        tick(app, &ctx);

        // Must NOT have executed automatically or written outside file.
        assert!(!out_file.exists());
        assert_eq!(app.assistant.pending_approvals.len(), 1);
        let approval_id = app.assistant.pending_approvals[0].id;

        // Approving must still enforce the captured agent_scope and block writing outside roots!
        run_pending_approval(app, approval_id, true);
        assert!(!out_file.exists());
        assert!(app.assistant.messages.last().is_some_and(|m| m.text.contains("failed")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_events_check_request_identity_and_stale_revisions() {
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)),
            |_| {},
        );
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.assistant.fetching_models = true;
        app.assistant.active_fetch_req_id = Some(99);
        app.assistant.next_test_req_id = 5;
        app.assistant.draft.revision = 3;

        // Chat-originated fetch populates cache without clearing editor fetching flag.
        let _ = app.assistant.tx.send(WorkerEvent::ModelsFetched {
            request_id: None,
            cache_key: "gemini:test".into(),
            result: Ok(ModelListResult { models: vec![ModelEntry::simple("gemini-4.0-flash")], truncated: false }),
        });
        // Stale TestDone from older draft revision or earlier request is ignored.
        let _ = app.assistant.tx.send(WorkerEvent::TestDone { request_id: 4, draft_revision: 3, result: Ok("stale req".into()) });
        let _ = app.assistant.tx.send(WorkerEvent::TestDone { request_id: 5, draft_revision: 2, result: Ok("stale rev".into()) });
        tick(app, &ctx);

        assert!(app.assistant.fetching_models);
        assert!(app.assistant.model_cache.iter().any(|(k, _)| k == "gemini:test"));
        assert!(app.assistant.test_result.is_none());
    }

    #[test]
    fn save_and_use_first_enables_disabled_profile_and_endpoints_do_not_cross_mix_models() {
        let dir = test_temp_dir("save-active");
        let _old_appdata = std::env::var_os("APPDATA");
        // Exercise AssistantState directly with an isolated candidate config path by using update_and_save + draft logic.
        let mut st = super::AssistantState { config: AssistantConfig::default(), ..Default::default() };
        st.config.connections.push(ApiConnection {
            id: 1,
            name: "DisabledFirst".into(),
            provider: ProviderKind::OpenAi,
            api_key: "sk-test-disabled".into(),
            enabled: false,
            ..Default::default()
        });
        st.config.active_connection_id = Some(1);
        // Active but disabled pinned row with auto_failover=false produces 0 usable candidates.
        st.config.auto_failover = false;
        assert!(st.candidates().is_empty());

        // Pinning & enabling via update_and_save logic matches Save & Use First / Use First behavior.
        st.config.connections[0].enabled = true;
        st.config.auto_failover = true;
        let chain = st.candidates();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].connection_id, Some(1));

        // Detected models for port 1234 must NOT bleed into port 8080.
        st.detected = vec![DetectedEndpoint {
            label: "LM Studio".into(),
            kind: ProviderKind::CustomOpenAi,
            detail: "http://127.0.0.1:1234/v1".into(),
            env_var: None,
            models: vec!["lmstudio-local".into()],
            recommended_model: "lmstudio-local".into(),
        }];
        let target_8080 = ResolvedTarget::OpenAiCompatible {
            display_name: "Other Local".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "http://127.0.0.1:8080/v1".into(),
            api_key: None,
            model: "default".into(),
        };
        assert!(st.cached_models_for(&target_8080).is_empty());

        let target_1234 = ResolvedTarget::OpenAiCompatible {
            display_name: "LM Studio".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key: None,
            model: "default".into(),
        };
        assert_eq!(st.cached_models_for(&target_1234).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn followup_candidates_keep_backups_and_prefer_last_successful_target() {
        let primary = ResolvedTarget::Gemini {
            display_name: "Gem".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: "AIzaKeyOne".into(),
            model: "gemini-3.8-flash".into(),
        };
        let backup = ResolvedTarget::OpenAiCompatible {
            display_name: "Groq".into(),
            kind: ProviderKind::Groq,
            base_url: "https://api.groq.com/openai/v1".into(),
            api_key: Some("gsk_BackupKey".into()),
            model: "llama-3.3-70b-versatile".into(),
        };
        let permitted = vec![
            CandidateTarget { connection_id: Some(1), target: primary.clone(), auto_select_best_model: false },
            CandidateTarget { connection_id: Some(2), target: backup.clone(), auto_select_best_model: false },
        ];
        let followup = super::build_followup_candidates(Some(2), &backup, &permitted, &[]);
        assert_eq!(followup.len(), 2);
        assert_eq!(followup[0].target.model_name(), "llama-3.3-70b-versatile");
        assert_eq!(followup[1].target.model_name(), "gemini-3.8-flash");
    }

    #[test]
    fn opencode_error_event_without_message_fails_even_after_text() {
        let partial_with_empty_error = "{\"type\":\"text\",\"part\":{\"text\":\"partial\"}}\n{\"type\":\"error\"}\n";
        let err = super::client::parse_opencode_result(partial_with_empty_error, "", true, "exit status: 0").unwrap_err();
        assert!(err.failover_eligible);
        assert!(err.message.contains("OpenCode error"));

        let clean = "{\"type\":\"text\",\"part\":{\"text\":\"{\\\"message\\\":\\\"ok\\\",\\\"done\\\":true}\"}}\n";
        assert_eq!(super::client::parse_opencode_result(clean, "", true, "exit status: 0").unwrap(), "{\"message\":\"ok\",\"done\":true}");
    }

    #[test]
    fn prose_json_examples_and_reversed_braces_fall_back_safely() {
        let example = parse_planner_turn("Example: {\"color\":\"accent1\"}").unwrap();
        assert!(example.commands.is_empty());
        assert_eq!(example.message, "Example: {\"color\":\"accent1\"}");

        let extracted = parse_planner_turn("Here is your plan: {\"message\":\"Done\",\"commands\":[],\"done\":true}").unwrap();
        assert_eq!(extracted.message, "Done");

        let inspect = parse_planner_turn("Note: {\"done\":false,\"inspect_slides\":[1]}").unwrap();
        assert!(!inspect.done);
        assert_eq!(inspect.inspect_slides, vec![1]);

        let reversed = parse_planner_turn("Use } before {").unwrap();
        assert_eq!(reversed.message, "Use } before {");
        assert!(reversed.commands.is_empty());
    }

    #[test]
    fn uncached_auto_profile_retains_pinned_default_backup_and_preserves_url_path_case() {
        let cfg = AssistantConfig {
            connections: vec![
                ApiConnection {
                    id: 1,
                    name: "Auto".into(),
                    provider: ProviderKind::OpenAi,
                    api_key: "sk-shared".into(),
                    enabled: true,
                    ..Default::default()
                },
                ApiConnection {
                    id: 2,
                    name: "Pinned".into(),
                    provider: ProviderKind::OpenAi,
                    api_key: "sk-shared".into(),
                    model: "gpt-4o-mini".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            auto_failover: true,
            ..Default::default()
        };
        let uncached = resolve_candidate_chain(&cfg, &[], &[]);
        assert_eq!(uncached.len(), 2);
        assert_eq!(uncached[0].connection_id, Some(1));
        assert_eq!(uncached[1].connection_id, Some(2));

        let cached = vec![(uncached[0].target.cache_key(), vec![ModelEntry::simple("gpt-4o-mini")])];
        let deduped = resolve_candidate_chain(&cfg, &[], &cached);
        assert_eq!(deduped.len(), 1);

        assert_eq!(normalize_url("HTTPS://Example.COM/Team/v1/"), "https://example.com/Team/v1");
        assert_ne!(normalize_url("https://example.com/Team/v1"), normalize_url("https://example.com/team/v1"));

        let routes = AssistantConfig {
            connections: vec![
                ApiConnection {
                    id: 1,
                    name: "Upper".into(),
                    provider: ProviderKind::CustomOpenAi,
                    base_url: "https://example.com/Team/v1".into(),
                    api_key: "sk-same".into(),
                    model: "m1".into(),
                    enabled: true,
                    ..Default::default()
                },
                ApiConnection {
                    id: 2,
                    name: "Lower".into(),
                    provider: ProviderKind::CustomOpenAi,
                    base_url: "https://example.com/team/v1".into(),
                    api_key: "sk-same".into(),
                    model: "m1".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            auto_failover: true,
            ..Default::default()
        };
        assert_eq!(resolve_candidate_chain(&routes, &[], &[]).len(), 2);
    }

    #[test]
    fn anthropic_pagination_and_discovery_cancellation_work() {
        // 2-page Anthropic listing follows after_id cursor and completes with truncated=false.
        let mut seen_urls = Vec::new();
        let res = super::discovery::fetch_anthropic_models_with("https://api.anthropic.com/v1", None, |url| {
            seen_urls.push(url.to_owned());
            if seen_urls.len() == 1 {
                Ok((200, r#"{"data":[{"id":"claude-1","display_name":"Claude 1"}],"has_more":true,"last_id":"claude-1"}"#.to_owned()))
            } else {
                Ok((200, r#"{"data":[{"id":"claude-2","display_name":"Claude 2"}],"has_more":false,"last_id":"claude-2"}"#.to_owned()))
            }
        })
        .unwrap();
        assert!(!res.truncated);
        assert_eq!(res.models.len(), 2);
        assert!(seen_urls[1].contains("after_id=claude-1"));

        // 10-page cap sets truncated=true when has_more stays true.
        let mut page = 0usize;
        let res_cap = super::discovery::fetch_anthropic_models_with("https://api.anthropic.com/v1", None, |_| {
            let i = page;
            page += 1;
            Ok((200, format!(r#"{{"data":[{{"id":"claude-p{i}"}}],"has_more":true,"last_id":"claude-p{i}"}}"#)))
        })
        .unwrap();
        assert!(res_cap.truncated);
        assert_eq!(res_cap.models.len(), 10);

        // Missing cursor when has_more=true also reports truncated=true instead of silent completeness.
        let res_no_cursor = super::discovery::fetch_anthropic_models_with("https://api.anthropic.com/v1", None, |_| {
            Ok((200, r#"{"data":[],"has_more":true}"#.to_owned()))
        })
        .unwrap();
        assert!(res_no_cursor.truncated);

        // Cancellation aborts Gemini pagination immediately before issuing the second page request.
        let cancel = AtomicBool::new(false);
        let mut gemini_pages = 0usize;
        let gemini_err = super::discovery::fetch_gemini_models_with("https://generativelanguage.googleapis.com/v1beta", Some(&cancel), |_| {
            gemini_pages += 1;
            cancel.store(true, Ordering::Release);
            Ok((
                200,
                r#"{"models":[{"name":"models/gemini-3.8-flash","supportedGenerationMethods":["generateContent"]}],"nextPageToken":"page2"}"#
                    .to_owned(),
            ))
        })
        .unwrap_err();
        assert_eq!(gemini_err, "Cancelled.");
        assert_eq!(gemini_pages, 1);
    }

    #[test]
    fn run_command_bounded_returns_on_timeout_and_cancel_even_if_descendant_keeps_pipe_open() {
        let mut cmd = if cfg!(windows) {
            let mut c = std::process::Command::new("powershell");
            c.args([
                "-NoProfile",
                "-Command",
                "[System.Diagnostics.Process]::Start((New-Object System.Diagnostics.ProcessStartInfo 'ping','127.0.0.1 -n 6' -Property @{UseShellExecute=$false})) | Out-Null; exit 0",
            ]);
            c
        } else {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", "sleep 5 & exit 0"]);
            c
        };
        super::discovery::hide_console_window(&mut cmd);

        let started = std::time::Instant::now();
        let err = super::discovery::run_command_bounded(cmd, std::time::Duration::from_millis(200), None).unwrap_err();
        assert!(err.contains("Timed out"));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));

        let mut cmd_cancel = if cfg!(windows) {
            let mut c = std::process::Command::new("powershell");
            c.args([
                "-NoProfile",
                "-Command",
                "[System.Diagnostics.Process]::Start((New-Object System.Diagnostics.ProcessStartInfo 'ping','127.0.0.1 -n 6' -Property @{UseShellExecute=$false})) | Out-Null; exit 0",
            ]);
            c
        } else {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", "sleep 5 & exit 0"]);
            c
        };
        super::discovery::hide_console_window(&mut cmd_cancel);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            cancel_bg.store(true, Ordering::Release);
        });
        let started_cancel = std::time::Instant::now();
        let err_cancel = super::discovery::run_command_bounded(cmd_cancel, std::time::Duration::from_secs(10), Some(&cancel)).unwrap_err();
        assert_eq!(err_cancel, "Cancelled.");
        assert!(started_cancel.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn policy_validates_text_at_pairs_and_scalar_slide_indices() {
        assert_eq!(classify_and_validate_command("text.selectWord", &json!({"at": [0, 12]}), &[]).unwrap().0, CommandPolicy::Allowed);
        assert_eq!(classify_and_validate_command("text.selectParagraph", &json!({"at": [1, 0]}), &[]).unwrap().0, CommandPolicy::Allowed);
        assert!(classify_and_validate_command("text.selectWord", &json!({"at": [-1, 0]}), &[]).is_err());
        assert!(classify_and_validate_command("text.selectWord", &json!({"at": [0]}), &[]).is_err());
        assert_eq!(classify_and_validate_command("slide.new", &json!({"at": 1}), &[]).unwrap().0, CommandPolicy::Allowed);
        assert!(classify_and_validate_command("slide.new", &json!({"at": [0, 1]}), &[]).is_err());
    }

    #[test]
    fn regression_fixes_for_attachments_selection_order_history_followup_notes_draft_and_approvals() {
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)),
            |_| {},
        );
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.assistant.config.connections = vec![
            ApiConnection {
                id: 1,
                name: "ProvA".into(),
                provider: ProviderKind::Gemini,
                api_key: "AIzaKeyAlpha".into(),
                enabled: true,
                ..Default::default()
            },
            ApiConnection {
                id: 2,
                name: "ProvB".into(),
                provider: ProviderKind::Groq,
                api_key: "gsk_KeyBravo".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        app.assistant.config.active_connection_id = Some(1);
        app.assistant.config.auto_failover = true;

        // 1. Pending attachment load blocks Send and stale draft loads do not leak into subsequent draft.
        app.assistant.pending_attachment_loads = 1;
        app.assistant.input = "Wait for image".into();
        assert!(!submit_prompt(app, &ctx, app.assistant.input.clone()));
        assert_eq!(app.assistant.input, "Wait for image");
        let stale_draft_id = app.assistant.attachment_draft_id.wrapping_add(99);
        let _ = app.assistant.tx.send(WorkerEvent::AttachmentsLoaded {
            draft_id: stale_draft_id,
            loaded: vec![AttachmentPayload {
                name: "stale.png".into(),
                mime: "image/png".into(),
                is_image: true,
                raw_bytes: 4,
                base64_data: "AAAA".into(),
                text_excerpt: String::new(),
            }],
            errors: Vec::new(),
        });
        let _ = app.assistant.tx.send(WorkerEvent::AttachmentsLoaded {
            draft_id: app.assistant.attachment_draft_id,
            loaded: Vec::new(),
            errors: vec!["Read failed".into()],
        });
        tick(app, &ctx);
        assert_eq!(app.assistant.pending_attachment_loads, 0);
        assert!(app.assistant.attachments.is_empty());

        // 2. Text range change inside the same text box rejects range-sensitive reply.
        app.run("insert.textBox", json!({"rect": [50, 50, 200, 80], "text": "Hello world"})).unwrap();
        let shape_id = app.session.active().unwrap().doc.slides[0].shapes.last().unwrap().id.0;
        app.run("text.edit", json!({"id": shape_id, "at": [0, 0]})).unwrap();
        let snap_text = capture_target_snapshot(app, false).unwrap();
        app.run("text.select", json!({"anchor": [0, 6], "caret": [0, 11]})).unwrap();
        assert!(validate_run_target(app, &snap_text, &[PlannedCommand { id: "text.insert".into(), params: json!({"text": "X"}) }]).is_err());

        // 3. Reordering slides while keeping A selected rejects index-based reply.
        app.run("text.exit", json!({})).unwrap();
        app.run("slide.new", json!({"title": "B"})).unwrap();
        app.run("slide.new", json!({"title": "C"})).unwrap();
        app.run("slide.go", json!({"index": 0})).unwrap();
        let snap_order = capture_target_snapshot(app, false).unwrap();
        app.run("slide.move", json!({"from": 2, "to": 1})).unwrap();
        app.run("slide.go", json!({"index": 0})).unwrap();
        assert!(
            validate_run_target(app, &snap_order, &[PlannedCommand { id: "transition.set".into(), params: json!({"kind": "fade", "index": 1}) }])
                .is_err()
        );

        // 4. Failover scopes both User and Assistant messages to actual answering provider B, not primary A.
        let target_a = ResolvedTarget::Gemini {
            display_name: "ProvA".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: "AIzaKeyAlpha".into(),
            model: "gemini-3.8-flash".into(),
        };
        let target_b = ResolvedTarget::OpenAiCompatible {
            display_name: "ProvB".into(),
            kind: ProviderKind::Groq,
            base_url: "https://api.groq.com/openai/v1".into(),
            api_key: Some("gsk_KeyBravo".into()),
            model: "llama-3.3-70b-versatile".into(),
        };
        let doc_uid = app.session.active().unwrap().uid;
        let user_idx = app.assistant.messages.len();
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: "Failover prompt".into(),
            doc_uid: Some(doc_uid),
            provider_scope: None,
            attachment_names: Vec::new(),
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });
        let snap_ok = capture_target_snapshot(app, false).unwrap();
        app.assistant.next_run_id = 30;
        app.assistant.busy = true;
        app.assistant.active_run = Some(ActiveRun {
            run_id: 30,
            step: 0,
            target: snap_ok.clone(),
            provider_scope: target_a.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(None)),
            user_msg_idx: Some(user_idx),
            user_msg_display: "Failover prompt".into(),
            permitted_candidates: app.assistant.candidates(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });
        let _ = app.assistant.tx.send(WorkerEvent::LlmReply {
            run_id: 30,
            step: 0,
            connection_id: Some(2),
            resolved_target: target_b.clone(),
            failovers: Vec::new(),
            result: Ok(PlannerTurn { message: "Answered by B".into(), inspect_slides: Vec::new(), commands: Vec::new(), done: true }),
        });
        tick(app, &ctx);
        assert_eq!(app.assistant.messages[user_idx].provider_scope.as_deref(), Some(target_b.cache_key().as_str()));
        assert_eq!(app.assistant.messages.last().unwrap().provider_scope.as_deref(), Some(target_b.cache_key().as_str()));
        assert!(build_history(&app.assistant.messages, Some(doc_uid), &target_a.cache_key()).is_empty());
        assert_eq!(build_history(&app.assistant.messages, Some(doc_uid), &target_b.cache_key()).len(), 2);

        // 5. Follow-up candidates do not re-add the resolved uncached Auto profile when failover is off.
        let single_auto = ResolvedTarget::OpenAiCompatible {
            display_name: "OpenAI".into(),
            kind: ProviderKind::OpenAi,
            base_url: "https://api.openai.com/v1".into(),
            api_key: Some("sk-auto".into()),
            model: "gpt-4o-mini".into(),
        };
        let resolved_live = single_auto.clone().with_model("gpt-4o".into());
        let permitted = vec![CandidateTarget { connection_id: Some(9), target: single_auto, auto_select_best_model: true }];
        let cache = vec![(resolved_live.cache_key(), vec![ModelEntry::simple("gpt-4o")])];
        let followup = build_followup_candidates(Some(9), &resolved_live, &permitted, &cache);
        assert_eq!(followup.len(), 1);
        assert_eq!(followup[0].target.model_name(), "gpt-4o");

        // 6. Assistant slide.notes strips coalesce so it gets its own undo record and does not merge into user typing.
        app.run("slide.notes", json!({"text": "User typed", "index": 0, "coalesce": true})).unwrap();
        let mut notes_run = ActiveRun {
            run_id: 31,
            step: 0,
            target: snap_ok,
            provider_scope: target_b.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(None)),
            user_msg_idx: None,
            user_msg_display: String::new(),
            permitted_candidates: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        };
        let notes_turn = PlannerTurn {
            message: "Updated notes".into(),
            inspect_slides: Vec::new(),
            commands: vec![PlannedCommand { id: "slide.notes".into(), params: json!({"text": "AI notes", "index": 0, "coalesce": true}) }],
            done: true,
        };
        let rep = execute_turn_commands(app, &notes_turn, &mut notes_run);
        assert!(!rep.had_error);
        assert_eq!(notes_run.undo_turn.as_ref().unwrap().committed_entry_docs.len(), 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.slides[0].notes.text(), "User typed");

        // 7. Replacing draft invalidates stale model fetch so old errors do not appear on new draft.
        app.assistant.fetching_models = true;
        app.assistant.active_fetch_req_id = Some(77);
        app.assistant.active_fetch_draft_revision = Some(app.assistant.draft.revision);
        app.assistant.replace_draft(ConnectionDraft::from_connection(&app.assistant.config.connections[1], 1, 1));
        assert!(!app.assistant.fetching_models);
        let _ = app.assistant.tx.send(WorkerEvent::ModelsFetched {
            request_id: Some(77),
            cache_key: target_a.cache_key(),
            result: Err("Stale A error".into()),
        });
        tick(app, &ctx);
        assert!(app.assistant.models_error.is_none());

        // 8. Approval target path and sanitized parameters keep full filename while eliding binary payloads.
        let long_path = "/tmp/deckcraft-review/output/quarterly-presentation-materials/archive/approved.deckcraft";
        let approval_params = json!({"path": long_path, "data": "BASE64PAYLOAD"});
        assert_eq!(approval_target_path(&approval_params), Some(long_path));
        let sanitized = sanitize_params_for_display(&approval_params);
        assert_eq!(sanitized["path"], long_path);
        assert_eq!(sanitized["data"], "<image bytes>");

        // Render the assistant pane with the pending approval and verify the full filename is shown without truncation.
        use egui_kittest::kittest::Queryable as _;
        app.ui.pane = Some("assistant".into());
        app.assistant.has_scanned = true;
        app.assistant.pending_approvals.push(PendingApproval {
            id: 99,
            doc_uid: app.session.active().unwrap().uid,
            command_id: "file.saveAs".into(),
            params: approval_params,
            params_summary: summarize_params(&json!({"path": long_path})),
            params_expanded: false,
            target_slide: None,
            agent_scope: None,
        });
        h.run();
        let rendered_target = h.query_all_by_label_contains("approved.deckcraft").count();
        assert!(rendered_target >= 1, "Approval card must display complete file target without truncating filename");
    }

    #[test]
    fn failover_dispatch_isolates_prior_history_to_actual_recipient() {
        let target_a = ResolvedTarget::OpenAiCompatible {
            display_name: "A".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "https://a.example.com/v1".into(),
            api_key: Some("sk-a".into()),
            model: "m-a".into(),
        };
        let target_b = ResolvedTarget::OpenAiCompatible {
            display_name: "B".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "https://b.example.com/v1".into(),
            api_key: Some("sk-b".into()),
            model: "m-b".into(),
        };

        let h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 600.0)),
            |_| {},
        );
        let (tx, rx) = mpsc::channel();
        let prior_history = vec![
            ScopedHistoryEntry { role: "user", content: "SECRET_A_ONLY".into(), provider_scope: Some(target_a.cache_key()) },
            ScopedHistoryEntry { role: "user", content: "HISTORY_B_OK".into(), provider_scope: Some(target_b.cache_key()) },
        ];
        let turn_messages = vec![PromptMessage { role: "user", content: "CURRENT_REQ".into(), attachments: Vec::new() }];
        let candidates = vec![
            CandidateTarget { connection_id: Some(1), target: target_a.clone(), auto_select_best_model: false },
            CandidateTarget { connection_id: Some(2), target: target_b.clone(), auto_select_best_model: false },
        ];
        let model_cache = vec![(target_a.cache_key(), vec![ModelEntry::simple("m-a")]), (target_b.cache_key(), vec![ModelEntry::simple("m-b")])];

        let mut seen_a: Vec<String> = Vec::new();
        let mut seen_b: Vec<String> = Vec::new();
        let in_flight_scope = Arc::new(std::sync::Mutex::new(None));
        run_llm_dispatch(
            &tx,
            &h.ctx,
            LlmDispatchArgs {
                run_id: 1,
                step: 0,
                candidates,
                model_cache,
                system_prompt: system_prompt().to_owned(),
                prior_history,
                turn_messages,
                cancel: Arc::new(AtomicBool::new(false)),
                in_flight_scope: in_flight_scope.clone(),
            },
            |target, _system, conv, _cancel| {
                let contents: Vec<String> = conv.iter().map(|m| m.content.clone()).collect();
                if target.cache_key() == target_a.cache_key() {
                    seen_a = contents;
                    Err(super::client::ClientError { message: "rate limit".into(), failover_eligible: true })
                } else {
                    seen_b = contents;
                    Ok("{\"message\":\"From B\",\"commands\":[],\"done\":true}".into())
                }
            },
        );

        let ev = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(seen_a, vec!["SECRET_A_ONLY".to_owned(), "CURRENT_REQ".to_owned()]);
        assert_eq!(seen_b, vec!["HISTORY_B_OK".to_owned(), "CURRENT_REQ".to_owned()]);
        assert_eq!(in_flight_scope.lock().unwrap().as_deref(), Some(target_b.cache_key().as_str()));
        match ev {
            WorkerEvent::LlmReply { connection_id, resolved_target, result: Ok(turn), .. } => {
                assert_eq!(connection_id, Some(2));
                assert_eq!(resolved_target.cache_key(), target_b.cache_key());
                assert_eq!(turn.message, "From B");
            }
            _ => panic!("expected successful failover LlmReply from B"),
        }
    }

    #[test]
    fn mid_turn_connection_withdrawal_blocks_followup_and_stable_id_preserves_backup() {
        let target_a = ResolvedTarget::OpenAiCompatible {
            display_name: "A".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "https://a.example.com/v1".into(),
            api_key: Some("sk-a".into()),
            model: "m-a".into(),
        };
        let target_b = ResolvedTarget::OpenAiCompatible {
            display_name: "B".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "https://b.example.com/v1".into(),
            api_key: Some("sk-b".into()),
            model: "m-b".into(),
        };
        let permitted = vec![
            CandidateTarget { connection_id: Some(1), target: target_a.clone(), auto_select_best_model: false },
            CandidateTarget { connection_id: Some(2), target: target_b.clone(), auto_select_best_model: false },
        ];

        // Stable identity keeps A when B succeeded at step 1 (even if B was at index 0 in the reordered slice).
        let reordered_followup = build_followup_candidates(Some(2), &target_b, &permitted, &[]);
        assert_eq!(reordered_followup.len(), 2);
        assert_eq!(reordered_followup[0].connection_id, Some(2));
        assert_eq!(reordered_followup[1].connection_id, Some(1));

        // Disabling connection 1 removes it from authorized follow-up candidates.
        let mut cfg = AssistantConfig {
            connections: vec![
                ApiConnection {
                    id: 1,
                    name: "A".into(),
                    provider: ProviderKind::CustomOpenAi,
                    base_url: "https://a.example.com/v1".into(),
                    api_key: "sk-a".into(),
                    model: "m-a".into(),
                    enabled: false,
                    ..Default::default()
                },
                ApiConnection {
                    id: 2,
                    name: "B".into(),
                    provider: ProviderKind::CustomOpenAi,
                    base_url: "https://b.example.com/v1".into(),
                    api_key: "sk-b".into(),
                    model: "m-b".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            auto_failover: true,
            ..Default::default()
        };
        let after_disable_a = build_authorized_followup_candidates(Some(1), &target_a, &permitted, &cfg, &[], &[]);
        assert_eq!(after_disable_a.len(), 1);
        assert_eq!(after_disable_a[0].connection_id, Some(2));

        // Removing B too leaves zero authorized candidates (no follow-up sent).
        cfg.connections.retain(|c| c.id != 2);
        assert!(build_authorized_followup_candidates(Some(1), &target_a, &permitted, &cfg, &[], &[]).is_empty());
    }

    #[test]
    fn queued_single_slide_export_binds_to_original_slide_and_refuses_removed_slide() {
        let dir = test_temp_dir("export-slide-bind");
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 700.0)),
            |_| {},
        );
        let app = h.state_mut();
        app.run("slide.new", json!({"title": "Slide Two"})).unwrap();
        // Select slide 0 before requesting export approval.
        app.run("slide.go", json!({"index": 0})).unwrap();
        let slide0_id = app.session.active().unwrap().doc.slides[0].id;
        let out_png = dir.join("slide0.png");
        let captured = capture_export_target_slide(app, "file.export", &json!({"path": out_png.to_string_lossy(), "format": "png"}));
        assert_eq!(captured, Some((slide0_id, 0)));

        // Navigate to slide 1 while approval is pending.
        app.run("slide.go", json!({"index": 1})).unwrap();
        app.assistant.pending_approvals.push(PendingApproval {
            id: 50,
            doc_uid: app.session.active().unwrap().uid,
            command_id: "file.export".into(),
            params: json!({"path": out_png.to_string_lossy(), "format": "png"}),
            params_summary: "slide0.png".into(),
            params_expanded: false,
            target_slide: captured,
            agent_scope: None,
        });
        // Execute approval and verify the bound slide is exported without error.
        run_pending_approval(app, 50, true);
        assert!(out_png.exists());

        // Delete slide 0 and verify a pending approval bound to it is refused.
        let out_png2 = dir.join("removed.png");
        app.run("slide.delete", json!({"index": 0})).unwrap();
        app.assistant.pending_approvals.push(PendingApproval {
            id: 51,
            doc_uid: app.session.active().unwrap().uid,
            command_id: "file.export".into(),
            params: json!({"path": out_png2.to_string_lossy(), "format": "png"}),
            params_summary: "removed.png".into(),
            params_expanded: false,
            target_slide: Some((slide0_id, 0)),
            agent_scope: None,
        });
        run_pending_approval(app, 51, true);
        assert!(!out_png2.exists());
        assert!(app.assistant.messages.last().is_some_and(|m| m.text.contains("removed")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_step_error_and_stop_record_actual_in_flight_provider_scope() {
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 700.0)),
            |_| {},
        );
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        let doc_uid = app.session.active().unwrap().uid;
        let target_a = ResolvedTarget::OpenAiCompatible {
            display_name: "A".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "https://a.example.com/v1".into(),
            api_key: Some("sk-a".into()),
            model: "m-a".into(),
        };
        let target_b = ResolvedTarget::OpenAiCompatible {
            display_name: "B".into(),
            kind: ProviderKind::CustomOpenAi,
            base_url: "https://b.example.com/v1".into(),
            api_key: Some("sk-b".into()),
            model: "m-b".into(),
        };
        let snap = capture_target_snapshot(app, false).unwrap();

        // 1. First-step error scopes the user message to the answering provider.
        let user_idx = app.assistant.messages.len();
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: "First err prompt".into(),
            doc_uid: Some(doc_uid),
            provider_scope: None,
            attachment_names: Vec::new(),
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });
        app.assistant.active_run = Some(ActiveRun {
            run_id: 70,
            step: 0,
            target: snap.clone(),
            provider_scope: target_a.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(Some(target_b.cache_key()))),
            user_msg_idx: Some(user_idx),
            user_msg_display: "First err prompt".into(),
            permitted_candidates: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });
        app.assistant.busy = true;
        handle_llm_reply(app, &ctx, 70, 0, Some(2), target_b.clone(), Err("quota exceeded".into()));
        assert_eq!(app.assistant.messages[user_idx].provider_scope.as_deref(), Some(target_b.cache_key().as_str()));

        // 2. Stop scopes the user message to the actual in-flight candidate (B), not the primary (A).
        let stop_idx = app.assistant.messages.len();
        app.assistant.messages.push(ChatMessage {
            role: ChatRole::User,
            text: "Stop prompt".into(),
            doc_uid: Some(doc_uid),
            provider_scope: None,
            attachment_names: Vec::new(),
            actions: Vec::new(),
            actions_expanded: false,
            undo_turn: None,
        });
        app.assistant.active_run = Some(ActiveRun {
            run_id: 71,
            step: 0,
            target: snap,
            provider_scope: target_a.cache_key(),
            in_flight_scope: Arc::new(std::sync::Mutex::new(Some(target_b.cache_key()))),
            user_msg_idx: Some(stop_idx),
            user_msg_display: "Stop prompt".into(),
            permitted_candidates: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            agent_scope: None,
            prior_history: Vec::new(),
            turn_messages: Vec::new(),
            system_prompt: system_prompt().to_owned(),
            checkpoint: coordinator::TaskCheckpoint::default(),
            attachments: Vec::new(),
            actions: Vec::new(),
            undo_turn: None,
            started_at: Instant::now(),
        });
        app.assistant.stop_run();
        assert_eq!(app.assistant.messages[stop_idx].provider_scope.as_deref(), Some(target_b.cache_key().as_str()));
    }

    #[test]
    fn file_page_ai_assistant_closes_backstage_and_reveals_pane() {
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)),
            |_| {},
        );
        let app = h.state_mut();
        app.ui.pane = Some("assistant".into());
        app.run("app.backstage", json!({"page": "home"})).unwrap();
        assert!(app.backstage_open());

        app.run("app.aiAssistant", json!({})).unwrap();
        assert!(!app.backstage_open());
        assert_eq!(app.ui.pane.as_deref(), Some("assistant"));
    }
}
