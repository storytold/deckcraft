//! H.264 in MP4: one [`H264Mp4Track`] per clip, and the frame fitting a camera recording uses.
//!
//! The encoder is craft-libs' ([`craft_video::h264`], feature `h264-encode`) and the muxer is
//! [`craft_media::isobmff`], so no external tool or codec library is involved and the module
//! builds for wasm. Two users share it: recorded Cameo clips (per slide, video only) and,
//! later, video export.

use std::io::Cursor;

use craft_media::isobmff::{AvcConfig, Brand, Mp4Writer, SampleEntry, TrackConfig, WriteSample, WriterOptions};
use craft_video::h264::{Encoder, EncoderConfig, PacketFormat, Profile, RateControl, YuvFrame};

use crate::{MediaError, Result};

/// Largest picture side the encoder accepts.
pub const MAX_WIDTH: u32 = 8192;
/// Largest picture height the encoder accepts.
pub const MAX_HEIGHT: u32 = 4320;
/// Seconds between key pictures inside a clip; the first picture of every clip is one.
pub const KEY_EVERY_S: u32 = 2;

/// One video-only MP4 being written: H.264 Constrained Baseline, 4:2:0, no audio.
pub struct H264Mp4Track {
    enc: Encoder,
    mux: Mp4Writer<Cursor<Vec<u8>>>,
    track: usize,
    fps: u32,
    width: u32,
    height: u32,
    /// Pictures encoded so far (the pts the encoder is handed next).
    frames: u64,
    /// Encoded sample bytes written so far (the bulk of the finished MP4).
    bytes: u64,
    /// The key flag of the last picture, as the encoder reported it.
    last_key: bool,
}

impl H264Mp4Track {
    /// Start a track. The picture must be even-sided and 16×16 to 8192×4320; `fps` 1–240.
    /// `qp` is clamped to 10–51.
    pub fn new(width: u32, height: u32, fps: u32, qp: u8) -> Result<Self> {
        if width < 16
            || height < 16
            || width > MAX_WIDTH
            || height > MAX_HEIGHT
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
            || fps == 0
            || fps > 240
        {
            return Err(MediaError::Unsupported(format!("a {width}×{height} picture at {fps} fps")));
        }
        let mut cfg = EncoderConfig::new(width, height, fps, 1);
        cfg.profile = Profile::Baseline;
        cfg.bframes = 0;
        // The first picture and every KEY_EVERY_S seconds are keys, exactly; scene-cut IDRs
        // would move a key the caller has already been told is not there.
        cfg.keyint = fps * KEY_EVERY_S;
        cfg.scenecut = false;
        cfg.aq_strength = 0.0;
        cfg.rate = RateControl::Qp(qp.clamp(10, 51));
        cfg.format = PacketFormat::LengthPrefixed;
        let enc = Encoder::new(cfg).map_err(|e| MediaError::Unsupported(e.to_string()))?;
        let (sps, pps) = enc.sps_pps();
        let avc = AvcConfig::new(vec![sps], vec![pps], 4);
        let entry = SampleEntry::avc(avc, width as u16, height as u16);
        let mut mux = Mp4Writer::new(Cursor::new(Vec::new()), WriterOptions::new(Brand::Mp4)).map_err(mp4)?;
        let track = mux.add_track(TrackConfig::new(entry, fps)).map_err(mp4)?;
        Ok(Self { enc, mux, track, fps, width, height, frames: 0, bytes: 0, last_key: false })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// Pictures written so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Encoded sample bytes written so far; a recording can stop before it holds too many.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Encode one packed RGBA picture, exactly `width × height × 4` bytes. Returns whether it is a
    /// key picture. The first picture and every [`KEY_EVERY_S`] seconds are keys.
    pub fn push_rgba(&mut self, rgba: &[u8]) -> Result<bool> {
        Ok(self.push_checked(rgba, u64::MAX)?.0)
    }

    /// Encode one picture, writing it only when the finished MP4 stays within `byte_budget`.
    /// Returns whether the sample was written: `false` ends the clip at the cap with what it
    /// holds, instead of letting [`H264Mp4Track::finish`] reject the whole take. The refused
    /// sample is still encoded, so a refusal must end the clip — the encoder's picture state
    /// has already moved on.
    pub fn push_rgba_capped(&mut self, rgba: &[u8], byte_budget: u64) -> Result<bool> {
        Ok(self.push_checked(rgba, byte_budget)?.1)
    }

    /// Encode one picture and write its sample unless it would pass `byte_budget`: the key
    /// picture and whether anything was written.
    fn push_checked(&mut self, rgba: &[u8], byte_budget: u64) -> Result<(bool, bool)> {
        let need = self.width as usize * self.height as usize * 4;
        if rgba.len() != need {
            return Err(MediaError::Corrupt(format!("a {}×{} frame is {need} bytes, not {}", self.width, self.height, rgba.len())));
        }
        let (y, u, v) = rgba_to_yuv(rgba, self.width, self.height);
        let pts = self.frames as i64;
        let frame = YuvFrame { y: &y, u: &u, v: &v, y_stride: self.width as usize, uv_stride: (self.width / 2) as usize };
        let packets = self.enc.encode(&frame, pts).map_err(|e| MediaError::Corrupt(e.to_string()))?;
        self.frames += 1;
        // With no B-frames the encoder releases one access unit per picture; fold any it holds
        // into a single sample so the byte cap sees the whole picture.
        let size: usize = packets.iter().map(|p| p.data.len()).sum();
        if self.bytes.saturating_add(size as u64) > byte_budget {
            self.last_key = packets.first().is_some_and(|p| p.keyframe);
            return Ok((self.last_key, false));
        }
        let key = packets.first().is_some_and(|p| p.keyframe);
        for p in &packets {
            let sample = WriteSample {
                data: &p.data,
                duration: 1,
                composition_offset: (p.pts - p.dts).try_into().unwrap_or(i32::MAX),
                is_sync: p.keyframe,
            };
            self.mux.write_sample(self.track, sample).map_err(mp4)?;
        }
        self.bytes += size as u64;
        self.last_key = key;
        Ok((key, true))
    }

    /// Finish the movie (`moov` first, so a player can start without the whole file).
    pub fn finish(mut self) -> Result<Vec<u8>> {
        for p in self.enc.flush() {
            let sample = WriteSample {
                data: &p.data,
                duration: 1,
                composition_offset: (p.pts - p.dts).try_into().unwrap_or(i32::MAX),
                is_sync: p.keyframe,
            };
            self.mux.write_sample(self.track, sample).map_err(mp4)?;
            self.bytes += p.data.len() as u64;
        }
        let out = self.mux.finish_faststart().map_err(mp4)?;
        Ok(out.into_inner())
    }
}

fn mp4(e: craft_media::isobmff::Error) -> MediaError {
    MediaError::Corrupt(e.to_string())
}

/// Packed RGBA to planar 4:2:0 in BT.709 limited range — the matrix the encoder's VUI declares,
/// with the same integer weights the capture path used before the encoder moved to craft-libs.
fn rgba_to_yuv(rgba: &[u8], width: u32, height: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (w, h) = (width as usize, height as usize);
    let mut y = vec![0u8; w * h];
    let (cw, ch) = (w / 2, h / 2);
    let mut u = vec![128u8; cw * ch];
    let mut v = vec![128u8; cw * ch];
    let px = |x: usize, yy: usize| -> (i32, i32, i32) {
        let i = (yy * w + x) * 4;
        (i32::from(rgba[i]), i32::from(rgba[i + 1]), i32::from(rgba[i + 2]))
    };
    for row in 0..h {
        for col in 0..w {
            let (r, g, b) = px(col, row);
            y[row * w + col] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
        }
    }
    for row in 0..ch {
        for col in 0..cw {
            let (mut su, mut sv) = (0, 0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (r, g, b) = px(col * 2 + dx, row * 2 + dy);
                su += (-26 * r - 87 * g + 112 * b + 128) >> 8;
                sv += (112 * r - 102 * g - 10 * b + 128) >> 8;
            }
            u[row * cw + col] = ((su + 2).div_euclid(4) + 128).clamp(0, 255) as u8;
            v[row * cw + col] = ((sv + 2).div_euclid(4) + 128).clamp(0, 255) as u8;
        }
    }
    (y, u, v)
}

/// A source frame fitted into `dst_w × dst_h`: centre-cropped to the destination's aspect, then
/// scaled with bilinear sampling. Unlike the export path this never adds black bars, so a square
/// Cameo bubble is filled by the middle of a widescreen camera frame.
pub fn fitted_rgba(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Result<Vec<u8>> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Err(MediaError::Corrupt("an empty frame".into()));
    }
    if dst_w > MAX_WIDTH || dst_h > MAX_HEIGHT {
        return Err(MediaError::Unsupported(format!("a {dst_w}×{dst_h} destination")));
    }
    let pixels = |w: u32, h: u32, what: &str| -> Result<usize> {
        (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).ok_or_else(|| MediaError::Corrupt(format!("a {w}×{h} {what} overflows")))
    };
    let need = pixels(src_w, src_h, "source frame")?;
    if src.len() < need {
        return Err(MediaError::Corrupt(format!("a {src_w}×{src_h} frame is {need} bytes, not {}", src.len())));
    }
    let out_len = pixels(dst_w, dst_h, "destination")?;
    let (src_wf, src_hf) = (f64::from(src_w), f64::from(src_h));
    let (dst_wf, dst_hf) = (f64::from(dst_w), f64::from(dst_h));
    let (cw, ch) = if src_wf * dst_hf > src_hf * dst_wf {
        // Source is wider: keep full height, crop the sides.
        (src_hf * dst_wf / dst_hf, src_hf)
    } else {
        (src_wf, src_wf * dst_hf / dst_wf)
    };
    let x0 = (src_wf - cw) / 2.0;
    let y0 = (src_hf - ch) / 2.0;
    let mut out = vec![0u8; out_len];
    for y in 0..dst_h {
        let sy = (y0 + (f64::from(y) + 0.5) * ch / dst_hf - 0.5).clamp(0.0, src_hf - 1.0);
        let y1 = sy as usize;
        let y2 = (y1 + 1).min(src_h as usize - 1);
        let fy = (sy - y1 as f64) as f32;
        for x in 0..dst_w {
            let sx = (x0 + (f64::from(x) + 0.5) * cw / dst_wf - 0.5).clamp(0.0, src_wf - 1.0);
            let x1 = sx as usize;
            let x2 = (x1 + 1).min(src_w as usize - 1);
            let fx = (sx - x1 as f64) as f32;
            let at = |xx: usize, yy: usize| -> [f32; 4] {
                let i = (yy * src_w as usize + xx) * 4;
                [f32::from(src[i]), f32::from(src[i + 1]), f32::from(src[i + 2]), f32::from(src[i + 3])]
            };
            let (p00, p10) = (at(x1, y1), at(x2, y1));
            let (p01, p11) = (at(x1, y2), at(x2, y2));
            let o = (y as usize * dst_w as usize + x as usize) * 4;
            for c in 0..4 {
                let top = p00[c] + (p10[c] - p00[c]) * fx;
                let bottom = p01[c] + (p11[c] - p01[c]) * fx;
                out[o + c] = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut v = vec![0u8; (w * h * 4) as usize];
        for p in v.chunks_mut(4) {
            p.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        v
    }

    #[test]
    fn track_encodes_an_mp4_our_decoder_reads_back() {
        let (w, h) = (64u32, 48u32);
        let mut track = H264Mp4Track::new(w, h, 15, 26).expect("track");
        assert!(track.push_rgba(&frame(w, h, [10, 20, 30])).expect("first"));
        for i in 1..10 {
            let key = track.push_rgba(&frame(w, h, [10 + i as u8, 20, 30])).expect("push");
            assert!(!key);
        }
        assert_eq!(track.frames(), 10);
        let mp4 = track.finish().expect("finish");
        assert_eq!(&mp4[4..8], b"ftyp");
        // Decode the samples out of the MP4 with the media layer's own demuxer (an independent
        // parser from the encoder): size and timing come back from the container.
        let info = crate::probe(&std::sync::Arc::new(mp4)).expect("probe");
        assert_eq!(info.video.as_ref().map(|v| (v.width, v.height)), Some((w, h)));
        let ms = info.duration_ms;
        assert!((666..=667).contains(&ms), "ten samples at 15 fps, got {ms} ms");
    }

    #[test]
    fn key_pictures_are_first_and_every_two_seconds() {
        let (w, h) = (32u32, 32u32);
        let mut track = H264Mp4Track::new(w, h, 10, 30).expect("track");
        let mut keys = vec![];
        for i in 0..45 {
            keys.push(track.push_rgba(&frame(w, h, [i as u8, 0, 0])).expect("push"));
        }
        assert!(keys[0]);
        assert!(!keys[19]);
        assert!(keys[20]);
        assert!(keys[40]);
    }

    #[test]
    fn a_short_input_is_an_error_not_black() {
        let mut track = H264Mp4Track::new(32, 32, 15, 30).expect("track");
        assert!(track.push_rgba(&[0; 16]).is_err());
    }

    #[test]
    fn odd_sizes_are_rejected() {
        assert!(H264Mp4Track::new(31, 32, 15, 30).is_err());
        assert!(H264Mp4Track::new(16, 16, 0, 30).is_err());
    }

    #[test]
    fn fitting_centre_crops_without_bars() {
        // A 4:2 source into a square: the sides go, every output pixel is the source's middle.
        let mut src = vec![0u8; 8 * 4 * 4];
        for y in 0..4 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                let (r, g, b) = if x < 2 {
                    (255, 0, 0)
                } else if x > 5 {
                    (0, 0, 255)
                } else {
                    (0, 255, 0)
                };
                src[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        let out = fitted_rgba(&src, 8, 4, 4, 4).expect("fit");
        assert_eq!(out.len(), 4 * 4 * 4);
        for p in out.chunks(4) {
            assert_eq!(&p[..3], &[0, 255, 0], "no red or blue bars survive the crop");
        }
    }
}
