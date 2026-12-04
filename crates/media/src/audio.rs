//! Audio decoding to interleaved f32 PCM.
//!
//! Opus (Ogg, WebM / Matroska) uses our own decoder; everything else — MP3, AAC (M4A / MP4 / MOV /
//! ADTS), ALAC, FLAC, WAV, AIFF, CAF, Vorbis, PCM in MP4 / Matroska — goes through symphonia
//! (MPL-2.0, used unmodified), with gapless trimming on.

use std::io::Cursor;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, Track};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::{Bytes, Container, MediaError, Result};

/// Decoded audio: interleaved f32 samples in −1..1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

const MAX_PCM_SAMPLES: usize = 64 * 1024 * 1024;

impl Pcm {
    /// Sample frames (samples per channel).
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1) as usize
    }
    pub fn duration(&self) -> f64 {
        self.frames() as f64 / self.rate.max(1) as f64
    }
    /// Sample `frame` of channel `ch` (0 past the end).
    pub fn at(&self, frame: usize, ch: usize) -> f32 {
        let c = self.channels.max(1) as usize;
        self.samples.get(frame * c + ch.min(c - 1)).copied().unwrap_or(0.0)
    }
    /// Root-mean-square level over all samples.
    pub fn rms(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        (self.samples.iter().map(|s| s * s).sum::<f32>() / self.samples.len() as f32).sqrt()
    }

    fn push_planar(planes: &[Vec<f32>], out: &mut Vec<f32>) {
        let n = planes.iter().map(Vec::len).min().unwrap_or(0);
        let remaining = MAX_PCM_SAMPLES.saturating_sub(out.len());
        let to_push = n.min(remaining / planes.len().max(1));
        out.reserve(to_push * planes.len());
        for i in 0..to_push {
            for p in planes {
                out.push(p[i]);
            }
        }
    }
}

/// Bytes as a symphonia source without copying them.
struct Shared(Bytes);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Decode the audio of `bytes` (an audio file, or the audio track of a video) to PCM.
pub fn decode(bytes: &Bytes) -> Result<Pcm> {
    match Container::sniff(bytes) {
        Container::Asf => Err(MediaError::Unsupported("Windows Media Audio (WMA)".into())),
        Container::Ogg => match decode_ogg_opus(bytes) {
            Some(r) => r,
            None => contained(|| decode_symphonia(bytes, "ogg")),
        },
        Container::Matroska => match decode_mkv_opus(bytes) {
            Some(r) => r,
            None => contained(|| decode_symphonia(bytes, "mkv")),
        },
        Container::Mp4 | Container::Unknown | Container::Mp3 if !crate::mp4guard::probe_fits(bytes) => {
            Err(MediaError::Corrupt("the MP4's sample tables do not fit the file".into()))
        }
        c => contained(|| decode_symphonia(bytes, c.name())),
    }
}

/// The most samples [`wav_mono`] writes at 48 kHz: ten minutes. Narration is resampled to this rate
/// before it is written, so this is the largest WAV a take produces.
pub const MAX_WAV_SAMPLES: usize = 48_000 * 60 * 10;

/// The most samples [`wav_mono`] writes at `rate`: ten minutes. A higher device rate must not
/// shorten the take (the old fixed 48 kHz cap cut a 96 kHz take at five minutes).
fn max_wav_samples(rate: u32) -> usize {
    (rate as usize).saturating_mul(60 * 10)
}

/// 16-bit mono PCM WAV. Samples outside −1..1 are clamped; non-finite samples are silence.
/// At most ten minutes ([`max_wav_samples`]) are written.
pub fn wav_mono(rate: u32, samples: &[f32]) -> std::result::Result<Vec<u8>, String> {
    if !(8_000..=192_000).contains(&rate) {
        return Err(format!("sample rate {rate} is out of range"));
    }
    let n = samples.len().min(max_wav_samples(rate));
    let data_len = n.checked_mul(2).ok_or_else(|| "audio is too long".to_string())?;
    let riff = 36usize.checked_add(data_len).ok_or_else(|| "audio is too long".to_string())?;
    if riff > u32::MAX as usize {
        return Err("audio is too long".into());
    }
    let mut b = Vec::with_capacity(44 + data_len);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(riff as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&rate.saturating_mul(2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data_len as u32).to_le_bytes());
    for s in samples.iter().take(n) {
        let x = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        let q = (x * 32767.0).round() as i16;
        b.extend_from_slice(&q.to_le_bytes());
    }
    Ok(b)
}

/// Ogg Opus with our decoder; `None` when the file holds no Opus stream.
fn decode_ogg_opus(bytes: &Bytes) -> Option<Result<Pcm>> {
    let src: &[u8] = bytes;
    let file = craft_media::ogg::open(src).ok()?;
    let s = file.stream_of(craft_media::ogg::Codec::Opus)?;
    let stream = file.streams.get(s)?;
    Some((|| {
        let head = stream.headers.first().ok_or(MediaError::Corrupt("Opus header missing".into()))?;
        let mut dec = craft_audio::opus::Decoder::new(head).map_err(|e| MediaError::Corrupt(e.to_string()))?;
        dec.set_trim_pre_skip(true);
        let channels = dec.channels() as u16;
        let timing = craft_media::ogg::OpusTiming::of(stream, dec.pre_skip() as u32);
        let mut out = Vec::new();
        for i in 0..stream.packets.len() {
            if MAX_PCM_SAMPLES.saturating_sub(out.len()) < channels.max(1) as usize {
                break;
            }
            let Ok(p) = file.read_packet(src, s, i) else { continue };
            if p.is_empty() {
                continue;
            }
            match dec.decode(Some(&p)) {
                Ok(planes) => Pcm::push_planar(&planes, &mut out),
                Err(e) => log::debug!("opus packet {i}: {e}"),
            }
        }
        // End trimming (RFC 7845 §4.5).
        // the timing saturates on a hostile granule, so this product must too
        let total = usize::try_from(timing.total).unwrap_or(0).saturating_mul(channels.max(1) as usize);
        if total > 0 && total < out.len() {
            out.truncate(total);
        }
        Ok(Pcm { rate: 48_000, channels, samples: out })
    })())
}

/// WebM / Matroska Opus with our decoder; `None` when there is no Opus track.
fn decode_mkv_opus(bytes: &Bytes) -> Option<Result<Pcm>> {
    let src: &[u8] = bytes;
    let file = craft_media::matroska::open(src).ok()?;
    let (ti, head) = file.tracks.iter().enumerate().find_map(|(i, t)| match &t.codec {
        craft_media::matroska::Codec::Opus { head } => Some((i, head.clone())),
        _ => None,
    })?;
    Some((|| {
        let mut dec = craft_audio::opus::Decoder::new(&head).map_err(|e| MediaError::Corrupt(e.to_string()))?;
        dec.set_trim_pre_skip(true);
        let channels = dec.channels() as u16;
        let mut out = Vec::new();
        let n = file.tracks.get(ti).map(|t| t.samples.len()).unwrap_or(0);
        for i in 0..n {
            if MAX_PCM_SAMPLES.saturating_sub(out.len()) < channels.max(1) as usize {
                break;
            }
            let Ok(p) = file.read_sample(src, ti, i) else { continue };
            if p.is_empty() {
                continue;
            }
            match dec.decode(Some(&p)) {
                Ok(planes) => Pcm::push_planar(&planes, &mut out),
                Err(e) => log::debug!("opus packet {i}: {e}"),
            }
        }
        Ok(Pcm { rate: 48_000, channels, samples: out })
    })())
}

fn sym_err(e: SymError) -> MediaError {
    match e {
        SymError::Unsupported(what) => MediaError::Unsupported(what.to_string()),
        other => MediaError::Corrupt(other.to_string()),
    }
}

/// Runs symphonia, whose demuxers can panic on damaged files (Matroska's EBML reader asserts
/// its position, for one): the panic becomes a corrupt-file error instead of ending the app.
fn contained<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(MediaError::Corrupt("the audio could not be read".into())))
}

/// Demux errors in a row after which a file is taken to have no more audio.
const MAX_DEMUX_ERRORS: u32 = 64;

fn decode_symphonia(bytes: &Bytes, ext: &str) -> Result<Pcm> {
    decode_symphonia_capped(bytes, ext, MAX_PCM_SAMPLES)
}

/// The track playback decodes, with its decoder: the first one a decoder can be made for (a
/// video's audio track follows its video track). The duration probe measures the same track.
fn playable_track(tracks: &[Track]) -> Option<(u32, Box<dyn Decoder>)> {
    let codecs = symphonia::default::get_codecs();
    tracks
        .iter()
        .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .find_map(|t| codecs.make(&t.codec_params, &DecoderOptions::default()).ok().map(|d| (t.id, d)))
}

/// [`decode_symphonia`] stopping once `max_samples` samples have been decoded.
fn decode_symphonia_capped(bytes: &Bytes, ext: &str, max_samples: usize) -> Result<Pcm> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(Shared(bytes.clone()))), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    match ext {
        "unknown" => {}
        "mp4" => {
            hint.with_extension("mp4");
        }
        e => {
            hint.with_extension(e);
        }
    }
    let opts = FormatOptions { enable_gapless: true, ..Default::default() };
    let probed = symphonia::default::get_probe().format(&hint, mss, &opts, &MetadataOptions::default()).map_err(|e| match e {
        SymError::Unsupported(_) => MediaError::Unsupported("this audio format".into()),
        other => sym_err(other),
    })?;
    let mut format = probed.format;
    let (track_id, mut decoder) = playable_track(format.tracks()).ok_or(MediaError::Missing("audio track we can decode"))?;
    let mut out: Vec<f32> = Vec::new();
    let mut rate = 0;
    let mut channels = 0u16;
    let mut buf: Option<SampleBuffer<f32>> = None;
    // A damaged file can make the demuxer report the same error forever without moving on.
    let mut demux_errors = 0u32;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => {
                demux_errors = 0;
                p
            }
            Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => break,
            Err(SymError::DecodeError(e)) => {
                log::debug!("audio demux: {e}");
                demux_errors += 1;
                if demux_errors > MAX_DEMUX_ERRORS {
                    break;
                }
                continue;
            }
            Err(e) => {
                if out.is_empty() {
                    return Err(sym_err(e));
                }
                break;
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let ch = spec.channels.count() as u16;
                if rate == 0 {
                    rate = spec.rate;
                    channels = ch;
                }
                if ch != channels || decoded.frames() == 0 {
                    continue;
                }
                let need = decoded.capacity() as u64;
                if buf.as_ref().is_none_or(|b| (b.capacity() as u64) < need * ch as u64) {
                    buf = Some(SampleBuffer::<f32>::new(need, spec));
                }
                if let Some(b) = buf.as_mut() {
                    b.copy_interleaved_ref(decoded);
                    // stop at the cap with whole frames, keeping what fits, like the Opus paths
                    let room = max_samples.saturating_sub(out.len());
                    let s = b.samples();
                    if s.len() > room {
                        let fit = room - room % (ch.max(1) as usize);
                        out.extend_from_slice(s.get(..fit).unwrap_or_default());
                        break;
                    }
                    out.extend_from_slice(s);
                }
            }
            Err(SymError::DecodeError(e)) => log::debug!("audio decode: {e}"),
            Err(SymError::IoError(_)) => continue,
            Err(e) => {
                if out.is_empty() {
                    return Err(sym_err(e));
                }
                break;
            }
        }
    }
    if rate == 0 {
        return Err(MediaError::Corrupt("no audio could be decoded".into()));
    }
    Ok(Pcm { rate, channels: channels.max(1), samples: out })
}

/// Sample rate, channels and frame count from symphonia's container probe (no decoding).
pub(crate) fn probe_symphonia(bytes: &Bytes, ext: &str) -> Option<(String, u32, u16, Option<u64>)> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(Shared(bytes.clone()))), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if ext != "unknown" {
        hint.with_extension(ext);
    }
    let opts = FormatOptions { enable_gapless: true, ..Default::default() };
    let probed = symphonia::default::get_probe().format(&hint, mss, &opts, &MetadataOptions::default()).ok()?;
    let codecs = symphonia::default::get_codecs();
    let t = probed.format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL)?;
    let p = &t.codec_params;
    let name = codecs.get_codec(p.codec).map(|d| d.short_name.to_string()).unwrap_or_else(|| "unknown".into());
    Some((name, p.sample_rate.unwrap_or(0), p.channels.map(|c| c.count() as u16).unwrap_or(0), p.n_frames))
}

/// Length in milliseconds of the track playback decodes, summed from its packet durations: the
/// file is demuxed but not decoded. `None` when the demuxer reports no durations.
pub(crate) fn demux_duration_ms(bytes: &Bytes, ext: &str) -> Option<u64> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mss = MediaSourceStream::new(Box::new(Cursor::new(Shared(bytes.clone()))), MediaSourceStreamOptions::default());
        let mut hint = Hint::new();
        if ext != "unknown" {
            hint.with_extension(ext);
        }
        let opts = FormatOptions { enable_gapless: true, ..Default::default() };
        let mut format = symphonia::default::get_probe().format(&hint, mss, &opts, &MetadataOptions::default()).ok()?.format;
        let (id, _) = playable_track(format.tracks())?;
        let tb = format.tracks().iter().find(|t| t.id == id)?.codec_params.time_base?;
        let mut ticks = 0u64;
        let mut errors = 0u32;
        loop {
            match format.next_packet() {
                Ok(p) => {
                    errors = 0;
                    if p.track_id() == id {
                        ticks = ticks.saturating_add(p.dur);
                    }
                }
                Err(SymError::DecodeError(_)) => {
                    errors += 1;
                    if errors > MAX_DEMUX_ERRORS {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        if ticks == 0 {
            return None;
        }
        let t = tb.calc_time(ticks);
        Some(t.seconds.saturating_mul(1000).saturating_add((t.frac * 1000.0).round() as u64))
    }))
    .ok()
    .flatten()
}

/// Interleaved PCM resampled (linear) to `rate`.
pub fn resample(pcm: &Pcm, rate: u32) -> Pcm {
    if pcm.rate == rate || pcm.rate == 0 || rate == 0 {
        return pcm.clone();
    }
    let c = pcm.channels.max(1) as usize;
    let samples = resample_interleaved(pcm.rate, c, &pcm.samples, rate);
    Pcm { rate, channels: pcm.channels, samples }
}

/// Interleaved `f32` samples resampled (linear) to `rate` without cloning the take: the
/// narration save path holds a slice of the recorded buffer, so the `Pcm`-taking [`resample`]
/// would copy it first. `from` is the take's own rate, `channels` its layout.
pub fn resample_samples(from: u32, channels: u16, samples: &[f32], rate: u32) -> Pcm {
    if from == rate || from == 0 || rate == 0 {
        return Pcm { rate, channels, samples: samples.to_vec() };
    }
    let c = channels.max(1) as usize;
    let out = resample_interleaved(from, c, samples, rate);
    Pcm { rate, channels, samples: out }
}

/// The linear resample of `samples` (interleaved, `channels` per frame) from `from` to `rate`.
fn resample_interleaved(from: u32, channels: usize, samples: &[f32], rate: u32) -> Vec<f32> {
    let n_in = samples.len() / channels.max(1);
    let n_out = (n_in as u64 * rate as u64 / from as u64) as usize;
    let step = from as f64 / rate as f64;
    let mut out = Vec::with_capacity(n_out * channels);
    for i in 0..n_out {
        let x = i as f64 * step;
        let k = x as usize;
        let f = (x - k as f64) as f32;
        for ch in 0..channels {
            let a = samples.get(k * channels + ch).copied().unwrap_or(0.0);
            let b = if k + 1 < n_in { samples.get((k + 1) * channels + ch).copied().unwrap_or(a) } else { a };
            out.push(a + (b - a) * f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wav_cap_is_ten_minutes_at_the_recording_rate() {
        assert_eq!(max_wav_samples(48_000), MAX_WAV_SAMPLES);
        assert_eq!(max_wav_samples(8_000), 4_800_000);
        // A 96 kHz device reaches ten minutes only at 57.6M samples; the fixed 48 kHz cap stopped
        // at half that.
        assert_eq!(max_wav_samples(96_000), 57_600_000);
        assert_eq!(max_wav_samples(192_000), 115_200_000);
    }

    #[test]
    fn resample_keeps_duration_and_shape() {
        let pcm = Pcm { rate: 100, channels: 1, samples: (0..100).map(|i| i as f32 / 100.0).collect() };
        let r = resample(&pcm, 200);
        assert_eq!(r.frames(), 200);
        assert!((r.duration() - 1.0).abs() < 1e-9);
        assert!((r.at(101, 0) - 0.505).abs() < 1e-3);
    }
    /// The narration save path converts a slice of the recorded buffer: the borrowing entry
    /// point must resample exactly like [`resample`] without the caller cloning the take first.
    #[test]
    fn resample_samples_matches_resample_without_an_owned_pcm() {
        let owned = Pcm { rate: 100, channels: 1, samples: (0..100).map(|i| i as f32 / 100.0).collect() };
        let borrowed = resample_samples(100, 1, &owned.samples, 200);
        let expected = resample(&owned, 200);
        assert_eq!(borrowed.rate, expected.rate);
        assert_eq!(borrowed.channels, expected.channels);
        assert_eq!(borrowed.samples, expected.samples);
        let same = resample_samples(100, 1, &owned.samples, 100);
        assert_eq!(same.samples, owned.samples, "a matching rate keeps the samples");
    }

    /// A long decode stops at the sample cap and keeps what it has, like the Opus paths, so audio
    /// past the cap still plays (up to the cap) instead of failing.
    #[test]
    fn decode_stops_at_the_sample_cap() {
        let b: Bytes = std::sync::Arc::new(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tone.aac")).unwrap_or_default());
        let full = decode_symphonia_capped(&b, "aac", usize::MAX).unwrap();
        let capped = decode_symphonia_capped(&b, "aac", 1001).unwrap();
        assert!(full.samples.len() > 1001, "the fixture is longer than the cap");
        assert!(!capped.samples.is_empty() && capped.samples.len() <= 1001, "{}", capped.samples.len());
        assert_eq!(capped.samples.len() % capped.channels as usize, 0, "whole frames only");
        assert_eq!(capped.samples[..], full.samples[..capped.samples.len()], "the start is kept as decoded");
    }

    /// The duration is measured on the track playback decodes: the first one a decoder can be made
    /// for, not the first one with any codec.
    #[test]
    fn duration_and_playback_pick_the_same_track() {
        use symphonia::core::audio::Channels;
        use symphonia::core::codecs::{CODEC_TYPE_AAC, CODEC_TYPE_OPUS, CodecParameters};
        let stereo = Channels::FRONT_LEFT | Channels::FRONT_RIGHT;
        let mut opus = CodecParameters::new();
        opus.for_codec(CODEC_TYPE_OPUS).with_sample_rate(48_000).with_channels(stereo);
        let mut aac = CodecParameters::new();
        aac.for_codec(CODEC_TYPE_AAC).with_sample_rate(44_100).with_channels(stereo);
        let tracks = [Track::new(1, opus), Track::new(2, aac)];
        // the first track has a codec but no decoder in this build (Symphonia has no Opus decoder)
        assert_ne!(tracks[0].codec_params.codec, CODEC_TYPE_NULL);
        assert_eq!(playable_track(&tracks).map(|(id, _)| id), Some(2));
    }

    #[test]
    fn demux_duration_matches_decoded_length() {
        let b: Bytes = std::sync::Arc::new(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tone.aac")).unwrap_or_default());
        let ms = demux_duration_ms(&b, "aac").unwrap_or(0) as i64;
        assert!((ms - 500).abs() <= 60, "{ms} ms");
    }

    #[test]
    fn wma_is_reported_unsupported() {
        let mut b = crate::ASF_HEADER.to_vec();
        b.extend_from_slice(&[0; 64]);
        assert!(matches!(decode(&std::sync::Arc::new(b)), Err(MediaError::Unsupported(_))));
    }
}
