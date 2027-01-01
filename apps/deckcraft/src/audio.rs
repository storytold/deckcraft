//! cpal audio devices: output for media playback and the microphone for Record ▸ Audio.
//!
//! The output device pulls mixed samples from the `deckcraft_media::Player`, which makes it the
//! playback clock video frames follow. The microphone runs the same way: a worker thread owns the
//! input stream and its callback appends mono samples, so neither the app nor the UI thread ever
//! runs the device loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use deckcraft_media::{AudioOut, MicIn};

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

#[derive(Default)]
struct Capture {
    rate: u32,
    samples: Vec<f32>,
    /// Samples the device dropped after the buffer filled since the last `take`.
    dropped: usize,
}

/// One microphone attempt's own capture state. A detached worker from an older attempt can only
/// ever touch its own state, never the take that replaced it.
struct Attempt {
    buf: Mutex<Capture>,
    error: ErrorSlot,
    /// The device went away while capturing: the take ends, unlike a single dropped buffer.
    dead: AtomicBool,
    /// The buffer hit its cap and later samples were dropped: `take` cannot see them.
    dropped: AtomicBool,
}

impl Attempt {
    fn new() -> Arc<Self> {
        Arc::new(Attempt {
            buf: Mutex::new(Capture::default()),
            error: Arc::new(Mutex::new(None)),
            dead: AtomicBool::new(false),
            dropped: AtomicBool::new(false),
        })
    }

    fn report(&self) {
        if let Some(e) = take_stream_error(&self.error) {
            log::warn!("microphone stream error: {e}");
        }
    }
}

type StopSignal = Arc<(Mutex<bool>, Condvar)>;

/// The default input device. A worker thread owns the stream, so opening the device and the
/// realtime capture never run on the UI thread; the callback appends mono f32 and the UI drains it.
#[derive(Default)]
pub struct CpalIn {
    /// The current attempt. `None` while stopped or before the first start.
    state: Option<Arc<Attempt>>,
    /// The worker's start handshake: `Ok` once the stream is running, `Err` when it failed to
    /// open. `stop` reads it so a running stream is joined and only one still opening is
    /// detached; failures also reach the UI through `failure()`.
    startup: Option<mpsc::Receiver<Result<(), String>>>,
    stop: Option<StopSignal>,
    worker: Option<JoinHandle<()>>,
}

/// Open the default input device and start capturing into this attempt's buffer. Runs on the
/// worker, so a slow device or permission prompt never blocks the UI thread.
fn open_capture(state: Arc<Attempt>, stop: StopSignal) -> Result<(cpal::Stream, u32), String> {
    let dev = cpal::default_host().default_input_device().ok_or_else(|| "no microphone".to_string())?;
    let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
    let rate = cfg.sample_rate();
    let channels = cfg.channels() as usize;
    if !(8_000..=192_000).contains(&rate) {
        return Err(format!("microphone sample rate {rate} is not supported"));
    }
    if channels == 0 {
        return Err("the microphone reports no channels".to_string());
    }
    let config: cpal::StreamConfig = cfg.clone().into();
    let cap = max_samples_for(rate);
    let err_state = state.clone();
    let err = move |e: cpal::Error| {
        if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable) {
            err_state.dead.store(true, Ordering::Release);
        }
        keep_stream_error(&err_state.error, &e);
    };
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => {
            let cb_state = state.clone();
            let mut spill: Vec<f32> = Vec::new();
            dev.build_input_stream(
                config,
                move |data: &[f32], _| {
                    spill.extend_from_slice(data);
                    if let Ok(mut g) = cb_state.buf.try_lock() {
                        let all = std::mem::take(&mut spill);
                        let frames = all.len() / channels.max(1);
                        let fits = frames.min(cap.saturating_sub(g.samples.len()));
                        if fits < frames {
                            cb_state.dropped.store(true, Ordering::Release);
                        }
                        g.dropped = g.dropped.saturating_add(frames - fits);
                        push_mono(&mut g.samples, &all, channels, cap);
                    }
                },
                err,
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let cb_state = state.clone();
            let mut spill: Vec<f32> = Vec::new();
            dev.build_input_stream(
                config,
                move |data: &[i16], _| {
                    spill.extend(data.iter().map(|s| *s as f32 / i16::MAX as f32));
                    if let Ok(mut g) = cb_state.buf.try_lock() {
                        let all = std::mem::take(&mut spill);
                        let frames = all.len() / channels.max(1);
                        let fits = frames.min(cap.saturating_sub(g.samples.len()));
                        if fits < frames {
                            cb_state.dropped.store(true, Ordering::Release);
                        }
                        g.dropped = g.dropped.saturating_add(frames - fits);
                        push_mono(&mut g.samples, &all, channels, cap);
                    }
                },
                err,
                None,
            )
        }
        other => return Err(format!("unsupported microphone format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    // Coordinate playback with cancellation: Stop sets the flag under this lock, so after Stop
    // returns an opening worker cannot begin playback. The lock is never held across open().
    let gate = stop.0.lock().unwrap_or_else(PoisonError::into_inner);
    if *gate {
        drop(stream);
        return Err("microphone capture was stopped".to_string());
    }
    // The rate must be visible before callbacks can publish samples: a callback plus a UI
    // tick between `play()` and the assignment would hand `take()` samples with rate 0,
    // which `Recorder::tick` discards and the take loses its beginning.
    state.buf.lock().unwrap_or_else(PoisonError::into_inner).rate = rate;
    stream.play().map_err(|e| e.to_string())?;
    drop(gate);
    Ok((stream, rate))
}

impl MicIn for CpalIn {
    fn start(&mut self) -> Result<(), String> {
        self.stop();
        let state = Attempt::new();
        self.state = Some(state.clone());
        let (tx, rx) = mpsc::sync_channel(1);
        let stop: StopSignal = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_stop = stop.clone();
        let worker_state = state.clone();
        let handle = match std::thread::Builder::new().name("deckcraft-mic".into()).spawn(move || {
            let opened = open_capture(worker_state.clone(), worker_stop.clone());
            match opened {
                Ok((stream, _rate)) => {
                    // Report the open before waiting: `stop` joins a stream that is running and
                    // detaches only one still opening.
                    let _ = tx.send(Ok(()));
                    let (lock, cv) = &*worker_stop;
                    let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*done {
                        done = cv.wait(done).unwrap_or_else(PoisonError::into_inner);
                    }
                    drop(done);
                    drop(stream);
                    worker_state.report();
                }
                Err(e) => {
                    let cancelled = *worker_stop.0.lock().unwrap_or_else(PoisonError::into_inner);
                    if !cancelled {
                        worker_state.dead.store(true, Ordering::Release);
                        keep_stream_error(&worker_state.error, &e);
                    }
                    let _ = tx.send(Err(e));
                }
            }
        }) {
            Ok(handle) => handle,
            Err(e) => {
                self.state = None;
                return Err(format!("couldn't start the microphone thread: {e}"));
            }
        };
        self.startup = Some(rx);
        self.stop = Some(stop);
        self.worker = Some(handle);
        Ok(())
    }

    fn take(&mut self) -> (u32, Vec<f32>) {
        let Some(state) = &self.state else {
            return (0, Vec::new());
        };
        let mut g = state.buf.lock().unwrap_or_else(PoisonError::into_inner);
        let rate = g.rate;
        let samples = std::mem::take(&mut g.samples);
        g.dropped = 0;
        (rate, samples)
    }

    fn captured(&self) -> usize {
        self.state.as_ref().map_or(0, |state| state.buf.lock().unwrap_or_else(PoisonError::into_inner).samples.len())
    }

    fn dropped(&self) -> bool {
        self.state.as_ref().is_some_and(|state| state.dropped.load(Ordering::Acquire))
    }

    fn dropped_samples(&self) -> usize {
        self.state.as_ref().map_or(0, |state| state.buf.lock().unwrap_or_else(PoisonError::into_inner).dropped)
    }

    fn failure(&self) -> Option<String> {
        // A startup that failed and a lost device are both failed takes (the worker keeps the
        // reason in the slot, so this is stable across calls).
        let state = self.state.as_ref()?;
        if !state.dead.load(Ordering::Acquire) {
            return None;
        }
        Some(state.error.lock().ok().and_then(|kept| kept.clone()).unwrap_or_else(|| "the microphone is no longer available".to_string()))
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            {
                let (lock, cv) = &*stop;
                *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
                cv.notify_all();
            }
            // The worker may still be opening the device (enumeration or a permission prompt):
            // joining unconditionally would block the UI. Once the handshake reported, the
            // worker is past `open()` and the join returns promptly; before that, detach and let
            // the stop flag end it when `open()` returns.
            let starting = self.startup.as_ref().is_some_and(|rx| matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
            self.startup = None;
            if starting {
                let _ = self.worker.take();
            } else if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
        } else {
            self.startup = None;
            let _ = self.worker.take();
        }
        if let Some(state) = self.state.take() {
            state.report();
            let mut g = state.buf.lock().unwrap_or_else(PoisonError::into_inner);
            g.rate = 0;
            g.samples.clear();
        }
    }
}

impl Drop for CpalIn {
    fn drop(&mut self) {
        // Signal any running or opening worker without waiting for device startup. Explicit Stop
        // still joins a worker that has completed its start handshake.
        if let Some(stop) = self.stop.take() {
            let (lock, cv) = &*stop;
            *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
            cv.notify_all();
        }
        self.startup = None;
        let _ = self.worker.take();
    }
}

impl AudioOut for CpalOut {
    fn start(&mut self, mut fill: Box<dyn FnMut(&mut [f32], usize, u32) + Send>) -> Result<(), String> {
        self.stop();
        let dev = cpal::default_host().default_output_device().ok_or("no audio output device")?;
        let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
        // Some devices prefer 24-bit PCM. Ask for a format the mixer can fill at
        // the same rate and channel count before rejecting the device.
        let cfg = if matches!(cfg.sample_format(), cpal::SampleFormat::F32 | cpal::SampleFormat::I16) {
            cfg
        } else {
            dev.supported_output_configs()
                .map_err(|e| e.to_string())?
                .filter(|range| {
                    range.channels() == cfg.channels() && matches!(range.sample_format(), cpal::SampleFormat::F32 | cpal::SampleFormat::I16)
                })
                .find_map(|range| range.try_with_sample_rate(cfg.sample_rate()))
                .ok_or_else(|| format!("unsupported sample format {:?}", cfg.sample_format()))?
        };
        let channels = cfg.channels() as usize;
        let rate = cfg.sample_rate();
        let config: cpal::StreamConfig = cfg.into();
        let slot = self.error.clone();
        let dead = Arc::new(AtomicBool::new(false));
        self.dead = dead.clone();
        let err = move |e: cpal::Error| {
            if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
                dead.store(true, Ordering::Relaxed);
            }
            keep_stream_error(&slot, &e);
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_output_stream(config, move |buf: &mut [f32], _| fill(buf, channels, rate), err, None),
            cpal::SampleFormat::I16 => {
                let mut tmp = Vec::new();
                dev.build_output_stream(
                    config,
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
