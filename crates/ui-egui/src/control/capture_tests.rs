#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use craft::automation::control::ControlChannel;
use craft::automation::screenshot::{CaptureGeometry, Finished};
use craft::host::{FileError, Files, PendingPick, PickId, PickRequest, Picked, ScriptedFiles, WriteIntent};
use serde_json::json;

use super::*;

struct RecordingFiles {
    inner: ScriptedFiles,
    page: bool,
    writes: Mutex<Vec<(PathBuf, WriteIntent)>>,
}

impl Files for RecordingFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.inner.pick(request)
    }
    fn take_answer(&self, id: PickId) -> Option<Picked> {
        self.inner.take_answer(id)
    }
    fn forget(&self, id: PickId) {
        self.inner.forget(id);
    }
    fn pending_pick(&self) -> Option<PendingPick> {
        self.inner.pending_pick()
    }
    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.inner.read(path)
    }
    fn write(&self, path: &Path, bytes: &[u8], intent: WriteIntent) -> Result<bool, FileError> {
        self.writes.lock().unwrap().push((path.to_owned(), intent));
        self.inner.write(path, bytes, intent)
    }
    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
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
        self.page
    }
}

#[test]
fn render_and_settled_screenshot_write_copies_to_the_page() {
    for page in [true, false] {
        let files = Arc::new(RecordingFiles {
            inner: ScriptedFiles::new().failing_writes("refused.png"),
            page,
            writes: Mutex::new(Vec::new()),
        });
        let (sender, receiver) = mpsc::channel();
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder(),
            |platform| {
                platform.host = platform.host.clone().with_files(files.clone());
                platform.control = Some(ControlChannel::new(receiver));
            },
        );
        let cases = [
            (json!({"path": "render.png"}), true, false),
            (json!({}), true, true),
            (json!({"path": "refused.png"}), false, false),
        ];
        for (params, expected_ok, inline) in cases {
            let (request, reply) = ControlRequest::new("ui.render", params);
            sender.send(request).unwrap();
            h.run_steps(2);
            let result = reply.try_recv().unwrap();
            assert_eq!(result["ok"], expected_ok);
            if inline {
                assert!(!result["result"]["png"].as_str().unwrap().is_empty());
            }
        }
        assert_eq!(files.writes.lock().unwrap().len(), 2, "pathless render does not write");
        let (_, receiver) = mpsc::channel();
        let mut channel = ControlChannel::new(receiver);
        let (tx, rx) = mpsc::channel();
        let image = Arc::new(egui::ColorImage::new([2, 2], vec![egui::Color32::WHITE; 4]));
        let finished = Finished::new(1, Some("screen.png".into()), None, CaptureGeometry::new([2.0, 2.0], 4096), Some(tx), Ok(image));
        finish_captures(h.state(), &mut channel, vec![finished]);
        assert_eq!(rx.try_recv().unwrap()["ok"], true);
        let intent = if page { WriteIntent::Save } else { WriteIntent::SaveAs };
        assert_eq!(*files.writes.lock().unwrap(), vec![("render.png".into(), intent), ("refused.png".into(), intent), ("screen.png".into(), intent)]);
        assert!(files.inner.read(Path::new("render.png")).unwrap().starts_with(b"\x89PNG"));
        assert!(files.inner.read(Path::new("refused.png")).is_err());
        assert!(files.inner.read(Path::new("screen.png")).unwrap().starts_with(b"\x89PNG"));
    }
}
