//! Audio decoding to interleaved f32 PCM.
//!
//! Opus (Ogg, WebM / Matroska) uses our own decoder; everything else — MP3, AAC (M4A / MP4 / MOV /
//! ADTS), ALAC, FLAC, WAV, AIFF, CAF, Vorbis, PCM in MP4 / Matroska — goes through symphonia
//! (MPL-2.0, used unmodified), with gapless trimming on.

use std::io::Cursor;

use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions, CODEC_ID_NULL_AUDIO};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, Track};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

use crate::{Bytes, Container, MediaError, Result};

/// Decoded audio: interleaved f32 samples in −1..1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
    /// The decode stopped at the sample limit ([`MAX_PCM_SAMPLES`]): `samples` hold only the start
    /// of the audio and the rest was not decoded.
    pub truncated: bool,
}

/// The most samples a decode keeps, so a long or hostile file can't exhaust memory.
pub const MAX_PCM_SAMPLES: usize = 64 * 1024 * 1024;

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

    /// Interleave `planes` onto `out`, keeping it within `cap` samples; true when frames did not fit.
    fn push_planar(planes: &[Vec<f32>], out: &mut Vec<f32>, cap: usize) -> bool {
        let n = planes.iter().map(Vec::len).min().unwrap_or(0);
        let remaining = cap.saturating_sub(out.len());
        let to_push = n.min(remaining / planes.len().max(1));
        out.reserve(to_push * planes.len());
        for i in 0..to_push {
            for p in planes {
                out.push(p[i]);
            }
        }
        to_push < n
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
        c => {
            crate::mp4guard::check(c, bytes)?;
            contained(|| decode_symphonia(bytes, c.name()))
        }
    }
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
        let mut truncated = false;
        for i in 0..stream.packets.len() {
            if MAX_PCM_SAMPLES.saturating_sub(out.len()) < channels.max(1) as usize {
                truncated = true;
                break;
            }
            let Ok(p) = file.read_packet(src, s, i) else { continue };
            if p.is_empty() {
                continue;
            }
            match dec.decode(Some(&p)) {
                Ok(planes) => truncated |= Pcm::push_planar(&planes, &mut out, MAX_PCM_SAMPLES),
                Err(e) => log::debug!("opus packet {i}: {e}"),
            }
        }
        // End trimming (RFC 7845 §4.5).
        // the timing saturates on a hostile granule, so this product must too
        let total = usize::try_from(timing.total).unwrap_or(0).saturating_mul(channels.max(1) as usize);
        if total > 0 && total <= out.len() {
            out.truncate(total);
            // what did not fit lay past the end the stream declares
            truncated = false;
        }
        Ok(Pcm { rate: 48_000, channels, samples: out, truncated })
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
        let mut truncated = false;
        for i in 0..n {
            // check the room before the read, so no compressed sample past the cap is materialised
            if MAX_PCM_SAMPLES.saturating_sub(out.len()) < channels.max(1) as usize {
                truncated = true;
                break;
            }
            let Ok(p) = file.read_sample(src, ti, i) else { continue };
            if p.is_empty() {
                continue;
            }
            match dec.decode(Some(&p)) {
                Ok(planes) => truncated |= Pcm::push_planar(&planes, &mut out, MAX_PCM_SAMPLES),
                Err(e) => log::debug!("opus packet {i}: {e}"),
            }
        }
        Ok(Pcm { rate: 48_000, channels, samples: out, truncated })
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
fn playable_track(tracks: &[Track]) -> Option<(u32, Box<dyn AudioDecoder>)> {
    let codecs = symphonia::default::get_codecs();
    // Gapless trimming (symphonia 0.6 moved it from the format reader to the decoder).
    let opts = AudioDecoderOptions::default().gapless(true);
    tracks.iter().filter_map(|t| audio_params(t).map(|p| (t.id, p))).find_map(|(id, p)| codecs.make_audio_decoder(p, &opts).ok().map(|d| (id, d)))
}

/// A track's audio codec parameters, unless it isn't audio or its codec is unknown.
fn audio_params(t: &Track) -> Option<&AudioCodecParameters> {
    t.codec_params.as_ref()?.audio().filter(|p| p.codec != CODEC_ID_NULL_AUDIO)
}

/// Symphonia's format reader for `bytes`, guided by the extension `ext` (`"unknown"` for none).
fn open_format(bytes: &Bytes, ext: &str) -> symphonia::core::errors::Result<Box<dyn FormatReader>> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(Shared(bytes.clone()))), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if ext != "unknown" {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
}

/// [`decode_symphonia`] stopping once `max_samples` samples have been decoded.
fn decode_symphonia_capped(bytes: &Bytes, ext: &str, max_samples: usize) -> Result<Pcm> {
    let mut format = open_format(bytes, ext).map_err(|e| match e {
        SymError::Unsupported(_) => MediaError::Unsupported("this audio format".into()),
        other => sym_err(other),
    })?;
    let (track_id, mut decoder) = playable_track(format.tracks()).ok_or(MediaError::Missing("audio track we can decode"))?;
    let mut out: Vec<f32> = Vec::new();
    let mut rate = 0;
    let mut channels = 0u16;
    let mut truncated = false;
    let mut interleaved: Vec<f32> = Vec::new();
    // A damaged file can make the demuxer report the same error forever without moving on.
    let mut demux_errors = 0u32;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => {
                demux_errors = 0;
                p
            }
            Ok(None) => break,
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
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = decoded.spec();
                let ch = spec.channels().count() as u16;
                if rate == 0 {
                    rate = spec.rate();
                    channels = ch;
                }
                if ch != channels || decoded.frames() == 0 {
                    continue;
                }
                decoded.copy_to_vec_interleaved(&mut interleaved);
                // stop at the cap with whole frames, keeping what fits, like the Opus paths, and
                // say the rest was not decoded
                let room = max_samples.saturating_sub(out.len());
                if interleaved.len() > room {
                    let fit = room - room % (ch.max(1) as usize);
                    out.extend_from_slice(interleaved.get(..fit).unwrap_or_default());
                    truncated = true;
                    break;
                }
                out.extend_from_slice(&interleaved);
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
    if truncated {
        log::warn!("audio: stopped decoding at {max_samples} samples; the rest of the clip was not decoded");
    }
    Ok(Pcm { rate, channels: channels.max(1), samples: out, truncated })
}

/// Sample rate, channels and frame count from symphonia's container probe (no decoding).
pub(crate) fn probe_symphonia(bytes: &Bytes, ext: &str) -> Option<(String, u32, u16, Option<u64>)> {
    let format = open_format(bytes, ext).ok()?;
    let codecs = symphonia::default::get_codecs();
    let (t, p) = format.tracks().iter().find_map(|t| audio_params(t).map(|p| (t, p)))?;
    let name = codecs.get_audio_decoder(p.codec).map(|d| d.codec.info.short_name.to_string()).unwrap_or_else(|| "unknown".into());
    Some((name, p.sample_rate.unwrap_or(0), p.channels.as_ref().map(|c| c.count() as u16).unwrap_or(0), t.num_frames))
}

/// Length in milliseconds of the track playback decodes, summed from its packet durations: the
/// file is demuxed but not decoded. `None` when the demuxer reports no durations. Callers must
/// pass [`crate::mp4guard::check`] first: the demuxer reads each sample whole at its `stsz` size.
pub(crate) fn demux_duration_ms(bytes: &Bytes, ext: &str) -> Option<u64> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut format = open_format(bytes, ext).ok()?;
        let (id, _) = playable_track(format.tracks())?;
        let tb = format.tracks().iter().find(|t| t.id == id)?.time_base?;
        let mut ticks = 0u64;
        let mut errors = 0u32;
        loop {
            match format.next_packet() {
                Ok(Some(p)) => {
                    errors = 0;
                    if p.track_id == id {
                        ticks = ticks.saturating_add(p.dur.get());
                    }
                }
                Ok(None) => break,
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
        let t = tb.calc_duration(symphonia::core::units::Duration::new(ticks))?;
        u64::try_from((t.as_nanos() + 500_000) / 1_000_000).ok()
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
    let n_in = pcm.frames();
    let n_out = (n_in as u64 * rate as u64 / pcm.rate as u64) as usize;
    let step = pcm.rate as f64 / rate as f64;
    let mut out = Vec::with_capacity(n_out * c);
    for i in 0..n_out {
        let x = i as f64 * step;
        let k = x as usize;
        let f = (x - k as f64) as f32;
        for ch in 0..c {
            let a = pcm.at(k, ch);
            let b = if k + 1 < n_in { pcm.at(k + 1, ch) } else { a };
            out.push(a + (b - a) * f);
        }
    }
    Pcm { rate, channels: pcm.channels, samples: out, truncated: pcm.truncated }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_duration_and_shape() {
        let pcm = Pcm { rate: 100, channels: 1, samples: (0..100).map(|i| i as f32 / 100.0).collect(), truncated: false };
        let r = resample(&pcm, 200);
        assert_eq!(r.frames(), 200);
        assert!((r.duration() - 1.0).abs() < 1e-9);
        assert!((r.at(101, 0) - 0.505).abs() < 1e-3);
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
        assert!(capped.truncated, "a capped decode says the rest was not decoded");
        assert!(!full.truncated);
    }

    /// One sample over the cap is reported as truncated; a cap the whole clip fits in is not.
    #[test]
    fn decode_reports_truncation_just_over_the_cap() {
        let b: Bytes = std::sync::Arc::new(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tone.aac")).unwrap_or_default());
        let n = decode_symphonia_capped(&b, "aac", usize::MAX).unwrap().samples.len();
        let fits = decode_symphonia_capped(&b, "aac", n).unwrap();
        assert_eq!(fits.samples.len(), n);
        assert!(!fits.truncated, "every sample fit under the cap");
        let over = decode_symphonia_capped(&b, "aac", n - 1).unwrap();
        assert!(over.truncated, "one sample did not fit");
        assert!(over.samples.len() < n);
    }

    /// A packet that only partly fits under the cap keeps the frames that fit and reports the rest.
    #[test]
    fn push_planar_reports_frames_past_the_cap() {
        let planes = vec![vec![0.5; 960], vec![-0.5; 960]];
        let mut out = Vec::new();
        assert!(!Pcm::push_planar(&planes, &mut out, 1920), "every frame fit");
        assert_eq!(out.len(), 1920);
        let mut out = Vec::new();
        assert!(Pcm::push_planar(&planes, &mut out, 1024), "frames were dropped");
        assert!(out.len() <= 1024 && out.len() % 2 == 0, "{}", out.len());
    }

    /// The duration is measured on the track playback decodes: the first one a decoder can be made
    /// for, not the first one with any codec.
    #[test]
    fn duration_and_playback_pick_the_same_track() {
        use symphonia::core::audio::{Channels, Position};
        use symphonia::core::codecs::CodecParameters;
        use symphonia::core::codecs::audio::well_known::{CODEC_ID_AAC, CODEC_ID_OPUS};
        let stereo = Channels::Positioned(Position::FRONT_LEFT | Position::FRONT_RIGHT);
        let mut opus = AudioCodecParameters::new();
        opus.for_codec(CODEC_ID_OPUS).with_sample_rate(48_000).with_channels(stereo.clone());
        let mut aac = AudioCodecParameters::new();
        aac.for_codec(CODEC_ID_AAC).with_sample_rate(44_100).with_channels(stereo);
        let track = |id, p| {
            let mut t = Track::new(id);
            t.with_codec_params(CodecParameters::Audio(p));
            t
        };
        let tracks = [track(1, opus), track(2, aac)];
        // the first track has a codec but no decoder in this build (Symphonia has no Opus decoder)
        assert!(audio_params(&tracks[0]).is_some());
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
