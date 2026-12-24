//! Recorded Cameo: the show-side capture state machine.
//!
//! One camera session serves the whole show. Every slide that carries a Cameo records its own
//! video-only MP4 while it is on screen; the host drives this with [`CameoRun::enter_slide`] when a
//! slide appears, [`CameoRun::poll`] once per pass, and [`CameoRun::leave_slide`] when it goes.
//! [`CameoRun::commit`] turns the finished clips into shapes through the `show.cameo` command.
//!
//! A camera that fails to open, or is unplugged mid-show, never stops the show: the clip finished
//! so far is kept, later slides record no camera, and the status says why.
//!
//! **Not wired into the Record Slide Show UI or state machine yet.** This is the recording hook
//! surface: the show host must call `enter_slide`/`poll`/`leave_slide` on its clock and `commit`
//! at the end. Until it does, no Cameo records. See `ROADMAP.md` and `docs/gaps.md`.

use std::collections::VecDeque;
use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_media::{
    CameoCap, CameoClip, CameoRecorder, CameraConfig, CameraError, CameraEvent, CameraIn, CameraSession, MAX_CLIP_BYTES, MAX_CLIP_MS, Seal,
};

use crate::{Result, Session};

/// All recorded clips in one show may not exceed this; past it, camera recording stops.
pub const MAX_TOTAL_BYTES: usize = 512 << 20;

type SlideOrigin = (u64, Arc<deckcraft_model::Slide>);

/// Where the camera is in the recording: the show reads this for its status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameoStatus {
    /// The camera opened; no slide is recording right now.
    Ready,
    /// A slide is recording.
    Recording,
    /// No camera: no device, permission denied, or the host has none (web, tests).
    NoCamera,
    /// The camera failed or was unplugged mid-recording.
    Lost,
    /// The clip or the show hit its size or duration cap.
    Capped,
}

impl CameoStatus {
    pub fn is_recording(self) -> bool {
        self == CameoStatus::Recording
    }

    /// Recording cannot start again (or, for `Capped`, must not).
    pub fn is_stopped(self) -> bool {
        matches!(self, CameoStatus::NoCamera | CameoStatus::Lost | CameoStatus::Capped)
    }
}

/// What a [`CameoRun::commit`] did: the slides that now carry a Cameo, and the ones whose clip
/// stayed for a retry with why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitReport {
    pub committed: Vec<usize>,
    pub failed: Vec<(usize, String)>,
}

/// The recording state machine for one show.
pub struct CameoRun {
    camera: Option<Box<dyn CameraIn>>,
    session: Option<CameraSession>,
    recorder: Option<CameoRecorder>,
    /// Clips that left their slide while they still owed samples, oldest first: they are finished
    /// over the passes that follow instead of on the slide change, so a transition is never held
    /// up by encoding. A queue, not one slot: two slides can change faster than a close completes.
    closing: VecDeque<Closing>,
    slide: Option<usize>,
    /// Counts takes: bumped whenever a recorder starts, so a slide revisited keeps its newest
    /// successfully sealed clip even when an older, longer take seals later.
    take: u64,
    rec_take: u64,
    status: CameoStatus,
    reason: Option<String>,
    clips: Vec<(usize, u64, Option<SlideOrigin>, CameoClip)>,
    origin: Option<SlideOrigin>,
    doc_uid: Option<u64>,
    slide_arcs: Vec<Arc<deckcraft_model::Slide>>,
    bytes: usize,
    qp: u8,
}

/// A clip being closed off the host's polling path: the recorder, the slide it belongs to, and the
/// show time it was closed at (both fixed, so the passes finish the same clip).
struct Closing {
    slide: Option<usize>,
    take: u64,
    origin: Option<SlideOrigin>,
    rec: CameoRecorder,
    at: u64,
}

impl CameoRun {
    /// Open the camera now. `None` (web, headless tests) records nothing and reports
    /// [`CameoStatus::NoCamera`].
    pub fn start(camera: Option<Box<dyn CameraIn>>, config: &CameraConfig) -> Self {
        let mut run = Self::without_camera();
        let Some(mut camera) = camera else { return run };
        match camera.start(config) {
            Ok(session) => {
                run.session = Some(session);
                run.status = CameoStatus::Ready;
                run.reason = None;
                run.camera = Some(camera);
            }
            Err(e) => {
                run.status = CameoStatus::NoCamera;
                run.reason = Some(e.to_string());
            }
        }
        run
    }

    /// A run with no camera at all.
    pub fn without_camera() -> Self {
        CameoRun {
            camera: None,
            session: None,
            recorder: None,
            closing: VecDeque::new(),
            take: 0,
            rec_take: 0,
            slide: None,
            status: CameoStatus::NoCamera,
            reason: None,
            clips: Vec::new(),
            origin: None,
            doc_uid: None,
            slide_arcs: Vec::new(),
            bytes: 0,
            qp: 30,
        }
    }

    /// Bind subsequent recordings to the active presentation and its slide identities. A host must
    /// call this before `enter_slide`; clips without a binding are refused at commit.
    pub fn bind(&mut self, s: &Session) -> bool {
        let Some(doc) = s.active() else { return false };
        self.doc_uid = Some(doc.uid);
        self.slide_arcs = doc.doc.slides.to_vec();
        true
    }

    /// Quantisation parameter for the clips (10–51, lower is better and larger).
    pub fn with_qp(mut self, qp: u8) -> Self {
        self.qp = qp.clamp(10, 51);
        self
    }

    pub fn status(&self) -> CameoStatus {
        self.status
    }

    /// Why the camera is unavailable or stopped, for the show's status line.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    pub fn clips(&self) -> &[(usize, u64, Option<SlideOrigin>, CameoClip)] {
        &self.clips
    }

    /// Start recording `slide` at `target` pixels. A slide already recording is closed first.
    ///
    /// Returns whether recording started: `false` when there is no camera or it has stopped, so
    /// the host can tell a slide that records from one that is silently ignored.
    pub fn enter_slide(&mut self, slide: usize, target: (u32, u32), now_ms: u64) -> bool {
        if self.recorder.is_some() {
            self.close(now_ms);
        }
        if self.session.is_none() || self.status.is_stopped() {
            return false;
        }
        let origin = self.doc_uid.and_then(|doc_uid| self.slide_arcs.get(slide).map(|arc| (doc_uid, Arc::clone(arc))));
        match CameoRecorder::new(target, 15, self.qp, now_ms) {
            Ok(rec) => {
                self.take += 1;
                self.rec_take = self.take;
                self.recorder = Some(rec);
                self.origin = origin;
                self.slide = Some(slide);
                self.status = CameoStatus::Recording;
                true
            }
            Err(e) => {
                self.status = CameoStatus::NoCamera;
                self.reason = Some(e.to_string());
                false
            }
        }
    }

    /// Drain the camera: write frames, and close the clip on a failure. Never blocks, and does at
    /// most [`deckcraft_media::MAX_SAMPLES_PER_CALL`] pictures of encoding however many events the
    /// camera queued; the rest is caught up by later passes.
    pub fn poll(&mut self, now_ms: u64) {
        self.poll_at(now_ms, web_time::Instant::now());
    }

    /// Poll with the show clock's [`Instant`] observation paired with `now_ms`.
    pub fn poll_at(&mut self, now_ms: u64, now: web_time::Instant) {
        // A clip that left its slide still owing samples is finished here, a budget per pass, so
        // the slide change that started it never paid for the whole gap. One budget is shared
        // with the active recording below: a pass never encodes more than the hook promises.
        let mut budget = deckcraft_media::MAX_SAMPLES_PER_CALL;
        self.step_closing(&mut budget);
        let Some(session) = &mut self.session else {
            return;
        };
        let drained = session.drain();
        let mut lost = None;
        for event in drained.events {
            match event {
                CameraEvent::Frame(frame) => {
                    let at_ms = if frame.at >= now {
                        let lead = u64::try_from(frame.at.duration_since(now).as_millis()).unwrap_or(u64::MAX);
                        now_ms.saturating_add(lead)
                    } else {
                        let lag = u64::try_from(now.duration_since(frame.at).as_millis()).unwrap_or(u64::MAX);
                        if lag > now_ms {
                            continue;
                        }
                        now_ms - lag
                    };
                    if let Some(rec) = &mut self.recorder
                        && let Err(e) = rec.push(&frame, at_ms)
                    {
                        lost = Some(CameraError::Backend(e.to_string()));
                        break;
                    }
                }
                CameraEvent::Failed(e) => {
                    lost = Some(e);
                    break;
                }
                CameraEvent::Closed => {
                    lost = Some(CameraError::Lost);
                    break;
                }
                CameraEvent::Opened(_) => {}
            }
        }
        if lost.is_none()
            && budget > 0
            && let Some(rec) = &mut self.recorder
        {
            rec.advance(now_ms);
            let before = rec.frames();
            if let Err(e) = rec.tick(budget) {
                lost = Some(CameraError::Backend(e.to_string()));
            }
            budget = budget.saturating_sub(rec.frames().saturating_sub(before));
        }
        if let Some(e) = lost {
            self.close_with_budget(now_ms, &mut budget);
            self.stop_camera();
            self.status = CameoStatus::Lost;
            self.reason = Some(e.to_string());
            return;
        }
        if let Some(cap) = self.recorder.as_ref().and_then(CameoRecorder::cap) {
            self.close_with_budget(now_ms, &mut budget);
            if self.status == CameoStatus::Recording {
                // The per-slide cap ends only this clip: the next slide records again.
                self.status = CameoStatus::Ready;
                self.reason = Some(match cap {
                    CameoCap::Duration => format!("the clip reached {} minutes", MAX_CLIP_MS / 60_000),
                    CameoCap::Bytes => format!("the clip reached {} MB", MAX_CLIP_BYTES >> 20),
                });
            }
        }
    }

    /// Stop recording the current slide; its clip is kept if it has any frames. Returns whether a
    /// recording was running.
    pub fn leave_slide(&mut self, now_ms: u64) -> bool {
        let was = self.recorder.is_some();
        self.close(now_ms);
        if self.status == CameoStatus::Recording {
            self.status = CameoStatus::Ready;
        }
        was
    }

    /// Close the current slide, stop the camera, and return every clip in slide order. The show is
    /// over, so whatever samples a pending close still owes are written here.
    pub fn finish(&mut self, now_ms: u64) -> Vec<(usize, CameoClip)> {
        self.finish_takes(now_ms).into_iter().map(|(slide, _, _, clip)| (slide, clip)).collect()
    }

    /// Every pending close is written out first, then the takes are ordered by slide and take:
    /// when a slide has several, only the newest successfully sealed one is committed.
    fn finish_takes(&mut self, now_ms: u64) -> Vec<(usize, u64, Option<SlideOrigin>, CameoClip)> {
        self.close(now_ms);
        self.drain_closing();
        self.stop_camera();
        if self.status == CameoStatus::Recording {
            self.status = CameoStatus::Ready;
        }
        let mut clips = std::mem::take(&mut self.clips);
        let identity_key = |slide: usize, origin: &Option<SlideOrigin>| match origin {
            Some((doc_uid, slide_arc)) => (1u8, *doc_uid, slide_arc.instance),
            None => (0, slide as u64, 0),
        };
        clips.sort_by_key(|(slide, take, origin, _)| (identity_key(*slide, origin), *take));
        let mut out: Vec<(usize, u64, Option<SlideOrigin>, CameoClip)> = Vec::new();
        for (slide, take, origin, clip) in clips {
            let same = out.last().is_some_and(|(last_slide, _, last_origin, _)| match (last_origin, &origin) {
                (Some((doc_a, slide_a)), Some((doc_b, slide_b))) => doc_a == doc_b && slide_a.instance == slide_b.instance,
                (None, None) => *last_slide == slide,
                _ => false,
            });
            if same {
                if let Some(last) = out.last_mut() {
                    *last = (slide, take, origin, clip);
                }
            } else {
                out.push((slide, take, origin, clip));
            }
        }
        out.sort_by_key(|(slide, ..)| *slide);
        out
    }

    /// Execute `show.cameo` for every finished clip, through the byte path (no base64/JSON).
    ///
    /// Every clip is attempted; a failure keeps that clip in [`CameoRun::clips`] so the host can
    /// report or retry it, and appears in the report with its slide index and error. `Err` is
    /// returned only when nothing committed at all.
    pub fn commit(&mut self, s: &mut Session, now_ms: u64) -> Result<CommitReport> {
        let clips = self.finish_takes(now_ms);
        let mut report = CommitReport::default();
        let mut first_err: Option<crate::EngineError> = None;
        for (slide, take, origin, clip) in clips {
            let origin_error = match &origin {
                None => Some("the camera recording has no bound presentation and slide".to_string()),
                Some((doc_uid, slide_arc)) => match s.active() {
                    None => Some("the presentation the camera recorded is closed".to_string()),
                    Some(active) if active.uid != *doc_uid => Some("the recording belongs to another presentation".to_string()),
                    Some(active) => active
                        .doc
                        .slides
                        .get(slide)
                        .filter(|current| current.instance != slide_arc.instance)
                        .map(|_| "the slide changed after the camera recording".to_string()),
                },
            };
            if let Some(error) = origin_error {
                report.failed.push((slide, error.clone()));
                first_err.get_or_insert(crate::EngineError::Other(error));
                self.clips.push((slide, take, origin, clip));
                continue;
            }
            let CameoClip { mp4, width, height, duration_ms, frames } = clip;
            let bytes: deckcraft_media::Bytes = Arc::new(mp4);
            let recorded = crate::cmd::camera::Recorded {
                name: format!("cameo{}.mp4", slide + 1),
                bytes: bytes.clone(),
                slide: Some(slide),
                slide_token: origin.as_ref().map(|(_, slide)| slide.instance),
                duration_ms: Some(duration_ms),
                rect: None,
            };
            // Through the command, not straight to `commit_recorded`: the commit gets its own
            // undo step and the command's guards, while the bytes are handed over directly.
            s.stage_cameo(recorded);
            let done = s.execute("show.cameo", &serde_json::json!({"staged": true}));
            // A refused command leaves the clip staged: drop it so the session does not hold a
            // second copy of bytes the run keeps for a retry.
            if done.is_err() {
                let _ = s.take_staged_cameo();
            }
            match done {
                Ok(_) => report.committed.push(slide),
                Err(e) => {
                    report.failed.push((slide, e.to_string()));
                    let mp4 = match Arc::try_unwrap(bytes) {
                        Ok(v) => v,
                        Err(shared) => (*shared).clone(),
                    };
                    self.clips.push((slide, take, origin, CameoClip { mp4, width, height, duration_ms, frames }));
                    first_err.get_or_insert(e);
                }
            }
        }
        if report.failed.is_empty() {
            if self.reason.as_deref().is_some_and(|reason| reason.ends_with("camera clips were not committed")) {
                self.reason = None;
            }
        } else {
            self.reason =
                Some(format!("{} of {} camera clips were not committed", report.failed.len(), report.committed.len() + report.failed.len()));
        }
        if report.committed.is_empty()
            && let Some(e) = first_err
        {
            return Err(e);
        }
        Ok(report)
    }

    /// Close the current slide with one bounded step; a clip still owing samples continues in
    /// [`CameoRun::poll`] on the passes that follow, so a slide change is never held up by a long
    /// catch-up. [`CameoRun::finish`] drains the rest because the show is over.
    fn close(&mut self, now_ms: u64) {
        let mut budget = deckcraft_media::MAX_SAMPLES_PER_CALL;
        self.close_with_budget(now_ms, &mut budget);
    }

    fn close_with_budget(&mut self, now_ms: u64, budget: &mut u64) {
        let Some(rec) = self.recorder.take() else { return };
        let slide = self.slide.take();
        let take = self.rec_take;
        let origin = self.origin.take();
        self.seal(slide, take, origin, rec, now_ms, budget);
    }

    /// Seal one recorder, charging what it encoded against `budget` (the pass's remaining
    /// samples), so a pending close and the active clip share one budget per host pass.
    fn seal(&mut self, slide: Option<usize>, take: u64, origin: Option<SlideOrigin>, rec: CameoRecorder, now_ms: u64, budget: &mut u64) {
        let budget_cap = (*budget).min(deckcraft_media::MAX_SAMPLES_PER_CALL);
        let before = rec.frames();
        match rec.seal(now_ms, budget_cap) {
            Ok(Seal::Done(clip, cap)) => {
                *budget = budget.saturating_sub(clip.frames.saturating_sub(before));
                self.keep(slide, take, origin, clip);
                if let Some(cap) = cap {
                    if self.status != CameoStatus::Capped && self.status != CameoStatus::Lost {
                        self.reason = Some(match cap {
                            CameoCap::Duration => format!("the clip reached {} minutes", MAX_CLIP_MS / 60_000),
                            CameoCap::Bytes => format!("the clip reached {} MB", MAX_CLIP_BYTES >> 20),
                        });
                    }
                    if self.recorder.is_none() && self.status == CameoStatus::Recording {
                        self.status = CameoStatus::Ready;
                    }
                }
            }
            Ok(Seal::Pending(rec)) => {
                *budget = budget.saturating_sub(rec.frames().saturating_sub(before));
                self.closing.push_back(Closing { slide, take, origin, rec, at: now_ms });
            }
            Err(e) => self.reject(e),
        }
    }

    /// Finish the oldest pending close, from the pass's remaining budget.
    fn step_closing(&mut self, budget: &mut u64) {
        if let Some(Closing { slide, take, origin, rec, at }) = self.closing.pop_front() {
            self.seal(slide, take, origin, rec, at, budget);
        }
    }

    /// Write whatever the pending closes still owe; the clips belong to the show that just ended,
    /// so there is no further recording to share the encoding with.
    fn drain_closing(&mut self) {
        while !self.closing.is_empty() {
            let mut budget = u64::MAX;
            self.step_closing(&mut budget);
        }
    }

    /// Keep a finished clip, unless the show's total is full.
    fn keep(&mut self, slide: Option<usize>, take: u64, origin: Option<SlideOrigin>, clip: CameoClip) {
        let total = self.bytes.saturating_add(clip.mp4.len());
        if total > MAX_TOTAL_BYTES {
            self.status = CameoStatus::Capped;
            self.reason = Some(format!("the show's camera clips reached {} MB", MAX_TOTAL_BYTES >> 20));
            // Nothing more will be kept, so stop capturing frames that would be thrown away.
            self.stop_camera();
            return;
        }
        self.bytes = total;
        if let Some(slide) = slide {
            self.clips.push((slide, take, origin, clip));
        }
    }

    /// The clip was rejected (too large, or it never got a frame). This ends only this slide, so
    /// the reason is reported and the next slide records again.
    fn reject(&mut self, e: deckcraft_media::MediaError) {
        if self.status == CameoStatus::Recording {
            self.status = CameoStatus::Ready;
        }
        self.reason = Some(e.to_string());
    }

    fn stop_camera(&mut self) {
        self.session = None;
        if let Some(camera) = &mut self.camera {
            camera.stop();
        }
        self.camera = None;
    }
}

impl Drop for CameoRun {
    fn drop(&mut self) {
        self.stop_camera();
    }
}

/// The camera picture size for a Cameo box in points: 96 dpi, even, a round Cameo square.
pub fn target_px(rect: Xfrm, round: bool) -> (u32, u32) {
    let px = |v: f64| -> u32 {
        if !v.is_finite() || v <= 0.0 {
            return 16;
        }
        let even = (v * 4.0 / 3.0).round() as u32;
        even.clamp(16, 1280) & !1
    };
    if round {
        let side = px(rect.w.max(rect.h));
        (side, side)
    } else {
        (px(rect.w), px(rect.h))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};

    use deckcraft_media::{CameraConfig, CameraError, CameraEvent, CameraFrame, CameraIn, CameraInfo, CameraSession};
    use serde_json::json;
    use web_time::Instant;

    use super::*;

    /// A camera a test drives directly: frames and failures are queued by the test.
    struct Fake {
        events: Arc<Mutex<Option<Sender<CameraEvent>>>>,
        fail_start: Option<CameraError>,
        stopped: Arc<AtomicBool>,
    }

    impl CameraIn for Fake {
        fn start(&mut self, _config: &CameraConfig) -> std::result::Result<CameraSession, CameraError> {
            if let Some(e) = self.fail_start.clone() {
                return Err(e);
            }
            let (tx, rx) = channel();
            *self.events.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
            Ok(CameraSession::new(Instant::now(), rx))
        }

        fn stop(&mut self) {
            self.stopped.store(true, Ordering::SeqCst);
        }
    }

    fn fake() -> (Box<Fake>, Arc<Mutex<Option<Sender<CameraEvent>>>>, Arc<AtomicBool>) {
        let events = Arc::new(Mutex::new(None));
        let stopped = Arc::new(AtomicBool::new(false));
        let camera = Box::new(Fake { events: events.clone(), fail_start: None, stopped: stopped.clone() });
        (camera, events, stopped)
    }

    fn frame(seq: u64, w: u32, h: u32) -> CameraFrame {
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for (i, p) in rgba.chunks_mut(4).enumerate() {
            p.copy_from_slice(&[(i % 251) as u8, (seq % 251) as u8, 90, 255]);
        }
        CameraFrame { seq, at: Instant::now(), source_t: None, width: w, height: h, rgba: Arc::from(rgba) }
    }

    fn send(events: &Arc<Mutex<Option<Sender<CameraEvent>>>>, event: CameraEvent) {
        let tx = events.lock().unwrap_or_else(|e| e.into_inner()).clone().expect("camera started");
        tx.send(event).expect("send");
    }

    #[test]
    fn a_show_with_no_camera_records_nothing_and_keeps_running() {
        let mut run = CameoRun::without_camera();
        run.enter_slide(0, (64, 64), 0);
        run.poll(100);
        run.leave_slide(1_000);
        assert_eq!(run.status(), CameoStatus::NoCamera);
        assert!(run.finish(1_000).is_empty());
    }

    #[test]
    fn target_sizes_are_even_and_round_cameos_are_square() {
        let (w, h) = target_px(Xfrm::new(0.0, 0.0, 162.0, 90.0), false);
        assert_eq!((w, h), (216, 120));
        let (w, h) = target_px(Xfrm::new(0.0, 0.0, 162.0, 90.0), true);
        assert_eq!(w, h);
        assert!(w.is_multiple_of(2));
    }

    #[test]
    fn slide_entries_and_leaves_close_one_clip_each() {
        let (camera, events, stopped) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        assert_eq!(run.status(), CameoStatus::Ready);
        run.enter_slide(0, (64, 64), 0);
        assert_eq!(run.status(), CameoStatus::Recording);
        send(
            &events,
            CameraEvent::Opened(CameraInfo {
                device: deckcraft_media::CameraDesc::default(),
                width: 640,
                height: 480,
                fps: 30.0,
                fps_requested: false,
                source_format: deckcraft_media::PixelFormat::default(),
            }),
        );
        send(&events, CameraEvent::Frame(frame(0, 640, 480)));
        run.poll(500);
        run.leave_slide(1_000);
        assert_eq!(run.status(), CameoStatus::Ready);
        let clips = run.finish(1_000);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].0, 0);
        assert_eq!(clips[0].1.duration_ms, 1_000);
        assert_eq!(clips[0].1.frames, 15);
        assert!(stopped.load(Ordering::SeqCst), "the camera is stopped when the show ends");
    }

    #[test]
    fn each_slide_with_a_cameo_gets_its_own_clip() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        for slide in 0..3u64 {
            run.enter_slide(slide as usize, (32, 32), slide * 1_000);
            send(&events, CameraEvent::Frame(frame(slide, 32, 32)));
            run.poll(slide * 1_000 + 500);
            run.leave_slide(slide * 1_000 + 1_000);
        }
        let clips = run.finish(3_000);
        assert_eq!(clips.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert!(clips.iter().all(|(_, c)| c.frames > 0));
    }

    #[test]
    fn a_camera_lost_mid_slide_keeps_its_clip_and_stops_recording() {
        let (camera, events, stopped) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        send(&events, CameraEvent::Frame(frame(0, 32, 32)));
        run.poll(800);
        send(&events, CameraEvent::Failed(CameraError::Lost));
        run.poll(900);
        assert_eq!(run.status(), CameoStatus::Lost);
        assert!(stopped.load(Ordering::SeqCst));
        // Later slides do not record, and the finished slide's clip survives.
        run.enter_slide(1, (32, 32), 1_000);
        run.poll(1_500);
        run.leave_slide(2_000);
        let clips = run.finish(2_000);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].0, 0);
        assert_eq!(clips[0].1.duration_ms, 900);
    }

    #[test]
    fn a_camera_worker_that_goes_away_ends_the_recording() {
        let (camera, events, stopped) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        send(&events, CameraEvent::Frame(frame(0, 32, 32)));
        run.poll(500);
        // The worker drops its sender without sending Closed: the drain synthesises it.
        events.lock().unwrap_or_else(|e| e.into_inner()).take();
        run.poll(1_000);
        assert_eq!(run.status(), CameoStatus::Lost);
        assert!(stopped.load(Ordering::SeqCst));
        assert_eq!(run.finish(1_000).len(), 1, "the clip so far is kept");
    }

    #[test]
    fn a_camera_that_never_opens_reports_no_camera() {
        let events = Arc::new(Mutex::new(None));
        let camera = Box::new(Fake { events, fail_start: Some(CameraError::PermissionDenied), stopped: Arc::new(AtomicBool::new(false)) });
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        assert_eq!(run.status(), CameoStatus::NoCamera);
        assert_eq!(run.reason(), Some("camera access is denied"));
        run.enter_slide(0, (32, 32), 0);
        assert!(run.finish(100).is_empty());
    }

    #[test]
    fn a_close_uses_the_polls_remaining_budget() {
        let mut run = CameoRun::without_camera();
        let mut rec = CameoRecorder::new((32, 32), 15, 30, 0).expect("recorder");
        rec.push(&frame(0, 32, 32), 0).expect("frame");
        run.recorder = Some(rec);
        run.slide = Some(0);
        run.rec_take = 1;
        let mut budget = 0;
        run.close_with_budget(1_000, &mut budget);
        assert_eq!(budget, 0);
        assert!(run.clips().is_empty(), "a spent poll budget does not start another encoding budget");
        assert!(!run.closing.is_empty(), "the close remains pending for the next pass");
    }

    #[test]
    fn a_capped_clip_only_ends_its_own_slide() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        let cap = u64::from(MAX_CLIP_MS);
        run.enter_slide(0, (32, 32), 0);
        send(&events, CameraEvent::Frame(frame(0, 32, 32)));
        run.poll(500);
        // The cap is noticed on the next frame: a camera keeps delivering them.
        send(&events, CameraEvent::Frame(frame(1, 32, 32)));
        run.poll(cap + 1);
        assert_eq!(run.status(), CameoStatus::Ready, "the per-slide cap does not stop the show");
        assert!(run.reason().is_some_and(|r| r.contains("minutes")), "the reason says why the clip ended");
        // The next slide records again: only the show-level cap stops Cameo recording.
        run.enter_slide(1, (32, 32), cap + 2);
        assert_eq!(run.status(), CameoStatus::Recording);
        send(&events, CameraEvent::Frame(frame(1, 32, 32)));
        run.poll(cap + 500);
        run.leave_slide(cap + 1_000);
        let clips = run.finish(cap + 1_000);
        assert_eq!(clips.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn the_show_cap_stops_the_camera_and_later_slides() {
        let (camera, events, stopped) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        send(&events, CameraEvent::Frame(frame(0, 32, 32)));
        run.poll(500);
        // Pretend the show has already used its whole byte budget; the next clip exceeds it.
        run.bytes = MAX_TOTAL_BYTES;
        run.leave_slide(1_000);
        assert_eq!(run.status(), CameoStatus::Capped);
        assert!(stopped.load(Ordering::SeqCst), "the camera stops when the show cap is reached");
        assert!(run.clips().is_empty(), "the clip over the cap is not kept");
        run.enter_slide(1, (32, 32), 2_000);
        assert_eq!(run.status(), CameoStatus::Capped, "later slides do not record");
        assert!(run.finish(3_000).is_empty());
    }

    #[test]
    fn a_long_gap_is_caught_up_over_passes_not_on_the_slide_change() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        send(&events, CameraEvent::Frame(frame(0, 32, 32)));
        run.poll(100);
        // A minute-long slide whose frames stopped arriving: 900 samples are owed when it leaves.
        run.leave_slide(60_000);
        assert_eq!(run.status(), CameoStatus::Ready);
        assert!(run.clips().is_empty(), "the slide change does not encode the whole gap");
        run.poll(60_100);
        assert!(run.clips().is_empty(), "one pass writes a single budget of the gap");
        for _ in 0..40 {
            run.poll(60_100);
        }
        let clips = run.finish(60_100);
        assert_eq!(clips.len(), 1, "the clip lands once the passes have caught up");
        assert_eq!(clips[0].0, 0);
        assert_eq!(clips[0].1.duration_ms, 60_000);
        assert_eq!(clips[0].1.frames, 900);
    }

    /// Two slides can change faster than a close completes: each pending clip is kept in order and
    /// both land when the show ends.
    #[test]
    fn consecutive_long_gaps_each_keep_their_clip() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        for slide in 0..2u64 {
            let start = slide * 60_000;
            run.enter_slide(slide as usize, (32, 32), start);
            send(&events, CameraEvent::Frame(frame(slide, 32, 32)));
            run.poll(start + 100);
            // The next slide starts while this close still owes hundreds of samples.
            run.leave_slide(start + 60_000);
        }
        let clips = run.finish(120_000);
        assert_eq!(clips.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![0, 1], "both long-gap slides keep their clip");
        assert_eq!(clips.iter().map(|(_, c)| c.frames).collect::<Vec<_>>(), vec![900, 900]);
    }

    #[test]
    fn a_slide_with_no_frames_says_why_its_clip_is_missing() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        run.leave_slide(1_000);
        assert_eq!(run.status(), CameoStatus::Ready);
        assert!(run.reason().is_some_and(|r| r.contains("camera frames")), "the rejected clip reports why");
        // A slide that does get frames still records.
        run.enter_slide(1, (32, 32), 2_000);
        assert_eq!(run.status(), CameoStatus::Recording);
        send(&events, CameraEvent::Frame(frame(1, 32, 32)));
        run.poll(2_500);
        run.leave_slide(3_000);
        assert_eq!(run.finish(3_000).len(), 1);
    }

    #[test]
    fn a_failed_clip_stays_for_the_host_instead_of_being_dropped() {
        let mut s = Session::with_new();
        let uid = s.active().unwrap().uid;
        let slide0 = s.active().unwrap().doc.slides[0].clone();
        let mut run = CameoRun::without_camera();
        let mut other = (*slide0).clone();
        other.instance = deckcraft_model::Slide::fresh_instance();
        run.clips = vec![(0, 1, Some((uid, slide0)), small_clip()), (1, 2, Some((uid, std::sync::Arc::new(other))), small_clip())];
        let report = run.commit(&mut s, 0).expect("the clip that fits its slide commits");
        assert_eq!(report.committed, vec![0]);
        assert_eq!(report.failed.iter().map(|(sl, _)| *sl).collect::<Vec<_>>(), vec![1], "the rejected slide and its error are reported");
        assert!(report.failed[0].1.contains("no slide 2"), "the report carries the command's own reason: {}", report.failed[0].1);
        assert_eq!(run.clips().iter().map(|(sl, ..)| *sl).collect::<Vec<_>>(), vec![1], "the rejected clip is kept");
        // A kept clip can be retried once its slide exists in the same presentation.
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        let uid = s.active().unwrap().uid;
        let slide1 = s.active().unwrap().doc.slides[1].clone();
        run.clips[0].2 = Some((uid, slide1));
        let report = run.commit(&mut s, 0).expect("the retry commits");
        assert_eq!(report.committed, vec![1]);
        assert!(run.clips().is_empty(), "a committed clip is not kept");
    }

    #[test]
    fn a_clip_commit_refuses_a_changed_slide() {
        let mut s = Session::with_new();
        let uid = s.active().unwrap().uid;
        let slide0 = s.active().unwrap().doc.slides[0].clone();
        let mut run = CameoRun::without_camera();
        run.clips = vec![(0, 1, Some((uid, slide0)), small_clip())];
        s.execute("slide.new", &json!({"at": 0})).expect("insert slide before the recorded one");
        let error = run.commit(&mut s, 0).expect_err("a refused clip is reported");
        assert!(error.to_string().contains("slide changed"), "{error}");
        assert_eq!(run.clips().len(), 1, "the clip stays for a retry on the original slide");
        let doc = s.doc().expect("doc");
        assert!(doc.doc.slides.iter().all(|slide| slide.shapes.iter().all(|shape| !shape.is_cameo())));
    }

    #[test]
    fn a_clip_commit_refuses_a_reused_slide_id_after_undo() {
        let mut s = Session::with_new();
        let uid = s.active().unwrap().uid;
        s.execute("slide.new", &json!({})).expect("slide");
        let original = s.active().unwrap().doc.slides[1].clone();
        let original_id = original.id;
        s.execute("edit.undo", &json!({})).expect("undo slide");
        s.execute("slide.new", &json!({})).expect("replacement slide");
        let replacement = s.active().unwrap().doc.slides[1].clone();
        assert_eq!(replacement.id, original_id, "undo restored the allocator, reusing the slide id");
        assert!(!Arc::ptr_eq(&original, &replacement), "the replacement is a different slide instance");
        let mut run = CameoRun::without_camera();
        run.clips = vec![(1, 1, Some((uid, original)), small_clip())];
        let error = run.commit(&mut s, 0).expect_err("replacement slide is refused");
        assert!(error.to_string().contains("slide changed"), "{error}");
        assert_eq!(run.clips().len(), 1, "the clip stays for a retry on the original slide");
    }

    #[test]
    fn retakes_from_different_origins_are_both_kept() {
        let mut s = Session::with_new();
        let uid_a = s.active().unwrap().uid;
        let slide_a = s.active().unwrap().doc.slides[0].clone();
        s.execute("file.new", &json!({})).expect("second deck");
        let uid_b = s.active().unwrap().uid;
        let slide_b = s.active().unwrap().doc.slides[0].clone();
        assert_ne!(uid_a, uid_b);
        let mut run = CameoRun::without_camera();
        run.clips = vec![(0, 1, Some((uid_a, slide_a)), small_clip()), (0, 2, Some((uid_b, slide_b)), small_clip())];
        let report = run.commit(&mut s, 0).expect("the active deck's clip commits");
        assert_eq!(report.committed, vec![0]);
        assert!(report.failed.iter().any(|(_, error)| error.contains("another presentation")));
        assert_eq!(run.clips().len(), 1, "the other deck's clip is retained, not dropped as an older retake");
        assert_eq!(run.clips()[0].2.as_ref().map(|(uid, _)| *uid), Some(uid_a));
    }

    #[test]
    fn when_every_clip_fails_commit_is_an_error_and_none_is_dropped() {
        let mut s = Session::with_new();
        let uid = s.active().unwrap().uid;
        let slide0 = s.active().unwrap().doc.slides[0].clone();
        let mut run = CameoRun::without_camera();
        let mut other = (*slide0).clone();
        other.instance = deckcraft_model::Slide::fresh_instance();
        run.clips = vec![(42, 1, Some((uid, slide0)), small_clip()), (43, 2, Some((uid, std::sync::Arc::new(other))), small_clip())];
        assert!(run.commit(&mut s, 0).is_err(), "nothing committed is an error");
        assert_eq!(run.clips().len(), 2, "both clips stay for a retry");
        assert!(s.take_staged_cameo().is_none(), "a refused clip is not left staged in the session");
        let doc = s.doc().expect("doc");
        let mut cameos = 0;
        for slide in &doc.doc.slides {
            deckcraft_model::walk(&slide.shapes, &mut |sh, _| cameos += usize::from(sh.is_cameo()));
        }
        assert_eq!(cameos, 0, "no Cameo was added");
    }

    /// A short real MP4, for tests that only need a clip.
    fn small_clip() -> CameoClip {
        let mut track = deckcraft_media::H264Mp4Track::new(32, 32, 15, 30).expect("track");
        for i in 0..5 {
            track.push_rgba(&frame(i, 32, 32).rgba).expect("push");
        }
        CameoClip { mp4: track.finish().expect("finish"), width: 32, height: 32, duration_ms: 333, frames: 5 }
    }

    /// The recorder commits through the command (`stage_cameo`), so its Cameo is one undo step of
    /// its own: undoing it leaves an earlier edit in place.
    #[test]
    fn a_recorder_commit_is_its_own_undo_step() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})).expect("rect");
        let before = s.doc().expect("doc").doc.slides[1].shapes.len();
        let uid = s.active().unwrap().uid;
        let slide1 = s.active().unwrap().doc.slides[1].clone();
        let mut run = CameoRun::without_camera();
        run.clips = vec![(1, 3, Some((uid, slide1)), small_clip())];
        let report = run.commit(&mut s, 0).expect("commit through the command");
        assert_eq!(report.committed, vec![1]);
        assert_eq!(s.doc().expect("doc").doc.slides[1].shapes.len(), before + 1, "the Cameo is on the slide");
        s.execute("edit.undo", &json!({})).expect("undo");
        let doc = s.doc().expect("doc");
        assert_eq!(doc.doc.slides[1].shapes.len(), before, "undo removed only the Cameo, the rect stays");
        assert!(doc.doc.slides[1].shapes.iter().all(|sh| !sh.is_cameo()));
    }

    #[test]
    fn a_clip_commits_as_a_cameo_shape_on_its_slide() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        // Build a real MP4 with the shared track, then commit it through the command.
        let mut track = deckcraft_media::H264Mp4Track::new(32, 32, 15, 30).expect("track");
        for i in 0..15 {
            track.push_rgba(&frame(i, 32, 32).rgba).expect("push");
        }
        let mp4 = track.finish().expect("finish");
        let data = crate::cmd::base64_encode(&mp4);
        let r = s.execute("show.cameo", &json!({"slide": 1, "name": "cameo2.mp4", "data": data, "durationMs": 1_000})).expect("commit");
        let id = deckcraft_model::ShapeId(r["id"].as_u64().expect("id") as u32);
        let doc = s.doc().expect("doc");
        let sh = doc.doc.slides[1].shape(id).expect("shape");
        assert!(sh.is_cameo());
        let cameo = sh.cameo.as_ref().expect("cameo");
        assert!(!cameo.live);
        assert!(cameo.autoplay);
        let recorded = doc.doc.media(cameo.recorded.expect("recorded")).expect("media");
        assert_eq!(recorded.content_type, "video/mp4");
        // The command is undoable.
        s.execute("edit.undo", &json!({})).expect("undo");
        let doc = s.doc().expect("doc");
        assert!(doc.doc.slides[1].shape(id).is_none());
    }

    #[test]
    fn a_second_recording_replaces_the_first() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("cameo");
        let mut track = deckcraft_media::H264Mp4Track::new(32, 32, 15, 30).expect("track");
        for i in 0..10 {
            track.push_rgba(&frame(i, 32, 32).rgba).expect("push");
        }
        let mp4 = track.finish().expect("finish");
        let data = crate::cmd::base64_encode(&mp4);
        let r = s.execute("show.cameo", &json!({"data": data, "durationMs": 700})).expect("commit");
        let id = deckcraft_model::ShapeId(r["id"].as_u64().expect("id") as u32);
        let doc = s.doc().expect("doc");
        let mut cameos = vec![];
        deckcraft_model::walk(&doc.doc.slides[0].shapes, &mut |sh, _| {
            if sh.is_cameo() {
                cameos.push(sh.id);
            }
        });
        assert_eq!(cameos, vec![id], "the existing Cameo is reused, not duplicated");
    }

    #[test]
    fn the_wrong_container_is_refused() {
        let mut s = Session::with_new();
        let data = crate::cmd::base64_encode(b"not an mp4");
        let err = s.execute("show.cameo", &json!({"data": data})).expect_err("a text file is not a clip").to_string();
        assert!(err.contains("is not an MP4 video"), "{err}");
        let doc = s.doc().expect("doc");
        let mut cameos = 0;
        for slide in &doc.doc.slides {
            deckcraft_model::walk(&slide.shapes, &mut |sh, _| cameos += usize::from(sh.is_cameo()));
        }
        assert_eq!(cameos, 0, "nothing was added");
    }

    #[test]
    fn target_px_handles_bad_rectangles() {
        let px = |w: f64, h: f64, round: bool| target_px(Xfrm::new(0.0, 0.0, w, h), round);
        assert_eq!(px(0.0, 0.0, false), (16, 16), "zero sizes floor at 16");
        assert_eq!(px(-10.0, 5.0, false), (16, 16), "negative widths floor at 16");
        assert_eq!(px(f64::NAN, 100.0, false), (16, 132), "a non-finite side floors at 16, the other scales");
        assert_eq!(px(f64::INFINITY, 100.0, true), (16, 16), "a non-finite side is 16, not the maximum");
        assert_eq!(px(1e9, 100.0, true), (1280, 1280), "a huge side caps at 1280 and stays even");
        assert_eq!(px(162.0, 100.0, true), (216, 216), "a round cameo is one even square");
        for (w, h) in [(33.0, 65.0), (1.0, 1279.0)] {
            let (a, b) = px(w, h, false);
            assert!(a.is_multiple_of(2) && b.is_multiple_of(2), "{a}×{b} is even");
            assert!((16..=1280).contains(&a) && (16..=1280).contains(&b));
        }
    }

    /// A flood of queued frames is drained for timing but only one pass's worth of pictures is
    /// encoded, so a busy show does not stall on the camera.
    #[test]
    fn a_poll_encodes_at_most_a_budget_of_samples() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        // Frames spanning two seconds, all queued before one poll.
        for i in 0..40u64 {
            send(&events, CameraEvent::Frame(frame(i, 32, 32)));
        }
        run.poll(2_000);
        let rec = run.recorder.as_ref().expect("recording");
        assert!(rec.frames() <= deckcraft_media::MAX_SAMPLES_PER_CALL, "one pass wrote {} pictures", rec.frames());
        send(&events, CameraEvent::Frame(frame(41, 32, 32)));
        run.poll(4_000);
        let after = run.recorder.as_ref().map(CameoRecorder::frames).unwrap_or(0);
        assert!(after > deckcraft_media::MAX_SAMPLES_PER_CALL, "the next pass catches up, got {after}");
    }

    /// A pending close and the clip being recorded share one encoding budget: a pass that owes
    /// pictures on both sides never encodes more than the hook promises.
    #[test]
    fn a_pass_splits_its_budget_between_a_pending_close_and_the_active_clip() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        for i in 0..40u64 {
            send(&events, CameraEvent::Frame(frame(i, 32, 32)));
        }
        run.poll(2_000);
        // Leave slide 0 with a long gap owed, so its close stays pending for passes to come.
        run.leave_slide(60_000);
        run.enter_slide(1, (32, 32), 60_100);
        for i in 0..40u64 {
            send(&events, CameraEvent::Frame(frame(100 + i, 32, 32)));
        }
        let before = run.recorder.as_ref().expect("recording").frames();
        run.poll(60_200);
        let active = run.recorder.as_ref().map(CameoRecorder::frames).unwrap_or(0);
        assert!(
            active - before <= deckcraft_media::MAX_SAMPLES_PER_CALL,
            "the active clip wrote {} pictures beside its pending close",
            active.saturating_sub(before)
        );
        assert!(run.clips().is_empty(), "the older close still owes samples");
    }

    /// Revisiting a slide can leave the long first take in the closing queue while the short retake
    /// seals first; the retake is what reaches the slide.
    #[test]
    fn the_newest_take_of_a_revisited_slide_is_the_one_committed() {
        let (camera, events, _) = fake();
        let mut run = CameoRun::start(Some(camera), &CameraConfig::default());
        run.enter_slide(0, (32, 32), 0);
        for i in 0..40u64 {
            send(&events, CameraEvent::Frame(frame(i, 32, 32)));
        }
        run.poll(2_000);
        run.leave_slide(60_000);
        assert!(run.clips().is_empty(), "the first take is still closing");
        // The presenter goes back to the same slide and records a take that seals at once.
        run.enter_slide(0, (32, 32), 60_100);
        send(&events, CameraEvent::Frame(frame(0, 32, 32)));
        run.poll(60_200);
        let clips = run.finish(60_300);
        assert_eq!(clips.len(), 1, "one slide gets one clip: the newest take");
        assert!(clips[0].1.duration_ms < 60_000, "the short retake wins, got {}", clips[0].1.duration_ms);
    }
}
