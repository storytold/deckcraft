//! cpal audio devices: output for media playback and the microphone for Record ▸ Audio.
//!
//! The output device pulls mixed samples from the `deckcraft_media::Player`, which makes it the
//! playback clock video frames follow. The microphone runs the same way: a worker thread owns the
//! input stream and its callback appends mono samples, so neither the app nor the UI thread ever
//! runs the device loop.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

use cpal::Sample;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use deckcraft_media::{AudioOut, MicDrain, MicIn};

/// The first stream error since it was last reported. cpal calls the error callback on its
/// realtime audio thread (on ALSA in a loop while the device stays broken), which must not log:
/// the callback only keeps the first error, and the UI thread logs it when the stream stops.
type ErrorSlot = Arc<Mutex<Option<String>>>;

/// Keep `e` unless an error is already kept. Never blocks: a busy slot drops the error.
fn keep_stream_error(slot: &ErrorSlot, e: &dyn std::fmt::Display) {
    if let Ok(mut kept) = slot.try_lock()
        && kept.is_none()
    {
        *kept = Some(e.to_string());
    }
}

/// The kept error, once (a poisoned lock is tolerated).
fn take_stream_error(slot: &ErrorSlot) -> Option<String> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

#[derive(Default)]
pub struct CpalOut {
    stream: Option<cpal::Stream>,
    error: ErrorSlot,
    /// Set by the realtime error callback when the device went away: the stream is dead.
    dead: Arc<AtomicBool>,
}

impl CpalOut {
    /// Log the stream error the realtime callback kept (UI thread).
    fn report(&self) {
        if let Some(e) = take_stream_error(&self.error) {
            log::warn!("audio stream error: {e}");
        }
    }
}

impl Drop for CpalOut {
    fn drop(&mut self) {
        self.stream = None;
        self.report();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parked_frames_stay_with_their_segment_instead_of_the_next_buffer() {
        let state = CaptureState::default();
        state.buf.lock().unwrap().rate = 48_000;
        let cap = max_samples_for(48_000);
        // Frames captured before the boundary are already in the buffer.
        state.publish(&[0.75; 4], 1, cap);
        // Callback A fails `try_lock` while a segment boundary holds the buffer: it parks frames.
        let g = state.buf.lock().unwrap();
        state.publish(&[0.25; 8], 1, cap);
        drop(g);
        // Callback B fills the reset buffer; it keeps its own place after the parked frames.
        state.publish(&[0.5; 8], 1, cap);
        let parked: usize = state.pending.lock().unwrap().iter().map(|chunk| chunk.frames.len()).sum();
        assert_eq!(parked, 8, "parked frames stay with the segment that parked them");
        let (rate, samples, written, dropped) = state.take_segment();
        assert_eq!(rate, 48_000);
        assert_eq!(written, 20);
        assert_eq!(samples.len(), 20);
        assert_eq!(&samples[..4], &[0.75; 4], "frames captured before the parked ones come first");
        assert_eq!(&samples[4..12], &[0.25; 8], "the parked frames keep their capture order");
        assert_eq!(&samples[12..], &[0.5; 8], "the frames captured later come after them");
        assert!(!dropped);
        assert!(state.take_segment().1.is_empty(), "the reset buffer is empty after the boundary");
    }

    #[test]
    fn only_the_first_stream_error_is_kept_and_it_is_taken_once() {
        let slot = ErrorSlot::default();
        assert_eq!(take_stream_error(&slot), None);
        keep_stream_error(&slot, &"device unplugged");
        keep_stream_error(&slot, &"device unplugged again");
        assert_eq!(take_stream_error(&slot).as_deref(), Some("device unplugged"));
        assert_eq!(take_stream_error(&slot), None);
        keep_stream_error(&slot, &"a later error");
        assert_eq!(take_stream_error(&slot).as_deref(), Some("a later error"));
    }
}
/// Mono samples from an interleaved frame. Stops at `cap` samples.
fn push_mono(out: &mut Vec<f32>, interleaved: &[f32], channels: usize, cap: usize) {
    let ch = channels.max(1);
    let frames = interleaved.len() / ch;
    let room = cap.saturating_sub(out.len());
    for i in 0..frames.min(room) {
        let mut sum = 0.0f32;
        let mut n = 0u32;
        for c in 0..ch {
            if let Some(s) = interleaved.get(i * ch + c)
                && s.is_finite()
            {
                sum += *s;
                n += 1;
            }
        }
        if n > 0 {
            out.push((sum / n as f32).clamp(-1.0, 1.0));
        }
    }
}

/// Ten minutes of mono audio at the device's own rate: one recording cannot grow without bound,
/// and a 96 kHz device keeps the same ten minutes instead of being cut at five.
fn max_samples_for(rate: u32) -> usize {
    (rate as usize).saturating_mul(60 * 10)
}

/// One callback's mono frames with the order the callback was given, so frames that parked while
/// a buffer reader held the lock merge back into the session in capture order.
struct Chunk {
    seq: u64,
    frames: Vec<f32>,
}

#[derive(Default)]
struct Capture {
    rate: u32,
    /// The buffered frames in capture order.
    chunks: Vec<Chunk>,
    /// Mono frames in `chunks`.
    len: usize,
    /// Mono frames received since the buffer (re)started or was last taken, including those
    /// dropped after the cap: the buffer's real duration for slide-relative alignment.
    written: usize,
}

/// All capture state one start attempt owns. A fresh state is installed on every `start`, so a
/// detached worker and its callbacks can only publish into their own attempt's state.
#[derive(Default)]
struct CaptureState {
    buf: Mutex<Capture>,
    /// Frames a realtime callback could not publish because a segment boundary held `buf`. They
    /// are claimed only by a segment boundary (`publish` never moves them into the buffer), so
    /// they stay with the slide they were captured on instead of entering the next segment.
    pending: Mutex<Vec<Chunk>>,
    /// Orders callbacks so a parked chunk keeps its place ahead of the frames after it.
    next_seq: AtomicU64,
    /// When the stream reported a terminal error, so buffered speech keeps its real offset.
    ended_at: Mutex<Option<std::time::Instant>>,
    error: ErrorSlot,
    /// The device went away while capturing: the take ends, unlike a single dropped buffer.
    dead: Arc<AtomicBool>,
    /// The buffer hit its cap and later samples were dropped.
    dropped: Arc<AtomicBool>,
}

impl CaptureState {
    /// Publish one realtime callback's frames. `try_lock` keeps the callback non-blocking on the
    /// buffer; when a segment boundary holds it, the frames park in `pending` for that boundary.
    /// Parked frames are never moved into the buffer here: only a boundary claims them.
    fn publish(&self, interleaved: &[f32], channels: usize, cap: usize) {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let mut chunk = Vec::new();
        push_mono(&mut chunk, interleaved, channels, usize::MAX);
        if chunk.is_empty() {
            return;
        }
        if let Ok(mut g) = self.buf.try_lock() {
            let frames = interleaved.len() / channels.max(1);
            if g.len + frames > cap {
                self.dropped.store(true, Ordering::Relaxed);
            }
            g.written = g.written.saturating_add(frames);
            let room = cap.saturating_sub(g.len);
            chunk.truncate(room);
            g.len += chunk.len();
            if !chunk.is_empty() {
                g.chunks.push(Chunk { seq, frames: chunk });
            }
        } else {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.push(Chunk { seq, frames: chunk });
        }
    }

    /// Close the current segment: take the buffer and the frames parked for it as one step.
    /// Holding `pending` while taking `buf` means a callback that loses `try_lock` either already
    /// parked before this boundary (included here) or joins the next segment after it.
    fn take_segment(&self) -> (u32, Vec<f32>, usize, bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let mut g = self.buf.lock().unwrap_or_else(PoisonError::into_inner);
        let rate = g.rate;
        let mut chunks = std::mem::take(&mut g.chunks);
        g.len = 0;
        let mut written = std::mem::take(&mut g.written);
        let mut dropped = self.dropped.swap(false, Ordering::Relaxed);
        let parked = std::mem::take(&mut *pending);
        drop(pending);
        if !parked.is_empty() {
            if rate > 0 {
                written = written.saturating_add(parked.iter().map(|chunk| chunk.frames.len()).sum::<usize>());
                chunks.extend(parked);
            }
            // Parked frames were captured before the frames that followed them into the buffer:
            // merging by capture order keeps the segment in the order the device produced it.
            chunks.sort_by_key(|chunk| chunk.seq);
        }
        let cap = if rate > 0 { max_samples_for(rate) } else { usize::MAX };
        let mut samples = Vec::new();
        for chunk in chunks {
            let room = cap.saturating_sub(samples.len());
            if chunk.frames.len() > room {
                dropped = true;
            }
            samples.extend(chunk.frames.into_iter().take(room));
        }
        drop(g);
        (rate, samples, written, dropped)
    }

    fn report(&self) {
        if let Some(e) = take_stream_error(&self.error) {
            log::warn!("microphone stream error: {e}");
        }
    }

    fn failure(&self) -> Option<String> {
        if !self.dead.load(Ordering::Relaxed) {
            return None;
        }
        // Peek: `report` still logs the error, so this must not consume it.
        Some(self.error.lock().ok().and_then(|kept| kept.clone()).unwrap_or_else(|| "the microphone is no longer available".to_string()))
    }
}

/// The default input device. A worker thread owns the stream, so opening the device and the
/// realtime capture never run on the UI thread; the callback appends mono f32 and the UI drains it.
#[derive(Default)]
pub struct CpalIn {
    state: Arc<CaptureState>,
    /// The worker's start handshake, polled from the UI loop so opening a device (and any
    /// permission prompt) never blocks a frame. Failure reaches the UI through `failure()`.
    #[allow(dead_code)]
    startup: Option<mpsc::Receiver<Result<(), String>>>,
    stop: Option<Arc<(Mutex<bool>, Condvar)>>,
    worker: Option<JoinHandle<()>>,
    /// Start-attempt liveness: a worker detached while still opening must not fail or feed a
    /// later take; each `start` publishes a fresh generation here.
    live: Arc<AtomicU64>,
    generation: u64,
}

/// Open the default input device and start capturing into `state`'s buffer. Runs on the worker,
/// so a slow device or permission prompt never blocks the UI thread.
fn open_capture(worker: &WorkerState) -> Result<(cpal::Stream, u32), String> {
    open_capture_into(worker.state.clone(), worker.generation, worker.live.clone())
}

/// The device open with its own attempt state, so a stale worker and its callbacks cannot touch
/// the state of the take that replaced it.
fn open_capture_into(state: Arc<CaptureState>, generation: u64, live: Arc<AtomicU64>) -> Result<(cpal::Stream, u32), String> {
    let dev = cpal::default_host().default_input_device().ok_or_else(|| "no microphone".to_string())?;
    let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
    let rate = cfg.sample_rate().0;
    let channels = cfg.channels() as usize;
    if !(8_000..=192_000).contains(&rate) {
        return Err(format!("microphone sample rate {rate} is not supported"));
    }
    if channels == 0 {
        return Err("the microphone reports no channels".to_string());
    }
    let config: cpal::StreamConfig = cfg.clone().into();
    let cap = max_samples_for(cfg.sample_rate().0);
    let err_state = state.clone();
    let err = move |e: cpal::StreamError| {
        if live.load(Ordering::Relaxed) != generation {
            return;
        }
        // Every stream error is terminal for the take: the backend may use BackendSpecific for a
        // lost device, and saving without narration would hide the loss.
        err_state.dead.store(true, Ordering::Relaxed);
        if let Ok(mut at) = err_state.ended_at.try_lock()
            && at.is_none()
        {
            *at = Some(std::time::Instant::now());
        }
        keep_stream_error(&err_state.error, &e);
    };
    // The rate must be visible before the stream exists: some backends start a worker inside
    // `build_input_stream`, before `play()`.
    state.buf.lock().unwrap_or_else(PoisonError::into_inner).rate = rate;
    // `try_lock` keeps the realtime callback non-blocking on the buffer. A callback that loses
    // the race parks its frames in the shared pending buffer, which the next callback and every
    // drain take, so frames stay with the slide they were captured on instead of shifting.
    macro_rules! capture_stream {
        ($sample:ty) => {{
            let data_state = state.clone();
            dev.build_input_stream(
                &config,
                move |data: &[$sample], _| {
                    let all: Vec<f32> = data.iter().map(|s| s.to_sample::<f32>()).collect();
                    data_state.publish(&all, channels, cap);
                },
                err,
                None,
            )
        }};
    }
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::I8 => capture_stream!(i8),
        cpal::SampleFormat::I16 => capture_stream!(i16),
        cpal::SampleFormat::I24 => capture_stream!(cpal::I24),
        cpal::SampleFormat::I32 => capture_stream!(i32),
        cpal::SampleFormat::I64 => capture_stream!(i64),
        cpal::SampleFormat::U8 => capture_stream!(u8),
        cpal::SampleFormat::U16 => capture_stream!(u16),
        cpal::SampleFormat::U32 => capture_stream!(u32),
        cpal::SampleFormat::U64 => capture_stream!(u64),
        cpal::SampleFormat::F32 => capture_stream!(f32),
        cpal::SampleFormat::F64 => capture_stream!(f64),
        other => return Err(format!("unsupported microphone format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, rate))
}

impl CpalIn {
    fn report(&self) {
        self.state.report();
    }
}

/// The capture state one worker owns, together with its attempt's generation. All mutable
/// capture state lives in `state`, fresh per start, so a stale worker can only touch its own.
struct WorkerState {
    state: Arc<CaptureState>,
    generation: u64,
    live: Arc<AtomicU64>,
}

impl WorkerState {
    fn is_current(&self) -> bool {
        self.live.load(Ordering::Relaxed) == self.generation
    }

    fn report(&self) {
        self.state.report();
    }
}

impl MicIn for CpalIn {
    fn start(&mut self) -> Result<(), String> {
        self.stop();
        // A fresh attempt state: no late worker or callback from an earlier start can change
        // this take's rate, samples, dropped flag or failure state.
        let state = Arc::new(CaptureState::default());
        self.state = state.clone();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.live.store(generation, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(1);
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_stop = stop.clone();
        // The worker needs the capture parameters, not the whole mic: the UI-side `stop`,
        // `startup` and `worker` handles stay with the new take while a detached worker from
        // an older attempt may still be inside `open()`.
        let this = WorkerState { state, generation, live: self.live.clone() };
        let handle = std::thread::Builder::new()
            .name("deckcraft-mic".into())
            .spawn(move || {
                // The device open runs on the worker: a stale attempt that was detached while
                // still opening must not hand its stream to the take that replaced it.
                let opened = open_capture(&this);
                match opened {
                    Ok((stream, _rate)) => {
                        // A take that started after this worker was detached owns the buffer
                        // now: a late success must not feed it samples. (The rate is already
                        // published by `open_capture_into` before `play()`.)
                        if !this.is_current() {
                            drop(stream);
                            return;
                        }
                        // The device is open: stop() may join this worker promptly from now on.
                        let _ = tx.send(Ok(()));
                        let (lock, cv) = &*worker_stop;
                        let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        while !*done {
                            done = cv.wait(done).unwrap_or_else(PoisonError::into_inner);
                        }
                        drop(done);
                        drop(stream);
                        // Only the current take's error slot is ours: a stale worker must not
                        // drain the take that replaced it.
                        if this.is_current() {
                            this.report();
                        }
                    }
                    Err(e) => {
                        // Same rule for a late failure: it must not fail the take that
                        // replaced this attempt.
                        if !this.is_current() {
                            let _ = tx.send(Err(e));
                            return;
                        }
                        this.state.dead.store(true, Ordering::Relaxed);
                        keep_stream_error(&this.state.error, &e);
                        let _ = tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| format!("couldn't start the microphone thread: {e}"))?;
        // The worker reports through `failure()`; the UI thread never waits on a device open or a
        // permission prompt.
        self.startup = Some(rx);
        self.stop = Some(stop);
        self.worker = Some(handle);
        Ok(())
    }

    fn take(&mut self) -> (u32, Vec<f32>) {
        let state = self.state.clone();
        let (rate, samples, _, _) = state.take_segment();
        (rate, samples)
    }

    fn captured(&self) -> usize {
        self.state.buf.lock().unwrap_or_else(PoisonError::into_inner).len
    }

    fn dropped(&self) -> bool {
        self.state.dropped.load(Ordering::Relaxed)
    }

    fn buffered_seconds(&self) -> Option<f64> {
        let g = self.state.buf.lock().unwrap_or_else(PoisonError::into_inner);
        (g.written > 0 && g.rate > 0).then(|| g.written as f64 / f64::from(g.rate))
    }

    fn drain(&mut self) -> MicDrain {
        let state = self.state.clone();
        // One segment boundary: the buffer and the frames parked for it are taken together, so a
        // later callback cannot move those frames into the reset buffer.
        let (rate, samples, written, dropped) = state.take_segment();
        let seconds = (written > 0 && rate > 0).then(|| written as f64 / f64::from(rate));
        let ended_ago = state.ended_at.lock().ok().and_then(|at| at.map(|t| t.elapsed().as_secs_f64()));
        MicDrain { rate, samples, seconds, dropped, ended_ago }
    }

    fn failure(&self) -> Option<String> {
        self.state.failure()
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let (lock, cv) = &*stop;
            *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
            cv.notify_all();
        }
        // The worker may still be opening the device (enumeration or a permission prompt):
        // joining unconditionally would block the UI. Once the handshake reported, the worker
        // is past `open()` and the join returns promptly; before that, detach and let the stop
        // flag end it when `open()` returns.
        let starting = self.startup.as_ref().is_some_and(|rx| matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        if starting {
            // The detached worker is now stale: publish a fresh generation so its late open,
            // success, failure, stream errors and exit report cannot touch the next take.
            self.generation = self.generation.wrapping_add(1);
            self.live.store(self.generation, Ordering::Relaxed);
            self.startup = None;
            let _ = self.worker.take();
        } else if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.report();
        {
            let mut g = self.state.buf.lock().unwrap_or_else(PoisonError::into_inner);
            g.chunks.clear();
            g.len = 0;
            g.written = 0;
        }
    }
}

impl AudioOut for CpalOut {
    fn start(&mut self, mut fill: Box<dyn FnMut(&mut [f32], usize, u32) + Send>) -> Result<(), String> {
        self.stop();
        let dev = cpal::default_host().default_output_device().ok_or("no audio output device")?;
        let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
        let channels = cfg.channels() as usize;
        let rate = cfg.sample_rate().0;
        let config: cpal::StreamConfig = cfg.clone().into();
        let slot = self.error.clone();
        let dead = Arc::new(AtomicBool::new(false));
        self.dead = dead.clone();
        let err = move |e: cpal::StreamError| {
            if matches!(e, cpal::StreamError::DeviceNotAvailable) {
                dead.store(true, Ordering::Relaxed);
            }
            keep_stream_error(&slot, &e);
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_output_stream(&config, move |buf: &mut [f32], _| fill(buf, channels, rate), err, None),
            cpal::SampleFormat::I16 => {
                let mut tmp = Vec::new();
                dev.build_output_stream(
                    &config,
                    move |buf: &mut [i16], _| {
                        tmp.resize(buf.len(), 0.0);
                        fill(&mut tmp, channels, rate);
                        for (o, s) in buf.iter_mut().zip(&tmp) {
                            *o = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                        }
                    },
                    err,
                    None,
                )
            }
            other => return Err(format!("unsupported sample format {other:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        self.stream = Some(stream);
        Ok(())
    }

    fn stop(&mut self) {
        self.stream = None;
        self.report();
    }

    fn failure(&mut self) -> Option<String> {
        if !self.dead.swap(false, Ordering::Relaxed) {
            return None;
        }
        Some(take_stream_error(&self.error).unwrap_or_else(|| "the audio device is no longer available".to_string()))
    }
}
