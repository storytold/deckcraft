//! Glyphs that are pictures, as the emoji fonts of most Linux systems and of macOS have them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use deckcraft_fonts::{Edge, FontFace, GlyphPicture};
use kurbo::{Affine, Rect};
use vello_cpu::{Pixmap, RenderContext, color::PremulRgba8, peniko};

use crate::geometry::scale_of;

/// Bytes of decoded glyphs kept; past them, the cache starts over.
const BUDGET: usize = 16 << 20;
const MAX_SIDE: u32 = 1024;

/// A glyph ready to draw: its pixels, and the rectangle they cover (ems, y down).
#[derive(Clone)]
struct Ready {
    pixels: Arc<Pixmap>,
    rect: Rect,
}

/// By face, glyph and size (the power of two at or above the pixels per em).
type Key = (u32, u32, u32);

#[derive(Default)]
struct Cache {
    glyphs: HashMap<Key, Option<Ready>>,
    bytes: usize,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Paint `gid` of `face`, its origin mapped by `at` (y down, points), at `size` points per em.
/// False when the glyph is not a picture.
pub(super) fn paint(ctx: &mut RenderContext, face: &FontFace, gid: u32, (at, size): (Affine, f64), (opacity, desaturation): (f64, f64)) -> bool {
    let per_em = (scale_of(at) * size).clamp(1.0, 4096.0);
    let Some(glyph) = ready(face, gid, (per_em.ceil() as u32).next_power_of_two()) else { return false };
    let (w, h) = (f64::from(glyph.pixels.width()), f64::from(glyph.pixels.height()));
    let pixels = if desaturation > 0.0 { Arc::new(desaturate(&glyph.pixels, desaturation)) } else { glyph.pixels };
    ctx.push_layer(None, None, Some(opacity.clamp(0.0, 1.0) as f32), None, None);
    ctx.set_transform(at * Affine::scale(size));
    ctx.set_paint(vello_cpu::Image {
        image: vello_cpu::ImageSource::Pixmap(pixels),
        sampler: peniko::ImageSampler { quality: peniko::ImageQuality::Medium, ..Default::default() },
    });
    let to_rect = Affine::translate(glyph.rect.origin().to_vec2()) * Affine::scale_non_uniform(glyph.rect.width() / w, glyph.rect.height() / h);
    ctx.set_paint_transform(to_rect);
    ctx.fill_rect(&glyph.rect);
    ctx.reset_paint_transform();
    ctx.pop_layer();
    true
}

fn ready(face: &FontFace, gid: u32, per_em: u32) -> Option<Ready> {
    let key = (face.id(), gid, per_em);
    if let Some(known) = CACHE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|c| c.glyphs.get(&key).cloned()) {
        return known;
    }
    let glyph = face.picture(gid, f64::from(per_em)).and_then(|p| decode(&p, f64::from(per_em)));
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let cache = cache.get_or_insert_default();
    // A glyph with no picture takes room too.
    let bytes = 64 + glyph.as_ref().map_or(0, |g| usize::from(g.pixels.width()) * usize::from(g.pixels.height()) * 4);
    if cache.bytes + bytes > BUDGET {
        *cache = Cache::default();
    }
    cache.bytes += bytes;
    cache.glyphs.insert(key, glyph.clone());
    glyph
}

fn decode(picture: &GlyphPicture, per_em: f64) -> Option<Ready> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&picture.png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let straight = reader.decode().ok()?.into_rgba8();
    let (w, h) = (f64::from(straight.width()) / picture.per_em, f64::from(straight.height()) / picture.per_em);
    let top = match picture.edge {
        Edge::Top(top) => top,
        Edge::Bottom(bottom) => bottom + h,
    };
    let mut pixels = straight;
    for p in pixels.pixels_mut() {
        let a = u16::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    // Smooth when it is drawn much smaller than it is.
    let mut left = picture.per_em;
    while left >= per_em * 2.0 && pixels.width() > 1 && pixels.height() > 1 {
        pixels = image::imageops::resize(&pixels, pixels.width().div_ceil(2), pixels.height().div_ceil(2), image::imageops::FilterType::Triangle);
        left /= 2.0;
    }
    let (pw, ph) = (u16::try_from(pixels.width()).ok()?, u16::try_from(pixels.height()).ok()?);
    let data = pixels.pixels().map(|p| PremulRgba8 { r: p.0[0], g: p.0[1], b: p.0[2], a: p.0[3] }).collect();
    Some(Ready { pixels: Arc::new(Pixmap::from_parts(data, pw, ph)), rect: Rect::new(picture.left, -top, picture.left + w, h - top) })
}

fn desaturate(pixels: &Pixmap, amount: f64) -> Pixmap {
    let data = pixels
        .data()
        .iter()
        .map(|p| {
            // The grey of a premultiplied colour is the premultiplied grey.
            let c = deckcraft_anim::desaturate_color(deckcraft_color::Rgba { r: p.r, g: p.g, b: p.b, a: 255 }, amount);
            PremulRgba8 { r: c.r.min(p.a), g: c.g.min(p.a), b: c.b.min(p.a), a: p.a }
        })
        .collect();
    Pixmap::from_parts(data, pixels.width(), pixels.height())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, edge: Edge) -> GlyphPicture {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 100, 0, 128])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        GlyphPicture { png: png.into_inner(), per_em: 100.0, left: 0.1, edge }
    }

    #[test]
    fn a_picture_is_placed_by_the_edge_it_gives() {
        let top = decode(&picture(120, 110, Edge::Top(0.9)), 100.0).unwrap();
        assert_eq!(top.rect, Rect::new(0.1, -0.9, 0.1 + 1.2, 1.1 - 0.9));
        let bottom = decode(&picture(120, 110, Edge::Bottom(-0.25)), 100.0).unwrap();
        assert!((bottom.rect.y1 - 0.25).abs() < 1e-9 && (bottom.rect.y0 + 0.85).abs() < 1e-9, "{:?}", bottom.rect);
        assert_eq!(bottom.pixels.data()[0], PremulRgba8 { r: 100, g: 50, b: 0, a: 128 });
    }

    #[test]
    fn a_picture_shrinks_by_halves_and_keeps_its_place() {
        let whole = decode(&picture(120, 110, Edge::Top(0.9)), 64.0).unwrap();
        let small = decode(&picture(120, 110, Edge::Top(0.9)), 16.0).unwrap();
        assert_eq!((whole.pixels.width(), small.pixels.width()), (120, 30));
        assert_eq!(whole.rect, small.rect);
        assert!(decode(&GlyphPicture { png: b"no".to_vec(), ..picture(1, 1, Edge::Top(0.0)) }, 16.0).is_none());
        assert!(decode(&picture(1100, 1, Edge::Top(0.0)), 16.0).is_none(), "larger than any emoji");
    }
}
