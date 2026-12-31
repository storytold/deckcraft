//! Opening through the host's job queue keeps file reads and parsing off the UI thread.
//! Cancelling drops the attempt's key, so an abandoned result cannot open a document.

use crate::SlideApp;
use craft::platform::clock::monotonic_ms;
use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::dialog::BlockingOverlay;
use craft::ui::display::{Shade, Text};
#[cfg(not(target_arch = "wasm32"))]
use deckcraft_engine::cmd::file::LoadedFile;

/// A presentation whose read has not yet been adopted.
pub struct Opening {
    /// The path requested by the user.
    pub path: String,
    /// The shared monotonic time at which this attempt started, in milliseconds.
    pub started_ms: f64,
    /// The attempt's identity, independent of its path and queue priority.
    pub(crate) key: u64,
}

impl Opening {
    /// The file name shown in the window.
    pub fn name(&self) -> String {
        std::path::Path::new(&self.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| self.path.clone())
    }

    /// A pending opening with no submitted job, for input-routing tests.
    #[cfg(test)]
    pub(crate) fn for_test(path: &str) -> Self {
        Opening { path: path.to_string(), started_ms: 0.0, key: 0 }
    }
}

impl SlideApp {
    /// Open `path` through the host's queue while showing progress.
    /// The browser opens through its host bytes immediately.
    pub fn open_path_in_background(&mut self, path: &str) {
        self.request_path_open(path);
    }

    /// Request an open and report whether the presentation is ready to show in this pass.
    pub(crate) fn request_path_open(&mut self, path: &str) -> bool {
        let roots = deckcraft_engine::file_access::current();
        if roots.is_none() && self.show_exact_path_if_open(path) {
            return true;
        }
        if let Some(o) = &self.opening {
            let name = o.name();
            self.set_status_message(crate::i18n::Message::Fmt("Still opening {name}", vec![("name", name.to_string())]));
            return false;
        }
        #[cfg(target_arch = "wasm32")]
        match self.open_path(path) {
            Ok(()) => true,
            Err(e) => {
                self.notify(e);
                false
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.queue_open(path, roots);
            false
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn queue_open(&mut self, path: &str, roots: Option<std::sync::Arc<deckcraft_engine::file_access::AutomationRoots>>) {
        let snapshot = document_snapshot(&self.session);
        match self.opening_jobs.submit(path, &self.host, snapshot, roots) {
            Ok(key) => self.opening = Some(Opening { path: path.to_string(), started_ms: monotonic_ms(), key }),
            Err(error) => self.notify(error),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn opening_scope_is_active(&self, roots: &std::sync::Arc<deckcraft_engine::file_access::AutomationRoots>) -> bool {
        self.control.is_some() && self.control_roots.as_ref().is_some_and(|active| std::sync::Arc::ptr_eq(active, roots))
    }

    /// When the presentation at `path` is already open, bring it forward instead of reading the
    /// file again, as PowerPoint does: a second copy from disk would show none of the unsaved
    /// edits, which look lost (#2191). Returns whether it was open.
    pub(crate) fn show_if_open(&mut self, path: &str) -> bool {
        self.show_if_open_index(path).is_some_and(|i| {
            self.activate_open_document(i, path);
            true
        })
    }

    fn show_exact_path_if_open(&mut self, path: &str) -> bool {
        let Some(i) = self.session.documents().iter().position(|d| d.path.as_deref() == Some(path)) else { return false };
        self.activate_open_document(i, path);
        true
    }

    fn show_if_open_index(&self, path: &str) -> Option<usize> {
        let wanted = deckcraft_engine::io::same_file_key(path);
        self.session.documents().iter().position(|d| d.path.as_deref().is_some_and(|p| deckcraft_engine::io::same_file_key(p) == wanted))
    }

    fn activate_open_document(&mut self, i: usize, path: &str) {
        self.session.set_active(i);
        // Bring it forward out of the File view too: the view only closes itself when the
        // document count or active document changes, and reopening the active one changes
        // neither (#2661).
        self.close_backstage();
        let title = self.session.active().map(|d| d.title()).unwrap_or_default();
        self.note_recent(path);
        self.set_status_message(crate::i18n::Message::Fmt("{title} is already open", vec![("title", title.to_string())]));
    }

    /// Stop waiting for the file being opened; the presentation stays as it is.
    pub fn cancel_opening(&mut self) {
        if let Some(o) = self.opening.take() {
            #[cfg(not(target_arch = "wasm32"))]
            self.opening_jobs.queue.reprioritize(|key, priority| (*key != o.key).then_some(priority));
            self.set_status_message(crate::i18n::Message::Fmt("Stopped opening {name}", vec![("name", o.name().to_string())]));
        }
    }

    /// Consume this pass's completed reads; a second pass can receive only untaken results.
    pub(crate) fn poll_opening(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        while let Some(finished) = self.opening_jobs.queue.try_recv() {
            if self.opening.as_ref().is_none_or(|o| o.key != finished.key) {
                continue;
            }
            let Some(o) = self.opening.take() else { continue };
            let FinishedOpen { snapshot, roots, result } = finished.result;
            if roots.as_ref().is_some_and(|roots| !self.opening_scope_is_active(roots)) {
                self.set_status_message(crate::i18n::Message::Fmt(
                    "Stopped opening {name} because its authorized scope ended",
                    vec![("name", o.name().to_string())],
                ));
                continue;
            }
            if document_snapshot(&self.session) != snapshot {
                if matches!(&result, Ok(OpenResult::AlreadyOpen(uid, _)) if !self.session.documents().iter().any(|document| document.uid == *uid)) {
                    // The user closed the document whose activation this request was waiting for.
                    // Do not turn that completed activation into a fresh read and reopen.
                    continue;
                }
                // Re-read against the current document set while retaining the original scope.
                // The path may have changed since the first read, so do not reuse stale bytes.
                self.queue_open(&o.path, roots);
                // The user has been waiting since the first attempt, so the counter keeps running.
                if let Some(retry) = self.opening.as_mut() {
                    retry.started_ms = o.started_ms;
                }
                continue;
            }
            match result {
                Ok(OpenResult::AlreadyOpen(uid, existing_path)) => {
                    if let Some(i) = self.session.documents().iter().position(|d| d.uid == uid && d.path.as_deref() == Some(existing_path.as_str())) {
                        self.activate_open_document(i, &o.path);
                    }
                }
                Ok(OpenResult::Loaded(f)) => {
                    // Adoption belongs to the command path so it remains journaled and guarded.
                    let token = self.session.stage_loaded(f);
                    match self.session.execute("file.adopt", &serde_json::json!({"path": o.path, "token": token})) {
                        Ok(_) => self.note_recent(&o.path),
                        Err(e) => self.notify(e.to_string()),
                    }
                }
                Err(e) => self.notify(e),
            }
        }
    }

    /// Show progress while opening; the overlay handles this pass's Cancel and Escape input.
    pub(crate) fn opening_ui(&mut self, ui: &mut egui::Ui) {
        let Some(o) = &self.opening else { return };
        let name = o.name();
        let secs = ((monotonic_ms() - o.started_ms) / 1000.0).max(0.0);
        let mut open = true;
        // The window behind dims, as production's, so it reads as blocked while the file opens.
        let shown = BlockingOverlay::new(tl!("Opening presentation"))
            .scrim(true)
            .opened(Bind::bound(&mut open))
            .message(crate::i18n::fmt(tl!("Opening {name}…"), &[("name", name.as_str())]))
            .cancel(tl!("Cancel"))
            .show(ui, |ui, _| {
                Text::new(crate::i18n::fmt(tl!("Reading the file: {seconds} s"), &[("seconds", &format!("{secs:.0}"))])).shade(Shade::Muted).show(ui);
            });
        // BlockingOverlay::cancel emits Requested for its button and Escape for the key.
        if shown.output.closed.is_some() {
            self.cancel_opening();
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
}

/// The native open queue and its monotonic attempt-key allocator.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct OpeningJobs {
    queue: craft::host::queue::JobQueue<u64, FinishedOpen>,
    next_key: u64,
}

#[cfg(not(target_arch = "wasm32"))]
enum OpenResult {
    AlreadyOpen(u64, String),
    Loaded(LoadedFile),
}

#[cfg(not(target_arch = "wasm32"))]
struct FinishedOpen {
    snapshot: Vec<(u64, Option<String>)>,
    roots: Option<std::sync::Arc<deckcraft_engine::file_access::AutomationRoots>>,
    result: Result<OpenResult, String>,
}

#[cfg(not(target_arch = "wasm32"))]
fn document_snapshot(session: &deckcraft_engine::Session) -> Vec<(u64, Option<String>)> {
    session.documents().iter().map(|d| (d.uid, d.path.clone())).collect()
}

#[cfg(not(target_arch = "wasm32"))]
impl OpeningJobs {
    /// Build the queue with the installed host's jobs and its window's repaint wake.
    pub(crate) fn new(jobs: std::sync::Arc<dyn craft::host::Jobs>, wake: craft::host::Wake) -> Self {
        Self { queue: craft::host::queue::JobQueue::new(jobs, wake, Default::default()), next_key: 0 }
    }

    fn submit(
        &mut self,
        path: &str,
        host: &craft::host::Host,
        snapshot: Vec<(u64, Option<String>)>,
        roots: Option<std::sync::Arc<deckcraft_engine::file_access::AutomationRoots>>,
    ) -> Result<u64, String> {
        let key = self.next_key.checked_add(1).ok_or_else(|| tl!("The opening attempt limit was reached").to_owned())?;
        self.next_key = key;
        let path = path.to_owned();
        let host = host.clone();
        self.queue.submit(key, craft::host::queue::Priority::VISIBLE, move |_| {
            let result = deckcraft_engine::file_access::confine(roots.as_ref(), || {
                deckcraft_engine::file_access::check_read(&path)?;
                let wanted = deckcraft_engine::io::same_file_key(&path);
                if let Some((uid, Some(existing))) = snapshot.iter().find(|(_, existing)| {
                    existing.as_deref().is_some_and(|existing| {
                        deckcraft_engine::file_access::check_read(existing).is_ok() && deckcraft_engine::io::same_file_key(existing) == wanted
                    })
                }) {
                    return Ok(OpenResult::AlreadyOpen(*uid, existing.clone()));
                }
                deckcraft_engine::cmd::file::read_presentation_file_with(
                    &path,
                    |path| host.files().read_metadata(std::path::Path::new(path)).map_err(|error| error.to_string()),
                    |path| host.files().read(std::path::Path::new(path)).map_err(|error| error.to_string()),
                )
                .map(OpenResult::Loaded)
                .map_err(|error| error.to_string())
            });
            FinishedOpen { snapshot, roots, result }
        });
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::test_harness::{harness, harness_with};
    use craft::host::queue::{JobQueue, QueueOptions};
    use craft::host::{Files as _, ScriptedFiles};
    use deckcraft_engine::Session;
    use egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT as _, Queryable};
    use std::sync::Arc;

    fn scripted(session: Session, files: Arc<ScriptedFiles>) -> egui_kittest::Harness<'static, SlideApp> {
        harness_with(
            session,
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.host = platform.host.with_files(files),
        )
    }

    fn inline_jobs(h: &mut egui_kittest::Harness<'static, SlideApp>) {
        let ctx = h.ctx.clone();
        let queue = JobQueue::new(
            h.state().host.jobs_shared().clone(),
            craft::host::Wake::new(move || ctx.request_repaint()),
            QueueOptions { lanes: 0, ..Default::default() },
        );
        h.state_mut().opening_jobs = OpeningJobs { queue, next_key: 0 };
    }

    fn bind_control_roots(
        h: &mut egui_kittest::Harness<'static, SlideApp>,
        roots: Arc<deckcraft_engine::file_access::AutomationRoots>,
    ) -> std::sync::mpsc::Sender<craft::automation::control::ControlRequest> {
        let (sender, receiver) = std::sync::mpsc::channel();
        h.state_mut().control = Some(craft::automation::control::ControlChannel::new(receiver));
        h.state_mut().control_roots = Some(roots);
        sender
    }

    fn finish(h: &mut egui_kittest::Harness<'static, SlideApp>) {
        h.state().opening_jobs.queue.run_inline(usize::MAX);
        h.run_steps(1);
    }

    fn recent_row<'a>(h: &'a egui_kittest::Harness<'_, SlideApp>, name: &'a str) -> egui_kittest::Node<'a> {
        h.get_by_role_and_label(Role::Group, "File view")
            .query_all_by_label_contains(name)
            .find(|node| matches!(node.accesskit_node().role(), Role::ListItem | Role::ListBoxOption))
            .expect("recent file row")
    }

    #[test]
    fn opens_in_the_background_and_adds_the_document() {
        let slides = 3;
        let (path, bytes) = saved_as("ok.deckcraft", slides);
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::new(), files);
        inline_jobs(&mut h);
        let before = h.state().session.documents().len();
        let before_adopts = h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count();
        h.state_mut().open_path_in_background(&path);
        assert!(h.state().opening.is_some());
        h.ctx.on_begin_pass(
            "opening result replay",
            Arc::new(|ui| {
                if ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("exercise opening across two passes");
                }
            }),
        );
        finish(&mut h);
        assert_eq!(h.state().session.documents().len(), before + 1);
        assert_eq!(h.state().session.active().unwrap().doc.slides.len(), slides);
        assert_eq!(h.state().ui.recent.first(), Some(&path));
        assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count(), before_adopts + 1);
    }

    /// #2191: opening the file that is already open shows it, unsaved edits and all, instead of
    /// a fresh copy from disk.
    #[test]
    fn opening_an_open_file_shows_it_with_its_edits() {
        let (path, bytes) = saved_as("reopen.deckcraft", 2);
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::new(), files);
        inline_jobs(&mut h);
        h.state_mut().open_path_in_background(&path);
        finish(&mut h);
        h.state_mut().run("slide.new", serde_json::json!({})).unwrap();
        h.state_mut().run("file.new", serde_json::json!({})).unwrap();
        assert_eq!(h.state().session.active_index(), Some(1));
        h.state_mut().open_path_in_background(&path);
        assert!(h.state().opening.is_none(), "nothing is read from disk");
        assert_eq!(h.state().session.documents().len(), 2, "no second copy");
        assert_eq!(h.state().session.active_index(), Some(0), "the open copy comes forward");
        let st = h.state().session.active().unwrap();
        assert!(st.is_dirty());
        assert_eq!(st.doc.slides.len(), 3, "with its unsaved slide");
        assert!(h.state().fresh_status().is_some_and(|m| m.ends_with("is already open")));
        // The synchronous path does the same.
        h.state_mut().session.set_active(1);
        h.state_mut().open_path(&path).unwrap();
        assert_eq!((h.state().session.documents().len(), h.state().session.active_index()), (2, Some(0)));
    }

    /// #2661: choosing the already-active presentation (as Recent does) while the File view
    /// is up brings it forward: the File view closes even though neither the document count
    /// nor the active document changed.
    #[test]
    fn reopening_the_active_presentation_closes_the_file_view() {
        let (path, bytes) = saved_as("reopen-active.deckcraft", 2);
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::new(), files);
        inline_jobs(&mut h);
        h.state_mut().open_path_in_background(&path);
        finish(&mut h);
        let before = h.state().session.documents().len();
        h.state_mut().run("app.home", serde_json::json!({})).unwrap();
        h.run_steps(2);
        assert!(h.state().backstage_open());
        h.state_mut().open_path_in_background(&path);
        h.run_steps(2);
        assert!(!h.state().backstage_open(), "the already-open presentation comes forward out of the File view");
        assert_eq!(h.state().session.documents().len(), before);
        assert!(h.state().fresh_status().is_some_and(|m| m.ends_with("is already open")));
    }

    #[test]
    fn failed_recent_open_keeps_home_visible() {
        use crate::backstage::Page;

        let missing = "/deckcraft-tests/2865/unavailable.deckcraft";
        let (other, bytes) = saved_as("other.deckcraft", 2);
        let mut h = scripted(Session::with_new(), Arc::new(ScriptedFiles::new().with_file(&other, bytes)));
        inline_jobs(&mut h);
        let before = h.state().docs_key();
        h.state_mut().ui.recent = vec![missing.to_owned(), other.clone()];
        h.state_mut().open_backstage(Page::Home);
        h.run_steps(3);
        recent_row(&h, "unavailable.deckcraft").click();
        h.run_steps(3);
        assert_eq!(h.state().opening.as_ref().map(|o| o.path.as_str()), Some(missing));
        let while_pending = h.state().backstage_open();
        h.state_mut().open_path_in_background(&other);
        assert_eq!(h.state().opening.as_ref().map(|o| o.path.as_str()), Some(missing), "another request leaves the pending file in place");
        finish(&mut h);
        h.run_steps(2);
        assert_eq!(h.state().docs_key(), before);
        assert!(h.state().opening.is_none());
        assert!(
            craft::ui::runtime::toast::snapshot(&h.ctx).iter().any(|(_, card)| card
                .toast
                .title
                .as_ref()
                .is_some_and(|title| title.as_str().contains("unavailable.deckcraft")))
        );
        let after_error = h.query_by_role_and_label(Role::Group, "File view").is_some();
        assert_eq!((while_pending, after_error), (true, true), "Home stays visible during the read and after the error");
    }

    #[test]
    fn cancelled_recent_open_keeps_the_open_page() {
        use crate::backstage::Page;

        let (path, bytes) = saved_as("cancel-recent.deckcraft", 2);
        let mut h = scripted(Session::with_new(), Arc::new(ScriptedFiles::new().with_file(&path, bytes)));
        inline_jobs(&mut h);
        let before = h.state().docs_key();
        h.state_mut().ui.recent = vec![path.clone()];
        h.state_mut().open_backstage(Page::Open);
        h.run_steps(3);
        recent_row(&h, "cancel-recent.deckcraft").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().opening.as_ref().map(|o| o.path.as_str()), Some(path.as_str()));
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        finish(&mut h);
        assert!(h.state().opening.is_none());
        assert_eq!(h.state().docs_key(), before);
        assert_eq!(h.state().backstage.as_ref().map(|b| b.page), Some(Page::Open), "Cancel returns to the same File page");
    }

    #[test]
    fn cancel_drops_the_result() {
        let (path, bytes) = saved_as("cancel.deckcraft", 2);
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::with_new(), files);
        inline_jobs(&mut h);
        let before = h.state().session.documents().len();
        let uid = h.state().session.active().unwrap().uid;
        h.state_mut().open_path_in_background(&path);
        let first_key = h.state().opening.as_ref().unwrap().key;
        let name = h.state().opening.as_ref().unwrap().name();
        h.state_mut().open_path_in_background(&path);
        let waiting = h.state().fresh_status().unwrap().to_owned();
        h.state().opening_jobs.queue.run_inline(1);
        h.state_mut().cancel_opening();
        h.run_steps(1);
        assert!(h.state().opening.is_none());
        assert_eq!(h.state().session.documents().len(), before);
        assert_eq!(h.state().session.active().unwrap().uid, uid);
        let stopped = h.state().fresh_status().unwrap();
        assert_ne!(stopped, waiting);
        assert!(stopped.contains(&name));
        h.state_mut().open_path_in_background(&path);
        assert!(h.state().opening.as_ref().unwrap().key > first_key);
        finish(&mut h);
        assert_eq!(h.state().session.documents().len(), before + 1);
    }

    #[test]
    fn errors_are_shown_and_a_second_open_waits() {
        let mut h = harness(Session::new(), crate::Services::default());
        inline_jobs(&mut h);
        let first = "missing.pptx";
        let second = "other.pptx";
        h.state_mut().open_path_in_background(first);
        let key = h.state().opening.as_ref().unwrap().key;
        h.state_mut().open_path_in_background(second);
        assert_eq!(h.state().opening.as_ref().unwrap().key, key);
        let waiting = h.state().fresh_status().unwrap();
        assert!(waiting.contains(first));
        assert!(!waiting.contains(second));
        finish(&mut h);
        assert!(h.state().session.documents().is_empty());
        assert!(h.state().opening.is_none());
        assert!(craft::ui::runtime::toast::snapshot(&h.ctx).iter().any(|(_, card)| {
            card.toast.message.as_str().contains(first) || card.toast.title.as_ref().is_some_and(|title| title.as_str().contains(first))
        }));
    }

    /// Encoded host bytes of a deck; the file extension selects its format.
    fn saved_as(file: &str, slides: usize) -> (String, Vec<u8>) {
        let mut s = Session::with_new();
        for _ in 1..slides {
            s.execute("slide.new", &serde_json::json!({})).unwrap();
        }
        let path = std::env::temp_dir().join(format!("deckcraft-opening-{}", std::process::id())).join(file);
        let format = path.extension().unwrap().to_string_lossy().to_ascii_lowercase();
        let bytes = deckcraft_engine::cmd::file::save_bytes(&s.active().unwrap().doc, &format).unwrap();
        (path.to_string_lossy().into_owned(), bytes)
    }

    /// #862: a PowerPoint Show handed over by the system (command line, double-click) starts its
    /// slide show at once, full screen and from the first slide; so does a 97-2003 `.pps`. The
    /// `.pps` is a real 97-2003 file (built by `crates/ppt`'s tests), not a `.pptx` under that name.
    #[test]
    fn a_ppsx_from_the_system_starts_the_show() {
        let legacy = ("Old talk.pps".to_owned(), include_bytes!("../../ppt/tests/fixtures/old-talk.pps").to_vec());
        for (path, bytes) in [saved_as("Talk.PPSX", 3), legacy] {
            let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
            let mut h = scripted(Session::new(), files);
            assert!(h.state_mut().open_from_system(std::slice::from_ref(&path)).is_empty());
            assert_eq!(h.state().session.documents().len(), 1);
            let show = h.state().show.as_ref().expect("the slide show started");
            assert_eq!(show.state.slide, 0);
            assert!(!show.reading, "full screen, not Reading View");
        }
    }

    /// #862: a `.pptx` from the system opens for editing, and so does a `.ppsx` followed by a
    /// `.pptx`: the show would otherwise play the deck opened last.
    #[test]
    fn a_pptx_from_the_system_opens_for_editing() {
        let (pptx, pptx_bytes) = saved_as("edit.pptx", 3);
        let (ppsx, ppsx_bytes) = saved_as("first.ppsx", 2);
        let files = Arc::new(ScriptedFiles::new().with_file(&pptx, pptx_bytes).with_file(&ppsx, ppsx_bytes));
        let mut h = scripted(Session::new(), files);
        assert!(h.state_mut().open_from_system(std::slice::from_ref(&pptx)).is_empty());
        assert!(h.state().show.is_none());
        assert!(h.state_mut().open_from_system(&[ppsx.clone(), pptx.clone()]).is_empty());
        // The .pptx is already open, so it comes forward instead of opening twice (#2191).
        assert_eq!(h.state().session.documents().len(), 2);
        assert!(h.state().session.active().is_some_and(|d| d.path.as_deref() == Some(pptx.as_str())));
        assert!(h.state().show.is_none(), "the last file is a .pptx");
    }

    /// A file the system hands over that cannot be opened says why on the status line, whichever way it arrived.
    #[test]
    fn a_failed_open_from_the_system_posts_its_error() {
        let mut h = scripted(Session::new(), Arc::new(ScriptedFiles::new()));
        let failed = h.state_mut().open_from_system(&["/nonexistent/missing.pptx".to_owned()]);
        assert_eq!(failed.len(), 1);
        assert_eq!(h.state().fresh_status(), Some(failed[0].1.as_str()));
    }

    /// #862: File › Open opens a `.ppsx` for editing, as PowerPoint does.
    #[test]
    fn file_open_opens_a_ppsx_for_editing() {
        let (path, bytes) = saved_as("open.ppsx", 2);
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::new(), files);
        inline_jobs(&mut h);
        h.state_mut().open_path_in_background(&path);
        finish(&mut h);
        assert_eq!(h.state().session.active().unwrap().doc.slides.len(), 2);
        assert!(h.state().show.is_none());
        assert_eq!(h.state().ui.view, crate::ViewMode::Normal);
    }

    /// #862: Esc, or a click past the end screen, ends the `.ppsx` show and leaves the deck open in
    /// the editor (PowerPoint closes it instead).
    #[test]
    fn leaving_the_ppsx_show_keeps_the_deck_open() {
        let (path, bytes) = saved_as("leave.ppsx", 2);
        for leave in [egui::Key::Escape, egui::Key::ArrowRight] {
            let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes.clone()));
            let mut harness = scripted(Session::new(), files);
            assert!(harness.state_mut().open_from_system(std::slice::from_ref(&path)).is_empty());
            harness.run_steps(3);
            assert!(harness.state().show.is_some(), "the show is running");
            if leave == egui::Key::ArrowRight {
                for _ in 0..2 {
                    harness.key_press(egui::Key::ArrowRight);
                    harness.run_steps(2);
                }
                assert!(harness.state().show.as_ref().is_some_and(|s| s.ended), "the end screen");
            }
            harness.key_press(leave);
            harness.run_steps(2);
            assert!(harness.state().show.is_none(), "{leave:?} ends the show");
            assert_eq!(harness.state().session.documents().len(), 1, "{leave:?}: the deck stays open");
            assert_eq!(harness.state().ui.view, crate::ViewMode::Normal);
        }
    }

    /// A read result is retried against the current document set and reads the current path again.
    #[test]
    fn queued_open_does_not_adopt_after_document_snapshot_drift() {
        let (path, bytes) = saved_as("snapshot-drift.deckcraft", 2);
        let root = std::path::PathBuf::from(&path).parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&root).unwrap();
        let roots = deckcraft_engine::file_access::AutomationRoots::new(&[root], &[]).unwrap().unwrap();
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::new(), files.clone());
        inline_jobs(&mut h);
        let _control_sender = bind_control_roots(&mut h, roots.clone());
        let before_adopts = h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count();
        deckcraft_engine::file_access::confine(Some(&roots), || h.state_mut().open_path_in_background(&path));
        let started_ms = h.state().opening.as_ref().unwrap().started_ms;
        h.state_mut().run("file.new", serde_json::json!({})).unwrap();
        let before_finish = h.state().session.documents().len();
        h.state().opening_jobs.queue.run_inline(usize::MAX);
        // The retry must read the current valid bytes rather than reusing the earlier parse.
        let (_, refreshed_bytes) = saved_as("refreshed-snapshot-drift.deckcraft", 4);
        files.write(std::path::Path::new(&path), &refreshed_bytes, craft::host::WriteIntent::Save).unwrap();
        h.run_steps(1);
        assert_eq!(h.state().session.documents().len(), before_finish);
        assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count(), before_adopts);
        assert!(h.state().opening.is_some(), "the same request was queued against the current snapshot");
        assert_eq!(h.state().opening.as_ref().unwrap().started_ms, started_ms, "the elapsed-time counter is not restarted");
        finish(&mut h);
        assert_eq!(h.state().session.documents().len(), before_finish + 1);
        assert_eq!(h.state().session.active().unwrap().doc.slides.len(), 4, "the retry uses the refreshed bytes");
    }

    /// A stale retry retains a deny-all read scope instead of reacquiring ambient access.
    #[test]
    fn queued_retry_preserves_empty_read_roots() {
        let (path, bytes) = saved_as("restricted-snapshot-drift.deckcraft", 2);
        let roots = deckcraft_engine::file_access::AutomationRoots::none();
        let mut h = scripted(Session::new(), Arc::new(ScriptedFiles::new().with_file(&path, bytes)));
        inline_jobs(&mut h);
        let _control_sender = bind_control_roots(&mut h, roots.clone());
        let before_docs = h.state().session.documents().len();
        let before_adopts = h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count();
        deckcraft_engine::file_access::confine(Some(&roots), || h.state_mut().open_path_in_background(&path));
        h.state_mut().run("file.new", serde_json::json!({})).unwrap();
        finish(&mut h);
        assert!(h.state().opening.is_some(), "snapshot drift queues a retry");
        assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count(), before_adopts);
        finish(&mut h);
        assert!(h.state().opening.is_none());
        assert_eq!(h.state().session.documents().len(), before_docs + 1);
        assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count(), before_adopts);
        assert!(craft::ui::runtime::toast::snapshot(&h.ctx).iter().any(|(_, card)| {
            card.toast.message.as_str().contains("read authority is absent")
                || card.toast.title.as_ref().is_some_and(|title| title.as_str().contains("read authority is absent"))
        }));
    }

    /// Alias identity is resolved by the queued job and preserves the dirty open document.
    #[test]
    fn queued_alias_reuses_the_open_document_without_adoption() {
        let (path, bytes) = saved_as("alias.deckcraft", 2);
        let original = std::path::PathBuf::from(&path);
        let parent = original.parent().unwrap();
        let subdirectory = parent.join("alias-subdirectory");
        let alias = subdirectory.join("..").join("alias.deckcraft");
        let resolved_alias = parent.join("alias.deckcraft");
        let _ = std::fs::remove_file(&resolved_alias);
        std::fs::create_dir_all(&subdirectory).unwrap();
        std::fs::write(&original, &bytes).unwrap();
        let alias = alias.to_string_lossy().into_owned();
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes));
        let mut h = scripted(Session::new(), files);
        inline_jobs(&mut h);
        h.state_mut().open_path_in_background(&path);
        finish(&mut h);
        h.state_mut().run("slide.new", serde_json::json!({})).unwrap();
        let uid = h.state().session.active().unwrap().uid;
        h.state_mut().run("file.new", serde_json::json!({})).unwrap();
        let other_uid = h.state().session.active().unwrap().uid;
        assert_ne!(uid, other_uid);
        let before_adopts = h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count();
        h.state_mut().open_path_in_background(&alias);
        assert_eq!(h.state().session.active().unwrap().uid, other_uid, "identity is not resolved synchronously");
        h.state().opening_jobs.queue.run_inline(1);
        h.run_steps(1);
        assert_eq!(h.state().session.documents().len(), 2);
        assert_eq!(h.state().session.active().unwrap().uid, uid);
        assert!(h.state().session.active().unwrap().is_dirty());
        assert!(h.state().fresh_status().is_some_and(|status| status.ends_with("is already open")));
        assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count(), before_adopts);
        let _ = std::fs::remove_file(resolved_alias);
        let _ = std::fs::remove_file(original);
    }

    /// Closing a matched non-active document wins over a queued request to activate it.
    #[test]
    fn queued_already_open_activation_does_not_reopen_a_closed_document() {
        let (path, bytes) = saved_as("closed-before-activation.deckcraft", 2);
        let original = std::path::PathBuf::from(&path);
        let parent = original.parent().unwrap();
        let subdirectory = parent.join("closed-activation-alias");
        let alias = subdirectory.join("..").join("closed-before-activation.deckcraft");
        std::fs::create_dir_all(&subdirectory).unwrap();
        std::fs::write(&original, &bytes).unwrap();
        let alias = alias.to_string_lossy().into_owned();
        let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes.clone()).with_file(&alias, bytes));
        let mut h = scripted(Session::new(), files);
        inline_jobs(&mut h);
        h.state_mut().open_path_in_background(&path);
        finish(&mut h);
        let opened_uid = h.state().session.active().unwrap().uid;
        h.state_mut().run("file.new", serde_json::json!({})).unwrap();
        let other_uid = h.state().session.active().unwrap().uid;
        assert_ne!(opened_uid, other_uid);
        let before_adopts = h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count();

        h.state_mut().open_path_in_background(&alias);
        h.state().opening_jobs.queue.run_inline(1);
        let opened_index = h.state().session.documents().iter().position(|document| document.uid == opened_uid).unwrap();
        h.state_mut().session.close_document(opened_index);
        h.run_steps(1);
        assert!(h.state().opening.is_none(), "a closed already-open result does not schedule a fresh read");
        h.run_steps(1);

        assert_eq!(h.state().session.documents().len(), 1);
        assert_eq!(h.state().session.active().unwrap().uid, other_uid);
        assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "file.adopt").count(), before_adopts);
        assert!(h.state().opening.is_none());
        let _ = std::fs::remove_file(original);
    }
}
