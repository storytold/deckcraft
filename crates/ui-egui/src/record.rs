//! Record ▸ Audio: capture the default microphone and insert the recording on the current slide.
//!
//! Capture itself lives behind [`deckcraft_media::MicIn`] (cpal on desktop, absent in the browser
//! and in tests without a device). This module drains that microphone on the UI clock, validates
//! the take and hands a 16-bit mono WAV to `insert.audio`, so the slide gets an ordinary audio
//! `ShapeKind::Media` and undo/PPTX need no special case.

use std::time::Duration;

use deckcraft_media::MicIn;

use crate::SlideApp;
use crate::clock::monotonic_secs;
use crate::theme;

/// The closing-guard key for a recording whose captured destination has gone.
pub(crate) const ORPHAN_AUDIO_UID: u64 = u64::MAX;

/// A take shorter than this is almost always an accidental click, not a recording.
pub(crate) const MIN_SECONDS: f64 = 0.2;
/// Longest recording kept on one slide.
pub(crate) const MAX_SECONDS: f64 = 10.0 * 60.0;
/// Longest 16-bit mono WAV a recording may produce (64 MiB: about 58 minutes at 48 kHz).
pub(crate) const MAX_WAV_BYTES: usize = 64 * 1024 * 1024;

/// Most samples a take may keep at `rate`: the duration limit or the byte limit, whichever bites
/// first. The microphone callback and the UI drain both stop here.
pub(crate) fn max_samples(rate: u32) -> usize {
    let by_time = (rate as usize).saturating_mul(MAX_SECONDS as usize);
    // `wav_mono` writes at most ten minutes at the take's own rate; the byte cap can bite first.
    by_time.min((MAX_WAV_BYTES - 44) / 2)
}

/// Why a take cannot become a slide's audio, or `Ok` when it can.
pub(crate) fn check(rate: u32, len: usize) -> Result<(), String> {
    if rate == 0 {
        return Err("The microphone didn't record anything".into());
    }
    let duration = len as f64 / rate as f64;
    if duration < MIN_SECONDS {
        return Err(format!("A recording must be at least {MIN_SECONDS} s long"));
    }
    if len > max_samples(rate) || duration > MAX_SECONDS {
        return Err(format!("A recording can be at most {} minutes long", (MAX_SECONDS / 60.0) as u32));
    }
    let bytes = 44usize
        .checked_add(len.checked_mul(2).ok_or_else(|| "The recording is too large".to_string())?)
        .ok_or_else(|| "The recording is too large".to_string())?;
    if bytes > MAX_WAV_BYTES {
        return Err("The recording is too large".into());
    }
    Ok(())
}

/// A validated 16-bit mono WAV of `rate` and `samples`.
pub(crate) fn encode(rate: u32, samples: &[f32]) -> Result<Vec<u8>, String> {
    check(rate, samples.len())?;
    deckcraft_media::wav_mono(rate, samples)
}

/// Minutes, seconds and tenths for the record bar and status messages.
pub(crate) fn elapsed_text(seconds: f64) -> String {
    let t = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    let minutes = (t / 60.0).floor() as u64;
    let secs = t - minutes as f64 * 60.0;
    format!("{minutes}:{secs:04.1}")
}

/// A finished take whose insertion failed: kept until Retry inserts it or the user discards it.
struct PendingAudio {
    wav: Vec<u8>,
    target: crate::FileTarget,
}

/// The take in progress: its rate (set by the first captured buffer) and mono samples.
struct Take {
    rate: u32,
    samples: Vec<f32>,
    started: f64,
    /// The duration or byte cap stopped further capture.
    full: bool,
    /// The presentation and slide that were in front when the take started: the recording lands
    /// there even if the user browsed elsewhere meanwhile.
    target: crate::FileTarget,
}

/// Record ▸ Audio state.
#[derive(Default)]
pub(crate) struct Recorder {
    take: Option<Take>,
    pending: Option<PendingAudio>,
    generation: u64,
}

impl Recorder {
    pub(crate) fn is_recording(&self) -> bool {
        self.take.is_some()
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether a take is recording or a finished one awaits insertion.
    pub(crate) fn has_audio(&self) -> bool {
        self.take.is_some() || self.pending.is_some()
    }

    fn doc_uid(&self) -> Option<u64> {
        let target = self.target()?;
        match target {
            crate::FileTarget::Document { doc, .. } => Some(*doc),
            crate::FileTarget::Absent => None,
        }
    }

    fn target(&self) -> Option<&crate::FileTarget> {
        self.pending.as_ref().map(|p| &p.target).or_else(|| self.take.as_ref().map(|t| &t.target))
    }

    pub(crate) fn unsaved_version_for(&self, uid: u64) -> Option<u64> {
        (self.has_audio() && self.doc_uid() == Some(uid)).then_some(self.generation)
    }

    fn take_pending(&mut self) -> Option<PendingAudio> {
        self.pending.take()
    }

    fn store_pending(&mut self, wav: Vec<u8>, target: crate::FileTarget) {
        self.pending = Some(PendingAudio { wav, target });
    }

    /// Seconds captured so far.
    pub(crate) fn elapsed(&self) -> f64 {
        match &self.take {
            Some(t) if t.rate > 0 => t.samples.len() as f64 / t.rate as f64,
            _ => 0.0,
        }
    }

    /// Whether the take reached its length cap.
    pub(crate) fn full(&self) -> bool {
        self.take.as_ref().is_some_and(|t| t.full)
    }

    /// Wall-clock time since Start, so the bar moves even while the first buffer is pending.
    pub(crate) fn started_ago(&self, now: f64) -> f64 {
        self.take.as_ref().map(|t| (now - t.started).max(0.0)).unwrap_or(0.0)
    }

    /// Open the microphone and begin a take. A failed start leaves the recorder idle.
    #[allow(dead_code)]
    pub(crate) fn start(&mut self, mic: Option<&mut (dyn MicIn + '_)>, now: f64, target: crate::FileTarget) -> Result<(), String> {
        if self.is_recording() {
            return Err("A recording is already in progress".into());
        }
        if self.pending.is_some() {
            return Err("Insert or discard the recorded audio first".into());
        }
        let mic = mic.ok_or_else(|| "Audio recording isn't available here".to_string())?;
        mic.stop();
        mic.start().map_err(|e| format!("Couldn't start recording: {e}"))?;
        self.generation = self.generation.wrapping_add(1);
        self.take = Some(Take { rate: 0, samples: Vec::new(), started: now, full: false, target });
        Ok(())
    }

    /// Drain captured samples into the take. Called every frame while recording.
    pub(crate) fn tick(&mut self, mic: Option<&mut (dyn MicIn + '_)>) {
        let Some(mic) = mic else { return };
        let Some(take) = &mut self.take else { return };
        let (rate, samples) = mic.take();
        if take.rate == 0 && rate != 0 {
            take.rate = rate;
        }
        if samples.is_empty() || take.rate == 0 || rate != 0 && rate != take.rate {
            return;
        }
        let cap = max_samples(take.rate);
        let room = cap.saturating_sub(take.samples.len());
        let n = samples.len().min(room);
        take.samples.extend_from_slice(&samples[..n]);
        if n < samples.len() || take.samples.len() >= cap {
            take.full = true;
        }
    }

    /// Stop the microphone, drain what is left and return the WAV. A failed stop keeps the take, so
    /// the caller can retry or discard it, and a rejected take keeps the microphone running: no
    /// error path here ends the recording state without the caller choosing it.
    pub(crate) fn finish(&mut self, mut mic: Option<&mut (dyn MicIn + '_)>) -> Result<(Vec<u8>, crate::FileTarget), String> {
        if let Some(mic) = mic.as_mut() {
            self.tick(Some(&mut **mic));
        }
        // The device may have gone away mid-take: say so instead of saving a truncated clip. The
        // take stays so the caller can discard it explicitly.
        if let Some(e) = mic.as_ref().and_then(|mic| mic.failure()) {
            if let Some(mic) = mic.as_mut() {
                mic.stop();
            }
            return Err(format!("The microphone stopped: {e}"));
        }
        // A rejected take keeps its microphone running: the user can record more and stop again
        // instead of being stuck with a stopped device and a frozen clock.
        if let Some(take) = &self.take
            && let Err(e) = check(take.rate, take.samples.len())
        {
            return Err(e);
        }
        let Some(take) = self.take.take() else { return Err("No recording is in progress".into()) };
        if let Some(mic) = mic {
            mic.stop();
        }
        match encode(take.rate, &take.samples) {
            Ok(wav) => Ok((wav, take.target)),
            Err(e) => {
                self.take = Some(take);
                Err(e)
            }
        }
    }

    /// Whether the take has enough samples for a valid clip.
    pub(crate) fn take_usable(&self) -> bool {
        self.take.as_ref().is_some_and(|take| check(take.rate, take.samples.len()).is_ok())
    }

    /// Whether the take has no usable samples yet (for example, the device failed before opening).
    pub(crate) fn take_empty(&self) -> bool {
        self.take.as_ref().is_some_and(|take| take.samples.is_empty() || take.rate == 0)
    }

    /// Forget slide identity after `uid` reloads and reissues IDs; other documents' targets stay.
    pub(crate) fn detach_target_for(&mut self, uid: u64) {
        fn detach(target: &mut crate::FileTarget, uid: u64) {
            if let crate::FileTarget::Document { doc, .. } = *target
                && doc == uid
            {
                *target = crate::FileTarget::Document { doc, place: crate::state::FilePlace::Unspecified };
            }
        }
        if let Some(pending) = self.pending.as_mut() {
            detach(&mut pending.target, uid);
        }
        if let Some(take) = self.take.as_mut() {
            detach(&mut take.target, uid);
        }
    }

    /// Current recorder generation, used to keep a cancelled Quit from clearing a newer take.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Encode the samples already collected after the device failed. The failure path still keeps
    /// the take because it is the only copy of what was recorded before the device went away.
    pub(crate) fn finish_captured(&mut self) -> Result<(Vec<u8>, crate::FileTarget), String> {
        let Some(take) = self.take.take() else { return Err("No recording is in progress".into()) };
        match encode(take.rate, &take.samples) {
            Ok(wav) => Ok((wav, take.target)),
            Err(e) => {
                self.take = Some(take);
                Err(e)
            }
        }
    }

    /// Stop the microphone and throw the take away.
    pub(crate) fn cancel(&mut self, mic: Option<&mut (dyn MicIn + '_)>) {
        self.take = None;
        self.pending = None;
        if let Some(mic) = mic {
            mic.stop();
        }
    }
}

impl SlideApp {
    /// Whether the host supplies a microphone (false in the browser and with `DECKCRAFT_NO_AUDIO`).
    pub(crate) fn has_mic(&self) -> bool {
        self.services.mic.is_some()
    }

    pub(crate) fn audio_target_uid(&self) -> Option<u64> {
        self.record.doc_uid()
    }

    /// Whether the recording's captured destination still resolves to an open presentation's
    /// slide, layout, master or page.
    pub(crate) fn audio_target_live(&self) -> bool {
        let Some(crate::FileTarget::Document { doc, place }) = self.record.target() else {
            return false;
        };
        let Some(d) = self.session.documents().iter().find(|d| d.uid == *doc) else {
            return false;
        };
        match place {
            crate::state::FilePlace::Slide(id) => d.doc.slide_index(*id).is_some(),
            crate::state::FilePlace::Master(id) => d.doc.masters.iter().any(|m| m.id == *id),
            crate::state::FilePlace::Layout { master, layout } => {
                d.doc.masters.iter().any(|m| m.id == *master && m.layouts.iter().any(|l| l.id == *layout))
            }
            crate::state::FilePlace::NotesPage(t) => match t {
                deckcraft_engine::Target::Handout => d.doc.handout_master.is_some(),
                deckcraft_engine::Target::NotesMaster => d.doc.notes_master.is_some(),
                _ => false,
            },
            crate::state::FilePlace::Unspecified => false,
        }
    }

    /// The open presentation the recording belongs to, when its destination still exists there.
    pub(crate) fn audio_owner_uid(&self) -> Option<u64> {
        if !self.audio_recording() || !self.audio_target_live() {
            return None;
        }
        self.audio_target_uid()
    }

    /// A recording or pending WAV whose captured destination has gone.
    pub(crate) fn audio_orphaned(&self) -> bool {
        self.audio_recording() && self.audio_owner_uid().is_none()
    }

    /// Whether anything the app holds (a dirty document, a show take or a recorder take) would
    /// be lost if the window or host frame closed.
    pub fn has_unsaved_work(&self) -> bool {
        let active = self.session.active().map(|doc| doc.uid);
        self.session.documents().iter().any(|d| d.is_dirty())
            || self.show.as_ref().is_some_and(crate::show::Show::has_unsaved_take)
            || self.audio_recording()
            || self.ui.alt_text_draft.as_ref().is_some_and(|draft| draft.text != draft.base)
            || self.session.documents().iter().any(|d| crate::show::has_unsaved_notes(self.show.as_ref(), active, d.uid))
    }

    pub(crate) fn audio_unsaved_version_for(&self, uid: u64) -> Option<u64> {
        self.record.unsaved_version_for(uid)
    }

    /// Drain captured samples into a retained take before the input is stopped.
    pub(crate) fn drain_audio_recording(&mut self) {
        let mic = self.services.mic.as_deref_mut();
        self.record.tick(mic);
    }

    /// Stop the microphone after a take has been saved or cancelled.
    pub(crate) fn stop_mic(&mut self) {
        if let Some(mic) = self.services.mic.as_mut() {
            mic.stop();
        }
    }

    pub(crate) fn audio_recording(&self) -> bool {
        self.record.has_audio()
    }

    /// Record ▸ Audio ▸ Audio: open the microphone and show the record bar.
    pub(crate) fn start_audio_recording(&mut self) -> Result<(), String> {
        if self.session.active().is_none() {
            self.set_status("Open a presentation first");
            return Err("Open a presentation first".into());
        }
        if self.show.as_ref().is_some_and(crate::show::Show::owns_microphone) {
            let message = "Stop the recording show before recording audio: the show owns the microphone".to_string();
            self.set_status(message.clone());
            return Err(message);
        }
        let now = monotonic_secs();
        // The take belongs to the slide it starts on, wherever the user browses meanwhile.
        let target = self.capture_file_target();
        let r = self.record.start(self.services.mic.as_deref_mut(), now, target);
        if let Err(e) = &r {
            self.set_status(e.clone());
        }
        r
    }

    /// Drain the microphone on the UI clock (from `logic`, so a minimized window keeps taking).
    pub(crate) fn tick_audio_recording(&mut self) {
        if !self.record.is_recording() {
            return;
        }
        // The device opens asynchronously: a refused permission or a lost microphone shows up only
        // here, and the take must not keep a running clock over a stream that recorded nothing.
        if let Some(e) = self.services.mic.as_ref().and_then(|m| m.failure()) {
            // Samples captured since the last frame are still in the device buffer.
            self.drain_audio_recording();
            let stopped = crate::i18n::fmt(crate::tl!("The microphone stopped: {e}"), &[("e", e.as_str())]);
            let text = if self.record.take_empty() {
                // Nothing was captured before the device failed: clear the dead take instead of
                // leaving the record bar counting over a stream that produced no samples.
                self.cancel_audio_recording();
                format!("{stopped}. {}", crate::tl!("The take was cancelled."))
            } else {
                // Keep what was already captured: finishing the take turns the samples collected
                // before the failure into an audio clip instead of discarding them with the device.
                match self.stop_audio_recording() {
                    Ok(()) => format!("{stopped}. {}", crate::tl!("The take was kept.")),
                    // `finish_captured` restored the take because it is unusable: clear it rather
                    // than leave a dead device behind a recording state.
                    Err(_) if self.record.is_recording() => {
                        self.cancel_audio_recording();
                        format!("{stopped}. {}", crate::tl!("The take was cancelled."))
                    }
                    Err(err) => format!("{stopped}. {err}"),
                }
            };
            // The status bar expires and the File tab hides it: keep a notice up until dismissed.
            self.toast = Some(crate::toast::Toast { text: text.clone(), at: crate::now_ms(), sticky: true });
            self.set_status(text);
            return;
        }
        let mic = self.services.mic.as_deref_mut();
        self.record.tick(mic);
    }

    /// Stop the take, validate it and insert it as audio on the current slide (one undo step).
    pub(crate) fn stop_audio_recording(&mut self) -> Result<(), String> {
        let (wav, target, failure) = if let Some(pending) = self.record.take_pending() {
            (pending.wav, pending.target, None)
        } else {
            // `finish` stops the device, which clears its recorded failure; capture it first.
            let mic_failure = self.services.mic.as_ref().and_then(|m| m.failure());
            match self.record.finish(self.services.mic.as_deref_mut()) {
                Ok(done) => (done.0, done.1, None),
                Err(e) => {
                    // A lost device makes `finish` refuse; the samples collected before it failed are
                    // still in the take, so encode those instead of discarding them.
                    if let Some(reason) = mic_failure
                        && let Ok(done) = self.record.finish_captured()
                    {
                        (done.0, done.1, Some(reason))
                    } else {
                        self.set_status(e.clone());
                        return Err(e);
                    }
                }
            }
        };
        let name = self.next_recording_name_for(&target);
        let params = serde_json::json!({"name": name, "data": deckcraft_engine::cmd::base64_encode(&wav)});
        // Inserted where the take started, not wherever the user happens to be now. When that
        // destination has gone the WAV is retained for an explicit destination choice.
        let primary = if self.viewing_target(&target) {
            self.session.execute("insert.audio", &params).map(|_| ()).map_err(|e| e.to_string())
        } else {
            self.execute_on_target(&target, "The recording", "insert.audio", &params, &[]).map(|_| ())
        };
        match primary {
            Ok(()) => {
                if let Some(reason) = failure {
                    let text = format!("Recording inserted, but the microphone stopped: {reason}");
                    self.toast = Some(crate::toast::Toast { text: text.clone(), at: crate::now_ms(), sticky: true });
                    self.set_status(text);
                } else {
                    self.set_status(crate::tl!("Recording inserted on the slide it was made for"));
                }
            }
            Err(e) => {
                let gone = target_gone(&e);
                self.record.store_pending(wav, target);
                let text = if gone {
                    "The slide or presentation this recording was made for is gone; insert the recording on the current slide or discard it"
                        .to_string()
                } else {
                    format!("Couldn't insert the recording: {e}")
                };
                self.set_status(text.clone());
                return Err(text);
            }
        }
        Ok(())
    }

    /// Insert the retained or active recording on the active slide (or a new presentation) —
    /// an explicit destination choice for a take whose recorded slide or presentation is gone.
    pub(crate) fn insert_audio_recording_here(&mut self) -> Result<(), String> {
        let (wav, target, failure) = if let Some(pending) = self.record.take_pending() {
            (pending.wav, pending.target, None)
        } else {
            // `finish` stops the device, which clears its recorded failure; capture it first.
            let mic_failure = self.services.mic.as_ref().and_then(|m| m.failure());
            match self.record.finish(self.services.mic.as_deref_mut()) {
                Ok(done) => (done.0, done.1, None),
                Err(e) => {
                    if let Some(reason) = mic_failure
                        && let Ok(done) = self.record.finish_captured()
                    {
                        (done.0, done.1, Some(reason))
                    } else {
                        self.set_status(e.clone());
                        return Err(e);
                    }
                }
            }
        };
        if self.session.active().is_none() {
            self.session.execute("file.new", &serde_json::json!({})).map_err(|e| e.to_string())?;
        }
        let name = self.next_recording_name_for(&target);
        let params = serde_json::json!({"name": name, "data": deckcraft_engine::cmd::base64_encode(&wav)});
        match self.session.execute("insert.audio", &params).map(|_| ()).map_err(|e| e.to_string()) {
            Ok(()) => {
                if let Some(reason) = failure {
                    let text = format!("Recording inserted, but the microphone stopped: {reason}");
                    self.toast = Some(crate::toast::Toast { text: text.clone(), at: crate::now_ms(), sticky: true });
                    self.set_status(text);
                } else {
                    self.set_status(crate::tl!("Recording inserted on the current slide"));
                }
                Ok(())
            }
            Err(e) => {
                self.record.store_pending(wav, target);
                let text = format!("Couldn't insert the recording: {e}");
                self.set_status(text.clone());
                Err(text)
            }
        }
    }

    /// Cancel the take: stop the microphone and insert nothing.
    pub(crate) fn cancel_audio_recording(&mut self) {
        self.record.cancel(self.services.mic.as_deref_mut());
        self.set_status("Recording cancelled");
    }

    /// `Recording 1.wav`, `Recording 2.wav`… avoiding the names already in the destination
    /// presentation (`target`), which is the take's own deck even when another tab is active.
    fn next_recording_name_for(&self, target: &crate::FileTarget) -> String {
        let doc = match target {
            crate::FileTarget::Document { doc, .. } => self.session.documents().iter().find(|d| d.uid == *doc).map(|d| &d.doc),
            crate::FileTarget::Absent => None,
        }
        .or_else(|| self.session.active().map(|d| &d.doc));
        let mut n = 1u32;
        loop {
            let name = format!("Recording {n}.wav");
            let taken = doc.is_some_and(|d| d.media.iter().any(|m| m.name == name));
            if !taken || n == u32::MAX {
                return name;
            }
            n += 1;
        }
    }
}

/// The floating record bar: elapsed time, Stop and Cancel.
pub(crate) fn bar(app: &mut SlideApp, ctx: &egui::Context) {
    if app.record.has_pending() {
        let t = theme::Tokens::get(ctx);
        let target_live = app.audio_target_live();
        egui::Area::new(egui::Id::unique("record_audio_bar")).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -56.0]).order(egui::Order::Foreground).show(
            ctx,
            |ui| {
                egui::Frame::NONE
                    .fill(t.card)
                    .stroke(egui::Stroke::new(1.0, t.border))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(if target_live {
                                crate::tl!("Recording ready to insert")
                            } else {
                                crate::tl!("Recording kept: its slide is gone")
                            });
                            if ui.button(if target_live { crate::tl!("Retry") } else { crate::tl!("Insert on current slide") }).clicked() {
                                let _ = if target_live { app.stop_audio_recording() } else { app.insert_audio_recording_here() };
                            }
                            if ui.button(crate::tl!("Discard")).clicked() {
                                app.cancel_audio_recording();
                            }
                        });
                    });
            },
        );
        return;
    }
    if !app.record.is_recording() {
        return;
    }
    ctx.request_repaint_after(Duration::from_millis(100));
    let t = theme::Tokens::get(ctx);
    egui::Area::new(egui::Id::unique("record_audio_bar")).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -56.0]).order(egui::Order::Foreground).show(
        ctx,
        |ui| {
            egui::Frame::NONE
                .fill(t.card)
                .stroke(egui::Stroke::new(1.0, t.border))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let dot = egui::RichText::new("●").color(egui::Color32::from_rgb(0xE0, 0x3B, 0x3B));
                        ui.label(dot);
                        ui.label(crate::tl!("Recording audio"));
                        let seconds = if app.record.elapsed() > 0.0 { app.record.elapsed() } else { app.record.started_ago(monotonic_secs()) };
                        ui.monospace(elapsed_text(seconds));
                        if app.record.full() {
                            ui.label(crate::tl!("maximum length reached"));
                        }
                        if ui.button(crate::tl!("Stop")).clicked() {
                            let _ = app.stop_audio_recording();
                        }
                        if ui.button(crate::tl!("Cancel")).clicked() {
                            app.cancel_audio_recording();
                        }
                    });
                });
        },
    );
}

/// `execute_on_target`'s refusals for a target that no longer exists: the presentation was closed,
/// or the slide (the place) it points at is gone.
fn target_gone(e: &str) -> bool {
    e.contains("the presentation it was chosen for is closed") || e.contains("was not applied:")
}
