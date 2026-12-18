//! The host bridge, for pages that embed DeckCraft and keep its files (a Nextcloud app, a personal
//! file server). The messages and the two transports are `craft::web_host`'s
//! (storytold/craft-libs), the same contract as the other Craft apps' bridges, with the
//! `deckcraft:` prefix. This module is DeckCraft's part of it.
//!
//! - `?host=parent` (an `<iframe>`) talks to the same-origin parent over `postMessage`;
//!   `data-host="page"` on the canvas (the page's own document, no iframe) uses DOM
//!   `CustomEvent`s on the canvas instead. `?host=parent` wins when both are present. With no
//!   parent, or a parent on another origin, there is no bridge: the normal app with downloads.
//! - `deckcraft:ready` (to the host): sent once the app is running and listening; send a file now. DeckCraft
//!   reads bytes, so it says `file: false` and a host sends `bytes`.
//! - `deckcraft:open` (from the host): `{ name, bytes }`, bytes an `ArrayBuffer` or
//!   `Uint8Array`, name a bare file name. It opens like a file picked with File › Open on the
//!   desktop: a presentation sent with its name (.pptx, .potx, .ppsx, .deckcraft) has that name
//!   as its file, so Save goes back to it; an outline (.txt, .md, .rtf), a file without a name and
//!   a damaged file open untitled.
//! - `deckcraft:save` (to the host): `{ name, saveAs, bytes }` (with the bytes as a transferred `ArrayBuffer` over `postMessage`) for
//!   every file delivered through `Files::save` or `Files::write`. The host stores it and reports failures
//!   itself. `saveAs` says whether the file becomes the presentation's file:
//!   - Save: `false`. It writes the opened file under its own name and format (a .pptx stays a
//!     .pptx), as the desktop app does. A name the parent never sent (an untitled presentation, an
//!     outline, a file sent without a name, a repaired copy of a damaged file, a file the user
//!     picked or dropped) is a new file: `true`, as for Save As, named `<title>.deckcraft` as
//!     Save suggests on the desktop.
//!   - Save As (File › Save As as .pptx or .deckcraft, Ctrl+Shift+S): `true`. The presentation is
//!     now that file; the next Save sends its name with `false`.
//!   - Export (PDF, pictures, outline, GIF, handouts, a Save As type that isn't a presentation)
//!     and Print: `false`. They are copies; the presentation's file stays the same.
//! - `deckcraft:dirty` whenever unsaved changes appear or go away, `deckcraft:failed` when the
//!   app couldn't start or refused a file of 2 GiB or larger.
//!
//! In host mode the app starts with an empty presentation instead of the sample, which gives way to
//! the first file the host sends; the host guards leaving the page, and `?author=` names the user
//! for comments.

use std::cell::RefCell;
use std::rc::Rc;

use craft::web_host::web::{FileData, Host, Message};
use deckcraft_ui_egui::SlideApp;
use deckcraft_ui_egui::collab::{HostSession, SESSION_MESSAGE};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

/// The app id in the host messages (`deckcraft:ready`).
const APP: &str = "deckcraft";

/// The largest file a host may send. File › Open on the desktop refuses anything over 2 GiB.
/// On wasm32 a `Vec` cannot hold 2 GiB (`isize::MAX` is one byte less), so a file of exactly
/// 2 GiB is refused too, before its bytes are copied.
const MAX_OPEN_BYTES: f64 = 2_147_483_648.0;

/// The longest user name taken from `?author=` (the preferences' own limit).
const MAX_AUTHOR_CHARS: usize = 256;

/// The embedding page's connection and files waiting for the app to open them.
#[derive(Clone)]
pub struct Bridge {
    host: Rc<Host>,
    /// Files the host sent (the name, if it sent one), waiting for the next frame.
    opened: Rc<RefCell<Vec<(Option<String>, Vec<u8>)>>>,
    /// The collaboration session the page sent (`deckcraft:session`), waiting for the next frame.
    session: Rc<RefCell<Option<HostSession>>>,
    /// Keeps the window's `message` listener alive for the page's lifetime.
    listener: Rc<RefCell<Option<Closure<dyn FnMut(web_sys::MessageEvent)>>>>,
}

impl Bridge {
    /// The bridge for this page, or `None` when DeckCraft isn't hosted: no `?host=parent` and no
    /// `data-host="page"` on the canvas, an unframed `?host=parent` page (it stays the normal app
    /// with downloads), or a parent on another origin.
    pub fn detect(canvas: &web_sys::HtmlCanvasElement) -> Option<Self> {
        Host::connect(APP, canvas).map(|host| Self { host: Rc::new(host), opened: Rc::default(), session: Rc::default(), listener: Rc::default() })
    }

    /// The session the page sent since the last call. The page answers the app's `session-state`
    /// with connection state and role after the transport reports one; before then the pane shows
    /// `Connecting` and the granted role.
    pub fn take_session(&self) -> Option<HostSession> {
        self.session.borrow_mut().take()
    }

    /// `?author=`: the host's name for the user signs new comments.
    pub fn set_author(app: &mut SlideApp, author: &str) {
        let author: String = author.trim().chars().take(MAX_AUTHOR_CHARS).collect();
        if !author.is_empty() {
            app.session.prefs.author = author;
        }
    }

    /// Tell the embedding page it can send files after the runner has started.
    pub fn post_ready(&self) {
        let _ = self.host.post_ready(env!("CARGO_PKG_VERSION"), false);
    }

    /// The app couldn't start (no WebGPU or WebGL2, for example): let the host say so.
    pub fn post_failed(&self, error: &str) {
        let _ = self.host.post_failed(error, None);
    }

    /// Opens the files the page sent since the last call.
    pub fn open_files(&self, app: &mut SlideApp) {
        let opened = std::mem::take(&mut *self.opened.borrow_mut());
        for (name, bytes) in opened {
            app.open_from_host(name.as_deref(), &bytes);
        }
    }

    /// After each frame: tell the host when unsaved changes appear or go away (the crate does not
    /// repeat a state it already reported).
    pub fn report_dirty(&self, app: &SlideApp) {
        self.host.post_dirty(app.session.documents().iter().any(|d| d.is_dirty()));
    }

    /// Hear `deckcraft:open` and queue the file for the next frame.
    pub fn listen(&self, ctx: egui::Context) {
        let opened = self.opened.clone();
        let host = self.host.clone();
        self.host.listen(move |message| {
            let Message::Open { name, data } = message else { return };
            if data.size() >= MAX_OPEN_BYTES {
                let label = name.as_deref().unwrap_or("a file");
                log::warn!("host file {label} is 2 GiB or larger; not opened");
                let _ = host.post_failed(&format!("{label} is 2 GiB or larger, which DeckCraft's web build cannot open"), None);
                return;
            }
            let FileData::Bytes(array) = data else {
                log::warn!("host file {} came as a File; DeckCraft reads bytes only; not opened", name.as_deref().unwrap_or("a file"));
                return;
            };
            opened.borrow_mut().push((name, array.to_vec()));
            ctx.request_repaint();
        });
    }

    /// Hear the cabinet's `deckcraft:session` message. The shared host crate parses the file
    /// messages only, so the session is read here from the same-origin parent's `message` events;
    /// a token in the url is refused by the typed parse, never logged.
    pub fn listen_for_session(&self, ctx: egui::Context) {
        let session = self.session.clone();
        let listener = Closure::wrap(Box::new(move |event: web_sys::MessageEvent| {
            let Some(parsed) = session_from_event(&event) else { return };
            *session.borrow_mut() = Some(parsed);
            ctx.request_repaint();
        }) as Box<dyn FnMut(web_sys::MessageEvent)>);
        if let Some(window) = web_sys::window() {
            let _ = window.add_event_listener_with_callback("message", listener.as_ref().unchecked_ref());
        }
        *self.listener.borrow_mut() = Some(listener);
    }
}

/// The session a same-origin parent's message carries, or `None` when it is another message.
fn session_from_event(event: &web_sys::MessageEvent) -> Option<HostSession> {
    let window = web_sys::window()?;
    let origin = window.location().origin().ok()?;
    if !event.origin().is_empty() && event.origin() != origin {
        return None;
    }
    let data = event.data();
    if let Some(text) = data.as_string() {
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        return HostSession::parse_message(&value)?.ok();
    }
    let key = |name: &str| wasm_bindgen::JsValue::from_str(name);
    let kind = js_sys::Reflect::get(&data, &key("type")).ok()?.as_string()?;
    if kind != SESSION_MESSAGE {
        return None;
    }
    let field = |name: &str| js_sys::Reflect::get(&data, &key(name)).ok().and_then(|value| value.as_string());
    let token = field("token")?;
    HostSession::from_parts(field("sessionId")?, field("wsUrl")?, token, &field("role")?, field("author"), field("name")).ok()
}
