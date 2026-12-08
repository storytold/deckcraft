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

/// What the capture worker and the UI share.
#[derive(Default)]
struct Shared {
    /// The worker is capturing.
    running: bool,
    /// The newest frame the worker produced.
    frame: Option<ScreenFrame>,
    /// The monitors the last capture saw, with the ids the picker uses.
    targets: Vec<CaptureTarget>,
    /// The capture failed; the UI shows this.
    error: Option<ScreenError>,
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
        // The native platforms capture; a capture that fails says why (no display, no
        // permission), so the device starts out ready.
        CaptureStatus::Ready
    }

    fn targets(&mut self) -> Result<Vec<CaptureTarget>, ScreenError> {
        // The monitors are only known once a capture has run; the worker caches them.
        let targets = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?.targets.clone();
        if targets.is_empty() {
            // Ask for one picture so the picker has the monitor list to show.
            self.capture_once();
            let targets = self.shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?.targets.clone();
            if targets.is_empty() {
                return Err(ScreenError::NoDevice);
            }
            return Ok(targets);
        }
        Ok(targets)
    }

    fn start(&mut self, options: &CaptureOptions) -> Result<(), ScreenError> {
        self.stop();
        let shared = self.shared.clone();
        let wake = self.wake.clone();
        let options = options.clone();
        {
            let mut state = shared.lock().map_err(|_| ScreenError::Failed("the capture state is poisoned".into()))?;
            state.running = true;
            state.frame = None;
            state.error = None;
        }
        std::thread::spawn(move || {
            capture_loop(wake, options, shared);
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
            state.frame = None;
        }
    }
}

impl PlatformScreen {
    /// One capture, so the picker can list the monitors.
    fn capture_once(&mut self) {
        let handle = craft::platform::screen::capture(1.0, self.wake.clone());
        let mut result = None;
        while result.is_none() {
            match handle.try_take() {
                Some(r) => result = Some(r),
                None => std::thread::sleep(std::time::Duration::from_millis(8)),
            }
        }
        match result {
            Some(Ok(craft::platform::screen::Capture::Images(images))) => {
                let targets = images
                    .iter()
                    .enumerate()
                    .map(|(i, image)| CaptureTarget {
                        id: i as u64,
                        kind: TargetKind::Display,
                        title: if image.name.is_empty() { format!("Display {}", i + 1) } else { image.name.clone() },
                        width: image.size[0],
                        height: image.size[1],
                    })
                    .collect();
                if let Ok(mut state) = self.shared.lock() {
                    state.targets = targets;
                }
            }
            Some(Ok(craft::platform::screen::Capture::Color(_))) => {
                if let Ok(mut state) = self.shared.lock() {
                    state.error = Some(ScreenError::Unavailable);
                }
            }
            Some(Err(craft::platform::screen::ScreenError::Denied)) => {
                if let Ok(mut state) = self.shared.lock() {
                    state.error = Some(ScreenError::PermissionDenied);
                }
            }
            Some(Err(craft::platform::screen::ScreenError::Unsupported)) => {
                if let Ok(mut state) = self.shared.lock() {
                    state.error = Some(ScreenError::Unavailable);
                }
            }
            Some(Err(craft::platform::screen::ScreenError::Cancelled)) => {}
            Some(Err(craft::platform::screen::ScreenError::Failed(message))) => {
                if let Ok(mut state) = self.shared.lock() {
                    state.error = Some(ScreenError::Failed(message));
                }
            }
            None => {}
        }
    }
}

/// The capture worker: one platform capture after another, until the recording stops.
fn capture_loop(wake: Wake, options: CaptureOptions, shared: Arc<Mutex<Shared>>) {
    while shared.lock().map(|s| s.running).unwrap_or(false) {
        let handle = craft::platform::screen::capture(1.0, wake.clone());
        let mut result = None;
        while result.is_none() {
            match handle.try_take() {
                Some(r) => result = Some(r),
                None => {
                    if !shared.lock().map(|s| s.running).unwrap_or(false) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
            }
        }
        let Some(Ok(craft::platform::screen::Capture::Images(images))) = result else {
            if let Ok(mut state) = shared.lock() {
                state.error = Some(ScreenError::Failed("the screen capture failed".into()));
                state.running = false;
            }
            return;
        };
        let Some(image) = images.get(options.target.unwrap_or(0) as usize).or_else(|| images.first()) else {
            continue;
        };
        let frame = match bgra(image, options.region) {
            Some(frame) => frame,
            None => continue,
        };
        if let Ok(mut state) = shared.lock() {
            if !state.running {
                return;
            }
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
