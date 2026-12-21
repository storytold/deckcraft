//! Device discovery, multi-API connection profiles, live paginated model listing, and auto-failover target resolution.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::Value;

use crate::i18n::fmt;

/// Supported AI provider modes for the built-in assistant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    #[default]
    Auto,
    OpenCodeCli,
    OpenCodeZen,
    Gemini,
    Groq,
    OpenRouter,
    OpenAi,
    Anthropic,
    Ollama,
    CustomOpenAi,
}

impl ProviderKind {
    /// Providers a user can add as an explicit connection profile.
    pub const CONNECTABLE: &'static [Self] = &[
        Self::Gemini,
        Self::OpenCodeCli,
        Self::OpenCodeZen,
        Self::Groq,
        Self::OpenRouter,
        Self::OpenAi,
        Self::Anthropic,
        Self::Ollama,
        Self::CustomOpenAi,
    ];

    /// Human-readable label shown in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => tl!("Auto (Best Available)"),
            Self::OpenCodeCli => tl!("OpenCode (Installed on Device)"),
            Self::OpenCodeZen => tl!("OpenCode Zen API"),
            Self::Gemini => tl!("Google Gemini (AI Studio / Paid)"),
            Self::Groq => tl!("Groq (Free / Paid)"),
            Self::OpenRouter => tl!("OpenRouter (Free / Paid)"),
            Self::OpenAi => tl!("OpenAI"),
            Self::Anthropic => tl!("Anthropic Claude"),
            Self::Ollama => tl!("Ollama (Local)"),
            Self::CustomOpenAi => tl!("Custom OpenAI-Compatible"),
        }
    }

    /// Short display name for badges and pills.
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Auto => tl!("Auto"),
            Self::OpenCodeCli => tl!("OpenCode"),
            Self::OpenCodeZen => tl!("OpenCode Zen"),
            Self::Gemini => tl!("Gemini"),
            Self::Groq => tl!("Groq"),
            Self::OpenRouter => tl!("OpenRouter"),
            Self::OpenAi => tl!("OpenAI"),
            Self::Anthropic => tl!("Claude"),
            Self::Ollama => tl!("Ollama"),
            Self::CustomOpenAi => tl!("Custom AI"),
        }
    }

    /// Default endpoint URL for HTTP providers.
    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Auto | Self::OpenCodeCli => "",
            Self::OpenCodeZen => "https://opencode.ai/zen/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::Groq => "https://api.groq.com/openai/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::CustomOpenAi => "http://127.0.0.1:1234/v1",
        }
    }

    /// Fallback default model when live model discovery has not yet returned entries.
    pub fn default_model(self) -> &'static str {
        match self {
            Self::Auto | Self::OpenCodeCli => "opencode/deepseek-v4.1-flash-free",
            Self::OpenCodeZen => "deepseek-v4.1-flash-free",
            Self::Gemini => "gemini-3.8-flash",
            Self::Groq => "llama-3.3-70b-versatile",
            Self::OpenRouter => "deepseek/deepseek-chat-v3-0324:free",
            Self::OpenAi => "gpt-4o-mini",
            Self::Anthropic => "claude-sonnet-4-5",
            Self::Ollama => "llama3.2",
            Self::CustomOpenAi => "default",
        }
    }

    /// Whether this provider expects an API key from the user.
    pub fn uses_api_key(self) -> bool {
        !matches!(self, Self::Auto | Self::OpenCodeCli | Self::Ollama)
    }

    /// Whether this provider exposes an editable Base URL in settings.
    pub fn uses_base_url(self) -> bool {
        matches!(self, Self::Ollama | Self::CustomOpenAi | Self::OpenCodeZen | Self::OpenAi | Self::OpenRouter | Self::Groq)
    }
}

/// A model entry returned dynamically by a provider's model listing endpoint or CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelEntry {
    pub id: String,
    pub display_name: String,
    pub description: String,
}

/// Paginated model listing returned by a provider, with truncation status when more pages remain.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelListResult {
    pub models: Vec<ModelEntry>,
    pub truncated: bool,
}

impl ModelEntry {
    pub fn simple(id: impl Into<String>) -> Self {
        let id = id.into();
        Self { display_name: id.clone(), id, description: String::new() }
    }
}

/// One saved AI API or local runtime connection profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApiConnection {
    pub id: u64,
    pub name: String,
    pub provider: ProviderKind,
    pub api_key: String,
    pub base_url: String,
    /// Empty string means `Default (Auto-Best for DeckCraft)`.
    pub model: String,
    pub custom_cli_path: String,
    /// Optional specific environment variable to read when `api_key` is blank (e.g. `GOOGLE_API_KEY`).
    #[serde(default)]
    pub env_var: String,
    pub enabled: bool,
}

impl Default for ApiConnection {
    fn default() -> Self {
        Self {
            id: 1,
            name: String::new(),
            provider: ProviderKind::Gemini,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            custom_cli_path: String::new(),
            env_var: String::new(),
            enabled: true,
        }
    }
}

impl ApiConnection {
    /// Display title for lists and chat badges.
    pub fn display_title(&self) -> String {
        if self.name.trim().is_empty() { self.provider.short_name().to_owned() } else { self.name.trim().to_owned() }
    }

    /// Masked preview of the key (or "Local / No key"), safe for arbitrary UTF-8 characters.
    pub fn key_preview(&self) -> String {
        let k = self.api_key.trim();
        if k.is_empty() {
            if !self.env_var.trim().is_empty() {
                fmt(tl!("Env: {var}"), &[("var", self.env_var.trim())])
            } else if self.provider.uses_api_key() {
                tl!("Env / No key").to_owned()
            } else {
                tl!("Local / Device").to_owned()
            }
        } else {
            let count = k.chars().count();
            if count <= 8 {
                "••••".to_owned()
            } else {
                let head: String = k.chars().take(4).collect();
                let tail: String = k.chars().skip(count - 4).collect();
                format!("{head}…{tail}")
            }
        }
    }
}

/// Persisted configuration for the AI assistant (multi-API + auto-failover + backward-compatible fields).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssistantConfig {
    pub connections: Vec<ApiConnection>,
    /// `None` means Auto mode (uses highest-priority enabled connection, then local auto-detected fallbacks).
    pub active_connection_id: Option<u64>,
    pub auto_failover: bool,
    pub next_id: u64,
    // Legacy single-provider fields (migrated cleanly on load if `connections` is empty).
    #[serde(default)]
    pub provider: ProviderKind,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub custom_opencode_path: String,
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            connections: Vec::new(),
            active_connection_id: None,
            auto_failover: true,
            next_id: 1,
            provider: ProviderKind::Auto,
            model: String::new(),
            api_key: String::new(),
            base_url: String::new(),
            custom_opencode_path: String::new(),
        }
    }
}

impl AssistantConfig {
    /// Migrates legacy single-connection settings if needed and keeps `next_id` valid.
    pub fn migrate_legacy(mut self) -> Self {
        if self.connections.is_empty() && (!self.api_key.trim().is_empty() || self.provider != ProviderKind::Auto) {
            let kind =
                if self.provider == ProviderKind::Auto { infer_provider_from_key(self.api_key.trim(), self.base_url.trim()) } else { self.provider };
            let id = self.next_id.max(1);
            self.next_id = id + 1;
            self.connections.push(ApiConnection {
                id,
                name: kind.short_name().to_owned(),
                provider: kind,
                api_key: std::mem::take(&mut self.api_key),
                base_url: std::mem::take(&mut self.base_url),
                model: std::mem::take(&mut self.model),
                custom_cli_path: std::mem::take(&mut self.custom_opencode_path),
                env_var: String::new(),
                enabled: true,
            });
            self.active_connection_id = Some(id);
            self.provider = ProviderKind::Auto;
        }
        let max_id = self.connections.iter().map(|c| c.id).max().unwrap_or(0);
        if self.next_id <= max_id {
            self.next_id = max_id + 1;
        }
        self
    }

    /// Allocates a fresh unique connection id.
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }
}

/// A locally discovered AI runtime, server, or credential source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedEndpoint {
    pub label: String,
    pub kind: ProviderKind,
    pub detail: String,
    pub env_var: Option<String>,
    pub models: Vec<String>,
    pub recommended_model: String,
}

/// Resolved backend ready to execute an AI completion request.
#[derive(Clone, Debug)]
pub enum ResolvedTarget {
    OpenCodeCli { display_name: String, executable: PathBuf, model: String },
    OpenAiCompatible { display_name: String, kind: ProviderKind, base_url: String, api_key: Option<String>, model: String },
    Gemini { display_name: String, base_url: String, api_key: String, model: String },
    Anthropic { display_name: String, base_url: String, api_key: String, model: String },
}

impl ResolvedTarget {
    /// Short human-readable label for the panel header badge.
    pub fn badge(&self) -> String {
        match self {
            Self::OpenCodeCli { display_name, model, .. } => format!("{display_name} · {model}"),
            Self::OpenAiCompatible { display_name, model, .. } => format!("{display_name} · {model}"),
            Self::Gemini { display_name, model, .. } => format!("{display_name} · {model}"),
            Self::Anthropic { display_name, model, .. } => format!("{display_name} · {model}"),
        }
    }

    /// Signature identifying the endpoint credentials/URL for caching fetched models without exposing raw keys.
    pub fn cache_key(&self) -> String {
        match self {
            Self::OpenCodeCli { executable, .. } => format!("opencode:{}", executable.display()),
            Self::OpenAiCompatible { kind, base_url, api_key, .. } => {
                let norm = normalize_url(base_url);
                let fp = key_fingerprint(api_key.as_deref().unwrap_or(""));
                format!("oai:{kind:?}:{norm}:{fp}")
            }
            Self::Gemini { base_url, api_key, .. } => {
                let norm = normalize_url(base_url);
                let fp = key_fingerprint(api_key);
                format!("gemini:{norm}:{fp}")
            }
            Self::Anthropic { base_url, api_key, .. } => {
                let norm = normalize_url(base_url);
                let fp = key_fingerprint(api_key);
                format!("anthropic:{norm}:{fp}")
            }
        }
    }

    /// Signature identifying an exact request destination including its selected model for candidate deduplication.
    pub fn request_dedup_key(&self) -> String {
        format!("{}|model:{}", self.cache_key(), self.model_name())
    }

    /// Normalized base URL for HTTP endpoints.
    pub fn normalized_base_url(&self) -> Option<String> {
        match self {
            Self::OpenAiCompatible { base_url, .. } | Self::Gemini { base_url, .. } | Self::Anthropic { base_url, .. } => {
                Some(normalize_url(base_url))
            }
            Self::OpenCodeCli { .. } => None,
        }
    }

    /// Provider kind corresponding to this resolved target.
    pub fn provider_kind(&self) -> ProviderKind {
        match self {
            Self::OpenCodeCli { .. } => ProviderKind::OpenCodeCli,
            Self::OpenAiCompatible { kind, .. } => *kind,
            Self::Gemini { .. } => ProviderKind::Gemini,
            Self::Anthropic { .. } => ProviderKind::Anthropic,
        }
    }

    /// Replaces the model id on this resolved target.
    pub fn with_model(mut self, new_model: String) -> Self {
        match &mut self {
            Self::OpenCodeCli { model, .. } | Self::OpenAiCompatible { model, .. } | Self::Gemini { model, .. } | Self::Anthropic { model, .. } => {
                *model = new_model
            }
        }
        self
    }

    /// Current model string on this target.
    pub fn model_name(&self) -> &str {
        match self {
            Self::OpenCodeCli { model, .. } | Self::OpenAiCompatible { model, .. } | Self::Gemini { model, .. } | Self::Anthropic { model, .. } => {
                model
            }
        }
    }
}

/// One candidate in the priority/failover chain.
#[derive(Clone, Debug)]
pub struct CandidateTarget {
    pub connection_id: Option<u64>,
    pub target: ResolvedTarget,
    pub auto_select_best_model: bool,
}

/// Scans the local device for installed OpenCode CLI, running Ollama/LM Studio servers, and env keys.
#[cfg(not(target_arch = "wasm32"))]
pub fn scan_device(custom_opencode_path: &str) -> Vec<DetectedEndpoint> {
    let mut found = Vec::new();
    if let Some(ep) = detect_opencode_cli(custom_opencode_path) {
        found.push(ep);
    }
    if let Some(ep) = detect_ollama() {
        found.push(ep);
    }
    for (label, url) in [("LM Studio (Local)", "http://127.0.0.1:1234/v1"), ("Local AI Server (8080)", "http://127.0.0.1:8080/v1")] {
        if let Some(ep) = detect_openai_local(label, url) {
            found.push(ep);
        }
    }
    for (env_name, kind, label) in [
        ("GEMINI_API_KEY", ProviderKind::Gemini, "Env: GEMINI_API_KEY"),
        ("GOOGLE_API_KEY", ProviderKind::Gemini, "Env: GOOGLE_API_KEY"),
        ("OPENCODE_API_KEY", ProviderKind::OpenCodeZen, "Env: OPENCODE_API_KEY"),
        ("GROQ_API_KEY", ProviderKind::Groq, "Env: GROQ_API_KEY"),
        ("OPENROUTER_API_KEY", ProviderKind::OpenRouter, "Env: OPENROUTER_API_KEY"),
        ("OPENAI_API_KEY", ProviderKind::OpenAi, "Env: OPENAI_API_KEY"),
        ("ANTHROPIC_API_KEY", ProviderKind::Anthropic, "Env: ANTHROPIC_API_KEY"),
    ] {
        if std::env::var(env_name).is_ok_and(|v| !v.trim().is_empty()) {
            found.push(DetectedEndpoint {
                label: label.to_owned(),
                kind,
                detail: format!("Environment variable {env_name}"),
                env_var: Some(env_name.to_owned()),
                models: Vec::new(),
                recommended_model: kind.default_model().to_owned(),
            });
        }
    }
    found
}

#[cfg(target_arch = "wasm32")]
pub fn scan_device(_custom_opencode_path: &str) -> Vec<DetectedEndpoint> {
    Vec::new()
}

/// Resolves a single `ApiConnection` into a `ResolvedTarget`, using cached models for `Default` if available.
pub fn resolve_connection(conn: &ApiConnection, detected: &[DetectedEndpoint], cached_models: &[ModelEntry]) -> Result<ResolvedTarget, String> {
    let best = pick_best_model(conn.provider, cached_models).unwrap_or_else(|| conn.provider.default_model().to_owned());
    let model = pick_model(&conn.model, &best);
    let key = effective_key(conn.provider, &conn.api_key, &conn.env_var);
    let base = effective_base_url(conn.provider, &conn.base_url);
    let display_name = conn.display_title();
    match conn.provider {
        ProviderKind::Auto => Err(tl!("Select a concrete service provider for this connection.").to_owned()),
        ProviderKind::OpenCodeCli => {
            let oc = detected.iter().find(|d| d.kind == ProviderKind::OpenCodeCli);
            let exe = find_opencode_executable(&conn.custom_cli_path)
                .or_else(|| oc.map(|d| PathBuf::from(&d.detail)))
                .ok_or_else(|| tl!("OpenCode CLI was not found on this device.").to_owned())?;
            let model = if conn.model.trim().is_empty() {
                oc.and_then(|d| {
                    let entries: Vec<ModelEntry> = d.models.iter().map(ModelEntry::simple).collect();
                    pick_best_model(ProviderKind::OpenCodeCli, &entries)
                })
                .unwrap_or(model)
            } else {
                model
            };
            Ok(ResolvedTarget::OpenCodeCli { display_name, executable: exe, model })
        }
        ProviderKind::Gemini => {
            let api_key = key.ok_or_else(|| tl!("Gemini requires an API key.").to_owned())?;
            Ok(ResolvedTarget::Gemini { display_name, base_url: base, api_key, model })
        }
        ProviderKind::Anthropic => {
            let api_key = key.ok_or_else(|| tl!("Anthropic Claude requires an API key.").to_owned())?;
            Ok(ResolvedTarget::Anthropic { display_name, base_url: base, api_key, model })
        }
        ProviderKind::OpenCodeZen
        | ProviderKind::Groq
        | ProviderKind::OpenRouter
        | ProviderKind::OpenAi
        | ProviderKind::Ollama
        | ProviderKind::CustomOpenAi => {
            if matches!(conn.provider, ProviderKind::Groq | ProviderKind::OpenRouter | ProviderKind::OpenAi) && key.is_none() {
                return Err(fmt(tl!("{provider} requires an API key."), &[("provider", conn.provider.label())]));
            }
            Ok(ResolvedTarget::OpenAiCompatible { display_name, kind: conn.provider, base_url: base, api_key: key, model })
        }
    }
}

/// Resolves one enabled connection into a deduplicated `CandidateTarget` in the failover chain.
fn push_candidate(
    conn: &ApiConnection,
    config: &AssistantConfig,
    detected: &[DetectedEndpoint],
    model_cache: &[(String, Vec<ModelEntry>)],
    seen_targets: &mut Vec<String>,
    out: &mut Vec<CandidateTarget>,
) {
    if !conn.enabled || (!config.auto_failover && !out.is_empty()) {
        return;
    }
    if let Ok(mut target) = resolve_connection(conn, detected, &[]) {
        let auto_select_best_model = conn.model.trim().is_empty();
        let ck = target.cache_key();
        let mut resolved_from_cache = false;
        if auto_select_best_model
            && let Some((_, cached)) = model_cache.iter().find(|(k, _)| k == &ck)
            && !cached.is_empty()
        {
            resolved_from_cache = true;
            if let Some(best) = pick_best_model(conn.provider, cached) {
                target = target.with_model(best);
            }
        }
        let has_live_models_in_detected =
            conn.provider == ProviderKind::OpenCodeCli && detected.iter().any(|d| d.kind == ProviderKind::OpenCodeCli && !d.models.is_empty());
        let dedup = if auto_select_best_model && !resolved_from_cache && !has_live_models_in_detected {
            format!("{ck}|auto")
        } else {
            target.request_dedup_key()
        };
        if !seen_targets.contains(&dedup) {
            seen_targets.push(dedup);
            out.push(CandidateTarget { connection_id: (conn.id > 0).then_some(conn.id), target, auto_select_best_model });
        }
    }
}

/// Builds the ordered list of candidate targets for a request (primary + auto-failover backups).
pub fn resolve_candidate_chain(
    config: &AssistantConfig,
    detected: &[DetectedEndpoint],
    model_cache: &[(String, Vec<ModelEntry>)],
) -> Vec<CandidateTarget> {
    let mut out = Vec::new();
    let mut seen_targets = Vec::new();

    // 1. If a specific connection is pinned as active, try it first (and exclusively if failover is off).
    if let Some(active_id) = config.active_connection_id
        && let Some(conn) = config.connections.iter().find(|c| c.id == active_id)
    {
        push_candidate(conn, config, detected, model_cache, &mut seen_targets, &mut out);
        if !config.auto_failover {
            return out;
        }
    }

    // 2. Remaining enabled user-saved connections in priority order.
    for conn in &config.connections {
        if config.active_connection_id != Some(conn.id) {
            push_candidate(conn, config, detected, model_cache, &mut seen_targets, &mut out);
            if !config.auto_failover && !out.is_empty() {
                return out;
            }
        }
    }

    // 3. Auto-detected local servers (Ollama / LM Studio), OpenCode CLI, and environment keys as fallbacks.
    if config.active_connection_id.is_none() || config.auto_failover {
        for ep in detected {
            if !config.auto_failover && !out.is_empty() {
                break;
            }
            let conn = match ep.kind {
                ProviderKind::Ollama | ProviderKind::CustomOpenAi => ApiConnection {
                    id: 0,
                    name: ep.label.clone(),
                    provider: ep.kind,
                    api_key: String::new(),
                    base_url: ep.detail.clone(),
                    model: String::new(),
                    custom_cli_path: String::new(),
                    env_var: String::new(),
                    enabled: true,
                },
                ProviderKind::OpenCodeCli => ApiConnection {
                    id: 0,
                    name: "OpenCode".to_owned(),
                    provider: ProviderKind::OpenCodeCli,
                    api_key: String::new(),
                    base_url: String::new(),
                    model: String::new(),
                    custom_cli_path: ep.detail.clone(),
                    env_var: String::new(),
                    enabled: true,
                },
                kind => {
                    let Some(var_name) = ep.env_var.as_deref() else {
                        continue;
                    };
                    if std::env::var(var_name).ok().is_none_or(|v| v.trim().is_empty()) {
                        continue;
                    }
                    ApiConnection {
                        id: 0,
                        name: ep.label.clone(),
                        provider: kind,
                        api_key: String::new(),
                        base_url: String::new(),
                        model: String::new(),
                        custom_cli_path: String::new(),
                        env_var: var_name.to_owned(),
                        enabled: true,
                    }
                }
            };
            push_candidate(&conn, config, detected, model_cache, &mut seen_targets, &mut out);
        }
    }

    out
}

/// Fetches ALL live accessible chat models from the resolved provider's API or CLI (with pagination).
#[cfg(not(target_arch = "wasm32"))]
pub fn fetch_live_models(target: &ResolvedTarget) -> Result<ModelListResult, String> {
    fetch_live_models_cancellable(target, None)
}

/// Fetches ALL live accessible chat models with cancellation checks between pages and subprocess probes.
#[cfg(not(target_arch = "wasm32"))]
pub fn fetch_live_models_cancellable(target: &ResolvedTarget, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<ModelListResult, String> {
    if is_cancelled(cancel) {
        return Err("Cancelled.".to_owned());
    }
    let mut listing = match target {
        ResolvedTarget::OpenCodeCli { executable, .. } => {
            ModelListResult { models: query_opencode_models(executable, cancel)?.into_iter().map(ModelEntry::simple).collect(), truncated: false }
        }
        ResolvedTarget::Gemini { base_url, api_key, .. } => fetch_gemini_models(base_url, api_key, cancel)?,
        ResolvedTarget::Anthropic { base_url, api_key, .. } => fetch_anthropic_models(base_url, api_key, cancel)?,
        ResolvedTarget::OpenAiCompatible { display_name, kind, base_url, api_key, .. } => {
            if *kind == ProviderKind::Ollama {
                ModelListResult { models: fetch_ollama_models(base_url)?, truncated: false }
            } else {
                ModelListResult { models: fetch_openai_models(display_name, base_url, api_key.as_deref())?, truncated: false }
            }
        }
    };
    let kind = target.provider_kind();
    listing.models.sort_by(|a, b| score_model(kind, &b.id).cmp(&score_model(kind, &a.id)).then_with(|| a.id.cmp(&b.id)));
    Ok(listing)
}

#[cfg(not(target_arch = "wasm32"))]
fn is_cancelled(cancel: Option<&std::sync::atomic::AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire))
}

#[cfg(not(target_arch = "wasm32"))]
fn percent_encode_query_component(raw: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
pub fn fetch_live_models(_target: &ResolvedTarget) -> Result<ModelListResult, String> {
    Ok(ModelListResult::default())
}

#[cfg(not(target_arch = "wasm32"))]
fn api_probe_agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_gemini_models(base_url: &str, api_key: &str, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<ModelListResult, String> {
    let agent = api_probe_agent();
    fetch_gemini_models_with(base_url, cancel, |url| {
        let resp = agent.get(url).header("x-goog-api-key", api_key).call().map_err(|e| format!("Failed listing Gemini models: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().map_err(|e| format!("Failed reading Gemini models: {e}"))?;
        Ok((status, text))
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fetch_gemini_models_with(
    base_url: &str,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    mut get_page: impl FnMut(&str) -> Result<(u16, String), String>,
) -> Result<ModelListResult, String> {
    let mut out = Vec::new();
    let mut page_token: Option<String> = None;
    let mut truncated = false;

    for page_idx in 0..10 {
        if is_cancelled(cancel) {
            return Err("Cancelled.".to_owned());
        }
        let mut url = format!("{}/models?pageSize=1000", base_url.trim_end_matches('/'));
        if let Some(tok) = &page_token {
            url.push_str("&pageToken=");
            url.push_str(&percent_encode_query_component(tok));
        }
        let (status, text) = get_page(&url)?;
        if status >= 400 {
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let msg = parsed.as_ref().and_then(|j| j["error"]["message"].as_str()).unwrap_or(&text);
            return Err(format!("Gemini models HTTP {status}: {msg}"));
        }
        let json: Value = serde_json::from_str(&text).map_err(|e| format!("Failed parsing Gemini models response: {e}"))?;
        let arr = json["models"].as_array().ok_or_else(|| "Gemini returned no models array".to_owned())?;
        for m in arr {
            let methods = m["supportedGenerationMethods"].as_array();
            let supports_generate = methods.is_some_and(|list| list.iter().any(|v| v.as_str() == Some("generateContent")));
            if !supports_generate {
                continue;
            }
            let Some(raw_name) = m["name"].as_str() else { continue };
            let id = raw_name.strip_prefix("models/").unwrap_or(raw_name).to_owned();
            if out.iter().any(|existing: &ModelEntry| existing.id == id) {
                continue;
            }
            let display_name = m["displayName"].as_str().unwrap_or(&id).to_owned();
            let description = m["description"].as_str().unwrap_or("").to_owned();
            out.push(ModelEntry { id, display_name, description });
        }
        match json["nextPageToken"].as_str().filter(|s| !s.is_empty()) {
            Some(next) => {
                if page_idx == 9 {
                    truncated = true;
                } else {
                    page_token = Some(next.to_owned());
                }
            }
            None => {
                page_token = None;
                break;
            }
        }
    }
    let _ = page_token;
    Ok(ModelListResult { models: out, truncated })
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_openai_models(label: &str, base_url: &str, api_key: Option<&str>) -> Result<Vec<ModelEntry>, String> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let agent = api_probe_agent();
    let mut req = agent.get(&url);
    if let Some(key) = api_key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let resp = req.call().map_err(|e| format!("Failed listing {label} models: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.into_body().read_to_string().map_err(|e| format!("Failed reading {label} models: {e}"))?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = json["error"]["message"].as_str().or_else(|| json["message"].as_str()).unwrap_or(&text);
        return Err(format!("{label} models HTTP {status}: {msg}"));
    }
    let arr = json["data"].as_array().ok_or_else(|| format!("{label} returned no data array"))?;
    let mut out = Vec::new();
    for m in arr {
        let Some(id) = m["id"].as_str() else { continue };
        let display_name = m["name"].as_str().unwrap_or(id).to_owned();
        let description = m["description"].as_str().unwrap_or("").to_owned();
        out.push(ModelEntry { id: id.to_owned(), display_name, description });
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_anthropic_models(base_url: &str, api_key: &str, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<ModelListResult, String> {
    let agent = api_probe_agent();
    fetch_anthropic_models_with(base_url, cancel, |url| {
        let resp = agent
            .get(url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .call()
            .map_err(|e| format!("Failed listing Anthropic models: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().map_err(|e| format!("Failed reading Anthropic models: {e}"))?;
        Ok((status, text))
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fetch_anthropic_models_with(
    base_url: &str,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    mut get_page: impl FnMut(&str) -> Result<(u16, String), String>,
) -> Result<ModelListResult, String> {
    let mut out = Vec::new();
    let mut after_id: Option<String> = None;
    let mut truncated = false;

    for page_idx in 0..10 {
        if is_cancelled(cancel) {
            return Err("Cancelled.".to_owned());
        }
        let mut url = format!("{}/models?limit=100", base_url.trim_end_matches('/'));
        if let Some(cursor) = &after_id {
            url.push_str("&after_id=");
            url.push_str(&percent_encode_query_component(cursor));
        }
        let (status, text) = get_page(&url)?;
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status >= 400 {
            let msg = json["error"]["message"].as_str().unwrap_or(&text);
            return Err(format!("Anthropic models HTTP {status}: {msg}"));
        }
        let arr = json["data"].as_array().ok_or_else(|| "Anthropic returned no data array".to_owned())?;
        for m in arr {
            let Some(id) = m["id"].as_str() else { continue };
            if out.iter().any(|existing: &ModelEntry| existing.id == id) {
                continue;
            }
            let display_name = m["display_name"].as_str().unwrap_or(id).to_owned();
            out.push(ModelEntry { id: id.to_owned(), display_name, description: String::new() });
        }
        let has_more = json["has_more"].as_bool().unwrap_or(false);
        if !has_more {
            break;
        }
        let next_cursor =
            json["last_id"].as_str().filter(|s| !s.is_empty()).or_else(|| arr.last().and_then(|m| m["id"].as_str()).filter(|s| !s.is_empty()));
        if page_idx == 9 || next_cursor.is_none() || next_cursor == after_id.as_deref() {
            truncated = true;
            break;
        }
        after_id = next_cursor.map(str::to_owned);
    }
    Ok(ModelListResult { models: out, truncated })
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_ollama_models(base_url: &str) -> Result<Vec<ModelEntry>, String> {
    let root = base_url.trim_end_matches('/').strip_suffix("/v1").unwrap_or(base_url.trim_end_matches('/'));
    let url = format!("{root}/api/tags");
    let resp = api_probe_agent().get(&url).call().map_err(|e| format!("Failed contacting Ollama: {e}"))?;
    let text = resp.into_body().read_to_string().map_err(|e| format!("Failed reading Ollama models: {e}"))?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let arr = json["models"].as_array().ok_or_else(|| "Ollama returned no models".to_owned())?;
    Ok(arr.iter().filter_map(|m| m["name"].as_str().map(ModelEntry::simple)).collect())
}

/// Picks the most suitable model for DeckCraft from a list of available models.
pub fn pick_best_model(kind: ProviderKind, models: &[ModelEntry]) -> Option<String> {
    models.iter().filter(|m| !is_non_chat_model(&m.id)).max_by_key(|m| score_model(kind, &m.id)).map(|m| m.id.clone())
}

fn is_non_chat_model(id: &str) -> bool {
    let low = id.to_ascii_lowercase();
    [
        "embedding",
        "embed-",
        "imagen",
        "veo",
        "tts",
        "whisper",
        "dall-e",
        "moderation",
        "aqa",
        "lyria",
        "robotics",
        "transcribe",
        "realtime",
        "sora",
        "-audio",
        "audio-",
        "computer-use",
        "nano-banana",
        "guard",
    ]
    .iter()
    .any(|kw| low.contains(kw))
}

/// Heuristic ranking so `Default (Auto-Best)` picks newer, fast, JSON-capable chat models.
fn score_model(kind: ProviderKind, id: &str) -> (i32, i32, i32, i32) {
    let low = id.to_ascii_lowercase();
    if is_non_chat_model(&low) {
        return (-100, 0, 0, 0);
    }
    let (maj, min) = extract_version(&low);
    let version_score = maj * 100 + min;
    let stability = if low.contains("preview") || low.contains("exp") || low.contains("alpha") { 0 } else { 20 };
    let tier = match kind {
        ProviderKind::Gemini => {
            if low.contains("flash") && !low.contains("lite") {
                35
            } else if low.contains("pro") {
                30
            } else if low.contains("flash-lite") {
                20
            } else {
                10
            }
        }
        ProviderKind::OpenAi => {
            if low.starts_with("gpt-") && !low.contains("mini") && !low.contains("nano") {
                35
            } else if low.starts_with("gpt-") && low.contains("mini") {
                30
            } else if low.starts_with("o") {
                25
            } else {
                10
            }
        }
        ProviderKind::Anthropic => {
            if low.contains("sonnet") {
                35
            } else if low.contains("opus") {
                28
            } else if low.contains("haiku") {
                20
            } else {
                10
            }
        }
        ProviderKind::OpenRouter => {
            if low.ends_with(":free") && (low.contains("deepseek") || low.contains("qwen") || low.contains("gemini") || low.contains("llama")) {
                35
            } else if low.contains("sonnet") || low.contains("gpt-4") || low.contains("gpt-5") || low.contains("gemini") {
                30
            } else {
                15
            }
        }
        ProviderKind::OpenCodeCli | ProviderKind::OpenCodeZen => {
            if low.contains("deepseek") && low.contains("free") {
                35
            } else if low.contains("free") || low.contains("big-pickle") {
                28
            } else {
                20
            }
        }
        ProviderKind::Groq => {
            if low.contains("70b") || low.contains("llama-4") || low.contains("qwen") {
                32
            } else {
                18
            }
        }
        _ => 15,
    };
    let concise_bonus = if low.ends_with("-latest") { -1 } else { 0 };
    (tier + stability, version_score, concise_bonus, -(id.len() as i32))
}

fn extract_version(s: &str) -> (i32, i32) {
    let bytes = s.as_bytes();
    let mut best = (0, 0);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(maj) = s[start..i].parse::<i32>()
                && maj <= 20
            {
                let mut min = 0;
                if i + 1 < bytes.len() && (bytes[i] == b'.' || bytes[i] == b'-') && bytes[i + 1].is_ascii_digit() {
                    let mstart = i + 1;
                    let mut mend = mstart;
                    while mend < bytes.len() && bytes[mend].is_ascii_digit() {
                        mend += 1;
                    }
                    if let Ok(parsed_min) = s[mstart..mend].parse::<i32>()
                        && parsed_min <= 99
                    {
                        min = parsed_min;
                    }
                    // Consume the minor component so `.8` or `-5` is not re-scanned as a major version.
                    i = mend;
                }
                if (maj, min) > best {
                    best = (maj, min);
                }
            }
        } else {
            i += 1;
        }
    }
    best
}

pub fn infer_provider_from_key(key: &str, base_url: &str) -> ProviderKind {
    if !base_url.is_empty() {
        return ProviderKind::CustomOpenAi;
    }
    if key.starts_with("AIza") || key.starts_with("AQ.") {
        ProviderKind::Gemini
    } else if key.starts_with("sk-ant-") {
        ProviderKind::Anthropic
    } else if key.starts_with("gsk_") {
        ProviderKind::Groq
    } else if key.starts_with("sk-or-") {
        ProviderKind::OpenRouter
    } else {
        ProviderKind::OpenAi
    }
}

pub(crate) fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let Some(scheme_end) = trimmed.find("://") else {
        return trimmed.to_owned();
    };
    let scheme = trimmed[..scheme_end].to_ascii_lowercase();
    let rest = &trimmed[scheme_end + 3..];
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let suffix = &rest[auth_end..];
    let norm_authority = if let Some(at_pos) = authority.rfind('@') {
        let userinfo = &authority[..at_pos + 1];
        let host = authority[at_pos + 1..].to_ascii_lowercase();
        format!("{userinfo}{host}")
    } else {
        authority.to_ascii_lowercase()
    };
    format!("{scheme}://{norm_authority}{suffix}")
}

fn key_fingerprint(key: &str) -> String {
    if key.is_empty() {
        return "none".to_owned();
    }
    let digest = sha256(key.as_bytes());
    let mut out = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Compact FIPS 180-4 SHA-256 hash so cache keys distinguish credentials without exposing raw secrets.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let b = &chunk[i * 4..i * 4 + 4];
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let next = [a, b, c, d, e, f, g, hh];
        for (slot, add) in h.iter_mut().zip(next) {
            *slot = slot.wrapping_add(add);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn pick_model(configured: &str, default_model: &str) -> String {
    let trimmed = configured.trim();
    if trimmed.is_empty() { default_model.to_owned() } else { trimmed.to_owned() }
}

fn effective_base_url(kind: ProviderKind, configured: &str) -> String {
    let trimmed = configured.trim().trim_end_matches('/');
    if trimmed.is_empty() { kind.default_base_url().to_owned() } else { trimmed.to_owned() }
}

fn effective_key(kind: ProviderKind, configured: &str, env_var: &str) -> Option<String> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_owned());
    }
    let var = env_var.trim();
    if !var.is_empty() {
        return std::env::var(var).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    }
    env_key_for(kind)
}

fn env_key_for(kind: ProviderKind) -> Option<String> {
    let vars: &[&str] = match kind {
        ProviderKind::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        ProviderKind::OpenCodeZen => &["OPENCODE_API_KEY"],
        ProviderKind::Groq => &["GROQ_API_KEY"],
        ProviderKind::OpenRouter => &["OPENROUTER_API_KEY"],
        ProviderKind::OpenAi => &["OPENAI_API_KEY"],
        ProviderKind::Anthropic => &["ANTHROPIC_API_KEY"],
        _ => &[],
    };
    vars.iter().find_map(|name| std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()))
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_opencode_cli(custom: &str) -> Option<DetectedEndpoint> {
    let exe = find_opencode_executable(custom)?;
    let models = query_opencode_models(&exe, None).unwrap_or_default();
    let entries: Vec<ModelEntry> = models.iter().map(ModelEntry::simple).collect();
    let recommended = pick_best_model(ProviderKind::OpenCodeCli, &entries).unwrap_or_else(|| ProviderKind::OpenCodeCli.default_model().to_owned());
    let label = if models.is_empty() {
        tl!("OpenCode CLI (Installed)").to_owned()
    } else {
        fmt(tl!("OpenCode ({count} models)"), &[("count", &models.len().to_string())])
    };
    Some(DetectedEndpoint {
        label,
        kind: ProviderKind::OpenCodeCli,
        detail: exe.display().to_string(),
        env_var: None,
        models,
        recommended_model: recommended,
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn find_opencode_executable(custom: &str) -> Option<PathBuf> {
    let custom = custom.trim();
    if !custom.is_empty() {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    for name in ["opencode", "opencode-cli"] {
        if let Some(found) = find_in_path(name) {
            return Some(found);
        }
    }
    platform_opencode_candidates().into_iter().find(|candidate| candidate.is_file())
}

#[cfg(target_arch = "wasm32")]
pub fn find_opencode_executable(_custom: &str) -> Option<PathBuf> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ""] } else { &[""] };
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let cand = dir.join(format!("{bin}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn platform_opencode_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        for var in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(var).map(PathBuf::from) {
                let cli_dir = root.join("ai.opencode.desktop").join("cli");
                if let Ok(entries) = std::fs::read_dir(&cli_dir) {
                    let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                    versions.sort();
                    versions.reverse();
                    for ver in versions {
                        out.push(ver.join("opencode-cli.exe"));
                        out.push(ver.join("opencode.exe"));
                    }
                }
                out.push(root.join("Programs").join("OpenCode").join("opencode.exe"));
                out.push(root.join("Programs").join("OpenCode").join("opencode-cli.exe"));
            }
        }
        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            out.push(home.join(".opencode").join("bin").join("opencode.exe"));
            out.push(home.join(".local").join("bin").join("opencode.exe"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            out.push(home.join(".opencode").join("bin").join("opencode"));
            out.push(home.join(".local").join("bin").join("opencode"));
            out.push(home.join("Applications").join("OpenCode.app").join("Contents").join("MacOS").join("opencode-cli"));
        }
        out.push(PathBuf::from("/usr/local/bin/opencode"));
        out.push(PathBuf::from("/opt/homebrew/bin/opencode"));
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn query_opencode_models(exe: &Path, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<Vec<String>, String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("models").stdin(std::process::Stdio::null());
    hide_console_window(&mut cmd);
    let output = run_command_bounded(cmd, Duration::from_secs(12), cancel).map_err(|e| format!("OpenCode models probe failed: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
        return Err(if detail.is_empty() {
            format!("OpenCode models exited with {}", output.status)
        } else {
            format!("OpenCode models exited with {}: {detail}", output.status)
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && line.contains('/'))
        .map(str::to_owned)
        .collect())
}

/// Runs a child process bounded by `timeout` and optional `cancel` signal, terminating and reaping it on expiry/stop.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_command_bounded(
    mut cmd: std::process::Command,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<std::process::Output, String> {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;

    enum PipeEvent {
        Stdout(Vec<u8>),
        Stderr(Vec<u8>),
        StdoutDone,
        StderrDone,
    }

    fn spawn_pipe_reader(name: &str, pipe: Option<impl std::io::Read + Send + 'static>, tx: mpsc::Sender<PipeEvent>, is_stdout: bool) -> bool {
        let Some(mut reader) = pipe else {
            return false;
        };
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let ev = if is_stdout { PipeEvent::Stdout(buf[..n].to_vec()) } else { PipeEvent::Stderr(buf[..n].to_vec()) };
                            if tx.send(ev).is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = tx.send(if is_stdout { PipeEvent::StdoutDone } else { PipeEvent::StderrDone });
            })
            .is_ok()
    }

    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("failed to start process: {e}"))?;
    let (tx, rx) = mpsc::channel();
    let mut stdout_done = !spawn_pipe_reader("deckcraft-child-stdout", child.stdout.take(), tx.clone(), true);
    let mut stderr_done = !spawn_pipe_reader("deckcraft-child-stderr", child.stderr.take(), tx.clone(), false);
    drop(tx);

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut exit_status: Option<std::process::ExitStatus> = None;
    let start = std::time::Instant::now();

    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            if exit_status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err("Cancelled.".to_owned());
        }

        if exit_status.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => exit_status = Some(status),
                Ok(None) => {}
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Failed waiting for child process: {e}"));
                }
            }
        }

        while let Ok(ev) = rx.try_recv() {
            match ev {
                PipeEvent::Stdout(chunk) => stdout.extend_from_slice(&chunk),
                PipeEvent::Stderr(chunk) => stderr.extend_from_slice(&chunk),
                PipeEvent::StdoutDone => stdout_done = true,
                PipeEvent::StderrDone => stderr_done = true,
            }
        }

        if let Some(status) = exit_status
            && stdout_done
            && stderr_done
        {
            return Ok(std::process::Output { status, stdout, stderr });
        }

        let elapsed = start.elapsed();
        if elapsed >= timeout {
            if exit_status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err("Timed out waiting for child process.".to_owned());
        }

        let wait_step = (timeout - elapsed).min(Duration::from_millis(25));
        match rx.recv_timeout(wait_step) {
            Ok(ev) => match ev {
                PipeEvent::Stdout(chunk) => stdout.extend_from_slice(&chunk),
                PipeEvent::Stderr(chunk) => stderr.extend_from_slice(&chunk),
                PipeEvent::StdoutDone => stdout_done = true,
                PipeEvent::StderrDone => stderr_done = true,
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                stdout_done = true;
                stderr_done = true;
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_ollama() -> Option<DetectedEndpoint> {
    let agent = short_probe_agent();
    let resp = agent.get("http://127.0.0.1:11434/api/tags").call().ok()?;
    let body = resp.into_body().read_to_string().ok()?;
    let json: Value = serde_json::from_str(&body).ok()?;
    let arr = json["models"].as_array()?;
    let models: Vec<String> = arr.iter().filter_map(|m| m["name"].as_str().map(str::to_owned)).collect();
    let recommended = models.first().cloned().unwrap_or_else(|| ProviderKind::Ollama.default_model().to_owned());
    Some(DetectedEndpoint {
        label: if models.is_empty() {
            tl!("Ollama (Running)").to_owned()
        } else {
            fmt(tl!("Ollama ({count} models)"), &[("count", &models.len().to_string())])
        },
        kind: ProviderKind::Ollama,
        detail: "http://127.0.0.1:11434/v1".to_owned(),
        env_var: None,
        models,
        recommended_model: recommended,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_openai_local(label: &str, base_url: &str) -> Option<DetectedEndpoint> {
    let agent = short_probe_agent();
    let url = format!("{base_url}/models");
    let resp = agent.get(&url).call().ok()?;
    let body = resp.into_body().read_to_string().ok()?;
    let json: Value = serde_json::from_str(&body).ok()?;
    let arr = json["data"].as_array()?;
    let models: Vec<String> = arr.iter().filter_map(|m| m["id"].as_str().map(str::to_owned)).collect();
    let recommended = models.first().cloned().unwrap_or_else(|| "default".to_owned());
    Some(DetectedEndpoint {
        label: label.to_owned(),
        kind: ProviderKind::CustomOpenAi,
        detail: base_url.to_owned(),
        env_var: None,
        models,
        recommended_model: recommended,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn short_probe_agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(650))).build().into()
}

/// Suppresses console window flashes when spawning CLI tools on Windows.
#[cfg(windows)]
pub fn hide_console_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// No-op on non-Windows platforms.
#[cfg(all(not(windows), not(target_arch = "wasm32")))]
pub fn hide_console_window(_cmd: &mut std::process::Command) {}
