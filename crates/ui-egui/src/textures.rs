//! Texture sizing, conversion and sampling shared by the editor and slide show.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_model::{Master, Presentation, Slide};
use deckcraft_render::Image;
use egui::{ColorImage, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode};

/// Snap `rect` onto the physical pixel grid.
///
/// The editor draws the slide as a texture of device pixels. A rect that starts or ends
/// between pixels is sampled with a linear filter, so every glyph edge is a blend of two
/// texels and small text looks soft. On a Retina display that offset is half a point, which
/// is the whole edge of an editing-size glyph. The slide show draws much larger glyphs, so
/// the same blend is not visible there (#184).
pub fn device_pixel_rect(rect: egui::Rect, ppp: f32) -> egui::Rect {
    if !ppp.is_finite() || ppp <= 0.0 || !rect.is_finite() {
        return rect;
    }
    let snap = |v: f32| {
        let p = v * ppp;
        if p.is_finite() { p.round() / ppp } else { v }
    };
    let min = egui::pos2(snap(rect.min.x), snap(rect.min.y));
    let step = 1.0 / ppp;
    let max = egui::pos2(snap(rect.max.x).max(min.x + step), snap(rect.max.y).max(min.y + step));
    egui::Rect::from_min_max(min, max)
}

/// Editor slide textures. Nearest magnification keeps a texel that is stretched by a
/// fraction of a pixel from blurring the glyph; minification still blends when many texels
/// share a screen pixel.
pub fn editor_texture_options() -> TextureOptions {
    TextureOptions {
        magnification: TextureFilter::Nearest,
        minification: TextureFilter::Linear,
        wrap_mode: TextureWrapMode::ClampToEdge,
        mipmap_mode: None,
    }
}

/// Converts renderer pixels for upload, optionally using the editor's grayscale view.
pub fn to_color_image(img: &Image, grayscale: bool) -> ColorImage {
    let w = img.width as usize;
    let h = img.height as usize;
    let mut px = Vec::with_capacity(w * h);
    for c in img.pixels.as_chunks::<4>().0 {
        let (r, g, b, a) = (c[0], c[1], c[2], c[3]);
        if grayscale {
            let y = ((r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8) as u8;
            px.push(egui::Color32::from_rgba_premultiplied(y, y, y, a));
        } else {
            px.push(egui::Color32::from_rgba_premultiplied(r, g, b, a));
        }
    }
    px.resize(w * h, egui::Color32::TRANSPARENT);
    ColorImage::new([w, h], px)
}

/// The largest texture side the renderer (GPU or software fallback) takes; egui panics on
/// a bigger texture.
pub fn max_side(ctx: &egui::Context) -> u32 {
    ctx.input(|i| i.max_texture_side).clamp(1, u32::MAX as usize) as u32
}

/// `(w, h)` scaled down, keeping its shape, so neither side exceeds `max` (and none is 0).
/// Render sizes go through this so a huge display, DPI or slide shape doesn't render a
/// picture the GPU can't hold.
pub fn fit_size((w, h): (u32, u32), max: u32) -> (u32, u32) {
    let (w, h, max) = (w.max(1), h.max(1), max.max(1));
    let big = w.max(h);
    if big <= max {
        return (w, h);
    }
    let k = max as f64 / big as f64;
    (((w as f64 * k).floor() as u32).clamp(1, max), ((h as f64 * k).floor() as u32).clamp(1, max))
}

/// `img` shrunk by whole-pixel box averaging until both sides fit `max`.
pub fn shrink_to(img: ColorImage, max: u32) -> ColorImage {
    let [w, h] = img.size;
    let max = max.max(1) as usize;
    if w <= max && h <= max {
        return img;
    }
    let f = w.max(h).div_ceil(max);
    let (nw, nh) = (w.div_ceil(f).max(1), h.div_ceil(f).max(1));
    let mut px = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for sy in y * f..((y + 1) * f).min(h) {
                for sx in x * f..((x + 1) * f).min(w) {
                    if let Some(c) = img.pixels.get(sy * w + sx) {
                        for (a, v) in acc.iter_mut().zip(c.to_array()) {
                            *a += v as u32;
                        }
                        n += 1;
                    }
                }
            }
            let n = n.max(1);
            px.push(egui::Color32::from_rgba_premultiplied((acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8, (acc[3] / n) as u8));
        }
    }
    ColorImage::new([nw, nh], px)
}

/// Upload a texture, shrunk to the renderer's limit if need be.
pub fn upload(ctx: &egui::Context, name: impl Into<String>, img: ColorImage) -> TextureHandle {
    ctx.load_texture(name, shrink_to(img, max_side(ctx)), TextureOptions::LINEAR)
}

/// Replace a texture's picture, shrunk to the renderer's limit if need be.
pub fn replace(ctx: &egui::Context, tex: &mut TextureHandle, img: ColorImage) {
    tex.set(shrink_to(img, max_side(ctx)), TextureOptions::LINEAR);
}

/// [`upload`] for editor slide pictures, drawn on the device pixel grid with
/// [`editor_texture_options`] (#184).
pub fn upload_editor(ctx: &egui::Context, name: impl Into<String>, img: ColorImage) -> TextureHandle {
    ctx.load_texture(name, shrink_to(img, max_side(ctx)), editor_texture_options())
}

/// The master that owns the slide's layout.
pub(crate) fn master_of(p: &Presentation, slide: &Slide) -> Option<Arc<Master>> {
    p.masters.iter().find(|m| m.layout(slide.layout).is_some()).cloned()
}

const MATH_ATLAS: usize = 2048;
const MATH_ATLAS_PAGES: usize = 4;
const MATH_ATLAS_GAP: usize = 2;

/// Packed white-ink atlas for equation ribbon tiles and symbol previews.
#[derive(Default)]
pub(crate) struct MathAtlas {
    pages: Vec<AtlasPage>,
    uv: HashMap<String, (usize, egui::Rect)>,
    frame: u64,
    budget: u32,
}

#[derive(Default)]
struct AtlasPage {
    tex: Option<TextureHandle>,
    x: usize,
    y: usize,
    row_h: usize,
    used: u64,
}

impl AtlasPage {
    fn place(&mut self, w: usize, h: usize) -> Option<[usize; 2]> {
        if w == 0 || h == 0 || w > MATH_ATLAS || h > MATH_ATLAS {
            return None;
        }
        let (mut x, mut y, mut row_h) = (self.x, self.y, self.row_h);
        if x.saturating_add(w) > MATH_ATLAS {
            x = 0;
            y = y.saturating_add(row_h).saturating_add(MATH_ATLAS_GAP);
            row_h = 0;
        }
        if y.saturating_add(h) > MATH_ATLAS {
            return None;
        }
        self.x = x.saturating_add(w).saturating_add(MATH_ATLAS_GAP);
        self.y = y;
        self.row_h = row_h.max(h);
        Some([x, y])
    }

    fn reset(&mut self) {
        self.x = 0;
        self.y = 0;
        self.row_h = 0;
        if let Some(tex) = &mut self.tex {
            tex.set(ColorImage::filled([MATH_ATLAS, MATH_ATLAS], egui::Color32::TRANSPARENT), TextureOptions::LINEAR);
        }
    }
}

impl MathAtlas {
    fn get(&mut self, frame: u64, key: &str) -> Option<(egui::TextureId, egui::Rect)> {
        let (page, uv) = *self.uv.get(key)?;
        let p = self.pages.get_mut(page)?;
        let id = p.tex.as_ref()?.id();
        p.used = frame;
        Some((id, uv))
    }

    fn add(&mut self, ctx: &egui::Context, frame: u64, key: &str, img: ColorImage) -> Option<(egui::TextureId, egui::Rect)> {
        let [w, h] = img.size;
        if w == 0 || h == 0 || w > MATH_ATLAS || h > MATH_ATLAS {
            return None;
        }
        let mut spot = self.pages.iter_mut().enumerate().find_map(|(i, p)| p.place(w, h).map(|at| (i, at)));
        if spot.is_none() && self.pages.len() < MATH_ATLAS_PAGES {
            let mut p = AtlasPage::default();
            spot = p.place(w, h).map(|at| (self.pages.len(), at));
            self.pages.push(p);
        }
        if spot.is_none() {
            let (i, p) = self.pages.iter_mut().enumerate().filter(|(_, p)| p.used != frame).min_by_key(|(_, p)| p.used)?;
            p.reset();
            self.uv.retain(|_, (page, _)| *page != i);
            spot = p.place(w, h).map(|at| (i, at));
        }
        let (i, at) = spot?;
        let p = self.pages.get_mut(i)?;
        let tex = p.tex.get_or_insert_with(|| {
            ctx.load_texture(
                format!("math_atlas_{i}"),
                ColorImage::filled([MATH_ATLAS, MATH_ATLAS], egui::Color32::TRANSPARENT),
                TextureOptions::LINEAR,
            )
        });
        tex.set_partial(at, img, TextureOptions::LINEAR);
        p.used = frame;
        let s = MATH_ATLAS as f32;
        let uv = egui::Rect::from_min_max(egui::pos2(at[0] as f32 / s, at[1] as f32 / s), egui::pos2((at[0] + w) as f32 / s, (at[1] + h) as f32 / s));
        self.uv.insert(key.to_string(), (i, uv));
        Some((tex.id(), uv))
    }

    /// An equation rasterised for a gallery tile or button, with empty slots shown, packed into
    /// [`MathAtlas`] as a white ink mask tinted with the theme's text colour.
    pub(crate) fn preview(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        nodes: &[deckcraft_model::math::MNode],
        display: bool,
        pt: f32,
        size: egui::Vec2,
    ) -> Option<(egui::TextureId, egui::Rect)> {
        let ppp = ctx.pixels_per_point();
        let k = format!("math:{key}:{pt}:{}x{}:{ppp}", size.x, size.y);
        let frame = ctx.cumulative_frame_nr();
        if let Some(hit) = self.get(frame, &k) {
            return Some(hit);
        }
        if frame != self.frame {
            self.frame = frame;
            self.budget = 0;
        }
        if self.budget > 8 {
            ctx.request_repaint();
            return None;
        }
        self.budget += 1;
        let img = deckcraft_render::render_math_preview(nodes, display, pt, size.x, size.y, ppp);
        let w = img.width as usize;
        let h = img.height as usize;
        let mut px = Vec::with_capacity(w * h);
        for c in img.pixels.as_chunks::<4>().0 {
            let [r, g, b, a] = *c;
            let lum = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
            let ink = 255u32.saturating_sub(lum.min(255)) * u32::from(a) / 255;
            px.push(egui::Color32::from_white_alpha(u8::try_from(ink).unwrap_or(u8::MAX)));
        }
        px.resize(w * h, egui::Color32::TRANSPARENT);
        self.add(ctx, frame, &k, ColorImage::new([w, h], px))
    }
}

#[cfg(test)]
mod tests {
    use super::device_pixel_rect;
    use egui::{Rect, pos2, vec2};

    fn on_grid(v: f32, ppp: f32) -> bool {
        let px = v * ppp;
        (px - px.round()).abs() < 1e-3
    }

    #[test]
    fn a_retina_slide_rect_lands_on_device_pixels() {
        let ppp = 2.0;
        let r = Rect::from_min_size(pos2(10.3, 20.25), vec2(100.2, 50.4));
        let s = device_pixel_rect(r, ppp);
        assert!(on_grid(s.min.x, ppp) && on_grid(s.min.y, ppp) && on_grid(s.max.x, ppp) && on_grid(s.max.y, ppp));
        assert!(s.width() > 0.0 && s.height() > 0.0);
        // One texture pixel per device pixel: the snapped size is an integer pixel count.
        let px = ((s.width() * ppp).round() as u32, (s.height() * ppp).round() as u32);
        assert!((s.width() / px.0 as f32 * ppp - 1.0).abs() < 1e-3);
        assert!((s.height() / px.1 as f32 * ppp - 1.0).abs() < 1e-3);
        let aligned = Rect::from_min_max(pos2(1.0, 2.5), pos2(80.0, 40.0));
        assert_eq!(device_pixel_rect(aligned, ppp), aligned);
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    #[test]
    fn render_sizes_and_pictures_shrink_to_the_limit_keeping_their_shape() {
        assert_eq!(fit_size((195, 10920), 2048), (36, 2048));
        assert_eq!(fit_size((3000, 1500), 2048), (2048, 1024));
        assert_eq!(fit_size((800, 600), 2048), (800, 600));
        assert_eq!(fit_size((0, 0), 0), (1, 1));
        // A 5000 × 3 picture: half red, half blue, averaged down to 1667 × 1.
        let img = ColorImage::new(
            [5000, 3],
            (0..3)
                .flat_map(|y| (0..5000).map(move |x| (x, y)))
                .map(|(x, _)| if x < 2500 { egui::Color32::RED } else { egui::Color32::BLUE })
                .collect(),
        );
        let small = shrink_to(img, 2048);
        assert_eq!(small.size, [1667, 1]);
        assert_eq!(small.pixels[0], egui::Color32::RED);
        assert_eq!(small.pixels[1666], egui::Color32::BLUE);
        let ok = ColorImage::filled([10, 10], egui::Color32::WHITE);
        assert_eq!(shrink_to(ok.clone(), 2048).size, ok.size);
    }
}
