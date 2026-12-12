use crate::SlideApp;

/// Total storage budget for browser presentation snapshots, including a single download.
pub const MAX_BROWSER_RECENT_BYTES: usize = 64 * 1024 * 1024;

/// A locally stored presentation in the browser's Recent list.
#[derive(Clone)]
pub struct BrowserRecent {
    pub id: String,
    pub name: String,
}

/// Result of asking the browser to reopen a recent snapshot.
pub enum BrowserRecentOpen {
    Found { id: String, name: String, bytes: Vec<u8> },
    Unavailable,
}

/// Storage supplied by the standalone browser shell. Its entries are copies, never paths.
pub trait BrowserRecents {
    fn entries(&self) -> Vec<BrowserRecent>;
    fn remember(&self, id: Option<&str>, name: &str, bytes: &[u8]) -> Option<String>;
    fn open(&self, id: &str);
    fn take_open(&self) -> Option<BrowserRecentOpen>;
    fn remove(&self, id: &str);
    fn clear(&self);
}

impl SlideApp {
    /// Enables browser-owned copies in Recent. Host pages and desktop windows keep their own routes.
    pub fn set_browser_recents(&mut self, recents: Box<dyn BrowserRecents>) {
        self.browser_recents = Some(recents);
    }

    pub(crate) fn open_browser_recent(&mut self, id: &str) -> bool {
        if let Some(index) = self.session.documents().iter().position(|doc| self.browser_recent_ids.get(&doc.uid).is_some_and(|key| key == id)) {
            self.session.set_active(index);
            return true;
        }
        if let Some(recents) = &self.browser_recents {
            recents.open(id);
        }
        false
    }

    pub(crate) fn remember_browser_recent(&mut self, uid: u64, name: &str, bytes: &[u8]) {
        let Some(recents) = &self.browser_recents else { return };
        if let Some(id) = recents.remember(self.browser_recent_ids.get(&uid).map(String::as_str), name, bytes) {
            self.bind_browser_recent(uid, id);
        }
    }

    pub(crate) fn bind_browser_recent(&mut self, uid: u64, id: String) {
        let documents = self.session.documents();
        self.browser_recent_ids.retain(|uid, _| documents.iter().any(|doc| doc.uid == *uid));
        if documents.iter().any(|doc| doc.uid == uid) {
            self.browser_recent_ids.insert(uid, id);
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

    use super::{BrowserRecent, BrowserRecentOpen, BrowserRecents};
    use crate::{Services, SlideApp};

    #[derive(Clone, Default)]
    struct MemoryRecents(Rc<RefCell<Storage>>);

    #[derive(Default)]
    struct Storage {
        rows: Vec<(BrowserRecent, Vec<u8>)>,
        reject_writes: bool,
        next: usize,
        opened: Option<BrowserRecentOpen>,
    }

    impl BrowserRecents for MemoryRecents {
        fn entries(&self) -> Vec<BrowserRecent> {
            self.0.borrow().rows.iter().map(|(entry, _)| entry.clone()).collect()
        }

        fn remember(&self, id: Option<&str>, name: &str, bytes: &[u8]) -> Option<String> {
            let mut state = self.0.borrow_mut();
            if state.reject_writes {
                return None;
            }
            let id = id.map_or_else(
                || {
                    state.next += 1;
                    state.next.to_string()
                },
                str::to_owned,
            );
            state.rows.retain(|(entry, _)| entry.id != id);
            state.rows.insert(0, (BrowserRecent { id: id.clone(), name: name.into() }, bytes.to_vec()));
            Some(id)
        }

        fn open(&self, id: &str) {
            let mut state = self.0.borrow_mut();
            state.opened = state.rows.iter().find(|(entry, _)| entry.id == id).map(|(entry, bytes)| BrowserRecentOpen::Found {
                id: entry.id.clone(),
                name: entry.name.clone(),
                bytes: bytes.clone(),
            });
        }

        fn take_open(&self) -> Option<BrowserRecentOpen> {
            self.0.borrow_mut().opened.take()
        }

        fn remove(&self, id: &str) {
            self.0.borrow_mut().rows.retain(|(entry, _)| entry.id != id);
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
    fn browser_recent_removes_one_copy_and_clears_the_rest() {
        let recents = MemoryRecents::default();
        let (mut h, _) = setup(&recents);
        recents.remember(None, "Keep.deckcraft", b"keep");
        recents.remember(None, "Remove.deckcraft", b"remove");
        h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Remove Remove.deckcraft from Recent").click();
        h.run_steps(3);
        assert_eq!(recents.entries()[0].name, "Keep.deckcraft");
        assert_eq!(recents.entries().len(), 1);
        h.get_by_role_and_label(Role::Button, "Clear Browser Recent").click();
        h.run_steps(3);
        assert!(recents.0.borrow().rows.is_empty());
    }
}
