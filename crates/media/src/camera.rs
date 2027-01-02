//! Camera capture: the platform-neutral interface the UI host drives for the Cameo live preview.
//!
//! Nothing here names a platform API or an OS crate, so this module builds for `wasm32` and keeps
//! `deckcraft-media` free of device dependencies. The host injects an implementation through
//! [`CameraIn`] — `SystemCamera` on the desktop, `None` on the web and in tests.
//!
//! The contract is one worker per session:
//!
//! - [`CameraIn::start`] returns immediately with a bounded event channel; enumerating devices,
//!   asking the OS for permission and opening the stream all happen on the worker.
//! - [`CameraEvent::Opened`] and then [`CameraEvent::Frame`]s arrive as the camera delivers them.
//! - A failure is terminal: [`CameraEvent::Failed`] then no more events. The host keeps running
//!   (the slide simply keeps its placeholder) and offers to start again.
//! - [`CameraIn::stop`] only signals the worker; it never waits for a device call to return, so
//!   the UI thread cannot block on a permission sheet or a stalled driver.
//!
//! Frames are delivered as tightly packed RGBA8 so the UI can upload them as a texture without a
//! second conversion. The preview channel is deliberately latest-wins: if the UI falls behind,
//! stale frames are dropped rather than queued, keeping live latency bounded.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use web_time::Instant;

/// A platform-assigned camera identifier (macOS `uniqueID`, a Windows symbolic link, `/dev/video*`
/// on Linux).
pub type CameraId = String;

/// A camera the platform can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDesc {
    pub id: CameraId,
    pub name: String,
    pub position: CameraPosition,
}

impl CameraDesc {
    /// The name to show in a menu. Cameras without a reported name still get a stable label.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() { &self.id } else { &self.name }
    }
}

impl Default for CameraDesc {
    fn default() -> Self {
        CameraDesc { id: String::new(), name: String::new(), position: CameraPosition::Unknown }
    }
}

/// Where the camera physically sits, when the platform reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CameraPosition {
    #[default]
    Unknown,
    Front,
    Back,
    External,
}

/// A pixel layout a camera can deliver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PixelFormat {
    #[default]
    Bgra8,
    Rgba8,
    Rgb8,
    Yuyv,
    Nv12,
    Mjpeg,
}

/// One format the Camera Format tab can offer. Mirrors the platform descriptor without naming it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraFormat {
    pub width: u32,
    pub height: u32,
    /// Highest frame rate of the device's reported range.
    pub fps: f32,
    pub pixel_format: PixelFormat,
}

impl Default for CameraFormat {
    fn default() -> Self {
        // The preview default: 720p at 30 fps. Backends fall back to the closest format they have.
        CameraFormat { width: 1280, height: 720, fps: 30.0, pixel_format: PixelFormat::Bgra8 }
    }
}

/// What to open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CameraRequest {
    /// `None` asks for the platform's first/default camera.
    pub device: Option<CameraId>,
    /// `None` asks for [`CameraFormat::default`] and lets the backend pick the closest format.
    pub format: Option<CameraFormat>,
}

impl CameraRequest {
    /// The requested format, or the preview default.
    pub fn format_or_default(&self) -> CameraFormat {
        self.format.unwrap_or_default()
    }
}

/// The stream actually opened (the first delivered frame has the final say on its size).
#[derive(Clone, Debug, PartialEq)]
pub struct CameraInfo {
    pub device: CameraDesc,
    pub width: u32,
    pub height: u32,
    /// Frame rate reported by the backend; on platforms that echo the request this is the
    /// requested rate, indicated by `fps_requested`.
    pub fps: f32,
    /// Whether `fps` is the requested rate rather than a backend read-back.
    pub fps_requested: bool,
    pub source_format: PixelFormat,
}

impl Default for CameraInfo {
    fn default() -> Self {
        CameraInfo { device: CameraDesc::default(), width: 0, height: 0, fps: 0.0, fps_requested: false, source_format: PixelFormat::Bgra8 }
    }
}

/// One captured frame, converted for the screen.
#[derive(Clone, Debug)]
pub struct CameraFrame {
    /// Monotonic counter from the capturing worker; a new value means new pixels.
    pub seq: u64,
    /// Monotonic receipt time on the same clock as the show and audio playback.
    pub at: Instant,
    /// The backend's presentation time, when it gave one. The origin is platform-defined (Windows
    /// stream ticks, a macOS `CMTime`, Linux wall-clock delivery), so this is for diagnostics and
    /// offset calibration only — use [`CameraFrame::at`] for synchronisation.
    pub source_t: Option<Duration>,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8, `width * height * 4` bytes. Shared so a preview and a future recorder
    /// can read the same frame without copying it.
    pub rgba: Arc<[u8]>,
}

/// Everything a capture session reports.
#[derive(Clone, Debug)]
pub enum CameraEvent {
    /// The kernel stream is open. Sent once, before the first frame.
    Opened(CameraInfo),
    Frame(CameraFrame),
    /// The session ended and will send nothing else. Retry only after an explicit user action.
    Failed(CameraError),
    /// The worker stopped cleanly after `stop`.
    Closed,
}

/// Why a camera session could not start or continue.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CameraError {
    #[error("no camera was found")]
    NoDevice,
    #[error("camera access is denied")]
    PermissionDenied,
    #[error("the camera is in use by another application")]
    InUse,
    #[error("the camera does not support the requested format")]
    UnsupportedFormat,
    #[error("the camera was disconnected")]
    Lost,
    #[error("camera capture is not supported on this platform")]
    Unsupported,
    #[error("camera backend error: {0}")]
    Backend(String),
}

/// The preview's state, which the UI shows beside the Cameo controls.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum CameraStatus {
    /// No session: the preview is off, or the host has no camera backend.
    #[default]
    Off,
    /// A session was requested; the worker may still be enumerating or waiting for permission.
    Starting,
    /// Streaming.
    Live(CameraInfo),
    /// The session ended with an error and will not recover on its own.
    Failed(CameraError),
}

impl CameraStatus {
    /// Stable lowercase name, used by `cameo.preview.state` and the control channel.
    pub fn as_str(&self) -> &'static str {
        self.state().as_str()
    }

    /// The user asked for a preview and it has not failed: the button reads as pressed.
    pub fn is_on(&self) -> bool {
        matches!(self, CameraStatus::Starting | CameraStatus::Live(_))
    }

    pub fn is_live(&self) -> bool {
        matches!(self, CameraStatus::Live(_))
    }

    pub fn info(&self) -> Option<&CameraInfo> {
        match self {
            CameraStatus::Live(info) => Some(info),
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&CameraError> {
        match self {
            CameraStatus::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// The state as one of the eight names the Camera Format tab and the control channel use.
    pub fn state(&self) -> CameraState {
        match self {
            CameraStatus::Off => CameraState::Off,
            CameraStatus::Starting => CameraState::Requesting,
            CameraStatus::Live(_) => CameraState::Live,
            CameraStatus::Failed(error) => match error {
                CameraError::PermissionDenied => CameraState::Denied,
                CameraError::NoDevice => CameraState::NoDevice,
                CameraError::InUse => CameraState::Busy,
                CameraError::Lost => CameraState::Lost,
                CameraError::UnsupportedFormat | CameraError::Unsupported | CameraError::Backend(_) => CameraState::Unsupported,
            },
        }
    }
}

/// The preview's state, named as PowerPoint's Camera status reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraState {
    Off,
    Requesting,
    Live,
    Denied,
    NoDevice,
    Busy,
    Lost,
    Unsupported,
}

impl CameraState {
    /// The stable lower-camel name used in the control channel and the engine status.
    pub fn as_str(&self) -> &'static str {
        match self {
            CameraState::Off => "off",
            CameraState::Requesting => "requesting",
            CameraState::Live => "live",
            CameraState::Denied => "denied",
            CameraState::NoDevice => "noDevice",
            CameraState::Busy => "busy",
            CameraState::Lost => "lost",
            CameraState::Unsupported => "unsupported",
        }
    }
}

/// A running capture, handed back by [`CameraIn::start`].
pub struct CameraSession {
    /// Monotonic start, for mapping [`CameraFrame::at`] onto the show/recording clock.
    pub started_at: Instant,
    /// Bounded event channel owned by the worker. Drain with `try_recv`; never block the UI.
    pub events: Receiver<CameraEvent>,
}

/// A camera backend the host injects. Implementations must be safe to create without a device and
/// must do all device work on their own worker.
pub trait CameraIn: Send {
    /// Start on a worker and return immediately. `Opened`, `Frame`, or `Failed` arrives on
    /// `session.events`; this call must not wait for the OS permission sheet or device probes.
    fn start(&mut self, request: &CameraRequest) -> Result<CameraSession, CameraError>;

    /// Cooperative stop: signal the worker and return. The worker drops the OS camera when its
    /// current call returns. Never join the worker on the UI thread.
    fn stop(&mut self);

    /// Enumerate cameras on a worker. The default reports [`CameraError::Unsupported`].
    fn devices(&mut self) -> Receiver<Result<Vec<CameraDesc>, CameraError>> {
        unsupported_receiver()
    }

    /// Probe a camera's formats on a worker, for the Camera Format tab. The default reports
    /// [`CameraError::Unsupported`].
    fn formats(&mut self, _device: Option<&CameraId>) -> Receiver<Result<Vec<CameraFormat>, CameraError>> {
        unsupported_receiver()
    }
}

/// A receiver that immediately reports `Unsupported`, for optional trait methods.
fn unsupported_receiver<T: Send + 'static>() -> Receiver<Result<T, CameraError>> {
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(Err(CameraError::Unsupported));
    rx
}

/// A scripted camera for tests and headless builds: no device, no OS calls.
#[cfg(feature = "test-util")]
pub mod testing {
    use std::sync::mpsc::{self, SyncSender};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use web_time::Instant;

    use super::{CameraDesc, CameraError, CameraEvent, CameraFrame, CameraIn, CameraInfo, CameraPosition, CameraRequest, CameraSession, PixelFormat};

    struct State {
        starts: usize,
        stops: usize,
        sender: Option<SyncSender<CameraEvent>>,
        /// Events delivered as soon as a session starts.
        script: Vec<CameraEvent>,
        /// Camera frames delivered as soon as a session starts.
        frames_on_start: u32,
        width: u32,
        height: u32,
        seq: u64,
        fail_start: Option<CameraError>,
        device: CameraDesc,
    }

    impl Default for State {
        fn default() -> Self {
            State {
                starts: 0,
                stops: 0,
                sender: None,
                script: Vec::new(),
                frames_on_start: 1,
                width: 320,
                height: 240,
                seq: 0,
                fail_start: None,
                device: CameraDesc { id: "fake-camera".into(), name: "Fake camera".into(), position: CameraPosition::Unknown },
            }
        }
    }

    /// A [`CameraIn`] whose frames and events the test writes by hand. Clone shares the same
    /// script, so the test can push frames while the host owns its own boxed handle.
    #[derive(Clone, Default)]
    pub struct FakeCamera {
        state: Arc<Mutex<State>>,
    }

    impl FakeCamera {
        pub fn new() -> FakeCamera {
            FakeCamera::default()
        }

        fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Set the frame size the fake delivers.
        pub fn sized(self, width: u32, height: u32) -> FakeCamera {
            {
                let mut st = self.lock();
                st.width = width.max(1);
                st.height = height.max(1);
            }
            self
        }

        /// How many frames a newly started session delivers immediately (default one).
        pub fn frames_on_start(self, frames: u32) -> FakeCamera {
            self.lock().frames_on_start = frames;
            self
        }

        /// Make the next [`CameraIn::start`] fail with `error` (one shot: a retry tries again).
        pub fn fail_start(self, error: CameraError) -> FakeCamera {
            self.lock().fail_start = Some(error);
            self
        }

        /// Queue an event for the next session start.
        pub fn queue(&self, event: CameraEvent) {
            self.lock().script.push(event);
        }

        /// Deliver an event to the running session, if any. A full channel drops it, exactly as
        /// the real preview does.
        pub fn emit(&self, event: CameraEvent) {
            let sender = self.lock().sender.clone();
            if let Some(tx) = sender {
                let _ = tx.try_send(event);
            }
        }

        /// Deliver one RGBA frame to the running session. Returns it so a test can compare.
        pub fn push_frame(&self) -> CameraFrame {
            let (frame, sender) = {
                let mut st = self.lock();
                let seq = st.seq;
                st.seq = st.seq.wrapping_add(1);
                (make_frame(seq, st.width, st.height), st.sender.clone())
            };
            if let Some(tx) = sender {
                let _ = tx.try_send(CameraEvent::Frame(frame.clone()));
            }
            frame
        }

        /// Report a terminal failure and end the session.
        pub fn fail(&self, error: CameraError) {
            let mut st = self.lock();
            if let Some(tx) = st.sender.take() {
                let _ = tx.try_send(CameraEvent::Failed(error));
            }
        }

        /// End the session cleanly.
        pub fn finish(&self) {
            let mut st = self.lock();
            if let Some(tx) = st.sender.take() {
                let _ = tx.try_send(CameraEvent::Closed);
            }
        }

        /// Sessions started so far.
        pub fn starts(&self) -> usize {
            self.lock().starts
        }

        /// Stops requested so far.
        pub fn stops(&self) -> usize {
            self.lock().stops
        }

        /// Whether a session is currently open.
        pub fn running(&self) -> bool {
            self.lock().sender.is_some()
        }

        /// The device reported in `Opened`.
        pub fn info(&self) -> CameraInfo {
            let st = self.lock();
            info_for(&st.device, st.width, st.height)
        }
    }

    fn info_for(device: &CameraDesc, width: u32, height: u32) -> CameraInfo {
        CameraInfo { device: device.clone(), width, height, fps: 30.0, fps_requested: false, source_format: PixelFormat::Bgra8 }
    }

    /// One deterministic frame: the red channel varies with `seq`, so a test can tell frames apart
    /// without decoding anything.
    fn make_frame(seq: u64, width: u32, height: u32) -> CameraFrame {
        let width = width.max(1);
        let height = height.max(1);
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..width as usize * height as usize {
            rgba.extend_from_slice(&[(seq % 251) as u8, (seq / 251 % 251) as u8, 0x40, 0xFF]);
        }
        CameraFrame { seq, at: Instant::now(), source_t: None, width, height, rgba: Arc::from(rgba.into_boxed_slice()) }
    }

    impl CameraIn for FakeCamera {
        fn start(&mut self, request: &CameraRequest) -> Result<CameraSession, CameraError> {
            let (width, height, device, frames, script, mut seq) = {
                let mut st = self.lock();
                st.starts = st.starts.saturating_add(1);
                if let Some(error) = st.fail_start.take() {
                    return Err(error);
                }
                if let Some(f) = request.format {
                    st.width = f.width.max(1);
                    st.height = f.height.max(1);
                }
                (st.width, st.height, st.device.clone(), st.frames_on_start, std::mem::take(&mut st.script), st.seq)
            };
            // The initial burst is `Opened` plus the queued script and frames: size the channel
            // for all of it, so a test's configured start is never silently short, keeping the
            // usual capacity of two as the floor. Later `push_frame`/`emit` calls stay bounded
            // and latest-wins, as before.
            let (tx, rx) = mpsc::sync_channel((1 + script.len() + frames as usize).max(2));
            self.lock().sender = Some(tx.clone());
            let _ = tx.try_send(CameraEvent::Opened(info_for(&device, width, height)));
            for event in script {
                let _ = tx.try_send(event);
            }
            for _ in 0..frames {
                let _ = tx.try_send(CameraEvent::Frame(make_frame(seq, width, height)));
                seq = seq.wrapping_add(1);
            }
            self.lock().seq = seq;
            Ok(CameraSession { started_at: Instant::now(), events: rx })
        }

        fn stop(&mut self) {
            let mut st = self.lock();
            st.stops = st.stops.saturating_add(1);
            st.sender = None;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A backend that only implements the required methods.
    struct Minimal;

    impl CameraIn for Minimal {
        fn start(&mut self, _request: &CameraRequest) -> Result<CameraSession, CameraError> {
            Err(CameraError::Unsupported)
        }

        fn stop(&mut self) {}
    }

    #[test]
    fn optional_probes_report_unsupported_instead_of_panicking() {
        let mut camera = Minimal;
        let devices = camera.devices().recv().expect("a result");
        assert_eq!(devices, Err(CameraError::Unsupported));
        let formats = camera.formats(None).recv().expect("a result");
        assert_eq!(formats, Err(CameraError::Unsupported));
    }

    #[test]
    fn the_default_request_is_720p_at_30() {
        let request = CameraRequest::default();
        assert_eq!(request.device, None);
        let format = request.format_or_default();
        assert_eq!((format.width, format.height), (1280, 720));
        assert_eq!(format.fps, 30.0);
        assert_eq!(format.pixel_format, PixelFormat::Bgra8);
    }

    #[test]
    fn status_helpers_see_live_and_failed() {
        assert!(!CameraStatus::Off.is_live());
        assert!(CameraStatus::Starting.info().is_none());
        let info = CameraInfo::default();
        assert_eq!(CameraStatus::Live(info.clone()).info(), Some(&info));
        assert_eq!(CameraStatus::Failed(CameraError::Lost).error(), Some(&CameraError::Lost));
    }
}
pub const MAX_CLIP_MS: u32 = 10 * 60 * 1000;
/// Largest MP4 one slide may record.
pub const MAX_CLIP_BYTES: usize = 64 << 20;

/// Why a clip stopped before its slide did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameoCap {
    /// The slide recorded [`MAX_CLIP_MS`].
    Duration,
    /// The clip reached [`MAX_CLIP_BYTES`].
    Bytes,
}

/// A finished recording, as the model's media part.
#[derive(Clone, Debug)]
pub struct CameoClip {
    pub mp4: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
    pub frames: u64,
}

/// What [`CameoRecorder::seal`] produced.
pub enum Seal {
    /// The clip still owes samples: seal it again on the returned recorder, on a later pass.
    Pending(CameoRecorder),
    /// Every sample is written: the clip and the cap that ended it, if any.
    Done(CameoClip, Option<CameoCap>),
}

/// Turns camera frames into one video-only MP4 for a slide.
///
/// Frames arrive whenever the camera delivers them; the recorder samples them at a constant
/// `fps` on the slide's clock (a slow camera repeats its last frame, a fast one is thinned) so the
/// clip's duration matches the slide's dwell without an audio track to sync against.
pub struct CameoRecorder {
    track: crate::encode::H264Mp4Track,
    width: u32,
    height: u32,
    fps: u32,
    start_ms: u64,
    written: u64,
    /// The samples due so far on the slide's clock; [`CameoRecorder::tick`] writes the rest.
    target: u64,
    /// The frame the samples being written show, kept as the camera handed it over so a frame
    /// that is never sampled costs no fitting.
    image: Option<SrcFrame>,
    /// Frames that arrived while earlier samples were being written, each with the sample count
    /// where it starts showing.
    pending: VecDeque<(u64, SrcFrame)>,
    /// Once the clip is closing, the sample count it must reach and its duration: fixed on the
    /// first [`CameoRecorder::seal`] so a close spread over several passes agrees with itself.
    sealing: Option<(u64, u32)>,
    /// The image the last written sample shows: the bytes are otherwise only inside the MP4
    /// (tests only).
    #[cfg(test)]
    last_written: Option<Vec<u8>>,
    capped: Option<CameoCap>,
    /// Largest clip this recorder keeps, in MP4 bytes ([`MAX_CLIP_BYTES`] unless a test lowers it).
    max_bytes: usize,
}

/// One camera frame as delivered: fitted only when a sample is actually due.
struct SrcFrame {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
}

/// Most samples one push or tick writes, so a long stall is caught up across passes instead of
/// freezing the show on one call. At the 15 fps a Cameo records this is two seconds.
pub const MAX_SAMPLES_PER_CALL: u64 = 30;

/// Retained pending frames while encoding catches up; frames at the same sample boundary
/// coalesce and the oldest pending frame is dropped when this cap is reached.
const MAX_PENDING_FRAMES: usize = 8;

impl CameoRecorder {
    /// `target` is in pixels and both sides are made even; the encoder needs that for 4:2:0.
    ///
    /// Out-of-range values are clamped, not rejected: sides to 16–1280 and `fps` to 1–60 (the
    /// sizes a Cameo is captured at). [`crate::H264Mp4Track::new`] rejects instead, because a
    /// manually built track must not silently change the picture the caller asked for.
    pub fn new(target: (u32, u32), fps: u32, qp: u8, start_ms: u64) -> crate::Result<Self> {
        let width = even(target.0.clamp(16, 1280));
        let height = even(target.1.clamp(16, 1280));
        let fps = fps.clamp(1, 60);
        Ok(CameoRecorder {
            track: crate::encode::H264Mp4Track::new(width, height, fps, qp)?,
            width,
            height,
            fps,
            start_ms,
            written: 0,
            target: 0,
            image: None,
            pending: VecDeque::new(),
            sealing: None,
            #[cfg(test)]
            last_written: None,
            capped: None,
            max_bytes: MAX_CLIP_BYTES,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn frames(&self) -> u64 {
        self.written
    }

    /// The clip reached [`MAX_CLIP_MS`] or its byte budget: stop the camera for this slide.
    pub fn capped(&self) -> bool {
        self.capped.is_some()
    }

    /// Which limit stopped the clip, for the show's status line.
    pub fn cap(&self) -> Option<CameoCap> {
        self.capped
    }

    /// Sample bytes the clip may hold, leaving room for the MP4 container's own boxes.
    fn byte_budget(&self) -> u64 {
        let margin = (self.max_bytes / 64).max(1 << 10);
        self.max_bytes.saturating_sub(margin) as u64
    }

    /// Advance the recording target and duration cap from the clock even when no frame arrives.
    pub fn advance(&mut self, now_ms: u64) {
        if now_ms < self.start_ms {
            return;
        }
        let elapsed = now_ms - self.start_ms;
        let want = (elapsed.saturating_mul(u64::from(self.fps)) / 1000).min(self.max_frames());
        self.target = self.target.max(want);
        if elapsed >= u64::from(MAX_CLIP_MS) && self.capped.is_none() {
            self.capped = Some(CameoCap::Duration);
        }
    }

    /// Take one frame. Frames may arrive late or early; only the target rate is written, and the
    /// writing itself happens in [`CameoRecorder::tick`] so this call stays cheap however long the
    /// show was busy.
    pub fn push(&mut self, frame: &CameraFrame, now_ms: u64) -> crate::Result<()> {
        let need = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| crate::MediaError::Corrupt("a camera frame wider than memory".into()))?;
        if frame.width == 0 || frame.height == 0 || frame.rgba.len() != need {
            return Err(crate::MediaError::Corrupt(format!(
                "a {}×{} camera frame is {need} bytes, not {}",
                frame.width,
                frame.height,
                frame.rgba.len()
            )));
        }
        if now_ms < self.start_ms {
            return Ok(());
        }
        let elapsed = now_ms - self.start_ms;
        let want = (elapsed.saturating_mul(u64::from(self.fps)) / 1000).min(self.max_frames());
        self.target = self.target.max(want);
        let boundary = want.max(self.written);
        let src = SrcFrame { width: frame.width, height: frame.height, rgba: frame.rgba.clone() };
        if self.image.is_none() {
            if boundary > 0 {
                // Preserve the time before the camera delivered its first frame with black samples;
                // the first real frame starts at the boundary where it arrived.
                let mut rgba = vec![0u8; need];
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                self.image = Some(SrcFrame { width: frame.width, height: frame.height, rgba: Arc::from(rgba) });
                self.pending.push_back((boundary, src));
            } else {
                // A frame captured at slide entry is active from sample zero.
                self.image = Some(src);
            }
        } else if self.written >= boundary && self.pending.is_empty() {
            self.image = Some(src);
        } else if let Some((last, pending)) = self.pending.back_mut()
            && *last == boundary
        {
            *pending = src;
        } else {
            self.pending.push_back((boundary, src));
            while self.pending.len() > MAX_PENDING_FRAMES {
                self.pending.pop_front();
            }
        }
        if elapsed >= u64::from(MAX_CLIP_MS) {
            self.capped = Some(CameoCap::Duration);
        }
        Ok(())
    }

    /// Write the samples that are due, up to `budget` pictures. Called once per show pass so a
    /// stall (or a slow camera) is caught up over several passes without blocking one.
    pub fn tick(&mut self, budget: u64) -> crate::Result<()> {
        self.fill_to(self.target, budget)
    }

    /// Write the missing samples up to `want`, repeating the current image. Stops at `budget`
    /// samples or the byte budget, keeping what is written, so an over-long slide keeps a
    /// truncated clip and the rest is written by the next pass.
    fn fill_to(&mut self, want: u64, budget: u64) -> crate::Result<()> {
        // A byte-capped clip already holds everything it may: the refused picture became the
        // encoder's reference, so encoding the same frame again would write all-skipped
        // samples the decoder renders from the last muxed picture — frames past the cap
        // showing the wrong picture. `seal` finalizes capped clips on the `Done` path below.
        if self.capped == Some(CameoCap::Bytes) {
            return Ok(());
        }
        self.promote_pending();
        if self.written >= want {
            return Ok(());
        }
        let mut left = budget;
        loop {
            self.promote_pending();
            if self.written >= want || left == 0 {
                break;
            }
            let boundary = self.pending.front().map(|(boundary, _)| (*boundary).min(want)).unwrap_or(want);
            if self.written >= boundary {
                if self.pending.pop_front().is_some() {
                    continue;
                }
                break;
            }
            let Some(src) = self.image.take() else { return Ok(()) };
            let fitted = crate::encode::fitted_rgba(&src.rgba, src.width, src.height, self.width, self.height)?;
            while self.written < boundary && left > 0 {
                // The finished sample's own size decides: it is already encoded when the track says
                // no, so a refusal ends the clip here — writing more would only change pictures the
                // clip never holds.
                if !self.track.push_rgba_capped(&fitted, self.byte_budget())? {
                    self.capped = Some(CameoCap::Bytes);
                    break;
                }
                self.note_written(&fitted);
                self.written += 1;
                left -= 1;
            }
            self.image = Some(src);
            if self.capped == Some(CameoCap::Bytes) {
                break;
            }
        }
        self.promote_pending();
        Ok(())
    }

    fn promote_pending(&mut self) {
        while self.pending.front().is_some_and(|(boundary, _)| *boundary <= self.written) {
            if let Some((_, next)) = self.pending.pop_front() {
                self.image = Some(next);
            }
        }
    }

    fn max_frames(&self) -> u64 {
        u64::from(MAX_CLIP_MS) * u64::from(self.fps) / 1000
    }

    /// Remember the image the sample just written shows: the bytes otherwise only live inside the
    /// MP4, and a test has to compare them.
    #[cfg(test)]
    fn note_written(&mut self, frame: &[u8]) {
        self.last_written = Some(frame.to_vec());
    }

    #[cfg(not(test))]
    fn note_written(&mut self, _frame: &[u8]) {}

    /// Close the clip at `now_ms`, writing at most `budget` pictures. While samples remain, the
    /// recorder comes back [`Seal::Pending`] and the caller seals it again on a later pass, so a
    /// long gap is caught up over several passes instead of blocking a slide change on encoding.
    /// The sample count and duration are fixed on the first call, so the passes agree.
    ///
    /// [`CameoRecorder::finish`] is the one-call form for a caller with nowhere to spread the work.
    pub fn seal(mut self, now_ms: u64, budget: u64) -> crate::Result<Seal> {
        if self.image.is_none() {
            return Err(crate::MediaError::Missing("camera frames"));
        }
        let (total, duration_ms) = match self.sealing {
            Some(fixed) => fixed,
            None => {
                let raw_elapsed = now_ms.saturating_sub(self.start_ms);
                if raw_elapsed > u64::from(MAX_CLIP_MS) && self.capped.is_none() {
                    self.capped = Some(CameoCap::Duration);
                }
                let elapsed = raw_elapsed.min(u64::from(MAX_CLIP_MS));
                let duration_ms = u32::try_from(elapsed).unwrap_or(MAX_CLIP_MS);
                let total = (u64::from(duration_ms) * u64::from(self.fps) / 1000).max(1).min(self.max_frames());
                self.sealing = Some((total, duration_ms));
                (total, duration_ms)
            }
        };
        self.fill_to(total, budget)?;
        // The byte budget stops the clip early: what is written is the whole clip, as `finish`
        // kept it before `seal` existed. Anything else may be finished by a later pass.
        if self.written < total && self.capped != Some(CameoCap::Bytes) {
            return Ok(Seal::Pending(self));
        }
        let frames = self.written;
        let duration_ms = if self.capped == Some(CameoCap::Bytes) {
            u32::try_from(frames.saturating_mul(1000) / u64::from(self.fps)).unwrap_or(duration_ms).min(duration_ms)
        } else {
            duration_ms.max(u32::try_from(frames.saturating_mul(1000) / u64::from(self.fps)).unwrap_or(duration_ms))
        };
        let width = self.width;
        let height = self.height;
        let mp4 = self.track.finish()?;
        if mp4.len() > MAX_CLIP_BYTES {
            return Err(crate::MediaError::Unsupported(format!("a {} MB camera clip", mp4.len() / (1 << 20))));
        }
        Ok(Seal::Done(CameoClip { mp4, width, height, duration_ms, frames }, self.capped))
    }

    /// Close the clip at `now_ms` in one call, filling the last period with the last frame. A
    /// close that owes many samples does all of them here, so a show host spreads the work with
    /// [`CameoRecorder::seal`] instead.
    pub fn finish(mut self, now_ms: u64) -> crate::Result<CameoClip> {
        loop {
            match self.seal(now_ms, MAX_SAMPLES_PER_CALL)? {
                Seal::Done(clip, _) => return Ok(clip),
                Seal::Pending(rec) => self = rec,
            }
        }
    }
}

/// Round up to the next even value at least 16.
fn even(v: u32) -> u32 {
    (v.max(16) + 1) & !1
}

#[cfg(test)]
mod recorder_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn frame(seq: u64, rgba: [u8; 4]) -> CameraFrame {
        CameraFrame { seq, at: Instant::now(), source_t: None, width: 16, height: 16, rgba: Arc::from(rgba.repeat(16 * 16)) }
    }

    #[test]
    fn a_late_first_frame_keeps_the_leading_gap() {
        let mut rec = CameoRecorder::new((16, 16), 10, 30, 0).unwrap();
        rec.push(&frame(0, [255, 0, 0, 255]), 1_000).unwrap();
        assert_eq!(&rec.image.as_ref().unwrap().rgba[..4], &[0, 0, 0, 255]);
        assert_eq!(rec.pending.len(), 1);
        rec.tick(10).unwrap();
        assert_eq!(rec.written, 10);
        assert_eq!(&rec.last_written.as_ref().unwrap()[..4], &[0, 0, 0, 255], "the first second stays black");
        assert_eq!(&rec.image.as_ref().unwrap().rgba[..4], &[255, 0, 0, 255], "the delivered frame starts at its own boundary");
    }

    #[test]
    fn a_pending_picture_keeps_its_sample_boundary() {
        let mut rec = CameoRecorder::new((16, 16), 10, 30, 0).unwrap();
        rec.push(&frame(0, [255, 0, 0, 255]), 0).unwrap();
        rec.push(&frame(1, [0, 255, 0, 255]), 1_000).unwrap();
        rec.tick(5).unwrap();
        assert_eq!(rec.written, 5);
        rec.push(&frame(2, [0, 0, 255, 255]), 2_000).unwrap();
        rec.tick(5).unwrap();
        assert_eq!(rec.written, 10);
        let current = rec.image.as_ref().unwrap();
        assert_eq!(&current.rgba[..4], &[0, 255, 0, 255], "the second frame becomes active at sample 10");
        assert_eq!(rec.pending.len(), 1, "the third frame stays pending for sample 20");
        rec.tick(10).unwrap();
        assert_eq!(rec.written, 20);
        assert_eq!(&rec.image.as_ref().unwrap().rgba[..4], &[0, 0, 255, 255], "the third frame waits its own boundary");
    }
}

/// The settings a recorded-Cameo session asks for; the capture seam names the same request.
pub type CameraConfig = CameraRequest;

/// Most events one [`CameraSession::drain`] call takes, so a busy camera cannot starve a pass.
pub const MAX_DRAIN: usize = 256;

/// One non-blocking drain of a camera session.
pub struct Drained {
    pub events: Vec<CameraEvent>,
    pub truncated: bool,
}

impl CameraSession {
    /// Build a session from a worker's event channel.
    pub fn new(started_at: Instant, events: Receiver<CameraEvent>) -> Self {
        CameraSession { started_at, events }
    }

    /// Take the events waiting on the channel without blocking; stops at [`MAX_DRAIN`].
    pub fn drain(&mut self) -> Drained {
        let mut events = Vec::new();
        let mut truncated = false;
        while events.len() < MAX_DRAIN {
            match self.events.try_recv() {
                Ok(e) => events.push(e),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if !events.iter().any(|e| matches!(e, CameraEvent::Closed | CameraEvent::Failed(_))) {
                        events.push(CameraEvent::Closed);
                    }
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        if events.len() == MAX_DRAIN {
            truncated = true;
        }
        Drained { events, truncated }
    }
}

impl CameraFrame {
    /// Milliseconds between this frame's capture and `newest`.
    pub fn lag_ms(&self, newest: Instant) -> u64 {
        let lag = newest.saturating_duration_since(self.at).as_millis();
        u64::try_from(lag).unwrap_or(u64::MAX)
    }
}
