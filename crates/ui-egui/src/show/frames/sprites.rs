//! Keep the vector renderer's object matching, but rasterize each object only once.
//! The presentation compositor moves the resulting textures at display rate.
use super::{Arc, Color32, ColorImage, Context, Presentation, Rect, RenderOpts, has_gifs};
use deckcraft_model::{Fill, Shape, ShapeKind, Xfrm, resolve};
use deckcraft_render::{SlidePart, render_slide_part};
use egui::{Mesh, TextureHandle, pos2};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Pair {
    pub from: usize,
    pub to: usize,
    pub size: (u32, u32),
    pub doc: usize,
}

struct Sprite<T> {
    image: T,
    // Texture bounds relative to the unrotated object's centre, in slide points.
    bounds: [f64; 4],
    base: Xfrm,
    start: Xfrm,
    end: Xfrm,
    alpha: [f64; 2],
    tint: Option<[[u8; 3]; 2]>,
}

pub(super) struct Plan<T> {
    pub doc: Arc<Presentation>,
    pub pair: Pair,
    items: Option<Vec<Sprite<T>>>,
}

impl<T> Plan<T> {
    pub fn matches(&self, doc: &Arc<Presentation>, pair: Pair) -> bool {
        self.pair == pair && Arc::ptr_eq(&self.doc, doc)
    }
    pub fn ready(&self) -> bool {
        self.items.is_some()
    }
}

impl Plan<ColorImage> {
    pub fn upload(self, ctx: &Context) -> Plan<TextureHandle> {
        let items = self.items.map(|items| {
            items
                .into_iter()
                .map(|s| Sprite {
                    image: crate::textures::upload(ctx, "Morph object", s.image),
                    bounds: s.bounds,
                    base: s.base,
                    start: s.start,
                    end: s.end,
                    alpha: s.alpha,
                    tint: s.tint,
                })
                .collect()
        });
        Plan { doc: self.doc, pair: self.pair, items }
    }
}

pub(super) fn build(doc: Arc<Presentation>, pair: Pair, stop: impl Fn() -> bool) -> Plan<ColorImage> {
    let items = rasterize(&doc, pair, stop);
    Plan { doc, pair, items }
}

/// Return a conservative margin in slide points, or leave this pair to the vector renderer.
/// Only rotate a texture on the GPU if its paints also turn with the shape.
fn sprite_margin(ctx: &resolve::Ctx<'_>, shape: &Shape, start: Xfrm, end: Xfrm, tint: bool) -> Option<f64> {
    use deckcraft_geom::preset::FillMode;
    use deckcraft_model::style::PictureMode;
    let (fill, _) = resolve::fill(ctx, shape);
    let (line, _) = resolve::line(ctx, shape);
    let (effects, _) = resolve::effects(ctx, shape);
    let outlined = line.fill.as_ref().is_some_and(|f| !f.is_none());
    let text = shape.text.as_ref().is_some_and(|t| !t.is_empty());
    let decorated = effects.as_ref().is_some_and(|e| !e.is_empty());
    let turned = start.rot != 0.0 || end.rot != 0.0;
    let resizing = start.w != end.w || start.h != end.h;
    let picture = match &shape.kind {
        ShapeKind::Picture { fill } => Some(fill),
        _ => None,
    };
    if matches!(fill, Some(Fill::Background)) {
        return None;
    }
    // A white mask cannot recover highlights added to the actual solid colour.
    if tint
        && (text
            || decorated
            || outlined
            || !matches!(shape.kind, ShapeKind::Shape)
            || deckcraft_render::shape_geometry(shape, start.w, start.h).paths.iter().any(|p| !matches!(p.fill, FillMode::Norm | FillMode::None)))
    {
        return None;
    }
    if resizing {
        // Resizing a text box requires fresh layout. Strokes, effects and tiles have point-sized detail.
        let stretch = |p: &deckcraft_model::style::PictureFill| matches!(p.mode, PictureMode::Stretch { .. });
        let scalable_fill = match &fill {
            None | Some(Fill::None | Fill::Solid { .. }) => true,
            Some(Fill::Picture(p)) => stretch(p),
            _ => false,
        };
        if text
            || decorated
            || outlined
            || !scalable_fill
            || picture.is_some_and(|p| !stretch(p))
            || !matches!(shape.geom.preset_name(), Some("rect" | "ellipse"))
            || start.w.min(start.h).min(end.w).min(end.h) <= 0.0
        {
            return None;
        }
    }
    if turned {
        let slide_aligned = |f: &Fill| match f {
            Fill::Gradient(g) => !g.rotate_with_shape,
            Fill::Picture(p) => p.upright,
            _ => false,
        };
        if fill.as_ref().is_some_and(slide_aligned) || line.fill.as_ref().is_some_and(slide_aligned) || picture.is_some_and(|p| p.upright) {
            return None;
        }
    }
    // Allow for the renderer's miter limit of eight half-widths. Reflections
    // and perspective shadows require their own transformed bounds.
    let mut pad: f64 = if text { 26.0 } else { 4.0 };
    if outlined {
        let width = line.width.unwrap_or(0.75).abs();
        pad += 4.0 * width;
        for end in [&line.head, &line.tail].into_iter().flatten() {
            // A triangle is at most five stroke widths long (minimum basis 2 pt).
            match end.kind.as_str() {
                "triangle" => pad += 6.0 * width.max(2.0),
                "none" => {}
                _ => return None,
            }
        }
    }
    if let Some(fx) = effects {
        if fx.reflection.is_some() || fx.bevel.is_some() || fx.fill_overlay.is_some() {
            return None;
        }
        if turned && fx.inner_shadow.as_ref().is_some_and(|s| !s.rotate_with_shape) {
            return None;
        }
        if let Some(s) = fx.outer_shadow {
            if (turned && !s.rotate_with_shape) || s.sx != 1.0 || s.sy != 1.0 || s.kx != 0.0 || s.ky != 0.0 {
                return None;
            }
            pad += s.dist.abs() + 2.0 * s.blur.abs();
        }
        if let Some(glow) = fx.glow {
            pad += 2.0 * glow.radius.abs();
        }
        pad += fx.soft_edge.unwrap_or_default().abs();
    }
    (pad.is_finite() && pad <= 2000.0).then_some(pad)
}

fn rasterize(doc: &Presentation, pair: Pair, stop: impl Fn() -> bool) -> Option<Vec<Sprite<ColorImage>>> {
    let Pair { from, to, size, .. } = pair;
    let (a, b) = (doc.slides.get(from)?, doc.slides.get(to)?);
    // Use the original renderer for text builds, changing paths, media or timeline state.
    if !b.animations.is_empty()
        || has_gifs(doc, from)
        || has_gifs(doc, to)
        || a.shapes.len() + b.shapes.len() > 256
        || b.transition.as_ref().is_some_and(|t| matches!(t.option.as_str(), "words" | "characters"))
        || a.shapes
            .iter()
            .chain(&b.shapes)
            .any(|s| s.xfrm.is_none() || !matches!(s.kind, ShapeKind::Shape | ShapeKind::Picture { .. } | ShapeKind::Connector { .. }))
    {
        return None;
    }
    let first = deckcraft_anim::morph_frame(doc, a, b, 0.0, &|_| false);
    let last = deckcraft_anim::morph_frame(doc, a, b, 1.0, &|_| false);
    if !first.paths.is_empty() || first.shapes.len() != last.shapes.len() || first.text.iter().any(|t| t.from != t.to) {
        return None;
    }
    let page = Xfrm::new(0., 0., doc.slide_size.width, doc.slide_size.height);
    let scale = size.0 as f64 / page.w;
    if !(scale.is_finite() && scale > 0. && page.h > 0.) {
        return None;
    }
    let mut sprites = vec![];
    // Budget in pixels for one pair (224 MiB of RGBA, excluding renderer scratch space).
    let mut budget = 56usize * 1024 * 1024;
    let errors = deckcraft_render::panics_caught();
    for idx in [from, to] {
        if stop() {
            return None;
        }
        let opts = RenderOpts { scale, size: Some(size), ..Default::default() };
        if (size.0 as usize).checked_mul(size.1 as usize)? > budget {
            return None;
        }
        let raw = render_slide_part(doc, idx, SlidePart::Backdrop, &opts);
        let px = raw.pixels.as_chunks::<4>().0;
        let c = *px.first()?;
        let image = if px.iter().all(|v| *v == c) {
            ColorImage::new([1, 1], vec![Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])])
        } else {
            crate::textures::to_color_image(&raw, false)
        };
        if idx == to && sprites.first().is_some_and(|s: &Sprite<ColorImage>| s.image == image) {
            break;
        }
        budget = budget.checked_sub(image.pixels.len())?;
        sprites.push(Sprite {
            image,
            bounds: [-page.w * 0.5, -page.h * 0.5, page.w * 0.5, page.h * 0.5],
            base: page,
            tint: None,
            start: page,
            end: page,
            alpha: if idx == from { [1., 1.] } else { [0., 1.] },
        });
    }
    // Slide data is copy-on-write. Give the standard renderer one object at a time,
    // retaining its original theme, field values, stacking order, and off-slide extent.
    let mut stage = doc.clone();
    for ((left, old), (right, other)) in first.shapes.iter().zip(&last.shapes) {
        if stop() || old != other || left.id != right.id || left.kind != right.kind {
            return None;
        }
        let (start, end) = (left.xfrm?, right.xfrm?);
        if start.flip_h != end.flip_h || start.flip_v != end.flip_v {
            return None;
        }
        let idx = if *old { from } else { to };
        let alpha = [first.opacity_of(left.id), last.opacity_of(right.id)];
        let changed = left.fill != right.fill;
        let use_end = alpha[1] > alpha[0] || (alpha[1] == alpha[0] && end.w * end.h > start.w * start.h);
        let base = if use_end { end } else { start };
        let mut shape = if use_end { right.clone() } else { left.clone() };
        if shape.hidden {
            continue;
        }
        if ![start, end].iter().all(|x| [x.x, x.y, x.w, x.h, x.rot].iter().all(|v| v.is_finite()) && x.w >= 0. && x.h >= 0.) {
            return None;
        }
        let ctx = resolve::Ctx::for_slide(doc, doc.slides.get(idx)?)?;
        // With translation alone, bake the angle into the raster. This keeps shadows,
        // gradients and upright pictures in slide space, even at a non-zero angle.
        let fixed = start.rot == end.rot && start.w == end.w && start.h == end.h;
        let angle = if fixed { base.rot } else { 0.0 };
        let start = Xfrm { rot: start.rot - angle, ..start };
        let end = Xfrm { rot: end.rot - angle, ..end };
        let mut pad = sprite_margin(&ctx, &shape, start, end, changed)?;
        if angle != 0.0 {
            let (sin, cos) = angle.to_radians().sin_cos();
            let extra_w = base.w * cos.abs() + base.h * sin.abs() - base.w;
            let extra_h = base.h * cos.abs() + base.w * sin.abs() - base.h;
            pad = pad * (sin.abs() + cos.abs()) + 0.5 * extra_w.max(extra_h).max(0.0);
        }
        let mut tint = None;
        if changed {
            // Morph supplies resolved, interpolated solid colours. Use a white mask.
            use deckcraft_model::{ColorBase, ColorRef};
            let rgb = |s: &Shape| match &s.fill {
                Some(Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, mods } }) if mods.is_empty() && rgb.a == 255 => {
                    Some([rgb.r, rgb.g, rgb.b])
                }
                _ => None,
            };
            tint = Some([rgb(left)?, rgb(right)?]);
            if let Some(Fill::Solid { color: ColorRef { base: ColorBase::Rgb { rgb }, .. } }) = &mut shape.fill {
                rgb.r = 255;
                rgb.g = 255;
                rgb.b = 255;
            }
        }
        shape.xfrm = Some(Xfrm { rot: angle, ..base });
        let k = scale.min(4096.0 / (base.w.max(base.h) + pad * 2.0));
        if !(k.is_finite() && k > 0.) {
            return None;
        }
        let x0 = ((base.x - pad) * k).floor();
        let y0 = ((base.y - pad) * k).floor();
        let w = (((base.x + base.w + pad) * k).ceil() - x0).clamp(1., 4100.) as u32;
        let h = (((base.y + base.h + pad) * k).ceil() - y0).clamp(1., 4100.) as u32;
        budget = budget.checked_sub(w as usize * h as usize)?;
        let slide = Arc::make_mut(&mut stage.slides[idx]);
        slide.shapes.clear();
        slide.shapes.push(shape);
        let opts = RenderOpts { scale: k, size: Some((w, h)), offset: (-x0, -y0), ..Default::default() };
        let raw = render_slide_part(&stage, idx, SlidePart::Content, &opts);
        if raw.width != w || raw.height != h {
            return None;
        }
        let image = crate::textures::to_color_image(&raw, false);
        let x = x0 / k - base.x - base.w * 0.5;
        let y = y0 / k - base.y - base.h * 0.5;
        sprites.push(Sprite { image, bounds: [x, y, x + w as f64 / k, y + h as f64 / k], base, start, end, alpha, tint });
    }
    (errors == deckcraft_render::panics_caught()).then_some(sprites)
}

impl Plan<TextureHandle> {
    pub fn paint(&self, painter: &egui::Painter, rect: Rect, p: f64) {
        let Some(items) = &self.items else { return };
        let painter = painter.with_clip_rect(rect);
        let t = p * p * (3. - 2. * p);
        let sx = f64::from(rect.width()) / self.doc.slide_size.width;
        let sy = f64::from(rect.height()) / self.doc.slide_size.height;
        for s in items {
            let opacity = (s.alpha[0] * (1. - t) + s.alpha[1] * t).clamp(0., 1.);
            if opacity == 0. {
                continue;
            }
            let now = deckcraft_anim::morph_xfrm(s.start, s.end, t);
            let (sin, cos) = now.rot.to_radians().sin_cos();
            let dx = if s.base.w > 0. { now.w / s.base.w } else { 1. };
            let dy = if s.base.h > 0. { now.h / s.base.h } else { 1. };
            let [l, u, r, b] = s.bounds;
            let color = if let Some([a, z]) = s.tint {
                let ch = |i: usize| (f64::from(a[i]) * (1. - t) + f64::from(z[i]) * t).round() as u8;
                Color32::from_rgb(ch(0), ch(1), ch(2))
            } else {
                Color32::WHITE
            }
            .gamma_multiply(opacity as f32);
            let mut mesh = Mesh::with_texture(s.image.id());
            for (x, y, u, v) in [(l, u, 0., 0.), (r, u, 1., 0.), (r, b, 1., 1.), (l, b, 0., 1.)] {
                let x1 = now.x + now.w * 0.5 + x * dx * cos - y * dy * sin;
                let y1 = now.y + now.h * 0.5 + x * dx * sin + y * dy * cos;
                let pos = pos2(rect.min.x + (x1 * sx) as f32, rect.min.y + (y1 * sy) as f32);
                mesh.vertices.push(egui::epaint::Vertex { pos, uv: pos2(u, v), color });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(mesh);
        }
    }
}

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("DECKCRAFT_CPU_MORPH").is_none())
}
pub(super) fn trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("DECKCRAFT_TRACE_MORPH").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_model::{Shape, ShapeId};
    #[test]
    fn a_hidden_theme_outline_allows_a_tint_but_a_visible_line_does_not() -> Result<(), &'static str> {
        use deckcraft_model::{ColorRef, Fill, Line, Rgba, SchemeSlot, ShapeStyle};
        let mut doc = Presentation::default();
        let a = Arc::make_mut(doc.slides.first_mut().ok_or("no slide")?);
        let color = |r| ColorRef::rgb(Rgba::rgb(r, 40, 80));
        a.shapes = vec![Shape {
            id: ShapeId(201),
            name: "!!tint".into(),
            xfrm: Some(Xfrm::new(50., 70., 120., 60.)),
            style: Some(ShapeStyle::accent(SchemeSlot::Accent1)),
            line: Some(Line::none()),
            fill: Some(Fill::solid(color(30))),
            ..Default::default()
        }];
        let mut b = a.clone();
        b.shapes[0].fill = Some(Fill::solid(color(240)));
        doc.slides.push(Arc::new(b));
        let pair = Pair { from: 0, to: 1, size: (320, 180), doc: 0 };
        let items = rasterize(&doc, pair, || false).ok_or("no plan")?;
        assert!(items.iter().any(|s| s.tint.is_some()));
        for slide in &mut doc.slides {
            Arc::make_mut(slide).shapes[0].line = Some(Line::solid(color(100), 2.));
        }
        assert!(rasterize(&doc, pair, || false).is_none());
        Ok(())
    }

    #[test]
    fn cached_morph_preserves_object_travel_and_rejects_stale_plans() -> Result<(), &'static str> {
        let mut doc = Presentation::default();
        let a = Arc::make_mut(doc.slides.first_mut().ok_or("no slide")?);
        a.shapes = vec![Shape { id: ShapeId(201), name: "!!move".into(), xfrm: Some(Xfrm::new(50., 70., 120., 60.)), ..Default::default() }];
        let mut b = a.clone();
        b.shapes[0].xfrm = Some(Xfrm::new(350., 70., 120., 60.));
        doc.slides.push(Arc::new(b));
        let doc = Arc::new(doc);
        let pair = Pair { from: 0, to: 1, size: (640, 360), doc: Arc::as_ptr(&doc) as usize };
        let plan = build(doc.clone(), pair, || false);
        assert!(plan.matches(&doc, pair));
        assert!(!plan.matches(&Arc::new((*doc).clone()), pair));
        assert!(!plan.matches(&doc, Pair { size: (1280, 720), ..pair }));
        let items = plan.items.ok_or("no plan")?;
        let moving = items.iter().find(|s| s.start.x != s.end.x).ok_or("missing matching object")?;
        assert!(moving.start.x < moving.end.x && moving.alpha[0] == moving.alpha[1]);
        assert!(!build(doc, pair, || true).ready());
        Ok(())
    }

    fn fixture() -> Result<(Presentation, Pair), &'static str> {
        use deckcraft_model::{ColorRef, Fill, Line, Rgba};
        let mut doc = Presentation::default();
        let a = Arc::make_mut(doc.slides.first_mut().ok_or("no slide")?);
        a.shapes = vec![Shape {
            id: ShapeId(201),
            name: "!!match".into(),
            xfrm: Some(Xfrm::new(50., 70., 120., 60.)),
            line: Some(Line::none()),
            fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))),
            ..Default::default()
        }];
        let b = a.clone();
        doc.slides.push(Arc::new(b));
        Ok((doc, Pair { from: 0, to: 1, size: (640, 360), doc: 0 }))
    }

    #[test]
    fn a_highlight_cannot_be_recovered_by_tinting_white() -> Result<(), &'static str> {
        use deckcraft_geom::preset::FillMode;
        use deckcraft_model::{ColorRef, CustomPath, Fill, Geom, Rgba};
        let (mut doc, pair) = fixture()?;
        let path = CustomPath { d: "M 0 0 L 120 0 L 120 60 Z".into(), fill: FillMode::Lighten, ..Default::default() };
        for slide in &mut doc.slides {
            Arc::make_mut(slide).shapes[0].geom = Geom::Custom { paths: vec![path.clone()] };
        }
        Arc::make_mut(&mut doc.slides[1]).shapes[0].fill = Some(Fill::solid(ColorRef::rgb(Rgba::rgb(240, 0, 0))));
        assert!(rasterize(&doc, pair, || false).is_none());
        Ok(())
    }

    #[test]
    fn cache_bounds_include_the_outline_and_inherited_glow() -> Result<(), &'static str> {
        use deckcraft_model::{ColorRef, Effects, Line, Rgba, SchemeSlot, ShapeStyle, style::Glow};
        let (mut doc, pair) = fixture()?;
        let color = ColorRef::rgb(Rgba::BLACK);
        let master = Arc::make_mut(doc.masters.first_mut().ok_or("no master")?);
        master.theme.format.effects = vec![Effects { glow: Some(Glow { radius: 35., color: color.clone() }), ..Default::default() }];
        for slide in &mut doc.slides {
            let s = &mut Arc::make_mut(slide).shapes[0];
            s.line = Some(Line::solid(color.clone(), 20.));
            let mut style = ShapeStyle::accent(SchemeSlot::Accent1);
            style.effect_ref.0 = 1;
            s.style = Some(style);
        }
        let sprites = rasterize(&doc, pair, || false).ok_or("missing plan")?;
        let s = sprites.last().ok_or("missing object")?;
        assert!(s.bounds[0] <= -95. && s.bounds[2] >= 95.);
        assert!(s.bounds[1] <= -65. && s.bounds[3] >= 65.);
        for slide in &mut doc.slides {
            Arc::make_mut(slide).shapes[0].line = Some(Line::none());
        }
        let items = rasterize(&doc, pair, || false).ok_or("missing glow")?;
        let glow = items.last().ok_or("missing object")?;
        assert!(glow.bounds[0] <= -95. && glow.bounds[2] >= 95.);
        assert!(s.bounds[0] < glow.bounds[0]);
        Ok(())
    }

    #[test]
    fn constant_rotation_must_leave_slide_aligned_paints_upright() -> Result<(), &'static str> {
        use deckcraft_model::{
            ColorRef, Effects, Fill, Rgba,
            style::{Gradient, GradientShape, PictureFill, Shadow},
        };
        let (mut doc, pair) = fixture()?;
        for slide in &mut doc.slides {
            let s = &mut Arc::make_mut(slide).shapes[0];
            s.xfrm.as_mut().ok_or("no transform")?.rot = 90.;
            s.effects = Some(Effects {
                outer_shadow: Some(Shadow {
                    color: ColorRef::rgb(Rgba::BLACK),
                    blur: 4.,
                    dist: 20.,
                    dir: 0.,
                    inner: false,
                    sx: 1.,
                    sy: 1.,
                    kx: 0.,
                    ky: 0.,
                    align: String::new(),
                    rotate_with_shape: false,
                }),
                ..Default::default()
            });
        }
        let items = rasterize(&doc, pair, || false).ok_or("fixed rotation")?;
        let sprite = items.last().ok_or("missing shadow")?;
        assert_eq!((sprite.start.rot, sprite.end.rot), (0., 0.));
        assert!(sprite.bounds[1] <= -60. && sprite.bounds[3] >= 60.);
        // With a changing angle the same shadow cannot be baked into one texture.
        Arc::make_mut(&mut doc.slides[1]).shapes[0].xfrm.as_mut().ok_or("no transform")?.rot = 180.;
        assert!(rasterize(&doc, pair, || false).is_none());
        let gradient = Gradient {
            stops: vec![],
            shape: GradientShape::Linear { angle: 0., scaled: false },
            flip: None,
            rotate_with_shape: false,
            tile: [0.; 4],
        };
        for fill in [Fill::Gradient(gradient), Fill::Picture(PictureFill { upright: true, ..Default::default() })] {
            for slide in &mut doc.slides {
                let s = &mut Arc::make_mut(slide).shapes[0];
                s.effects = None;
                s.fill = Some(fill.clone());
            }
            assert!(rasterize(&doc, pair, || false).is_none());
        }
        Ok(())
    }

    #[test]
    fn resize_a_plain_fill_but_relayout_text_and_keep_line_widths() -> Result<(), &'static str> {
        use deckcraft_model::{ColorRef, Line, Rgba, TextBody};
        let (mut doc, pair) = fixture()?;
        Arc::make_mut(&mut doc.slides[1]).shapes[0].xfrm.as_mut().ok_or("no transform")?.w = 240.;
        assert!(rasterize(&doc, pair, || false).is_some());
        for slide in &mut doc.slides {
            Arc::make_mut(slide).shapes[0].text = Some(TextBody::from_text("Keep this font size"));
        }
        assert!(rasterize(&doc, pair, || false).is_none());
        for slide in &mut doc.slides {
            let s = &mut Arc::make_mut(slide).shapes[0];
            s.text = None;
            s.line = Some(Line::solid(ColorRef::rgb(Rgba::BLACK), 2.));
        }
        assert!(rasterize(&doc, pair, || false).is_none());
        Ok(())
    }
}
