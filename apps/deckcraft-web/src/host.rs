//! The host bridge, for pages that embed DeckCraft and keep its files (a Nextcloud app, a personal
//! file server). The messages and the two transports are `craft::web_host`'s
//! (storytold/craft-libs), the same contract as the other Craft apps' bridges, with the
//! `deckcraft:` prefix. This module is DeckCraft's part of it.
//!
//! - `?host=parent` (an `<iframe>`) talks to the same-origin parent over `postMessage`;
//!   `data-host="page"` on the canvas (the page's own document, no iframe) uses DOM
//!   `CustomEvent`s on the canvas instead. `?host=parent` wins when both are present. With no
//!   parent, or a parent on another origin, there is no bridge: the normal app with downloads.
//!   `?host_origin=` (a cross-origin parent the page names) is not supported at the craft-libs
//!   revision this build pins: it is ignored, with a warning, and saves download.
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
//! - A `.deckcraft` save also carries an `id`. Its presentation is marked saved only when the host
//!   answers `deckcraft:saved { id }` in time, and only as it was when posted: edits made since
//!   stay unsaved. With no answer within 30 s the bridge posts `deckcraft:failed { id, error }` and
//!   the presentation stays unsaved. The other formats carry no `id`: they are done once posted.
//! - `deckcraft:dirty` whenever unsaved changes appear or go away (in any open presentation),
//!   `deckcraft:failed` when the app couldn't start or refused a file of 2 GiB or larger.
//!
//! In host mode the app starts with an empty presentation instead of the sample, which gives way to
//! the first file the host sends; the host guards leaving the page, and `?author=` names the user
//! for comments.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::web_host::web::{FileData, Host, Message};
use deckcraft_engine::cmd::file::presentation_save_format;
use deckcraft_engine::model::Presentation;
use deckcraft_ui_egui::SlideApp;

use crate::save_acks::{SaveAcks, bytes_hash};

/// The app id in the host messages (`deckcraft:ready`).
const APP: &str = "deckcraft";

/// The largest file a host may send. File › Open on the desktop refuses anything over 2 GiB.
/// On wasm32 a `Vec` cannot hold 2 GiB (`isize::MAX` is one byte less), so a file of exactly
/// 2 GiB is refused too, before its bytes are copied.
const MAX_OPEN_BYTES: f64 = 2_147_483_648.0;

/// The longest user name taken from `?author=` (the preferences' own limit).
const MAX_AUTHOR_CHARS: usize = 256;

/// What a confirmed `.deckcraft` save applies to: the presentation's document and the snapshot
/// posted (its bytes were the posted ones).
type Confirmation = (u64, Arc<Presentation>);

/// A `.deckcraft` save posted to the page and waiting for its presentation to be found.
struct Posted {
    id: u64,
    hash: u64,
}

thread_local! {
    /// The bridge [`Bridge::detect`] connected, for [`page_save`]: the file service takes its page
    /// callback as `Send + Sync`, which a bridge (it holds `Rc`s) is not.
    static CONNECTED: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}

/// The page that keeps DeckCraft's files: the connection, files waiting for the app to open, and
/// the `.deckcraft` saves waiting for the page's confirmation.
#[derive(Clone)]
pub struct Bridge {
    host: Rc<Host>,
    /// Files the host sent (the name, if it sent one), waiting for the next frame.
    opened: Rc<RefCell<Vec<(Option<String>, Vec<u8>)>>>,
    /// `.deckcraft` saves posted since the last frame.
    posted: Rc<RefCell<Vec<Posted>>>,
    /// `.deckcraft` saves waiting for `deckcraft:saved`, with what each confirmation applies to.
    acks: Rc<RefCell<SaveAcks<Confirmation>>>,
    /// Save ids the host confirmed in time, waiting for the next frame.
    confirmed: Rc<RefCell<Vec<u64>>>,
    /// The app's context, to wake the app when a save is posted or confirmed.
    repaint: Rc<RefCell<Option<egui::Context>>>,
}

impl Bridge {
    /// The bridge for this page, or `None` when DeckCraft isn't hosted: no `?host=parent` and no
    /// `data-host="page"` on `element` (the canvas, or the document's root when there is no canvas),
    /// an unframed `?host=parent` page (it stays the normal app with downloads), or a parent on
    /// another origin.
    pub fn detect(element: &web_sys::Element) -> Option<Self> {
        let bridge = Self {
            host: Rc::new(Host::connect(APP, element)?),
            opened: Rc::default(),
            posted: Rc::default(),
            acks: Rc::default(),
            confirmed: Rc::default(),
            repaint: Rc::default(),
        };
        CONNECTED.with(|connected| *connected.borrow_mut() = Some(bridge.clone()));
        Some(bridge)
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

    /// Posts a file the app would download to the page. A `.deckcraft` presentation waits for the
    /// page's confirmation (see [`Bridge::sync_saves`]); the other formats are done once posted.
    fn save(&self, name: &str, bytes: &[u8], save_as: bool) -> Result<(), String> {
        if presentation_save_format(name) != Some("deckcraft") {
            return self.host.post_save(name, bytes, None, save_as);
        }
        let id = self.acks.borrow_mut().posted(name, js_sys::Date::now());
        if let Err(error) = self.host.post_save(name, bytes, Some(&id.to_string()), save_as) {
            self.acks.borrow_mut().forget(id);
            return Err(error);
        }
        self.posted.borrow_mut().push(Posted { id, hash: bytes_hash(bytes) });
        self.wake();
        Ok(())
    }

    /// Once a frame, before the app's logic: find the presentation each `.deckcraft` save posted
    /// since the last frame holds (its bytes are the posted ones), mark the presentations the host
    /// confirmed in time, fail the saves it didn't confirm by their deadline, and open what it sent.
    pub fn sync_saves(&self, app: &mut SlideApp, ctx: &egui::Context) {
        for save in std::mem::take(&mut *self.posted.borrow_mut()) {
            // An edit after the save changes the bytes, so the save matches nothing and confirms
            // nothing: the presentation stays unsaved.
            let found = app
                .session
                .documents()
                .iter()
                .find(|doc| deckcraft_engine::cmd::file::save_bytes(&doc.doc, "deckcraft").is_ok_and(|bytes| bytes_hash(&bytes) == save.hash));
            if let Some(doc) = found {
                self.acks.borrow_mut().attach(save.id, (doc.uid, doc.doc.clone()));
            }
        }
        // Confirmations before expiry: one that arrived in time still applies in this frame.
        for id in std::mem::take(&mut *self.confirmed.borrow_mut()) {
            if let Some(Some((uid, snapshot))) = self.acks.borrow_mut().confirm(id) {
                app.session.confirm_saved(uid, snapshot, id);
            }
        }
        let expired = self.acks.borrow_mut().expire(js_sys::Date::now());
        for (id, name) in expired {
            let error = format!("{name}: the host page didn't confirm the save");
            if let Err(e) = self.host.post_failed(&error, Some(&id.to_string())) {
                log::error!("couldn't report the unconfirmed save of {name}: {e}");
            }
        }
        if self.acks.borrow().waiting() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    /// After each frame: tell the host when unsaved changes appear or go away (the crate does not
    /// repeat a state it already reported). Any open presentation counts, not only the active one.
    pub fn report_dirty(&self, app: &SlideApp) {
        self.host.post_dirty(app.session.documents().iter().any(|d| d.is_dirty()));
    }

    fn wake(&self) {
        if let Some(ctx) = self.repaint.borrow().as_ref() {
            ctx.request_repaint();
        }
    }

    /// Hear `deckcraft:open` and `deckcraft:saved` and queue them for the next frame.
    pub fn listen(&self, ctx: egui::Context) {
        *self.repaint.borrow_mut() = Some(ctx.clone());
        let opened = self.opened.clone();
        let host = self.host.clone();
        let acks = self.acks.clone();
        let confirmed = self.confirmed.clone();
        self.host.listen(move |message| {
            let (name, data) = match message {
                Message::Open { name, data } => (name, data),
                Message::Saved { id } => {
                    // Judged on arrival: a confirmation after the deadline is left for the timeout.
                    if let Ok(id) = id.parse::<u64>()
                        && acks.borrow().counts(id, js_sys::Date::now())
                    {
                        confirmed.borrow_mut().push(id);
                    }
                    ctx.request_repaint();
                    return;
                }
                _ => return,
            };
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
}

/// The embedding page's save for the file service: `None` when no page hosts the app, so the save
/// downloads as it would without one.
pub fn page_save(name: &str, bytes: &[u8], save_as: bool) -> Option<Result<(), String>> {
    let bridge = CONNECTED.with(|connected| connected.borrow().clone())?;
    Some(bridge.save(name, bytes, save_as))
}
