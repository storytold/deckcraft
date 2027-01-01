//! Windows/macOS/Linux camera capture over `cameras` (pinned `=0.3.2`).

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError, TrySendError};
use std::thread;
use std::time::Duration;

use deckcraft_media::camera::{
    CameraDesc, CameraError, CameraEvent, CameraFormat, CameraFrame, CameraId, CameraIn, CameraInfo, CameraPosition, CameraRequest, CameraSession,
    PixelFormat,
};

/// Two buffered frames: enough that a slow paint does not stall the worker, small enough that the
/// preview cannot accumulate latency. A full channel drops the newest frame and the next one gets
/// through after the UI drains.
const EVENT_CAPACITY: usize = 2;
/// How long a frame read waits before the worker checks its command channel.
const FRAME_WAIT: Duration = Duration::from_millis(100);
/// A terminal event (`Failed`) may arrive while the UI has both slots full; the worker retries a
/// bounded number of times so the reason is not lost, without stalling shutdown for long.
const TERMINAL_TRIES: usize = 20;
const TERMINAL_WAIT: Duration = Duration::from_millis(50);
/// How long a stream may deliver no frame before the worker ends it. `cameras` reports neither an
/// unplugged device nor a closed stream as an error, so the preview would otherwise stay frozen.
const FRAME_STALL: Duration = Duration::from_secs(5);
/// How long a new stream waits for the previous camera to close before reporting a failure instead
/// of opening the device again: a stalled backend can block its drop indefinitely.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

/// Told to the worker thread. `Start` always replaces any running camera first.
enum Command {
    Start(CameraRequest, SyncSender<CameraEvent>),
    Stop,
    Quit,
}

/// Camera capture through the platform API. Create it without a device; it does nothing until
/// [`CameraIn::start`].
#[derive(Default)]
pub struct SystemCamera {
    commands: Option<Sender<Command>>,
}

impl SystemCamera {
    /// The worker's command sender, spawning the worker on first use.
    fn ensure_worker(&mut self) -> Result<Sender<Command>, CameraError> {
        if let Some(commands) = &self.commands {
            return Ok(commands.clone());
        }
        let (commands, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("deckcraft-camera".into())
            .spawn(move || run(receiver))
            .map_err(|error| CameraError::Backend(error.to_string()))?;
        self.commands = Some(commands.clone());
        Ok(commands)
    }

    /// [`start`], but the replacement worker runs `serve` instead of the platform loop: tests
    /// drain commands without touching a camera (on desktop, opening one during `cargo test`
    /// could trip the macOS permission sheet).
    #[cfg(test)]
    fn start_with(&mut self, request: &CameraRequest, serve: fn(Receiver<Command>)) -> Result<CameraSession, CameraError> {
        let commands = self.ensure_worker()?;
        match send_start(&commands, request) {
            Ok(session) => Ok(session),
            Err(()) => {
                self.commands = None;
                let (commands, receiver) = mpsc::channel();
                serve(receiver);
                self.commands = Some(commands.clone());
                send_start(&commands, request).map_err(|_| CameraError::Backend("the camera worker stopped".into()))
            }
        }
    }
}

/// Hand one `Start` to the worker and take the session's event channel. Fails only when the
/// worker thread has exited; the caller decides whether to respawn it.
fn send_start(commands: &Sender<Command>, request: &CameraRequest) -> Result<CameraSession, ()> {
    let (events, receiver) = mpsc::sync_channel(EVENT_CAPACITY);
    commands.send(Command::Start(request.clone(), events)).map_err(|_| ())?;
    Ok(CameraSession { started_at: web_time::Instant::now(), events: receiver })
}

impl CameraIn for SystemCamera {
    fn start(&mut self, request: &CameraRequest) -> Result<CameraSession, CameraError> {
        let commands = self.ensure_worker()?;
        // A failed send means the worker thread has exited (a panic in the capture backend):
        // drop the dead sender so the retry spawns a new worker instead of failing every later
        // `start` until DeckCraft restarts.
        match send_start(&commands, request) {
            Ok(session) => Ok(session),
            Err(()) => {
                self.commands = None;
                let commands = self.ensure_worker()?;
                send_start(&commands, request).map_err(|_| CameraError::Backend("the camera worker stopped".into()))
            }
        }
    }

    fn stop(&mut self) {
        if let Some(commands) = &self.commands {
            // Cooperatively; the worker drops the device when its current read returns.
            let _ = commands.send(Command::Stop);
        }
    }

    fn devices(&mut self) -> Receiver<Result<Vec<CameraDesc>, CameraError>> {
        probe_async(list_devices)
    }

    fn formats(&mut self, device: Option<&CameraId>) -> Receiver<Result<Vec<CameraFormat>, CameraError>> {
        let device = device.cloned();
        probe_async(move || list_formats(device.as_deref()))
    }
}

impl Drop for SystemCamera {
    fn drop(&mut self) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Quit);
        }
        // Deliberately not joined: the worker may be inside enumeration waiting on the macOS
        // permission sheet. The process is ending; the OS closes the handle.
    }
}

/// Run `work` on a short-lived thread so a probe never blocks the UI. A thread that cannot start
/// answers with the reason instead of leaving the receiver to wait for a result that never comes.
fn probe_async<T, F>(work: F) -> Receiver<Result<T, CameraError>>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CameraError> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let spawned = thread::Builder::new().name("deckcraft-camera-probe".into()).spawn({
        let tx = tx.clone();
        move || {
            let _ = tx.send(work());
        }
    });
    if spawned.is_err() {
        let _ = tx.send(Err(CameraError::Backend("the camera probe thread could not start".into())));
    }
    rx
}

fn list_devices() -> Result<Vec<CameraDesc>, CameraError> {
    cameras::devices().map(|devices| devices.iter().map(desc).collect()).map_err(map_error)
}

fn list_formats(device: Option<&str>) -> Result<Vec<CameraFormat>, CameraError> {
    let devices = cameras::devices().map_err(map_error)?;
    let device = pick_device(&devices, device).ok_or(CameraError::NoDevice)?;
    let capabilities = cameras::probe(device).map_err(map_error)?;
    Ok(capabilities.formats.iter().map(camera_format).collect())
}

/// One open stream and its event channel.
struct Running {
    camera: cameras::Camera,
    events: SyncSender<CameraEvent>,
    device: CameraDesc,
    fps: f32,
    seq: u64,
    /// When the last accepted frame arrived (or the stream opened); a stalled stream ends the
    /// session. Malformed frames that `deliver` rejects do not refresh it.
    last_frame: web_time::Instant,
    /// Whether `Opened` has been sent (it waits for the first frame, whose size is authoritative on
    /// macOS even when `Camera::config` echoes the request).
    opened: bool,
}

fn run(commands: Receiver<Command>) {
    let mut running: Option<Running> = None;
    // Cameras being dropped on helper threads: a stalled backend joins its capture thread in
    // `Drop`, so releasing on the command worker could stop it handling later commands.
    let mut releases: Vec<Receiver<()>> = Vec::new();
    loop {
        if let Some(current) = running.as_mut() {
            match cameras::next_frame(&current.camera, FRAME_WAIT) {
                Ok(frame) => {
                    let now = web_time::Instant::now();
                    let accepted = match deliver(current, frame) {
                        Delivery::Accepted => true,
                        Delivery::Rejected => false,
                        Delivery::Closed => {
                            if let Some(old) = running.take() {
                                releases.push(release_off_thread(old.camera));
                            }
                            continue;
                        }
                    };
                    if frame_arrival(&mut current.last_frame, accepted, now) {
                        send_terminal(&current.events, CameraEvent::Failed(CameraError::Lost));
                        if let Some(old) = running.take() {
                            releases.push(release_off_thread(old.camera));
                        }
                    }
                }
                Err(cameras::Error::Timeout) => {
                    // A stream that opens but never delivers a frame (`Starting`), or stops
                    // delivering after one (`Live`), gets a bounded lifetime and a terminal
                    // reason the UI acts on. A stream that keeps sending only malformed frames
                    // is stalled too: rejected arrivals do not reset the deadline.
                    if frame_arrival(&mut current.last_frame, false, web_time::Instant::now()) {
                        send_terminal(&current.events, CameraEvent::Failed(CameraError::Lost));
                        if let Some(old) = running.take() {
                            releases.push(release_off_thread(old.camera));
                        }
                    }
                }
                Err(error) => {
                    send_terminal(&current.events, CameraEvent::Failed(map_error(error)));
                    if let Some(old) = running.take() {
                        releases.push(release_off_thread(old.camera));
                    }
                }
            }
        }
        // Polled after every frame, not only after a timeout: a stream that never stalls would
        // otherwise keep `Stop` and `Quit` waiting for a timeout that does not come.
        let Some(command) = next_command(&commands, running.is_some()) else { continue };
        match command {
            Command::Start(request, events) => {
                // Drop the old camera before opening the new one: a device cannot be opened twice.
                if let Some(old) = running.take() {
                    releases.push(release_off_thread(old.camera));
                }
                // A healthy release finishes quickly; a stalled one gets a bounded wait, after
                // which the new session reports the failure instead of opening over the old one.
                if !wait_releases(&mut releases, RELEASE_WAIT) {
                    send_terminal(&events, CameraEvent::Failed(CameraError::Backend("the previous camera did not close in time".into())));
                    continue;
                }
                running = open(&request, events);
            }
            Command::Stop => {
                if let Some(old) = running.take() {
                    releases.push(release_off_thread(old.camera));
                }
            }
            Command::Quit => {
                if let Some(old) = running.take() {
                    let _ = release_off_thread(old.camera);
                }
                return;
            }
        }
    }
}

/// Drop a camera on its own thread and signal when the drop finished. A camera whose backend
/// blocks in `Drop` therefore never blocks the command worker; `Stop` and `Quit` do not wait.
fn release_off_thread<T: Send + 'static>(value: T) -> Receiver<()> {
    let (done, finished) = mpsc::channel();
    let spawned = thread::Builder::new().name("deckcraft-camera-release".into()).spawn(move || {
        drop(value);
        let _ = done.send(());
    });
    // A failed spawn drops the closure (and the value) here; the closed channel counts as done.
    let _ = spawned;
    finished
}

/// Wait up to `limit` for every pending release. A timeout keeps the unfinished waits for a later
/// `Start` and returns false, so the caller reports a failure instead of racing the old camera.
fn wait_releases(pending: &mut Vec<Receiver<()>>, limit: Duration) -> bool {
    let deadline = web_time::Instant::now() + limit;
    while let Some(release) = pending.pop() {
        let remaining = deadline.saturating_duration_since(web_time::Instant::now());
        match release.recv_timeout(remaining) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => {
                pending.push(release);
                return false;
            }
        }
    }
    true
}

/// The next command: blocking while no camera runs (the worker is idle), non-blocking while one
/// delivers frames. A gone host ends the worker like `Quit`, in both branches: an idle worker
/// whose sender was dropped would otherwise spin on a `recv` that never blocks again.
fn next_command(commands: &Receiver<Command>, running: bool) -> Option<Command> {
    match running {
        true => match commands.try_recv() {
            Ok(command) => Some(command),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Command::Quit),
        },
        false => match commands.recv() {
            Ok(command) => Some(command),
            Err(_) => Some(Command::Quit),
        },
    }
}

/// The reported stream rate: the request clamped to the format's range, or the request itself
/// when the device-reported bounds are malformed (inverted, non-finite) and `clamp` would panic.
#[cfg(test)]
fn clamp_fps(wanted: f64, min: f64, max: f64) -> f64 {
    if min.is_finite() && max.is_finite() && min <= max { wanted.clamp(min, max) } else { wanted }
}

fn open(request: &CameraRequest, events: SyncSender<CameraEvent>) -> Option<Running> {
    let devices = match cameras::devices() {
        Ok(devices) => devices,
        Err(error) => {
            send_terminal(&events, CameraEvent::Failed(map_error(error)));
            return None;
        }
    };
    let Some(device) = pick_device(&devices, request.device.as_deref()) else {
        send_terminal(&events, CameraEvent::Failed(CameraError::NoDevice));
        return None;
    };

    let capabilities = match cameras::probe(device) {
        Ok(capabilities) => capabilities,
        Err(error) => {
            send_terminal(&events, CameraEvent::Failed(map_error(error)));
            return None;
        }
    };
    let wanted = stream_config(request);
    // The closest format the device really has; no format list at all leaves the request as is and
    // lets the backend report `FormatNotSupported`.
    let config = match cameras::best_format(&capabilities, &wanted) {
        Some(found) => cameras::StreamConfig { resolution: found.resolution, framerate: wanted.framerate, pixel_format: found.pixel_format },
        None => wanted,
    };
    let camera = match cameras::open(device, config) {
        Ok(camera) => camera,
        Err(error) => {
            send_terminal(&events, CameraEvent::Failed(map_error(error)));
            return None;
        }
    };
    // `cameras::open` returns the requested config on macOS and the applied one elsewhere; the
    // status text labels this value as the requested rate, which is true on every backend.
    let fps = camera.config.framerate as f32;
    Some(Running { camera, events, device: desc(device), fps, seq: 0, last_frame: web_time::Instant::now(), opened: false })
}

/// The largest frame this preview accepts, in bytes (`4 * width * height`): a device report is not
/// trusted to be small, and the conversion allocates from it.
const MAX_FRAME_BYTES: usize = 256 << 20;

/// The pixel count of a device-reported frame, or `None` when its width and height cannot make a
/// picture: zero, or larger than [`MAX_FRAME_BYTES`]. Checked before the conversion allocates.
/// JPEG dimensions from the SOF marker, before a decoder allocates the picture.
fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        if marker == 0xD8 || marker == 0xD9 {
            i += 2;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]));
        if len < 2 {
            return None;
        }
        // SOF0..SOF3 and SOF5..SOF7 carry the frame size; DHT/JPG/DAC do not.
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            let h = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            let w = u32::from(u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]));
            return Some((w, h));
        }
        i = i.saturating_add(2 + len);
    }
    None
}

fn frame_pixels(width: u32, height: u32) -> Option<usize> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    let bytes = pixels.checked_mul(4)?;
    (bytes > 0 && bytes <= MAX_FRAME_BYTES).then_some(pixels)
}

/// What a frame's planes must hold for `format`: the bytes the pinned `cameras::to_rgba8` converter
/// reads from the raw planes, or `LengthSafe` for a format whose converter checks its own input.
enum PlaneNeed {
    /// The converter reads `primary` bytes of the first plane and `secondary` of the second.
    Raw { primary: usize, secondary: usize },
    /// The converter is length-safe: the plane sizes are not checked here.
    LengthSafe,
}

/// The plane spans the pinned `cameras::to_rgba8` converter reads for `format` at `width`×`height`
/// with `stride`. Only YUYV and NV12 index raw planes directly; the other formats' converters are
/// length-safe and their result length is checked afterwards. `None` when the stride cannot
/// describe a full row, the frame has no size, or the span arithmetic overflows: such a frame
/// never fits, whatever the plane lengths are.
fn required_planes(format: cameras::PixelFormat, width: usize, height: usize, stride: usize) -> Option<PlaneNeed> {
    if width == 0 || height == 0 {
        return None;
    }
    match format {
        cameras::PixelFormat::Yuyv => {
            let row = width.checked_mul(2)?;
            let effective = if stride == 0 { row } else { stride };
            if effective < row {
                return None;
            }
            let primary = (height - 1).checked_mul(effective)?.checked_add(row)?;
            Some(PlaneNeed::Raw { primary, secondary: 0 })
        }
        cameras::PixelFormat::Nv12 => {
            let y_stride = if stride == 0 { width } else { stride };
            if y_stride < width {
                return None;
            }
            let y = (height - 1).checked_mul(y_stride)?.checked_add(width)?;
            // The chroma plane holds `ceil(height/2)` rows of `ceil(width/2)` samples, two bytes each.
            let uv_rows = height.div_ceil(2);
            let uv_row_bytes = width.div_ceil(2).checked_mul(2)?;
            let uv = uv_rows.checked_sub(1)?.checked_mul(y_stride)?.checked_add(uv_row_bytes)?;
            Some(PlaneNeed::Raw { primary: y, secondary: uv })
        }
        // The pinned converter ignores stride for these two formats, so the rows are repacked
        // here: the plane must hold every padded row it will read.
        cameras::PixelFormat::Rgba8 | cameras::PixelFormat::Rgb8 => {
            let bpp = if format == cameras::PixelFormat::Rgba8 { 4 } else { 3 };
            let row = width.checked_mul(bpp)?;
            let effective = if stride == 0 { row } else { stride };
            if effective < row {
                return None;
            }
            let primary = (height - 1).checked_mul(effective)?.checked_add(row)?;
            Some(PlaneNeed::Raw { primary, secondary: 0 })
        }
        _ => Some(PlaneNeed::LengthSafe),
    }
}

/// Whether the frame has every byte the converter will read for a raw-plane format.
fn planes_fit(format: cameras::PixelFormat, width: usize, height: usize, stride: usize, primary: usize, secondary: usize) -> bool {
    match required_planes(format, width, height, stride) {
        Some(PlaneNeed::Raw { primary: need_primary, secondary: need_secondary }) => primary >= need_primary && secondary >= need_secondary,
        Some(PlaneNeed::LengthSafe) => true,
        // A stride narrower than a row, or a frame without a size, is malformed: the converter
        // would read outside the plane, so the frame never fits.
        None => false,
    }
}

/// What one read from the camera did to the running session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delivery {
    /// A valid frame was converted and queued.
    Accepted,
    /// The frame was malformed or undecodable and skipped; the stream keeps going.
    Rejected,
    /// The UI dropped the session.
    Closed,
}

/// Record a frame arrival (or a timeout) against the stall deadline. Only an accepted frame
/// refreshes the deadline; returns whether the stream has now stalled.
fn frame_arrival(last_frame: &mut web_time::Instant, accepted: bool, now: web_time::Instant) -> bool {
    if accepted {
        *last_frame = now;
        false
    } else {
        now.saturating_duration_since(*last_frame) >= FRAME_STALL
    }
}

/// Convert a frame to tightly packed RGBA8. The pinned `cameras::to_rgba8` ignores `stride` for
/// RGB8 and RGBA8 (it copies the whole plane), so those two formats repack their rows here.
fn convert_to_rgba8(frame: &cameras::Frame) -> Option<Vec<u8>> {
    match frame.pixel_format {
        cameras::PixelFormat::Rgba8 => packed_rows(&frame.plane_primary, frame.width as usize, frame.height as usize, frame.stride as usize, 4),
        cameras::PixelFormat::Rgb8 => {
            let rgb = packed_rows(&frame.plane_primary, frame.width as usize, frame.height as usize, frame.stride as usize, 3)?;
            let mut out = Vec::with_capacity((rgb.len() / 3) * 4);
            for pixel in rgb.as_chunks::<3>().0 {
                out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            Some(out)
        }
        _ => cameras::to_rgba8(frame).ok(),
    }
}

/// Copy the rows of a `bpp`-byte-per-pixel plane without their stride padding.
fn packed_rows(plane: &[u8], width: usize, height: usize, stride: usize, bpp: usize) -> Option<Vec<u8>> {
    let row = width.checked_mul(bpp)?;
    let stride = if stride == 0 { row } else { stride };
    let need = (height - 1).checked_mul(stride)?.checked_add(row)?;
    if stride < row || plane.len() < need {
        return None;
    }
    if stride == row {
        return Some(plane[..row * height].to_vec());
    }
    let mut out = Vec::with_capacity(row * height);
    for y in 0..height {
        let start = y * stride;
        out.extend_from_slice(&plane[start..start + row]);
    }
    Some(out)
}

/// Convert and forward one frame.
fn deliver(running: &mut Running, frame: cameras::Frame) -> Delivery {
    let (width, height) = (frame.width, frame.height);
    let source_format = pixel_format(frame.pixel_format);
    let source_t = (!frame.timestamp.is_zero()).then_some(frame.timestamp);
    // The device's own numbers: validate them before the conversion allocates a picture from them.
    if frame.pixel_format == cameras::PixelFormat::Mjpeg
        && let Some((jw, jh)) = jpeg_dimensions(&frame.plane_primary)
        && frame_pixels(jw, jh).is_none()
    {
        return Delivery::Rejected;
    }
    let Some(pixels) = frame_pixels(width, height) else { return Delivery::Rejected };
    // Short raw planes would panic inside the converter (YUYV slices rows, NV12 indexes the
    // chroma plane): skip a malformed frame instead of ending the worker without a reason.
    if !planes_fit(frame.pixel_format, width as usize, height as usize, frame.stride as usize, frame.plane_primary.len(), frame.plane_secondary.len())
    {
        return Delivery::Rejected;
    }
    // A corrupt compressed frame (MJPEG recovery) is skipped; the stream keeps going.
    let Some(rgba) = convert_to_rgba8(&frame) else { return Delivery::Rejected };
    if rgba.len() != pixels * 4 {
        return Delivery::Rejected;
    }
    if !running.opened {
        running.opened = true;
        let info = CameraInfo { device: running.device.clone(), width, height, fps: running.fps, source_format };
        if !send(&running.events, CameraEvent::Opened(info)) {
            return Delivery::Closed;
        }
    }
    let event = CameraEvent::Frame(CameraFrame {
        seq: running.seq,
        at: web_time::Instant::now(),
        source_t,
        width,
        height,
        rgba: Arc::from(rgba.into_boxed_slice()),
    });
    running.seq = running.seq.wrapping_add(1);
    if send(&running.events, event) { Delivery::Accepted } else { Delivery::Closed }
}

/// Send unless the UI is gone. A disconnected receiver means the session was abandoned.
fn send(events: &SyncSender<CameraEvent>, event: CameraEvent) -> bool {
    match events.try_send(event) {
        Ok(()) => true,
        Err(TrySendError::Disconnected(_)) => false,
        // Frames are replaceable in meaning but not in transport: block the capture worker until
        // the UI drains rather than silently discarding the newest frame. Dropping the session
        // unblocks with `Disconnected`.
        Err(TrySendError::Full(event)) => events.send(event).is_ok(),
    }
}

/// Deliver the last event of a session. The channel holds two events, so a `Failed` sent into a
/// full one would be dropped and the UI would only see `Disconnected` (reported as a plain "off").
/// Retry briefly while it is full; give up when the receiver is gone.
fn send_terminal(events: &SyncSender<CameraEvent>, mut event: CameraEvent) {
    for _ in 0..TERMINAL_TRIES {
        match events.try_send(event) {
            Err(TrySendError::Full(back)) => {
                event = back;
                thread::sleep(TERMINAL_WAIT);
            }
            _ => return,
        }
    }
    // The UI may still be paused: keep the terminal event on a helper thread until it drains,
    // rather than dropping the only failure reason with the worker.
    let tx = events.clone();
    thread::spawn(move || {
        let _ = tx.send(event);
    });
}

fn stream_config(request: &CameraRequest) -> cameras::StreamConfig {
    let format = request.format_or_default();
    cameras::StreamConfig {
        resolution: cameras::Resolution { width: format.width.max(1), height: format.height.max(1) },
        framerate: if format.fps.is_finite() { format.fps.clamp(1.0, 240.0).round() as u32 } else { 30 },
        pixel_format: cameras_pixel(format.pixel_format),
    }
}

fn cameras_pixel(format: PixelFormat) -> cameras::PixelFormat {
    match format {
        PixelFormat::Bgra8 => cameras::PixelFormat::Bgra8,
        PixelFormat::Rgba8 => cameras::PixelFormat::Rgba8,
        PixelFormat::Rgb8 => cameras::PixelFormat::Rgb8,
        PixelFormat::Yuyv => cameras::PixelFormat::Yuyv,
        PixelFormat::Nv12 => cameras::PixelFormat::Nv12,
        PixelFormat::Mjpeg => cameras::PixelFormat::Mjpeg,
    }
}

fn pick_device<'a>(devices: &'a [cameras::Device], wanted: Option<&str>) -> Option<&'a cameras::Device> {
    match wanted {
        Some(id) => devices.iter().find(|device| device.id.0.as_str() == id),
        None => devices.first(),
    }
}

fn desc(device: &cameras::Device) -> CameraDesc {
    CameraDesc {
        id: device.id.0.clone(),
        name: device.name.clone(),
        position: match device.position {
            cameras::Position::Front => CameraPosition::Front,
            cameras::Position::Back => CameraPosition::Back,
            cameras::Position::External => CameraPosition::External,
            _ => CameraPosition::Unknown,
        },
    }
}

fn camera_format(found: &cameras::FormatDescriptor) -> CameraFormat {
    CameraFormat {
        width: found.resolution.width,
        height: found.resolution.height,
        fps: found.framerate_range.max as f32,
        pixel_format: pixel_format(found.pixel_format),
    }
}

fn pixel_format(format: cameras::PixelFormat) -> PixelFormat {
    match format {
        cameras::PixelFormat::Bgra8 => PixelFormat::Bgra8,
        cameras::PixelFormat::Rgba8 => PixelFormat::Rgba8,
        cameras::PixelFormat::Rgb8 => PixelFormat::Rgb8,
        cameras::PixelFormat::Yuyv => PixelFormat::Yuyv,
        cameras::PixelFormat::Nv12 => PixelFormat::Nv12,
        cameras::PixelFormat::Mjpeg => PixelFormat::Mjpeg,
        _ => PixelFormat::Rgba8,
    }
}

fn map_error(error: cameras::Error) -> CameraError {
    match error {
        cameras::Error::PermissionDenied => CameraError::PermissionDenied,
        cameras::Error::DeviceNotFound(_) => CameraError::NoDevice,
        cameras::Error::DeviceInUse => CameraError::InUse,
        cameras::Error::FormatNotSupported => CameraError::UnsupportedFormat,
        cameras::Error::StreamEnded => CameraError::Lost,
        cameras::Error::BackendNotImplemented { .. } | cameras::Error::Unsupported { .. } => CameraError::Unsupported,
        // Windows Media Foundation reports the privacy-toggle denial as E_ACCESSDENIED; `cameras`
        // wraps it as `Backend`, so map it here, in one place.
        cameras::Error::Backend { ref message, .. }
            if message.contains("0x80070005") || message.to_ascii_lowercase().contains("access is denied") =>
        {
            CameraError::PermissionDenied
        }
        cameras::Error::Timeout => CameraError::Backend("timed out waiting for a frame".into()),
        other => CameraError::Backend(other.to_string()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_failure_survives_a_full_channel() {
        let (tx, rx) = mpsc::sync_channel(EVENT_CAPACITY);
        assert!(tx.try_send(CameraEvent::Closed).is_ok());
        assert!(tx.try_send(CameraEvent::Closed).is_ok());
        let worker = thread::spawn(move || send_terminal(&tx, CameraEvent::Failed(CameraError::Lost)));
        // The UI drains the channel on a later pass, as it does while painting.
        thread::sleep(Duration::from_millis(120));
        assert!(matches!(rx.recv(), Ok(CameraEvent::Closed)));
        assert!(matches!(rx.recv(), Ok(CameraEvent::Closed)));
        assert!(matches!(rx.recv(), Ok(CameraEvent::Failed(CameraError::Lost))), "the reason reached the UI");
        worker.join().expect("worker thread");
    }

    #[test]
    fn a_terminal_failure_does_not_linger_over_a_gone_ui() {
        let (tx, rx) = mpsc::sync_channel(EVENT_CAPACITY);
        drop(rx);
        let start = std::time::Instant::now();
        send_terminal(&tx, CameraEvent::Failed(CameraError::Lost));
        assert!(start.elapsed() < TERMINAL_WAIT, "gives up as soon as the receiver is gone");
    }

    #[test]
    fn a_device_reported_frame_size_is_checked_before_the_conversion_allocates() {
        assert_eq!(frame_pixels(640, 480), Some(640 * 480));
        assert_eq!(frame_pixels(8192, 8192), Some(8192 * 8192), "exactly the largest frame accepted");
        assert_eq!(frame_pixels(0, 480), None);
        assert_eq!(frame_pixels(640, 0), None);
        assert_eq!(frame_pixels(8192, 8193), None, "over the bound");
        assert_eq!(frame_pixels(u32::MAX, u32::MAX), None, "no overflow");
    }

    #[test]
    fn malformed_raw_planes_are_rejected_before_the_converter_reads_them() {
        // YUYV rows are `width*2` bytes; the last row starts at `(height-1)*stride`.
        assert!(planes_fit(cameras::PixelFormat::Yuyv, 2, 2, 0, 8, 0), "minimum tight YUYV buffer");
        assert!(!planes_fit(cameras::PixelFormat::Yuyv, 2, 2, 0, 7, 0), "one byte short YUYV");
        assert!(planes_fit(cameras::PixelFormat::Yuyv, 2, 2, 6, 10, 0), "padded stride needs the padded last row");
        assert!(!planes_fit(cameras::PixelFormat::Yuyv, 2, 2, 6, 9, 0));
        assert!(!planes_fit(cameras::PixelFormat::Yuyv, 2, 2, 3, 10, 0), "stride narrower than a row");
        // NV12: luma is `height` rows of `stride` bytes; chroma is `height/2` rows plus a 2-byte pair.
        assert!(planes_fit(cameras::PixelFormat::Nv12, 4, 4, 0, 16, 8), "minimum tight NV12 planes");
        assert!(!planes_fit(cameras::PixelFormat::Nv12, 4, 4, 0, 15, 8), "truncated NV12 luma");
        assert!(!planes_fit(cameras::PixelFormat::Nv12, 4, 4, 0, 16, 7), "missing NV12 chroma bytes");
        assert!(planes_fit(cameras::PixelFormat::Nv12, 3, 3, 0, 9, 7), "odd dimensions read one chroma pair past the row");
        assert!(!planes_fit(cameras::PixelFormat::Nv12, 3, 3, 0, 9, 6), "odd dimensions need the trailing pair");
        assert!(planes_fit(cameras::PixelFormat::Nv12, 4, 4, 6, 22, 10), "padded NV12 stride");
        assert!(!planes_fit(cameras::PixelFormat::Nv12, 4, 4, 6, 21, 10));
        assert!(!planes_fit(cameras::PixelFormat::Nv12, 4, 4, 3, 22, 10), "NV12 stride narrower than a row");
        // Formats whose converter is length-safe are left to it and to the result-length check.
        assert!(planes_fit(cameras::PixelFormat::Bgra8, 4, 4, 0, 0, 0));
        assert!(planes_fit(cameras::PixelFormat::Mjpeg, 4, 4, 0, 0, 0));
        // RGB8/RGBA8 rows are repacked for the stride the converter ignores.
        assert!(planes_fit(cameras::PixelFormat::Rgba8, 2, 2, 0, 16, 0), "tight RGBA8");
        assert!(planes_fit(cameras::PixelFormat::Rgba8, 2, 2, 12, 20, 0), "padded RGBA8 reads the last padded row");
        assert!(!planes_fit(cameras::PixelFormat::Rgba8, 2, 2, 12, 19, 0), "short padded RGBA8");
        assert!(!planes_fit(cameras::PixelFormat::Rgba8, 2, 2, 4, 16, 0), "RGBA8 stride narrower than a row");
        assert!(planes_fit(cameras::PixelFormat::Rgb8, 2, 2, 8, 14, 0), "padded RGB8 reads the last padded row");
        assert!(!planes_fit(cameras::PixelFormat::Rgb8, 2, 2, 8, 13, 0), "short padded RGB8");
    }

    #[test]
    fn padded_and_tight_rgb_and_rgba_rows_convert_to_the_same_packed_rgba() {
        // 2x2 RGBA8, row 8 bytes padded to stride 12.
        let padded = [1u8, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0, 9, 10, 11, 12, 13, 14, 15, 16, 0, 0, 0, 0];
        assert_eq!(packed_rows(&padded, 2, 2, 12, 4).as_deref(), Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16].as_slice()));
        assert_eq!(
            packed_rows(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16], 2, 2, 0, 4).as_deref(),
            Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16].as_slice())
        );
        assert_eq!(packed_rows(&padded, 2, 2, 4, 3), None, "stride narrower than a 3-byte row");
        // 2x2 RGB8, row 6 bytes padded to stride 8.
        let rgb = [1u8, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0];
        assert_eq!(packed_rows(&rgb, 2, 2, 8, 3).as_deref(), Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].as_slice()));
        assert_eq!(
            packed_rows(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], 2, 2, 0, 3).as_deref(),
            Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].as_slice())
        );
        assert_eq!(packed_rows(&rgb[..13], 2, 2, 8, 3), None, "missing the padded last row");
    }

    #[test]
    fn a_release_runs_off_the_command_thread_and_wakes_its_waiter() {
        struct Signal(Option<Sender<thread::ThreadId>>);
        impl Drop for Signal {
            fn drop(&mut self) {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(thread::current().id());
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        let mut pending = vec![release_off_thread(Signal(Some(tx)))];
        let dropped_on = rx.recv_timeout(Duration::from_secs(2)).expect("the release thread drops the value");
        assert_ne!(dropped_on, thread::current().id(), "the camera is dropped off the command thread");
        assert!(wait_releases(&mut pending, Duration::from_secs(1)), "a finished release waits out immediately");
    }

    #[test]
    fn a_stalled_release_times_out_and_stays_pending() {
        let (tx, rx) = mpsc::channel::<()>();
        let mut pending = vec![rx];
        let start = std::time::Instant::now();
        assert!(!wait_releases(&mut pending, Duration::from_millis(30)), "an unfinished release is reported");
        assert!(start.elapsed() < Duration::from_secs(1), "the wait is bounded");
        assert_eq!(pending.len(), 1, "the unfinished release stays pending for a later start");
        tx.send(()).expect("finish the release");
        assert!(wait_releases(&mut pending, Duration::from_secs(1)), "the finished release no longer blocks");
        assert!(pending.is_empty());
    }

    #[test]
    fn a_malformed_framerate_range_falls_back_to_the_request() {
        assert_eq!(clamp_fps(30.0, 15.0, 60.0), 30.0);
        assert_eq!(clamp_fps(120.0, 15.0, 60.0), 60.0, "clamped to the range");
        assert_eq!(clamp_fps(5.0, 15.0, 60.0), 15.0, "clamped to the range");
        assert_eq!(clamp_fps(30.0, 60.0, 15.0), 30.0, "inverted bounds: no panic, the request");
        assert_eq!(clamp_fps(30.0, f64::NAN, 60.0), 30.0, "non-finite bounds: the request");
        assert_eq!(clamp_fps(30.0, 15.0, f64::INFINITY), 30.0, "non-finite bounds: the request");
    }

    #[test]
    fn rejected_frames_do_not_refresh_the_stall_deadline() {
        let start = web_time::Instant::now();
        let mut last = start;
        assert!(!frame_arrival(&mut last, false, start + Duration::from_secs(4)), "still inside the stall window");
        assert!(!frame_arrival(&mut last, true, start + Duration::from_secs(4)), "an accepted frame refreshes the deadline");
        assert_eq!(last, start + Duration::from_secs(4));
        assert!(!frame_arrival(&mut last, false, start + Duration::from_secs(8)), "a rejected arrival keeps the accepted deadline");
        assert!(!frame_arrival(&mut last, true, start + Duration::from_secs(8)), "a valid frame before the deadline recovers the stream");
        assert!(frame_arrival(&mut last, false, start + Duration::from_secs(14)), "five seconds with only rejected frames or timeouts is a stall");
    }

    #[test]
    fn commands_are_polled_without_waiting_while_a_camera_delivers_frames() {
        let (tx, rx) = mpsc::channel();
        assert!(next_command(&rx, true).is_none(), "nothing queued: the worker keeps reading frames");
        tx.send(Command::Stop).expect("send");
        assert!(matches!(next_command(&rx, true), Some(Command::Stop)), "Stop is taken on the next frame");
        drop(tx);
        assert!(matches!(next_command(&rx, true), Some(Command::Quit)), "a gone host ends the worker");
        let (tx, rx) = mpsc::channel();
        drop(tx);
        assert!(matches!(next_command(&rx, false), Some(Command::Quit)), "an idle worker ends too, instead of spinning");
    }

    #[test]
    fn a_dead_worker_is_replaced_without_touching_a_camera() {
        // The failed send is reported without starting the platform camera: the retry path only
        // respawns the worker, whose `run` loop blocks on commands until a `Start` arrives.
        let (dead, receiver) = mpsc::channel::<Command>();
        drop(receiver);
        assert!(send_start(&dead, &CameraRequest::default()).is_err(), "a dead worker reports its send failure");
        let mut camera = SystemCamera::default();
        let commands = camera.ensure_worker().expect("a worker spawns");
        assert!(commands.send(Command::Stop).is_ok(), "the respawned worker drains commands");
        camera.commands = Some(commands);
    }

    /// A command drain that never touches the platform camera: the retry worker only answers
    /// commands, so the test stays off the macOS permission sheet.
    fn drain(receiver: Receiver<Command>) {
        thread::spawn(move || {
            while let Ok(command) = receiver.recv() {
                if matches!(command, Command::Quit | Command::Stop) {
                    return;
                }
            }
        });
    }

    #[test]
    fn start_with_a_dead_sender_respawns_its_worker() {
        // `start_with` drops a dead sender and retries with a drain: one call recovers from an
        // exited worker without opening the platform camera (no devices enumerated, no `open`).
        let mut camera = SystemCamera::default();
        let (dead, receiver) = mpsc::channel::<Command>();
        drop(receiver);
        camera.commands = Some(dead);
        let session = camera.start_with(&CameraRequest::default(), drain).expect("the retry spawns a new worker");
        drop(session);
        camera.stop();
    }
}
