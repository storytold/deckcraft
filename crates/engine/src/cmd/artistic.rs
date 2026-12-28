//! Picture Format ▸ Artistic Effects: a picture redrawn as a pencil sketch, blurred, grainy…
//!
//! The effect is applied to the pixels and the result becomes the picture, as PowerPoint does;
//! the original is kept (`PictureFill::artistic`) so the effect can be changed or removed, and
//! both are saved (`a14:imgLayer`). The effects approximate PowerPoint's look.

use deckcraft_model::style::Artistic;
use deckcraft_model::{MediaId, ShapeId, ShapeKind};
use image::{GrayImage, Rgba, RgbaImage};
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, cmd, has_selection, str_param, targets};
use crate::{Result, Session};

/// The effects offered: `a14` element name and label.
pub const EFFECTS: &[(&str, &str)] = &[
    ("artisticBlur", "Blur"),
    ("artisticPencilGrayscale", "Pencil Grayscale"),
    ("artisticLineDrawing", "Line Drawing"),
    ("artisticFilmGrain", "Film Grain"),
    ("artisticCutout", "Cutout"),
    ("artisticGlowEdges", "Glow Edges"),
    ("artisticPhotocopy", "Photocopy"),
];

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "picture.artisticEffect",
        "Artistic Effects",
        ["Picture Format", "Adjust"],
        None,
        "{effect: none|artisticBlur|artisticPencilGrayscale|artisticLineDrawing|artisticFilmGrain|artisticCutout|artisticGlowEdges|artisticPhotocopy, ids?}",
        has_selection,
        artistic_effect
    )]
}

/// Largest side processed; bigger pictures are scaled down first.
const MAX_SIDE: u32 = 3000;

fn luma(p: &Rgba<u8>) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

fn gray(img: &RgbaImage) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        image::Luma([(luma(p) * (f32::from(p[3]) / 255.0)).round().clamp(0.0, 255.0) as u8])
    })
}

fn premultiplied(img: &RgbaImage) -> image::Rgba32FImage {
    image::Rgba32FImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = f32::from(p[3]) / 255.0;
        Rgba([f32::from(p[0]) / 255.0 * a, f32::from(p[1]) / 255.0 * a, f32::from(p[2]) / 255.0 * a, a])
    })
}

fn straight(img: &image::Rgba32FImage) -> RgbaImage {
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let color = |c: f32| if p[3] > 0.0 { (c / p[3] * 255.0).round().clamp(0.0, 255.0) as u8 } else { 0 };
        Rgba([color(p[0]), color(p[1]), color(p[2]), (p[3] * 255.0).round().clamp(0.0, 255.0) as u8])
    })
}

fn blur_visible(img: &RgbaImage, sigma: f32) -> RgbaImage {
    if img.pixels().all(|p| p[3] == 255) {
        return image::imageops::blur(img, sigma);
    }
    // Keep premultiplied colors in floating point until after division by alpha:
    // byte rounding would turn a faint, saturated edge into a dark fringe.
    straight(&image::imageops::blur(&premultiplied(img), sigma))
}

/// Sobel edge strength, 0–255.
fn edges(g: &GrayImage) -> GrayImage {
    let (w, h) = g.dimensions();
    let at = |x: i64, y: i64| g.get_pixel(x.clamp(0, w as i64 - 1) as u32, y.clamp(0, h as i64 - 1) as u32)[0] as f32;
    GrayImage::from_fn(w, h, |x, y| {
        let (x, y) = (x as i64, y as i64);
        let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x - 1, y) - at(x - 1, y + 1);
        let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1);
        image::Luma([((gx * gx + gy * gy).sqrt() / 4.0).clamp(0.0, 255.0) as u8])
    })
}

/// Applies `effect` to `img` (alpha kept).
pub fn apply(effect: &str, img: &RgbaImage) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    let scale = ((w * w + h * h) as f32).sqrt() / 1000.0;
    let alpha = |x: u32, y: u32| img.get_pixel(x, y)[3];
    let out = match effect {
        "artisticBlur" => blur_visible(img, (6.0 * scale).max(1.0)),
        "artisticPencilGrayscale" | "artisticLineDrawing" | "artisticPhotocopy" => {
            let sigma = (0.8 * scale).max(0.5);
            // Keep the silhouette in the edge signal, without hidden RGB or unpremultiplication
            // extending a cutout's straight color into its transparent surroundings.
            let soft = image::imageops::blur(&gray(img), sigma);
            let e = edges(&soft);
            // Coverage belongs in the edge signal, not the paper tone. Blur luminance and
            // coverage together, then divide before rounding so faint light colors stay light.
            let tones = if effect != "artisticLineDrawing" && img.pixels().any(|p| p[3] != 255) {
                let premul = image::ImageBuffer::<image::LumaA<f32>, Vec<f32>>::from_fn(w, h, |x, y| {
                    let p = img.get_pixel(x, y);
                    let a = f32::from(p[3]) / 255.0;
                    image::LumaA([luma(p) / 255.0 * a, a])
                });
                Some(image::imageops::blur(&premul, sigma))
            } else {
                None
            };
            RgbaImage::from_fn(w, h, |x, y| {
                let ev = e.get_pixel(x, y)[0] as f32;
                let gv = tones.as_ref().map_or_else(
                    || f32::from(soft.get_pixel(x, y)[0]),
                    |tones| {
                        let p = tones.get_pixel(x, y);
                        if p[1] > 0.0 { (p[0] / p[1] * 255.0).clamp(0.0, 255.0) } else { 0.0 }
                    },
                );
                let v = match effect {
                    "artisticPencilGrayscale" => 255.0 - ev * 2.0 - (255.0 - gv) * 0.25,
                    "artisticLineDrawing" => {
                        if ev > 28.0 {
                            255.0 - (ev - 28.0) * 3.0
                        } else {
                            255.0
                        }
                    }
                    _ => {
                        if ev > 40.0 || gv < 70.0 {
                            0.0
                        } else {
                            255.0
                        }
                    }
                };
                let v = v.clamp(0.0, 255.0) as u8;
                Rgba([v, v, v, alpha(x, y)])
            })
        }
        "artisticFilmGrain" => {
            // Deterministic noise, so the same picture gives the same grain.
            let mut seed: u32 = 0x9E37_79B9;
            RgbaImage::from_fn(w, h, |x, y| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = (seed % 61) as f32 - 30.0;
                let p = img.get_pixel(x, y);
                let c = |v: u8| ((v as f32 - 128.0) * 1.1 + 128.0 + n).clamp(0.0, 255.0) as u8;
                Rgba([c(p[0]), c(p[1]), c(p[2]), p[3]])
            })
        }
        "artisticCutout" => {
            let soft = blur_visible(img, (1.5 * scale).max(0.5));
            RgbaImage::from_fn(w, h, |x, y| {
                let p = soft.get_pixel(x, y);
                let q = |v: u8| ((v as f32 / 255.0 * 3.0).round() / 3.0 * 255.0) as u8;
                Rgba([q(p[0]), q(p[1]), q(p[2]), alpha(x, y)])
            })
        }
        "artisticGlowEdges" => {
            let e = edges(&gray(img));
            RgbaImage::from_fn(w, h, |x, y| {
                let k = (e.get_pixel(x, y)[0] as f32 / 255.0 * 2.5).min(1.0);
                let p = img.get_pixel(x, y);
                let c = |v: u8| (v as f32 * k + 255.0 * k * 0.3).clamp(0.0, 255.0) as u8;
                Rgba([c(p[0]), c(p[1]), c(p[2]), p[3]])
            })
        }
        _ => return None,
    };
    Some(out)
}

/// Area-average premultiplied samples directly from the byte source. Only the output is allocated:
/// the generic float thumbnail path adds integer-rounding bias and needs a source-sized float copy.
fn thumbnail_visible(img: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let sx = f64::from(img.width()) / f64::from(width);
    let sy = f64::from(img.height()) / f64::from(height);
    RgbaImage::from_fn(width, height, |x, y| {
        let (left, top) = (f64::from(x) * sx, f64::from(y) * sy);
        let (right, bottom) = (f64::from(x + 1) * sx, f64::from(y + 1) * sy);
        let mut sum = [0.0; 4];
        for iy in top.floor() as u32..(bottom.ceil() as u32).min(img.height()) {
            let wy = bottom.min(f64::from(iy + 1)) - top.max(f64::from(iy));
            for ix in left.floor() as u32..(right.ceil() as u32).min(img.width()) {
                let weight = wy * (right.min(f64::from(ix + 1)) - left.max(f64::from(ix)));
                let p = img.get_pixel(ix, iy);
                let alpha = f64::from(p[3]) * weight;
                for channel in 0..3 {
                    sum[channel] += f64::from(p[channel]) * alpha;
                }
                sum[3] += alpha;
            }
        }
        let color = |channel: usize| if sum[3] > 0.0 { (sum[channel] / sum[3]).round().clamp(0.0, 255.0) as u8 } else { 0 };
        Rgba([color(0), color(1), color(2), (sum[3] / ((right - left) * (bottom - top))).round().clamp(0.0, 255.0) as u8])
    })
}

/// Inspect native alpha samples without converting or copying the decoded source.
fn is_opaque(img: &image::DynamicImage) -> bool {
    match img {
        image::DynamicImage::ImageLumaA8(img) => img.pixels().all(|p| p[1] == u8::MAX),
        image::DynamicImage::ImageRgba8(img) => img.pixels().all(|p| p[3] == u8::MAX),
        image::DynamicImage::ImageLumaA16(img) => img.pixels().all(|p| p[1] == u16::MAX),
        image::DynamicImage::ImageRgba16(img) => img.pixels().all(|p| p[3] == u16::MAX),
        image::DynamicImage::ImageRgba32F(img) => img.pixels().all(|p| p[3] == 1.0),
        _ => true,
    }
}

/// Decodes `data`, applies `effect` and encodes a PNG.
fn process(effect: &str, data: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(data).map_err(|_| bad("picture.artisticEffect", "this picture's format can't be processed"))?;
    let side = img.width().max(img.height());
    let img = if side > MAX_SIDE {
        if is_opaque(&img) {
            img.thumbnail(MAX_SIDE, MAX_SIDE).into_rgba8()
        } else {
            let scale = f64::from(MAX_SIDE) / f64::from(side);
            let width = (f64::from(img.width()) * scale).round().max(1.0) as u32;
            let height = (f64::from(img.height()) * scale).round().max(1.0) as u32;
            thumbnail_visible(&img.into_rgba8(), width, height)
        }
    } else {
        img.into_rgba8()
    };
    let out = apply(effect, &img).ok_or_else(|| bad("picture.artisticEffect", "unknown effect"))?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(out)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|_| bad("picture.artisticEffect", "the processed picture couldn't be stored"))?;
    Ok(png)
}

fn artistic_effect(s: &mut Session, p: &Value) -> Result<Value> {
    let effect = match str_param(p, "effect") {
        Some("none") => None,
        Some(e) if EFFECTS.iter().any(|(n, _)| *n == e) => Some(e.to_string()),
        _ => return Err(bad("picture.artisticEffect", "`effect` is none or one of artisticBlur, artisticPencilGrayscale, …")),
    };
    let ids = targets(s, p)?;
    let st = s.doc()?;
    // (shape, original picture, its bytes and name)
    let mut work: Vec<(ShapeId, MediaId, Option<(Vec<u8>, String)>)> = Vec::new();
    for id in ids {
        let Some(ShapeKind::Picture { fill }) = st.shape(id).map(|sh| &sh.kind) else { continue };
        let original = fill.artistic.as_ref().map_or(fill.media, |a| a.original);
        let item = st.doc.media(original).map(|m| (m.data.to_vec(), m.name.clone()));
        work.push((id, original, item));
    }
    if work.is_empty() {
        return Err(bad("picture.artisticEffect", "select a picture"));
    }
    let mut results: Vec<(ShapeId, MediaId, Option<(String, Vec<u8>)>)> = Vec::new();
    for (id, original, item) in work {
        let processed = match (&effect, item) {
            (None, _) => None,
            (Some(e), Some((data, name))) => {
                Some((format!("{}-{}.png", name.rsplit_once('.').map_or(name.as_str(), |x| x.0), e), process(e, &data)?))
            }
            (Some(_), None) => return Err(bad("picture.artisticEffect", "the picture's data is missing")),
        };
        results.push((id, original, processed));
    }
    let effect2 = effect.clone();
    s.edit(move |doc, sel| {
        let mut set: Vec<(ShapeId, MediaId, Option<MediaId>)> = Vec::new();
        for (id, original, processed) in &results {
            let m = match processed {
                Some((name, png)) => Some(doc.add_media(name, "image/png", png.clone()).ok_or_else(|| bad("picture.artisticEffect", NO_ID_SPACE))?),
                None => None,
            };
            set.push((*id, *original, m));
        }
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("picture.artisticEffect", "no slide"))?;
        for (id, original, m) in set {
            if let Some(sh) = deckcraft_model::find_shape_mut(list, id)
                && let ShapeKind::Picture { fill } = &mut sh.kind
            {
                match (m, &effect2) {
                    (Some(m), Some(e)) => {
                        fill.media = m;
                        fill.artistic = Some(Artistic { effect: e.clone(), original });
                        // The processed bitmap no longer matches the retained vector.
                        fill.svg = None;
                    }
                    _ => {
                        // Restoring the original bitmap retires any vector that
                        // described the processed one; with no effect in place
                        // the retained SVG still describes the current bitmap.
                        if fill.artistic.is_some() {
                            fill.svg = None;
                        }
                        fill.media = original;
                        fill.artistic = None;
                    }
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({"effect": effect}))
}

#[cfg(test)]
mod tests {
    use super::{EFFECTS, MAX_SIDE, apply, process};
    use image::{Rgba, RgbaImage};

    fn cutout(hidden: u8) -> RgbaImage {
        RgbaImage::from_fn(48, 40, |x, y| {
            if (x as i32 - 24).pow(2) + (y as i32 - 20).pow(2) < 144 { Rgba([220, 30, 20, 255]) } else { Rgba([hidden, hidden, hidden, 0]) }
        })
    }

    fn assert_same_visible(a: &RgbaImage, b: &RgbaImage, effect: &str) {
        assert_eq!(a.dimensions(), b.dimensions());
        for (a, b) in a.pixels().zip(b.pixels()) {
            assert_eq!(a[3], b[3], "{effect}: hidden color changed alpha");
            if a[3] != 0 {
                assert_eq!(a, b, "{effect}: hidden color changed a visible pixel");
            }
        }
    }

    #[test]
    fn artistic_effects_ignore_color_under_clear_pixels() {
        let dark = cutout(0);
        let light = cutout(255);
        for (effect, _) in EFFECTS {
            assert_same_visible(&apply(effect, &dark).unwrap(), &apply(effect, &light).unwrap(), effect);
        }
    }

    #[test]
    fn blur_keeps_the_color_of_faint_pixels() {
        let color = [220, 30, 20];
        let mut img = RgbaImage::new(9, 9);
        img.put_pixel(4, 4, Rgba([color[0], color[1], color[2], 8]));
        let out = apply("artisticBlur", &img).unwrap();
        assert!(out.get_pixel(4, 4)[3] > 0);
        for p in out.pixels().filter(|p| p[3] != 0) {
            for channel in 0..3 {
                assert!(p[channel].abs_diff(color[channel]) <= 1, "{p:?}");
            }
        }
    }

    #[test]
    fn edge_effects_outline_the_visible_cutout_rim() {
        let img = cutout(255);
        for effect in ["artisticPencilGrayscale", "artisticLineDrawing", "artisticPhotocopy"] {
            let out = apply(effect, &img).unwrap();
            assert!(out.get_pixel(35, 20)[0] < out.get_pixel(24, 20)[0], "{effect}: silhouette must be darker than the interior");
            assert_eq!(out.get_pixel(35, 20)[3], img.get_pixel(35, 20)[3]);
        }
    }

    #[test]
    fn translucent_light_tones_do_not_turn_dark() {
        for (tone, alpha) in [(255, 1), (255, 8), (255, 64), (128, 64)] {
            let faint = RgbaImage::from_pixel(9, 9, Rgba([tone, tone, tone, alpha]));
            let opaque = RgbaImage::from_pixel(9, 9, Rgba([tone, tone, tone, 255]));
            for effect in ["artisticPencilGrayscale", "artisticPhotocopy"] {
                let faint = apply(effect, &faint).unwrap();
                let opaque = apply(effect, &opaque).unwrap();
                let (faint, opaque) = (faint.get_pixel(4, 4), opaque.get_pixel(4, 4));
                assert!(faint[0].abs_diff(opaque[0]) <= 1, "{effect}: coverage must not darken the tone: {faint:?} vs {opaque:?}");
                assert_eq!(faint[3], alpha);
            }
        }
    }

    #[test]
    fn downscaling_preserves_clear_background_and_faint_color() {
        let img = RgbaImage::from_fn(6, 4, |x, _| if x < 3 { Rgba([220, 30, 20, 8]) } else { Rgba([255, 255, 255, 0]) });
        let out = super::thumbnail_visible(&img, 3, 2);
        assert!(out.get_pixel(1, 0)[3] > 0 && out.get_pixel(1, 0)[3] < img.get_pixel(0, 0)[3]);
        assert_eq!(&out.get_pixel(1, 0).0[..3], &[220, 30, 20]);
        assert_eq!(out.get_pixel(2, 0)[3], 0);
    }

    #[test]
    fn opaque_rgba_downscaling_keeps_the_existing_processing_path() {
        let byte = RgbaImage::from_fn(MAX_SIDE + 1, 2, |x, y| Rgba([(x % 251) as u8, (x % 127) as u8, y as u8, 255]));
        let native = image::ImageBuffer::<Rgba<u16>, Vec<u16>>::from_fn(MAX_SIDE * 2, 2, |_, y| {
            Rgba([if y == 0 { 25700 } else { 25829 }, 40000, 10000, u16::MAX])
        });
        for img in [image::DynamicImage::ImageRgba8(byte), image::DynamicImage::ImageRgba16(native)] {
            let expected = apply("artisticFilmGrain", &img.thumbnail(MAX_SIDE, MAX_SIDE).into_rgba8()).unwrap();
            let mut bytes = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
            let actual = image::load_from_memory(&process("artisticFilmGrain", &bytes).unwrap()).unwrap().to_rgba8();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn artistic_downscaling_ignores_color_under_clear_pixels() {
        let render = |hidden| {
            let img = RgbaImage::from_fn(MAX_SIDE * 2, 4, |x, _| {
                if x < MAX_SIDE && x % 2 == 0 { Rgba([220, 30, 20, 255]) } else { Rgba([hidden, hidden, hidden, 0]) }
            });
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
            image::load_from_memory(&process("artisticFilmGrain", &bytes).unwrap()).unwrap().to_rgba8()
        };
        let dark = render(0);
        let light = render(255);
        assert_same_visible(&dark, &light, "downscaled film grain");
        assert!(dark.pixels().take((MAX_SIDE / 2) as usize).any(|p| p[3] > 0));
        assert_eq!(dark.get_pixel(MAX_SIDE - 1, 0)[3], 0, "processing must not make the clear background visible");
    }
}
