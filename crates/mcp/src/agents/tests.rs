//! Plain `mcp` in front of the open window: the window gets the calls only while agents are allowed
//! and it proves it holds the token; otherwise the closed-app choice applies.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use craft::automation::agents::{AgentSettings, Connection, TOKEN_FILE, WhenAppClosed, write_connection};
use craft::automation::security::{AuthStep, ServerHandshake};
use deckcraft_engine::file_access::AutomationRoots;
use serde_json::{Value, json};

use super::{FOLDERS_METHOD, LiveBackend, LiveConfig, connect_window};
use crate::Backend;

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A fresh folder for one test, removed when dropped.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dc-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A stand-in for the window's control server holding `token`: it authenticates as the shared
/// server does and answers every request with `{"window": true, "method"}`. The count is of the
/// requests it got after authentication.
fn fake_window(token: &'static str) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = Arc::new(AtomicUsize::new(0));
    let count = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let count = count.clone();
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut handshake = ServerHandshake::new();
                let mut signed_in = false;
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { return };
                    let reply = if signed_in {
                        count.fetch_add(1, Ordering::SeqCst);
                        let req: Value = serde_json::from_str(&line).unwrap();
                        json!({"id": req["id"], "ok": true, "result": {"window": true, "method": req["method"]}})
                    } else {
                        let (reply, step) = handshake.reply(&line, token);
                        signed_in = matches!(step, AuthStep::Authenticated);
                        reply
                    };
                    if writeln!(writer, "{reply}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, served)
}

/// Publishes a window on `port` in the settings folder `dir`, as the app's agents link does, with
/// [`TOKEN`] in its token file, readable by its owner only (the client refuses it otherwise).
fn publish(dir: &Path, port: u16) {
    let token_file = dir.join(TOKEN_FILE);
    std::fs::write(&token_file, TOKEN).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    write_connection(dir, &Connection::new(port, token_file, "DeckCraft test")).unwrap();
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn settings_headless(_: &Path) -> AgentSettings {
    let mut s = AgentSettings::default();
    s.when_app_closed = WhenAppClosed::Headless;
    s
}

fn settings_error(_: &Path) -> AgentSettings {
    let mut s = AgentSettings::default();
    s.when_app_closed = WhenAppClosed::Error;
    s
}

fn live(dir: &TempFolder, allowed: fn(bool) -> bool, read_settings: fn(&Path) -> AgentSettings) -> LiveBackend {
    let mut cfg = LiveConfig::new(dir.0.clone(), read_settings);
    cfg.allowed = allowed;
    cfg.default_folder = Some(dir.file("Agents"));
    LiveBackend::new(cfg)
}

/// A canonical path as the automation roots show it: without Windows' `\\?\` prefix.
fn shown(p: PathBuf) -> String {
    let s = p.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").map_or(s.clone(), str::to_owned)
}

#[test]
fn plain_mcp_reaches_the_window_while_agents_are_allowed() {
    let dir = TempFolder::new("agents-window");
    let (port, served) = fake_window(TOKEN);
    publish(&dir.0, port);
    let mut b = live(&dir, |_| true, settings_headless);
    assert!(b.has_ui());
    let r = b.call("document.inspect", json!({})).unwrap();
    assert_eq!(r["window"], true, "{r}");
    assert!(served.load(Ordering::SeqCst) >= 1);
    // The window's folders are the agent folders as the window opens them: the default one here.
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders["read_folder"], json!(dir.file("Agents").to_string_lossy()));
    assert_eq!(folders["write_folder"], folders["read_folder"]);
}

// With agents off the app doesn't listen (its link is the gate), and plain `mcp` runs headless:
// the closed-app choice (an error here) is for agents the person let in.
#[test]
fn with_agents_off_plain_mcp_runs_headless() {
    let dir = TempFolder::new("agents-off");
    let mut b = live(&dir, |_| false, settings_error);
    assert!(!b.has_ui());
    let r = b.call("document.inspect", json!({}));
    assert!(r.as_ref().is_ok_and(|r| r["window"] != true), "{r:?}");
    assert_eq!(b.call(FOLDERS_METHOD, json!({})).unwrap()["unrestricted"], true);
    assert!(!dir.file("Agents").exists(), "the agent folder is made only for agents the person let in");
}

#[test]
fn a_window_that_cannot_prove_the_token_gets_nothing() {
    let dir = TempFolder::new("agents-bad-token");
    let (port, served) = fake_window("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210");
    publish(&dir.0, port);
    let mut b = live(&dir, |_| true, settings_headless);
    let e = b.call("document.inspect", json!({})).unwrap_err();
    assert!(e.contains("could not prove"), "{e}");
    assert_eq!(served.load(Ordering::SeqCst), 0);
}

#[test]
fn a_connection_file_with_nothing_listening_follows_the_closed_app_choice() {
    let dir = TempFolder::new("agents-stale");
    publish(&dir.0, closed_port());
    let mut b = live(&dir, |_| true, settings_error);
    let e = b.call("document.inspect", json!({})).unwrap_err();
    assert!(e.contains("isn't running"), "{e}");

    // Headless: a session without a window, confined to the agent folders.
    let mut b = live(&dir, |_| true, settings_headless);
    assert!(!b.has_ui());
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders["read_folder"], json!(std::fs::canonicalize(dir.file("Agents")).map(shown).unwrap()));
    let outside = dir.file("outside.deckcraft");
    std::fs::write(&outside, b"not a deck").unwrap();
    let e = b.call("engine.execute", json!({"command": "file.open", "params": {"path": outside.to_string_lossy()}})).unwrap_err();
    assert!(e.contains("outside the read roots"), "{e}");
}

// Agents the person let in never get an unconfined session: with no agent folder at all (no
// default one either), the headless session may use no files.
#[test]
fn an_agent_session_without_any_folder_may_use_no_files() {
    let dir = TempFolder::new("agents-no-folder");
    let mut cfg = LiveConfig::new(dir.0.clone(), settings_headless);
    cfg.allowed = |_| true;
    cfg.default_folder = None;
    let mut b = LiveBackend::new(cfg);
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_ne!(folders["unrestricted"], true, "{folders}");
    let outside = dir.file("outside.deckcraft");
    std::fs::write(&outside, b"not a deck").unwrap();
    let e = b.call("engine.execute", json!({"command": "file.open", "params": {"path": outside.to_string_lossy()}})).unwrap_err();
    assert!(e.contains("not granted"), "{e}");
}

/// Automation roots reading and writing `dirs`.
fn roots(dirs: &[&Path]) -> Arc<AutomationRoots> {
    let dirs: Vec<PathBuf> = dirs.iter().map(|d| d.to_path_buf()).collect();
    AutomationRoots::new(&dirs, &dirs).unwrap().unwrap()
}

// Plain `mcp` runs with the command's roots (rule 18): the window gets the calls only while its
// agent folders lie inside them, and the session works headless inside the roots otherwise.
#[test]
fn plain_mcp_uses_the_window_only_inside_the_roots() {
    let dir = TempFolder::new("agents-roots");
    let (port, served) = fake_window(TOKEN);
    publish(&dir.0, port);
    let mut cfg = LiveConfig::new(dir.0.clone(), settings_headless);
    cfg.allowed = |_| true;
    cfg.default_folder = Some(dir.file("Agents"));
    cfg.roots = Some(roots(&[&dir.0]));
    let mut inside = LiveBackend::new(cfg);
    assert!(inside.has_ui());
    assert_eq!(inside.call("document.inspect", json!({})).unwrap()["window"], true);

    let elsewhere = dir.file("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let before = served.load(Ordering::SeqCst);
    let mut cfg = LiveConfig::new(dir.0.clone(), settings_headless);
    cfg.allowed = |_| true;
    cfg.default_folder = Some(dir.file("Agents"));
    cfg.roots = Some(roots(&[&elsewhere]));
    let mut outside = LiveBackend::new(cfg);
    assert!(!outside.has_ui());
    let r = outside.call("document.inspect", json!({}));
    assert!(r.as_ref().is_ok_and(|r| r["window"] != true), "{r:?}");
    assert_eq!(served.load(Ordering::SeqCst), before, "the window got nothing");
    // Headless inside the roots: a file outside them is refused.
    let file = dir.file("outside.deckcraft");
    std::fs::write(&file, b"not a deck").unwrap();
    let e = outside.call("engine.execute", json!({"command": "file.open", "params": {"path": file.to_string_lossy()}})).unwrap_err();
    assert!(e.contains("outside the read roots"), "{e}");
}

// `mcp --connect PORT` needs no roots of its own: it works in the window that takes agents on that
// port, inside the window's agent folders.
#[test]
fn connect_works_in_the_window_inside_its_agent_folders() {
    let dir = TempFolder::new("agents-connect");
    let (port, served) = fake_window(TOKEN);
    publish(&dir.0, port);
    let agents = dir.file("Agents");
    let mut b = connect_window(&dir.0, port, settings_headless, None, Some(&agents)).unwrap();
    assert!(b.has_ui());
    assert_eq!(b.call("document.inspect", json!({})).unwrap()["window"], true);
    assert!(served.load(Ordering::SeqCst) >= 1);
    let folders = b.call(FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!(folders["read_folder"], json!(agents.to_string_lossy()));
    assert_ne!(folders["unrestricted"], true, "{folders}");

    // With roots of its own, the window's folders must lie inside them.
    let elsewhere = dir.file("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(connect_window(&dir.0, port, settings_headless, Some(&roots(&[&dir.0])), Some(&agents)).is_ok());
    let e = connect_window(&dir.0, port, settings_headless, Some(&roots(&[&elsewhere])), Some(&agents)).err().unwrap();
    assert!(e.contains("isn't inside the automation roots"), "{e}");
}

// A port no window takes agents on (an app started with `--control` publishes none, and keeps
// agents inside no folders) is refused before anything is sent, and the error says why.
#[test]
fn connect_refuses_a_port_no_window_takes_agents_on() {
    let dir = TempFolder::new("agents-connect-none");
    let e = connect_window(&dir.0, closed_port(), settings_headless, None, None).err().unwrap();
    assert!(e.contains("no DeckCraft window takes agents") && e.contains("--control"), "{e}");

    let (port, served) = fake_window(TOKEN);
    publish(&dir.0, port);
    let other = closed_port();
    let e = connect_window(&dir.0, other, settings_headless, None, None).err().unwrap();
    assert!(e.contains(&format!("not {other}")), "{e}");
    assert_eq!(served.load(Ordering::SeqCst), 0);
}
