//! The host service the Camera Format panel drives: model state, install, consented download and
//! the cached-matte processing loop.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deckcraft_matte::Accelerator;
use deckcraft_matte::compositing::CompositeOptions;
use deckcraft_matte::frame::RgbaFrame;
use deckcraft_matte::service::{MatteService, ModelState, Timings};
use deckcraft_matte::{Matte, MatteError, Segmenter};

use crate::model::{self, RtenSegmenter};
use crate::worker::MatteWorker;

/// The default minimum time between inference runs. The measured CPU time is about 2.1 s, so a
/// shorter interval only queues a frame the worker cannot reach sooner.
pub const DEFAULT_INTERVAL_MS: u64 = 2_000;

/// What the desktop host installs into `Platform::matte`.
/// A model file's identity for cached failure invalidation: metadata that a plain copy or a
/// metadata-preserving replacement changes, without hashing 191 MB on every refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    modified: std::time::SystemTime,
    size: u64,
    /// Inode + change time on Unix, the file index on Windows, 0 elsewhere: a copy that preserves
    /// size and modification time usually still changes this.
    marker: u64,
}

pub struct Service {
    root: PathBuf,
    /// `with_root` pinned discovery to that one root; `refresh` then probes it alone instead of
    /// walking the machine's roots, so a test never depends on a model installed elsewhere.
    pinned_root: bool,
    state: ModelState,
    worker: Option<MatteWorker>,
    /// The model path the current worker was created from: a refresh can then tell a load failure
    /// for this path (keep it) from a stale worker whose path changed (drop it).
    worker_path: Option<String>,
    /// The file identity captured before the worker started loading. A failure is recorded against
    /// the bytes the worker actually read, not against a replacement that landed meanwhile.
    worker_identity: Option<FileIdentity>,
    /// The one file job at a time: a consented download or a picked-file import. Both write the
    /// same `model.onnx.part`, so they share this slot and cannot race each other.
    job: Option<std::thread::JoinHandle<()>>,
    job_state: Option<Arc<Mutex<ModelState>>>,
    /// A running download can be stopped (the panel's Cancel button), and its thread fails on the
    /// next read instead of trickling on for ever. An import has no cancel.
    job_control: Option<Arc<model::DownloadControl>>,
    /// Whether the running (or last) job was an import rather than the download.
    job_install: bool,
    /// The current `Failed` state came from a file job and stays on screen until the user acts
    /// on it; probe and load failures are re-probed by [`Service::refresh`].
    job_failed: bool,
    /// Why the last file job failed, kept beside a still-usable previous model (the state then
    /// stays `Ready`) so the panel can report the failure without making the model unusable.
    job_error: Option<String>,
    /// The model path whose worker load failed, so `refresh` only starts a new load when the
    /// ready path actually changed: re-hashing 191 MB every probe interval would be worse than
    /// the cached failure.
    failed_load_path: Option<std::path::PathBuf>,
    /// The file identity the failure belongs to: replacing the model in place at the same path
    /// must clear the cached failure so the new bytes are tried, including a copy that preserves
    /// size and modification time.
    failed_load_identity: Option<FileIdentity>,
    /// The model file identity last observed at the probed path, and a counter that changes when it
    /// changes or a job succeeds: the panel mirrors this into the engine's loader cache.
    last_model_identity: Option<FileIdentity>,
    generation: u64,
    interval: Duration,
    accelerator: Accelerator,
}

impl Default for Service {
    fn default() -> Self {
        Service::new(DEFAULT_INTERVAL_MS)
    }
}

impl Service {
    /// Discover the model now. No network, no load until the first frame asks for a matte.
    pub fn new(interval_ms: u64) -> Self {
        let install_root = model::model_roots().into_iter().next().unwrap_or_else(|| PathBuf::from("models"));
        let (_, state) = model::probe();
        Self::with_state(install_root, state, interval_ms, false)
    }

    /// A service over one explicit model root, for tests and for a host that decides where the
    /// model belongs. The state comes from that root alone, so a test never depends on a model
    /// installed on the machine.
    pub fn with_root(root: PathBuf, interval_ms: u64) -> Self {
        let path = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        let state = match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == deckcraft_matte::manifest::MODEL_BYTES => {
                ModelState::Ready { path: path.display().to_string(), root: root.clone(), bytes: deckcraft_matte::manifest::MODEL_BYTES }
            }
            _ => model::missing_state(&root),
        };
        Self::with_state(root, state, interval_ms, true)
    }

    fn with_state(root: PathBuf, state: ModelState, interval_ms: u64, pinned_root: bool) -> Self {
        Service {
            root,
            pinned_root,
            state,
            worker: None,
            worker_path: None,
            worker_identity: None,
            failed_load_identity: None,
            last_model_identity: None,
            generation: 0,
            job: None,
            job_state: None,
            job_control: None,
            job_install: false,
            job_failed: false,
            job_error: None,
            failed_load_path: None,
            interval: Duration::from_millis(interval_ms.clamp(0, 60_000)),
            accelerator: Accelerator::default(),
        }
    }

    /// The directory installs go into (the first root, or `$DECKCRAFT_MODELS`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Re-read the model directory. The panel calls this when it opens.
    pub fn refresh(&mut self) {
        let (root, state) = if self.pinned_root { model::probe_roots(std::slice::from_ref(&self.root)) } else { model::probe() };
        // Keep the installation root separate from whichever root discovery found the model in.
        if self.pinned_root {
            self.root = root;
        }
        let identity = match &state {
            ModelState::Ready { root, .. } => Self::file_identity(&deckcraft_matte::manifest::MANIFEST.path_in(root)),
            _ => None,
        };
        if identity != self.last_model_identity {
            self.last_model_identity = identity;
            self.generation = self.generation.wrapping_add(1);
        }
        if self.job.is_some() {
            return;
        }
        // A worker whose load failed keeps that failure for ever. Drop it only when the ready path
        // changed (a model installed under another root, or a stale worker from a previous path):
        // replacing the file in place keeps the same path, and re-hashing 191 MB on every probe
        // would be worse than keeping the cached failure until the user installs again.
        // A cached load failure belongs to one file identity: if the file at that path was
        // replaced in place (same path, new bytes — including a wrong-size replacement that a
        // later correct file must be allowed to replace), forget the failure and try again.
        if let Some(failed_path) = self.failed_load_path.clone() {
            if self.failed_load_identity != Self::file_identity(&failed_path) {
                if self.worker_path.as_deref() == Some(failed_path.to_string_lossy().as_ref()) {
                    self.worker = None;
                    self.worker_path = None;
                    self.worker_identity = None;
                }
                self.failed_load_path = None;
                self.failed_load_identity = None;
            } else if self.state.is_ready() {
                // The worker's failure is the current answer for this unchanged file: keep it, or
                // the panel would alternate between Ready and Failed every probe interval.
                return;
            }
        }
        let load_failure = self.worker.as_ref().and_then(|w| match w.error() {
            Some(MatteError::Unavailable(detail)) => Some(detail),
            _ => None,
        });
        let load_failed = load_failure.is_some();
        if let ModelState::Ready { root, .. } = &state {
            let path = deckcraft_matte::manifest::MANIFEST.path_in(root);
            if self.worker_path.as_deref() == Some(path.to_string_lossy().as_ref())
                && self.worker_identity.as_ref() == identity.as_ref()
                && load_failed
            {
                // A worker that already failed to load this path is the current answer even before
                // a frame consumes its error: publish that failure now, keep the worker (so the
                // file is not hashed again), and remember the path. A repair job failure already
                // published by `poll_job` is sticky and wins: replacing it with the older worker
                // error would hide why the repair the user just tried did not take.
                if let Some(detail) = load_failure
                    && !self.job_failed
                {
                    self.state = ModelState::Failed { detail };
                }
                self.failed_load_path = Some(path);
                self.failed_load_identity = self.worker_identity;
                return;
            }
            if load_failed {
                self.worker = None;
                self.worker_path = None;
                self.worker_identity = None;
                self.failed_load_path = None;
                self.failed_load_identity = None;
            }
        }
        // Only a file-job failure is sticky: the panel should keep showing why the job failed
        // until the user acts on it. A wrong-size file or a load failure is re-probed, so deleting
        // or replacing the bad file clears it.
        if self.job_failed && !state.is_ready() {
            return;
        }
        self.job_failed = false;
        // A worker built from the previous file must not keep answering for a model that is now
        // missing or different: drop it before publishing the new state, but keep an unchanged one.
        if self.worker.is_some() {
            let identity = match &state {
                ModelState::Ready { root, .. } => Self::file_identity(&deckcraft_matte::manifest::MANIFEST.path_in(root)),
                _ => None,
            };
            // No usable model means the old worker is stale; with a model, compare the identity
            // taken from the real root path (non-UTF-8 roots survive) rather than a lossy string.
            let stale = match &state {
                ModelState::Ready { .. } => self.worker_identity != identity,
                _ => true,
            };
            if stale {
                self.worker = None;
                self.worker_path = None;
                self.worker_identity = None;
                self.failed_load_path = None;
                self.failed_load_identity = None;
            }
        }
        self.state = state;
    }

    /// The identity of the file a worker loads: replacement detection needs more than the path,
    /// and more than size + modification time (a metadata-preserving copy keeps both).
    fn file_identity(path: &std::path::Path) -> Option<FileIdentity> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let size = meta.len();
        let sampled = crate::model::RtenSegmenter::sampled_identity(path).rotate_left(41);
        #[cfg(unix)]
        let marker = {
            use std::os::unix::fs::MetadataExt;
            meta.ino() ^ (meta.ctime() as u64).rotate_left(17) ^ meta.ctime_nsec() as u64 ^ sampled
        };
        #[cfg(windows)]
        let marker = {
            use std::os::windows::fs::MetadataExt;
            meta.creation_time() ^ sampled
        };
        #[cfg(not(any(unix, windows)))]
        let marker = sampled;
        Some(FileIdentity { modified, size, marker })
    }

    /// Create the worker, if there is not one. The model is loaded on the worker's own thread: a
    /// 191 MB verify and a graph parse must not block the caller, so this returns as soon as the
    /// thread is spawned and [`MatteService::process`] answers `None` until the first matte.
    fn ensure_worker(&mut self) -> Result<(), MatteError> {
        if self.worker.is_some() {
            return Ok(());
        }
        let path = match &self.state {
            ModelState::Ready { root, .. } => deckcraft_matte::manifest::MANIFEST.path_in(root),
            other => return Err(MatteError::Unavailable(other.message())),
        };
        // Snapshot the file before the load starts: a replacement that lands while the worker is
        // reading must not be recorded as the identity of the old bytes' failure.
        let worker_identity = Self::file_identity(&path);
        let worker_path = path.to_string_lossy().into_owned();
        let target = path;
        let worker = MatteWorker::with_loader(
            Box::new(move || RtenSegmenter::load(&target).map(|s| Box::new(s) as Box<dyn Segmenter>).map_err(MatteError::Unavailable)),
            self.interval,
        )
        .inspect_err(|e| {
            self.state = ModelState::Failed { detail: e.message() };
        })?;
        self.worker = Some(worker);
        self.worker_path = Some(worker_path);
        self.worker_identity = worker_identity;
        Ok(())
    }

    fn poll_job(&mut self) {
        let Some(handle) = &self.job else { return };
        if !handle.is_finished() {
            if let Some(shared) = &self.job_state
                && let Ok(s) = shared.lock()
            {
                self.state = s.clone();
            }
            return;
        }
        if let Some(h) = self.job.take() {
            let _ = h.join();
        }
        self.job_install = false;
        self.job_control = None;
        // The thread records why the job failed. Probing the disk cannot tell a network
        // error, a size mismatch or a hash failure from "never installed" — both leave no
        // file — so keep the failure sentence for the panel.
        let failure =
            self.job_state.take().and_then(|shared| shared.lock().ok().map(|s| s.clone())).filter(|s| matches!(s, ModelState::Failed { .. }));
        // A *successful* job replaced the model file: drop the worker whatever it was doing (even
        // a load still in flight on the old bytes), so the next frame loads the new file. A failed
        // job left the file alone, so its worker failure stays for the panel and retry path.
        if failure.is_none() {
            self.worker = None;
            self.worker_path = None;
            self.worker_identity = None;
            self.failed_load_path = None;
            self.failed_load_identity = None;
            self.generation = self.generation.wrapping_add(1);
        }
        self.refresh();
        if let Some(failed) = failure {
            if let ModelState::Failed { detail } = &failed {
                log::warn!("camera background model file job did not install: {detail}");
                self.job_error = Some(detail.clone());
            }
            // A previously installed model stays usable; `job_error` reports the failed job
            // beside it. Only with no usable model does the state itself become `Failed`.
            if !self.state.is_ready() {
                self.job_failed = true;
                self.state = failed;
            }
        }
    }
}

impl MatteService for Service {
    fn state(&mut self) -> ModelState {
        self.poll_job();
        self.state.clone()
    }

    fn job_error(&self) -> Option<String> {
        self.job_error.clone()
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn refresh(&mut self) {
        Service::refresh(self);
    }

    fn install(&mut self, path: &str) -> Result<(), String> {
        // A finished job no longer blocks an install; a running one does: both write the same
        // `model.onnx.part`, so racing them can install a truncated file. The copy and the hash
        // of a ~191 MB file run on this thread's own job, never on the panel's.
        self.poll_job();
        if self.job.is_some() {
            return Err("a model download or import is running: wait for it to finish before importing the model".into());
        }
        let root = self.root.clone();
        let path = path.to_string();
        let shared = Arc::new(Mutex::new(ModelState::Installing));
        let progress = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("deckcraft-matte-install".into())
            .spawn(move || {
                let outcome = match model::install_from(Path::new(&path), &root) {
                    Ok(target) => {
                        ModelState::Ready { path: target.display().to_string(), root: root.clone(), bytes: deckcraft_matte::manifest::MODEL_BYTES }
                    }
                    Err(e) => ModelState::Failed { detail: e },
                };
                if let Ok(mut s) = progress.lock() {
                    *s = outcome;
                }
            })
            .map_err(|e| format!("cannot start the model import: {e}"))?;
        self.job = Some(handle);
        self.job_state = Some(shared);
        self.job_control = None;
        self.job_install = true;
        self.job_failed = false;
        self.job_error = None;
        self.state = ModelState::Installing;
        Ok(())
    }

    fn start_download(&mut self) -> Result<(), String> {
        // A finished job must not block a retry: `job` is `Some` until the next poll joins it.
        self.poll_job();
        if self.job.is_some() {
            if self.job_install {
                return Err("a model import is running: wait for it to finish before downloading the model".into());
            }
            return Ok(());
        }
        let root = self.root.clone();
        let control = Arc::new(model::DownloadControl::new(model::DOWNLOAD_TIMEOUT));
        let shared = Arc::new(Mutex::new(ModelState::Downloading { received: 0, total: deckcraft_matte::manifest::MODEL_BYTES }));
        let progress = Arc::clone(&shared);
        let download_control = Arc::clone(&control);
        let handle = std::thread::Builder::new()
            .name("deckcraft-matte-download".into())
            .spawn(move || {
                let mut on_progress = |received: u64, total: u64| {
                    if let Ok(mut s) = progress.lock() {
                        *s = ModelState::Downloading { received, total };
                    }
                };
                if let Err(e) = model::download_to(&root, &download_control, &mut on_progress)
                    && let Ok(mut s) = progress.lock()
                {
                    *s = ModelState::Failed { detail: e };
                }
            })
            .map_err(|e| format!("cannot start the download: {e}"))?;
        self.job = Some(handle);
        self.job_state = Some(shared);
        self.job_control = Some(control);
        self.job_install = false;
        self.job_failed = false;
        self.job_error = None;
        self.state = ModelState::Downloading { received: 0, total: deckcraft_matte::manifest::MODEL_BYTES };
        Ok(())
    }

    fn cancel_download(&mut self) {
        if let Some(control) = &self.job_control {
            control.cancel();
        }
        self.poll_job();
    }

    fn process(&mut self, frame: &RgbaFrame, options: &CompositeOptions, replacement: Option<&RgbaFrame>) -> Result<Option<RgbaFrame>, MatteError> {
        if options.mode == deckcraft_model::CameraBackgroundMode::Normal {
            return Ok(Some(frame.clone()));
        }
        self.poll_job();
        self.ensure_worker()?;
        let result = match self.worker.as_ref() {
            Some(worker) => worker.process(frame, options, replacement, true),
            None => return Err(MatteError::Unavailable("worker did not start".into())),
        };
        // The worker's own load failed: say so in the model state, and keep the error on the
        // worker so the 191 MB file is not re-verified on every frame. A sticky repair-job error
        // already published by `poll_job` wins, as in `refresh`, so processing another frame does
        // not replace it with the older worker error.
        if let Err(MatteError::Unavailable(detail)) = &result
            && !self.job_failed
        {
            if let ModelState::Ready { root, .. } = &self.state {
                self.failed_load_path = Some(deckcraft_matte::manifest::MANIFEST.path_in(root));
                self.failed_load_identity = self.worker_identity;
            }
            self.state = ModelState::Failed { detail: detail.clone() };
        }
        result
    }

    fn timings(&self) -> Timings {
        self.worker.as_ref().map(MatteWorker::timings).unwrap_or_default()
    }

    fn unavailable_reason(&mut self) -> Option<String> {
        self.poll_job();
        match &self.state {
            ModelState::Ready { .. } => None,
            other => Some(other.message()),
        }
    }

    fn last_matte(&mut self) -> Option<Matte> {
        self.worker.as_ref().and_then(MatteWorker::latest).map(|m| (*m).clone())
    }

    fn accelerator(&self) -> Accelerator {
        self.accelerator
    }

    fn set_accelerator(&mut self, accelerator: Accelerator) -> Result<(), String> {
        if accelerator == Accelerator::Cpu {
            self.accelerator = Accelerator::Cpu;
            Ok(())
        } else {
            Err(deckcraft_matte::ACCELERATOR_UNAVAILABLE.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `install` and a running download both write a temporary file in the model directory; racing
    /// them can install a truncated file. A finished download must not block a later install.
    #[test]
    fn install_is_refused_while_a_download_runs() {
        let dir = crate::test_temp::TempDir::new("install-race");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        // The thread stays alive until this test releases it, so a slow CI machine cannot
        // finish the "download" before `install` looks.
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        s.job = Some(std::thread::spawn(move || {
            let _ = rx.recv();
        }));
        let e = s.install("picked-model.onnx").expect_err("download running");
        assert!(e.contains("download"), "{e}");
        drop(tx);
        if let Some(h) = s.job.take() {
            let _ = h.join();
        }
    }

    /// An import returns at once and reports its outcome through `state`: the copy and hash of a
    /// ~191 MB file must not run on the panel's thread.
    #[test]
    fn an_install_runs_in_the_background_and_reports_its_failure() {
        let dir = crate::test_temp::TempDir::new("async-install");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        let picked = dir.path().join("picked.onnx");
        std::fs::write(&picked, b"not the model").expect("file");
        s.install(&picked.to_string_lossy()).expect("the job started without blocking");
        assert!(matches!(s.state, ModelState::Installing), "{:?}", s.state);
        let mut outcome = None;
        for _ in 0..400 {
            match s.state() {
                ModelState::Installing => std::thread::sleep(Duration::from_millis(5)),
                other => {
                    outcome = Some(other);
                    break;
                }
            }
        }
        match outcome.expect("the import finished") {
            ModelState::Failed { detail } => assert!(detail.contains("model") || detail.contains("bytes"), "{detail}"),
            other => panic!("{other:?}"),
        }
    }

    /// An import and a download write the same temporary file: neither starts while the other
    /// runs.
    #[test]
    fn a_download_is_refused_while_an_install_runs() {
        let dir = crate::test_temp::TempDir::new("install-blocks-download");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        s.job = Some(std::thread::spawn(move || {
            let _ = rx.recv();
        }));
        s.job_install = true;
        let e = s.start_download().expect_err("import running");
        assert!(e.contains("import"), "{e}");
        drop(tx);
        if let Some(h) = s.job.take() {
            let _ = h.join();
        }
    }

    /// The model state comes from the service's own root, so a model installed on the machine does
    /// not make this test vacuous.
    #[test]
    fn a_missing_model_is_named_and_a_normal_frame_needs_no_model() {
        let dir = crate::test_temp::TempDir::new("missing");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        let message = s.state().message();
        assert!(message.contains("not installed"), "{message}");
        let f = RgbaFrame::solid(8, 8, [1, 2, 3, 255]).expect("frame");
        let out = s.process(&f, &CompositeOptions::new(deckcraft_model::CameraBackgroundMode::Normal), None).expect("normal").expect("returned");
        assert_eq!(out, f);
    }

    /// A download that fails leaves no file, so probing the disk cannot say why: the panel must
    /// still show the thread's sentence instead of "not installed".
    /// Only a download failure is sticky: a probe or load failure is re-read when the panel
    /// refreshes, so deleting or replacing the bad file clears the sentence.
    #[test]
    fn a_stale_probe_failure_clears_on_refresh() {
        let mut s = Service::new(0);
        s.state = ModelState::Failed { detail: "old probe failure".into() };
        s.refresh();
        assert!(!matches!(&s.state, ModelState::Failed { detail } if detail == "old probe failure"), "{:?}", s.state);
    }

    /// The sentence a failed download left behind survives the panel's refresh: a probe that finds
    /// no file cannot say why the download failed.
    #[test]
    fn a_download_failure_is_sticky_until_acted_on() {
        let dir = crate::test_temp::TempDir::new("sticky");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        s.job_failed = true;
        s.state = ModelState::Failed { detail: "download failed: connection reset".into() };
        s.refresh();
        assert!(matches!(&s.state, ModelState::Failed { detail } if detail.contains("connection reset")), "{:?}", s.state);
    }

    /// A failed download reports the thread's sentence, not "not installed": the state comes from
    /// the service's own temporary root, so this is unconditional. The handle is finished first so
    /// `state()` runs the production completion path instead of reading the active job.
    #[test]
    fn a_failed_download_keeps_the_threads_sentence() {
        let dir = crate::test_temp::TempDir::new("download-sentence");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        let shared = Arc::new(Mutex::new(ModelState::Failed { detail: "download failed: connection reset".into() }));
        s.job = Some(std::thread::spawn(|| {}));
        s.job_state = Some(Arc::clone(&shared));
        for _ in 0..400 {
            if s.job.as_ref().is_some_and(|h| h.is_finished()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.job.as_ref().is_some_and(|h| h.is_finished()), "the download thread finished");
        match s.state() {
            ModelState::Failed { detail } => assert!(detail.contains("connection reset"), "{detail}"),
            other => panic!("{other:?}"),
        }
    }

    /// A failed import while an older model file still matches the manifest size must not hide the
    /// import error: the previous model stays usable and the job failure is reported beside it.
    #[test]
    fn a_failed_import_keeps_the_previous_model_usable_and_reports_the_error() {
        let dir = crate::test_temp::TempDir::new("import-over-model");
        let root = dir.path().to_path_buf();
        let model = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(model.parent().expect("model parent")).expect("dir");
        std::fs::File::create(&model).expect("model").set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("sparse model");
        let mut s = Service::with_root(root, 0);
        assert!(s.state().is_ready(), "the existing size-matching model is ready");
        let picked = dir.path().join("picked.onnx");
        std::fs::write(&picked, b"not the model").expect("picked file");
        s.install(&picked.to_string_lossy()).expect("the import job started");
        for _ in 0..400 {
            if !matches!(s.state(), ModelState::Installing) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.state().is_ready(), "the existing model stays usable: {:?}", s.state());
        let error = s.job_error().expect("the failed import is reported");
        assert!(error.contains("bytes") || error.contains("model"), "{error}");
        assert_eq!(s.job_error().as_deref(), Some(error.as_str()), "the failure stays visible on later polls");
    }

    /// A worker that already failed to load the installed model keeps that failure across a
    /// refresh even if no frame has consumed its error yet; a refresh must neither drop it (and
    /// re-hash the file) nor report the model ready.
    #[test]
    fn a_worker_load_failure_survives_a_refresh_before_a_frame_consumes_it() {
        let dir = crate::test_temp::TempDir::new("load-failure-refresh");
        let root = dir.path().to_path_buf();
        let model = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(model.parent().expect("model parent")).expect("dir");
        std::fs::File::create(&model).expect("model").set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("sparse model");
        let mut s = Service::with_root(root, 0);
        assert!(s.state().is_ready(), "the size-matching model is ready");
        s.ensure_worker().expect("the worker starts");
        for _ in 0..2000 {
            if s.worker.as_ref().is_some_and(|w| w.error().is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.worker.as_ref().is_some_and(|w| w.error().is_some()), "the worker's load failed");
        assert!(s.failed_load_path.is_none(), "no frame has consumed the error yet");
        s.refresh();
        assert!(s.worker.is_some(), "the failed worker for this path is kept");
        assert!(s.failed_load_path.is_some(), "the failed path is remembered");
        assert!(
            matches!(&s.state, ModelState::Failed { .. }),
            "the refresh publishes the worker's failure before another frame consumes it: {:?}",
            s.state
        );
        let f = RgbaFrame::solid(8, 8, [1, 2, 3, 255]).expect("frame");
        let opts = CompositeOptions::new(deckcraft_model::CameraBackgroundMode::Removed);
        assert!(matches!(s.process(&f, &opts, None), Err(MatteError::Unavailable(_))), "the kept worker reports its failure");
        assert!(!s.state.is_ready(), "the load failure is the model state now");
        s.refresh();
        assert!(!s.state.is_ready(), "a later refresh keeps the failure for the same path");
    }

    /// A failed repair import published by `poll_job` must stay the model state on later
    /// refreshes instead of reverting to the retained worker's older load failure; the worker
    /// failure still owns invalidation when the model file's identity changes.
    #[test]
    fn a_failed_repair_error_survives_a_refresh_over_a_failed_worker() {
        let dir = crate::test_temp::TempDir::new("failed-repair-over-failed-worker");
        let root = dir.path().to_path_buf();
        let model = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(model.parent().expect("model parent")).expect("dir");
        std::fs::File::create(&model).expect("model").set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("sparse model");
        let mut s = Service::with_root(root, 0);
        s.ensure_worker().expect("worker");
        wait_for_load_failure(&mut s);
        // A repair import of a wrong-size file fails while the expected-size (unloadable) model
        // is retained; `poll_job` publishes the import error and marks the job sticky.
        let picked = dir.path().join("picked.onnx");
        std::fs::write(&picked, b"not the model").expect("picked file");
        s.install(&picked.to_string_lossy()).expect("the import job started");
        // Wait for the import thread itself to end: the sticky job error is only set when the
        // job is polled to its end, not while it runs.
        for _ in 0..400 {
            let _ = s.state();
            if s.job.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.job.is_none(), "the import job has ended");
        let repair_error = match s.state() {
            ModelState::Failed { detail } => detail,
            other => panic!("the failed import is published: {other:?}"),
        };
        assert!(s.job_failed, "the failed repair job is sticky");
        s.refresh();
        match s.state() {
            ModelState::Failed { detail } => assert_eq!(detail, repair_error, "the repair error stays visible across refreshes"),
            other => panic!("the repair error was replaced: {other:?}"),
        }
        assert_eq!(s.job_error().as_deref(), Some(repair_error.as_str()));
    }

    fn wait_for_load_failure(s: &mut Service) {
        for _ in 0..2000 {
            if s.worker.as_ref().is_some_and(|w| w.error().is_some()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the worker's load did not fail");
    }

    /// A cached load failure belongs to one file identity: replacing the model in place (same
    /// path, same size, newer bytes) must clear it, and a wrong-size replacement must also clear
    /// it so a later correct file can be tried.
    #[test]
    fn replacing_the_model_at_the_same_path_clears_the_cached_load_failure() {
        let dir = crate::test_temp::TempDir::new("replace-in-place");
        let root = dir.path().to_path_buf();
        let model = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(model.parent().expect("model parent")).expect("dir");
        std::fs::File::create(&model).expect("model").set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("sparse model");
        let mut s = Service::with_root(root, 0);
        s.ensure_worker().expect("worker");
        wait_for_load_failure(&mut s);
        s.refresh();
        assert!(s.failed_load_path.is_some(), "the load failure is cached");
        assert!(!s.state.is_ready(), "the failure is published");
        // Replace the file in place: same size, new identity.
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        let file = std::fs::OpenOptions::new().write(true).open(&model).expect("model");
        file.set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("size");
        file.set_times(std::fs::FileTimes::new().set_modified(later)).expect("mtime");
        drop(file);
        s.refresh();
        assert!(s.failed_load_path.is_none(), "the cached failure is cleared for a new file identity");
        assert!(s.worker.is_none(), "the worker from the old bytes is dropped");
        assert!(s.state.is_ready(), "the size-matching replacement is probed ready: {:?}", s.state);
        // A wrong-size replacement also clears the cache instead of keeping the stale load failure.
        s.ensure_worker().expect("second worker");
        wait_for_load_failure(&mut s);
        s.refresh();
        assert!(s.failed_load_path.is_some(), "the second load failure is cached");
        let earlier_file = std::fs::OpenOptions::new().write(true).open(&model).expect("model");
        earlier_file.set_len(deckcraft_matte::manifest::MODEL_BYTES / 2).expect("truncate");
        earlier_file.set_times(std::fs::FileTimes::new().set_modified(later + Duration::from_secs(60))).expect("mtime");
        drop(earlier_file);
        s.refresh();
        assert!(s.failed_load_path.is_none(), "the wrong-size replacement clears the stale load failure");
        assert!(!s.state.is_ready(), "the probe's wrong-size failure is reported instead: {:?}", s.state);
    }

    /// A replacement that lands while the worker is loading must not inherit the old failure: the
    /// failure belongs to the bytes the worker read, so the next refresh retries the successor.
    #[test]
    fn a_replacement_during_the_load_is_not_attributed_to_the_old_failure() {
        let dir = crate::test_temp::TempDir::new("replace-during-load");
        let root = dir.path().to_path_buf();
        let model = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(model.parent().expect("model parent")).expect("dir");
        std::fs::File::create(&model).expect("model").set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("sparse model");
        let mut s = Service::with_root(root, 0);
        s.ensure_worker().expect("worker");
        // The worker's identity was captured already; replace the file before the failure lands.
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        let file = std::fs::OpenOptions::new().write(true).open(&model).expect("model");
        file.set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("size");
        file.set_times(std::fs::FileTimes::new().set_modified(later)).expect("mtime");
        drop(file);
        wait_for_load_failure(&mut s);
        s.refresh();
        assert!(s.failed_load_path.is_none(), "the successor is not treated as the failed bytes");
        assert!(s.worker.is_none(), "the worker for the old bytes is dropped");
        assert!(s.state.is_ready(), "the successor is probed ready: {:?}", s.state);
    }

    /// A copy that preserves size and modification time still changes the identity marker (inode /
    /// change time on Unix), so the repaired model is retried instead of keeping the old failure.
    #[cfg(unix)]
    #[test]
    fn a_metadata_preserving_replacement_clears_the_cached_load_failure() {
        use std::io::Write as _;

        let dir = crate::test_temp::TempDir::new("metadata-preserving-replacement");
        let root = dir.path().to_path_buf();
        let model = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(model.parent().expect("model parent")).expect("dir");
        std::fs::File::create(&model).expect("model").set_len(deckcraft_matte::manifest::MODEL_BYTES).expect("sparse model");
        let modified = std::fs::metadata(&model).expect("metadata").modified().expect("mtime");
        let mut s = Service::with_root(root, 0);
        s.ensure_worker().expect("worker");
        wait_for_load_failure(&mut s);
        s.refresh();
        assert!(s.failed_load_path.is_some(), "the failure is cached");
        let mut file = std::fs::OpenOptions::new().write(true).open(&model).expect("model");
        file.write_all(b"replace").expect("write new bytes");
        file.set_times(std::fs::FileTimes::new().set_modified(modified)).expect("preserve mtime");
        drop(file);
        s.refresh();
        assert!(s.failed_load_path.is_none(), "a metadata-preserving replacement is detected");
        assert!(s.worker.is_none(), "the old worker is dropped");
        assert!(s.state.is_ready(), "the replacement is tried again: {:?}", s.state);
    }

    /// A finished job that replaced the model file drops the old worker even when it had not
    /// reported a load failure yet: a load still running on the old bytes must not fail later and
    /// mark the freshly installed model unusable.
    #[test]
    fn a_successful_job_drops_the_old_worker_even_without_a_recorded_failure() {
        let dir = crate::test_temp::TempDir::new("replace-worker");
        let mut s = Service::with_root(dir.path().to_path_buf(), 0);
        s.worker = Some(MatteWorker::new(Box::new(deckcraft_matte::EllipseSegmenter::default()), Duration::from_millis(0)).expect("worker"));
        let shared = Arc::new(Mutex::new(ModelState::Ready { path: "model.onnx".into(), root: std::path::PathBuf::new(), bytes: 1 }));
        s.job = Some(std::thread::spawn(|| {}));
        s.job_state = Some(Arc::clone(&shared));
        for _ in 0..400 {
            if s.job.as_ref().is_some_and(|h| h.is_finished()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.job.as_ref().is_some_and(|h| h.is_finished()), "the model job finished");
        let _ = s.state();
        assert!(s.worker.is_none(), "a successful job replaces the worker that was loading the old file");
    }

    /// A model the hash check accepts but RTen cannot load is remembered as the state, so the
    /// next frame does not re-hash and re-parse the file. The load runs on the worker thread, so
    /// the failure becomes visible a moment after the first call.
    #[test]
    fn a_model_that_cannot_load_is_not_retried_on_every_frame() {
        let dir = crate::test_temp::TempDir::new("load");
        let root = dir.path().to_path_buf();
        let path = deckcraft_matte::manifest::MANIFEST.path_in(&root);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, b"not the model").expect("file");
        let mut s = Service::with_root(root.clone(), 0);
        s.state = ModelState::Ready { path: path.display().to_string(), root, bytes: 13 };
        let f = RgbaFrame::solid(8, 8, [1, 2, 3, 255]).expect("frame");
        let opts = CompositeOptions::new(deckcraft_model::CameraBackgroundMode::Removed);
        let mut first = None;
        for _ in 0..200 {
            match s.process(&f, &opts, None) {
                Err(e) => {
                    first = Some(e.message());
                    break;
                }
                Ok(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        let first = first.expect("the worker's load failure is reported");
        assert!(first.contains("bytes") || first.contains("unusable"), "{first}");
        assert!(matches!(&s.state, ModelState::Failed { .. }), "the load failure is the model state now: {:?}", s.state);
        std::fs::remove_file(&path).expect("remove");
        let second = s.process(&f, &opts, None).expect_err("still remembered").message();
        assert_eq!(first, second, "the failure is cached, not re-probed");
    }
}
