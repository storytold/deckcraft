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
        if let Some(o) = &self.opening {
            let name = o.name();
            self.set_status(format!("Still opening {name}"));
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Err(e) = self.open_path(path) {
                self.notify(e);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        match self.opening_jobs.submit(path, &self.host) {
            Ok(key) => {
                self.opening = Some(Opening { path: path.to_string(), started_ms: monotonic_ms(), key });
            }
            Err(error) => self.notify(error),
        }
    }

    /// Stop waiting for the file being opened; the presentation stays as it is.
    pub fn cancel_opening(&mut self) {
        if let Some(o) = self.opening.take() {
            #[cfg(not(target_arch = "wasm32"))]
            self.opening_jobs.queue.reprioritize(|key, priority| (*key != o.key).then_some(priority));
            self.set_status(format!("Stopped opening {}", o.name()));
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
            match finished.result {
                Ok(f) => {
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
        let shown = BlockingOverlay::new("Opening presentation")
            .opened(Bind::bound(&mut open))
            .message(format!("Opening {name}…"))
            .cancel("Cancel")
            .show(ui, |ui, _| {
                Text::new(format!("Reading the file: {secs:.0} s")).shade(Shade::Muted).show(ui);
            });
<<<<<<< HEAD
        // BlockingOverlay::cancel emits Requested for its button and Escape for the key.
        if shown.output.closed.is_some() {
=======
            ui.add_space(6.0);
            ui.weak(format!("Reading the file: {secs:.0} s"));
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || crate::framework::take_window_cancel(ctx) {
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
            self.cancel_opening();
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
}

/// The native open queue and its monotonic attempt-key allocator.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct OpeningJobs {
    queue: craft::host::queue::JobQueue<u64, Result<LoadedFile, String>>,
    next_key: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl OpeningJobs {
    /// Build the queue with the installed host's jobs and its window's repaint wake.
    pub(crate) fn new(jobs: std::sync::Arc<dyn craft::host::Jobs>, wake: craft::host::Wake) -> Self {
        Self { queue: craft::host::queue::JobQueue::new(jobs, wake, Default::default()), next_key: 0 }
    }

    fn submit(&mut self, path: &str, host: &craft::host::Host) -> Result<u64, String> {
        let key = self.next_key.checked_add(1).ok_or_else(|| "The opening attempt limit was reached".to_owned())?;
        self.next_key = key;
        let path = path.to_owned();
        let host = host.clone();
        let roots = deckcraft_engine::file_access::current();
        self.queue.submit(key, craft::host::queue::Priority::VISIBLE, move |_| {
            deckcraft_engine::file_access::confine(roots.as_ref(), || {
                deckcraft_engine::cmd::file::read_presentation_file_with(
                    &path,
                    |path| host.files().read_metadata(std::path::Path::new(path)).map_err(|error| error.to_string()),
                    |path| host.files().read(std::path::Path::new(path)).map_err(|error| error.to_string()),
                )
                .map_err(|error| error.to_string())
            })
        });
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::test_harness::{harness, harness_with};
    use craft::host::ScriptedFiles;
    use craft::host::queue::{JobQueue, QueueOptions};
    use deckcraft_engine::Session;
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

    fn finish(h: &mut egui_kittest::Harness<'static, SlideApp>) {
        h.state().opening_jobs.queue.run_inline(usize::MAX);
        h.run_steps(1);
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

<<<<<<< HEAD
    /// Encoded host bytes of a deck; the file extension selects its format.
    fn saved_as(file: &str, slides: usize) -> (String, Vec<u8>) {
=======
    /// Opening a path displays progress; cancelling closes the progress window without opening the
    /// deck.
    #[test]
    fn the_progress_window_shows_and_cancel_closes_it() {
        use egui_kittest::kittest::Queryable;
        let mut app = SlideApp::new(Session::with_new(), crate::Services::default());
        // A read that never answers: the window stays until Cancel.
        let (_tx, rx) = std::sync::mpsc::channel();
        app.opening = Some(Opening { path: "/decks/Big deck.pptx".into(), started_ms: crate::now_ms(), generation: 1, rx });
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app: &mut SlideApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(3);
        harness.get_by_label("Opening Big deck.pptx…");
        harness.get_by_label("Cancel").click();
        harness.run_steps(2);
        assert!(harness.state().opening.is_none());
        assert_eq!(harness.state().session.documents().len(), 1);
    }

    /// A deck of `slides` slides saved as `file` (its extension picks the format).
    fn saved_as(file: &str, slides: usize) -> String {
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
        assert_eq!(h.state().session.documents().len(), 3);
        assert!(h.state().show.is_none(), "the last file is a .pptx");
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
<<<<<<< HEAD
            let files = Arc::new(ScriptedFiles::new().with_file(&path, bytes.clone()));
            let mut harness = scripted(Session::new(), files);
            assert!(harness.state_mut().open_from_system(std::slice::from_ref(&path)).is_empty());
=======
            let mut app = SlideApp::new(Session::new(), crate::Services::default());
            assert!(app.open_from_system(std::slice::from_ref(&path)).is_empty());
            let mut harness = egui_kittest::Harness::builder()
                .with_context_setup(crate::framework::install_headless)
                .with_size(egui::vec2(1000.0, 700.0))
                .build_ui_state(
                    |ui, app: &mut SlideApp| {
                        app.logic(ui.ctx());
                        app.ui(ui);
                    },
                    app,
                );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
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
}
