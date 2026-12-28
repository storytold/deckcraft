//! Live captions in the slide show: the host side of `deckcraft-asr`.
//!
//! The provider owns a thread that captures the microphone and runs Whisper; this module only
//! starts and stops it, polls the events that arrived since the last frame, and keeps the text
//! the show draws. Nothing here waits for inference.
//!
//! Subtitles are per-user settings (`Prefs::subtitles`), not deck state. The modal dialog and
//! the ribbon group set them through the `show.subtitles` command, so the control channel, the
//! CLI and MCP can do the same.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;

use deckcraft_asr::caption::{self, LayoutInput};
use deckcraft_asr::{
    Accelerator, Event, ModelManifest, ModelState, ModelStatus, ProviderState, ProviderStatus, SubtitleSettings, Transcriber, model, whisper_tiny,
};
use deckcraft_engine::file_access;
use egui::{Align2, Color32, CornerRadius, Pos2, Rect, pos2};

use crate::SlideApp;
use crate::services::ModelDownloadFn;
use crate::theme;

/// A download in progress.
pub struct DownloadJob {
    rx: Receiver<DownloadEvent>,
    /// Set by Cancel: progress and the result are no longer delivered to the dialog.
    cancel: Arc<AtomicBool>,
    pub done: u64,
    pub total: u64,
    /// The grant in force when the download was started; completion is verified under it.
    roots: Option<Arc<file_access::AutomationRoots>>,
    /// The show that started the download; a late cancellation must not suppress a successor.
    show_instance: Option<u64>,
    /// The caption activation generation at cancellation; an off→on reset keeps captions starting.
    activation: u64,
}

enum DownloadEvent {
    Progress(u64, u64),
    Done(Result<(), String>),
}

impl DownloadJob {
    /// A cancel has been requested but the worker has not exited yet; the transfer cannot be
    /// aborted, so the job stays busy until it reports.
    pub fn is_cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// One background hash check. The cancellation flag stops the worker between blocks, and the
/// handle is joined by a reaper thread so closing the dialog never waits for 151 MB of hashing.
struct VerifyJob {
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    rx: Receiver<ModelStatus>,
    handle: Option<JoinHandle<()>>,
}

/// One generation per subtitle field, advanced by every successful `show.subtitles` command that
/// names the field. The dialog records its own writes per field so Cancel restores only fields no
/// newer caller has written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubtitleWrites {
    pub on: u64,
    pub spoken: u64,
    pub subtitle: u64,
    pub microphone: u64,
    pub position: u64,
    pub font_pt: u64,
    pub max_lines: u64,
    pub accelerator: u64,
}

/// The subtitle host: the provider, the caption on screen and the model's state.
pub struct Subtitles {
    /// The line the show draws: the newest partial, or the last final line.
    pub caption: Option<String>,
    provider: Option<Box<dyn Transcriber>>,
    /// The settings the running provider was started with; a change restarts it, and a failure
    /// is not retried until they change again.
    applied: Option<SubtitleSettings>,
    status: ProviderStatus,
    /// The model directory in use (found, adopted by hand, or where a download goes).
    pub model_dir: PathBuf,
    /// Where a download installs: always the host's install root, never a folder the user just
    /// picked to check (a download must not write manifest names into an arbitrary folder).
    install_dir: PathBuf,
    /// The folder the user chose by hand for this session, when one was chosen.
    adopted: Option<PathBuf>,
    model: ModelStatus,
    checked: bool,
    pub download: Option<DownloadJob>,
    /// Why the last download failed; the dialog shows it until the next attempt.
    pub download_error: Option<String>,
    /// A full hash check running off the UI thread; its result replaces `model`.
    verify: Option<VerifyJob>,
    /// Why the last background hash check never ran; the dialog shows it until the next attempt.
    pub verify_error: Option<String>,
    /// The input devices, enumerated once (a device list is not free) and reused.
    microphones: Option<Vec<String>>,
    /// The layout the last frame drew, reused while its key is unchanged.
    pub caption_cache: RefCell<CaptionCache>,
    /// Whether Subtitle Settings is open.
    pub dialog_open: bool,
    /// The settings the dialog opened with, so Cancel can put them back.
    pub dialog_baseline: Option<SubtitleSettings>,
    /// The last provider settings the dialog itself applied, so Cancel restores only what the
    /// dialog changed and leaves a newer decision made elsewhere intact.
    pub dialog_applied: Option<SubtitleSettings>,
    /// Per-field generations from `show.subtitles` writes.
    pub subtitle_writes: SubtitleWrites,
    /// The per-field generations the dialog's last successful apply recorded.
    pub dialog_writes: Option<SubtitleWrites>,
    /// An explicit Check Again must show its own hash result, not the provider's earlier one.
    explicit_check: bool,
    /// A cancelled install may be verified for the dialog, but must not retry the current show.
    suppress_retry: bool,
    /// The show instance this stream belongs to; a restarted show must not inherit its caption.
    pub(crate) show_instance: Option<u64>,
    /// The previous caption switch, so an explicit off→on clears cancelled-install suppression.
    was_on: bool,
    /// Incremented on each off→on; a cancelled completion only suppresses the same activation.
    activation: u64,
    /// The grant the last discovery ran under; a different grant must be able to re-discover.
    discovery_confined: bool,
    discovery_grant: Option<Arc<file_access::AutomationRoots>>,
    /// The grant of the command that changed the settings; startup and retries keep it.
    start_roots: Option<Arc<file_access::AutomationRoots>>,
    /// The show instance the remembered grant started; `None` means a command before the show.
    start_roots_show: Option<u64>,
}

impl Default for Subtitles {
    fn default() -> Self {
        Subtitles {
            caption: None,
            provider: None,
            applied: None,
            status: ProviderStatus::idle(),
            model_dir: PathBuf::new(),
            install_dir: PathBuf::new(),
            adopted: None,
            model: ModelStatus::default(),
            checked: false,
            download: None,
            download_error: None,
            verify: None,
            verify_error: None,
            microphones: None,
            caption_cache: RefCell::new(CaptionCache::default()),
            dialog_open: false,
            dialog_baseline: None,
            dialog_applied: None,
            subtitle_writes: SubtitleWrites::default(),
            dialog_writes: None,
            explicit_check: false,
            suppress_retry: false,
            show_instance: None,
            was_on: false,
            activation: 0,
            discovery_confined: false,
            discovery_grant: None,
            start_roots: None,
            start_roots_show: None,
        }
    }
}

impl Drop for Subtitles {
    fn drop(&mut self) {
        self.cancel_verification();
    }
}

impl Subtitles {
    /// The provider's last reported state.
    pub fn status(&self) -> ProviderStatus {
        self.status.clone()
    }

    /// Whether live subtitles can run: the model is installed and hash-verified (and, in the
    /// browser, never). Presence alone is not "installed" until the background check agrees,
    /// and a check that never started leaves an explicit error instead of availability.
    pub fn available(&mut self) -> bool {
        self.ensure_checked();
        self.poll_verification();
        // A check that never started leaves presence-only state behind: it is not verified, so
        // the model is not available until a later check runs and reports.
        cfg!(not(target_arch = "wasm32")) && self.model.state == ModelState::Ready && !self.is_verifying() && self.verify_error.is_none()
    }

    /// Look for the model once. Presence is cheap, but it is not proof: a present directory is
    /// hashed off the UI thread, and the state stays unverified until the result arrives.
    pub fn ensure_checked(&mut self) {
        let current = file_access::current();
        let preserve_explicit = self.explicit_check;
        // A Check Again result is fresher than any later automatic re-discovery, but the scope
        // marker still advances so a later automatic pass uses the current grant.
        if self.explicit_check {
            let same_scope = self.discovery_confined == current.is_some()
                && match (&self.discovery_grant, &current) {
                    (Some(previous), Some(current)) => Arc::ptr_eq(previous, current),
                    (None, None) => true,
                    _ => false,
                };
            self.discovery_confined = current.is_some();
            self.discovery_grant = current.clone();
            if same_scope {
                return;
            }
            // A verdict obtained under another grant is not evidence for this caller: drop the
            // cached diagnosis, but keep the operator's selected folder. Keep `explicit_check`
            // itself so the old provider's verdict cannot supersede this explicit check until a
            // newer provider load starts.
            self.checked = false;
            self.model = ModelStatus::default();
        }
        let same_scope = self.checked
            && self.discovery_confined == current.is_some()
            && match (&self.discovery_grant, &current) {
                (Some(previous), Some(current)) => Arc::ptr_eq(previous, current),
                (None, None) => true,
                _ => false,
            };
        // A different grant must be able to re-discover; a manual folder is never discarded.
        if same_scope {
            return;
        }
        self.checked = true;
        if let Some(dir) = self.adopted.clone() {
            // Keep the manual selection, but reconcile its diagnosis under the new grant.
            self.discovery_confined = current.is_some();
            self.discovery_grant = current.clone();
            self.verify_off_thread(dir);
            if preserve_explicit {
                self.explicit_check = true;
            }
            return;
        }
        self.locate();
        if self.model.state != ModelState::Absent {
            let dir = self.model.dir.clone().unwrap_or_else(|| self.install_dir.clone());
            self.verify_off_thread(dir);
        }
        if preserve_explicit {
            self.explicit_check = true;
        }
    }

    /// Look again (after a download, or the user placed files by hand). Presence first, then the
    /// full hash check off the UI thread: a present but damaged file must not report `Ready`.
    pub fn refresh(&mut self) {
        self.checked = true;
        self.locate();
        let dir = self.model.dir.clone().unwrap_or_else(|| self.install_dir.clone());
        if self.model.state != ModelState::Absent {
            self.verify_off_thread(dir);
        }
    }

    fn locate(&mut self) {
        // An agent's open or recheck may only discover models it can read. Keep the root fields
        // (ordered candidates) rather than flattening them: the discovery and install APIs take
        // `ModelRoots`.
        let current = file_access::current();
        self.discovery_confined = current.is_some();
        self.discovery_grant = current.clone();
        let host_roots = model::default_roots();
        let mut roots = host_roots.clone();
        let manifest = whisper_tiny();
        if current.is_some() {
            // A grant may cover the model directory and its files but not the parent root: check
            // each candidate directory itself before discarding it.
            let authorized: Vec<PathBuf> = host_roots
                .candidates()
                .into_iter()
                .filter(|candidate| {
                    let dir = candidate.join(&manifest.id);
                    file_access::check_read_path(&dir).is_ok()
                        && manifest
                            .files
                            .iter()
                            .all(|file| file.safe_name().is_some_and(|name| file_access::check_read_path(&dir.join(name)).is_ok()))
                })
                .collect();
            roots = model::ModelRoots {
                env: authorized.first().cloned(),
                config: authorized.get(1).cloned(),
                exe: authorized.get(2).cloned(),
                source: authorized.get(3).cloned(),
            };
        }
        let (status, discovered) = model::discover_files(&roots, &manifest);
        // The install destination is the host's canonical choice, not the caller's filtered view.
        self.install_dir = model::install_dir(&host_roots, &manifest);
        let dir = if status.state == ModelState::Absent { self.install_dir.clone() } else { discovered };
        self.adopted = None;
        self.model = status;
        self.model_dir = dir;
        // A pending hash check belongs to the folder it was started for; this one replaced it.
        self.cancel_verification();
    }

    /// Use a directory the user chose by hand: any of the model files' folder. It is reported by
    /// presence at once and hashed off the UI thread, because the full check reads 151 MB. It does
    /// not become the download target: a download only ever installs under the host's root.
    pub fn adopt_dir(&mut self, dir: PathBuf) {
        self.adopted = Some(dir.clone());
        self.suppress_retry = false;
        self.verify_off_thread(dir);
        // A manual pick supersedes the running provider: its earlier Ready result must not
        // cancel the fresh hash check for the folder just chosen.
        self.explicit_check = true;
    }

    /// A direct command carries the authority it ran with into the later startup pass.
    /// Whether the current start carries a restricted command grant; its diagnostics stay out of
    /// the shared status bar.
    pub(crate) fn has_restricted_start(&self) -> bool {
        self.start_roots.is_some()
            && match self.start_roots_show {
                None => true,
                Some(show) => self.show_instance == Some(show),
            }
    }

    /// Whether a provider is still owned by the host and may have a terminal event to poll.
    pub(crate) fn has_provider(&self) -> bool {
        self.provider.is_some()
    }

    #[cfg(test)]
    pub(crate) fn suppression_active(&self) -> bool {
        self.suppress_retry
    }

    /// Remember a grant for the specific show instance the command started.
    pub(crate) fn remember_start_grant_for(&mut self, roots: Option<Arc<file_access::AutomationRoots>>, show: Option<u64>) {
        self.start_roots = roots;
        self.start_roots_show = show;
    }

    /// A new show instance starts a fresh provider even when the settings did not change.
    pub(crate) fn forget_applied(&mut self) {
        self.applied = None;
        self.suppress_retry = false;
    }

    /// Record the caption switch at the moment a command writes it, so an off→on toggle
    /// between sync passes still clears a failed start and increments the activation.
    pub(crate) fn record_switch(&mut self, on: bool) {
        if on && !self.was_on {
            self.suppress_retry = false;
            self.activation = self.activation.wrapping_add(1);
            self.applied = None;
        }
        self.was_on = on;
    }

    /// The folder the user chose by hand this session, if any. The dialog labels it as
    /// session-only: it is not searched for again.
    pub fn adopted_dir(&self) -> Option<&std::path::Path> {
        self.adopted.as_deref()
    }

    /// Paths of the model folders a confined reply must not carry: the folder in use, a folder
    /// chosen by hand, the independent download destination, and the diagnosed folder.
    pub(crate) fn redaction_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for path in [Some(self.model_dir.as_path()), self.adopted.as_deref(), Some(self.install_dir.as_path()), self.model.dir.as_deref()]
            .into_iter()
            .flatten()
        {
            if path.as_os_str().is_empty() {
                continue;
            }
            let text = path.display().to_string();
            if !text.is_empty() && !paths.contains(&text) {
                paths.push(text);
            }
        }
        paths
    }

    /// Path-bearing diagnostics the dialog would redact for a confined screenshot, with the
    /// path-free text the confined reply carries instead.
    pub(crate) fn redaction_replacements(&self) -> Vec<(String, String)> {
        let mut replacements = Vec::new();
        if self.model.state != ModelState::Ready
            && let Some(problem) = &self.model.problem
        {
            let redacted = crate::i18n::fmt(tl!("Model {state}"), &[("state", self.model.state.as_str())]);
            let summary = self.model.summary();
            if summary != redacted {
                replacements.push((summary, redacted.clone()));
            }
            if !problem.is_empty() && problem != &redacted {
                replacements.push((problem.clone(), redacted));
            }
        }
        if let Some(error) = &self.download_error {
            let redacted = tl!("the model download was refused").to_string();
            if error != &redacted {
                replacements.push((error.clone(), redacted));
            }
        }
        replacements
    }

    /// Model-state summary prefixes for the path-bearing diagnostic the dialog would redact, so a
    /// retained tree's label is replaced even if its wording differs from the cached summary.
    pub(crate) fn redaction_prefixes(&self) -> Vec<(String, String)> {
        let mut prefixes = Vec::new();
        for state in [ModelState::Incomplete, ModelState::Corrupt] {
            let prefix = format!("Model {}:", state.as_str());
            let redacted = crate::i18n::fmt(tl!("Model {state}"), &[("state", state.as_str())]);
            prefixes.push((prefix, redacted));
        }
        prefixes
    }

    /// Check Again: re-check the folder in use (including one chosen by hand) without silently
    /// falling back to the searched roots.
    pub fn recheck(&mut self) {
        self.ensure_checked();
        if self.model.state == ModelState::Absent && self.adopted.is_none() {
            // The cached absence may belong to an earlier, narrower grant: search the roots again
            // unless the operator chose a folder by hand.
            self.locate();
        }
        self.suppress_retry = false;
        let dir = if self.model_dir.as_os_str().is_empty() { self.install_dir.clone() } else { self.model_dir.clone() };
        self.verify_off_thread(dir);
        self.explicit_check = true;
    }

    /// Report `dir` by presence now and run the full hash check on a worker thread; the result
    /// replaces [`Self::model`] when it arrives.
    fn verify_off_thread(&mut self, dir: PathBuf) {
        let roots = file_access::current();
        self.verify_off_thread_under(dir, roots);
    }

    /// Verify under the grant that owns the job, not whichever frame happens to receive it.
    /// `None` is desktop authority, not "inherit this frame": a completion received during a
    /// confined automation pass keeps the desktop job's unrestricted authority.
    fn verify_off_thread_under(&mut self, dir: PathBuf, roots: Option<Arc<file_access::AutomationRoots>>) {
        fn readable(dir: &std::path::Path) -> bool {
            let manifest = whisper_tiny();
            file_access::check_read_path(dir).is_ok()
                && manifest.files.iter().all(|file| file.safe_name().is_some_and(|name| file_access::check_read_path(&dir.join(name)).is_ok()))
        }
        let denied = match roots.as_ref() {
            Some(grant) => file_access::confine(Some(grant), || !readable(&dir)),
            None => file_access::unconfined(|| !readable(&dir)),
        };
        if denied {
            self.cancel_verification();
            self.model_dir = dir.clone();
            self.model =
                ModelStatus { state: ModelState::Incomplete, dir: Some(dir), problem: Some("the model files are outside the read grant".into()) };
            self.checked = true;
            self.verify_error = Some("the model files are outside the read grant".into());
            return;
        }
        self.verify_off_thread_with(dir, move |worker_dir, worker_stop, tx| {
            std::thread::Builder::new().name("deckcraft-model-check".into()).spawn(move || {
                let check = || {
                    let manifest = whisper_tiny();
                    let readable = file_access::check_read_path(&worker_dir).is_ok()
                        && manifest
                            .files
                            .iter()
                            .all(|file| file.safe_name().is_some_and(|name| file_access::check_read_path(&worker_dir.join(name)).is_ok()));
                    if !readable {
                        return Some(ModelStatus {
                            state: ModelState::Incomplete,
                            dir: Some(worker_dir.clone()),
                            problem: Some("the model files are outside the read grant".into()),
                        });
                    }
                    model::check_dir_until(&worker_dir, &manifest, &worker_stop)
                };
                let status = match roots.as_ref() {
                    Some(grant) => file_access::confine(Some(grant), check),
                    None => file_access::unconfined(check),
                };
                if let Some(status) = status {
                    let _ = tx.send(status);
                }
            })
        });
    }

    /// Run the full hash check on a worker; `spawn` is injectable so the spawn-failure path is
    /// exercised without exhausting the host's threads.
    pub(crate) fn verify_off_thread_with<F>(&mut self, dir: PathBuf, spawn: F)
    where
        F: FnOnce(PathBuf, Arc<AtomicBool>, std::sync::mpsc::Sender<ModelStatus>) -> std::io::Result<JoinHandle<()>>,
    {
        self.cancel_verification();
        self.explicit_check = false;
        self.model = model::check_dir_files(&dir, &whisper_tiny());
        self.model_dir = dir.clone();
        self.checked = true;
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker_dir = dir.clone();
        let spawned = spawn(worker_dir, worker_stop, tx);
        match spawned {
            Ok(handle) => {
                self.verify = Some(VerifyJob { dir, stop, rx, handle: Some(handle) });
                self.verify_error = None;
            }
            Err(_) => self.verify_unavailable(),
        }
    }

    /// No thread was available for the background hash check: keep the presence-only state
    /// and report the failure instead of hashing 151 MB on the UI thread. The next check
    /// (Check Again, another download, another folder) retries off the UI thread.
    pub(crate) fn verify_unavailable(&mut self) {
        self.verify_error = Some("could not start the background check; the model state is presence-only".into());
        self.verify = None;
    }

    /// Whether a background hash check is still running (a repaint is due when it finishes).
    pub fn is_verifying(&self) -> bool {
        self.verify.is_some()
    }

    /// Stop the running check, if any. The worker sees the flag between hash blocks; its handle
    /// is joined by a reaper thread so the UI thread never waits for the hash.
    fn cancel_verification(&mut self) {
        let Some(job) = self.verify.take() else { return };
        job.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = job.handle {
            let _ = std::thread::Builder::new().name("deckcraft-model-check-reaper".into()).spawn(move || {
                let _ = handle.join();
            });
        }
    }

    /// Take the background check's result, if it has finished.
    fn poll_verification(&mut self) {
        let Some(mut job) = self.verify.take() else { return };
        match job.rx.try_recv() {
            Ok(status) => {
                let usable = status.state == ModelState::Ready;
                self.model = status;
                self.verify_error = None;
                // A start that failed for a missing or damaged model is retried once the check
                // says the model is now usable. A healthy running stream is not restarted: the
                // check finishing must not drop the audio and reload the model mid-show.
                if self.provider.is_none() && usable && !self.suppress_retry {
                    self.applied = None;
                }
                if let Some(handle) = job.handle.take() {
                    let _ = handle.join();
                }
            }
            Err(TryRecvError::Empty) => self.verify = Some(job),
            Err(TryRecvError::Disconnected) => {
                if let Some(handle) = job.handle.take() {
                    let _ = handle.join();
                }
                // The worker ended without a result: presence-only is not verified.
                self.verify_unavailable();
            }
        }
    }

    /// The input devices, enumerated once and cached: enumerating audio devices is not free and
    /// the dialog asks every frame it is open.
    pub fn microphones(&mut self) -> &[String] {
        self.microphones.get_or_insert_with(|| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                deckcraft_asr_candle::WhisperTranscriber::microphones()
            }
            #[cfg(target_arch = "wasm32")]
            {
                Vec::new()
            }
        })
    }

    /// Drop the cached device list so the next ask enumerates the host again. A microphone
    /// connected or removed after the app started must show in Subtitle Settings without a
    /// restart; the dialog refreshes once per open, so the per-frame cost stays a cache hit.
    pub fn refresh_microphones(&mut self) {
        self.microphones = None;
    }

    /// The accelerators this build can use here (the CPU alone until an accelerator backend
    /// ships); the dialog lists every one so the fallback note can be reached.
    pub fn accelerators(&self) -> Vec<Accelerator> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            deckcraft_asr_candle::capabilities(Accelerator::Cpu).available
        }
        #[cfg(target_arch = "wasm32")]
        {
            vec![Accelerator::Cpu]
        }
    }

    /// Why the running backend is not on the requested accelerator, when it is not.
    pub fn runtime_note(&self) -> Option<String> {
        self.status.capabilities.as_ref().and_then(|c| c.note.clone())
    }

    /// The model's state, as the dialog shows it.
    pub fn model(&mut self) -> &ModelStatus {
        self.ensure_checked();
        self.poll_verification();
        &self.model
    }

    /// The manifest, for the dialog's licence, sizes and hashes.
    pub fn manifest(&self) -> ModelManifest {
        whisper_tiny()
    }

    /// Start downloading the model through the host's hook. The target is always the host's
    /// install root, never a folder the user picked just to check: a download must not write
    /// manifest names into an arbitrary directory.
    pub fn begin_download(&mut self, hook: ModelDownloadFn) {
        if self.download.is_some() {
            return;
        }
        self.ensure_checked();
        let manifest = whisper_tiny();
        if self.install_dir.as_os_str().is_empty() {
            self.install_dir = model::install_dir(&model::default_roots(), &manifest);
        }
        if self.install_dir.as_os_str().is_empty() {
            self.download_error = Some("no install root is available for the model download".into());
            return;
        }
        let dir = self.install_dir.clone();
        // An agent's click runs inside its folder grant. The download worker must keep that
        // grant: otherwise it could write the model outside the folder the person allowed.
        let roots = file_access::current();
        let job_roots = roots.clone();
        let job_show = self.show_instance;
        let job_activation = self.activation;
        let (tx, rx) = channel::<DownloadEvent>();
        let progress = tx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let job_cancel = cancel.clone();
        let report_cancel = cancel.clone();
        let mut report = move |done: u64, total: u64| {
            if !report_cancel.load(Ordering::Relaxed) {
                let _ = progress.send(DownloadEvent::Progress(done, total));
            }
        };
        let spawned = std::thread::Builder::new().name("deckcraft-model-download".into()).spawn(move || {
            let result = file_access::confine(roots.as_ref(), || hook(&manifest, &dir, &mut report, &cancel));
            // The completion signal is sent even after a cancel: the job stays busy until this
            // worker has exited, so a retry cannot share the same `.part` path with it.
            let _ = tx.send(DownloadEvent::Done(result));
        });
        match spawned {
            Ok(_) => {
                // A new explicit download supersedes an earlier cancellation's suppression.
                self.suppress_retry = false;
                self.download_error = None;
                self.download = Some(DownloadJob {
                    rx,
                    cancel: job_cancel,
                    done: 0,
                    total: whisper_tiny().total_bytes(),
                    roots: job_roots,
                    show_instance: job_show,
                    activation: job_activation,
                });
            }
            Err(e) => self.download_error = Some(format!("cannot start the download: {e}")),
        }
    }

    /// Ask the download to stop. The host's hook receives the cancel flag and stops between
    /// reads/files, removing its unfinished temporary file; the job stays in `download` until the
    /// worker exits and reports, so a retry cannot share its `.part` path.
    pub fn cancel_download(&mut self) {
        if let Some(job) = &mut self.download {
            job.cancel.store(true, Ordering::Relaxed);
            // The show and activation that receive Cancel own the suppression, even if the job
            // started in an earlier show or before an off→on reset.
            job.show_instance = self.show_instance;
            job.activation = self.activation;
        }
    }

    /// Install a provider as the start path would: `start` runs, the applied settings are
    /// recorded, and the status is the provider's own.
    #[cfg(test)]
    pub(crate) fn install(&mut self, mut provider: Box<dyn Transcriber>, settings: &SubtitleSettings) {
        let _ = provider.start();
        self.status = provider.status();
        self.provider = Some(provider);
        self.record_switch(settings.on);
        self.applied = Some(settings.clone());
    }

    #[cfg(test)]
    pub(crate) fn set_model_dir(&mut self, dir: PathBuf) {
        self.model_dir = dir;
        self.checked = true;
    }

    #[cfg(test)]
    pub(crate) fn set_adopted_dir(&mut self, dir: PathBuf) {
        self.adopted = Some(dir);
    }

    #[cfg(test)]
    pub(crate) fn set_install_dir(&mut self, dir: PathBuf) {
        self.install_dir = dir;
    }

    /// The state `locate()` leaves behind: a folder reported by presence alone, with no check
    /// recorded. `set_model_dir` marks the model checked, which would mask the provider-verdict
    /// path.
    #[cfg(test)]
    pub(crate) fn set_presence_only(&mut self, status: ModelStatus) {
        self.model_dir = status.dir.clone().unwrap_or_default();
        self.model = status;
        self.checked = false;
    }

    /// A stale, checked diagnosis, to model a model that was verified before its files vanished.
    #[cfg(test)]
    pub(crate) fn set_cached_model(&mut self, status: ModelStatus) {
        self.model_dir = status.dir.clone().unwrap_or_default();
        self.model = status;
        self.checked = true;
    }

    #[cfg(test)]
    pub(crate) fn is_checked(&self) -> bool {
        self.checked
    }

    /// Whether the device list is cached; the dialog's open path must clear it.
    #[cfg(test)]
    pub(crate) fn microphones_cached(&self) -> bool {
        self.microphones.is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.provider.is_some()
    }

    /// The status as it stands without taking a finished background check, so a test can see the
    /// presence-only state before the worker reports.
    #[cfg(test)]
    pub(crate) fn presence_state(&self) -> ModelState {
        self.model.state
    }

    fn poll_download(&mut self) {
        let mut finished: Option<(bool, Result<(), String>)> = None;
        if let Some(job) = &mut self.download {
            loop {
                match job.rx.try_recv() {
                    Ok(DownloadEvent::Progress(done, total)) => {
                        job.done = done;
                        job.total = total.max(job.total);
                    }
                    Ok(DownloadEvent::Done(result)) => {
                        finished = Some((job.cancel.load(Ordering::Relaxed), result));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = Some((job.cancel.load(Ordering::Relaxed), Err("the download stopped before it finished".into())));
                        break;
                    }
                }
            }
        }
        if let Some((cancelled, result)) = finished {
            // The worker has exited: only now is the job no longer busy, so a retry cannot share
            // its `.part` path with it. Completion keeps the grant of the job that started it.
            let job_roots = self.download.as_ref().and_then(|job| job.roots.clone());
            let job_show = self.download.as_ref().and_then(|job| job.show_instance);
            let job_activation = self.download.as_ref().map(|job| job.activation);
            self.download = None;
            if cancelled {
                // A failed cancelled install has no result to take over the operator's chosen
                // folder. A completed transfer acknowledges the installed files without retrying
                // or replacing the operator's session-selected folder.
                if result.is_err() {
                    return;
                }
                // Only the show and activation that owned the cancellation are suppressed; a
                // successor or an off→on reset keeps its own start path.
                self.suppress_retry = self.show_instance == job_show && job_activation == Some(self.activation);
                if self.adopted.is_none() {
                    let dir = if self.install_dir.as_os_str().is_empty() { self.model_dir.clone() } else { self.install_dir.clone() };
                    self.verify_off_thread_under(dir, job_roots);
                }
                return;
            }
            match result {
                Ok(()) => {
                    // The downloader verified each file; hash again to be sure nothing else
                    // touched the directory. That reads 151 MB, so it runs off the UI thread.
                    let dir = if self.install_dir.as_os_str().is_empty() { self.model_dir.clone() } else { self.install_dir.clone() };
                    // A start that failed for the missing model is retried with the same show;
                    // a running stream is not restarted for it.
                    if self.provider.is_none() {
                        self.applied = None;
                    }
                    // The install root is now the folder in use, not one picked by hand.
                    self.adopted = None;
                    self.verify_off_thread_under(dir, job_roots);
                }
                Err(e) => {
                    // A job started under a grant must not echo the host's canonical path or
                    // grant-root text back to the confined client that started it.
                    self.download_error = Some(if job_roots.is_some() { "the model download was refused".into() } else { e });
                }
            }
        }
    }

    /// Stop the provider (the show ended, or subtitles were turned off). Idempotent, and it does
    /// not block: the provider hands the join of its worker to a background thread.
    pub fn stop(&mut self) {
        if let Some(mut provider) = self.provider.take() {
            provider.stop();
        }
        // The host reports the provider's state to the engine: leaving it `Running` after the
        // show ends would tell every caller captions are still live. A failure stays visible.
        if self.status.state.is_active() {
            self.status = ProviderStatus::stopped();
        }
    }

    /// Reconcile the provider with the settings and the show, and take the events that arrived.
    /// Returns a message to show once (a failure), if any.
    pub fn sync(&mut self, settings: &SubtitleSettings, show_active: bool) -> Option<String> {
        self.poll_download();
        self.poll_verification();
        self.record_switch(settings.on);
        // A preference changed with no active show must not lend its grant to a later desktop
        // start: only a grant bound to this show instance survives.
        if show_active && self.start_roots_show.is_none() {
            self.start_roots = None;
        }
        if !(settings.on && show_active) {
            self.stop();
            self.caption = None;
            // The stream is not wanted. Forget what it was started with, so the next show
            // starts from the settings then in force, and a failed start is retried there
            // rather than every frame of this one.
            self.applied = None;
            self.suppress_retry = false;
            // A remembered command grant belongs to the show it started; keep it through the
            // end screen while that show can resume, and clear it when the show is gone.
            if self.start_roots_show.is_some_and(|show| self.show_instance != Some(show)) {
                self.start_roots = None;
            }
            if !settings.on {
                if self.status.state != ProviderState::Idle {
                    self.status = ProviderStatus::idle();
                }
            } else {
                self.status = ProviderStatus::stopped();
            }
            return None;
        }
        // Start when there is no provider, and restart when the settings changed while one ran:
        // `applied` is set before starting, so a failure is not retried until they change again.
        let applied = self.applied.as_ref().is_some_and(|applied| applied.provider_equivalent(settings));
        if !applied {
            // A cancelled install suppresses a retry of this show; only an explicit recheck,
            // a new folder, or a new show clears that suppression.
            if self.suppress_retry && self.provider.is_none() {
                return None;
            }
            self.stop();
            // The line belongs to the old stream (and possibly the old language); do not leave it
            // on screen looking live while the replacement starts or when it fails to.
            self.caption = None;
            self.applied = Some(settings.clone());
            if let Some(message) = self.start(settings) {
                return Some(message);
            }
        }
        let mut message = None;
        let events = match &mut self.provider {
            Some(provider) => provider.poll(),
            None => vec![],
        };
        let current_dir = self.model_dir.clone();
        let current = move |status: &ModelStatus| status.dir.as_deref().is_none_or(|dir| dir == current_dir.as_path());
        for event in events {
            match event {
                Event::Partial { text } | Event::Final { text } => self.caption = Some(text),
                Event::Error { message: why } => {
                    // Read the provider's own model diagnosis before dropping it: a damaged file
                    // must not stay labelled Ready in the settings dialog.
                    if !self.explicit_check
                        && let Some(status) = self.provider.as_ref().and_then(|provider| provider.model_status()).filter(&current)
                    {
                        self.cancel_verification();
                        self.model = status;
                        self.checked = true;
                        self.verify_error = None;
                    }
                    self.stop();
                    self.caption = None;
                    self.status = ProviderStatus::failed(why.clone());
                    message = Some(format!("Subtitles stopped: {why}"));
                    break;
                }
                Event::Stopped => {
                    // The device went away: the last line must not stay on screen looking live.
                    self.stop();
                    self.caption = None;
                    self.status = ProviderStatus::stopped();
                }
            }
        }
        if let Some(provider) = &self.provider {
            self.status = provider.status();
        }
        let provider_model = self.provider.as_ref().and_then(|provider| provider.model_status());
        // A running provider keeps publishing the folder it loaded at start: ignore that status
        // after the user adopts another folder, and while an explicit recheck is in flight.
        if !self.explicit_check
            && let Some(verified) = provider_model.filter(&current)
        {
            // The provider hashed the files it loaded. A separate host check of the same folder
            // would read and hash 151 MB a second time on a cold show start.
            let same_dir = verified.dir.as_ref().is_some_and(|dir| self.verify.as_ref().is_some_and(|job| &job.dir == dir));
            if same_dir {
                self.cancel_verification();
            }
            if self.model != verified {
                if let Some(dir) = &verified.dir {
                    self.model_dir = dir.clone();
                }
                self.model = verified;
            }
            // The provider hashed the files it loaded, so accepting its verdict counts as a
            // completed check even when the status is unchanged: presence-only Ready and
            // verified Ready compare equal. Leaving `checked` false would make the next
            // availability request hash the same 151 MB again, and report the model briefly
            // unavailable while it does.
            self.checked = true;
            // Accepting the provider's verdict clears a failed host check even when the status
            // is unchanged, for the same reason.
            self.verify_error = None;
        }
        message
    }

    fn start(&mut self, settings: &SubtitleSettings) -> Option<String> {
        // The starting provider hashes the files it loads and publishes that result on the next
        // sync; a check here would duplicate the full read on the cold show-start path. Standalone
        // availability requests still go through `ensure_checked`.
        match self.start_native(settings) {
            Ok(()) => None,
            Err(reason) => {
                let message = format!("Subtitles unavailable: {reason}");
                self.status = ProviderStatus::failed(reason);
                Some(message)
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_native(&mut self, settings: &SubtitleSettings) -> Result<(), String> {
        let manifest = whisper_tiny();
        // A caption turned on through the control interface can start before the ribbon or
        // dialog has discovered a model. Presence-only discovery is cheap; the provider hashes
        // the files it loads, so this adds no second full read.
        let current = file_access::current();
        let same_scope = self.discovery_confined == current.is_some()
            && match (&self.discovery_grant, &current) {
                (Some(previous), Some(current)) => Arc::ptr_eq(previous, current),
                (None, None) => true,
                _ => false,
            };
        if self.model_dir.as_os_str().is_empty() || (self.adopted.is_none() && !same_scope) {
            self.locate();
            // Discovery is presence-only: until the provider hashes the files, a second scope
            // change or a stopped provider must not leave a presence-only Ready marked available.
            if self.model.state == ModelState::Ready {
                self.verify_error = Some("the model files are still being verified".into());
            }
        }
        // Starting a show reads and hashes the model; both the current pass's grant and the
        // initiating command's grant (when one is remembered for this show) must allow it. A
        // broader pass grant must not widen what the command was allowed to read.
        if !self.model_dir.as_os_str().is_empty() {
            let manifest = whisper_tiny();
            let current_grant = file_access::current();
            let start_grant = self.start_roots.clone().filter(|_| match self.start_roots_show {
                None => true,
                Some(show) => self.show_instance == Some(show),
            });
            let readable_under = |roots: Option<&Arc<file_access::AutomationRoots>>| {
                file_access::confine(roots, || {
                    file_access::check_read_path(&self.model_dir).is_ok()
                        && manifest
                            .files
                            .iter()
                            .all(|file| file.safe_name().is_some_and(|name| file_access::check_read_path(&self.model_dir.join(name)).is_ok()))
                })
            };
            let readable = (current_grant.is_none() || readable_under(current_grant.as_ref()))
                && (start_grant.is_none() || readable_under(start_grant.as_ref()));
            if !readable {
                self.cancel_verification();
                self.model = ModelStatus {
                    state: ModelState::Incomplete,
                    dir: Some(self.model_dir.clone()),
                    problem: Some("the model files are outside the read grant".into()),
                };
                self.checked = true;
                self.verify_error = None;
                return Err("the model files are outside the agent's read grant".into());
            }
        }
        let found = model::check_dir_files(&self.model_dir, &manifest);
        if found.state != ModelState::Ready {
            // The files can disappear between shows. Store the fresh non-Ready diagnosis so
            // `available()` and the dialog stop reporting the cached Ready state, and drop any
            // in-flight check for the folder it superseded.
            self.cancel_verification();
            self.model = found.clone();
            self.checked = true;
            self.verify_error = None;
            return Err(format!("{} ({})", found.summary(), self.model_dir.display()));
        }
        let mut provider = deckcraft_asr_candle::WhisperTranscriber::new(self.model_dir.clone(), settings.clone());
        self.explicit_check = false;
        if let Err(error) = provider.start() {
            // `start` repeats the presence check; if that is what failed, keep its diagnosis.
            let found = model::check_dir_files(&self.model_dir, &manifest);
            if found.state != ModelState::Ready {
                self.cancel_verification();
                self.model = found;
                self.checked = true;
                self.verify_error = None;
            }
            return Err(error.message().to_string());
        }
        self.status = provider.status();
        self.provider = Some(Box::new(provider));
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    fn start_native(&mut self, _settings: &SubtitleSettings) -> Result<(), String> {
        Err("live subtitles are not available in the browser".to_string())
    }
}

impl SlideApp {
    /// Keep the provider in step with the settings and the show, and hand its status to the
    /// engine. Called once per frame, before the show draws.
    pub(crate) fn sync_subtitles(&mut self, ctx: &egui::Context) {
        let settings = self.session.prefs.subtitles.clone();
        // A preview from the Transitions or Animations tab is not a presentation: it must not
        // open the microphone or start the model.
        let instance = self.show.as_ref().filter(|show| !show.preview_only).map(|show| show.instance);
        if instance.is_some_and(|id| self.subtitles.show_instance.is_some_and(|old| old != id)) {
            self.subtitles.stop();
            self.subtitles.caption = None;
            self.subtitles.forget_applied();
        }
        self.subtitles.show_instance = instance;
        let show_active = instance.is_some() && !self.show.as_ref().is_some_and(|show| show.ended);
        let message = self.subtitles.sync(&settings, show_active);
        if let Some(text) = message {
            self.set_status(if self.subtitles.has_restricted_start() { "Subtitles unavailable".to_string() } else { text });
        }
        let status = self.subtitles.status();
        if status.state.is_active()
            || self.subtitles.has_provider()
            || self.subtitles.caption.is_some()
            || self.subtitles.download.is_some()
            || self.subtitles.is_verifying()
        {
            // Partial lines, download progress and the hash result must appear without waiting for
            // the pointer.
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        self.session.subtitle_status = status;
    }
}

/// The caption text the show may draw now: nothing when captions are off, the show ended, the
/// grid or a blank screen is up, or the line is blank.
pub fn caption_line(on: bool, ended: bool, grid: bool, blank: bool, caption: Option<&str>) -> Option<&str> {
    if !on || ended || grid || blank {
        return None;
    }
    caption.map(str::trim).filter(|t| !t.is_empty())
}

/// The cache key: everything that changes the layout. Text and sizes are compared, not the
/// transcript's identity, so an unchanged frame reuses the wrapped lines.
#[derive(Clone, PartialEq, Eq)]
struct CaptionKey {
    text: String,
    font_bits: u64,
    max_lines: usize,
    position: deckcraft_asr::Position,
    screen: [u64; 4],
    slide: [u64; 4],
}

fn layout_bits(r: caption::Rect) -> [u64; 4] {
    [r.x.to_bits(), r.y.to_bits(), r.w.to_bits(), r.h.to_bits()]
}

/// The last laid-out caption, reused while [`CaptionKey`] is unchanged.
#[derive(Default)]
pub struct CaptionCache {
    key: Option<CaptionKey>,
    layout: Option<caption::CaptionLayout>,
}

impl CaptionCache {
    pub(crate) fn layout(&mut self, input: &LayoutInput) -> &caption::CaptionLayout {
        let key = CaptionKey {
            text: input.text.to_string(),
            font_bits: input.font_pt.to_bits(),
            max_lines: input.max_lines,
            position: input.position,
            screen: layout_bits(input.screen),
            slide: layout_bits(input.slide),
        };
        if self.key.as_ref() != Some(&key) {
            self.layout = Some(caption::layout(input));
            self.key = Some(key);
        }
        // The key was just set (or already matched), so the layout exists.
        self.layout.get_or_insert_with(|| caption::layout(input))
    }
}

/// How many laid-out lines fit the capped box: the layout caps the box to the screen, so a large
/// text size or a short screen can hold fewer lines than were wrapped.
pub(crate) fn visible_lines(laid: &caption::CaptionLayout) -> usize {
    if laid.line_height <= 0.0 {
        return 0;
    }
    ((laid.rect.h / laid.line_height + 1e-6).floor().max(0.0) as usize).min(laid.lines.len())
}

/// The lines to draw: the newest ones. `wrap_tail` already dropped the oldest words to fit
/// `max_lines`; when the capped box holds even fewer lines, drop the oldest lines here too, so a
/// short screen never hides the newest words.
pub(crate) fn fitting_lines(lines: &[String], fit: usize) -> &[String] {
    &lines[lines.len().saturating_sub(fit)..]
}

/// Draw the caption over the show. Called after the slide (and its media controls) so the text
/// sits above both; pen strokes and bars are drawn later and stay on top.
pub fn draw(painter: &egui::Painter, screen: Rect, slide: Rect, settings: &SubtitleSettings, caption: Option<&str>, cache: &RefCell<CaptionCache>) {
    let Some(text) = caption.map(str::trim).filter(|t| !t.is_empty()) else { return };
    let input = LayoutInput {
        screen: to_points(screen),
        slide: to_points(slide),
        position: settings.position,
        text,
        font_pt: settings.font_pt,
        max_lines: settings.max_lines,
        margin: caption::DEFAULT_MARGIN,
        width_fraction: caption::DEFAULT_WIDTH_FRACTION,
    };
    let mut cache = cache.borrow_mut();
    let laid = cache.layout(&input);
    if laid.is_empty() {
        return;
    }
    let fit = visible_lines(laid);
    if fit == 0 {
        return;
    }
    let line_height = laid.line_height as f32;
    let height = fit as f32 * line_height;
    let rect = Rect::from_min_size(pos2(laid.rect.x as f32, laid.rect.y as f32), egui::vec2(laid.rect.w as f32, laid.rect.h as f32));
    // Keep the box anchored where the layout put it: the bottom positions grow upwards, the top
    // ones downwards. Without this, hiding the lines that do not fit would move the text off the
    // edge the presenter expects.
    let top = match settings.position {
        deckcraft_asr::Position::BottomOverlay | deckcraft_asr::Position::BelowSlide => rect.bottom() - height,
        deckcraft_asr::Position::TopOverlay | deckcraft_asr::Position::AboveSlide => rect.top(),
    };
    let bg = Rect::from_min_size(pos2(rect.left(), top), egui::vec2(rect.width(), height)).intersect(screen);
    painter.rect_filled(bg, CornerRadius::same(6), Color32::from_black_alpha(150));
    // Horizontal padding: the text never touches the background's edge, and it is clipped to the
    // box, so a wrapped line cannot spill past it.
    const PAD: f32 = 8.0;
    let text_area =
        if bg.width() > 2.0 * PAD { Rect::from_min_max(pos2(bg.left() + PAD, bg.top()), pos2(bg.right() - PAD, bg.bottom())) } else { bg };
    let text_painter = painter.with_clip_rect(text_area);
    for (i, line) in fitting_lines(&laid.lines, fit).iter().enumerate() {
        let center: Pos2 = pos2(bg.center().x, bg.min.y + (i as f32 + 0.5) * line_height);
        text_painter.text(center, Align2::CENTER_CENTER, line, theme::font(laid.font_pt as f32), Color32::WHITE);
    }
}

fn to_points(r: Rect) -> caption::Rect {
    caption::Rect::new(f64::from(r.min.x), f64::from(r.min.y), f64::from(r.width()), f64::from(r.height()))
}
