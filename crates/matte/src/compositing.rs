//! The four PowerPoint camera-background modes, applied to one RGBA frame.
//!
//! Normal returns the frame untouched. Removed keeps the subject and makes the rest transparent.
//! Blur keeps the subject and blurs the rest. Custom keeps the subject and draws a replacement
//! picture (or a solid colour) behind it. Every mode is a lerp between the source and a background
//! using the matte as the weight; the result never grows past the frame's own allocation.

use deckcraft_model::CameraBackgroundMode;

use crate::MatteError;
use crate::frame::{Matte, RgbaFrame, lerp};

/// How a frame should be composited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositeOptions {
    pub mode: CameraBackgroundMode,
    /// Custom's solid colour, used when no replacement picture is supplied.
    pub color: Option<[u8; 3]>,
    /// Blur radius in pixels; `None` picks one from the frame size (1/24 of the shorter side,
    /// clamped to 2..=24).
    pub blur_radius: Option<u32>,
    /// Soft-edge radius applied to the matte before compositing.
    pub feather: u32,
}

impl Default for CompositeOptions {
    fn default() -> Self {
        CompositeOptions { mode: CameraBackgroundMode::Normal, color: None, blur_radius: None, feather: 2 }
    }
}

impl CompositeOptions {
    pub fn new(mode: CameraBackgroundMode) -> Self {
        CompositeOptions { mode, ..Default::default() }
    }

    /// The radius a blur will use for this frame.
    pub fn radius_for(&self, width: u32, height: u32) -> u32 {
        self.blur_radius.unwrap_or_else(|| (width.min(height) / 24).clamp(2, 24))
    }
}

/// Composite one frame: resize and feather the matte, resize the replacement, then composite.
/// The per-call work here is what [`prepare_matte`] and [`composite_prepared`] split out for a
/// caller that reuses the same matte for many frames ([`crate::MatteWorker`] does).
pub fn composite(
    frame: &RgbaFrame,
    matte: Option<&Matte>,
    options: &CompositeOptions,
    replacement: Option<&RgbaFrame>,
) -> Result<RgbaFrame, MatteError> {
    if options.mode == CameraBackgroundMode::Normal {
        return Ok(frame.clone());
    }
    let matte = matte.ok_or_else(|| MatteError::InvalidImage("this background needs a matte".into()))?;
    let prepared = prepare_matte(matte, frame.width(), frame.height(), options.feather)?;
    let replacement = replacement.map(|r| r.resize(frame.width(), frame.height())).transpose()?;
    composite_prepared(frame, &prepared, options, replacement.as_ref())
}

/// Resize a matte to the frame and apply the feather once, so a caller that composites several
/// frames with the same matte does not re-feather (two separable passes over the whole frame) on
/// every call. Borrows the matte and clones only when a resize or feather is actually needed.
pub fn prepare_matte(matte: &Matte, width: u32, height: u32, feather: u32) -> Result<Matte, MatteError> {
    if (matte.width(), matte.height()) == (width, height) && feather == 0 {
        return Ok(matte.clone());
    }
    let matte = if (matte.width(), matte.height()) == (width, height) { matte.clone() } else { matte.resize(width, height)? };
    Ok(if feather == 0 { matte } else { matte.feather(feather, 1) })
}

/// Composite with a matte already resized and feathered for this frame ([`prepare_matte`]); the
/// replacement, when present, must already be this frame's size. The matte is borrowed, not
/// cloned, and `options.feather` is not applied again.
pub fn composite_prepared(
    frame: &RgbaFrame,
    matte: &Matte,
    options: &CompositeOptions,
    replacement: Option<&RgbaFrame>,
) -> Result<RgbaFrame, MatteError> {
    match options.mode {
        CameraBackgroundMode::Normal => Ok(frame.clone()),
        CameraBackgroundMode::Removed => removed(frame, matte),
        CameraBackgroundMode::Blur => blur(frame, matte, options.radius_for(frame.width(), frame.height())),
        CameraBackgroundMode::Custom => {
            let replacement = match replacement {
                Some(r) if (r.width(), r.height()) == (frame.width(), frame.height()) => Some(r),
                // A caller that hands us another size gets the documented resize, not a panic and
                // not a wrong-sized read.
                Some(r) => {
                    let resized = r.resize(frame.width(), frame.height())?;
                    return custom(frame, matte, Some(&resized), options.color.unwrap_or([0, 0, 0]));
                }
                None => None,
            };
            custom(frame, matte, replacement, options.color.unwrap_or([0, 0, 0]))
        }
    }
}

fn removed(frame: &RgbaFrame, matte: &Matte) -> Result<RgbaFrame, MatteError> {
    let mut out = frame.clone();
    for y in 0..out.height() {
        for x in 0..out.width() {
            let m = f64::from(matte.coverage(x, y)) / 255.0;
            let px = frame.at(x, y);
            let a = (f64::from(px[3]) * m).round().clamp(0.0, 255.0) as u8;
            out.set(x, y, [px[0], px[1], px[2], a]);
        }
    }
    Ok(out)
}

fn blur(frame: &RgbaFrame, matte: &Matte, radius: u32) -> Result<RgbaFrame, MatteError> {
    let blurred = blur_frame(frame, radius)?;
    let mut out = frame.clone();
    for y in 0..out.height() {
        for x in 0..out.width() {
            let m = f64::from(matte.coverage(x, y)) / 255.0;
            let src = frame.at(x, y);
            let bg = blurred.at(x, y);
            let mut px = [0u8; 4];
            for ((dst, b), s) in px.iter_mut().zip(bg).zip(src) {
                *dst = lerp(f64::from(b), f64::from(s), m).round().clamp(0.0, 255.0) as u8;
            }
            px[3] = src[3];
            out.set(x, y, px);
        }
    }
    Ok(out)
}

fn custom(frame: &RgbaFrame, matte: &Matte, replacement: Option<&RgbaFrame>, color: [u8; 3]) -> Result<RgbaFrame, MatteError> {
    let mut out = frame.clone();
    for y in 0..out.height() {
        for x in 0..out.width() {
            let m = f64::from(matte.coverage(x, y)) / 255.0;
            let src = frame.at(x, y);
            let raw = replacement.map(|r| r.at(x, y)).unwrap_or([color[0], color[1], color[2], 255]);
            // Composite the replacement over an explicit base colour first: its hidden RGB must
            // not show, and the camera pixel's alpha is part of the foreground coverage.
            let ba = f64::from(raw[3]) / 255.0;
            let bg = [
                f64::from(raw[0]).mul_add(ba, f64::from(color[0]) * (1.0 - ba)),
                f64::from(raw[1]).mul_add(ba, f64::from(color[1]) * (1.0 - ba)),
                f64::from(raw[2]).mul_add(ba, f64::from(color[2]) * (1.0 - ba)),
            ];
            let coverage = m * f64::from(src[3]) / 255.0;
            let mut px = [0u8; 4];
            for (i, dst) in px.iter_mut().take(3).enumerate() {
                *dst = lerp(bg[i], f64::from(src[i]), coverage).round().clamp(0.0, 255.0) as u8;
            }
            // A replacement background is opaque even where the camera had alpha.
            px[3] = 255;
            out.set(x, y, px);
        }
    }
    Ok(out)
}

/// A separable box blur, run twice to approximate a Gaussian. Alpha is left alone. Two iterations
/// (12 full-frame plane passes for a 3-channel blur) are visually indistinguishable from three here
/// and a third of the pass cost cheaper; the radius is the dominant term.
fn blur_frame(frame: &RgbaFrame, radius: u32) -> Result<RgbaFrame, MatteError> {
    let radius = radius.min(64);
    if radius == 0 {
        return Ok(frame.clone());
    }
    let (w, h) = (frame.width(), frame.height());
    let len = w as usize * h as usize;
    // Fractional planes: rounding a sparse alpha to u8 after each pass turns a tiny coverage into
    // zero, which would then restore the original alpha and paint opaque black.
    let mut planes: [Vec<f64>; 4] = Default::default();
    for (i, plane) in planes.iter_mut().enumerate() {
        let mut v = Vec::new();
        v.try_reserve_exact(len).map_err(|_| MatteError::TooLarge { width: w, height: h, limit: crate::MAX_PIXELS })?;
        for y in 0..h {
            for x in 0..w {
                v.push(f64::from(frame.at(x, y)[i]));
            }
        }
        *plane = v;
    }
    // Filter premultiplied colour: a transparent pixel's hidden RGB must not bleed into its
    // visible neighbours. Alpha itself stays unpremultiplied.
    for i in 0..len {
        let a = planes[3].get(i).copied().unwrap_or(255.0);
        for plane in &mut planes[..3] {
            if let Some(v) = plane.get_mut(i) {
                *v = *v * a / 255.0;
            }
        }
    }
    let mut scratch = vec![0.0f64; len];
    // Alpha is filtered with the colour: the unpremultiply below must use the filtered coverage,
    // or a transparent pixel's zero colour would be given full weight in the average.
    for plane in &mut planes[..4] {
        for _ in 0..2 {
            box_blur_f64(plane, &mut scratch, w, h, radius, true);
            box_blur_f64(&scratch, plane, w, h, radius, false);
        }
    }
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len * 4).map_err(|_| MatteError::TooLarge { width: w, height: h, limit: crate::MAX_PIXELS })?;
    for i in 0..len {
        let a = planes[3].get(i).copied().unwrap_or(255.0).clamp(0.0, 255.0);
        for plane in &planes[..3] {
            let v = plane.get(i).copied().unwrap_or(0.0);
            pixels.push(if a > 0.0 { (v * 255.0 / a).round().clamp(0.0, 255.0) as u8 } else { 0 });
        }
        pixels.push(a.round() as u8);
    }
    RgbaFrame::new(w, h, pixels)
}

/// A separable box blur on fractional planes; the sliding window matches [`crate::frame::box_blur`]
/// but keeps the average in `f64` so repeated passes do not truncate sparse coverage to zero.
fn box_blur_f64(src: &[f64], dst: &mut [f64], width: u32, height: u32, radius: u32, horizontal: bool) {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return;
    }
    let r = radius as isize;
    let n = f64::from(2 * radius + 1);
    let (lines, len, line_stride, item_stride) = if horizontal { (h, w, w, 1) } else { (w, h, 1, w) };
    for line in 0..lines {
        let base = line * line_stride;
        let at = |i: isize| -> f64 {
            let c = i.clamp(0, len as isize - 1) as usize;
            src.get(base + c * item_stride).copied().unwrap_or(0.0)
        };
        let mut sum: f64 = (-r..=r).map(at).sum();
        for i in 0..len {
            if let Some(v) = dst.get_mut(base + i * item_stride) {
                *v = sum / n;
            }
            sum = sum + at(i as isize + r + 1) - at(i as isize - r);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, left: [u8; 4], right: [u8; 4]) -> RgbaFrame {
        let mut px = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                px.extend_from_slice(if x < w / 2 { &left } else { &right });
            }
        }
        RgbaFrame::new(w, h, px).expect("frame")
    }

    fn half_matte(w: u32, h: u32) -> Matte {
        let mut a = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                a.push(if x < w / 2 { 255 } else { 0 });
            }
        }
        Matte::new(w, h, a).expect("matte")
    }

    #[test]
    fn normal_ignores_the_matte_and_returns_the_frame() {
        let f = frame(4, 2, [10, 20, 30, 255], [40, 50, 60, 255]);
        let m = half_matte(4, 2);
        let out = composite(&f, Some(&m), &CompositeOptions::new(CameraBackgroundMode::Normal), None).expect("normal");
        assert_eq!(out, f);
    }

    #[test]
    fn removed_makes_the_background_transparent_and_keeps_the_subject() {
        let f = frame(4, 2, [10, 20, 30, 255], [40, 50, 60, 255]);
        let m = half_matte(4, 2);
        let out =
            composite(&f, Some(&m), &CompositeOptions { feather: 0, ..CompositeOptions::new(CameraBackgroundMode::Removed) }, None).expect("removed");
        assert_eq!(out.at(0, 0), [10, 20, 30, 255], "subject stays");
        assert_eq!(out.at(3, 0), [40, 50, 60, 0], "background is transparent");
    }

    #[test]
    fn blur_keeps_the_subject_and_blurs_the_background() {
        let f = frame(8, 8, [0, 0, 0, 255], [255, 255, 255, 255]);
        let m = half_matte(8, 8);
        let out = composite(
            &f,
            Some(&m),
            &CompositeOptions { feather: 0, blur_radius: Some(2), ..CompositeOptions::new(CameraBackgroundMode::Blur) },
            None,
        )
        .expect("blur");
        assert_eq!(out.at(1, 4), [0, 0, 0, 255], "the subject centre is untouched");
        let bg = out.at(7, 4);
        assert!(bg[0] > 0 && bg[0] < 255, "the far background is a mix: {bg:?}");
        assert_eq!(out.at(3, 4), f.at(3, 4), "the subject edge column stays source");
    }

    #[test]
    fn custom_draws_the_replacement_behind_the_subject() {
        let f = frame(4, 2, [10, 20, 30, 255], [40, 50, 60, 255]);
        let m = half_matte(4, 2);
        let red = RgbaFrame::solid(4, 2, [200, 0, 0, 255]).expect("red");
        let out = composite(&f, Some(&m), &CompositeOptions { feather: 0, ..CompositeOptions::new(CameraBackgroundMode::Custom) }, Some(&red))
            .expect("custom");
        assert_eq!(out.at(0, 0), [10, 20, 30, 255]);
        assert_eq!(out.at(3, 0), [200, 0, 0, 255]);
        // Without a picture, the solid colour is the background.
        let out = composite(
            &f,
            Some(&m),
            &CompositeOptions { feather: 0, color: Some([0, 0, 200]), ..CompositeOptions::new(CameraBackgroundMode::Custom) },
            None,
        )
        .expect("colour");
        assert_eq!(out.at(3, 0), [0, 0, 200, 255]);
    }

    #[test]
    fn blur_does_not_pull_hidden_rgb_from_transparent_pixels() {
        let blue = RgbaFrame::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 0]).expect("frame");
        let red = RgbaFrame::new(2, 1, vec![255, 0, 0, 255, 200, 0, 0, 0]).expect("frame");
        assert_eq!(
            blur_frame(&blue, 1).expect("blur"),
            blur_frame(&red, 1).expect("blur"),
            "a transparent pixel's hidden RGB does not reach the visible result"
        );
    }

    #[test]
    fn custom_includes_source_alpha_in_the_foreground_coverage() {
        let f = RgbaFrame::new(2, 1, vec![255, 0, 0, 255, 255, 0, 0, 0]).expect("frame");
        let m = Matte::new(2, 1, vec![255, 255]).expect("matte");
        let blue = RgbaFrame::solid(2, 1, [0, 0, 255, 255]).expect("blue");
        let out = composite(&f, Some(&m), &CompositeOptions { feather: 0, ..CompositeOptions::new(CameraBackgroundMode::Custom) }, Some(&blue))
            .expect("custom");
        assert_eq!(out.at(0, 0), [255, 0, 0, 255], "opaque red stays red");
        assert_eq!(out.at(1, 0), [0, 0, 255, 255], "a transparent camera pixel exposes the replacement, not its hidden red");
    }

    #[test]
    fn custom_composites_transparent_replacement_pixels_over_the_base_colour() {
        let f = RgbaFrame::new(1, 1, vec![10, 20, 30, 255]).expect("frame");
        let m = Matte::new(1, 1, vec![0]).expect("matte");
        let clear = RgbaFrame::new(1, 1, vec![200, 0, 0, 0]).expect("clear");
        let out = composite(
            &f,
            Some(&m),
            &CompositeOptions { feather: 0, color: Some([0, 0, 200]), ..CompositeOptions::new(CameraBackgroundMode::Custom) },
            Some(&clear),
        )
        .expect("custom");
        assert_eq!(out.at(0, 0), [0, 0, 200, 255], "a fully transparent replacement leaves the explicit base colour");
    }

    #[test]
    fn a_mode_that_needs_a_matte_rejects_a_missing_one() {
        let f = frame(2, 2, [1, 2, 3, 255], [4, 5, 6, 255]);
        for mode in [CameraBackgroundMode::Removed, CameraBackgroundMode::Blur, CameraBackgroundMode::Custom] {
            assert!(composite(&f, None, &CompositeOptions::new(mode), None).is_err(), "{mode:?}");
        }
    }

    #[test]
    fn a_matte_at_another_size_is_resampled() {
        let f = frame(4, 4, [0, 0, 0, 255], [255, 255, 255, 255]);
        let small = Matte::new(2, 2, vec![255, 0, 255, 0]).expect("matte");
        let out = composite(&f, Some(&small), &CompositeOptions { feather: 0, ..CompositeOptions::new(CameraBackgroundMode::Custom) }, None)
            .expect("custom");
        assert_eq!(out.at(3, 0), [0, 0, 0, 255], "the transparent side takes the replacement");
    }
    /// A sparse opaque pixel keeps its colour through the blur: truncating premultiplied red to
    /// `u8` per pass turns 255 -> 5 -> 0 and restores opaque black.
    #[test]
    fn a_sparse_alpha_pixel_keeps_its_colour() {
        let (w, h) = (9u32, 9u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        let i = ((h / 2 * w + w / 2) * 4) as usize;
        px[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
        let f = RgbaFrame::new(w, h, px).expect("frame");
        let out = blur_frame(&f, 8).expect("blur");
        let mid = out.at(w / 2, h / 2);
        assert!(mid[3] > 0, "sparse coverage survives: {mid:?}");
        assert!(mid[0] > 200, "the covered colour stays red, not black: {mid:?}");
        assert!(out.pixels().iter().skip(3).step_by(4).any(|a| *a > 0));
    }
}
