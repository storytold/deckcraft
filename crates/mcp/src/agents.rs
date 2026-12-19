//! Agents in the open window: the CLI's side of the ArtCraft Launcher's switch.
//!
//! While the person lets agents use DeckCraft (the launcher's *Settings › AI agents* switch with
//! the suite's `AI-MCP` flag; Preferences › AI Integrations › Let AI agents use this window without it), the
//! desktop app serves its control channel on loopback and publishes where in its
//! settings folder (`craft::automation::agents::AgentLink`, `deckcraft_ui_egui::agents`). Plain
//! `deckcraft-cli mcp` reads that file on every tool call ([`LiveBackend`], over the shared
//! `craft::automation::agents::Live`), so an MCP client's configuration holds no port and no token,
//! and the app may start, quit or move to another port while the client stays connected. Adding
//! DeckCraft to MCP clients is the launcher's job (one entry for every Craft app); DeckCraft
//! writes no client configuration.
//!
//! Plain `mcp` refuses to start without both automation roots (AGENTS.md rule 18): with them it
//! uses the window only while the window's agent folders lie inside them ([`window_inside`]), and
//! works headless inside them otherwise. `mcp --connect PORT` ([`connect_window`]) needs no roots
//! of its own: it works in the window that takes agents on that port, inside the agent folders the
//! window keeps them to.
//!
//! What is DeckCraft's here: its launcher id, its window client ([`Window`], which makes the app
//! prove it holds the token before the client proves it holds it too) and its headless session
//! ([`Headless`] with the agent folders, or the command's roots, as automation roots).

use std::cell::RefCell;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use craft::automation::agents::{self as shared, AgentSettings, Consent, HeadlessFolders, Route, WhenAppClosed};
use craft::automation::client::{CALL_TIMEOUT, CONNECT_TIMEOUT, MAX_REPLY_BYTES};
use craft::automation::security::{self, ProofRole};
use craft::control::agents::{AgentFolders, folders_answer};
use deckcraft_engine::file_access::{Access, AutomationRoots};
use serde_json::{Value, json};

use crate::backend::Backend;
use crate::headless::Headless;

/// The id the ArtCraft Launcher's app list names DeckCraft by (its catalog id).
pub const LAUNCHER_APP_ID: &str = "deckcraft";
/// The app's name in messages and its default agent folder (`Documents/ArtCraft/Agents/DeckCraft`).
pub const APP_NAME: &str = "DeckCraft";
/// The desktop app's file name beside the CLI (without `.exe`).
pub const APP_EXE: &str = "deckcraft";
pub use crate::headless::{FOLDERS_METHOD, NEEDS_WINDOW};

/// Whether the person lets agents use DeckCraft now: with the suite's `AI-MCP` flag, the
/// launcher's switch; without it `consent`, the app's Let AI agents use this window (`connectAgents` in
/// `agents.json`).
pub fn allowed_now(consent: bool) -> bool {
    shared::agents_allowed(shared::mcp_flag(), shared::launcher_allows(LAUNCHER_APP_ID), consent)
}

/// The default agent folder, `Documents/ArtCraft/Agents/DeckCraft`, for an empty folder setting.
pub fn default_folder() -> Option<PathBuf> {
    craft::control::agents::default_folder(APP_NAME)
}

/// The automation roots for `folders`: what a session with these folders may open and save. A kind
/// without a folder is refused, and so is everything when there is no folder at all.
pub fn roots_for(folders: &AgentFolders) -> Result<Arc<AutomationRoots>, String> {
    let read: Vec<PathBuf> = folders.read.iter().cloned().collect();
    let write: Vec<PathBuf> = folders.write.iter().cloned().collect();
    Ok(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none))
}

/// `None` when the window's agent `folders` lie inside `roots`: the window may read its read
/// folder and write its write folder, so the roots must grant the same. Otherwise why not.
pub fn window_inside(roots: &AutomationRoots, folders: &AgentFolders) -> Option<String> {
    let checks = folders.read.iter().map(|f| (f, Access::Read)).chain(folders.write.iter().map(|f| (f, Access::Write)));
    for (folder, access) in checks {
        if let Err(e) = roots.check_path(folder, access) {
            return Some(format!("the {APP_NAME} window's agent folder {} isn't inside the automation roots ({e})", folder.display()));
        }
    }
    None
}

// ---- The open window ---------------------------------------------------------------------------

/// One authenticated connection to the open window. The app proves it holds the token first
/// (`auth.challenge`), then the client answers with its own proof: the token never crosses the
/// wire, and a program that took a stale port learns nothing derived from it.
pub struct Window {
    addr: SocketAddr,
    token: String,
    conn: Option<(BufReader<TcpStream>, TcpStream)>,
    next_id: u64,
}

impl Window {
    /// A client for the window on `127.0.0.1:port` with `token`; connects on the first call.
    pub fn new(port: u16, token: String) -> Self {
        Self { addr: SocketAddr::from(([127, 0, 0, 1], port)), token, conn: None, next_id: 1 }
    }

    /// Connects and runs the challenge handshake.
    pub fn connect(&mut self) -> Result<(), String> {
        self.conn = None;
        let stream = TcpStream::connect_timeout(&self.addr, CONNECT_TIMEOUT).map_err(|e| e.to_string())?;
        stream.set_nodelay(true).ok();
        stream.set_write_timeout(Some(CALL_TIMEOUT)).map_err(|e| e.to_string())?;
        let mut conn = (BufReader::new(stream.try_clone().map_err(|e| e.to_string())?), stream);
        let client_nonce = security::generate_nonce().map_err(|e| e.to_string())?;
        let challenge = round_trip(&mut conn, 0, security::CHALLENGE_METHOD, json!({"clientNonce": client_nonce}))?
            .map_err(|e| format!("{} refused challenge authentication ({e}); the agent token was not used", self.addr))?;
        let field = |key: &str| challenge.get(key).and_then(Value::as_str).filter(|v| security::is_hex256(v)).map(str::to_owned);
        let (Some(server_nonce), Some(server_proof)) = (field("serverNonce"), field("serverProof")) else {
            return Err(format!("{} answered the challenge without a proof; the agent token was not used", self.addr));
        };
        if !security::proof_matches(&self.token, ProofRole::Server, &client_nonce, &server_nonce, &server_proof) {
            return Err(format!("{} could not prove it holds DeckCraft's agent token; nothing was sent to it", self.addr));
        }
        let proof = security::handshake_proof(&self.token, ProofRole::Client, &client_nonce, &server_nonce).map_err(|e| e.to_string())?;
        round_trip(&mut conn, 0, security::AUTH_METHOD, json!({"proof": proof}))?.map_err(|e| format!("DeckCraft refused the agent token: {e}"))?;
        self.conn = Some(conn);
        Ok(())
    }
}

/// Sends one request and reads the reply with its `id` (lines for other ids are skipped): `Err`
/// when the connection failed, `Ok(Err)` when the app answered with an error.
fn round_trip(conn: &mut (BufReader<TcpStream>, TcpStream), id: u64, method: &str, params: Value) -> Result<Result<Value, String>, String> {
    let (reader, writer) = conn;
    let line = json!({"id": id, "method": method, "params": params}).to_string();
    writer.write_all(line.as_bytes()).and_then(|()| writer.write_all(b"\n")).and_then(|()| writer.flush()).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + CALL_TIMEOUT;
    loop {
        let reply = read_line(reader, deadline)?;
        let v: Value = serde_json::from_slice(&reply).map_err(|e| format!("bad reply from the window: {e}"))?;
        if v.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        return Ok(if v.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(v.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_owned())
        });
    }
}

/// One reply line, at most [`MAX_REPLY_BYTES`] before its newline, read by `deadline`. One read at
/// a time, so the deadline holds between reads: a peer that trickles bytes can't stretch it.
fn read_line(reader: &mut BufReader<TcpStream>, deadline: Instant) -> Result<Vec<u8>, String> {
    let mut line = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("the window did not answer in time".into());
        }
        reader.get_ref().set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
        let (used, done) = match reader.fill_buf() {
            Ok([]) => return Err("the window closed the connection".into()),
            Ok(buf) => {
                let end = buf.iter().position(|&b| b == b'\n').map_or((buf.len(), false), |i| (i + 1, true));
                line.extend_from_slice(&buf[..end.0]);
                end
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
            Err(e) => return Err(e.to_string()),
        };
        // What follows the newline stays buffered for the next line.
        reader.consume(used);
        let body = line.len() as u64 - u64::from(done);
        if body > MAX_REPLY_BYTES {
            return Err("the window's reply is too long".into());
        }
        if done {
            return Ok(line);
        }
    }
}

impl Backend for Window {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if self.conn.is_none() {
            self.connect().map_err(|e| format!("the DeckCraft window is not reachable: {e}; `{method}`: nothing was sent"))?;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let Some(conn) = self.conn.as_mut() else { return Err("not connected".into()) };
        match round_trip(conn, id, method, params) {
            Ok(answer) => answer,
            // Never sent again: the request may have run. The next call reconnects.
            Err(e) => {
                self.conn = None;
                Err(format!(
                    "lost the connection to the DeckCraft window ({e}); `{method}` may or may not have run: check the document before retrying"
                ))
            }
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("the open DeckCraft window ({})", self.addr)
    }
}

// ---- The live backend --------------------------------------------------------------------------

type SharedWindow = Arc<Mutex<Window>>;
/// The headless session stays on the server's thread, as the backend does.
type SharedHeadless = Rc<RefCell<Headless>>;

/// Makes each new headless session from its automation roots.
pub type HeadlessMaker = Box<dyn Fn(Option<Arc<AutomationRoots>>) -> Headless + Send + Sync>;

/// What plain `deckcraft-cli mcp` needs to find the window.
pub struct LiveConfig {
    /// The app's settings folder: connection file, token file and agent settings.
    pub config_dir: PathBuf,
    /// Reads the agent settings saved in a settings folder (`agents.json`).
    pub read_settings: fn(&Path) -> AgentSettings,
    /// Overrides the app's closed-app choice (`--when-closed`).
    pub when_closed: Option<WhenAppClosed>,
    /// Starts the app; `None` when this install can't.
    pub launch: Option<shared::LaunchFn>,
    pub launch_timeout: Duration,
    /// Reads the app's own consent saved in a settings folder (Let AI agents use this window, which counts
    /// without the suite's `AI-MCP` flag); off unless set.
    pub consent: fn(&Path) -> bool,
    /// Whether agents may use the app now, given the app's consent ([`allowed_now`]); tests replace it.
    pub allowed: fn(bool) -> bool,
    /// The default agent folder for an empty folder setting; tests replace it.
    pub default_folder: Option<PathBuf>,
    /// Makes each new headless session.
    pub headless: HeadlessMaker,
    /// The command's automation roots (`--automation-read-root`, `--automation-write-root`): a
    /// headless session works inside them, and the window is used only while its agent folders lie
    /// inside them ([`window_inside`]).
    pub roots: Option<Arc<AutomationRoots>>,
}

impl LiveConfig {
    /// The settings in `config_dir` as `read_settings` reads them, the launcher's switch, the
    /// default agent folder, and a headless session with a new presentation.
    pub fn new(config_dir: PathBuf, read_settings: fn(&Path) -> AgentSettings) -> Self {
        Self {
            config_dir,
            read_settings,
            when_closed: None,
            launch: None,
            launch_timeout: shared::LAUNCH_TIMEOUT,
            consent: |_| false,
            allowed: allowed_now,
            default_folder: default_folder(),
            headless: Box::new(|roots| Headless::with_document().with_automation_roots(roots)),
            roots: None,
        }
    }
}

/// Plain `deckcraft-cli mcp`: every call goes to the open window while the person lets agents use
/// it and its agent folders lie inside the command's roots, otherwise to a headless session; a
/// closed app follows the closed-app choice. The lookup is the shared
/// `craft::automation::agents::Live`; a session that went headless stays headless.
pub struct LiveBackend {
    live: shared::Live<SharedWindow, SharedHeadless>,
    config_dir: PathBuf,
    read_settings: fn(&Path) -> AgentSettings,
    default_folder: Option<PathBuf>,
    roots: Option<Arc<AutomationRoots>>,
    headless: Arc<HeadlessMaker>,
    /// The session inside the roots for a window whose folders aren't: it stays, so documents
    /// don't move under the agent.
    kept: Option<SharedHeadless>,
}

impl LiveBackend {
    pub fn new(cfg: LiveConfig) -> Self {
        let LiveConfig {
            config_dir,
            read_settings,
            when_closed,
            launch,
            launch_timeout,
            consent: saved_consent,
            allowed,
            default_folder,
            headless,
            roots,
        } = cfg;
        let headless = Arc::new(headless);
        let consent = move |dir: &Path| Consent::new(allowed(saved_consent(dir)), read_settings(dir));
        let connect = |w: &shared::Window| -> Result<SharedWindow, String> {
            let mut window = Window::new(w.port, w.token.clone());
            window.connect()?;
            Ok(Arc::new(Mutex::new(window)))
        };
        let settings_dir = config_dir.clone();
        let (make, in_roots) = (Arc::clone(&headless), roots.clone());
        let make_headless = move |wanted: &HeadlessFolders| -> Result<SharedHeadless, String> {
            // With the command's roots, the session keeps to them, whatever the agent folders are.
            if let Some(roots) = &in_roots {
                return Ok(Rc::new(RefCell::new(make(Some(Arc::clone(roots))))));
            }
            // No folders and no roots (a caller that gives none; `deckcraft-cli mcp` always does):
            // unconfined only with agents not let in.
            // A session for agents the person let in that has no agent folder may use no files.
            let agents_in = || allowed(saved_consent(&settings_dir)) && read_settings(&settings_dir).allow_agent_control;
            let roots = if wanted.read.is_empty() && wanted.write.is_none() {
                agents_in().then(AutomationRoots::none)
            } else {
                let write: Vec<PathBuf> = wanted.write.iter().cloned().collect();
                Some(AutomationRoots::new(&wanted.read, &write)?.unwrap_or_else(AutomationRoots::none))
            };
            Ok(Rc::new(RefCell::new(make(roots))))
        };
        let mut shared_cfg = shared::LiveConfig::new(APP_NAME, config_dir.clone(), consent, connect, make_headless);
        shared_cfg.when_closed = when_closed;
        shared_cfg.launch = launch;
        shared_cfg.launch_timeout = launch_timeout;
        shared_cfg.default_folder = default_folder.clone();
        Self { live: shared::Live::new(shared_cfg), config_dir, read_settings, default_folder, roots, headless, kept: None }
    }

    /// The folders the open window lets agents use, as the window opens them.
    fn folders(&self) -> AgentFolders {
        (self.read_settings)(&self.config_dir).folders_with(self.default_folder.as_deref())
    }

    /// Why the open window can't be used with the command's roots; `None` when it can.
    fn outside_roots(&self) -> Option<String> {
        self.roots.as_deref().and_then(|roots| window_inside(roots, &self.folders()))
    }
}

impl Backend for LiveBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(kept) = &self.kept {
            return kept.borrow_mut().call(method, params);
        }
        match self.live.resolve()? {
            Route::Window(w) => match self.outside_roots() {
                None if method == FOLDERS_METHOD => Ok(folders_answer(&self.folders())),
                None => w.lock().unwrap_or_else(PoisonError::into_inner).call(method, params),
                Some(why) => {
                    eprintln!("deckcraft-cli: {why}; working headless inside the automation roots");
                    let session = Rc::new(RefCell::new((self.headless)(self.roots.clone())));
                    self.kept = Some(Rc::clone(&session));
                    session.borrow_mut().call(method, params)
                }
            },
            Route::Headless(h) => h.borrow_mut().call(method, params),
        }
    }

    fn has_ui(&self) -> bool {
        self.kept.is_none() && matches!(self.live.resolve(), Ok(Route::Window(_))) && self.outside_roots().is_none()
    }

    fn describe(&self) -> String {
        "the open DeckCraft window while AI agents may use it and its agent folders lie inside the automation roots, otherwise a session without a window inside them".into()
    }
}

/// `deckcraft-cli mcp --connect PORT`: the open window that takes agents on `port`, with its
/// settings in `dir` (read by `read_settings`, `default` for an empty folder setting), signed in
/// with its token. Every call runs inside the window's agent folders, which the window keeps them
/// to as it does plain `mcp`'s calls; with the command's `roots`, those folders must also lie
/// inside them. `Err` says why not when no window takes agents on `port` (an app started with
/// `deckcraft --control PORT` keeps agents inside no folders).
pub fn connect_window(
    dir: &Path,
    port: u16,
    read_settings: fn(&Path) -> AgentSettings,
    roots: Option<&AutomationRoots>,
    default: Option<&Path>,
) -> Result<ConnectedWindow, String> {
    let no_folders = format!(
        "an app started with `{APP_EXE} --control {port}` keeps agents inside no folders, so --connect takes the port the {APP_NAME} window serves agents on while Preferences › AI Integrations › Let AI agents use this window is on"
    );
    let window = match shared::find_window(dir, APP_NAME)? {
        Some(w) if w.port == port => w,
        Some(w) => return Err(format!("the {APP_NAME} window takes agents on port {}, not {port}; {no_folders}", w.port)),
        None => return Err(format!("no {APP_NAME} window takes agents now; {no_folders}")),
    };
    let folders = read_settings(dir).folders_with(default);
    if let Some(why) = roots.and_then(|r| window_inside(r, &folders)) {
        return Err(why);
    }
    // Signs in now, so a listener that can't prove it holds the token is never used.
    let mut client = Window::new(window.port, window.token);
    client.connect()?;
    Ok(ConnectedWindow { window: client, folders: folders_answer(&folders) })
}

/// `mcp --connect PORT`'s backend: the window, inside its agent folders.
pub struct ConnectedWindow {
    window: Window,
    /// The `agent_folders` answer: the folders the window keeps agents to.
    folders: Value,
}

impl Backend for ConnectedWindow {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if method == FOLDERS_METHOD {
            return Ok(self.folders.clone());
        }
        self.window.call(method, params)
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        self.window.describe()
    }
}

#[cfg(test)]
mod tests;
