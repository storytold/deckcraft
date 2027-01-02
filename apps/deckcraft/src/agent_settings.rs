//! The agent settings of Preferences › AI Integrations, in `agents.json` in the settings folder
//! (`app_dirs.rs`). The desktop app writes them when they change (`app.agents`, `main.rs`); `deckcraft-cli`
//! (which shares this file) reads them on every tool call of plain `mcp`, for the closed-app choice
//! and the agent folders.

use std::io::Read as _;
use std::path::Path;

use craft::automation::agents::AgentSettings;
use serde_json::Value;

/// The file in the settings folder: `{"controlPort", "readRoot", "writeRoot", "whenAppClosed",
/// "allowAgentControl"}`, the framework's `AgentSettings`, and DeckCraft's own `"connectAgents"`.
pub const SETTINGS_FILE: &str = "agents.json";

/// The key of Preferences › AI Integrations › Let AI agents use this window without the suite's `AI-MCP`
/// flag: the person lets agents use the open window (off by default).
pub const CONNECT_AGENTS: &str = "connectAgents";

/// The largest settings file read; the settings are a few short strings.
const MAX_SETTINGS_FILE: u64 = 64 * 1024;

/// The agent settings saved in `dir`; the defaults when nothing is saved or the file can't be read,
/// so neither the app nor the CLI fails over them. One bad value resets only itself.
pub fn read_settings(dir: &Path) -> AgentSettings {
    let Some(saved) = read_saved(dir) else { return AgentSettings::default() };
    let mut settings = AgentSettings::default();
    for (key, value) in saved {
        let Ok(Value::Object(mut one)) = serde_json::to_value(&settings) else { continue };
        if one.contains_key(&key) {
            one.insert(key, value);
            if let Ok(next) = serde_json::from_value(Value::Object(one)) {
                settings = next;
            }
        }
    }
    settings
}

/// Whether Let AI agents use this window is saved on in `dir` ([`CONNECT_AGENTS`]): only a saved
/// `true` is; a missing key, nothing saved or a file that can't be read is off. Other saved settings,
/// a Control Port among them, never count as the person's consent.
pub fn read_consent(dir: &Path) -> bool {
    read_saved(dir).and_then(|saved| saved.get(CONNECT_AGENTS).and_then(Value::as_bool)).unwrap_or(false)
}

/// The saved settings object in `dir`, or `None`.
fn read_saved(dir: &Path) -> Option<serde_json::Map<String, Value>> {
    let file = std::fs::File::open(dir.join(SETTINGS_FILE)).ok()?;
    let mut text = String::new();
    if file.take(MAX_SETTINGS_FILE + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_SETTINGS_FILE {
        return None;
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(saved)) => Some(saved),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use craft::automation::agents::WhenAppClosed;

    // Settings saved by the app read back in the CLI, and a damaged file or value never fails it.
    #[test]
    fn saved_settings_read_back_and_bad_values_reset_alone() {
        let dir = std::env::temp_dir().join(format!("dc-agent-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_settings(&dir), AgentSettings::default());
        let mut settings = AgentSettings::default();
        settings.read_root = "/in".into();
        settings.when_app_closed = WhenAppClosed::Headless;
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SETTINGS_FILE), serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(read_settings(&dir), settings);
        std::fs::write(dir.join(SETTINGS_FILE), "not json").unwrap();
        assert_eq!(read_settings(&dir), AgentSettings::default());
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"whenAppClosed": "error", "readRoot": 5, "unknown": true}"#).unwrap();
        let read = read_settings(&dir);
        assert_eq!(read.when_app_closed, WhenAppClosed::Error);
        assert_eq!(read.read_root, "");
        // Let AI agents use this window: on only when saved on; a saved Control Port alone is no consent.
        assert!(!read_consent(&dir));
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"connectAgents": true}"#).unwrap();
        assert!(read_consent(&dir));
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"controlPort": 7990}"#).unwrap();
        assert!(!read_consent(&dir));
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"controlPort": 7990, "connectAgents": "yes"}"#).unwrap();
        assert!(!read_consent(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
