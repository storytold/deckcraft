//! Screen capture for the desktop host: craft-platform's capture on the native builds, a stub
//! elsewhere.
//!
//! craft-platform captures the whole desktop in one call (every monitor's pixels, primary first),
//! so the host records the monitor the picker chose and crops the region inside it. The capture
//! runs on its own thread: the platform call blocks until the picture is ready, and the recorder
//! asks for a frame between UI passes.

use std::sync::{Arc, Mutex};

use craft::host::Wake;
use deckcraft_screen::{CaptureOptions, CaptureStatus, CaptureTarget, ScreenError, ScreenFrame, ScreenIn, TargetKind};

/// The host's screen-capture device, or `None` where the platform has no capture.
pub fn host(wake: Wake) -> Option<Box<dyn ScreenIn>> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    Some(Box::new(PlatformScreen::new(wake)))
}

/// How long one capture may take before the caller gives up. A platform that waits on a
/// permission prompt must not hold the UI thread, which lists the targets, forever.
const CAPTURE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What the capture worker and the UI share.
struct Shared {
    /// The worker is capturing.
    running: bool,
    /// Bumped on every start and stop: a worker whose generation is no longer current has been
    /// replaced (or cancelled) and may not publish its frames, errors or status into the state.
    generation: u64,
    /// The newest frame the worker produced.
    frame: Option<ScreenFrame>,
    /// The monitors the last capture saw, with the ids the picker uses.
    targets: Vec<CaptureTarget>,
    /// The capture failed; the UI shows this.
    error: Option<ScreenError>,
    /// What the last capture said about permission and support; [`ScreenIn::status`] reports it,
    /// so the picker's "Grant permission…" appears when the system refused.
    status: CaptureStatus,
}

impl Default for Shared {
    fn default() -> Self {
        // The device starts out ready: the native platforms capture, and a capture that fails says
        // why.
        Shared { running: false, generation: 0, frame: None, targets: Vec::new(), error: None, status: CaptureStatus::Ready }
    }
}

/// Poll `take` until it answers, `keep_going` turns false, or `limit` passes; `None` when it never
/// answered in time.
fn wait_while<T>(mut take: impl FnMut() -> Option<T>, mut keep_going: impl FnMut() -> bool, limit: std::time::Duration) -> Option<T> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        if let Some(answer) = take() {
            return Some(answer);
        }
        if !keep_going() || std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
}

/// A finished capture as the recorder's error and the device's status: a refused or unsupported
/// capture is a permission state the picker can act on, never a generic failure.
fn classify(result: &Result<craft::platform::screen::Capture, craft::platform::screen::ScreenError>) -> (Option<ScreenError>, CaptureStatus) {
    use craft::platform::screen::{Capture, ScreenError as PlatformError};
    match result {
        Ok(Capture::Images(_)) => (None, CaptureStatus::Ready),
        Ok(Capture::Color(_)) => (Some(ScreenError::Unavailable), CaptureStatus::Unsupported),
        Err(PlatformError::Denied) => (Some(ScreenError::PermissionDenied), CaptureStatus::PermissionDenied),
        Err(PlatformError::Unsupported) => (Some(ScreenError::Unavailable), CaptureStatus::Unsupported),
        Err(PlatformError::Cancelled) => (Some(ScreenError::Failed("the screen capture was cancelled".into())), CaptureStatus::Ready),
        Err(PlatformError::Failed(message)) => (Some(ScreenError::Failed(message.clone())), CaptureStatus::Ready),
    }
}

/// The picture the take records: the target the picker chose, or the first when the host picks its
/// own source. A chosen target that is gone fails the take instead of quietly recording another
/// display.
fn pick_image<T>(images: &[T], target: Option<u64>) -> Result<usize, ScreenError> {
    match target {
        None => images.first().map(|_| 0).ok_or(ScreenError::NoDevice),
        Some(id) => usize::try_from(id)
            .ok()
            .and_then(|i| images.get(i).map(|_| i))
            .ok_or_else(|| ScreenError::Failed(format!("the chosen capture target {id} is gone"))),
    }
}

/// The craft-platform-backed capture device.
struct PlatformScreen {
    wake: Wake,
    shared: Arc<Mutex<Shared>>,
}

impl PlatformScreen {
    fn new(wake: Wake) -> Self {
        PlatformScreen { wake, shared: Arc::new(Mutex::new(Shared::default())) }
    }
}

impl ScreenIn for PlatformScreen {
    fn status(&mut self) -> CaptureStatus {
        // What the last capture said: a system that refused it reports `PermissionDenied`, so the
        // picker's "Grant permission…" is reachable and `ScreenState::start` refuses the take.
        self.shared.lock().map(|s| s.status).unwrap_or(CaptureStatus::Unsupported)
    }

    fn cached_targets(&mut self) -> Result<Vec<CaptureTarget>, ScreenError> {
        Ok(self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?.targets.clone())
    }

    fn targets(&mut self) -> Result<Vec<CaptureTarget>, ScreenError> {
        // The monitors are only known once a capture has run; the worker caches them.
        let targets = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?.targets.clone();
        if targets.is_empty() {
            // Ask for one picture so the picker has the monitor list to show. A capture that never
            // answers (a permission prompt waiting for the user) is an error, not a frozen UI.
            self.capture_once()?;
            let targets = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?.targets.clone();
            if targets.is_empty() {
                return Err(ScreenError::NoDevice);
            }
            return Ok(targets);
        }
        Ok(targets)
    }

    fn request_permission(&mut self) -> bool {
        // Asking again is a capture: the system shows its prompt and its answer is this device's
        // status from then on.
        self.capture_once().is_ok() && self.status() == CaptureStatus::Ready
    }

    fn start(&mut self, options: &CaptureOptions) -> Result<(), ScreenError> {
        self.stop();
        let shared = self.shared.clone();
        let wake = self.wake.clone();
        let options = options.clone();
        let generation = {
            let mut state = shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
            state.running = true;
            state.generation = state.generation.wrapping_add(1);
            state.frame = None;
            state.error = None;
            state.generation
        };
        std::thread::spawn(move || {
            capture_loop(wake, options, shared, generation);
        });
        Ok(())
    }

    fn frame(&mut self) -> Result<Option<ScreenFrame>, ScreenError> {
        let mut state = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        Ok(state.frame.take())
    }

    fn stop(&mut self) {
        if let Ok(mut state) = self.shared.lock() {
            state.running = false;
            state.generation = state.generation.wrapping_add(1);
            state.frame = None;
        }
    }
}

impl PlatformScreen {
    /// One capture, so the picker can list the monitors. The wait is bounded: the UI thread calls
    /// this, and a platform that waits on a permission prompt must not freeze the window.
    fn capture_once(&mut self) -> Result<(), ScreenError> {
        let handle = craft::platform::screen::capture(1.0, self.wake.clone());
        let Some(result) = wait_while(|| handle.try_take(), || true, CAPTURE_WAIT) else {
            let timeout = ScreenError::Failed("the screen capture did not answer".into());
            if let Ok(mut state) = self.shared.lock() {
                state.error = Some(timeout.clone());
            }
            return Err(timeout);
        };
        let (error, status) = classify(&result);
        let targets = match &result {
            Ok(craft::platform::screen::Capture::Images(images)) => images
                .iter()
                .enumerate()
                .map(|(i, image)| CaptureTarget {
                    id: i as u64,
                    kind: TargetKind::Display,
                    title: if image.name.is_empty() { format!("Display {}", i + 1) } else { image.name.clone() },
                    width: image.size[0],
                    height: image.size[1],
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut state = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
        state.status = status;
        state.error = error.clone();
        if error.is_none() {
            state.targets = targets;
        }
        match error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// End the take with `error`: the UI shows it and no further frame is captured. A worker whose
/// generation has been superseded (a new take started, or the take was cancelled) changes nothing.
fn fail(shared: &Arc<Mutex<Shared>>, generation: u64, error: ScreenError, status: CaptureStatus) {
    if let Ok(mut state) = shared.lock() {
        if state.generation != generation || !state.running {
            return;
        }
        state.error = Some(error);
        state.status = status;
        state.running = false;
    }
}

/// The capture worker: one platform capture after another, until the recording stops or the take
/// is replaced.
fn capture_loop(wake: Wake, options: CaptureOptions, shared: Arc<Mutex<Shared>>, generation: u64) {
    let running = || shared.lock().map(|s| s.running && s.generation == generation).unwrap_or(false);
    while running() {
        let handle = craft::platform::screen::capture(1.0, wake.clone());
        // A capture that never answers ends the take instead of spinning the worker forever.
        let Some(result) = wait_while(|| handle.try_take(), running, CAPTURE_WAIT) else {
            if running() {
                fail(&shared, generation, ScreenError::Failed("the screen capture did not answer".into()), CaptureStatus::Ready);
            }
            return;
        };
        let (error, status) = classify(&result);
        if let Some(error) = error {
            fail(&shared, generation, error, status);
            return;
        }
        // `classify` answers no error only for pictures.
        let Ok(craft::platform::screen::Capture::Images(images)) = result else { return };
        let image = match pick_image(&images, options.target) {
            Ok(at) => &images[at],
            // The display the picker chose is gone: recording another one would capture something
            // the user did not ask for.
            Err(e) => {
                fail(&shared, generation, e, status);
                return;
            }
        };
        // A region the capture cannot serve (a display shrank under it) would spin the take at
        // zero frames; fail it with the reason instead.
        let Some(frame) = bgra(image, options.region) else {
            fail(&shared, generation, ScreenError::Failed("the capture region is outside the screen".into()), status);
            return;
        };
        if let Ok(mut state) = shared.lock() {
            if !state.running || state.generation != generation {
                return;
            }
            state.status = status;
            state.frame = Some(frame);
        }
    }
}

/// The captured picture as BGRA, cropped to the region the picker chose.
fn bgra(image: &craft::platform::screen::ScreenImage, region: Option<deckcraft_screen::CaptureRegion>) -> Option<ScreenFrame> {
    let width = image.size[0];
    let height = image.size[1];
    let stride = (width as usize).checked_mul(4)?;
    let rgba = image.rgba.as_slice();
    if rgba.len() < stride.checked_mul(height as usize)? {
        return None;
    }
    let (x, y, w, h) = match region {
        Some(region) => {
            let x = region.x.max(0) as usize;
            let y = region.y.max(0) as usize;
            let w = (region.width as usize).min(width as usize - x.min(width as usize));
            let h = (region.height as usize).min(height as usize - y.min(height as usize));
            (x, y, w, h)
        }
        None => (0, 0, width as usize, height as usize),
    };
    if w == 0 || h == 0 {
        return None;
    }
    let mut data = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        let start = (y + row) * stride + x * 4;
        for px in rgba[start..start + w * 4].as_chunks::<4>().0 {
            // craft-platform hands over straight RGBA; the recorder wants BGRA.
            data.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    ScreenFrame::new(w as u32, h as u32, w * 4, data)
}

#[cfg(test)]
mod tests {
    use super::{CAPTURE_WAIT, classify, pick_image, wait_while};

    /// A platform that waits on a permission prompt must not hold the UI thread: the wait ends at
    /// the limit, and a capture that answers at once is taken as it is.
    #[test]
    fn a_capture_that_never_answers_gives_up() {
        assert_eq!(wait_while(|| Some(7), || true, CAPTURE_WAIT), Some(7), "an answer is taken at once");
        assert_eq!(wait_while(|| None::<u8>, || true, std::time::Duration::from_millis(20)), None, "a silent capture times out");
        assert_eq!(wait_while(|| None::<u8>, || false, CAPTURE_WAIT), None, "a stopped take stops waiting");
    }

    /// A refused or unsupported capture is a permission state the picker can act on, and a
    /// cancelled one keeps its own sentence instead of collapsing into a generic failure.
    #[test]
    fn a_capture_result_keeps_its_permission_state() {
        use craft::platform::screen::{Capture, ScreenError as PlatformError};
        use deckcraft_screen::{CaptureStatus, ScreenError};
        let pictures = Ok(Capture::Images(Vec::new()));
        assert_eq!(classify(&pictures), (None, CaptureStatus::Ready));
        let colour = Ok(Capture::Color([0.0, 0.0, 0.0]));
        assert_eq!(classify(&colour), (Some(ScreenError::Unavailable), CaptureStatus::Unsupported));
        assert_eq!(classify(&Err(PlatformError::Denied)), (Some(ScreenError::PermissionDenied), CaptureStatus::PermissionDenied));
        assert_eq!(classify(&Err(PlatformError::Unsupported)), (Some(ScreenError::Unavailable), CaptureStatus::Unsupported));
        let cancelled = classify(&Err(PlatformError::Cancelled)).0.expect("cancelled is an error");
        assert!(matches!(&cancelled, ScreenError::Failed(m) if m.contains("cancelled")), "{cancelled}");
        let failed = classify(&Err(PlatformError::Failed("no display".into()))).0.expect("failed is an error");
        assert!(matches!(&failed, ScreenError::Failed(m) if m == "no display"), "{failed}");
    }

    /// The take records the display the picker chose; one that is gone fails the take instead of
    /// quietly recording another.
    #[test]
    fn a_missing_chosen_target_fails_the_take_instead_of_recording_another_display() {
        let images = ['a', 'b', 'c'];
        assert_eq!(pick_image(&images, Some(1)), Ok(1));
        assert_eq!(pick_image(&images, None), Ok(0), "a host that picks its own source records the first");
        let gone = pick_image(&images, Some(7)).expect_err("the chosen display is gone");
        assert!(gone.to_string().contains("is gone"), "{gone}");
        assert!(pick_image(&images, Some(u64::MAX)).is_err());
        assert!(pick_image::<char>(&[], None).is_err(), "no display at all");
    }
}
