//! AI Assistant: a chat pane that edits the open presentation while the person keeps working.
//!
//! The conversation runs on a background thread that talks to the Claude API (Messages API over
//! HTTPS). The model never touches the presentation directly: each tool call it makes becomes a
//! [`ControlRequest`], the same request an MCP agent sends, which the window runs between frames
//! through [`crate::control::handle`]. So the assistant can do exactly what the automation
//! interface can do, every change goes through the command registry and the undo stack, and the
//! person can type, scroll and edit while the model is thinking.
//!
//! File commands run confined to the agent folders (Preferences › AI Integrations), as they do for
//! an MCP agent; with none set, nothing can be opened or saved by the assistant.
//!
//! It signs in with the browser through the Claude CLI (`ant auth login`, a Claude
//! Console account), or with an API key: `ANTHROPIC_API_KEY`, or one entered in the pane and kept in
//! `assistant.key` in the settings folder (readable by its owner only). See [`auth`].

mod attach;
mod auth;
mod markdown;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use craft::automation::control::{ControlRequest, Reply};
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Politeness, Props as _, Show as _, announce};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::Env;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::style::StyleCx;
use egui::Ui;
use serde_json::{Value as Json, json};

use crate::SlideApp;
use crate::icons::Icon;
use auth::{Credential, Login};

/// The pane's id in `UiState::pane` (`view.pane {pane: "assistant"}`).
pub const PANE: &str = "assistant";

/// Default model; the pane lets the person pick another one.
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

const KEY_FILE: &str = "assistant.key";
const MODEL_FILE: &str = "assistant.model";
const EFFORT_FILE: &str = "assistant.effort";

/// The models the picker offers: id and name.
const MODELS: &[(&str, &str)] =
    &[("claude-opus-5-5", "Opus 5.5"), ("claude-sonnet-5-5", "Sonnet 5.5"), ("claude-haiku-5-5", "Haiku 5.5"), ("claude-fable-5-2", "Fable 5.2")];
/// How hard the model thinks: quicker and cheaper at the start, more thorough at the end.
const EFFORTS: &[(&str, &str)] = &[("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];
const DEFAULT_EFFORT: &str = "medium";

/// Control methods the assistant's tools stand for: reading the presentation and running commands.
const METHODS: &[&str] = &["engine.execute", "engine.commands", "document.inspect"];

/// Commands the assistant may not run: they open the settings that decide what agents may do,
/// close the presentation (`file.close` closes it even with unsaved changes), open another OS
/// window or change the interface the person reads.
const REFUSED_COMMANDS: &[&str] = &["app.preferences", "app.closePresentation", "file.close", "app.checkUpdates", "app.language", "view.newWindow"];

/// Largest request the assistant sends, in bytes of JSON: the conversation with its attachments.
/// Above it the message isn't sent, and its files stay attached so some can be taken off.
const MAX_REQUEST: usize = 30 * 1024 * 1024;

/// One line of the visible conversation.
#[derive(Clone, Debug)]
pub enum Entry {
    User(String),
    Assistant(String),
    /// A command the assistant ran: a short label and whether it worked.
    Action {
        label: String,
        ok: bool,
    },
    Notice(String),
    /// Files the person attached to their next message.
    Files(Vec<String>),
}

/// What the worker thread reports to the window.
enum Event {
    Text(String),
    Action {
        label: String,
        ok: bool,
    },
    /// The turn ended; the conversation as the API must see it next time.
    Finished {
        history: Vec<Json>,
        error: Option<String>,
        /// The browser sign-in no longer works: the pane offers to sign in again.
        signed_out: bool,
    },
}

/// A turn in progress.
struct Job {
    requests: Receiver<ControlRequest>,
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    /// Which presentation was active for the turn ([`deckcraft_engine::Session::active_generation`]):
    /// the one at its start, or one the assistant itself switched to. When the person brings
    /// another one to the front, the turn's requests are refused rather than run on it.
    origin: Option<u64>,
}

#[derive(Default)]
pub struct Assistant {
    pub transcript: Vec<Entry>,
    /// The conversation in API form (user, assistant and tool-result messages).
    history: Vec<Json>,
    pub draft: String,
    key_draft: String,
    pub model: String,
    settings_dir: Option<PathBuf>,
    job: Option<Job>,
    /// Scroll the transcript to its end at the next paint.
    stick_to_bottom: bool,
    /// Transcript entries already announced to assistive technology.
    announced: usize,
    /// The API key saved from the pane, read once.
    saved_key: Option<String>,
    /// The Claude CLI when it has a usable browser sign-in.
    profile: Option<PathBuf>,
    /// Whether the sign-in was looked for since the pane opened or a sign-in ended.
    checked: bool,
    check: Option<Receiver<Option<PathBuf>>>,
    login: Option<Receiver<Login>>,
    login_url: Option<String>,
    /// Why the last sign-in or key change didn't work.
    auth_error: Option<String>,
    pub effort: String,
    /// The message box's height at the last paint, so the conversation takes the rest.
    composer_height: f32,
    /// Files attached to the next message.
    pending: Vec<attach::Attachment>,
    /// Where the pane was at the last paint: files dropped there are attached.
    drop_rect: Option<(u64, egui::Rect)>,
    /// The file picker opened from "Attach files…", until it answers.
    pick: Option<craft::host::PickId>,
}

impl Assistant {
    /// Where the key and model choice are kept (the app's settings folder).
    pub fn set_settings_dir(&mut self, dir: Option<PathBuf>) {
        self.settings_dir = dir;
        if let Some(m) = self.read_setting(MODEL_FILE) {
            self.model = m;
        }
        self.saved_key = self.read_setting(KEY_FILE);
        if let Some(e) = self.read_setting(EFFORT_FILE) {
            self.effort = e;
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn model(&self) -> String {
        if self.model.trim().is_empty() { DEFAULT_MODEL.to_string() } else { self.model.trim().to_string() }
    }

    fn read_setting(&self, name: &str) -> Option<String> {
        let path = self.settings_dir.as_ref()?.join(name);
        let s = std::fs::read_to_string(path).ok()?;
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    /// What requests authenticate with, in [`auth`]'s order.
    fn credential(&self) -> Option<Credential> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        env("ANTHROPIC_API_KEY")
            .map(Credential::Key)
            .or_else(|| env("ANTHROPIC_AUTH_TOKEN").map(Credential::Token))
            .or_else(|| self.saved_key.clone().map(Credential::Key))
            .or_else(|| self.profile.clone().map(Credential::Profile))
    }

    fn save_key(&mut self, key: &str) -> Result<(), String> {
        let dir = self.settings_dir.clone().ok_or("There is no settings folder to keep the key in; set ANTHROPIC_API_KEY instead.")?;
        write_private(&dir.join(KEY_FILE), key.trim()).map_err(|e| format!("Couldn't save the key: {e}"))?;
        self.saved_key = Some(key.trim().to_string());
        Ok(())
    }

    /// Removes the saved key; when the file can't be removed the key stays, so the next launch
    /// doesn't bring back a key the pane said was gone.
    fn forget_key(&mut self) -> Result<(), String> {
        if let Some(dir) = &self.settings_dir {
            match std::fs::remove_file(dir.join(KEY_FILE)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(crate::i18n::fmt(tl!("Couldn't remove the saved key: {error}"), &[("error", &e.to_string())]));
                }
                _ => {}
            }
        }
        self.saved_key = None;
        self.checked = false;
        Ok(())
    }

    /// Looks for the CLI's sign-in off the UI thread, once until something changes.
    fn check_sign_in(&mut self) {
        if !self.checked && self.check.is_none() && self.login.is_none() {
            self.checked = true;
            self.check = Some(auth::check());
        }
    }

    /// Takes in the sign-in check and the browser sign-in's progress.
    fn poll_auth(&mut self) {
        use std::sync::mpsc::TryRecvError;
        if let Some(rx) = &self.check {
            match rx.try_recv() {
                Ok(found) => {
                    self.profile = found;
                    self.check = None;
                }
                // The check's thread didn't start or stopped without an answer: no sign-in found.
                Err(TryRecvError::Disconnected) => self.check = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut done = None;
        if let Some(rx) = &self.login {
            loop {
                match rx.try_recv() {
                    Ok(Login::Url(url)) => {
                        if self.login_url.is_none() {
                            self.auth_error = auth::open_in_browser(&url).err();
                        }
                        self.login_url = Some(url);
                    }
                    Ok(Login::Done(r)) => done = Some(r),
                    // The sign-in's thread didn't start or stopped without saying how it ended.
                    Err(TryRecvError::Disconnected) => {
                        if done.is_none() {
                            done = Some(Err(tl!("The browser sign-in stopped before it finished; try again.").to_string()));
                        }
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
        if let Some(r) = done {
            self.login = None;
            self.login_url = None;
            self.auth_error = r.err();
            self.checked = false;
            self.check_sign_in();
        }
    }

    fn start_login(&mut self, ctx: &egui::Context) {
        self.auth_error = None;
        match auth::find_ant() {
            Some(ant) => self.login = Some(auth::login(&ant, ctx)),
            None => self.auth_error = Some("The Claude CLI (ant) isn't installed.".into()),
        }
    }

    /// Whether the assistant can answer now: signed in, or with an API key.
    fn ready(&self) -> bool {
        self.credential().is_some()
    }

    fn effort(&self) -> String {
        if EFFORTS.iter().any(|(id, _)| *id == self.effort) { self.effort.clone() } else { DEFAULT_EFFORT.to_string() }
    }

    /// Keeps the model and effort chosen in the pickers.
    fn save_choices(&self) {
        if let Some(dir) = &self.settings_dir {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(MODEL_FILE), self.model());
            let _ = std::fs::write(dir.join(EFFORT_FILE), self.effort());
        }
    }

    /// Shows the person's message, and the files that go with it, in the conversation.
    fn push_message(&mut self, text: &str, files: Vec<String>) {
        if !files.is_empty() {
            self.transcript.push(Entry::Files(files));
        }
        if !text.is_empty() {
            self.transcript.push(Entry::User(text.to_string()));
        }
    }

    /// Attaches files to the next message; a file that can't be attached says why.
    pub fn attach_paths(&mut self, paths: &[std::path::PathBuf]) {
        for p in paths {
            match attach::load(p) {
                Ok(a) => self.pending.push(a),
                Err(e) => self.transcript.push(Entry::Notice(e)),
            }
        }
        self.stick_to_bottom = true;
    }

    /// Attaches files the picker handed over as their contents (the browser build).
    fn attach_contents(&mut self, files: Vec<(String, Vec<u8>)>) {
        for (name, bytes) in files {
            match attach::from_bytes(&name, &bytes) {
                Ok(a) => self.pending.push(a),
                Err(e) => self.transcript.push(Entry::Notice(e)),
            }
        }
        self.stick_to_bottom = true;
    }

    /// Starts a turn with the person's message and the files attached in the pane. When it can't
    /// start, the files stay attached and the reason is shown; the error says why.
    /// `origin` is the window or document the turn works on: the one in front when it starts.
    pub fn send(&mut self, ctx: &egui::Context, text: String, origin: Option<u64>) -> Result<(), String> {
        let text = text.trim().to_string();
        if (text.is_empty() && self.pending.is_empty()) || self.busy() {
            return Err("Nothing to send.".into());
        }
        let files = std::mem::take(&mut self.pending);
        let started = self.start_turn(ctx, &text, &files, origin);
        if let Err(e) = &started {
            self.pending = files;
            self.transcript.push(Entry::Notice(e.clone()));
            self.stick_to_bottom = true;
        }
        started
    }

    /// Starts a turn with `text` and `files`. The message joins the conversation only once its
    /// thread runs; otherwise nothing changes and the error says why.
    fn start_turn(&mut self, ctx: &egui::Context, text: &str, files: &[attach::Attachment], origin: Option<u64>) -> Result<(), String> {
        if self.busy() {
            return Err(tl!("The assistant is still answering the last message.").to_string());
        }
        let credential = self.credential().ok_or_else(|| tl!("Sign in first.").to_string())?;
        let mut history = self.history.clone();
        push_user_content(&mut history, text, files.iter().map(attach::Attachment::block).collect());
        let size = serde_json::to_string(&history).map_or(0, |s| s.len());
        if size > MAX_REQUEST {
            let mb = |n: usize| (n / (1024 * 1024)).to_string();
            return Err(crate::i18n::fmt(
                tl!(
                    "This message is too large to send ({size} MB with the conversation; the limit is {limit} MB). Take some files off, or start a new chat."
                ),
                &[("size", &mb(size)), ("limit", &mb(MAX_REQUEST))],
            ));
        }
        let (req_tx, req_rx) = std::sync::mpsc::channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let window = Window { requests: req_tx, events: ev_tx, ctx: ctx.clone() };
        spawn(Worker {
            credential,
            model: self.model(),
            effort: self.effort(),
            history: history.clone(),
            window,
            stop: stop.clone(),
            signed_out: false,
        })?;
        self.history = history;
        self.push_message(text, files.iter().map(|f| f.name.clone()).collect());
        self.job = Some(Job { requests: req_rx, events: ev_rx, stop, origin });
        self.stick_to_bottom = true;
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::SeqCst);
        }
    }

    pub fn clear(&mut self) {
        if self.busy() {
            return;
        }
        self.transcript.clear();
        self.history.clear();
        self.announced = 0;
        // The files belong to the chat that ends; the draft stays, it may be the next question.
        self.pending.clear();
    }
}

/// Runs the assistant's pending tool calls and takes in what its thread reported. Called once per
/// frame from the app's input pass, right after the control channel is drained.
pub fn poll(app: &mut SlideApp, ctx: &egui::Context) {
    app.assistant.poll_auth();
    take_picked(app);
    let Some(mut job) = app.assistant.job.take() else { return };
    if job.origin.is_none() {
        job.origin = Some(app.session.active_generation());
    }
    // As for the control channel: requests wait while queued input is still to be handled, so a
    // queued step never lands on a presentation a request brought to the front.
    let host = WindowHost::of(ctx);
    while host.injected_idle() {
        let Ok(req) = job.requests.try_recv() else { break };
        // The thread gave up waiting for this one: it is not run.
        if !req.dispatch.start() {
            continue;
        }
        // Stop was pressed after the thread asked: the request is answered, not run.
        if job.stop.load(Ordering::SeqCst) {
            let _ = req.reply.send(json!({"ok": false, "error": "Not run: the person stopped the assistant."}));
            continue;
        }
        let before = app.session.active_generation();
        let reply = if job.origin == Some(before) {
            run_request(app, ctx, &req)
        } else {
            json!({"ok": false, "error": "Not run: the person brought another presentation to the front. Tell them, and ask whether to go on with this one."})
        };
        // A presentation the request itself brought to the front (a new or opened one) is where
        // the turn goes on.
        let after = app.session.active_generation();
        if after != before {
            job.origin = Some(after);
        }
        let _ = req.reply.send(reply);
    }
    let mut finished = false;
    loop {
        let ev = match job.events.try_recv() {
            Ok(ev) => ev,
            Err(std::sync::mpsc::TryRecvError::Empty) => break,
            // The thread ended without reporting (it panicked): the turn is over, the conversation
            // stays as it was before it.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if !finished {
                    app.assistant.transcript.push(Entry::Notice(tl!("The assistant stopped unexpectedly; ask again.").to_string()));
                    finished = true;
                }
                break;
            }
        };
        match ev {
            Event::Text(t) => app.assistant.transcript.push(Entry::Assistant(t)),
            Event::Action { label, ok } => app.assistant.transcript.push(Entry::Action { label, ok }),
            Event::Finished { history, error, signed_out } => {
                app.assistant.history = history;
                if let Some(e) = error {
                    app.assistant.transcript.push(Entry::Notice(e));
                }
                if signed_out {
                    // The pane shows the sign-in form again; the conversation stays. The sign-in is
                    // not looked for again until the person signs in: the CLI may still hand out
                    // the token the API just refused.
                    app.assistant.profile = None;
                    app.assistant.checked = true;
                }
                finished = true;
            }
        }
        app.assistant.stick_to_bottom = true;
    }
    if !finished {
        app.assistant.job = Some(job);
    }
}

/// One tool call from the model, run like an agent's request: file commands confined to the
/// agent folders, the methods limited to reading and running commands, a few commands refused.
fn run_request(app: &mut SlideApp, ctx: &egui::Context, req: &ControlRequest) -> Json {
    let method = req.method.as_str();
    if method == "engine.execute"
        && let Some(id) = req.params.get("command").or_else(|| req.params.get("id")).and_then(Json::as_str)
        && REFUSED_COMMANDS.contains(&id)
    {
        return json!({"ok": false, "error": format!("The assistant may not run `{id}`.")});
    }
    if !METHODS.contains(&method) {
        return json!({"ok": false, "error": format!("unknown method `{method}`")});
    }
    let roots = agent_roots(app);
    match deckcraft_engine::file_access::confine(Some(&roots), || crate::control::handle(app, ctx, req)) {
        Reply::Done(v) => v,
        _ => json!({"ok": false, "error": "this request is not available to the assistant"}),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn agent_roots(app: &SlideApp) -> Arc<deckcraft_engine::file_access::AutomationRoots> {
    crate::agents::folders(app)
}

#[cfg(target_arch = "wasm32")]
fn agent_roots(_app: &SlideApp) -> Arc<deckcraft_engine::file_access::AutomationRoots> {
    deckcraft_engine::file_access::AutomationRoots::none()
}

/// Appends the person's text as a user turn; after tool results it joins that user message, so
/// the conversation keeps alternating roles.
#[cfg(test)]
fn push_user_text(history: &mut Vec<Json>, text: &str) {
    push_user_content(history, text, Vec::new());
}

/// Adds the person's message, after its attachments, to the conversation; after tool results it
/// joins their user turn.
fn push_user_content(history: &mut Vec<Json>, text: &str, mut blocks: Vec<Json>) {
    if !text.is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    if let Some(last) = history.last_mut()
        && last["role"] == "user"
        && let Some(content) = last["content"].as_array_mut()
    {
        content.extend(blocks);
        return;
    }
    history.push(json!({"role": "user", "content": blocks}));
}

// ---------------------------------------------------------------------------------------------
// The pane
// ---------------------------------------------------------------------------------------------

/// Prompts offered on an empty conversation; a click sends one.
const SUGGESTIONS: &[&str] = &[
    "Summarize this presentation",
    "Add a closing slide with the key points",
    "Make every slide title the same color",
    "Suggest a better title for this slide",
];

/// The pane's body (its frame and title bar are the editor's task pane, `panels`): the
/// conversation as bubbles, the person's on the right, and a rounded message box with a send
/// button at the bottom. It owns its scrolling: the conversation scrolls above the message box,
/// which stays in view; the setup screens scroll on their own.
pub fn pane(app: &mut SlideApp, ui: &mut Ui) {
    let ink = Ink::of(ui);
    let ctx = ui.ctx().clone();
    if cfg!(target_arch = "wasm32") {
        ui.label(tl!("The AI Assistant is available in the desktop app."));
        return;
    }
    announce_new(app, &ctx);
    if !app.assistant.ready() {
        app.assistant.drop_rect = None;
        // The setup screens scroll too, so a short window never cuts them off.
        egui::ScrollArea::vertical().id_salt("assistant-setup").auto_shrink([false, false]).show(ui, |ui| {
            app.assistant.check_sign_in();
            sign_in_form(app, ui, &ink);
        });
        return;
    }
    let area = ui.available_rect_before_wrap();
    app.assistant.drop_rect = Some((ctx.cumulative_frame_nr(), area));
    // The pane says it takes the files only where a drop would be attached: over it.
    if ctx.input(|i| !i.raw.hovered_files.is_empty() && i.pointer.latest_pos().is_some_and(|p| area.contains(p))) {
        ui.painter().rect_stroke(area, 10.0, egui::Stroke::new(2.0, ink.accent), egui::StrokeKind::Inside);
        ui.painter().text(
            area.center(),
            egui::Align2::CENTER_CENTER,
            tl!("Drop files to attach them"),
            ink.font(ui, BODY_SIZE, true),
            ink.accent_text,
        );
    }
    let composer_height = if app.assistant.composer_height > 0.0 { app.assistant.composer_height } else { 96.0 };
    let transcript_height = (ui.available_height() - composer_height - 8.0).max(60.0);
    let stick = std::mem::take(&mut app.assistant.stick_to_bottom);
    let mut suggestion = None;
    // A solid scroll bar, drawn all the time beside the conversation (the theme's bars only show on hover).
    ui.style_mut().spacing.scroll = egui::style::ScrollStyle::solid();
    egui::ScrollArea::vertical()
        .id_salt("assistant-transcript")
        .max_height(transcript_height)
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        // Always shown, so a long conversation plainly has more above.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .show(ui, |ui| {
            if app.assistant.transcript.is_empty() {
                suggestion = welcome(ui, &ink);
            }
            for (i, e) in app.assistant.transcript.iter().enumerate() {
                // Each entry its own id scope, so the tables of two replies keep their own state.
                ui.push_id(i, |ui| entry(ui, &ink, e));
                ui.add_space(6.0);
            }
            if app.assistant.busy() {
                ui.horizontal(|ui| {
                    spark(ui, 16.0);
                    ui.spinner();
                    ui.label(egui::RichText::new(tl!("Working on it…")).color(ink.dim));
                });
            }
            if stick {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        });
    if let Some(text) = suggestion {
        // Why it didn't start is shown in the conversation.
        let _ = app.assistant.send(&ctx, text, Some(app.session.active_generation()));
    }
    ui.add_space(6.0);
    composer(app, ui, &ink, &ctx);
}

/// The assistant's mark, drawn at `size` points (decoration: the text beside it says who speaks).
fn spark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let env = Env::of(ui);
    let cx = StyleCx::of_env(ui.ctx(), &env);
    craft::ui::primitives::paint_icon(ui.painter(), cx.tokens, env.view().direction(), rect, &IconSpec::svg(Icon::Assistant.id()));
}

/// The greeting and suggestion chips of an empty conversation; the chip clicked, if any.
fn welcome(ui: &mut Ui, ink: &Ink) -> Option<String> {
    let mut picked = None;
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        spark(ui, 40.0);
        ui.add_space(8.0);
        ui.label(egui::RichText::new(tl!("How can I help with this presentation?")).font(ink.font(ui, 16.0, true)).color(ink.text));
        ui.label(egui::RichText::new(tl!("Ask for a change and keep working: I edit the open presentation while you do.")).color(ink.dim));
        ui.label(egui::RichText::new(tl!("Attach pictures, PDFs or presentations with + or by dropping them here.")).small().color(ink.dim));
    });
    ui.add_space(12.0);
    for s in SUGGESTIONS {
        let s = tl!(s);
        let chip = egui::Frame::NONE
            .fill(ink.window)
            .stroke(egui::Stroke::new(1.0, ink.input_border))
            .corner_radius(12.0)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(s).color(ink.text));
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        chip.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, s));
        if chip.hovered() {
            ui.painter().rect_stroke(chip.rect, 12.0, egui::Stroke::new(1.0, ink.accent), egui::StrokeKind::Inside);
        }
        if chip.clicked() {
            picked = Some(s.to_string());
        }
        ui.add_space(6.0);
    }
    picked
}

/// The rounded message box: the text field, and a round send (or stop) button in its corner.
fn composer(app: &mut SlideApp, ui: &mut Ui, ink: &Ink, ctx: &egui::Context) {
    let busy = app.assistant.busy();
    let field_id = ui.make_persistent_id("assistant-draft-field");
    // Enter sends: taken before the field sees it, so it never adds a line where the caret is.
    // Shift+Enter still reaches the field and adds one.
    let mut send = !busy
        && ui.memory(|m| m.has_focus(field_id))
        && ui.input_mut(|i| {
            let hit = i.modifiers.is_none() && i.key_pressed(egui::Key::Enter);
            if hit {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            }
            hit
        });
    let mut attach = false;
    let top = ui.cursor().top();
    let frame = egui::Frame::NONE
        .fill(ink.input_bg)
        .stroke(egui::Stroke::new(1.0, ink.input_border))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            attachment_chips(&mut app.assistant, ui, ink);
            // The send button first, from the right, so the field takes exactly the width left. Top
            // aligned: a row aligned to the bottom would stretch down to the end of the pane.
            let field = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let (label, tip) = if busy { ("■", tl!("Stop")) } else { ("➤", tl!("Send (Enter)")) };
                    let can = busy || !app.assistant.draft.trim().is_empty() || !app.assistant.pending.is_empty();
                    let (fill, text) = if can { (ink.strong, ink.on_strong) } else { (ink.disabled, ink.on_strong) };
                    let b = ui.add_enabled(
                        can,
                        egui::Button::new(egui::RichText::new(label).color(text).size(14.0))
                            .fill(fill)
                            .corner_radius(14.0)
                            .min_size(egui::vec2(28.0, 28.0)),
                    );
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can, tip));
                    if b.on_hover_text(tip).clicked() {
                        if busy {
                            app.assistant.stop();
                        } else {
                            send = true;
                        }
                    }
                    let width = ui.available_width();
                    egui::ScrollArea::vertical()
                        .id_salt("assistant-draft")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            ui.add_enabled(
                                !busy,
                                egui::TextEdit::multiline(&mut app.assistant.draft)
                                    .id(field_id)
                                    .hint_text(tl!("Ask anything about this presentation"))
                                    .font(ink.font(ui, BODY_SIZE, false))
                                    .frame(egui::Frame::NONE)
                                    .desired_rows(2)
                                    .desired_width(width - 4.0),
                            )
                        })
                        .inner
                })
                .inner;
            ui.horizontal_wrapped(|ui| {
                let menu = ui.menu_button(egui::RichText::new("+").size(16.0), |ui| {
                    if ui.button(format!("📎  {}", tl!("Attach files…"))).on_hover_text(tl!("Pictures, PDFs, presentations or text files")).clicked()
                    {
                        attach = true;
                        ui.close();
                    }
                    if ui.add_enabled(!busy, egui::Button::new(format!("➕  {}", tl!("New chat")))).clicked() {
                        app.assistant.clear();
                        ui.close();
                    }
                });
                menu.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Add files or start a new chat")));
                menu.response.on_hover_text(tl!("Attach files, or start a new chat"));
                // The settings menu opens from the theme's gear icon: the interface fonts have no ⚙.
                let settings = IconButton::new(Icon::Settings.id()).label(tl!("Assistant settings")).show(ui).response;
                egui::Popup::menu(&settings).show(|ui| settings_menu(app, ui));
                pickers(&mut app.assistant, ui, busy);
            });
            field
        });
    let height = ui.cursor().top() - top;
    if (height - app.assistant.composer_height).abs() > 0.5 {
        app.assistant.composer_height = height;
        ctx.request_repaint();
    }
    if send {
        // The draft is cleared only once the message is on its way; otherwise it stays to retry.
        let origin = Some(app.session.active_generation());
        if app.assistant.send(ctx, app.assistant.draft.clone(), origin).is_ok() {
            app.assistant.draft.clear();
        }
        frame.inner.request_focus();
    }
    if attach && app.assistant.pick.is_none() {
        app.assistant.pick = Some(app.host.files().pick(craft::host::PickRequest::open_many("assistant")));
    }
}

/// The files the "Attach files…" picker chose, once it answers.
fn take_picked(app: &mut SlideApp) {
    let Some(ticket) = app.assistant.pick else { return };
    let Some(answer) = app.host.files().take_answer(ticket) else { return };
    app.assistant.pick = None;
    match answer {
        craft::host::Picked::Paths(paths) => app.assistant.attach_paths(&paths),
        craft::host::Picked::Contents(files) => app.assistant.attach_contents(files),
        craft::host::Picked::Failed(e) | craft::host::Picked::Unavailable(e) => app.assistant.transcript.push(Entry::Notice(e)),
        _ => {}
    }
}

/// The files attached to the next message, each with a button that takes it off.
fn attachment_chips(a: &mut Assistant, ui: &mut Ui, ink: &Ink) {
    if a.pending.is_empty() {
        return;
    }
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        for (i, file) in a.pending.iter().enumerate() {
            egui::Frame::NONE.fill(ink.soft).corner_radius(8.0).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                ui.label(egui::RichText::new(format!("📎 {}", file.name)).color(ink.text));
                let x = ui.small_button("×");
                let name = crate::i18n::fmt(tl!("Remove {name}"), &[("name", &file.name)]);
                x.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if x.on_hover_text(tl!("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        }
    });
    if let Some(i) = remove {
        a.pending.remove(i);
    }
    ui.add_space(4.0);
}

/// `assistant.ask {text, files?}` from a script or agent: opens the pane and sends the message, with
/// the files (each must be readable under the request's file confinement) attached.
pub fn ask(app: &mut SlideApp, ctx: &egui::Context, p: &Json) -> Result<Json, String> {
    let text = p.get("text").and_then(Json::as_str).unwrap_or("").trim().to_string();
    let files: Vec<String> = p.get("files").and_then(Json::as_array).into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
    if text.is_empty() && files.is_empty() {
        return Err("missing `text`".into());
    }
    app.run("view.pane", json!({"pane": PANE}))?;
    let a = &mut app.assistant;
    if a.busy() {
        return Err("The assistant is still answering the last message.".into());
    }
    if !a.ready() {
        // The browser sign-in is looked for when the pane first shows; an ask before that starts
        // the look, and the next ask finds it.
        a.poll_auth();
        a.check_sign_in();
        if a.check.is_some() {
            return Err("The assistant is looking for the browser sign-in; ask again in a moment.".into());
        }
        if !a.ready() {
            return Err("The assistant isn't ready: open its pane and sign in first.".into());
        }
    }
    for f in &files {
        deckcraft_engine::file_access::check_read(f)?;
    }
    // This request's files only: none of the pane's attachments, and nothing kept if one fails.
    let attached = files.iter().map(|f| attach::load(std::path::Path::new(f))).collect::<Result<Vec<_>, _>>()?;
    a.start_turn(ctx, &text, &attached, Some(app.session.active_generation()))?;
    Ok(json!({"sent": true}))
}

/// `assistant.inspect`: the conversation as the pane shows it, and whether a turn is running.
pub fn inspect(app: &SlideApp) -> Json {
    let a = &app.assistant;
    let entries: Vec<Json> = a
        .transcript
        .iter()
        .map(|e| match e {
            Entry::User(t) => json!({"user": t}),
            Entry::Assistant(t) => json!({"assistant": t}),
            Entry::Action { label, ok } => json!({"action": label, "ok": ok}),
            Entry::Files(names) => json!({"files": names}),
            Entry::Notice(t) => json!({"notice": t}),
        })
        .collect();
    json!({"busy": a.busy(), "ready": a.ready(), "model": a.model(), "effort": a.effort(), "pending": a.pending.iter().map(|f| f.name.clone()).collect::<Vec<_>>(), "transcript": entries})
}

/// Files dropped on the window: those dropped on the open, ready assistant pane are attached to the
/// next message; the others are given back, to open as presentations.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn take_drops<T>(
    app: &mut SlideApp,
    ctx: &egui::Context,
    raw: &egui::RawInput,
    files: Vec<T>,
    path: impl Fn(&T) -> Option<std::path::PathBuf>,
) -> Vec<T> {
    if files.is_empty() || app.ui.pane.as_deref() != Some(PANE) || !app.assistant.ready() {
        return files;
    }
    // This runs before the frame takes in its input: a move that came with the drop is in `raw`,
    // not yet in the context's pointer.
    let mut pointer = ctx.input(|i| i.pointer.latest_pos());
    for event in &raw.events {
        match event {
            egui::Event::PointerMoved(pos) => pointer = Some(*pos),
            egui::Event::PointerGone => pointer = None,
            _ => {}
        }
    }
    // The pane's place when it was last drawn, if that was the last frame: a pane left open in a
    // view that doesn't show it (Slide Sorter) takes no files.
    let shown = app.assistant.drop_rect.filter(|(frame, _)| ctx.cumulative_frame_nr().saturating_sub(*frame) <= 1).map(|(_, rect)| rect);
    let over_pane = match (shown, pointer) {
        (Some(rect), Some(pos)) => rect.contains(pos),
        // The pane isn't showing the conversation (a setup screen, or not drawn): the files open
        // as usual.
        (None, _) => false,
        // No pointer position during the drag (some platforms give none): the drop may be meant
        // for the slide, so the files open as usual.
        (Some(_), None) => false,
    };
    if !over_pane {
        return files;
    }
    let (paths, rest): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| path(f).is_some());
    let paths: Vec<std::path::PathBuf> = paths.iter().filter_map(&path).collect();
    app.assistant.attach_paths(&paths);
    ctx.request_repaint();
    rest
}

/// The model and effort pickers of the composer, kept in the settings folder.
fn pickers(a: &mut Assistant, ui: &mut Ui, busy: bool) {
    let mut model = a.model();
    // A model id typed in by hand before the picker existed still shows, and still answers.
    let model_name = MODELS.iter().find(|(id, _)| *id == model).map_or(model.clone(), |(_, n)| (*n).to_string());
    let mut effort = a.effort();
    let effort_name = EFFORTS.iter().find(|(id, _)| *id == effort).map_or(effort.clone(), |(_, n)| tl!(n).to_string());
    ui.add_enabled_ui(!busy, |ui| {
        egui::ComboBox::from_id_salt("assistant-model")
            .selected_text(model_name)
            .width(92.0)
            .show_ui(ui, |ui| {
                for (id, name) in MODELS {
                    ui.selectable_value(&mut model, (*id).to_string(), *name);
                }
            })
            .response
            .on_hover_text(tl!("Model"));
        egui::ComboBox::from_id_salt("assistant-effort")
            .selected_text(effort_name)
            .width(84.0)
            .show_ui(ui, |ui| {
                for (id, name) in EFFORTS {
                    ui.selectable_value(&mut effort, (*id).to_string(), tl!(name));
                }
            })
            .response
            .on_hover_text(tl!("Effort: how hard the model thinks. Higher is more thorough and slower."));
    });
    if model != a.model() || effort != a.effort() {
        a.model = model;
        a.effort = effort;
        a.save_choices();
    }
}

/// Reads out what the assistant said, and what failed, since the last pass: the conversation
/// changes away from the focus, which stays in the message box.
fn announce_new(app: &mut SlideApp, ctx: &egui::Context) {
    let from = app.assistant.announced.min(app.assistant.transcript.len());
    for e in &app.assistant.transcript[from..] {
        match e {
            Entry::Assistant(s) | Entry::Notice(s) => announce(ctx, s.clone(), Politeness::Polite),
            Entry::Action { label, ok: false } => announce(ctx, failed(label), Politeness::Polite),
            _ => {}
        }
    }
    app.assistant.announced = app.assistant.transcript.len();
}

fn failed(label: &str) -> String {
    crate::i18n::fmt(tl!("Failed: {action}"), &[("action", label)])
}

/// The text size of the conversation and the message field.
const BODY_SIZE: f32 = 14.0;

/// The theme's colours for the pane, read once per paint.
struct Ink {
    text: egui::Color32,
    dim: egui::Color32,
    disabled: egui::Color32,
    /// Accent strokes: the drop target, a hovered suggestion.
    accent: egui::Color32,
    /// Accent-coloured text and links.
    accent_text: egui::Color32,
    /// The accent fill of a button that carries text, and that text.
    strong: egui::Color32,
    on_strong: egui::Color32,
    /// The person's bubbles and the attached files.
    soft: egui::Color32,
    window: egui::Color32,
    input_bg: egui::Color32,
    input_border: egui::Color32,
    hover: egui::Color32,
    menu_bg: egui::Color32,
    separator: egui::Color32,
    danger: egui::Color32,
    warn_bg: egui::Color32,
    warn_border: egui::Color32,
}

impl Ink {
    fn of(ui: &Ui) -> Self {
        let env = Env::of(ui);
        let cx = StyleCx::of_env(ui.ctx(), &env);
        let c = &cx.tokens.color;
        let get = |rgba| cx.color(rgba).egui();
        Ink {
            text: get(c.text.normal),
            dim: get(c.text.muted),
            disabled: get(c.text.disabled),
            accent: get(c.accent.solid),
            accent_text: get(c.accent.text),
            strong: get(c.accent.strong),
            on_strong: get(c.text.on_strong),
            soft: get(c.accent.soft),
            window: get(c.surface.background),
            input_bg: get(c.surface.sunken),
            input_border: get(c.line.control_edge),
            hover: get(c.state.hover),
            menu_bg: get(c.surface.raised),
            separator: get(c.line.divider),
            danger: get(c.status.bad.fg),
            warn_bg: get(c.status.warn.bg),
            warn_border: get(c.status.warn.border),
        }
    }

    /// The pane's font at `size`, semibold when `strong` and the font stack has a semibold face.
    fn font(&self, ui: &Ui, size: f32, strong: bool) -> egui::FontId {
        let semibold = egui::FontFamily::Name("semibold".into());
        if strong && ui.ctx().fonts(|f| f.families().contains(&semibold)) {
            egui::FontId::new(size, semibold)
        } else {
            egui::FontId::proportional(size)
        }
    }

    fn markdown(&self, ui: &Ui) -> markdown::Look {
        markdown::Look {
            body: self.font(ui, BODY_SIZE, false),
            bold: self.font(ui, BODY_SIZE, true),
            mono: egui::FontId::monospace(BODY_SIZE - 1.0),
            text: self.text,
            dim: self.dim,
            link: self.accent_text,
            code_bg: self.hover,
        }
    }
}

/// One entry of the conversation; everything wraps to the pane's width.
fn entry(ui: &mut Ui, ink: &Ink, e: &Entry) {
    let width = ui.available_width();
    match e {
        Entry::User(s) => {
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                egui::Frame::NONE
                    .fill(ink.soft)
                    .corner_radius(egui::CornerRadius { nw: 14, ne: 4, sw: 14, se: 14 })
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(width * 0.85);
                        // The bubble sits on the right; its text still reads from the left.
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(s).font(ink.font(ui, BODY_SIZE, false)).color(ink.text)).wrap().selectable(true),
                            );
                        });
                    });
            });
        }
        Entry::Assistant(s) => {
            ui.vertical(|ui| {
                ui.set_width(width);
                markdown::show(ui, s, &ink.markdown(ui));
            });
        }
        // The mark and the word say whether it worked, not only the colour. ✔ and ✖: the interface
        // fonts have no ✓ or ✕.
        Entry::Action { label, ok } => {
            let (line, color) = if *ok { (format!("✔ {label}"), ink.dim) } else { (format!("✖ {}", failed(label)), ink.danger) };
            ui.add(egui::Label::new(egui::RichText::new(line).font(ink.font(ui, BODY_SIZE - 1.5, false)).color(color)).wrap());
        }
        Entry::Files(names) => {
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                for n in names {
                    egui::Frame::NONE
                        .fill(ink.menu_bg)
                        .stroke(egui::Stroke::new(1.0, ink.separator))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.set_max_width(width * 0.85);
                            ui.add(
                                egui::Label::new(egui::RichText::new(format!("📎 {n}")).font(ink.font(ui, BODY_SIZE - 1.0, false)).color(ink.text))
                                    .truncate(),
                            );
                        });
                }
            });
        }
        Entry::Notice(s) => {
            egui::Frame::NONE.fill(ink.warn_bg).stroke(egui::Stroke::new(1.0, ink.warn_border)).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(egui::RichText::new(s).font(ink.font(ui, BODY_SIZE, false)).color(ink.text)).wrap().selectable(true));
            });
        }
    }
}

fn sign_in_form(app: &mut SlideApp, ui: &mut Ui, ink: &Ink) {
    let a = &mut app.assistant;
    ui.label(tl!("The assistant uses the Claude API. Sign in with your Claude Console account in the browser, or use an API key."));
    ui.label(
        egui::RichText::new(tl!("API use is billed to the Console organization, separately from a Claude subscription.")).small().color(ink.dim),
    );
    ui.add_space(8.0);
    if a.check.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(tl!("Looking for a sign-in…"));
        });
    } else if a.login.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(tl!("Approve the sign-in in your browser…"));
        });
        if let Some(url) = a.login_url.clone() {
            if ui.button(tl!("Open the sign-in page again")).clicked() {
                a.auth_error = auth::open_in_browser(&url).err();
            }
            ui.label(egui::RichText::new(tl!("Or copy this link into your browser:")).small().color(ink.dim));
            let mut shown = url;
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(f32::INFINITY));
        }
    } else if auth::find_ant().is_some() {
        if ui.button(tl!("Sign in with browser")).clicked() {
            let ctx = ui.ctx().clone();
            a.start_login(&ctx);
        }
    } else {
        ui.label(tl!("To sign in with the browser, install the Claude CLI (ant), then open this pane again."));
        ui.hyperlink_to(tl!("How to install the Claude CLI"), auth::CLI_DOCS);
        if ui.button(tl!("Check again")).clicked() {
            a.checked = false;
        }
    }
    if let Some(e) = &a.auth_error {
        ui.label(egui::RichText::new(e).color(ink.text));
    }
    ui.add_space(10.0);
    ui.separator();
    ui.label(tl!("Or use an API key (or set ANTHROPIC_API_KEY before starting the app):"));
    ui.add(egui::TextEdit::singleline(&mut a.key_draft).password(true).hint_text(tl!("API key")).desired_width(f32::INFINITY));
    if let Some(dir) = &a.settings_dir {
        let path = dir.join(KEY_FILE).display().to_string();
        ui.label(egui::RichText::new(crate::i18n::fmt(tl!("Kept in {path} (readable only by you)."), &[("path", &path)])).small().color(ink.dim));
    }
    if ui.add_enabled(!a.key_draft.trim().is_empty(), egui::Button::new(tl!("Save key"))).clicked() {
        let key = std::mem::take(&mut a.key_draft);
        a.auth_error = a.save_key(&key).err();
    }
}

/// The ⚙ menu: how the assistant is signed in to the Claude API, and the saved key.
fn settings_menu(app: &mut SlideApp, ui: &mut Ui) {
    let a = &mut app.assistant;
    ui.label(egui::RichText::new(tl!("Claude API")).strong());
    if let Some(c) = a.credential() {
        ui.label(egui::RichText::new(tl!(c.describe())).small());
    }
    ui.label(egui::RichText::new(tl!("API use is billed to the Console organization.")).small());
    if a.saved_key.is_some() && ui.button(tl!("Forget the saved API key")).clicked() {
        if let Err(e) = a.forget_key() {
            a.transcript.push(Entry::Notice(e));
            a.stick_to_bottom = true;
        }
        ui.close();
    }
}

// ---------------------------------------------------------------------------------------------
// The worker thread: the tool-use loop against the Messages API
// ---------------------------------------------------------------------------------------------

struct Worker {
    credential: Credential,
    model: String,
    effort: String,
    history: Vec<Json>,
    window: Window,
    stop: Arc<AtomicBool>,
    /// The browser sign-in gave no token, or the API refused it.
    signed_out: bool,
}

/// The way back to the window from a thread: tool calls to run there, and what to show.
#[derive(Clone)]
struct Window {
    requests: Sender<ControlRequest>,
    events: Sender<Event>,
    ctx: egui::Context,
}

impl Window {
    fn emit(&self, ev: Event) {
        let _ = self.events.send(ev);
        self.ctx.request_repaint();
    }

    /// Runs one of the assistant's tools in the window, noting commands and failures in the
    /// conversation: the output, and whether it worked.
    fn run_tool(&self, name: &str, input: &Json) -> (String, bool) {
        let (method, params, label) = match request_for(name, input) {
            Ok(r) => r,
            Err(e) => return (e, false),
        };
        let result = self.call(&method, params);
        let result = if name == "list_commands" {
            result.map(|all| filter_commands(all, input.get("search").and_then(Json::as_str).unwrap_or("")))
        } else {
            result
        };
        let (out, ok) = match result {
            Ok(v) => (cap(v.to_string()), true),
            Err(e) => (cap(e), false),
        };
        if name == "run_command" || !ok {
            self.emit(Event::Action { label: if ok { label } else { format!("{label}: {}", first_line(&out)) }, ok });
        }
        (out, ok)
    }

    /// Sends one request to the window and waits for its reply: the result, or the error.
    fn call(&self, method: &str, params: Json) -> Result<Json, String> {
        let (req, rx) = ControlRequest::new(method, params);
        let dispatch = req.dispatch.clone();
        if self.requests.send(req).is_err() {
            return Err("The window closed.".into());
        }
        self.ctx.request_repaint();
        let reply = match rx.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(v) => v,
            Err(_) => {
                // Not started yet: it never will be. Started: it may still apply, so wait for it.
                if dispatch.give_up() != craft::automation::control::timeout_error() {
                    return Err("The window didn't answer in time; the command was not run.".into());
                }
                rx.recv().map_err(|_| "The window closed.".to_string())?
            }
        };
        if reply["ok"].as_bool().unwrap_or(false) {
            Ok(reply["result"].clone())
        } else {
            Err(reply["error"].as_str().unwrap_or("failed").to_string())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn(w: Worker) -> Result<(), String> {
    std::thread::Builder::new().name("assistant".into()).spawn(move || w.run()).map(|_| ()).map_err(|e| format!("Couldn't start the assistant: {e}"))
}

/// The browser build has no threads to wait on the API with: the turn ends at once, with the
/// reason (`post`).
#[cfg(target_arch = "wasm32")]
fn spawn(w: Worker) -> Result<(), String> {
    w.run();
    Ok(())
}

/// Longest tool result passed back to the model, in bytes; a larger one is cut with a note so the
/// model can ask for less.
const MAX_TOOL_RESULT: usize = 200_000;
/// Model turns in one exchange before the assistant stops and says so.
const MAX_STEPS: usize = 60;

const SYSTEM_PROMPT: &str = "You are the AI Assistant built into DeckCraft, a presentation app. You work on the presentation that is open in the window, through tools that run DeckCraft's own commands. The person can keep editing the presentation while you work, so inspect the slide you are about to change right before changing it, and don't overwrite what they did meanwhile unless they asked.

How to work:
- Use inspect_presentation to see the slides (titles, layouts, shape counts), the selection, the slide size and the theme; inspect_slide to read one slide's shapes with their ids, boxes, text, fills, animations and notes; inspect_shape for one shape in full.
- Slide indexes are 0-based. Coordinates are points on the slide (y down; the default 16:9 slide is 960x540). Shape ids are looked up on the current slide: go to a slide before changing its shapes.
- Use list_commands with a search word to find the right command id and its parameters before running an unfamiliar command; run_command runs it. Useful commands: slide.new {layout, title, body}, shape.insert {preset, rect, text}, edit.select {ids}, format.* (acts on the selected text or shapes), shape.fill and shape.line (take ids), design.theme, transition.set, animation.set, table.*, chart.*.
- Every change goes on the undo stack: the person can undo it.
- If a command fails, read the error and try a different way; if something can't be done with the available commands, say so plainly instead of pretending it worked.
- Keep replies short. Answer in the language the person writes in.";

fn tools() -> Json {
    json!([
        {
            "name": "inspect_presentation",
            "description": "Summary of the open presentation: slides with titles, layouts and shape counts; the selection (current slide and shapes); slide size; theme.",
            "input_schema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "inspect_slide",
            "description": "One slide's shapes with ids, kinds, boxes, text and fills, its animations, transition and speaker notes. The current slide when no index is given.",
            "input_schema": {"type": "object", "properties": {
                "index": {"type": "integer", "minimum": 0, "description": "0-based slide index."}
            }, "additionalProperties": false}
        },
        {
            "name": "inspect_shape",
            "description": "One shape on the current slide in full (its JSON plus its effective box), by id from inspect_slide.",
            "input_schema": {"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"], "additionalProperties": false}
        },
        {
            "name": "list_commands",
            "description": "DeckCraft's commands: id, label, menu place, shortcut and parameter docs. Always pass a search word (matched against id and label), e.g. \"slide\", \"chart\", \"bold\", \"shape.\".",
            "input_schema": {"type": "object", "properties": {"search": {"type": "string"}}, "required": ["search"], "additionalProperties": false}
        },
        {
            "name": "run_command",
            "description": "Runs one DeckCraft command by id with its parameters (see list_commands), on the active presentation, and returns its result or error.",
            "input_schema": {"type": "object", "properties": {
                "command": {"type": "string", "description": "Command id, e.g. slide.new, shape.insert, edit.select, format.bold."},
                "params": {"type": "object", "description": "The command's parameters; {} for none."}
            }, "required": ["command"], "additionalProperties": false}
        }
    ])
}

/// The control request a tool call stands for, and a short label for the transcript.
fn request_for(name: &str, input: &Json) -> Result<(String, Json, String), String> {
    let s = |k: &str| input.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let execute = |command: &str, params: Json| json!({"command": command, "params": params});
    Ok(match name {
        "inspect_presentation" => ("document.inspect".into(), json!({}), "Looked at the presentation".into()),
        "inspect_slide" => {
            let index = input.get("index").and_then(Json::as_u64);
            let params = index.map_or_else(|| json!({}), |i| json!({"index": i}));
            let label = index.map_or_else(|| "Read the current slide".to_string(), |i| format!("Read slide {}", i + 1));
            ("engine.execute".into(), execute("slide.inspect", params), label)
        }
        "inspect_shape" => {
            let id = input.get("id").and_then(Json::as_u64).ok_or("missing `id`")?;
            ("engine.execute".into(), execute("shape.inspect", json!({"id": id})), format!("Read shape {id}"))
        }
        "list_commands" => ("engine.commands".into(), json!({}), format!("Looked up commands: {}", s("search"))),
        "run_command" => {
            let command = s("command");
            if command.is_empty() {
                return Err("missing `command`".into());
            }
            let params = input.get("params").cloned().filter(Json::is_object).unwrap_or_else(|| json!({}));
            let label = format!("{command} {}", compact(&params));
            ("engine.execute".into(), execute(&command, params), label.trim_end().to_string())
        }
        other => return Err(format!("unknown tool `{other}`")),
    })
}

/// The commands whose id or label contains `search`, as `list_commands` does for MCP agents.
fn filter_commands(all: Json, search: &str) -> Json {
    let search = search.trim().to_lowercase();
    let hit = |c: &Json, k: &str| c.get(k).and_then(Json::as_str).is_some_and(|v| v.to_lowercase().contains(&search));
    match all {
        Json::Array(list) => Json::Array(list.into_iter().filter(|c| search.is_empty() || hit(c, "id") || hit(c, "label")).collect()),
        other => other,
    }
}

/// A one-line, shortened rendering of a command's parameters for the transcript.
fn compact(v: &Json) -> String {
    let s = v.to_string();
    if s == "{}" {
        return String::new();
    }
    if s.chars().count() > 80 { format!("{}…", s.chars().take(80).collect::<String>()) } else { s }
}

impl Worker {
    fn emit(&self, ev: Event) {
        self.window.emit(ev);
    }

    fn run(mut self) {
        let error = self.converse().err();
        let history = std::mem::take(&mut self.history);
        self.emit(Event::Finished { history, error, signed_out: self.signed_out });
    }

    fn converse(&mut self) -> Result<(), String> {
        let base = std::env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| "https://api.anthropic.com".into());
        let url = endpoint(&base)?;
        for _ in 0..MAX_STEPS {
            if self.stop.load(Ordering::SeqCst) {
                return Err("Stopped.".into());
            }
            let mut body = json!({
                "model": self.model,
                "max_tokens": 16000,
                "system": SYSTEM_PROMPT,
                "tools": tools(),
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": self.effort},
                "cache_control": {"type": "ephemeral"},
                "messages": self.history,
            });
            // On a safety decline, let the API retry the request on a suitable model.
            let fallbacks =
                matches!(self.model.as_str(), "claude-opus-5-5" | "claude-opus-5" | "claude-sonnet-5-5" | "claude-fable-5-1" | "claude-fable-5-2");
            if fallbacks {
                body["fallbacks"] = json!("default");
            }
            let beta = fallbacks.then_some("server-side-fallback-2026-07-01");
            let profile = matches!(self.credential, Credential::Profile(_));
            let auth = self.credential.header().inspect_err(|_| self.signed_out = profile)?;
            let (status, text) = post(&url, auth, beta, body.to_string())?;
            // A sign-in the API refuses has run out or been revoked: the pane offers to sign in again.
            self.signed_out = profile && status == 401;
            let msg: Json = serde_json::from_str(&text).map_err(|_| format!("The Claude API answered with HTTP {status}."))?;
            if status != 200 {
                let detail = msg["error"]["message"].as_str().unwrap_or("");
                return Err(match status {
                    401 => "The Claude API refused the sign-in or key. Sign in again, or check the key.".into(),
                    429 => format!("The Claude API is rate-limiting requests; try again shortly. {detail}"),
                    _ => format!("The Claude API answered with HTTP {status}: {detail}"),
                });
            }
            let content = msg["content"].as_array().cloned().unwrap_or_default();
            self.history.push(json!({"role": "assistant", "content": content}));
            for b in &content {
                if b["type"] == "text"
                    && let Some(t) = b["text"].as_str()
                    && !t.trim().is_empty()
                {
                    self.emit(Event::Text(t.trim().to_string()));
                }
            }
            match msg["stop_reason"].as_str().unwrap_or("") {
                "tool_use" => {
                    let results = self.run_tools(&content);
                    self.history.push(json!({"role": "user", "content": results}));
                }
                "pause_turn" => {}
                "refusal" => return Err("The model declined this request.".into()),
                "max_tokens" => {
                    // A tool call cut off has no result to go with it, which the API refuses in the
                    // next request: that answer is left out of the conversation.
                    if content.iter().any(|b| b["type"] == "tool_use") {
                        self.history.pop();
                    }
                    return Err("The answer was cut off at the length limit.".into());
                }
                _ => return Ok(()),
            }
        }
        Err(format!("Stopped after {MAX_STEPS} steps; ask again to continue."))
    }

    /// Runs every tool call of one model turn, in order, in the window; one result per call.
    fn run_tools(&self, content: &[Json]) -> Vec<Json> {
        let mut results = Vec::new();
        for b in content.iter().filter(|b| b["type"] == "tool_use") {
            let id = b["id"].clone();
            let name = b["name"].as_str().unwrap_or("");
            if self.stop.load(Ordering::SeqCst) {
                results.push(
                    json!({"type": "tool_result", "tool_use_id": id, "content": "Not run: the person stopped the assistant.", "is_error": true}),
                );
                continue;
            }
            let (out, ok) = self.window.run_tool(name, &b["input"]);
            let mut r = json!({"type": "tool_result", "tool_use_id": id, "content": out});
            if !ok {
                r["is_error"] = json!(true);
            }
            results.push(r);
        }
        results
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(120).collect()
}

fn cap(mut s: String) -> String {
    if s.len() > MAX_TOOL_RESULT {
        let mut end = MAX_TOOL_RESULT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("\n[cut here: the result is too long; ask for one slide or shape at a time]");
    }
    s
}

/// The Messages API's address under `base` (`ANTHROPIC_BASE_URL`). The key or token goes only over
/// HTTPS, or in plain HTTP to a proxy on this computer.
fn endpoint(base: &str) -> Result<String, String> {
    let base = base.trim().trim_end_matches('/');
    let lower = base.to_ascii_lowercase();
    // The host is all up to the path, and only a port may follow it: `user@host` is refused, so
    // `http://localhost:80@example.com` doesn't pass for this computer.
    let local = lower.strip_prefix("http://").is_some_and(|rest| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
            authority
                .strip_prefix(host)
                .is_some_and(|port| port.is_empty() || port.strip_prefix(':').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
        })
    });
    if lower.starts_with("https://") || local {
        Ok(format!("{base}/v1/messages"))
    } else {
        Err(tl!("ANTHROPIC_BASE_URL must start with https:// (plain http only to this computer); nothing was sent.").to_string())
    }
}

/// One Messages API request: the HTTP status and the body.
#[cfg(not(target_arch = "wasm32"))]
fn post(url: &str, auth: (&str, String), beta: Option<&str>, body: String) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .http_status_as_error(false)
        // Trust what the operating system trusts, and follow the environment's proxy, as the
        // suite's other hosted-AI calls do (craft-ai-integrations' `ai-http`).
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .proxy(ureq::Proxy::try_from_env())
        .build()
        .into();
    let mut req = agent.post(url).header(auth.0, &auth.1).header("anthropic-version", "2026-10-21").header("content-type", "application/json");
    if let Some(beta) = beta {
        req = req.header("anthropic-beta", beta);
    }
    let mut resp = req.send(body).map_err(|e| format!("Couldn't reach the Claude API: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("The Claude API's answer couldn't be read: {e}"))?;
    Ok((status, text))
}

#[cfg(target_arch = "wasm32")]
fn post(_url: &str, _auth: (&str, String), _beta: Option<&str>, _body: String) -> Result<(u16, String), String> {
    Err("The AI Assistant is available in the desktop app.".into())
}

/// Writes `text` to a file only its owner can read. It is written to a new file beside it, which
/// then replaces it: an older file's wider permissions don't carry over, and a failed write leaves
/// the old file as it was.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    // Named for this process: another instance saving at the same moment has its own file, and
    // neither moves or removes the other's.
    name.push(format!(".{}.new", std::process::id()));
    let temp = path.with_file_name(name);
    // A leftover from an interrupted write would keep its own permissions: start afresh.
    match std::fs::remove_file(&temp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let written = o.open(&temp).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.sync_all()
    });
    let replaced = written.and_then(|()| std::fs::rename(&temp, path));
    if replaced.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    replaced
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_job() -> (SlideApp, egui::Context, Sender<ControlRequest>, Sender<Event>) {
        let ctx = egui::Context::default();
        let host =
            craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: crate::flavor::app_name(), version: crate::flavor::version() })
                .files(Arc::new(craft::host::ScriptedFiles::new()))
                .build();
        let clipboard = craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::MemoryClipboard::default());
        let platform = crate::Platform {
            install: craft::ui::runtime::InstallSpec::new(Default::default(), Arc::new(craft::window::system::SystemWindows))
                .app_id("deckcraft")
                .clipboard(clipboard),
            host,
            settings: craft::settings::Location::Memory,
            intake: None,
            audio_out: None,
            control: None,
            frame: craft::window::policy::Frame::Native,
            at_exit: None,
        };
        let mut app = SlideApp::new(&ctx, platform).expect("the test window installs");
        app.session = deckcraft_engine::Session::with_new();
        let (req_tx, req_rx) = std::sync::mpsc::channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        app.assistant.job = Some(Job { requests: req_rx, events: ev_rx, stop: Arc::default(), origin: None });
        (app, ctx, req_tx, ev_tx)
    }

    /// Sends a tool call as the worker thread does and runs the window's next pass: the reply.
    fn call(app: &mut SlideApp, ctx: &egui::Context, requests: &Sender<ControlRequest>, tool: &str, input: Json) -> Json {
        let (method, params, _) = request_for(tool, &input).expect("a known tool");
        let (req, reply) = ControlRequest::new(method, params);
        requests.send(req).expect("the job is listening");
        poll(app, ctx);
        reply.try_recv().expect("answered in the same pass")
    }

    fn insert_shape() -> Json {
        json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [80.0, 80.0, 100.0, 60.0], "text": "Hello"}})
    }

    /// Stop pressed after the thread asked for a change: the change is answered as not run.
    #[test]
    fn a_request_queued_before_stop_is_not_run() {
        let (mut app, ctx, requests, _events) = app_with_job();
        let before = shapes_on_current_slide(&app);
        app.assistant.stop();
        let reply = call(&mut app, &ctx, &requests, "run_command", insert_shape());
        assert_eq!(reply["ok"], json!(false));
        assert_eq!(shapes_on_current_slide(&app), before);
    }

    /// The person brings another presentation to the front while the assistant works: its next
    /// change is refused instead of landing there; one the assistant opened itself is its own.
    #[test]
    fn a_turn_does_not_change_another_presentation() {
        let (mut app, ctx, requests, _events) = app_with_job();
        poll(&mut app, &ctx);
        app.session.execute("file.new", &json!({})).expect("a second presentation");
        let before = shapes_on_current_slide(&app);
        let reply = call(&mut app, &ctx, &requests, "run_command", insert_shape());
        assert_eq!(reply["ok"], json!(false), "{reply}");
        assert_eq!(shapes_on_current_slide(&app), before);
        // The assistant's own new presentation is where it goes on.
        assert_eq!(call(&mut app, &ctx, &requests, "inspect_presentation", json!({}))["ok"], json!(false));
        app.assistant.job.as_mut().expect("the turn runs").origin = Some(app.session.active_generation());
        assert_eq!(call(&mut app, &ctx, &requests, "run_command", json!({"command": "file.new", "params": {}}))["ok"], json!(true));
        assert_eq!(call(&mut app, &ctx, &requests, "run_command", insert_shape())["ok"], json!(true));
    }

    /// A browser sign-in the API refused: the pane offers the sign-in again, and keeps the chat.
    #[test]
    fn a_sign_in_that_ran_out_brings_back_the_sign_in_form() {
        let (mut app, ctx, _requests, events) = app_with_job();
        app.assistant.profile = Some(PathBuf::from("ant"));
        app.assistant.checked = true;
        app.assistant.transcript.push(Entry::User("hi".into()));
        events.send(Event::Finished { history: Vec::new(), error: Some("refused".into()), signed_out: true }).expect("listening");
        poll(&mut app, &ctx);
        assert!(app.assistant.profile.is_none());
        app.assistant.check_sign_in();
        assert!(app.assistant.check.is_none(), "the refused sign-in isn't taken up again by itself");
        assert!(matches!(app.assistant.transcript.first(), Some(Entry::User(_))));
    }

    /// A thread that ends without its last report doesn't leave the pane busy.
    #[test]
    fn a_thread_that_dies_ends_the_turn() {
        let (mut app, ctx, requests, events) = app_with_job();
        drop((requests, events));
        poll(&mut app, &ctx);
        assert!(!app.assistant.busy());
        assert!(matches!(app.assistant.transcript.last(), Some(Entry::Notice(_))));
    }

    /// `assistant.ask` with a file that can't be attached sends nothing, attaches none of its
    /// files, and leaves the files the person attached in the pane alone.
    #[test]
    fn a_failed_ask_keeps_no_files() {
        let (mut app, ctx, _requests, _events) = app_with_job();
        app.assistant.job = None;
        app.assistant.saved_key = Some("test-key".into());
        app.assistant.pending.push(attach::from_bytes("mine.txt", b"notes").expect("a text file"));
        let dir = std::env::temp_dir().join(format!("deckcraft-assistant-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        let good = dir.join("good.txt");
        std::fs::write(&good, "outline").expect("written");
        let missing = dir.join("missing.txt");
        let files = json!([good.to_string_lossy(), missing.to_string_lossy()]);
        let r = ask(&mut app, &ctx, &json!({"text": "Use these", "files": files}));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(r.is_err());
        assert!(!app.assistant.busy());
        assert_eq!(app.assistant.pending.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["mine.txt"]);
        assert!(app.assistant.history.is_empty());
    }

    /// Replacing a saved key leaves a file only its owner can read, whatever the old one allowed.
    #[cfg(unix)]
    #[test]
    fn a_replaced_key_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("deckcraft-assistant-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        let path = dir.join(KEY_FILE);
        std::fs::write(&path, "old").expect("written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("permissions set");
        write_private(&path, "new").expect("replaced");
        let mode = std::fs::metadata(&path).expect("there").permissions().mode() & 0o777;
        let text = std::fs::read_to_string(&path).expect("readable");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode & 0o077, 0, "{mode:o}");
        assert_eq!(text, "new");
    }

    /// The key goes over HTTPS, or in plain HTTP only to this computer.
    #[test]
    fn requests_need_https_except_to_this_computer() {
        assert!(endpoint("https://api.anthropic.com/").is_ok());
        assert!(endpoint("http://localhost:8080").is_ok());
        assert!(endpoint("http://127.0.0.1").is_ok());
        assert!(endpoint("http://example.com").is_err());
        assert!(endpoint("http://localhost.example.com").is_err());
        assert!(endpoint("http://localhost:80@example.com").is_err());
        assert!(endpoint("http://127.0.0.1@example.com/").is_err());
        assert!(endpoint("http://[::1]:8080/proxy").is_ok());
    }

    /// Opening the assistant from Slide Sorter shows it: the pane needs Normal view.
    #[test]
    fn opening_the_assistant_from_the_sorter_shows_it() {
        let (mut app, _ctx, _requests, _events) = app_with_job();
        app.run("view.sorter", json!({})).expect("sorter");
        app.run("view.pane", json!({"pane": PANE})).expect("the pane opens");
        assert_eq!(app.ui.view, crate::ViewMode::Normal);
        assert_eq!(app.ui.pane.as_deref(), Some(PANE));
    }

    /// Only a drop over the pane as last drawn is attached: not one with no pointer position, nor
    /// one on a pane that a view no longer draws (Slide Sorter keeps it open).
    #[test]
    fn only_drops_over_a_drawn_pane_are_attached() {
        let (mut app, ctx, _requests, _events) = app_with_job();
        app.assistant.saved_key = Some("test-key".into());
        app.ui.pane = Some(PANE.to_string());
        let raw = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(10.0, 10.0))], ..Default::default() };
        let dropped = || vec![std::path::PathBuf::from("missing.txt")];
        app.assistant.drop_rect = Some((ctx.cumulative_frame_nr(), egui::Rect::EVERYTHING));
        // No pointer position came with the drop: the files open.
        assert_eq!(take_drops(&mut app, &ctx, &egui::RawInput::default(), dropped(), |p| Some(p.clone())).len(), 1);
        // Dropped over the pane drawn in this frame: the pane takes the drop.
        assert!(take_drops(&mut app, &ctx, &raw, dropped(), |p| Some(p.clone())).is_empty());
        // Two frames later without being drawn: the files open as usual.
        for _ in 0..2 {
            // Nothing takes in the uploads in a headless test.
            ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        }
        assert_eq!(take_drops(&mut app, &ctx, &raw, dropped(), |p| Some(p.clone())).len(), 1);
    }

    fn shapes_on_current_slide(app: &SlideApp) -> usize {
        app.session.active().and_then(|d| d.current_slide()).map_or(0, |slide| slide.shapes.len())
    }

    /// A tool call from the worker thread changes the open presentation at the window's next
    /// pass, as an agent's request does, and the reply goes back to the thread.
    #[test]
    fn tool_calls_change_the_presentation_between_frames() {
        let (mut app, ctx, requests, _events) = app_with_job();
        let before = shapes_on_current_slide(&app);
        let (method, params, _) = request_for(
            "run_command",
            &json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [80.0, 80.0, 100.0, 60.0], "text": "Hello"}}),
        )
        .expect("a known tool");
        let (req, reply) = ControlRequest::new(method, params);
        requests.send(req).expect("the job is listening");
        poll(&mut app, &ctx);
        assert_eq!(reply.try_recv().expect("answered in the same pass")["ok"], json!(true));
        assert!(shapes_on_current_slide(&app) > before, "the shape is on the slide");
        let (method, params, _) = request_for("inspect_slide", &json!({})).expect("a known tool");
        let (req, reply) = ControlRequest::new(method, params);
        requests.send(req).expect("the job is listening");
        poll(&mut app, &ctx);
        let slide = reply.try_recv().expect("answered");
        assert!(slide["result"].to_string().contains("Hello"), "{slide}");
        assert!(app.assistant.busy(), "the turn goes on until the thread reports it finished");
    }

    /// The assistant can't reach the agent settings or close the presentation, and can't reach
    /// control methods beyond reading and running commands (synthetic input, screenshots, paths).
    #[test]
    fn refused_commands_and_methods_do_not_run() {
        let (mut app, ctx, requests, _events) = app_with_job();
        let documents = app.session.documents().len();
        for (method, params) in [
            ("engine.execute", json!({"command": "app.closePresentation", "params": {}})),
            ("engine.execute", json!({"command": "file.close", "params": {}})),
            ("app.agents", json!({"readRoot": "/"})),
            ("ui.text", json!({"text": "x"})),
            ("app.save", json!({"path": "/tmp/x.deckcraft"})),
        ] {
            let (req, reply) = ControlRequest::new(method, params);
            requests.send(req).expect("the job is listening");
            poll(&mut app, &ctx);
            assert_eq!(reply.try_recv().expect("answered")["ok"], json!(false), "{method}");
        }
        assert_eq!(app.session.documents().len(), documents, "the presentation is still open");
        assert!(app.session.active().is_some_and(|d| !d.is_dirty()), "nothing was typed into it");
    }

    /// The thread's last report ends the turn and hands back the conversation.
    #[test]
    fn finishing_hands_back_the_history() {
        let (mut app, ctx, _requests, events) = app_with_job();
        let history = vec![json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})];
        events.send(Event::Text("Hello".into())).expect("listening");
        events.send(Event::Finished { history: history.clone(), error: None, signed_out: false }).expect("listening");
        poll(&mut app, &ctx);
        assert!(!app.assistant.busy());
        assert_eq!(app.assistant.history, history);
        assert!(matches!(app.assistant.transcript.last(), Some(Entry::Assistant(t)) if t == "Hello"));
    }

    /// A message asked for through the control channel while a turn runs is refused, not queued
    /// or sent into the running turn, and `assistant.inspect` says why.
    #[test]
    fn ask_is_refused_while_a_turn_runs() {
        let (mut app, ctx, _requests, _events) = app_with_job();
        assert!(ask(&mut app, &ctx, &json!({"text": "Add a slide"})).is_err());
        assert!(app.assistant.transcript.is_empty(), "nothing was sent");
        assert_eq!(app.ui.pane.as_deref(), Some(PANE), "the pane opens to show the running turn");
        assert_eq!(inspect(&app)["busy"], json!(true));
    }

    /// After tool results, the person's next message joins that user turn instead of making two
    /// user turns in a row.
    #[test]
    fn a_message_after_tool_results_joins_their_turn() {
        let mut h = vec![json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]})];
        push_user_text(&mut h, "next");
        assert_eq!(h.len(), 1);
        h.push(json!({"role": "assistant", "content": [{"type": "text", "text": "done"}]}));
        push_user_text(&mut h, "again");
        assert_eq!(h.len(), 3);
    }
}
