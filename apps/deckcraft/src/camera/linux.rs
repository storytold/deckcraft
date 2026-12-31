//! Interruptible V4L2 capture for Linux.
//!
//! The `cameras` 0.3.2 Linux backend joins its worker in `Drop`, and that worker blocks in
//! `v4l::io::mmap::Stream::next()` without a timeout. A camera that stopped producing frames
//! therefore made stopping or replacing it hang the command worker forever. This module keeps the
//! same `cameras` types above it, but polls the V4L stream with a timeout and recovers the stream
//! after a timeout, so `Drop` joins within one poll interval and `Stop`/`Start` stay responsive.
//!
//! Only Linux builds this module (`cameras` still handles enumeration, probing and negotiation).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use cameras::{Device, Error, PixelFormat, Resolution, StreamConfig};
use v4l::buffer::{Flags, Metadata, Type as BufferType};
use v4l::device::{Device as V4lDevice, Handle};
use v4l::format::{Format as V4lFormat, FourCC};
use v4l::io::mmap::stream::Stream as MmapStream;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;

/// How long a frame read waits before the worker checks its shutdown flag.
const POLL_TIMEOUT: Duration = Duration::from_millis(100);
/// Frames buffered for the consumer: the same depth as the `cameras` backend.
const FRAME_CAPACITY: usize = 3;
/// Mapped device buffers requested for the stream.
const BUFFER_COUNT: u32 = 4;

/// One captured V4L2 frame: raw planes in the negotiated pixel format, plus its timestamp.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub timestamp: std::time::Duration,
    pub pixel_format: PixelFormat,
    pub plane_primary: Bytes,
    pub plane_secondary: Bytes,
}

/// Convert a raw frame to tightly packed RGBA8, honouring stride and the negotiated format.
pub fn to_rgba8(frame: &Frame) -> Result<Vec<u8>, Error> {
    let width = frame.width as usize;
    let height = frame.height as usize;
    match frame.pixel_format {
        PixelFormat::Rgba8 => {
            let mut out = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
            for row in rows(&frame.plane_primary, width * 4, height, frame.stride as usize) {
                for px in row.as_chunks::<4>().0 {
                    out.extend_from_slice(px);
                }
            }
            Ok(out)
        }
        PixelFormat::Rgb8 => {
            let mut out = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
            for row in rows(&frame.plane_primary, width * 3, height, frame.stride as usize) {
                for px in row.as_chunks::<3>().0 {
                    out.extend_from_slice(&[px[0], px[1], px[2], 0xFF]);
                }
            }
            Ok(out)
        }
        PixelFormat::Bgra8 => {
            let mut out = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
            for row in rows(&frame.plane_primary, width * 4, height, frame.stride as usize) {
                for px in row.as_chunks::<4>().0 {
                    out.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
                }
            }
            Ok(out)
        }
        PixelFormat::Yuyv => {
            let mut out = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
            for row in rows(&frame.plane_primary, width * 2, height, frame.stride as usize) {
                for px in row.as_chunks::<4>().0 {
                    let (r0, g0, b0) = yuv_to_rgb(px[0] as i32, px[1] as i32 - 128, px[3] as i32 - 128);
                    out.extend_from_slice(&[r0, g0, b0, 0xFF]);
                    let (r1, g1, b1) = yuv_to_rgb(px[2] as i32, px[1] as i32 - 128, px[3] as i32 - 128);
                    out.extend_from_slice(&[r1, g1, b1, 0xFF]);
                }
            }
            Ok(out)
        }
        PixelFormat::Nv12 => {
            let mut out = vec![0u8; width.saturating_mul(height).saturating_mul(4)];
            let y_stride = if frame.stride == 0 { width } else { frame.stride as usize };
            for row in 0..height {
                for col in 0..width {
                    let y = frame.plane_primary.get(row.saturating_mul(y_stride).saturating_add(col)).copied().unwrap_or(0) as i32;
                    let uv_row = row / 2;
                    let uv_col = (col / 2) * 2;
                    let uv = uv_row.saturating_mul(y_stride).saturating_add(uv_col);
                    let u = frame.plane_secondary.get(uv).copied().unwrap_or(128) as i32 - 128;
                    let v = frame.plane_secondary.get(uv + 1).copied().unwrap_or(128) as i32 - 128;
                    let (r, g, b) = yuv_to_rgb(y, u, v);
                    let base = (row * width + col) * 4;
                    out[base] = r;
                    out[base + 1] = g;
                    out[base + 2] = b;
                    out[base + 3] = 0xFF;
                }
            }
            Ok(out)
        }
        PixelFormat::Mjpeg => {
            let image = image::load_from_memory(&frame.plane_primary).map_err(|error| Error::MjpegDecode(error.to_string()))?;
            Ok(image.to_rgba8().into_raw())
        }
        _ => Err(Error::Backend { platform: "linux", message: "unsupported pixel format".into() }),
    }
}

/// Rows of a raw frame, clipped to the bytes actually delivered, honouring a padded stride.
fn rows(data: &[u8], row_bytes: usize, height: usize, stride: usize) -> impl Iterator<Item = &[u8]> {
    let stride = if stride == 0 { row_bytes } else { stride };
    (0..height).filter_map(move |row| data.get(row.saturating_mul(stride)..row.saturating_mul(stride).saturating_add(row_bytes)))
}

fn yuv_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    let c = y - 16;
    let r = ((298 * c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
    let g = ((298 * c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
    let b = ((298 * c + 516 * u + 128) >> 8).clamp(0, 255) as u8;
    (r, g, b)
}

/// An open V4L2 stream that can be dropped without waiting for a frame.
pub struct Camera {
    /// The configuration actually applied to the stream.
    pub config: StreamConfig,
    frame_rx: Receiver<Result<Frame, Error>>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Camera {
    /// Block for the next frame up to `timeout` (the same contract as `cameras::next_frame`).
    pub fn next_frame(&self, timeout: Duration) -> Result<Frame, Error> {
        match self.frame_rx.recv_timeout(timeout) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => Err(Error::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(Error::StreamEnded),
        }
    }
}

/// Open the V4L2 device behind `device` with `config`, starting a worker that pushes frames.
pub fn open(device: &Device, config: StreamConfig) -> Result<Camera, Error> {
    let v4l_device = V4lDevice::with_path(&device.id.0).map_err(map_io)?;
    let requested = V4lFormat::new(config.resolution.width, config.resolution.height, fourcc(config.pixel_format));
    let applied = v4l_device.set_format(&requested).map_err(map_io)?;
    let pixel_format = from_fourcc(&applied.fourcc).ok_or(Error::FormatNotSupported)?;
    let (width, height, stride) = (applied.width, applied.height, applied.stride);
    let applied = StreamConfig { resolution: Resolution { width, height }, framerate: config.framerate, pixel_format };
    let (frame_tx, frame_rx) = mpsc::sync_channel(FRAME_CAPACITY);
    let shutdown = Arc::new(AtomicBool::new(false));
    let worker_shutdown = Arc::clone(&shutdown);
    let worker = thread::Builder::new()
        .name("deckcraft-v4l".into())
        .spawn(move || capture(v4l_device, frame_tx, worker_shutdown, pixel_format, width, height, stride))
        .map_err(|error| Error::Backend { platform: "linux", message: error.to_string() })?;
    Ok(Camera { config: applied, frame_rx, shutdown, worker: Some(worker) })
}

/// Drive the mapped stream until shutdown, sending each frame (or one terminal error).
fn capture(
    device: V4lDevice,
    sender: SyncSender<Result<Frame, Error>>,
    shutdown: Arc<AtomicBool>,
    pixel_format: PixelFormat,
    width: u32,
    height: u32,
    stride: u32,
) {
    let mut stream = match MmapStream::with_buffers(&device, BufferType::VideoCapture, BUFFER_COUNT) {
        Ok(stream) => stream,
        Err(error) => {
            let _ = sender.try_send(Err(map_io(error)));
            return;
        }
    };
    let handle = stream.handle();
    match start_stream(&mut stream, &handle, &shutdown, pixel_format, width, height, stride) {
        Ok(Some(first)) => {
            if matches!(sender.try_send(Ok(first)), Err(TrySendError::Disconnected(_))) {
                return;
            }
        }
        Ok(None) => {}
        Err(error) => {
            let _ = sender.try_send(Err(error));
            return;
        }
    }
    pump(&shutdown, &sender, || next_frame(&mut stream, &handle, &shutdown, pixel_format, width, height, stride));
    // `stream` drops here, before the device, on the worker thread.
    drop(stream);
}

/// Loop until shutdown, sending `Frame`s; a disconnect returns immediately.
fn pump(shutdown: &AtomicBool, sender: &SyncSender<Result<Frame, Error>>, mut next: impl FnMut() -> Result<Option<Frame>, Error>) {
    while !shutdown.load(Ordering::Relaxed) {
        match next() {
            Ok(Some(frame)) => {
                if matches!(sender.try_send(Ok(frame)), Err(TrySendError::Disconnected(_))) {
                    return;
                }
            }
            Ok(None) => {}
            Err(error) => {
                let _ = sender.try_send(Err(error));
                return;
            }
        }
    }
}

/// First frame of a freshly opened stream, bounded by `POLL_TIMEOUT` so a stalled camera can still
/// be dropped.
///
/// [`start_buffers`] queues the granted buffers and starts streaming before the first `next`, so
/// that call only queues buffer 0 and dequeues the frame that arrives. When it times out, every
/// buffer stays queued and another `next` would re-queue buffer 0 and fail: poll the handle
/// interruptibly and dequeue the frame that arrives, which costs that one startup frame but leaves
/// `next` a free buffer index to reuse for every later frame.
fn start_stream(
    stream: &mut MmapStream<'_>,
    handle: &Handle,
    shutdown: &AtomicBool,
    pixel_format: PixelFormat,
    width: u32,
    height: u32,
    stride: u32,
) -> Result<Option<Frame>, Error> {
    start_buffers(stream)?;
    stream.set_timeout(POLL_TIMEOUT);
    let first = match first_frame(stream.next(), pixel_format, width, height, stride) {
        First::Frame(frame) => {
            // The driver handed over a frame: it is published, or skipped when the driver flagged
            // it corrupt or its payload is short. The stream keeps its place either way: the next
            // read requeues this buffer, so a dropped first frame never costs the device a buffer
            // and never sends the startup into the wait loop that dequeues another one.
            stream.clear_timeout();
            return Ok(frame);
        }
        First::Timeout => None,
        First::Failed(error) => return Err(error),
    };
    stream.clear_timeout();
    loop {
        if !wait_readable(handle, shutdown)? {
            return Ok(None);
        }
        match CaptureStream::dequeue(stream) {
            Ok(_index) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => continue,
            Err(error) => return Err(map_io(error)),
        }
    }
}

/// The outcome of the first read of a stream.
enum First {
    /// A frame to publish; `None` when the driver rejected it (its buffer is requeued by the
    /// next read, so the capture continues with the frame after it).
    Frame(Option<Frame>),
    /// No frame arrived before the timeout: the startup wait loop takes over.
    Timeout,
    /// The read failed.
    Failed(Error),
}

/// The first frame of a stream, or why there is none: a frame the driver rejected is not a
/// timeout, and must not send the startup into the wait loop that dequeues another buffer.
fn first_frame<'a>(
    read: io::Result<(&'a [u8], &'a Metadata)>,
    pixel_format: PixelFormat,
    width: u32,
    height: u32,
    stride: u32,
) -> First {
    match read {
        Ok((buffer, meta)) => First::Frame(capture_frame(buffer, meta, pixel_format, width, height, stride)),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => First::Timeout,
        Err(error) => First::Failed(map_io(error)),
    }
}

/// Queue the granted buffers and start streaming, rejecting a driver that granted fewer than two.
///
/// `MmapStream::with_buffers` requests `BUFFER_COUNT` buffers, but the kernel may grant fewer.
/// `next_frame` waits for the device to be readable while the stream holds the previous frame, so
/// at least one other buffer has to stay queued: with a single granted buffer nothing is queued
/// during that wait and capture stalls after the first frame. The granted count is how many mapped
/// buffers `queue` accepts before the kernel rejects an out-of-range index; probing from index 1
/// rejects a one-buffer stream before streaming starts, and queueing the remaining indices leaves
/// the first `next` (which queues index 0) with every buffer in the driver's queue.
fn start_buffers(stream: &mut MmapStream<'_>) -> Result<(), Error> {
    require_two_buffers(|index| CaptureStream::queue(stream, index))?;
    v4l::io::traits::Stream::start(stream).map_err(map_io)
}

/// Probe the granted buffer count by queueing indices from 1 until the device rejects the
/// out-of-range one, rejecting a driver that granted fewer than two buffers. Kept free of the
/// device so a one-buffer driver can be simulated in tests.
fn require_two_buffers(mut queue: impl FnMut(usize) -> io::Result<()>) -> Result<(), Error> {
    let mut count = 1;
    loop {
        match queue(count) {
            Ok(()) => count += 1,
            Err(error) if error.raw_os_error() == Some(libc::EINVAL) => break,
            Err(error) => return Err(map_io(error)),
        }
    }
    if count < 2 {
        return Err(Error::Backend { platform: "linux", message: "the V4L2 device granted fewer than two capture buffers".into() });
    }
    Ok(())
}

/// One frame read after the device handle reports a filled buffer.
///
/// `Stream::next` queues the previous buffer and then polls; if that poll timed out the buffer
/// stays queued and the frame that arrived next could never be read (another `next` would
/// re-queue it and fail). Polling the handle in `POLL_TIMEOUT` slices instead keeps shutdown
/// interruptible while `Stream` itself never times out, so a slow camera delivers every frame.
fn next_frame(
    stream: &mut MmapStream<'_>,
    handle: &Handle,
    shutdown: &AtomicBool,
    pixel_format: PixelFormat,
    width: u32,
    height: u32,
    stride: u32,
) -> Result<Option<Frame>, Error> {
    if !wait_readable(handle, shutdown)? {
        return Ok(None);
    }
    let (buffer, meta) = stream.next().map_err(map_io)?;
    Ok(capture_frame(buffer, meta, pixel_format, width, height, stride))
}

/// One frame from a dequeued buffer, or `None` when the driver flagged it corrupt or the payload
/// cannot hold the whole picture: such a frame is skipped, not published.
fn capture_frame(buffer: &[u8], meta: &Metadata, pixel_format: PixelFormat, width: u32, height: u32, stride: u32) -> Option<Frame> {
    let data = payload(buffer, meta, pixel_format, width, height, stride)?;
    Some(frame(data, pixel_format, width, height, stride))
}

/// The bytes of a captured frame that hold the picture: the driver reports how many bytes it
/// wrote (`Metadata::bytesused`), and `v4l` 0.14 hands over the whole mapped allocation, so the
/// bytes past the payload are the previous frame's. `None` when the driver flagged the buffer as
/// corrupt (`Flags::ERROR`) or the payload cannot hold the whole picture at the negotiated format:
/// a short plane would convert stale bytes as if they were this frame's.
fn payload<'a>(buffer: &'a [u8], meta: &Metadata, pixel_format: PixelFormat, width: u32, height: u32, stride: u32) -> Option<&'a [u8]> {
    if meta.flags.contains(Flags::ERROR) {
        return None;
    }
    let used = (meta.bytesused as usize).min(buffer.len());
    let data = &buffer[..used];
    complete(data, pixel_format, width, height, stride).then_some(data)
}

/// Whether `data` holds a whole picture at the negotiated format.
fn complete(data: &[u8], pixel_format: PixelFormat, width: u32, height: u32, stride: u32) -> bool {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return false;
    }
    let stride = if stride == 0 { w } else { stride as usize };
    let rows = |row_bytes: usize| (h - 1).saturating_mul(stride).saturating_add(row_bytes);
    match pixel_format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => data.len() >= rows(w.saturating_mul(4)),
        PixelFormat::Rgb8 => data.len() >= rows(w.saturating_mul(3)),
        PixelFormat::Yuyv => data.len() >= rows(w.saturating_mul(2)),
        PixelFormat::Nv12 => {
            // The Y plane fills the frame, the interleaved UV plane half of it.
            let y = h.saturating_mul(stride);
            let uv = ((h - 1) / 2).saturating_mul(stride).saturating_add((w - 1) / 2 * 2 + 2);
            data.len() >= y.saturating_add(uv)
        }
        // A JPEG carries its own size: the decoder rejects a truncated picture.
        PixelFormat::Mjpeg => !data.is_empty(),
        _ => true,
    }
}

/// Poll `handle` in `POLL_TIMEOUT` slices until a filled buffer is ready (`true`) or shutdown is
/// set (`false`).
fn wait_readable(handle: &Handle, shutdown: &AtomicBool) -> Result<bool, Error> {
    wait_polled(|timeout| handle.poll(libc::POLLIN, timeout), shutdown)
}

/// [`wait_readable`] over a raw poll function, so a slow camera can be simulated without a device.
fn wait_polled(mut poll: impl FnMut(i32) -> io::Result<i32>, shutdown: &AtomicBool) -> Result<bool, Error> {
    loop {
        if shutdown.load(Ordering::Relaxed) {
            return Ok(false);
        }
        match poll(POLL_TIMEOUT.as_millis() as i32) {
            Ok(0) => {}
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(map_io(error)),
        }
    }
}

fn frame(buffer: &[u8], pixel_format: PixelFormat, width: u32, height: u32, stride: u32) -> Frame {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let (plane_primary, plane_secondary) = split_planes(buffer, pixel_format, width, height, stride);
    Frame { width, height, stride, timestamp, pixel_format, plane_primary, plane_secondary }
}

/// Split NV12's Y and interleaved UV planes; other formats copy the whole buffer.
fn split_planes(buffer: &[u8], pixel_format: PixelFormat, width: u32, height: u32, stride: u32) -> (Bytes, Bytes) {
    if pixel_format == PixelFormat::Nv12 {
        let y_stride = if stride == 0 { width } else { stride } as usize;
        let y_size = y_stride.saturating_mul(height as usize);
        if buffer.len() >= y_size {
            return (Bytes::copy_from_slice(&buffer[..y_size]), Bytes::copy_from_slice(&buffer[y_size..]));
        }
    }
    (Bytes::copy_from_slice(buffer), Bytes::new())
}

fn fourcc(format: PixelFormat) -> FourCC {
    match format {
        PixelFormat::Mjpeg => FourCC::new(b"MJPG"),
        PixelFormat::Yuyv => FourCC::new(b"YUYV"),
        PixelFormat::Nv12 => FourCC::new(b"NV12"),
        PixelFormat::Rgb8 => FourCC::new(b"RGB3"),
        PixelFormat::Rgba8 => FourCC::new(b"AB24"),
        PixelFormat::Bgra8 => FourCC::new(b"AR24"),
        _ => FourCC::new(b"MJPG"),
    }
}

/// The pixel layout of a negotiated V4L2 format, or `None` when the converter cannot read it.
///
/// Memory byte order follows `videodev2.h`: `AR24` is BGRA (what `Bgra8` converts), `AB24` is
/// RGBA (`Rgba8`), `RGB3` is three-byte RGB (`Rgb8`). `BA24` is ARGB bytes and `BGR3` is
/// three-byte BGR; routing either through a four-byte converter would misread the frame, so a
/// driver that overrides the requested format with one is refused instead of streamed.
fn from_fourcc(fourcc: &FourCC) -> Option<PixelFormat> {
    match &fourcc.repr {
        b"MJPG" | b"JPEG" => Some(PixelFormat::Mjpeg),
        b"YUYV" | b"YUY2" => Some(PixelFormat::Yuyv),
        b"NV12" => Some(PixelFormat::Nv12),
        b"RGB3" => Some(PixelFormat::Rgb8),
        b"AB24" => Some(PixelFormat::Rgba8),
        b"AR24" => Some(PixelFormat::Bgra8),
        _ => None,
    }
}

fn map_io(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::PermissionDenied => Error::PermissionDenied,
        io::ErrorKind::NotFound => Error::DeviceNotFound(error.to_string()),
        _ => Error::Backend { platform: "linux", message: error.to_string() },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// The payload of a captured frame is the bytes the driver reports written: the mapped
    /// allocation holds the previous frame's bytes past that, and a corrupt or short payload is
    /// no frame at all.
    #[test]
    fn only_the_reported_payload_becomes_a_frame() {
        let meta =
            |bytesused: u32, flags: Flags| Metadata { bytesused, flags, field: 0, timestamp: v4l::timestamp::Timestamp::default(), sequence: 0 };
        let (width, height, stride) = (4u32, 2u32, 4u32);
        // A whole picture: four bytes per row, two rows (the last row carries no padding).
        let buffer = [7u8; 32];
        let whole = (height as usize - 1) * stride as usize + width as usize * 4;
        assert_eq!(
            payload(&buffer, &meta(whole as u32, Flags::DONE), PixelFormat::Rgba8, width, height, stride),
            Some(&buffer[..whole]),
            "the payload is the reported part"
        );
        // The driver flagged the buffer as corrupt: no frame.
        assert!(
            payload(&buffer, &meta(8, Flags::DONE | Flags::ERROR), PixelFormat::Rgba8, width, height, stride).is_none(),
            "a corrupt buffer is skipped"
        );
        // A payload that cannot hold the whole picture: no frame.
        assert!(payload(&buffer, &meta(8, Flags::DONE), PixelFormat::Rgba8, width, height, stride).is_none(), "a short payload is skipped");
        // NV12 needs the UV plane as well.
        let nv12 = 4 * 2 + 4;
        assert!(payload(&buffer, &meta(nv12 as u32, Flags::DONE), PixelFormat::Nv12, width, height, stride).is_some(), "a whole NV12 frame");
        assert!(
            payload(&buffer, &meta(8, Flags::DONE), PixelFormat::Nv12, width, height, stride).is_none(),
            "an NV12 frame without its UV plane is skipped"
        );
    }

    /// A frame the driver rejected is skipped, not a timeout: the capture continues with the
    /// next frame instead of the startup wait loop, which would dequeue a second buffer.
    #[test]
    fn a_rejected_first_frame_is_not_a_timeout() {
        let meta = |bytesused: u32, flags: Flags| Metadata {
            bytesused,
            flags,
            field: 0,
            timestamp: v4l::timestamp::Timestamp::default(),
            sequence: 0,
        };
        let buffer = [7u8; 32];
        let (width, height, stride) = (4u32, 2u32, 4u32);
        let whole = (height as usize - 1) * stride as usize + width as usize * 4;
        let corrupt = meta(whole as u32, Flags::DONE | Flags::ERROR);
        assert!(
            matches!(first_frame(Ok((&buffer, &corrupt)), PixelFormat::Rgba8, width, height, stride), First::Frame(None)),
            "a rejected frame is skipped"
        );
        let good = meta(whole as u32, Flags::DONE);
        assert!(
            matches!(first_frame(Ok((&buffer, &good)), PixelFormat::Rgba8, width, height, stride), First::Frame(Some(_))),
            "a usable frame is published"
        );
        let timeout = io::Error::from(io::ErrorKind::TimedOut);
        assert!(matches!(first_frame(Err(timeout), PixelFormat::Rgba8, width, height, stride), First::Timeout), "a timeout waits for the first frame");
    }

    #[test]
    fn a_stalled_source_still_stops_when_shutdown_is_set() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = mpsc::sync_channel(FRAME_CAPACITY);
        let flag = Arc::clone(&shutdown);
        let (done_tx, done_rx) = channel();
        let worker = thread::spawn(move || {
            let (stall_tx, stall_rx) = channel::<()>();
            pump(&flag, &tx, || {
                // A frame read that times out without a frame, like a V4L poll timeout.
                let _ = stall_rx.recv_timeout(POLL_TIMEOUT);
                Ok(None)
            });
            drop(stall_tx);
            done_tx.send(()).expect("signal");
        });
        thread::sleep(Duration::from_millis(20));
        shutdown.store(true, Ordering::Relaxed);
        done_rx.recv_timeout(Duration::from_secs(2)).expect("the worker stops after a timeout, not only when a frame arrives");
        worker.join().expect("worker thread");
    }

    #[test]
    fn a_closed_receiver_ends_the_pump() {
        let shutdown = AtomicBool::new(false);
        let (tx, rx) = mpsc::sync_channel::<Result<Frame, Error>>(FRAME_CAPACITY);
        drop(rx);
        pump(&shutdown, &tx, || Err(Error::Backend { platform: "linux", message: "device gone".into() }));
    }

    /// A camera below 10 fps leaves the 100 ms poll timing out several times before each frame;
    /// the frame that arrives after those timeouts is still delivered.
    #[test]
    fn a_slow_camera_delivers_its_frame_after_poll_timeouts() {
        let shutdown = AtomicBool::new(false);
        let (tx, rx) = mpsc::sync_channel::<Result<Frame, Error>>(FRAME_CAPACITY);
        let mut polls = 0;
        let mut sent = false;
        pump(&shutdown, &tx, || {
            if sent {
                shutdown.store(true, Ordering::Relaxed);
                return Ok(None);
            }
            let ready = wait_polled(
                |_| {
                    polls += 1;
                    Ok(i32::from(polls > 2))
                },
                &shutdown,
            )?;
            if !ready {
                return Ok(None);
            }
            sent = true;
            Ok(Some(Frame {
                width: 1,
                height: 1,
                stride: 0,
                timestamp: Duration::ZERO,
                pixel_format: PixelFormat::Rgba8,
                plane_primary: Bytes::from_static(&[0, 0, 0, 0xFF]),
                plane_secondary: Bytes::new(),
            }))
        });
        let received = rx.recv_timeout(Duration::from_secs(2)).expect("the slow frame is delivered");
        assert!(received.is_ok(), "the delivered slow frame is not an error");
        assert_eq!(polls, 3, "poll timed out twice before the frame was ready");
    }

    /// Shutdown is observed between poll slices even when no frame ever arrives.
    #[test]
    fn a_stalled_poll_stops_on_shutdown() {
        let shutdown = AtomicBool::new(false);
        let ready = wait_polled(
            |_| {
                shutdown.store(true, Ordering::Relaxed);
                Ok(0)
            },
            &shutdown,
        )
        .expect("shutdown is not an error");
        assert!(!ready, "shutdown wins over the pending frame");
    }

    /// The requested and negotiated FourCCs match the converter's byte layout: `AR24` is BGRA
    /// bytes in memory, `AB24` RGBA, `RGB3` three-byte RGB, while BGR3 and BA24 have no converter.
    #[test]
    fn the_negotiated_fourcc_matches_the_converter_layout() {
        assert_eq!(fourcc(PixelFormat::Bgra8).repr, *b"AR24");
        assert_eq!(fourcc(PixelFormat::Rgba8).repr, *b"AB24");
        assert_eq!(fourcc(PixelFormat::Rgb8).repr, *b"RGB3");
        assert_eq!(from_fourcc(&FourCC::new(b"AR24")), Some(PixelFormat::Bgra8));
        assert_eq!(from_fourcc(&FourCC::new(b"AB24")), Some(PixelFormat::Rgba8));
        assert_eq!(from_fourcc(&FourCC::new(b"RGB3")), Some(PixelFormat::Rgb8));
        assert_eq!(from_fourcc(&FourCC::new(b"BGR3")), None, "three-byte BGR has no converter");
        assert_eq!(from_fourcc(&FourCC::new(b"BA24")), None, "ARGB bytes are not BGRA");
    }

    /// A driver that grants only one buffer cannot hold a frame and keep another queued, so
    /// `next_frame` would wait on a stream with nothing queued and stall; such a stream is rejected
    /// before capture starts, while a driver granting four buffers queues the rest and goes on.
    #[test]
    fn a_driver_granting_one_buffer_is_rejected_before_capture_starts() {
        let rejected = require_two_buffers(|index| {
            assert!(index >= 1, "index 0 stays for the first next, so probing starts at 1");
            Err(io::Error::from_raw_os_error(libc::EINVAL))
        });
        assert!(matches!(rejected, Err(Error::Backend { platform: "linux", .. })), "one granted buffer is refused: {rejected:?}");
        let mut queued = Vec::new();
        let accepted = require_two_buffers(|index| {
            if index < 4 {
                queued.push(index);
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(libc::EINVAL))
            }
        });
        assert!(accepted.is_ok(), "four granted buffers are enough: {accepted:?}");
        assert_eq!(queued, vec![1, 2, 3], "indices 1..count are queued ahead of index 0");
    }

    #[test]
    fn an_nv12_plane_split_keeps_the_uv_plane() {
        let buffer: Vec<u8> = (0..12).collect();
        let (primary, secondary) = split_planes(&buffer, PixelFormat::Nv12, 2, 2, 2);
        assert_eq!(&primary[..], &buffer[..4]);
        assert_eq!(&secondary[..], &buffer[4..]);
    }
}
