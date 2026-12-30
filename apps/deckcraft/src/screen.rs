//! Screen capture for the desktop host: craft-platform's capture on the native builds, a stub
//! elsewhere.
//!
//! craft-platform captures the whole desktop in one call (every monitor's pixels, primary first),
//! so the host records the monitor the picker chose and crops the region inside it. The capture
//! runs on its own thread: the platform call blocks until the picture is ready, and the recorder
//! asks for a frame between UI passes.

use std::sync::{Arc, Mutex};

use craft::host::Wake;
use craft::platform::screen::ScreenImage;
use deckcraft_screen::{CaptureOptions, CaptureStatus, CaptureTarget, ScreenError, ScreenFrame, ScreenIn, TargetKind};

/// What identifies a display across captures: its system name, position in the virtual desktop
/// and pixel size. Including the origin keeps two identical monitors with the same name apart.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DisplayKey {
    name: String,
    origin: [i32; 2],
    size: [u32; 2],
}

impl DisplayKey {
    fn of(image: &ScreenImage) -> Self {
        DisplayKey { name: image.name.clone(), origin: image.origin, size: image.size }
    }

    fn matches(&self, image: &ScreenImage) -> bool {
        self.size == image.size && self.origin == image.origin && self.name == image.name
    }
}

/// Whether the session runs the platform's Wayland backend, which returns one colour from the
/// portal's `PickColor` instead of monitor images. Asking it for frames would open the desktop
/// colour picker; the recording picker reports unavailable before any such call instead.
fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland")
}

/// Whether `images` still lists the monitors the user chose from. A name or geometry change
/// anywhere in the desktop can make a re-matched key name a different physical display (macOS
/// renames the main display and moves origins when the main display changes), so the layout is
/// verified before a key match is trusted.
fn same_layout(expected: &[DisplayKey], images: &[ScreenImage]) -> bool {
    if expected.len() != images.len() {
        return false;
    }
    let mut unmatched: Vec<&DisplayKey> = expected.iter().collect();
    for image in images {
        let Some(at) = unmatched.iter().position(|key| key.matches(image)) else {
            return false;
        };
        unmatched.swap_remove(at);
    }
    unmatched.is_empty()
}

/// The source a take records: the host's first display, or one particular display.
#[derive(Clone, Debug)]
enum Chosen {
    First,
    Display { id: u64, key: DisplayKey, layout: Vec<DisplayKey> },
}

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

/// The pause between capture starts for a requested frame rate. The recorder receives at most one
/// picture per interval, so capturing faster only burns CPU (and requests repaints it discards).
fn capture_interval(fps: u32) -> std::time::Duration {
    std::time::Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, 240)))
}

/// Sleep until `deadline`, checking `keep_going` along the way so a Stop cancels the wait.
/// Returns false when the take ended during the wait.
fn wait_until(deadline: std::time::Instant, keep_going: &dyn Fn() -> bool) -> bool {
    loop {
        let now = std::time::Instant::now();
        if now >= deadline {
            return keep_going();
        }
        if !keep_going() {
            return false;
        }
        std::thread::sleep((deadline - now).min(std::time::Duration::from_millis(4)));
    }
}

/// What the capture worker and the UI share.
struct Shared {
    /// The worker is capturing.
    running: bool,
    /// Bumped on every start and stop: a worker whose generation is no longer current has been
    /// replaced (or cancelled) and may not publish its frames, errors or status into the state.
    generation: u64,
    /// The take is paused: the worker holds capture and drops in-flight captures.
    paused: bool,
    /// Bumped whenever the take pauses or resumes, so a capture started before the change cannot
    /// publish after it.
    epoch: u64,
    /// The newest frame the worker produced.
    frame: Option<ScreenFrame>,
    /// The monitors the last capture saw, with the ids the picker uses.
    targets: Vec<CaptureTarget>,
    /// Every display id handed out, so a display keeps its id and identity when the capture order
    /// changes (the platform lists the primary display first).
    target_keys: Vec<(u64, DisplayKey)>,
    /// The full display layout of the last listing: every name, origin and size the user chose
    /// from, so a later capture can tell that the layout changed under the chosen display key.
    layout: Vec<DisplayKey>,
    next_target_id: u64,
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
        Shared {
            running: false,
            generation: 0,
            paused: false,
            epoch: 0,
            frame: None,
            targets: Vec::new(),
            target_keys: Vec::new(),
            layout: Vec::new(),
            next_target_id: 0,
            error: None,
            status: CaptureStatus::Ready,
        }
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

/// The picture the take records: the display the picker chose, matched by identity, or the first
/// when the host picks its own source. A chosen display that is gone fails the take instead of
/// quietly recording whichever display now holds its old place in the capture order.
fn pick_image(images: &[ScreenImage], chosen: &Chosen) -> Result<usize, ScreenError> {
    match chosen {
        Chosen::First => images.first().map(|_| 0).ok_or(ScreenError::NoDevice),
        Chosen::Display { id, key, layout } => {
            if !same_layout(layout, images) {
                return Err(ScreenError::Failed(format!(
                    "the chosen capture target {id} is no longer on the same display layout; select the display again"
                )));
            }
            let mut matches = images.iter().enumerate().filter(|(_, image)| key.matches(image));
            let Some((at, _)) = matches.next() else {
                return Err(ScreenError::Failed(format!("the chosen capture target {id} is gone")));
            };
            if matches.next().is_some() {
                return Err(ScreenError::Failed(format!("the chosen capture target {id} matches more than one display")));
            }
            Ok(at)
        }
    }
}

/// The target list for one capture, keeping each display's id from earlier captures.
fn targets_for(images: &[ScreenImage], keys: &mut Vec<(u64, DisplayKey)>, next: &mut u64) -> Vec<CaptureTarget> {
    images
        .iter()
        .enumerate()
        .map(|(i, image)| {
            let key = DisplayKey::of(image);
            let existing = keys.iter().find(|(_, known)| known.matches(image)).map(|(id, _)| *id);
            let id = match existing {
                Some(id) => id,
                None => {
                    let id = *next;
                    *next = next.wrapping_add(1);
                    keys.push((id, key));
                    id
                }
            };
            CaptureTarget {
                id,
                kind: TargetKind::Display,
                title: if image.name.is_empty() { format!("Display {}", i + 1) } else { image.name.clone() },
                width: image.size[0],
                height: image.size[1],
            }
        })
        .collect()
}

/// The craft-platform-backed capture device.
struct PlatformScreen {
    wake: Wake,
    shared: Arc<Mutex<Shared>>,
    /// The platform backend has no image capture on this session (Wayland): report recording
    /// unavailable before calling it, where it would open the portal's colour picker.
    wayland: bool,
}

impl PlatformScreen {
    fn new(wake: Wake) -> Self {
        Self::with_backend(wake, wayland_session())
    }

    fn with_backend(wake: Wake, wayland: bool) -> Self {
        let status = if wayland { CaptureStatus::Unsupported } else { CaptureStatus::Ready };
        PlatformScreen { wake, shared: Arc::new(Mutex::new(Shared { status, ..Shared::default() })), wayland }
    }

    /// Refuse before any capture call when the backend cannot deliver images.
    fn refuse_wayland(&self) -> Result<(), ScreenError> {
        if !self.wayland {
            return Ok(());
        }
        let error = ScreenError::Unavailable;
        if let Ok(mut state) = self.shared.lock() {
            state.running = false;
            state.status = CaptureStatus::Unsupported;
            state.error = Some(error.clone());
            state.targets.clear();
            state.layout.clear();
        }
        Err(error)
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
        self.listed_targets(false)
    }

    fn refresh_targets(&mut self) -> Result<Vec<CaptureTarget>, ScreenError> {
        self.listed_targets(true)
    }

    fn request_permission(&mut self) -> bool {
        // Asking again is a capture: the system shows its prompt and its answer is this device's
        // status from then on.
        self.capture_once().is_ok() && self.status() == CaptureStatus::Ready
    }

    fn start(&mut self, options: &CaptureOptions) -> Result<(), ScreenError> {
        self.stop();
        self.refuse_wayland()?;
        let shared = self.shared.clone();
        let wake = self.wake.clone();
        let options = options.clone();
        let chosen = match options.target {
            None => Chosen::First,
            Some(id) => {
                let (key, layout) = {
                    let state = shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
                    let Some((_, key)) = state.target_keys.iter().find(|(known, _)| *known == id) else {
                        return Err(ScreenError::Failed(format!("the chosen capture target {id} is gone")));
                    };
                    (key.clone(), state.layout.clone())
                };
                Chosen::Display { id, key, layout }
            }
        };
        let generation = {
            let mut state = shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
            state.running = true;
            state.generation = state.generation.wrapping_add(1);
            state.paused = false;
            state.epoch = state.epoch.wrapping_add(1);
            state.frame = None;
            state.error = None;
            state.generation
        };
        if let Err(e) = std::thread::Builder::new().name("deckcraft-screen-capture".into()).spawn(move || {
            capture_loop(wake, options, chosen, shared, generation);
        }) {
            self.stop();
            return Err(ScreenError::Failed(format!("couldn't start the screen capture thread: {e}")));
        }
        Ok(())
    }

    fn frame(&mut self) -> Result<Option<ScreenFrame>, ScreenError> {
        let mut state = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        Ok(state.frame.take())
    }

    fn pause(&mut self) {
        if let Ok(mut state) = self.shared.lock() {
            state.pause();
        }
    }

    fn resume(&mut self) {
        if let Ok(mut state) = self.shared.lock() {
            state.resume();
        }
    }

    fn stop(&mut self) {
        if let Ok(mut state) = self.shared.lock() {
            state.running = false;
            state.generation = state.generation.wrapping_add(1);
            // Already-published frames stay readable after stop (ScreenIn::stop contract).
        }
    }
}

impl Shared {
    fn pause(&mut self) {
        self.paused = true;
        self.epoch = self.epoch.wrapping_add(1);
        // A picture already published before Pause is pre-pause content: the engine drains it
        // into its pending slot at the pause boundary. In-flight captures are invalidated by
        // the bumped epoch and will not publish after this point.
    }

    fn resume(&mut self) {
        self.paused = false;
        self.epoch = self.epoch.wrapping_add(1);
        self.frame = None;
    }

    fn accepts_capture(&self, generation: u64, epoch: u64) -> bool {
        self.running && self.generation == generation && !self.paused && self.epoch == epoch
    }
}

impl PlatformScreen {
    /// The targets the last capture listed, or a new capture when there are none or Refresh asked
    /// for one. The monitors are only known once a capture has run; the worker caches them.
    fn listed_targets(&mut self, refresh: bool) -> Result<Vec<CaptureTarget>, ScreenError> {
        let targets = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?.targets.clone();
        if refresh || targets.is_empty() {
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

    /// One capture, so the picker can list the monitors. The wait is bounded: the UI thread calls
    /// this, and a platform that waits on a permission prompt must not freeze the window.
    fn capture_once(&mut self) -> Result<(), ScreenError> {
        self.refuse_wayland()?;
        let handle = craft::platform::screen::capture(1.0, self.wake.clone());
        let Some(result) = wait_while(|| handle.try_take(), || true, CAPTURE_WAIT) else {
            let timeout = ScreenError::Failed("the screen capture did not answer".into());
            if let Ok(mut state) = self.shared.lock() {
                state.error = Some(timeout.clone());
            }
            return Err(timeout);
        };
        let (error, status) = classify(&result);
        let mut state = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
        state.status = status;
        state.error = error.clone();
        if error.is_none() {
            let state = &mut *state;
            match &result {
                Ok(craft::platform::screen::Capture::Images(images)) => {
                    state.targets = targets_for(images, &mut state.target_keys, &mut state.next_target_id);
                    state.layout = images.iter().map(DisplayKey::of).collect();
                }
                _ => {
                    state.targets = Vec::new();
                    state.layout.clear();
                }
            }
        } else {
            // A failed refresh must not leave the old list looking current beside a refusal.
            state.targets.clear();
            state.layout.clear();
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
fn capture_loop(wake: Wake, options: CaptureOptions, chosen: Chosen, shared: Arc<Mutex<Shared>>, generation: u64) {
    let running = || shared.lock().map(|s| s.running && s.generation == generation).unwrap_or(false);
    let interval = capture_interval(options.fps);
    let mut next_at = std::time::Instant::now();
    while running() {
        if !wait_until(next_at, &running) {
            return;
        }
        let epoch = match shared.lock() {
            Ok(state) if !state.running || state.generation != generation => return,
            Ok(state) if state.paused => {
                next_at = std::time::Instant::now() + interval.min(std::time::Duration::from_millis(10));
                continue;
            }
            Ok(state) => state.epoch,
            Err(_) => return,
        };
        next_at = std::time::Instant::now() + interval;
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
        let image = match pick_image(&images, &chosen) {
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
            if !state.accepts_capture(generation, epoch) {
                continue;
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
    #[test]
    fn a_paused_capture_epoch_drops_in_flight_frames() {
        use super::Shared;
        let mut state = Shared { running: true, generation: 7, epoch: 3, ..Default::default() };
        assert!(state.accepts_capture(7, 3), "a live capture is publishable");
        state.pause();
        assert!(!state.accepts_capture(7, 3), "a capture acquired before the pause is stale");
        state.resume();
        assert!(!state.accepts_capture(7, 3), "resuming does not revive a pre-pause capture");
        assert!(state.accepts_capture(7, state.epoch), "a capture started after resume is fresh");
    }

    #[test]
    fn the_capture_interval_follows_the_requested_frame_rate() {
        assert!((super::capture_interval(30).as_secs_f64() - 1.0 / 30.0).abs() < 1e-9);
        assert_eq!(super::capture_interval(0), super::capture_interval(1), "a zero rate is clamped to one frame a second");
        assert_eq!(super::capture_interval(1000), super::capture_interval(240), "the rate is capped at 240 fps");
    }
    use super::{CAPTURE_WAIT, Chosen, DisplayKey, classify, pick_image, targets_for, wait_while};

    fn display(name: &str, origin: [i32; 2], size: [u32; 2]) -> craft::platform::screen::ScreenImage {
        craft::platform::screen::ScreenImage { origin, size, scale: 1.0, rgba: std::sync::Arc::new(Vec::new()), icc_profile: None, name: name.into() }
    }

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
    /// quietly recording another, and a reordered capture list still finds the same display.
    #[test]
    fn a_chosen_display_keeps_its_identity_across_capture_order_changes() {
        let a = display("DP-1", [0, 0], [1920, 1080]);
        let b = display("HDMI-1", [1920, 0], [2560, 1440]);
        let chosen = Chosen::Display { id: 1, key: DisplayKey::of(&b), layout: vec![DisplayKey::of(&a), DisplayKey::of(&b)] };
        assert_eq!(pick_image(&[a.clone(), b.clone()], &chosen), Ok(1));
        // Primary changed: the platform now lists the other display first, but the chosen id and
        // identity still name the same monitor.
        let mut keys = Vec::new();
        let mut next = 0;
        let first: Vec<u64> = targets_for(&[a.clone(), b.clone()], &mut keys, &mut next).iter().map(|t| t.id).collect();
        let swapped: Vec<u64> = targets_for(&[b.clone(), a.clone()], &mut keys, &mut next).iter().map(|t| t.id).collect();
        assert_eq!(first, vec![0, 1]);
        assert_eq!(swapped, vec![1, 0], "each display keeps the id it was listed with");
        assert_eq!(pick_image(&[b.clone(), a.clone()], &chosen), Ok(0));
        // The layout guard runs before any key match: a changed capture set refuses the take
        // even when the chosen display's own identity is unchanged.
        let changed = pick_image(std::slice::from_ref(&a), &chosen).expect_err("the layout changed");
        assert!(changed.to_string().contains("no longer on the same display layout"), "{changed}");
        // A key that is gone from a matching layout still reports the missing display.
        let absent = Chosen::Display {
            id: 9,
            key: DisplayKey::of(&display("DP-3", [0, 0], [1280, 720])),
            layout: vec![DisplayKey::of(&a), DisplayKey::of(&b)],
        };
        let gone = pick_image(&[a.clone(), b.clone()], &absent).expect_err("the chosen display is gone");
        assert!(gone.to_string().contains("is gone"), "{gone}");
        assert_eq!(pick_image(std::slice::from_ref(&a), &Chosen::First), Ok(0), "a host that picks its own source records the first");
        assert!(pick_image(&[], &Chosen::First).is_err(), "no display at all");
        // Two identical monitors report the same nonempty name and size; their position keeps
        // them apart and never lets the first match stand in for the other.
        let left = display("DELL U2720Q", [0, 0], [3840, 2160]);
        let right = display("DELL U2720Q", [3840, 0], [3840, 2160]);
        let mut keys = Vec::new();
        let mut next = 0;
        let ids: Vec<u64> = targets_for(&[left.clone(), right.clone()], &mut keys, &mut next).iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![0, 1], "duplicate names get distinct ids");
        let chosen_right = Chosen::Display { id: ids[1], key: DisplayKey::of(&right), layout: vec![DisplayKey::of(&left), DisplayKey::of(&right)] };
        assert_eq!(pick_image(&[left.clone(), right.clone()], &chosen_right), Ok(1));
        // A matching layout with two identical entries reaches the ambiguity check.
        let ambiguous_layout =
            Chosen::Display { id: ids[1], key: DisplayKey::of(&right), layout: vec![DisplayKey::of(&right), DisplayKey::of(&right)] };
        let ambiguous = pick_image(&[right.clone(), right.clone()], &ambiguous_layout).expect_err("two identical entries are ambiguous");
        assert!(ambiguous.to_string().contains("more than one display"), "{ambiguous}");
        let only_right = Chosen::Display { id: ids[1], key: DisplayKey::of(&right), layout: vec![DisplayKey::of(&right)] };
        assert_eq!(pick_image(std::slice::from_ref(&right), &only_right), Ok(0));
        // A display whose resolution or position changed has a new identity key, so a refresh
        // lists it under a new id instead of leaving the picker on the old, now-unmatched id.
        let resized = display("DELL U2720Q", [3840, 0], [2560, 1440]);
        let refreshed: Vec<u64> = targets_for(&[left, resized], &mut keys, &mut next).iter().map(|t| t.id).collect();
        assert_eq!(refreshed, vec![0, 2], "the changed identity is rediscovered under a fresh id");
    }

    /// A main-display change renames and moves the monitors. A key that now matches a different
    /// equal-size display must not bind the take to the monitor the user did not choose.
    #[test]
    fn a_main_display_change_does_not_bind_a_take_to_another_monitor() {
        let left = display("Main Display", [0, 0], [3840, 2160]);
        let right = display("Display 2", [3840, 0], [3840, 2160]);
        let layout = vec![DisplayKey::of(&left), DisplayKey::of(&right)];
        let chosen = Chosen::Display { id: 0, key: DisplayKey::of(&left), layout };
        assert_eq!(pick_image(&[left.clone(), right.clone()], &chosen), Ok(0));
        // The other equal-resolution monitor becomes the main display: its key now matches the
        // old "Main Display" key at [0, 0], but the layout changed and must be refused.
        let swapped = [display("Main Display", [0, 0], [3840, 2160]), display("Display 2", [-3840, 0], [3840, 2160])];
        assert!(pick_image(&swapped, &chosen).is_err(), "the take must not bind to the new main display");
        // The same monitors re-listed in another capture order keep their identity.
        assert_eq!(pick_image(&[right, left], &chosen), Ok(1));
    }

    /// Wayland has no frame capture (the platform's portal call picks one colour); the device
    /// reports unavailable before invoking the platform capture.
    #[test]
    fn a_wayland_session_reports_unavailable_before_capturing() {
        use super::PlatformScreen;
        use craft::host::Wake;
        use deckcraft_screen::{CaptureOptions, CaptureStatus, ScreenError, ScreenIn};
        let mut screen = PlatformScreen::with_backend(Wake::new(|| {}), true);
        assert_eq!(screen.status(), CaptureStatus::Unsupported);
        assert!(matches!(screen.targets(), Err(ScreenError::Unavailable)));
        assert!(matches!(screen.refresh_targets(), Err(ScreenError::Unavailable)));
        assert!(!screen.request_permission(), "asking permission does not open the colour picker");
        assert!(matches!(screen.start(&CaptureOptions::default()), Err(ScreenError::Unavailable)));
    }
}
