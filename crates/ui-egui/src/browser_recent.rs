use crate::SlideApp;

/// Total storage budget for browser presentation snapshots, including a single download.
pub const MAX_BROWSER_RECENT_BYTES: usize = 64 * 1024 * 1024;

/// A locally stored presentation in the browser's Recent list.
#[derive(Clone, Eq, PartialEq)]
pub struct BrowserRecent {
    pub id: String,
    pub name: String,
    /// Identifies the stored revision. Older snapshots acquire one on a successful promotion.
    pub revision: Option<String>,
}

/// Result of asking the browser to reopen a recent snapshot.
pub enum BrowserRecentOpen {
    Found { entry: BrowserRecent, bytes: Vec<u8> },
    Unavailable,
}

/// A completed file transfer could not refresh Recent.
#[derive(Clone, Copy)]
pub enum BrowserRecentSaveWarning {
    CopyUnavailable,
    OlderCopyMayRemain,
}

/// Storage supplied by the standalone browser shell. Its entries are copies, never paths.
pub trait BrowserRecents {
    fn entries(&self) -> Vec<BrowserRecent>;
    fn remember(&self, name: &str, bytes: &[u8]) -> Option<BrowserRecent>;
    fn record_save(&self, previous: Option<&BrowserRecent>, name: &str, bytes: Option<&[u8]>) -> Option<BrowserRecent>;
    fn save_budget(&self) -> usize {
        MAX_BROWSER_RECENT_BYTES
    }
    fn take_save_warning(&self) -> Option<BrowserRecentSaveWarning>;
    /// Reports a presentation that opened successfully but could not be kept in Recent.
    fn take_remember_warning(&self) -> bool {
        false
    }
    /// Reports a requested removal or clear that the browser could not complete.
    fn take_delete_warning(&self) -> bool {
        false
    }
    fn open(&self, id: &str);
    fn touch(&self, id: &str);
    fn take_open(&self) -> Option<BrowserRecentOpen>;
    fn discard(&self, entry: BrowserRecent);
    fn remove(&self, id: &str);
    fn clear(&self);
}

impl SlideApp {
    /// Enables browser-owned copies in Recent. Host pages and desktop windows keep their own routes.
    pub fn set_browser_recents(&mut self, recents: Box<dyn BrowserRecents>) {
        self.browser_recents = Some(recents);
    }

    pub(crate) fn open_browser_recent(&mut self, id: &str) -> bool {
        if let Some(index) =
            self.session.documents().iter().position(|doc| self.browser_recent_entries.get(&doc.uid).is_some_and(|entry| entry.id == id))
        {
            self.session.set_active(index);
            if let Some(recents) = &self.browser_recents {
                recents.touch(id);
            }
            return true;
        }
        if let Some(recents) = &self.browser_recents {
            recents.open(id);
        }
        false
    }

    pub(crate) fn remember_browser_recent(&mut self, uid: u64, name: &str, bytes: &[u8]) {
        let Some(recents) = &self.browser_recents else { return };
        if let Some(entry) = recents.remember(name, bytes) {
            self.bind_browser_recent(uid, entry);
        }
    }

    pub(crate) fn bind_browser_recent(&mut self, uid: u64, entry: BrowserRecent) {
        let documents = self.session.documents();
        self.browser_recent_entries.retain(|uid, _| documents.iter().any(|doc| doc.uid == *uid));
        if documents.iter().any(|doc| doc.uid == uid) {
            self.browser_recent_entries.insert(uid, entry);
        }
    }

    pub(crate) fn notify_browser_recent_warnings(&mut self) {
        let Some(recents) = &self.browser_recents else { return };
        let save_warning = recents.take_save_warning();
        let delete_warning = recents.take_delete_warning();
        let remember_warning = if save_warning.is_none() && !delete_warning { recents.take_remember_warning() } else { false };
        match save_warning {
            Some(BrowserRecentSaveWarning::CopyUnavailable) => self.notify(tl!("The browser could not keep this save in Recent.")),
            Some(BrowserRecentSaveWarning::OlderCopyMayRemain) => {
                self.notify(tl!("The browser could not replace or remove the older Recent copy. It may reappear when you reload."));
            }
            None => {}
        }
        if delete_warning {
            self.notify(tl!("The browser could not remove the requested copies from Recent. Try again."));
        }
        if remember_warning {
            self.notify(tl!("The opened presentation could not be kept in Recent."));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use craft::host::{Picked, ScriptedFiles};
    use deckcraft_engine::Session;
    use deckcraft_engine::cmd::file::{loaded_file, save_bytes};
    use egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT as _, Queryable};
    use serde_json::json;

    use super::{BrowserRecent, BrowserRecentOpen, BrowserRecentSaveWarning, BrowserRecents, MAX_BROWSER_RECENT_BYTES};
    use crate::{Services, SlideApp};

    #[derive(Clone, Default)]
    struct MemoryRecents(Rc<RefCell<Storage>>);

    #[derive(Default)]
    struct Storage {
        rows: Vec<(BrowserRecent, Vec<u8>)>,
        remove_requests: Vec<String>,
        reject_writes: bool,
        limit: Option<usize>,
        warning: Option<BrowserRecentSaveWarning>,
        remember_warning: bool,
        delete_warning: bool,
        next: usize,
        opened: Option<BrowserRecentOpen>,
    }

    impl MemoryRecents {
        fn store(&self, previous: Option<&BrowserRecent>, name: &str, bytes: &[u8]) -> Option<BrowserRecent> {
            let mut state = self.0.borrow_mut();
            if state.reject_writes {
                return None;
            }
            state.next += 1;
            let id = previous.map_or_else(|| state.next.to_string(), |entry| entry.id.clone());
            let entry = BrowserRecent { id, name: name.into(), revision: Some(state.next.to_string()) };
            state.rows.retain(|(row, _)| row.id != entry.id);
            state.rows.insert(0, (entry.clone(), bytes.to_vec()));
            Some(entry)
        }
    }

    impl BrowserRecents for MemoryRecents {
        fn entries(&self) -> Vec<BrowserRecent> {
            self.0.borrow().rows.iter().map(|(entry, _)| entry.clone()).collect()
        }

        fn remember(&self, name: &str, bytes: &[u8]) -> Option<BrowserRecent> {
            let entry = self.store(None, name, bytes);
            if entry.is_none() {
                self.0.borrow_mut().remember_warning = true;
            }
            entry
        }

        fn record_save(&self, previous: Option<&BrowserRecent>, name: &str, bytes: Option<&[u8]>) -> Option<BrowserRecent> {
            let result = bytes.and_then(|bytes| self.store(previous, name, bytes));
            if result.is_none() {
                if let Some(entry) = previous {
                    self.discard(entry.clone());
                }
                self.0.borrow_mut().warning = Some(BrowserRecentSaveWarning::CopyUnavailable);
            }
            result
        }

        fn save_budget(&self) -> usize {
            self.0.borrow().limit.unwrap_or(MAX_BROWSER_RECENT_BYTES)
        }

        fn take_save_warning(&self) -> Option<BrowserRecentSaveWarning> {
            self.0.borrow_mut().warning.take()
        }

        fn take_remember_warning(&self) -> bool {
            std::mem::take(&mut self.0.borrow_mut().remember_warning)
        }

        fn take_delete_warning(&self) -> bool {
            std::mem::take(&mut self.0.borrow_mut().delete_warning)
        }

        fn open(&self, id: &str) {
            self.touch(id);
            let mut state = self.0.borrow_mut();
            state.opened = state
                .rows
                .iter()
                .find(|(entry, _)| entry.id == id)
                .map(|(entry, bytes)| BrowserRecentOpen::Found { entry: entry.clone(), bytes: bytes.clone() });
        }

        fn touch(&self, id: &str) {
            let mut state = self.0.borrow_mut();
            if let Some(index) = state.rows.iter().position(|(row, _)| row.id == id) {
                state.rows[..=index].rotate_right(1);
            }
        }

        fn take_open(&self) -> Option<BrowserRecentOpen> {
            self.0.borrow_mut().opened.take()
        }

        fn discard(&self, entry: BrowserRecent) {
            self.0.borrow_mut().rows.retain(|(row, _)| *row != entry);
        }

        fn remove(&self, id: &str) {
            let mut storage = self.0.borrow_mut();
            storage.remove_requests.push(id.to_owned());
            storage.rows.retain(|(entry, _)| entry.id != id);
        }

        fn clear(&self) {
            self.0.borrow_mut().rows.clear();
        }
    }

    fn setup(recents: &MemoryRecents) -> (egui_kittest::Harness<'static, SlideApp>, Arc<ScriptedFiles>) {
        let files = Arc::new(ScriptedFiles::held().in_browser());
        let host_files = files.clone();
        let mut app =
            crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
                platform.host = platform.host.with_files(host_files);
            });
        app.state_mut().set_browser_recents(Box::new(recents.clone()));
        (app, files)
    }

    fn answer(app: &mut SlideApp, files: &ScriptedFiles, picked: Picked) {
        files.answer_to(app.pending_files.last().expect("pending").ticket, picked);
        app.take_file_answers();
    }

    #[test]
    fn browser_recent_keeps_the_downloaded_revision_and_reopens_it() {
        let recents = MemoryRecents::default();
        let (mut h, files) = setup(&recents);
        let app = h.state_mut();
        let original = app.session.active().unwrap().doc.clone();
        let slides = original.slides.len();
        let bytes = save_bytes(&original, "deckcraft").unwrap();
        app.pick_and_open();
        answer(app, &files, Picked::Cancelled);
        assert!(recents.entries().is_empty());

        app.pick_and_open();
        answer(app, &files, Picked::Contents(vec![("Talk.deckcraft".into(), bytes.clone())]));
        assert_eq!(recents.entries().len(), 1);
        let id = recents.entries()[0].id.clone();
        assert!(app.session.active().unwrap().path.is_none());

        app.session.execute("slide.new", &json!({})).unwrap();
        app.save();
        answer(app, &files, Picked::Cancelled);
        assert_eq!(recents.0.borrow().rows[0].1, bytes);
        app.save();
        app.session.execute("slide.new", &json!({})).unwrap();
        answer(app, &files, Picked::Downloaded("Talk-edited.deckcraft".into()));
        {
            let saved = recents.0.borrow();
            assert_eq!(saved.rows.len(), 1);
            let (entry, bytes) = &saved.rows[0];
            assert_eq!(entry.id, id);
            assert_eq!(loaded_file(&entry.name, bytes).unwrap().doc.slides.len(), slides + 1);
        }

        let (mut reloaded, _) = setup(&recents);
        reloaded.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
        reloaded.run_steps(3);
        reloaded
            .query_all_by_label_contains("Talk-edited.deckcraft")
            .find(|node| node.accesskit_node().label().is_some_and(|label| !label.starts_with("Remove ")))
            .expect("Recent entry")
            .click();
        reloaded.run_steps(3);
        let active = reloaded.state().session.active().unwrap();
        assert_eq!(active.doc.slides.len(), slides + 1);
        assert!(active.path.is_none());
        assert!(!reloaded.state().backstage_open());
    }

    #[test]
    fn browser_recent_keeps_the_picker_saved_revision_and_its_identity() {
        let recents = MemoryRecents::default();
        let (mut h, files) = setup(&recents);
        let app = h.state_mut();
        let original = app.session.active().unwrap().doc.clone();
        let bytes = save_bytes(&original, "deckcraft").unwrap();
        app.pick_and_open();
        answer(app, &files, Picked::Contents(vec![("Talk.deckcraft".into(), bytes)]));
        let id = recents.entries()[0].id.clone();

        app.session.execute("slide.new", &json!({})).unwrap();
        app.save_as_dialog("pptx");
        let saved = app.session.active().unwrap().doc.clone();
        let request_name = files.requests().last().unwrap().file_name.clone().unwrap();
        app.session.execute("slide.new", &json!({})).unwrap();
        answer(app, &files, Picked::Saved { path: request_name.clone().into(), file_type: None });

        let active = app.session.active().unwrap();
        assert!(active.is_dirty(), "the edit made during the save stays dirty");
        assert_eq!(active.path.as_deref(), Some(request_name.as_str()));
        let stored = recents.0.borrow();
        assert_eq!(stored.rows.len(), 1);
        let (entry, bytes) = &stored.rows[0];
        assert_eq!(entry.id, id);
        assert_eq!(entry.name, request_name);
        assert_eq!(files.file(std::path::Path::new(&request_name)).as_ref(), Some(bytes));
        assert_eq!(loaded_file(&entry.name, bytes).unwrap().doc.slides.len(), saved.slides.len());
    }

    #[test]
    fn browser_recent_keeps_a_picker_save_after_the_source_closes() {
        let recents = MemoryRecents::default();
        let (mut h, files) = setup(&recents);
        let app = h.state_mut();
        let other = app.session.active().unwrap();
        let other_uid = other.uid;
        let bytes = save_bytes(&other.doc, "deckcraft").unwrap();
        app.pick_and_open();
        answer(app, &files, Picked::Contents(vec![("Talk.deckcraft".into(), bytes)]));
        let previous = recents.entries().remove(0);
        let source = app.session.active().unwrap();
        let source_uid = source.uid;
        assert!(!source.is_dirty());

        app.save_as_dialog("pptx");
        let request_name = files.requests().last().unwrap().file_name.clone().unwrap();
        app.close_presentation();
        assert!(app.session.documents().iter().all(|doc| doc.uid != source_uid));
        let target = std::path::Path::new(&request_name);
        answer(app, &files, Picked::Saved { path: target.into(), file_type: None });

        assert!(app.fresh_status().is_some_and(|status| status.starts_with("Saved ")));
        let active = app.session.active().unwrap();
        assert_eq!(active.uid, other_uid);
        assert!(active.path.is_none());
        assert!(!app.open_browser_recent(&previous.id));
        let stored = recents.0.borrow();
        assert_eq!(stored.rows.len(), 1);
        let (entry, bytes) = &stored.rows[0];
        assert_eq!(entry.id, previous.id);
        assert_ne!(entry.revision, previous.revision);
        assert_eq!(entry.name, request_name);
        assert_eq!(files.file(target).as_ref(), Some(bytes));
    }

    #[test]
    fn browser_recent_stores_reopenable_exports_as_separate_copies() {
        let recents = MemoryRecents::default();
        let (mut h, files) = setup(&recents);
        let app = h.state_mut();
        let original = app.session.active().unwrap().doc.clone();
        let bytes = save_bytes(&original, "deckcraft").unwrap();
        app.pick_and_open();
        answer(app, &files, Picked::Contents(vec![("Talk.deckcraft".into(), bytes.clone())]));
        let original_id = recents.entries()[0].id.clone();

        app.session.execute("slide.new", &json!({})).unwrap();
        let slides = app.session.active().unwrap().doc.slides.len();
        for format in ["deckcraft", "pptx"] {
            app.export_as(format, json!({}));
            let request_name = files.requests().last().unwrap().file_name.clone().unwrap();
            let picked =
                if format == "deckcraft" { Picked::Saved { path: request_name.into(), file_type: None } } else { Picked::Downloaded(request_name) };
            answer(app, &files, picked);
        }
        for format in ["outline", "pdf", "png"] {
            app.export_as(format, json!({}));
            let request_name = files.requests().last().unwrap().file_name.clone().unwrap();
            answer(app, &files, Picked::Downloaded(request_name));
        }

        let active = app.session.active().unwrap();
        assert!(active.is_dirty());
        assert!(active.path.is_none());
        let stored = recents.0.borrow();
        assert_eq!(stored.rows.len(), 3);
        let (entry, original_bytes) = &stored.rows[2];
        assert_eq!(entry.id, original_id);
        assert_eq!(*original_bytes, bytes);
        for (entry, exported) in &stored.rows[..2] {
            assert_ne!(entry.id, original_id);
            assert_eq!(loaded_file(&entry.name, exported).unwrap().doc.slides.len(), slides);
        }
    }

    #[test]
    fn browser_recent_promotes_reopened_copies_without_saving_edits() {
        let recents = MemoryRecents::default();
        let (mut h, _) = setup(&recents);
        let app = h.state_mut();
        let original = app.session.active().unwrap().doc.clone();
        let bytes = save_bytes(&original, "deckcraft").unwrap();
        let first = recents.remember("First.deckcraft", &bytes).unwrap().id;
        let second = recents.remember("Second.deckcraft", &bytes).unwrap().id;

        assert!(!app.open_browser_recent(&first));
        h.run_steps(3);
        assert_eq!(recents.entries()[0].id, first);

        let app = h.state_mut();
        app.session.execute("slide.new", &json!({})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let count = app.session.documents().len();
        recents.touch(&second);
        assert!(app.open_browser_recent(&first));
        assert_eq!(app.session.active().unwrap().uid, uid);
        assert!(app.session.active().unwrap().is_dirty());
        assert_eq!(app.session.documents().len(), count);
        let stored = recents.0.borrow();
        assert_eq!(stored.rows[0].0.id, first);
        assert_eq!(stored.rows[0].1, bytes, "promoting the row never saves the active document");
    }

    #[test]
    fn failed_browser_recent_open_preserves_the_stored_copy() {
        let recents = MemoryRecents::default();
        let invalid_bytes = b"not a presentation".to_vec();
        let entry = recents.remember("Broken.deckcraft", &invalid_bytes).unwrap();
        let (mut h, _) = setup(&recents);
        let initial_documents = h.state().session.documents().len();

        assert!(!h.state_mut().open_browser_recent(&entry.id));
        h.run_steps(3);

        assert_eq!(h.state().session.documents().len(), initial_documents);
        let stored = recents.0.borrow();
        assert_eq!(stored.rows.len(), 1);
        let (retained_entry, retained_bytes) = &stored.rows[0];
        assert!(retained_entry == &entry, "a failed open preserves the complete Recent entry");
        assert_eq!(retained_bytes, &invalid_bytes, "a failed open preserves the stored bytes");
    }

    #[test]
    fn rejected_browser_recent_storage_leaves_open_and_download_available() {
        let recents = MemoryRecents::default();
        recents.0.borrow_mut().reject_writes = true;
        let (mut h, files) = setup(&recents);
        let app = h.state_mut();
        let original = app.session.active().unwrap();
        let uid = original.uid;
        let bytes = save_bytes(&original.doc, "deckcraft").unwrap();
        app.pick_and_open();
        answer(app, &files, Picked::Contents(vec![("Talk.deckcraft".into(), bytes)]));
        assert_ne!(app.session.active().unwrap().uid, uid);
        app.save();
        answer(app, &files, Picked::Downloaded("Talk.deckcraft".into()));
        assert!(app.fresh_status().is_some_and(|status| status.contains("Downloaded")));
        assert!(recents.entries().is_empty());
    }

    #[test]
    fn failed_recent_remember_after_chooser_open_uses_the_accessible_notice() {
        let recents = MemoryRecents::default();
        recents.0.borrow_mut().reject_writes = true;
        let (mut h, files) = setup(&recents);
        let original = h.state().session.active().unwrap();
        let uid = original.uid;
        let bytes = save_bytes(&original.doc, "deckcraft").unwrap();

        let app = h.state_mut();
        app.pick_and_open();
        answer(app, &files, Picked::Contents(vec![("Talk.deckcraft".into(), bytes)]));
        assert_ne!(app.session.active().unwrap().uid, uid);
        assert!(recents.entries().is_empty());
        app.notify_browser_recent_warnings();

        h.run_steps(3);
        assert!(h.query_all_by_label_contains("The opened presentation could not be kept in Recent.").next().is_some());
        assert!(recents.entries().is_empty());
    }

    #[test]
    fn recent_remember_notice_waits_for_older_copy_and_delete_feedback() {
        let recents = MemoryRecents::default();
        {
            let mut storage = recents.0.borrow_mut();
            storage.warning = Some(BrowserRecentSaveWarning::OlderCopyMayRemain);
            storage.remember_warning = true;
            storage.delete_warning = true;
        }
        let (mut h, _) = setup(&recents);

        h.state_mut().notify_browser_recent_warnings();
        assert!(recents.0.borrow().remember_warning, "higher-priority feedback keeps the Recent notice pending");
        h.run_steps(3);
        assert!(h.query_all_by_label_contains("The opened presentation could not be kept in Recent.").next().is_some());
        assert!(!recents.0.borrow().remember_warning);
    }

    fn competing_saves(h: &mut egui_kittest::Harness<'_, SlideApp>, files: &ScriptedFiles, recents: &MemoryRecents) -> (u64, BrowserRecent, Vec<u8>) {
        let app = h.state_mut();
        let start = save_bytes(&app.session.active().unwrap().doc, "deckcraft").unwrap();
        let mut docs = Vec::new();
        for name in ["First.deckcraft", "Second.deckcraft"] {
            app.pick_and_open();
            answer(app, files, Picked::Contents(vec![(name.into(), start.clone())]));
            app.session.execute("slide.new", &json!({})).unwrap();
            let doc = app.session.active().unwrap();
            docs.push((doc.uid, save_bytes(&doc.doc, "deckcraft").unwrap().len()));
        }
        let (first, a) = docs[0];
        let (second, b) = docs[1];
        recents.0.borrow_mut().limit = Some(a.max(b) + a.min(b) / 2);
        let previous = recents.entries()[0].clone();
        let prior_bytes = recents.0.borrow().rows[0].1.clone();
        app.save_document(first);
        let first_ticket = app.pending_files.last().unwrap().ticket;
        app.save_document(second);
        // Release the first buffer before the second answer. The second had already skipped retention.
        files.answer_to(first_ticket, Picked::Downloaded("First.deckcraft".into()));
        app.take_file_answers();
        (second, previous, prior_bytes)
    }

    #[test]
    fn browser_recent_invalidates_only_the_unretained_successful_save() {
        let recents = MemoryRecents::default();
        let (mut h, files) = setup(&recents);
        let (uid, previous, _) = competing_saves(&mut h, &files, &recents);
        let app = h.state_mut();
        let saved_slides = app.session.active().unwrap().doc.slides.len();
        app.session.execute("slide.new", &json!({})).unwrap();
        let target = std::path::Path::new("Second-saved.deckcraft");
        answer(app, &files, Picked::Saved { path: target.into(), file_type: None });

        let active = app.session.active().unwrap();
        assert_eq!(active.uid, uid);
        assert!(active.is_dirty());
        assert_eq!(active.path.as_deref(), target.to_str());
        let written = files.file(target).unwrap();
        assert_eq!(loaded_file("Second-saved.deckcraft", &written).unwrap().doc.slides.len(), saved_slides);
        assert!(!recents.entries().contains(&previous));
        assert_eq!(recents.entries()[0].name, "First.deckcraft");
        assert!(matches!(recents.take_save_warning(), Some(BrowserRecentSaveWarning::CopyUnavailable)));
    }

    #[test]
    fn browser_recent_keeps_the_previous_revision_when_an_unretained_save_fails_or_is_cancelled() {
        for picked in [Picked::Cancelled, Picked::Failed("Save rejected".into())] {
            let recents = MemoryRecents::default();
            let (mut h, files) = setup(&recents);
            let (uid, previous, bytes) = competing_saves(&mut h, &files, &recents);
            let app = h.state_mut();
            answer(app, &files, picked);
            assert_eq!(app.session.active().unwrap().uid, uid);
            assert!(app.session.active().unwrap().is_dirty());
            assert!(app.session.active().unwrap().path.is_none());
            assert!(recents.0.borrow().rows.iter().any(|(entry, stored)| *entry == previous && *stored == bytes));
            assert!(recents.take_save_warning().is_none());
        }
    }

    #[test]
    fn browser_recent_removes_one_copy_and_clears_the_rest() {
        let recents = MemoryRecents::default();
        let (mut h, _) = setup(&recents);
        let keep = recents.remember("Keep.deckcraft", b"keep").unwrap();
        let remove = recents.remember("Remove.deckcraft", b"remove").unwrap();
        h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
        h.run_steps(3);
        let button = h.get_by_role_and_label(Role::Button, "Remove Remove.deckcraft from Recent");
        assert!(button.rect().is_positive() && h.ctx.content_rect().contains_rect(button.rect()), "Remove is visible: {:?}", button.rect());
        button.click();
        h.run_steps(3);
        {
            let storage = recents.0.borrow();
            assert_eq!(storage.remove_requests.as_slice(), std::slice::from_ref(&remove.id));
            assert_eq!(storage.rows.len(), 1);
            let (entry, bytes) = &storage.rows[0];
            assert!(entry == &keep, "Remove keeps the exact other entry");
            assert_eq!(bytes, b"keep");
        }
        let clear = h.get_by_role_and_label(Role::Button, "Clear Browser Recent");
        assert!(clear.rect().is_positive() && h.ctx.content_rect().contains_rect(clear.rect()), "Clear is visible: {:?}", clear.rect());
        clear.click();
        h.run_steps(3);
        assert!(recents.0.borrow().rows.is_empty());
    }

    #[test]
    fn browser_recent_delete_warning_is_exposed_in_the_notice_tree() {
        let recents = MemoryRecents::default();
        let (mut h, _) = setup(&recents);
        h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
        h.run_steps(3);

        recents.0.borrow_mut().delete_warning = true;
        h.run_steps(3);
        let notice = "The browser could not remove the requested copies from Recent. Try again.";
        assert!(h.query_all_by_label_contains(notice).next().is_some());
    }
}
