//! CPAL's Web Audio device pulls samples from the same player that clocks the video.
//! Keep the stream alive only while the player requests it. In particular, opening
//! a deck must not open an audio context before the first playback request.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use deckcraft_media::AudioOut;

#[derive(Default)]
pub(crate) struct WebAudio {
    stream: Option<cpal::Stream>,
    failed: Arc<AtomicBool>,
}

impl AudioOut for WebAudio {
    fn start(&mut self, mut fill: Box<dyn FnMut(&mut [f32], usize, u32) + Send>) -> Result<(), String> {
        self.stop();
        let device = cpal::default_host().default_output_device().ok_or("Web Audio is unavailable")?;
        // Web Audio buffers are always f32. Use the device's channel count and sample rate.
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let channels = usize::from(config.channels());
        let rate = config.sample_rate();
        let failed = Arc::new(AtomicBool::new(false));
        self.failed = failed.clone();
        let stream = device
            .build_output_stream(
                config.into(),
                move |samples: &mut [f32], _| fill(samples, channels, rate),
                move |_| failed.store(true, Ordering::Relaxed),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        self.stream = Some(stream);
        Ok(())
    }

    fn stop(&mut self) {
        self.stream = None;
    }

    fn failure(&mut self) -> Option<String> {
        self.failed.swap(false, Ordering::Relaxed).then(|| "Web Audio stream failed".to_owned())
    }
}
