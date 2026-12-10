//! HTTP and local-CLI clients supporting multimodal attachments and auto-failover classification.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use serde_json::{Value, json};

use super::discovery::ResolvedTarget;
#[cfg(not(target_arch = "wasm32"))]
use super::discovery::hide_console_window;

/// A file or image attached to a user prompt.
#[derive(Clone, Debug)]
pub struct AttachmentPayload {
    pub name: String,
    pub mime: String,
    pub is_image: bool,
    pub base64_data: String,
    pub text_excerpt: String,
}

/// One message in the prompt sent to the LLM.
#[derive(Clone, Debug)]
pub struct PromptMessage {
    pub role: &'static str,
    pub content: String,
    pub attachments: Vec<AttachmentPayload>,
}

/// Error returned by an AI provider call, indicating whether failover should try the next API.
#[derive(Clone, Debug)]
pub struct ClientError {
    pub message: String,
    pub failover_eligible: bool,
}

impl ClientError {
    fn fatal(message: impl Into<String>) -> Self {
        Self { message: message.into(), failover_eligible: false }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn failover(message: impl Into<String>) -> Self {
        Self { message: message.into(), failover_eligible: true }
    }
}

/// Calls the resolved AI backend and returns the assistant's raw text response.
#[cfg(not(target_arch = "wasm32"))]
pub fn complete(target: &ResolvedTarget, system: &str, messages: &[PromptMessage]) -> Result<String, ClientError> {
    match target {
        ResolvedTarget::OpenCodeCli { executable, model, .. } => call_opencode_cli(executable, model, system, messages),
        ResolvedTarget::OpenAiCompatible { display_name, base_url, api_key, model, is_openrouter } => {
            call_openai_compatible(display_name, base_url, api_key.as_deref(), model, *is_openrouter, system, messages)
        }
        ResolvedTarget::Gemini { base_url, api_key, model, .. } => call_gemini(base_url, api_key, model, system, messages),
        ResolvedTarget::Anthropic { base_url, api_key, model, .. } => call_anthropic(base_url, api_key, model, system, messages),
    }
}

#[cfg(target_arch = "wasm32")]
pub fn complete(_target: &ResolvedTarget, _system: &str, _messages: &[PromptMessage]) -> Result<String, ClientError> {
    Err(ClientError::fatal(crate::tl!("AI Assistant network requests are available in the desktop app.")))
}

#[cfg(not(target_arch = "wasm32"))]
fn should_failover_http(status: u16, msg: &str) -> bool {
    if matches!(status, 401 | 402 | 403 | 404 | 408 | 429 | 500 | 502 | 503 | 504 | 529) {
        return true;
    }
    let low = msg.to_ascii_lowercase();
    low.contains("rate limit") || low.contains("quota") || low.contains("resource_exhausted") || low.contains("overloaded")
}

#[cfg(not(target_arch = "wasm32"))]
fn call_opencode_cli(exe: &Path, model: &str, system: &str, messages: &[PromptMessage]) -> Result<String, ClientError> {
    let combined = format_opencode_prompt(system, messages);
    let mut temp_files: Vec<std::path::PathBuf> = Vec::new();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("run").arg("--format").arg("json").arg("-m").arg(model);

    if let Some(last) = messages.last() {
        for (idx, att) in last.attachments.iter().enumerate() {
            if att.is_image
                && let Some(raw) = deckcraft_engine::cmd::base64_decode(&att.base64_data)
            {
                let ext = att.name.rsplit('.').next().unwrap_or("png");
                let path = std::env::temp_dir().join(format!("deckcraft-att-{}-{idx}.{ext}", std::process::id()));
                if std::fs::write(&path, raw).is_ok() {
                    cmd.arg("-f").arg(&path);
                    temp_files.push(path);
                }
            }
        }
    }

    if combined.len() > 10_000 {
        let path = std::env::temp_dir().join(format!("deckcraft-ai-{}.txt", std::process::id()));
        if let Err(e) = std::fs::write(&path, &combined) {
            cleanup_temp_files(&temp_files);
            return Err(ClientError::failover(format!("Failed writing OpenCode prompt file: {e}")));
        }
        cmd.arg("-f").arg(&path);
        cmd.arg("Read the attached instructions and presentation state file, then reply with ONLY the JSON response object.");
        temp_files.push(path);
    } else {
        cmd.arg(&combined);
    }

    cmd.stdin(std::process::Stdio::null());
    hide_console_window(&mut cmd);
    let output = cmd.output();
    cleanup_temp_files(&temp_files);

    let output = output.map_err(|e| ClientError::failover(format!("Failed to start {}: {e}", exe.display())))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut text = String::new();
    let mut error_msg: Option<String> = None;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(ev) = serde_json::from_str::<Value>(trimmed) {
            match ev["type"].as_str() {
                Some("text") => {
                    if let Some(chunk) = ev["part"]["text"].as_str() {
                        text.push_str(chunk);
                    }
                }
                Some("error") => {
                    error_msg = ev["error"]["data"]["message"]
                        .as_str()
                        .or_else(|| ev["error"]["message"].as_str())
                        .or_else(|| ev["message"].as_str())
                        .map(str::to_owned);
                }
                _ => {}
            }
        }
    }
    if !text.trim().is_empty() {
        return Ok(text);
    }
    if let Some(err) = error_msg {
        return Err(ClientError::failover(format!("OpenCode error: {err}")));
    }
    if !output.status.success() {
        let detail = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
        return Err(ClientError::failover(format!("OpenCode exited with {}: {detail}", output.status)));
    }
    Err(ClientError::failover("OpenCode returned an empty response."))
}

#[cfg(not(target_arch = "wasm32"))]
fn cleanup_temp_files(paths: &[std::path::PathBuf]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn format_opencode_prompt(system: &str, messages: &[PromptMessage]) -> String {
    let mut out = String::from(system);
    out.push_str("\n\n=== CONVERSATION ===\n");
    for msg in messages {
        out.push_str(&format!("[{}]:\n{}", msg.role.to_ascii_uppercase(), msg.content));
        for att in &msg.attachments {
            if !att.is_image && !att.text_excerpt.is_empty() {
                out.push_str(&format!("\n\n[Attached File: {}]\n{}", att.name, att.text_excerpt));
            }
        }
        out.push_str("\n\n");
    }
    out.push_str("Reply strictly with the JSON object matching the schema above.");
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).http_status_as_error(false).build().into()
}

#[cfg(not(target_arch = "wasm32"))]
fn text_with_file_excerpts(msg: &PromptMessage) -> String {
    let mut text = msg.content.clone();
    for (idx, att) in msg.attachments.iter().enumerate() {
        if att.is_image {
            text.push_str(&format!("\n\n[Attached Image #{idx}: {} ({})]", att.name, att.mime));
        } else if !att.text_excerpt.is_empty() {
            text.push_str(&format!("\n\n[Attached File: {}]\n{}", att.name, att.text_excerpt));
        } else {
            text.push_str(&format!("\n\n[Attached File: {}]", att.name));
        }
    }
    text
}

#[cfg(not(target_arch = "wasm32"))]
fn call_openai_compatible(
    label: &str,
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    is_openrouter: bool,
    system: &str,
    messages: &[PromptMessage],
) -> Result<String, ClientError> {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let mut api_msgs = Vec::with_capacity(messages.len() + 1);
    api_msgs.push(json!({"role": "system", "content": system}));
    for m in messages {
        let has_images = m.attachments.iter().any(|a| a.is_image);
        let text = text_with_file_excerpts(m);
        if has_images {
            let mut parts = vec![json!({"type": "text", "text": text})];
            for att in &m.attachments {
                if att.is_image {
                    let uri = format!("data:{};base64,{}", att.mime, att.base64_data);
                    parts.push(json!({"type": "image_url", "image_url": {"url": uri}}));
                }
            }
            api_msgs.push(json!({"role": m.role, "content": parts}));
        } else {
            api_msgs.push(json!({"role": m.role, "content": text}));
        }
    }

    let body = json!({
        "model": model,
        "messages": api_msgs,
        "temperature": 0.25,
    });
    let payload = serde_json::to_string(&body).map_err(|e| ClientError::fatal(e.to_string()))?;
    let agent = http_agent();
    let mut req = agent.post(&url).header("Content-Type", "application/json");
    if let Some(key) = api_key {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    if is_openrouter {
        req = req.header("HTTP-Referer", "https://github.com/storytold/deckcraft").header("X-Title", "DeckCraft AI Assistant");
    }
    let resp = req.send(&payload).map_err(|e| ClientError::failover(format!("{label} request failed: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.into_body().read_to_string().map_err(|e| ClientError::failover(format!("{label} read error: {e}")))?;
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = parsed["error"]["message"].as_str().or_else(|| parsed["message"].as_str()).unwrap_or(&text);
        let full = format!("{label} HTTP {status}: {msg}");
        return Err(if should_failover_http(status, msg) { ClientError::failover(full) } else { ClientError::fatal(full) });
    }
    let content = parsed["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| ClientError::failover(format!("{label} returned unexpected response format")))?;
    Ok(content.to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
fn call_gemini(base_url: &str, api_key: &str, model: &str, system: &str, messages: &[PromptMessage]) -> Result<String, ClientError> {
    let model_id = model.strip_prefix("models/").unwrap_or(model);
    let url = format!("{}/models/{model_id}:generateContent?key={api_key}", base_url.trim_end_matches('/'));
    let contents: Vec<Value> = messages
        .iter()
        .map(|m| {
            let role = if m.role == "assistant" { "model" } else { "user" };
            let mut parts = vec![json!({"text": text_with_file_excerpts(m)})];
            for att in &m.attachments {
                if att.is_image {
                    parts.push(json!({"inlineData": {"mimeType": att.mime, "data": att.base64_data}}));
                }
            }
            json!({
                "role": role,
                "parts": parts,
            })
        })
        .collect();
    let body = json!({
        "systemInstruction": {"parts": [{"text": system}]},
        "contents": contents,
        "generationConfig": {
            "temperature": 0.25,
            "responseMimeType": "application/json"
        }
    });
    let payload = serde_json::to_string(&body).map_err(|e| ClientError::fatal(e.to_string()))?;
    let agent = http_agent();
    let resp = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .send(&payload)
        .map_err(|e| ClientError::failover(format!("Gemini request failed: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.into_body().read_to_string().map_err(|e| ClientError::failover(format!("Gemini read error: {e}")))?;
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = parsed["error"]["message"].as_str().unwrap_or(&text);
        let full = format!("Gemini HTTP {status}: {msg}");
        return Err(if should_failover_http(status, msg) { ClientError::failover(full) } else { ClientError::fatal(full) });
    }
    let parts = parsed["candidates"][0]["content"]["parts"].as_array().ok_or_else(|| ClientError::failover("Gemini returned no candidates"))?;
    let out: String = parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("");
    if out.is_empty() {
        return Err(ClientError::failover("Gemini returned an empty text response."));
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn call_anthropic(base_url: &str, api_key: &str, model: &str, system: &str, messages: &[PromptMessage]) -> Result<String, ClientError> {
    let url = format!("{}/messages", base_url.trim_end_matches('/'));
    let api_msgs: Vec<Value> = messages
        .iter()
        .map(|m| {
            let role = if m.role == "assistant" { "assistant" } else { "user" };
            let has_images = m.attachments.iter().any(|a| a.is_image);
            let text = text_with_file_excerpts(m);
            if has_images {
                let mut content = vec![json!({"type": "text", "text": text})];
                for att in &m.attachments {
                    if att.is_image {
                        content.push(json!({
                            "type": "image",
                            "source": {"type": "base64", "media_type": att.mime, "data": att.base64_data}
                        }));
                    }
                }
                json!({"role": role, "content": content})
            } else {
                json!({"role": role, "content": text})
            }
        })
        .collect();
    let body = json!({
        "model": model,
        "max_tokens": 4096,
        "system": system,
        "messages": api_msgs,
    });
    let payload = serde_json::to_string(&body).map_err(|e| ClientError::fatal(e.to_string()))?;
    let agent = http_agent();
    let resp = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .send(&payload)
        .map_err(|e| ClientError::failover(format!("Anthropic request failed: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.into_body().read_to_string().map_err(|e| ClientError::failover(format!("Anthropic read error: {e}")))?;
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = parsed["error"]["message"].as_str().unwrap_or(&text);
        let full = format!("Anthropic HTTP {status}: {msg}");
        return Err(if should_failover_http(status, msg) { ClientError::failover(full) } else { ClientError::fatal(full) });
    }
    let content =
        parsed["content"].as_array().map(|arr| arr.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("")).unwrap_or_default();
    if content.is_empty() {
        return Err(ClientError::failover("Anthropic returned an empty response."));
    }
    Ok(content)
}
