//! Transition frames made only of whole-slide layers (fades and cuts), blended pixel by pixel so a
//! 1080p fade keeps the stream's frame rate. Any other layer goes to the renderer's
//! [`render::composite_transition`](deckcraft_render::composite_transition), which this matches.

use deckcraft_anim::{Layer, Source};
use deckcraft_render::Image;

/// Composite `layers` over black like `composite_transition` without slide parts, or `None` when a
/// layer moves, warps or shows a slide part, or an image is not the size of `new`.
pub(super) fn composite(old: Option<&Image>, new: &Image, layers: &[Layer]) -> Option<Image> {
    if layers.iter().any(|layer| *layer != Layer::full(layer.source, layer.alpha)) {
        return None;
    }
    let pixels = (new.width as usize).checked_mul(new.height as usize)?;
    let mut out = Image { width: new.width, height: new.height, pixels: [0u8, 0, 0, 255].repeat(pixels) };
    for layer in layers {
        if !(layer.alpha.is_finite() && layer.alpha > 0.0) {
            continue;
        }
        let alpha = layer.alpha.min(1.0) as f32;
        // The show's first slide has no old slide; it comes in from black.
        match (layer.source, old) {
            (Source::Old, Some(image)) => blend_image(&mut out, image, alpha)?,
            (Source::New, _) => blend_image(&mut out, new, alpha)?,
            (Source::Old, None) | (Source::Black, _) => blend_solid(&mut out, [0, 0, 0, 255], alpha),
            (Source::White, _) => blend_solid(&mut out, [255; 4], alpha),
            _ => return None,
        }
    }
    Some(out)
}

/// Source-over with premultiplied pixels, rounded like the renderer's triangle fill.
fn blend(dst: &mut [u8; 4], src: [u8; 4], alpha: f32) {
    let keep = 1.0 - f32::from(src[3]) * alpha / 255.0;
    for (d, s) in dst.iter_mut().zip(src) {
        *d = (f32::from(s) * alpha + f32::from(*d) * keep).round() as u8;
    }
}

fn blend_solid(out: &mut Image, src: [u8; 4], alpha: f32) {
    for dst in out.pixels.as_chunks_mut::<4>().0 {
        blend(dst, src, alpha);
    }
}

fn blend_image(out: &mut Image, src: &Image, alpha: f32) -> Option<()> {
    if src.width != out.width || src.height != out.height || src.pixels.len() != out.pixels.len() {
        return None;
    }
    if !src.pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255) {
        for (dst, src) in out.pixels.as_chunks_mut::<4>().0.iter_mut().zip(src.pixels.as_chunks::<4>().0) {
            blend(dst, *src, alpha);
        }
    } else if alpha >= 1.0 {
        out.pixels.copy_from_slice(&src.pixels);
    } else {
        // An opaque image has one weight for every byte, so this loop vectorizes.
        let incoming = (alpha * 65_536.0).round() as u32;
        let outgoing = 65_536 - incoming;
        for (dst, src) in out.pixels.iter_mut().zip(&src.pixels) {
            *dst = ((u32::from(*src) * incoming + u32::from(*dst) * outgoing + 32_768) >> 16) as u8;
        }
    }
    Some(())
}
