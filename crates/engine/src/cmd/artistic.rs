//! Picture Format ▸ Artistic Effects: a picture redrawn as a pencil sketch, blurred, grainy…
//!
//! The effect is applied to the pixels and the result becomes the picture, as PowerPoint does;
//! the original is kept (`PictureFill::artistic`) so the effect can be changed or removed, and
//! both are saved (`a14:imgLayer`). The effects approximate PowerPoint's look; their texture
//! comes from the pixel position, so the same picture always gives the same result.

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
    ("artisticPencilSketch", "Pencil Sketch"),
    ("artisticChalkSketch", "Chalk Sketch"),
    ("artisticMarker", "Marker"),
    ("artisticPaintBrush", "Paint Brush"),
    ("artisticPaintStrokes", "Paint Strokes"),
    ("artisticWatercolorSponge", "Watercolor Sponge"),
    ("artisticPastelsSmooth", "Smooth Pastels"),
    ("artisticPlasticWrap", "Plastic Wrap"),
    ("artisticGlass", "Glass"),
    ("artisticCement", "Cement"),
    ("artisticTexturizer", "Texturizer"),
    ("artisticLightScreen", "Light Screen"),
    // The file format spells this one with an extra "i".
    ("artisticMosiaicBubbles", "Mosaic Bubbles"),
    ("artisticCrisscrossEtching", "Crisscross Etching"),
    ("artisticGlowDiffused", "Diffused Glow"),
];

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "picture.artisticEffect",
        "Artistic Effects",
        ["Picture Format", "Adjust"],
        None,
        "{effect: none|artisticBlur|artisticPencilGrayscale|artisticLineDrawing|artisticFilmGrain|artisticCutout|artisticGlowEdges|artisticPhotocopy|artisticPencilSketch|artisticChalkSketch|artisticMarker|artisticPaintBrush|artisticPaintStrokes|artisticWatercolorSponge|artisticPastelsSmooth|artisticPlasticWrap|artisticGlass|artisticCement|artisticTexturizer|artisticLightScreen|artisticMosiaicBubbles|artisticCrisscrossEtching|artisticGlowDiffused, ids?}",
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
    GrayImage::from_fn(img.width(), img.height(), |x, y| image::Luma([luma(img.get_pixel(x, y)).round().clamp(0.0, 255.0) as u8]))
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

fn byte(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// A value in 0..1 that depends only on the pixel position and `salt`, for paper, grain and
/// sponge textures that come out the same each time.
fn noise(x: u32, y: u32, salt: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8DA6_B343) ^ y.wrapping_mul(0xD816_3841) ^ salt.wrapping_mul(0xCB1A_B31F);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5BD1_E995);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 65535.0
}

/// `img` with each pixel's colour mapped by `f` from its position, colour and edge strength
/// (0–1; 0 without `e`), alpha kept.
fn map(img: &RgbaImage, e: Option<&GrayImage>, f: impl Fn(u32, u32, [f32; 3], f32) -> [f32; 3]) -> RgbaImage {
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let edge = e.map_or(0.0, |e| e.get_pixel(x, y)[0] as f32 / 255.0);
        let c = f(x, y, [p[0] as f32, p[1] as f32, p[2] as f32], edge);
        Rgba([byte(c[0]), byte(c[1]), byte(c[2]), p[3]])
    })
}

/// Each pixel takes the average colour of the most common brightness band within `r` pixels:
/// flat patches of colour with soft edges, as paint leaves.
/// Clear pixels count for nothing, so the colour hidden under them never shows.
fn paint(img: &RgbaImage, r: u32, bands: usize) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (r, bands) = (r as i64, bands.clamp(2, 16));
    let band: Vec<usize> = img.pixels().map(|p| ((luma(p) / 256.0 * bands as f32) as usize).min(bands - 1)).collect();
    RgbaImage::from_fn(w, h, |x, y| {
        let mut count = [0u32; 16];
        let mut sum = [[0u32; 3]; 16];
        for dy in -r..=r {
            for dx in -r..=r {
                let (qx, qy) = ((x as i64 + dx).clamp(0, w as i64 - 1) as u32, (y as i64 + dy).clamp(0, h as i64 - 1) as u32);
                let q = img.get_pixel(qx, qy);
                let (b, a) = (band[(qy * w + qx) as usize], q[3] as u32);
                count[b] += a;
                for c in 0..3 {
                    sum[b][c] += q[c] as u32 * a;
                }
            }
        }
        let best = (0..bands).max_by_key(|&b| count[b]).unwrap_or(0);
        let n = count[best].max(1);
        Rgba([(sum[best][0] / n) as u8, (sum[best][1] / n) as u8, (sum[best][2] / n) as u8, img.get_pixel(x, y)[3]])
    })
}

/// `img` blurred by `sigma` with clear pixels counting for nothing (the blur runs on
/// premultiplied colour), so the colour hidden under them doesn't bleed in. The blur works in
/// floating point and turns colour back into bytes only after unpremultiplying: in bytes, a wide
/// blur rounds the faint premultiplied colour around a lone opaque pixel to black, which the
/// effects that restore the source alpha then show as grey.
fn soft(img: &RgbaImage, sigma: f32) -> RgbaImage {
    let pm = image::Rgba32FImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = p[3] as f32 / 255.0;
        Rgba([p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a, a])
    });
    let blurred = image::imageops::blur(&pm, sigma);
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let p = blurred.get_pixel(x, y);
        let a = p[3];
        let unpremultiplied = |c: f32| if a > 0.0 { byte(c / a * 255.0) } else { 0 };
        Rgba([unpremultiplied(p[0]), unpremultiplied(p[1]), unpremultiplied(p[2]), byte(a * 255.0)])
    })
}

/// Brightness blurred by `sigma` with clear pixels counting for nothing: the tone of the
/// visible pixels around each one. Blurs (brightness × alpha, alpha) in floating point and
/// divides, as [`soft`] does for colour.
fn soft_gray(img: &RgbaImage, sigma: f32) -> GrayImage {
    let pm = image::ImageBuffer::<image::LumaA<f32>, Vec<f32>>::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = p[3] as f32 / 255.0;
        image::LumaA([luma(p) / 255.0 * a, a])
    });
    let blurred = image::imageops::blur(&pm, sigma);
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let p = blurred.get_pixel(x, y);
        image::Luma([if p[1] > 0.0 { byte(p[0] / p[1] * 255.0) } else { 0 }])
    })
}

/// Brightness with clear pixels as dark, so the edge of a cut-out is the same whatever colour
/// its clear pixels hide. For finding edges only (a cut-out's outline is one); a tone comes
/// from [`soft_gray`], where clear pixels count for nothing.
fn gray_seen(img: &RgbaImage) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        image::Luma([byte(luma(p) * p[3] as f32 / 255.0)])
    })
}

/// Applies `effect` to `img` (alpha kept).
pub fn apply(effect: &str, img: &RgbaImage) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    let scale = ((w * w + h * h) as f32).sqrt() / 1000.0;
    let alpha = |x: u32, y: u32| img.get_pixel(x, y)[3];
    let out = match effect {
        "artisticBlur" => image::imageops::blur(img, (6.0 * scale).max(1.0)),
        "artisticPencilGrayscale" | "artisticLineDrawing" | "artisticPhotocopy" => {
            let soft = image::imageops::blur(&gray(img), (0.8 * scale).max(0.5));
            let e = edges(&soft);
            RgbaImage::from_fn(w, h, |x, y| {
                let ev = e.get_pixel(x, y)[0] as f32;
                let gv = soft.get_pixel(x, y)[0] as f32;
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
            let soft = image::imageops::blur(img, (1.5 * scale).max(0.5));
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
        _ => return more(effect, img, scale),
    };
    Some(out)
}

/// The effects added after the first seven; every one keeps each pixel's alpha.
fn more(effect: &str, img: &RgbaImage, scale: f32) -> Option<RgbaImage> {
    let mut out = drawn(effect, img, scale)?;
    for (o, i) in out.pixels_mut().zip(img.pixels()) {
        o[3] = i[3];
    }
    Some(out)
}

fn drawn(effect: &str, img: &RgbaImage, scale: f32) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    let soft_edges = || edges(&image::imageops::blur(&gray_seen(img), (0.8 * scale).max(0.5)));
    let lum = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let out = match effect {
        // Coloured pencil: pale colour with dark strokes along the edges.
        "artisticPencilSketch" => map(img, Some(&soft_edges()), |_, _, c, e| {
            let k = 1.0 - (e * 2.0).min(1.0) * 0.85;
            c.map(|v| mix(v, 255.0, 0.65) * k)
        }),
        // Chalk on a dark board: the edges drawn in pale, grainy colour.
        "artisticChalkSketch" => map(img, Some(&soft_edges()), |x, y, c, e| {
            let k = ((e * 3.0).min(1.0) * (0.6 + 0.4 * noise(x, y, 1))).min(1.0);
            c.map(|v| mix(40.0 + v * 0.15, mix(v, 255.0, 0.5), k))
        }),
        // Felt-tip marker: a few strong flat colours with dark outlines.
        "artisticMarker" => {
            let soft = soft(img, (2.0 * scale).max(1.0));
            map(&soft, Some(&edges(&gray_seen(&soft))), |_, _, c, e| {
                let l = lum(c);
                let ink = if e > 0.25 { 0.5 } else { 1.0 };
                c.map(|v| (mix(l, v, 1.4).clamp(0.0, 255.0) / 255.0 * 4.0).round() / 4.0 * 255.0 * ink)
            })
        }
        // Brush streaks: colour smeared along a diagonal.
        "artisticPaintBrush" => {
            let n = (3.0 * scale).round().max(2.0) as i64;
            RgbaImage::from_fn(w, h, |x, y| {
                let (mut acc, mut weight) = ([0.0f32; 3], 0.0f32);
                for i in -n..=n {
                    let q = img.get_pixel((x as i64 + i).clamp(0, w as i64 - 1) as u32, (y as i64 + i / 2).clamp(0, h as i64 - 1) as u32);
                    let a = q[3] as f32;
                    for c in 0..3 {
                        acc[c] += q[c] as f32 * a;
                    }
                    weight += a;
                }
                // Bristle marks run the same way as the smear.
                let across = (2 * y as i64 - x as i64).rem_euclid(1 << 20) as u32;
                let k = weight.max(1.0) / (0.9 + 0.1 * noise(across / 2, x / 6, 7));
                Rgba([byte(acc[0] / k), byte(acc[1] / k), byte(acc[2] / k), img.get_pixel(x, y)[3]])
            })
        }
        // Thick strokes of flat colour, each with a little light and shade.
        "artisticPaintStrokes" => {
            let len = ((4.0 * scale).round() as u32).max(3);
            let flat = paint(img, ((1.5 * scale).round() as u32).clamp(2, 4), 8);
            map(&flat, None, |x, y, c, _| {
                let stroke = 0.9 + 0.12 * noise(x / len, y / 2, 6);
                c.map(|v| v * stroke)
            })
        }
        // Soft washes of colour, blotched as by a sponge, darker at the edges.
        "artisticWatercolorSponge" => {
            let washed = soft(&paint(img, ((1.0 * scale).round() as u32).clamp(1, 3), 6), (0.8 * scale).max(0.5));
            map(&washed, Some(&soft_edges()), |x, y, c, e| {
                let sponge = 0.85 + 0.15 * noise(x / 2, y / 2, 2);
                c.map(|v| mix(v, 255.0, 0.15) * sponge * (1.0 - 0.3 * e.min(1.0)))
            })
        }
        // Smooth pastels: soft, light, a little less colourful.
        "artisticPastelsSmooth" => {
            let soft = soft(img, (2.5 * scale).max(1.0));
            map(&soft, None, |_, _, c, _| {
                let l = lum(c);
                c.map(|v| 255.0 - (255.0 - mix(v, l, 0.2)) * 0.7)
            })
        }
        // Plastic wrap: dulled colour with bright sheen along the contours.
        "artisticPlasticWrap" => {
            let e = edges(&image::imageops::blur(&gray_seen(img), (1.5 * scale).max(1.0)));
            map(img, Some(&e), |_, _, c, e| {
                let l = lum(c);
                let shine = ((e - 0.1) * 3.0).clamp(0.0, 1.0);
                c.map(|v| {
                    let base = mix(v, l, 0.3) * 0.8;
                    base + (255.0 - base) * shine
                })
            })
        }
        // Rippled glass: the picture seen through waves, a little lighter.
        "artisticGlass" => {
            let amp = (3.0 * scale).max(1.5);
            let period = (12.0 * scale).max(6.0);
            let tau = std::f32::consts::TAU;
            RgbaImage::from_fn(w, h, |x, y| {
                let (xf, yf) = (x as f32, y as f32);
                let sx = xf + amp * (tau * yf / period).sin() + 0.5 * amp * (tau * (xf + yf) / (period * 1.7)).sin();
                let sy = yf + amp * (tau * xf / period).cos();
                let here = img.get_pixel(x, y);
                let there = img.get_pixel(sx.round().clamp(0.0, w as f32 - 1.0) as u32, sy.round().clamp(0.0, h as f32 - 1.0) as u32);
                // Clear pixels have no colour to bring along.
                let q = if there[3] == 0 { here } else { there };
                let c = |v: u8| byte(v as f32 * 0.9 + 25.0);
                Rgba([c(q[0]), c(q[1]), c(q[2]), here[3]])
            })
        }
        // Cement: muted colour on a rough, lit surface.
        "artisticCement" => {
            let g = gray_seen(img);
            map(img, None, |x, y, c, _| {
                let at = |dx: i64, dy: i64| {
                    g.get_pixel((x as i64 + dx).clamp(0, w as i64 - 1) as u32, (y as i64 + dy).clamp(0, h as i64 - 1) as u32)[0] as f32
                };
                let relief = (at(-1, -1) - at(1, 1)) * 0.5;
                let grit = (noise(x, y, 3) - 0.5) * 40.0 + (noise(x / 3, y / 3, 4) - 0.5) * 30.0;
                let l = lum(c);
                c.map(|v| mix(v, l, 0.6) * 0.85 + grit + relief + 20.0)
            })
        }
        // Canvas texture: a fine woven pattern over the picture.
        "artisticTexturizer" => {
            let period = (4.0 * scale.max(1.0)).round();
            let tau = std::f32::consts::TAU;
            map(img, None, |x, y, c, _| {
                let weave = 0.5 + 0.5 * (tau * x as f32 / period).sin() * (tau * y as f32 / period).sin();
                c.map(|v| v * (0.84 + 0.16 * weave) + 10.0)
            })
        }
        // Light screen: the picture behind a grid of light lines.
        "artisticLightScreen" => {
            let soft = soft(img, (1.0 * scale).max(0.5));
            let step = ((5.0 * scale).round() as u32).max(4);
            map(&soft, None, |x, y, c, _| {
                let line = x % step == 0 || y % step == 0;
                c.map(|v| if line { v + (255.0 - v) * 0.6 } else { v * 0.95 + 10.0 })
            })
        }
        // Mosaic bubbles: round, lit cells of each area's average colour.
        "artisticMosiaicBubbles" => {
            let cell = ((10.0 * scale).round() as u32).max(6);
            let (cw, ch) = (w.div_ceil(cell), h.div_ceil(cell));
            let mut sums = vec![[0u64; 4]; (cw * ch) as usize];
            for (x, y, p) in img.enumerate_pixels() {
                let s = &mut sums[((y / cell) * cw + x / cell) as usize];
                for c in 0..3 {
                    s[c] += p[c] as u64 * p[3] as u64;
                }
                s[3] += p[3] as u64;
            }
            RgbaImage::from_fn(w, h, |x, y| {
                let s = sums[((y / cell) * cw + x / cell) as usize];
                let n = s[3].max(1) as f32;
                // A cell cut off by the right or bottom edge gets a whole, squashed bubble.
                let (cx, cy) = (cell.min(w - x / cell * cell) as f32, cell.min(h - y / cell * cell) as f32);
                let (u, v) = ((x % cell) as f32 + 0.5, (y % cell) as f32 + 0.5);
                let (u, v) = (u / cx - 0.5, v / cy - 0.5);
                let d = (u * u + v * v).sqrt() * 2.0;
                let shine = (1.0 - ((u + 0.18).powi(2) + (v + 0.18).powi(2)).sqrt() * 6.0).max(0.0);
                let c = |i: usize| {
                    let avg = s[i] as f32 / n;
                    byte(if d <= 0.95 { avg * (1.15 - 0.45 * d * d) + 255.0 * shine * 0.5 } else { avg * 0.35 })
                };
                Rgba([c(0), c(1), c(2), img.get_pixel(x, y)[3]])
            })
        }
        // Crisscross etching: grey hatching, denser where the picture is darker. Its tone is
        // the brightness of the pixels there, with clear ones counting for nothing, so the edge
        // of a cut-out isn't hatched darker than its middle.
        "artisticCrisscrossEtching" => {
            let g = soft_gray(img, (0.8 * scale).max(0.5));
            let step = ((5.0 * scale).round() as i64).max(4);
            RgbaImage::from_fn(w, h, |x, y| {
                let l = g.get_pixel(x, y)[0];
                let (xi, yi) = (x as i64, y as i64);
                let on = (l < 200 && (xi + yi).rem_euclid(step) == 0)
                    || (l < 130 && (xi - yi).rem_euclid(step) == 0)
                    || (l < 70 && (xi + yi + step / 2).rem_euclid(step) == 0)
                    || (l < 30 && (xi - yi + step / 2).rem_euclid(step) == 0);
                let v = if on { 40 } else { 255 };
                Rgba([v, v, v, img.get_pixel(x, y)[3]])
            })
        }
        // Diffused glow: light areas bloom softly, with fine grain.
        // As in the etching, clear pixels count for nothing, so light areas bloom up to a
        // cut-out's edge.
        "artisticGlowDiffused" => {
            let glow = soft_gray(img, (8.0 * scale).max(2.0));
            RgbaImage::from_fn(w, h, |x, y| {
                let p = img.get_pixel(x, y);
                let bloom = (glow.get_pixel(x, y)[0] as f32 / 255.0).powi(2) * 0.6;
                let grain = (noise(x, y, 5) - 0.5) * 12.0;
                let c = |v: u8| {
                    let base = v as f32 * 0.85;
                    byte(base + (255.0 - base) * bloom + grain)
                };
                Rgba([c(p[0]), c(p[1]), c(p[2]), p[3]])
            })
        }
        _ => return None,
    };
    Some(out)
}

/// Decodes `data`, applies `effect` and encodes a PNG.
fn process(effect: &str, data: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(data).map_err(|_| bad("picture.artisticEffect", "this picture's format can't be processed"))?;
    let img = if img.width().max(img.height()) > MAX_SIDE { img.thumbnail(MAX_SIDE, MAX_SIDE) } else { img };
    let out = apply(effect, &img.to_rgba8()).ok_or_else(|| bad("picture.artisticEffect", "unknown effect"))?;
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
    use super::*;

    /// A gradient with a dark disc, a light square, fine detail and a clear corner.
    fn picture() -> RgbaImage {
        RgbaImage::from_fn(64, 48, |x, y| {
            let (dx, dy) = (x as f32 - 20.0, y as f32 - 24.0);
            let a = if x > 52 && y < 8 { 0 } else { 255 };
            if dx * dx + dy * dy < 100.0 {
                Rgba([30, 40, 90, a])
            } else if (40..56).contains(&x) && (20..36).contains(&y) {
                Rgba([240, 230, 120, a])
            } else {
                Rgba([(x * 4) as u8, (y * 5) as u8, ((x + y) * 2 + (x % 3) * 20) as u8, a])
            }
        })
    }

    /// How much neighbouring pixels differ, summed over the picture.
    fn detail(img: &RgbaImage) -> u64 {
        img.enumerate_pixels()
            .filter(|(x, _, _)| *x + 1 < img.width())
            .map(|(x, y, p)| (0..3).map(|c| u64::from(p[c].abs_diff(img.get_pixel(x + 1, y)[c]))).sum::<u64>())
            .sum()
    }

    #[test]
    fn every_effect_changes_the_picture_its_own_way_and_the_same_each_time() {
        let img = picture();
        let outs: Vec<(&str, RgbaImage)> = EFFECTS
            .iter()
            .map(|(e, _)| {
                let out = apply(e, &img).unwrap_or_else(|| panic!("{e} is listed but not drawn"));
                assert_eq!(out.dimensions(), img.dimensions(), "{e}");
                assert_ne!(out, img, "{e} left the picture as it was");
                assert_eq!(apply(e, &img), Some(out.clone()), "{e} gave a different picture the second time");
                (*e, out)
            })
            .collect();
        for (i, (a, x)) in outs.iter().enumerate() {
            for (b, y) in &outs[i + 1..] {
                assert_ne!(x, y, "{a} and {b} draw the same picture");
            }
        }
        assert!(apply("artisticBogus", &img).is_none());
    }

    /// The effects from #3077 on; the first seven are older (Blur, for one, softens alpha too).
    const ADDED: usize = 7;

    #[test]
    fn the_added_effects_change_a_flat_colour() {
        let flat = RgbaImage::from_pixel(32, 24, Rgba([200, 30, 30, 255]));
        for (e, _) in &EFFECTS[ADDED..] {
            assert_ne!(apply(e, &flat).unwrap(), flat, "{e} does nothing to a flat colour");
        }
    }

    /// A cut-out picture looks the same whatever colour its clear pixels happen to hold.
    #[test]
    fn the_added_effects_never_show_the_colour_under_clear_pixels() {
        let cut_out = |hidden: [u8; 3]| {
            RgbaImage::from_fn(48, 40, |x, y| {
                let (dx, dy) = (x as f32 - 24.0, y as f32 - 20.0);
                if dx * dx + dy * dy < 150.0 { Rgba([220, 60, 40, 255]) } else { Rgba([hidden[0], hidden[1], hidden[2], 0]) }
            })
        };
        let (on_black, on_white) = (cut_out([0, 0, 0]), cut_out([255, 255, 255]));
        for (e, _) in &EFFECTS[ADDED..] {
            let (a, b) = (apply(e, &on_black).unwrap(), apply(e, &on_white).unwrap());
            let seen = |img: &RgbaImage| img.pixels().zip(on_black.pixels()).filter(|(_, i)| i[3] > 0).map(|(o, _)| *o).collect::<Vec<_>>();
            assert_eq!(seen(&a), seen(&b), "{e}");
        }
    }

    /// A lone opaque pixel among clear ones keeps its colour through a wide soft blur: the only
    /// colour around is its own, so unpremultiplied it is that colour again, not black (#3077).
    #[test]
    fn a_wide_soft_blur_keeps_a_lone_pixel_s_colour() {
        let colour = Rgba([250, 240, 230, 255]);
        let lone = RgbaImage::from_fn(81, 81, |x, y| if (x, y) == (40, 40) { colour } else { Rgba([0, 0, 0, 0]) });
        // Smooth Pastels' sigma on a 3000 × 3000 picture
        let out = soft(&lone, 10.6);
        // The pixel and the faint ring the blur spreads around it.
        for (x, y) in [(40, 40), (41, 40)] {
            let p = out.get_pixel(x, y);
            for c in 0..3 {
                assert!(p[c].abs_diff(colour[c]) <= 1, "({x}, {y}) channel {c}: {p:?} from {colour:?}");
            }
        }
    }

    #[test]
    fn crisscross_etching_is_grey_with_more_lines_where_the_picture_is_darker() {
        let flat = |v: u8| RgbaImage::from_pixel(40, 40, Rgba([v, v, v, 255]));
        let lines = |img: &RgbaImage| {
            let out = apply("artisticCrisscrossEtching", img).unwrap();
            assert!(out.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
            out.pixels().filter(|p| p[0] < 128).count()
        };
        let (light, mid, dark) = (lines(&flat(230)), lines(&flat(150)), lines(&flat(20)));
        assert!(light < mid && mid < dark, "{light} {mid} {dark}");
    }

    #[test]
    fn marker_uses_fewer_colours_and_paint_strokes_less_fine_detail() {
        let img = picture();
        let colours = |img: &RgbaImage| img.pixels().map(|p| [p[0], p[1], p[2]]).collect::<std::collections::HashSet<_>>().len();
        let marker = apply("artisticMarker", &img).unwrap();
        assert!(colours(&marker) < colours(&img) / 4, "{} from {}", colours(&marker), colours(&img));
        let strokes = apply("artisticPaintStrokes", &img).unwrap();
        assert!(detail(&strokes) < detail(&img), "{} from {}", detail(&strokes), detail(&img));
    }

    /// The opaque part of a cut-out gets the hatching and glow a picture of that colour
    /// everywhere gets: the clear pixels beside it don't darken its tone (#3077).
    #[test]
    fn etching_and_glow_tone_ignores_clear_pixels_beside_a_cut_out() {
        // Grey 140 is just over the etching's second hatch (130): darkened by the clear pixels
        // beside it, every edge of the square would get that hatch.
        let colour = Rgba([140, 140, 140, 255]);
        let full = RgbaImage::from_pixel(60, 60, colour);
        let cut_out = RgbaImage::from_fn(60, 60, |x, y| if (15..45).contains(&x) && (15..45).contains(&y) { colour } else { Rgba([0, 0, 0, 0]) });
        let differ = |e: &str| {
            let (a, b) = (apply(e, &full).unwrap(), apply(e, &cut_out).unwrap());
            b.enumerate_pixels()
                .filter(|(x, y, p)| p[3] > 0 && (0..3).any(|c| p[c].abs_diff(a.get_pixel(*x, *y)[c]) > 2))
                .map(|(x, y, _)| (x, y))
                .collect::<Vec<_>>()
        };
        let (etching, glow) = (differ("artisticCrisscrossEtching"), differ("artisticGlowDiffused"));
        assert!(etching.is_empty() && glow.is_empty(), "etching differs at {etching:?}, glow at {glow:?}");
    }

    /// A picture smaller than one bubble, or the cut-off cells at its right and bottom edges,
    /// gets a whole squashed bubble, not the dark gap around one.
    #[test]
    fn mosaic_bubbles_fill_cells_cut_off_by_the_edge() {
        // Pictures this small have the smallest cell, 6 pixels: 13 by 13 ends in a cut-off
        // column and row one pixel wide.
        const CELL: u32 = 6;
        for (w, h) in [(1, 1), (13, 13)] {
            let img = RgbaImage::from_pixel(w, h, Rgba([120, 160, 200, 255]));
            let out = apply("artisticMosiaicBubbles", &img).unwrap();
            let middle = |x0: u32, x1: u32| x0 + (x1 - x0) / 2;
            // The middle of the last (cut-off) cell in each direction.
            let (x, y) = (middle(w / CELL * CELL, w), middle(h / CELL * CELL, h));
            let (base, l) = (luma(img.get_pixel(0, 0)), luma(out.get_pixel(x, y)));
            assert!(l > base * 0.9, "{w}x{h} at ({x}, {y}): {l} from {base}");
        }
    }

    #[test]
    fn mosaic_bubbles_on_a_flat_colour_are_lighter_and_darker_than_it() {
        let img = RgbaImage::from_pixel(60, 60, Rgba([120, 160, 200, 255]));
        let out = apply("artisticMosiaicBubbles", &img).unwrap();
        let (base, l) = (luma(img.get_pixel(0, 0)), out.pixels().map(luma).collect::<Vec<_>>());
        assert!(l.iter().any(|v| *v > base + 20.0) && l.iter().any(|v| *v < base - 20.0), "lit bubbles with dark gaps");
    }
}
