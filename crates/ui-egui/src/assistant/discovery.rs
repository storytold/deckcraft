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
            enabled: true,
        }
    }
}

impl ApiConnection {
    /// Display title for lists and chat badges.
    pub fn display_title(&self) -> String {
        if self.name.trim().is_empty() { self.provider.short_name().to_owned() } else { self.name.trim().to_owned() }
    }

    /// Masked preview of the key (or "Local / No key").
    pub fn key_preview(&self) -> String {
        let k = self.api_key.trim();
        if k.is_empty() {
            if self.provider.uses_api_key() { tl!("Env / No key").to_owned() } else { tl!("Local / Device").to_owned() }
        } else if k.len() <= 8 {
            "••••".to_owned()
        } else {
            format!("{}…{}", &k[..4], &k[k.len() - 4..])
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
    pub models: Vec<String>,
    pub recommended_model: String,
}

/// Resolved backend ready to execute an AI completion request.
#[derive(Clone, Debug)]
pub enum ResolvedTarget {
    OpenCodeCli { display_name: String, executable: PathBuf, model: String },
    OpenAiCompatible { display_name: String, base_url: String, api_key: Option<String>, model: String, is_openrouter: bool },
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

    /// Signature identifying the endpoint credentials/URL for caching fetched models.
    pub fn cache_key(&self) -> String {
        match self {
            Self::OpenCodeCli { executable, .. } => format!("opencode:{}", executable.display()),
            Self::OpenAiCompatible { base_url, api_key, .. } => {
                format!("oai:{base_url}:{}", api_key.as_deref().map_or(0, str::len))
            }
            Self::Gemini { base_url, api_key, .. } => format!("gemini:{base_url}:{}", api_key.len()),
            Self::Anthropic { base_url, api_key, .. } => format!("anthropic:{base_url}:{}", api_key.len()),
        }
    }

    /// Provider kind corresponding to this resolved target.
    pub fn provider_kind(&self) -> ProviderKind {
        match self {
            Self::OpenCodeCli { .. } => ProviderKind::OpenCodeCli,
            Self::OpenAiCompatible { base_url, is_openrouter, .. } => {
                if *is_openrouter {
                    ProviderKind::OpenRouter
                } else if base_url.contains("groq.com") {
                    ProviderKind::Groq
                } else if base_url.contains("opencode.ai") {
                    ProviderKind::OpenCodeZen
                } else if base_url.contains("openai.com") {
                    ProviderKind::OpenAi
                } else if base_url.contains("11434") {
                    ProviderKind::Ollama
                } else {
                    ProviderKind::CustomOpenAi
                }
            }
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
    let key = effective_key(conn.provider, &conn.api_key);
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
            Ok(ResolvedTarget::OpenAiCompatible {
                display_name,
                base_url: base,
                api_key: key,
                model,
                is_openrouter: conn.provider == ProviderKind::OpenRouter,
            })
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
    let mut seen_keys = Vec::new();

    let mut push_conn = |conn: &ApiConnection| {
        if !conn.enabled {
            return;
        }
        if let Ok(mut target) = resolve_connection(conn, detected, &[]) {
            let ck = target.cache_key();
            if let Some((_, cached)) = model_cache.iter().find(|(k, _)| k == &ck)
                && conn.model.trim().is_empty()
                && let Some(best) = pick_best_model(conn.provider, cached)
            {
                target = target.with_model(best);
            }
            if !seen_keys.contains(&ck) {
                seen_keys.push(ck);
                out.push(CandidateTarget { target, auto_select_best_model: conn.model.trim().is_empty() });
            }
        }
    };

    // 1. If a specific connection is pinned as active, try it first.
    if let Some(active_id) = config.active_connection_id
        && let Some(conn) = config.connections.iter().find(|c| c.id == active_id)
    {
        push_conn(conn);
        if !config.auto_failover {
            return out;
        }
    }

    // 2. Remaining enabled user-saved connections in priority order.
    for conn in &config.connections {
        if config.active_connection_id != Some(conn.id) {
            push_conn(conn);
        }
    }

    // 3. Auto-detected local servers (Ollama / LM Studio), OpenCode CLI, and environment keys as fallbacks.
    if config.active_connection_id.is_none() || config.auto_failover {
        for ep in detected {
            let conn = match ep.kind {
                ProviderKind::Ollama | ProviderKind::CustomOpenAi => ApiConnection {
                    id: 0,
                    name: ep.label.clone(),
                    provider: ep.kind,
                    api_key: String::new(),
                    base_url: ep.detail.clone(),
                    model: String::new(),
                    custom_cli_path: String::new(),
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
                    enabled: true,
                },
                kind if env_key_for(kind).is_some() => ApiConnection {
                    id: 0,
                    name: ep.label.clone(),
                    provider: kind,
                    api_key: env_key_for(kind).unwrap_or_default(),
                    base_url: String::new(),
                    model: String::new(),
                    custom_cli_path: String::new(),
                    enabled: true,
                },
                _ => continue,
            };
            push_conn(&conn);
        }
    }

    out
}

/// Fetches ALL live accessible models from the resolved provider's API or CLI (with pagination).
#[cfg(not(target_arch = "wasm32"))]
pub fn fetch_live_models(target: &ResolvedTarget) -> Result<Vec<ModelEntry>, String> {
    let mut models = match target {
        ResolvedTarget::OpenCodeCli { executable, .. } => query_opencode_models(executable).into_iter().map(ModelEntry::simple).collect(),
        ResolvedTarget::Gemini { base_url, api_key, .. } => fetch_gemini_models(base_url, api_key)?,
        ResolvedTarget::Anthropic { base_url, api_key, .. } => fetch_anthropic_models(base_url, api_key)?,
        ResolvedTarget::OpenAiCompatible { display_name, base_url, api_key, .. } => {
            if base_url.contains("11434") {
                fetch_ollama_models(base_url)?
            } else {
                fetch_openai_models(display_name, base_url, api_key.as_deref())?
            }
        }
    };
    let kind = target.provider_kind();
    models.sort_by(|a, b| score_model(kind, &b.id).cmp(&score_model(kind, &a.id)).then_with(|| a.id.cmp(&b.id)));
    Ok(models)
}

#[cfg(target_arch = "wasm32")]
pub fn fetch_live_models(_target: &ResolvedTarget) -> Result<Vec<ModelEntry>, String> {
    Ok(Vec::new())
}

#[cfg(not(target_arch = "wasm32"))]
fn api_probe_agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_gemini_models(base_url: &str, api_key: &str) -> Result<Vec<ModelEntry>, String> {
    let agent = api_probe_agent();
    let mut out = Vec::new();
    let mut page_token: Option<String> = None;

    for _ in 0..10 {
        let mut url = format!("{}/models?key={api_key}&pageSize=1000", base_url.trim_end_matches('/'));
        if let Some(tok) = &page_token {
            url.push_str("&pageToken=");
            url.push_str(tok);
        }
        let resp = agent.get(&url).call().map_err(|e| format!("Failed listing Gemini models: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.into_body().read_to_string().map_err(|e| format!("Failed reading Gemini models: {e}"))?;
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status >= 400 {
            let msg = json["error"]["message"].as_str().unwrap_or(&text);
            return Err(format!("Gemini models HTTP {status}: {msg}"));
        }
        if let Some(arr) = json["models"].as_array() {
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
        }
        match json["nextPageToken"].as_str().filter(|s| !s.is_empty()) {
            Some(next) => page_token = Some(next.to_owned()),
            None => break,
        }
    }
    Ok(out)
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
fn fetch_anthropic_models(base_url: &str, api_key: &str) -> Result<Vec<ModelEntry>, String> {
    let url = format!("{}/models?limit=100", base_url.trim_end_matches('/'));
    let resp = api_probe_agent()
        .get(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .call()
        .map_err(|e| format!("Failed listing Anthropic models: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.into_body().read_to_string().map_err(|e| format!("Failed reading Anthropic models: {e}"))?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = json["error"]["message"].as_str().unwrap_or(&text);
        return Err(format!("Anthropic models HTTP {status}: {msg}"));
    }
    let arr = json["data"].as_array().ok_or_else(|| "Anthropic returned no data array".to_owned())?;
    let mut out = Vec::new();
    for m in arr {
        let Some(id) = m["id"].as_str() else { continue };
        let display_name = m["display_name"].as_str().unwrap_or(id).to_owned();
        out.push(ModelEntry { id: id.to_owned(), display_name, description: String::new() });
    }
    Ok(out)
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

fn pick_model(configured: &str, default_model: &str) -> String {
    let trimmed = configured.trim();
    if trimmed.is_empty() { default_model.to_owned() } else { trimmed.to_owned() }
}

fn effective_base_url(kind: ProviderKind, configured: &str) -> String {
    let trimmed = configured.trim().trim_end_matches('/');
    if trimmed.is_empty() { kind.default_base_url().to_owned() } else { trimmed.to_owned() }
}

fn effective_key(kind: ProviderKind, configured: &str) -> Option<String> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_owned());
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
    let models = query_opencode_models(&exe);
    let entries: Vec<ModelEntry> = models.iter().map(ModelEntry::simple).collect();
    let recommended = pick_best_model(ProviderKind::OpenCodeCli, &entries).unwrap_or_else(|| ProviderKind::OpenCodeCli.default_model().to_owned());
    let label = if models.is_empty() {
        tl!("OpenCode CLI (Installed)").to_owned()
    } else {
        fmt(tl!("OpenCode ({count} models)"), &[("count", &models.len().to_string())])
    };
    Some(DetectedEndpoint { label, kind: ProviderKind::OpenCodeCli, detail: exe.display().to_string(), models, recommended_model: recommended })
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
fn query_opencode_models(exe: &Path) -> Vec<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("models").stdin(std::process::Stdio::null());
    hide_console_window(&mut cmd);
    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout).lines().map(str::trim).filter(|line| !line.is_empty() && line.contains('/')).map(str::to_owned).collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_ollama() -> Option<DetectedEndpoint> {
    let agent = short_probe_agent();
    let resp = agent.get("http://127.0.0.1:11434/api/tags").call().ok()?;
    let body = resp.into_body().read_to_string().ok()?;
    let json: Value = serde_json::from_str(&body).ok()?;
    let models: Vec<String> =
        json["models"].as_array().map(|arr| arr.iter().filter_map(|m| m["name"].as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let recommended = models.first().cloned().unwrap_or_else(|| ProviderKind::Ollama.default_model().to_owned());
    Some(DetectedEndpoint {
        label: if models.is_empty() {
            tl!("Ollama (Running)").to_owned()
        } else {
            fmt(tl!("Ollama ({count} models)"), &[("count", &models.len().to_string())])
        },
        kind: ProviderKind::Ollama,
        detail: "http://127.0.0.1:11434/v1".to_owned(),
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
    let models: Vec<String> =
        json["data"].as_array().map(|arr| arr.iter().filter_map(|m| m["id"].as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let recommended = models.first().cloned().unwrap_or_else(|| "default".to_owned());
    Some(DetectedEndpoint {
        label: label.to_owned(),
        kind: ProviderKind::CustomOpenAi,
        detail: base_url.to_owned(),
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
