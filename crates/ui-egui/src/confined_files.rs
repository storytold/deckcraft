//! The window's file service, held to the automation roots in force.
//!
//! The engine checks the paths its commands open and save ([`deckcraft_engine::file_access`]), but
//! the window also reads and writes through the host's file service itself: opening a presentation,
//! a file a pick answered, `ui.render` and screenshots with a `path`, saving to a document's own
//! path. [`ConfinedFiles`] puts every such read and write through the same check, so a request from
//! an agent in the open window (run with the agent folders in force, [`crate::agents`]) reaches only
//! those folders. Outside a confined request nothing changes: no roots are in force.

use std::path::Path;
use std::sync::Arc;

use craft::host::{FileError, Files, PendingPick, PickId, PickRequest, Picked, WriteIntent};
use deckcraft_engine::file_access::{self, Access};

/// `inner`, with every path checked against the automation roots in force on the calling thread.
pub struct ConfinedFiles {
    inner: Arc<dyn Files>,
}

impl ConfinedFiles {
    /// Wraps the window's file service.
    pub fn new(inner: Arc<dyn Files>) -> Self {
        Self { inner }
    }
}

/// `Err` when the roots in force refuse `access` to `path`.
fn check(path: &Path, access: Access) -> Result<(), FileError> {
    match file_access::current() {
        Some(roots) => roots.check_path(path, access).map_err(FileError::Other),
        None => Ok(()),
    }
}

impl Files for ConfinedFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.inner.pick(request)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        self.inner.take_answer(id)
    }

    fn forget(&self, id: PickId) {
        self.inner.forget(id)
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        self.inner.pending_pick()
    }

    fn read_metadata(&self, path: &Path) -> Result<(bool, u64), FileError> {
        check(path, Access::Read)?;
        self.inner.read_metadata(path)
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        check(path, Access::Read)?;
        self.inner.read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8], intent: WriteIntent) -> Result<bool, FileError> {
        check(path, Access::Write)?;
        self.inner.write(path, bytes, intent)
    }

    fn exists(&self, path: &Path) -> bool {
        // A file the roots keep from the request isn't there for it either.
        check(path, Access::Read).is_ok() && self.inner.exists(path)
    }

    fn last_folder(&self, purpose: &str) -> Option<std::path::PathBuf> {
        self.inner.last_folder(purpose)
    }

    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        self.inner.save(request, bytes)
    }

    fn can_pick(&self) -> bool {
        self.inner.can_pick()
    }

    fn browser_saves(&self) -> bool {
        self.inner.browser_saves()
    }

    fn saves_to_page(&self) -> bool {
        self.inner.saves_to_page()
    }

    fn answer_next(&self, picked: Picked) -> Result<(), FileError> {
        // The service would open or save the answered path itself, past this check.
        if file_access::current().is_some() {
            return Err(FileError::Other(
                "a request held to the agent folders can't answer a file picker: give the path to the command instead".into(),
            ));
        }
        self.inner.answer_next(picked)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use craft::host::NoPickFiles;
    use deckcraft_engine::file_access::AutomationRoots;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("dc-confined-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // The window's own reads and writes reach only the agent folders while they are in force, and
    // everything as before outside them.
    #[test]
    fn reads_and_writes_follow_the_roots_in_force() {
        let base = temp("rw");
        let (inside, outside) = (base.join("agents"), base.join("elsewhere"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.pptx"), b"secret").unwrap();
        std::fs::write(inside.join("deck.pptx"), b"deck").unwrap();
        let files = ConfinedFiles::new(Arc::new(NoPickFiles::default()));
        let roots = AutomationRoots::new(std::slice::from_ref(&inside), std::slice::from_ref(&inside)).unwrap().unwrap();

        file_access::confine(Some(&roots), || {
            assert_eq!(files.read(&inside.join("deck.pptx")).unwrap(), b"deck");
            assert!(files.read(&outside.join("secret.pptx")).is_err(), "a read outside the folders is refused");
            assert!(files.read_metadata(&outside.join("secret.pptx")).is_err());
            assert!(!files.exists(&outside.join("secret.pptx")), "nor is it there for the request");
            assert!(files.write(&inside.join("out.png"), b"png", WriteIntent::SaveAs).is_ok());
            assert!(files.write(&outside.join("out.png"), b"png", WriteIntent::SaveAs).is_err(), "a write outside is refused");
            assert!(files.answer_next(Picked::Paths(vec![outside.join("secret.pptx")])).is_err());
        });
        assert!(!outside.join("out.png").exists());
        // The person at the keyboard: no roots in force.
        assert_eq!(files.read(&outside.join("secret.pptx")).unwrap(), b"secret");
        assert!(files.write(&outside.join("mine.png"), b"png", WriteIntent::SaveAs).is_ok());
        let _ = std::fs::remove_dir_all(base);
    }
}
