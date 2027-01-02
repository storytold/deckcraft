//! Fills: solid, gradient, picture and pattern paints.

use deckcraft_color::Rgba;
use deckcraft_geom::preset::FillMode;
use deckcraft_model::resolve::Ctx;
use deckcraft_model::style::{ColorRef, Fill, GradientFlip, GradientShape, PictureFill, PictureMode};
use deckcraft_model::{PhType, Presentation};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use vello_cpu::{RenderContext, peniko};

use crate::{color, images, shade};

#[allow(clippy::too_many_arguments)]
pub fn fill_path(
    ctx: &mut RenderContext,
    rctx: &Ctx,
    fill: &Fill,
    ph: Option<Rgba>,
    path: &BezPath,
    bounds: Rect,
    m: Affine,
    mode: FillMode,
    alpha: f64,
    pres: &Presentation,
) {
    ctx.set_transform(m);
    match fill {
        Fill::None | Fill::Group | Fill::Background => {}
        Fill::Solid { color: c } => {
            let col = shade(rctx.color(c, ph), mode);
            ctx.set_paint(color(col, alpha));
            ctx.fill_path(path);
        }
        Fill::Gradient(g) => {
            if g.stops.is_empty() {
                return;
            }
            // `rotWithShape="0"`: the gradient keeps to the slide's axes when the shape is
            // rotated or flipped, laid out over the box the shape covers on the slide.
            let c = m.as_coeffs();
            let turned = c[1].abs() > 1e-9 || c[2].abs() > 1e-9 || c[0] < 0.0 || c[3] < 0.0;
            let path_kind = matches!(&g.shape, GradientShape::Path { path: k, .. } if matches!(k.as_str(), "rect" | "shape"));
            if !g.rotate_with_shape && turned && !path_kind && m.determinant().abs() > 1e-12 {
                let on_slide = m.transform_rect_bbox(bounds);
                let upright = deckcraft_model::style::Gradient { rotate_with_shape: true, ..g.clone() };
                let paint_path = m * path.clone();
                fill_path(ctx, rctx, &Fill::Gradient(upright), ph, &paint_path, on_slide, Affine::IDENTITY, mode, alpha, pres);
                return;
            }
            // A linear gradient spans its tile rectangle (the shape's box unless `tileRect` moves
            // its edges); a radial one ends on the circle around it, from a focus placed in the
            // shape's own box (PowerPoint's "from corner" presets centre the tile on the corner).
            let tile = tile_box(bounds, g.tile);
            let mut stops: Vec<(f64, Rgba)> = g.stops.iter().map(|s| (s.pos.clamp(0.0, 1.0), shade(rctx.color(&s.color, ph), mode))).collect();
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Rectangle and outline paths: rasterised (see `pathgrad`).
            if let GradientShape::Path { path: kind, focus } = &g.shape
                && matches!(kind.as_str(), "rect" | "shape")
            {
                let ramp = crate::ramp::expand(&stops);
                if g.tile.iter().all(|v| *v == 0.0) {
                    crate::pathgrad::fill(ctx, kind, *focus, &ramp, bounds, path, m, alpha);
                } else {
                    crate::pathgrad::fill_tiled_flipped(ctx, kind, *focus, &ramp, bounds, tile, g.flip.unwrap_or(GradientFlip::None), path, m, alpha);
                }
                return;
            }
            // PowerPoint's ramp between stops (linear light, S-shaped), see `ramp`.
            let expanded = crate::ramp::expand(&stops);
            // A tile rectangle that leaves part of the shape uncovered repeats across the rest of
            // it (mirrored on the axes `flip` names), as ECMA-376 lays out `a:tileRect`.
            if !covers(tile, bounds) {
                let flip = g.flip.map(deckcraft_model::style::GradientFlip::xml).unwrap_or("none");
                let flip = (matches!(flip, "x" | "xy"), matches!(flip, "y" | "xy"));
                let e = 1e-9 * bounds.width().abs().max(bounds.height().abs()).max(1.0);
                // An axis the tile already spans pads, as the untiled gradient does, so edge pixels do not wrap to the tile's far end.
                let ext = |spans: bool, mirror: bool| {
                    if spans {
                        peniko::Extend::Pad
                    } else if mirror {
                        peniko::Extend::Reflect
                    } else {
                        peniko::Extend::Repeat
                    }
                };
                let extend = (
                    ext(tile.x0 <= bounds.x0 + e && tile.x1 >= bounds.x1 - e, flip.0),
                    ext(tile.y0 <= bounds.y0 + e && tile.y1 >= bounds.y1 - e, flip.1),
                );
                match &g.shape {
                    GradientShape::Linear { angle, .. } => {
                        let (s, e) = linear_ends(*angle, tile);
                        let v = e - s;
                        let len2 = v.hypot2();
                        let position = |p: Point| if len2 > 1e-18 { ((p - s).dot(v) / len2).clamp(0.0, 1.0) } else { 0.0 };
                        fill_tiled(ctx, position, linear_uniform(*angle), &expanded, tile, extend, path, m, alpha);
                    }
                    GradientShape::Path { focus, .. } => {
                        // An unusable focus centers the circle in the tile, as `circle_gradient` does.
                        let (f, c, r) = circle_ends(*focus, bounds, tile).unwrap_or_else(|| {
                            let c = tile.center();
                            (c, c, (tile.width().hypot(tile.height()) / 2.0).max(1e-6))
                        });
                        fill_tiled(ctx, |p| circle_position(f, c, r, p), (false, false), &expanded, tile, extend, path, m, alpha);
                    }
                }
                return;
            }
            let stops: Vec<peniko::ColorStop> =
                expanded.into_iter().map(|(o, c)| peniko::ColorStop { offset: o as f32, color: color(c, alpha).into() }).collect();
            let grad = match &g.shape {
                GradientShape::Linear { angle, .. } => {
                    let (s, e) = linear_ends(*angle, tile);
                    peniko::Gradient::new_linear(s, e).with_stops(stops.as_slice())
                }
                GradientShape::Path { focus, .. } => circle_gradient(*focus, bounds, tile).with_stops(stops.as_slice()),
            };
            ctx.set_paint(grad);
            ctx.fill_path(path);
        }
        Fill::Picture(pf) => {
            // `rotWithShape="0"`: upright on the slide, stretched over the box the turned shape
            // covers, clipped to it.
            let c = m.as_coeffs();
            let turned = c[1].abs() > 1e-9 || c[2].abs() > 1e-9 || c[0] < 0.0 || c[3] < 0.0;
            if pf.upright && turned && m.determinant().abs() > 1e-12 {
                let on_slide = m.transform_rect_bbox(bounds);
                let on_path = m * path.clone();
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_clip_layer(&on_path);
                // Drawn in device pixels, so a tile (given in shape units) is sized to pixels first.
                let tiled = tiled_per_point(fill, (c[0].hypot(c[1]), c[2].hypot(c[3])));
                let upright = if let Fill::Picture(p) = tiled.as_ref() { p } else { pf };
                picture(ctx, pres, &resolved(rctx, upright, ph), on_slide, Affine::IDENTITY, None);
                ctx.pop_layer();
                return;
            }
            ctx.push_clip_layer(path);
            picture(ctx, pres, &resolved(rctx, pf, ph), bounds, m, None);
            ctx.pop_layer();
        }
        Fill::Pattern(p) => {
            let fg = rctx.color(&p.fg, ph);
            let bg = rctx.color(&p.bg, ph);
            crate::pattern::fill(ctx, &p.preset, fg, bg, alpha, path, m);
        }
    }
}

/// `pf` with its duotone colours resolved to plain RGB against the slide's colours and the
/// placeholder colour `ph` (theme background pictures recolour with `phClr`), so the decoded-image
/// cache can apply and key them without a colour scheme.
pub fn resolved<'a>(rctx: &Ctx, pf: &'a PictureFill, ph: Option<Rgba>) -> std::borrow::Cow<'a, PictureFill> {
    let Some((d, l)) = &pf.adjust.duotone else { return std::borrow::Cow::Borrowed(pf) };
    let mut out = pf.clone();
    out.adjust.duotone = Some((ColorRef::rgb(rctx.color(d, ph)), ColorRef::rgb(rctx.color(l, ph))));
    std::borrow::Cow::Owned(out)
}

/// `bounds` with its edges moved in by `tile` (left, top, right, bottom insets as fractions of its
/// size; negative moves them out), as `a:tileRect` and `a:fillRect` lay out a fill.
pub fn tile_box(bounds: Rect, tile: [f64; 4]) -> Rect {
    if tile.iter().all(|v| *v == 0.0) || tile.iter().any(|v| !v.is_finite()) {
        return bounds;
    }
    let (w, h) = (bounds.width(), bounds.height());
    let [l, t, r, b] = tile;
    let x0 = bounds.x0 + l * w;
    let x1 = bounds.x1 - r * w;
    let y0 = bounds.y0 + t * h;
    let y1 = bounds.y1 - b * h;
    // An inverted tile (insets past each other) lays out nothing sensible: keep the box.
    if x1 - x0 <= 1e-9 || y1 - y0 <= 1e-9 { bounds } else { Rect::new(x0, y0, x1, y1) }
}

/// The paint of a gradient of `shape` with `stops` (position, colour) spanning `bounds`, faded
/// by `alpha`, ramping between stops as PowerPoint does (see `ramp`).
pub fn gradient(shape: &GradientShape, mut stops: Vec<(f64, Rgba)>, bounds: Rect, alpha: f64) -> peniko::Gradient {
    for s in &mut stops {
        s.0 = s.0.clamp(0.0, 1.0);
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let stops: Vec<peniko::ColorStop> =
        crate::ramp::expand(&stops).into_iter().map(|(o, c)| peniko::ColorStop { offset: o as f32, color: color(c, alpha).into() }).collect();
    match shape {
        GradientShape::Linear { angle, .. } => {
            // Angle measured clockwise from left→right; span the bounds along that direction.
            let a = angle.to_radians();
            let (dx, dy) = (a.cos(), a.sin());
            let c = bounds.center();
            let half = (bounds.width() * dx.abs() + bounds.height() * dy.abs()) / 2.0;
            peniko::Gradient::new_linear(Point::new(c.x - dx * half, c.y - dy * half), Point::new(c.x + dx * half, c.y + dy * half))
                .with_stops(stops.as_slice())
        }
        GradientShape::Path { focus, .. } => circle_gradient(*focus, bounds, bounds).with_stops(stops.as_slice()),
    }
}

/// A `circle` path gradient over `bounds` with focus rectangle `focus` (`fillToRect` insets, as
/// fractions). As PowerPoint draws it (fitted to its exports): the first stop is a point at the
/// focus (the middle of the focus rectangle) and the last is the circle around the whole box (its
/// centre, half its diagonal), with circles in between moving from one to the other. A focus off
/// the centre so bunches the colours on its near side; a gradient "from a corner" reaches its
/// last colour at that corner too, not only at the far one.
///
/// With a tile rectangle (`tile`, otherwise `bounds` itself) the end circle is the one around
/// the tile, while the focus stays placed in `bounds`.
pub fn circle_gradient(focus: [f64; 4], bounds: Rect, tile: Rect) -> peniko::Gradient {
    match circle_ends(focus, bounds, tile) {
        Some((f, c, r)) => peniko::Gradient::new_two_point_radial(f, 0.0, c, r as f32),
        None => peniko::Gradient::new_radial(tile.center(), (tile.width().hypot(tile.height()) / 2.0).max(1e-6) as f32),
    }
}

/// The focus, centre and radius of [`circle_gradient`]'s circles, or `None` when one of them is
/// not finite.
fn circle_ends(focus: [f64; 4], bounds: Rect, tile: Rect) -> Option<(Point, Point, f64)> {
    let fx = bounds.x0 + bounds.width() * (focus[0] + (1.0 - focus[2])) / 2.0;
    let fy = bounds.y0 + bounds.height() * (focus[1] + (1.0 - focus[3])) / 2.0;
    let c = tile.center();
    let r = (tile.width().hypot(tile.height()) / 2.0).max(1e-6);
    let f = Point::new(fx, fy);
    if !(f.is_finite() && c.is_finite() && r.is_finite()) {
        return None;
    }
    // A focus on or outside the end circle has no circle through it: keep it just inside.
    let d = f - c;
    let f = if d.hypot() > r * 0.999 { c + d * (r * 0.999 / d.hypot()) } else { f };
    Some((f, c, r))
}

/// The colour position of `p` in a circle gradient from the point `f` to the circle of radius `r`
/// around `c` (`f` inside it): the `t` whose circle, of radius `t * r` around `f + t * (c - f)`,
/// passes through `p`, kept to 0..1.
fn circle_position(f: Point, c: Point, r: f64, p: Point) -> f64 {
    let (d, q) = (c - f, p - f);
    // |q - t d|² = t² r², a quadratic in t whose leading coefficient is negative while `f` is
    // inside the circle; its larger root is the one at or past zero.
    let a = d.hypot2() - r * r;
    let b = -2.0 * q.dot(d);
    let k = q.hypot2();
    if a.abs() < 1e-12 {
        return if b.abs() > 1e-12 { (-k / b).clamp(0.0, 1.0) } else { 0.0 };
    }
    let disc = (b * b - 4.0 * a * k).max(0.0);
    let t = (-b - disc.sqrt()) / (2.0 * a);
    if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 }
}

/// The start and end of a linear gradient at `angle` (degrees clockwise from left to right)
/// spanning `tile` along that direction.
fn linear_ends(angle: f64, tile: Rect) -> (Point, Point) {
    let a = angle.to_radians();
    let (dx, dy) = match angle.rem_euclid(360.0) {
        // Exact on the axes, so a horizontal or vertical ramp does not drift along the other axis.
        0.0 => (1.0, 0.0),
        90.0 => (0.0, 1.0),
        180.0 => (-1.0, 0.0),
        270.0 => (0.0, -1.0),
        _ => (a.cos(), a.sin()),
    };
    let c = tile.center();
    let half = (tile.width() * dx.abs() + tile.height() * dy.abs()) / 2.0;
    (Point::new(c.x - dx * half, c.y - dy * half), Point::new(c.x + dx * half, c.y + dy * half))
}

/// The axes (x, y) along which a linear gradient at `angle` does not change: y for a horizontal
/// ramp and x for a vertical one. Only exact multiples of 90 degrees count, so a hard stop in a
/// ramp slightly off the axis keeps its slant.
pub(crate) fn linear_uniform(angle: f64) -> (bool, bool) {
    let a = angle.rem_euclid(180.0);
    (a == 90.0, a == 0.0)
}

/// Whether `tile` reaches every edge of `bounds`, so repeating it would add nothing.
fn covers(tile: Rect, bounds: Rect) -> bool {
    let e = 1e-9 * bounds.width().abs().max(bounds.height().abs()).max(1.0);
    tile.x0 <= bounds.x0 + e && tile.y0 <= bounds.y0 + e && tile.x1 >= bounds.x1 - e && tile.y1 >= bounds.y1 - e
}

/// The color at `t` among the sorted `stops`, linear in premultiplied sRGB between the two around
/// it, as peniko interpolates the untiled gradient (the first or last color beyond the ends).
fn color_at(stops: &[(f64, Rgba)], t: f64) -> Rgba {
    let after = stops.partition_point(|s| s.0 < t);
    match (after.checked_sub(1).and_then(|i| stops.get(i)), stops.get(after)) {
        (Some(a), Some(b)) => {
            let k = if b.0 - a.0 > 1e-12 { (t - a.0) / (b.0 - a.0) } else { 1.0 };
            premultiplied_lerp(a.1, b.1, k)
        }
        (Some(a), None) => a.1,
        (None, Some(b)) => b.1,
        (None, None) => Rgba::BLACK,
    }
}

/// `a` to `b` at `k` (0 to 1) with the color channels weighted by alpha, returned with straight
/// alpha. A fully transparent result keeps the straight mix of the channels.
fn premultiplied_lerp(a: Rgba, b: Rgba, k: f64) -> Rgba {
    let k = if k.is_finite() { k.clamp(0.0, 1.0) } else { 0.0 };
    let (aa, ba) = (a.a as f64, b.a as f64);
    let alpha = aa + (ba - aa) * k;
    if alpha < 0.5 {
        return Rgba { a: 0, ..a.lerp(b, k) };
    }
    let m = |x: u8, y: u8| ((x as f64 * aa + (y as f64 * ba - x as f64 * aa) * k) / alpha).round().clamp(0.0, 255.0) as u8;
    Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: alpha.round().clamp(0.0, 255.0) as u8 }
}

/// Longest side of a tiled gradient's rasterised tile, in output pixels (bilinear sampling smooths
/// the rest; a repeat's seam is then drawn nearest, see `seam_bands`).
const MAX_TILE_SIDE: f64 = 1024.0;

/// Fill `path` with a gradient drawn over `tile` and repeated across the rest of the shape, each
/// axis extended as `extend` says (repeated, mirrored, or padded where the tile spans the shape). `position` gives the colour position (0
/// to 1) of a point in shape units, and `uniform` marks the axes (x, y) along which it does not
/// change, which are rasterized one texel wide. `stops` are sorted and expanded (see `ramp::expand`), the
/// colours are faded by `alpha`, and `m` maps the path to the output.
#[allow(clippy::too_many_arguments)]
fn fill_tiled(
    ctx: &mut RenderContext,
    position: impl Fn(Point) -> f64,
    uniform: (bool, bool),
    stops: &[(f64, Rgba)],
    tile: Rect,
    extend: (peniko::Extend, peniko::Extend),
    path: &BezPath,
    m: Affine,
    alpha: f64,
) {
    if !(tile.is_finite() && tile.width() > 0.0 && tile.height() > 0.0) || stops.is_empty() {
        return;
    }
    let ((pw, capped_w), (ph, capped_h)) = tile_raster(tile, m, uniform);
    let a = alpha.clamp(0.0, 1.0);
    let mut data = Vec::with_capacity((pw * ph) as usize);
    for j in 0..ph {
        for i in 0..pw {
            let p = Point::new(tile.x0 + (i as f64 + 0.5) / pw as f64 * tile.width(), tile.y0 + (j as f64 + 0.5) / ph as f64 * tile.height());
            let col = color_at(stops, position(p));
            let ca = (col.a as f64 * a).round().clamp(0.0, 255.0);
            let mul = |v: u8| (v as f64 * ca / 255.0).round().clamp(0.0, 255.0) as u8;
            data.push(vello_cpu::color::PremulRgba8 { r: mul(col.r), g: mul(col.g), b: mul(col.b), a: ca as u8 });
        }
    }
    let pm = std::sync::Arc::new(vello_cpu::Pixmap::from_parts(data, pw as u16, ph as u16));
    let image = |quality| vello_cpu::Image {
        image: vello_cpu::ImageSource::Pixmap(pm.clone()),
        sampler: peniko::ImageSampler { x_extend: extend.0, y_extend: extend.1, quality, alpha: 1.0 },
    };
    let paint_transform = Affine::translate(tile.origin().to_vec2()) * Affine::scale_non_uniform(tile.width() / pw as f64, tile.height() / ph as f64);
    ctx.set_transform(m);
    // A capped raster's texels span more than one output pixel, so bilinear sampling would spread a
    // repeat's seam over several. The bands around those seams are drawn again, sampled nearest.
    let repeats = |e: peniko::Extend, capped: bool| capped && matches!(e, peniko::Extend::Repeat);
    let texel = (tile.width() / pw as f64, tile.height() / ph as f64);
    let bands = seam_bands(path.bounding_box(), tile, texel, (repeats(extend.0, capped_w), repeats(extend.1, capped_h)));
    if bands.is_some() {
        // A group of its own, so the second pass replaces the first instead of adding to its opacity.
        ctx.push_layer(None, None, None, None, None);
    }
    // Bilinear: at output resolution a repeat's seam mixes the two tile ends only in the one
    // output pixel it crosses, as an antialiased edge does.
    ctx.set_paint(image(peniko::ImageQuality::Medium));
    ctx.set_paint_transform(paint_transform);
    ctx.fill_path(path);
    if let Some(bands) = bands {
        let copy = peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::Copy);
        // Nonzero, so the clip is the union of bands that cross.
        let rule = *ctx.fill_rule();
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.push_layer(Some(&bands), Some(copy), None, None, None);
        ctx.set_fill_rule(rule);
        ctx.set_paint(image(peniko::ImageQuality::Low));
        ctx.set_paint_transform(paint_transform);
        ctx.fill_path(path);
        ctx.pop_layer();
        ctx.pop_layer();
    }
    ctx.reset_paint_transform();
}

/// The texel counts (width, height) of the raster of `tile` drawn through `m`, each with whether
/// it was capped at `MAX_TILE_SIDE`. When the full raster would hold more than `MIN_FLAT_TEXELS`
/// texels, an axis `uniform` marks is one texel and never capped.
pub(crate) fn tile_raster(tile: Rect, m: Affine, uniform: (bool, bool)) -> ((u32, bool), (u32, bool)) {
    // A small tile keeps its full raster: at one texel per output pixel the sampler can draw it nearest.
    const MIN_FLAT_TEXELS: u32 = 256 * 256;
    // Sized per axis: a group can stretch its child space unevenly.
    let c = m.as_coeffs();
    let side = |len: f64, k: f64| {
        let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
        let n = (len * k).ceil();
        (n.clamp(1.0, MAX_TILE_SIDE) as u32, n > MAX_TILE_SIDE)
    };
    let (w, h) = (side(tile.width(), c[0].hypot(c[1])), side(tile.height(), c[2].hypot(c[3])));
    if w.0 * h.0 <= MIN_FLAT_TEXELS {
        return (w, h);
    }
    (if uniform.0 { (1, false) } else { w }, if uniform.1 { (1, false) } else { h })
}

/// Bands one texel (`texel`, per axis) either side of each seam between repeats of `tile` that
/// crosses `bounds`, on the axes `axes` marks; `None` when there are none or more than 256 on an
/// axis.
fn seam_bands(bounds: Rect, tile: Rect, texel: (f64, f64), axes: (bool, bool)) -> Option<BezPath> {
    const MAX_SEAMS: f64 = 256.0;
    let seams = |lo: f64, hi: f64, origin: f64, len: f64| {
        let (first, last) = (((lo - origin) / len).ceil(), ((hi - origin) / len).floor());
        (first.is_finite() && last.is_finite() && last - first < MAX_SEAMS).then(|| {
            let n = if last >= first { (last - first) as i64 + 1 } else { 0 };
            (0..n).map(move |i| origin + (first + i as f64) * len)
        })
    };
    let mut bands = BezPath::new();
    if axes.0 {
        for x in seams(bounds.x0, bounds.x1, tile.x0, tile.width())? {
            bands.extend(Rect::new(x - texel.0, bounds.y0, x + texel.0, bounds.y1).path_elements(0.1));
        }
    }
    if axes.1 {
        for y in seams(bounds.y0, bounds.y1, tile.y0, tile.height())? {
            bands.extend(Rect::new(bounds.x0, y - texel.1, bounds.x1, y + texel.1).path_elements(0.1));
        }
    }
    (!bands.elements().is_empty()).then_some(bands)
}

/// Draw a picture fill into `bounds` (shape-local) honouring crop and stretch/tile modes; an animated
/// GIF shows its frame at `gif_time` seconds. Returns false when the picture is missing or can't
/// be decoded (a placeholder box is drawn instead).
pub fn picture(ctx: &mut RenderContext, pres: &Presentation, pf: &PictureFill, bounds: Rect, m: Affine, gif_time: Option<f64>) -> bool {
    let Some(item) = pres.media(pf.media) else {
        missing(ctx, bounds);
        return false;
    };
    let px_scale = crate::scale_of(m);
    let dest = match &pf.mode {
        PictureMode::Stretch { fill_rect } => {
            let [l, t, r, b] = *fill_rect;
            let inner = Rect::new(
                bounds.x0 + l * bounds.width(),
                bounds.y0 + t * bounds.height(),
                bounds.x1 - r * bounds.width(),
                bounds.y1 - b * bounds.height(),
            );
            crate::crop_dest(inner, pf.crop)
        }
        PictureMode::Tile { .. } => bounds,
    };
    // Decode for the whole image's size on screen, not the box's: a cropped picture shows only part
    // of it, magnified (#762).
    let want = (dest.width().abs().max(dest.height().abs()) * px_scale).max(1.0);
    let frame = gif_time.and_then(|t| images::gif_pixmap(&item.data, &pf.adjust, t));
    let Some(pm) = frame.or_else(|| images::decode_for(&item.data, want, &pf.adjust)) else {
        missing(ctx, bounds);
        return false;
    };
    let (iw, ih) = (pm.width() as f64, pm.height() as f64);
    if iw < 1.0 || ih < 1.0 {
        return false;
    }
    let alpha = pf.alpha.unwrap_or(1.0).clamp(0.0, 1.0);
    let image = vello_cpu::Image {
        image: vello_cpu::ImageSource::Pixmap(pm.clone()),
        sampler: peniko::ImageSampler { quality: peniko::ImageQuality::High, ..Default::default() },
    };
    if let PictureMode::Tile { sx, sy, tx, ty, flip, align } = &pf.mode {
        // The tile's size: the picture's own size (96 dpi) scaled. A scale of zero or less draws
        // nothing, as in PowerPoint.
        if !(*sx > 0.0 && *sy > 0.0 && sx.is_finite() && sy.is_finite()) {
            return true;
        }
        let (nw, nh) = images::natural_size(&item.data).unwrap_or((iw, ih));
        // PowerPoint draws the tile at a whole number of output pixels.
        // Per axis: a group can stretch its child space unevenly, and a pixel is then a different
        // number of shape units across and down.
        let c = m.as_coeffs();
        let (kx, ky) = (c[0].hypot(c[1]).max(1e-9), c[2].hypot(c[3]).max(1e-9));
        let snap = |v: f64, k: f64| (v * k).round().max(1.0) / k;
        let (tile_w, tile_h) = (snap(nw * 0.75 * sx, kx), snap(nh * 0.75 * sy, ky));
        if !(tile_w > 1e-6 && tile_h > 1e-6 && tile_w.is_finite() && tile_h.is_finite()) {
            return true;
        }
        let o = tile_origin(bounds, align, (tile_w, tile_h), (*tx, *ty));
        // Every other tile is mirrored across the flip axes: a reflected repeat.
        let ext = |mirror: bool| if mirror { peniko::Extend::Reflect } else { peniko::Extend::Repeat };
        let tiled = vello_cpu::Image {
            image: vello_cpu::ImageSource::Pixmap(pm.clone()),
            sampler: peniko::ImageSampler {
                x_extend: ext(matches!(flip.as_str(), "x" | "xy")),
                y_extend: ext(matches!(flip.as_str(), "y" | "xy")),
                quality: peniko::ImageQuality::High,
                alpha: 1.0,
            },
        };
        ctx.set_transform(m);
        if alpha < 0.999 {
            ctx.push_layer(None, None, Some(alpha as f32), None, None);
        }
        ctx.set_paint(tiled);
        ctx.set_paint_transform(Affine::translate(o.to_vec2()) * Affine::scale_non_uniform(tile_w / iw, tile_h / ih));
        ctx.fill_rect(&bounds);
        ctx.reset_paint_transform();
        if alpha < 0.999 {
            ctx.pop_layer();
        }
        return true;
    }
    draw_image(ctx, &image, iw, ih, dest, m, alpha);
    true
}

/// `fill`, with a tiled picture's tile size and offset moved from points to shape units, given
/// the shape units to the point along x and y. A group's child coordinates scale its shapes'
/// boxes (a group can stretch them unevenly), but a tile keeps its size on the slide as PowerPoint
/// draws it, so in a group with a legacy child space the tile would otherwise cover hundreds of
/// boxes and the fill show one flat texel. Anything but a tiled picture, or a unit scale, is
/// returned as it is.
pub fn tiled_per_point(fill: &Fill, per_point: (f64, f64)) -> std::borrow::Cow<'_, Fill> {
    let Fill::Picture(pf) = fill else { return std::borrow::Cow::Borrowed(fill) };
    match tiled_picture_per_point(pf, per_point) {
        std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(fill),
        std::borrow::Cow::Owned(p) => std::borrow::Cow::Owned(Fill::Picture(p)),
    }
}

/// [`tiled_per_point`] for a picture fill itself (a picture shape's own fill is not a [`Fill`]).
pub fn tiled_picture_per_point(pf: &PictureFill, per_point: (f64, f64)) -> std::borrow::Cow<'_, PictureFill> {
    let PictureMode::Tile { tx, ty, sx, sy, flip, align } = &pf.mode else { return std::borrow::Cow::Borrowed(pf) };
    let (kx, ky) = per_point;
    if !(kx.is_finite() && ky.is_finite() && kx > 1e-12 && ky > 1e-12) || ((kx - 1.0).abs() < 1e-9 && (ky - 1.0).abs() < 1e-9) {
        return std::borrow::Cow::Borrowed(pf);
    }
    let mode = PictureMode::Tile { tx: tx * kx, ty: ty * ky, sx: sx * kx, sy: sy * ky, flip: flip.clone(), align: align.clone() };
    std::borrow::Cow::Owned(PictureFill { mode, ..pf.clone() })
}

/// Where the first tile of a tiled picture fill goes in `bounds`: its corner, edge middle or
/// centre named by `align` (`tl`, `t`, `tr`, `l`, `ctr`, `r`, `bl`, `b`, `br`) on the same point
/// of the box, then moved by the offset (points).
pub fn tile_origin(bounds: Rect, align: &str, tile: (f64, f64), offset: (f64, f64)) -> Point {
    let (ax, ay) = match align {
        "t" => (0.5, 0.0),
        "tr" => (1.0, 0.0),
        "l" => (0.0, 0.5),
        "ctr" => (0.5, 0.5),
        "r" => (1.0, 0.5),
        "bl" => (0.0, 1.0),
        "b" => (0.5, 1.0),
        "br" => (1.0, 1.0),
        _ => (0.0, 0.0),
    };
    let (ox, oy) = (if offset.0.is_finite() { offset.0 } else { 0.0 }, if offset.1.is_finite() { offset.1 } else { 0.0 });
    Point::new(bounds.x0 + ax * (bounds.width() - tile.0) + ox, bounds.y0 + ay * (bounds.height() - tile.1) + oy)
}

/// Paint the marker and report whether it has visible image pixels.
pub(crate) fn picture_bullet(ctx: &mut RenderContext, marker: &deckcraft_text::PictureBullet, m: Affine, alpha: f64, desaturation: f64) -> bool {
    let bounds = marker.bounds;
    let want = (bounds.width().max(bounds.height()) * crate::scale_of(m)).max(1.0);
    let Some(mut pm) = images::decode_visible_marker(&marker.data, want) else { return false };
    if desaturation > 0.0 {
        // This linear colour mix works on premultiplied channels as well. Keep the original
        // alpha and cached pixels, without retaining a separate image for each animation frame.
        for pixel in std::sync::Arc::make_mut(&mut pm).data_mut() {
            let color = deckcraft_anim::desaturate_color(Rgba::rgba(pixel.r, pixel.g, pixel.b, pixel.a), desaturation);
            (pixel.r, pixel.g, pixel.b) = (color.r, color.g, color.b);
        }
    }
    let (w, h) = (f64::from(pm.width()), f64::from(pm.height()));
    let image = vello_cpu::Image {
        image: vello_cpu::ImageSource::Pixmap(pm),
        sampler: peniko::ImageSampler { quality: peniko::ImageQuality::High, ..Default::default() },
    };
    draw_image(ctx, &image, w, h, bounds, m, alpha.clamp(0.0, 1.0));
    true
}

fn draw_image(ctx: &mut RenderContext, image: &vello_cpu::Image, iw: f64, ih: f64, dest: Rect, m: Affine, alpha: f64) {
    let t = m * Affine::translate(dest.origin().to_vec2()) * Affine::scale_non_uniform(dest.width() / iw, dest.height() / ih);
    ctx.set_transform(t);
    if alpha < 0.999 {
        ctx.push_layer(None, None, Some(alpha as f32), None, None);
    }
    ctx.set_paint(image.clone());
    ctx.fill_rect(&Rect::new(0.0, 0.0, iw, ih));
    if alpha < 0.999 {
        ctx.pop_layer();
    }
}

fn missing(ctx: &mut RenderContext, b: Rect) {
    ctx.set_paint(peniko::Color::from_rgba8(230, 230, 230, 255));
    ctx.fill_rect(&b);
    ctx.set_paint(peniko::Color::from_rgba8(160, 160, 160, 255));
    ctx.set_stroke(kurbo::Stroke::new(1.0));
    let mut p = BezPath::new();
    p.move_to((b.x0, b.y0));
    p.line_to((b.x1, b.y1));
    p.move_to((b.x1, b.y0));
    p.line_to((b.x0, b.y1));
    ctx.stroke_path(&p);
}

/// The speaker / film glyph on audio and video objects without a picture of their own (and on audio
/// whose picture cannot be drawn).
pub fn media_glyph(ctx: &mut RenderContext, video: bool, b: Rect) {
    let s = b.width().min(b.height());
    let c = b.center();
    if video {
        let r = s * 0.18;
        ctx.set_paint(peniko::Color::from_rgba8(255, 255, 255, 220));
        ctx.fill_path(&kurbo::Circle::new(c, r * 1.4).to_path(0.1));
        let mut tri = BezPath::new();
        tri.move_to((c.x - r * 0.45, c.y - r * 0.7));
        tri.line_to((c.x + r * 0.75, c.y));
        tri.line_to((c.x - r * 0.45, c.y + r * 0.7));
        tri.close_path();
        ctx.set_paint(peniko::Color::from_rgba8(30, 30, 30, 255));
        ctx.fill_path(&tri);
        return;
    }
    let k = s / 48.0;
    let mut p = BezPath::new();
    p.move_to((c.x - 14.0 * k, c.y - 6.0 * k));
    p.line_to((c.x - 6.0 * k, c.y - 6.0 * k));
    p.line_to((c.x + 4.0 * k, c.y - 15.0 * k));
    p.line_to((c.x + 4.0 * k, c.y + 15.0 * k));
    p.line_to((c.x - 6.0 * k, c.y + 6.0 * k));
    p.line_to((c.x - 14.0 * k, c.y + 6.0 * k));
    p.close_path();
    ctx.set_paint(peniko::Color::from_rgba8(0x2E, 0x6F, 0xD8, 255));
    ctx.fill_path(&p);
    let mut w = BezPath::new();
    for r in [9.0, 15.0] {
        let arc = kurbo::Arc::new((c.x + 4.0 * k, c.y), (r * k, r * k), -0.8, 1.6, 0.0);
        w.extend(arc.path_elements(0.1));
    }
    ctx.set_stroke(kurbo::Stroke::new(2.5 * k).with_caps(kurbo::Cap::Round));
    ctx.stroke_path(&w);
}

/// A content-type icon drawn in empty picture/chart/table placeholders.
pub fn placeholder_icon(ctx: &mut RenderContext, kind: PhType, b: Rect) {
    let s = (b.width().min(b.height()) * 0.18).clamp(10.0, 48.0);
    let c = Point::new(b.center().x, b.center().y - s * 0.3);
    let r = Rect::new(c.x - s / 2.0, c.y - s / 2.0, c.x + s / 2.0, c.y + s / 2.0);
    ctx.set_paint(peniko::Color::from_rgba8(0x8C, 0x8C, 0x8C, 255));
    ctx.set_stroke(kurbo::Stroke::new(s * 0.06).with_join(kurbo::Join::Round));
    match kind {
        PhType::Chart => {
            for (i, h) in [0.45, 0.8, 0.6].iter().enumerate() {
                let x = r.x0 + s * (0.1 + 0.3 * i as f64);
                ctx.fill_rect(&Rect::new(x, r.y1 - s * h, x + s * 0.2, r.y1));
            }
        }
        PhType::Table => {
            ctx.stroke_path(&r.to_path(0.1));
            let mut p = BezPath::new();
            for k in 1..3 {
                let x = r.x0 + s * k as f64 / 3.0;
                let y = r.y0 + s * k as f64 / 3.0;
                p.move_to((x, r.y0));
                p.line_to((x, r.y1));
                p.move_to((r.x0, y));
                p.line_to((r.x1, y));
            }
            ctx.stroke_path(&p);
        }
        _ => {
            ctx.stroke_path(&r.to_path(0.1));
            let mut m = BezPath::new();
            m.move_to((r.x0, r.y1));
            m.line_to((r.x0 + s * 0.35, r.y0 + s * 0.45));
            m.line_to((r.x0 + s * 0.6, r.y0 + s * 0.7));
            m.line_to((r.x0 + s * 0.75, r.y0 + s * 0.55));
            m.line_to((r.x1, r.y1));
            m.close_path();
            ctx.fill_path(&m);
            ctx.fill_path(&kurbo::Circle::new((r.x0 + s * 0.72, r.y0 + s * 0.25), s * 0.1).to_path(0.1));
        }
    }
}
