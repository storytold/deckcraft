use super::opts::{RenderOpts, SlideFields};
use super::raster::{Image, MAX_SIDE};
use super::renderer::{Frame, RENDERER, Renderer};
use super::{Affine, Ctx, PathMorph, Presentation, Rect, RenderContext, Shape, ShapeId, Slide, TextMorph, resolve};

static PANICS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn note_panic() {
    PANICS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Render panics caught (and drawn as blank) since start; soak tests require it to stay 0.
pub fn panics_caught() -> u64 {
    PANICS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Does anything on this slide (or its layout/master graphics) use blur-based effects?
pub fn needs_filters(pres: &Presentation, slide: &Slide) -> bool {
    let Some(rctx) = Ctx::for_slide(pres, slide) else { return false };
    let mut any = false;
    let mut check = |shapes: &[Shape]| {
        deckcraft_model::walk(shapes, &mut |s, _| {
            if any {
                return;
            }
            let (e, _) = resolve::effects(&rctx, s);
            if e.is_some_and(|e| !e.is_empty()) || text_has_effects(&rctx, s) {
                any = true;
            }
        });
    };
    check(&slide.shapes);
    if let Some(l) = rctx.layout {
        check(&l.shapes);
    }
    check(&rctx.master.shapes);
    any
}

/// Vertical pixel overlap each parallel strip needs so blur/glow/shadow filters do not show seams
/// across strip boundaries (0 when the slide has no filter-based effects).
#[cfg(not(target_arch = "wasm32"))]
fn max_filter_pad_px(pres: &Presentation, slide: &Slide, scale: f64) -> u32 {
    if !needs_filters(pres, slide) || !scale.is_finite() || scale <= 0.0 {
        return 0;
    }
    let Some(rctx) = Ctx::for_slide(pres, slide) else { return 0 };
    let mut max_pts: f64 = 0.0;
    let mut inspect = |shapes: &[Shape]| {
        deckcraft_model::walk(shapes, &mut |s, _| {
            let (e, _) = resolve::effects(&rctx, s);
            if let Some(e) = e {
                if let Some(sh) = &e.outer_shadow {
                    max_pts = max_pts.max(sh.blur.abs());
                }
                if let Some(sh) = &e.inner_shadow {
                    max_pts = max_pts.max(sh.blur.abs());
                }
                if let Some(g) = &e.glow {
                    max_pts = max_pts.max(g.radius.abs() * 0.6);
                }
                if let Some(rf) = &e.reflection {
                    max_pts = max_pts.max(rf.blur.abs() * 1.5);
                }
                if let Some(se) = e.soft_edge {
                    max_pts = max_pts.max(se.abs());
                }
            }
            if let Some(t) = &s.text {
                for p in &t.paragraphs {
                    for r in &p.runs {
                        if let Some(sh) = r.props.shadow.as_ref().filter(|sh| !sh.inner) {
                            max_pts = max_pts.max(sh.blur.abs() * 1.5);
                        }
                        if let Some(g) = &r.props.glow {
                            max_pts = max_pts.max(g.radius.abs() * 0.6);
                        }
                    }
                }
            }
        });
    };
    inspect(&slide.shapes);
    if let Some(l) = rctx.layout {
        inspect(&l.shapes);
    }
    inspect(&rctx.master.shapes);
    // Gaussian blur uses sigma ≈ radius / 3; 3*sigma ≈ radius, plus a small safety margin.
    ((max_pts * scale).ceil() as u32).saturating_add(8).clamp(16, 128)
}

/// Whether rendering `(w, h)` with `opts` should split into parallel horizontal strips via rayon.
#[cfg(not(target_arch = "wasm32"))]
fn use_parallel_strips(opts: &RenderOpts, w: u16, h: u16) -> bool {
    opts.threads > 1 && opts.state.is_none() && u64::from(w) * u64::from(h) >= 262_144 && h >= 256
}

/// Sync subset of [`RenderOpts`] captured by parallel strip workers (`state` is always `None`).
#[cfg(not(target_arch = "wasm32"))]
struct StripBase<'a> {
    scale: f64,
    edit: bool,
    show_hidden: bool,
    skip: &'a [ShapeId],
    skip_text: Option<ShapeId>,
    editing_text: Option<ShapeId>,
    gif_times: &'a [(ShapeId, f64)],
    offset: (f64, f64),
    clear: Option<deckcraft_color::Rgba>,
    date_text: Option<&'a str>,
    now: Option<deckcraft_text::datetime::DateTime>,
    transparent_background: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> StripBase<'a> {
    fn from_opts(opts: &'a RenderOpts<'a>) -> Self {
        Self {
            scale: opts.scale,
            edit: opts.edit,
            show_hidden: opts.show_hidden,
            skip: opts.skip,
            skip_text: opts.skip_text,
            editing_text: opts.editing_text,
            gif_times: opts.gif_times,
            offset: opts.offset,
            clear: opts.clear,
            date_text: opts.date_text.as_deref(),
            now: opts.now,
            transparent_background: opts.transparent_background,
        }
    }

    fn strip(&self, w: u16, py0: u32, ph: u32) -> RenderOpts<'a> {
        RenderOpts {
            scale: self.scale,
            edit: self.edit,
            show_hidden: self.show_hidden,
            state: None,
            skip: self.skip,
            skip_text: self.skip_text,
            editing_text: self.editing_text,
            gif_times: self.gif_times,
            threads: 0,
            offset: (self.offset.0, self.offset.1 - f64::from(py0)),
            size: Some((u32::from(w), ph)),
            clear: self.clear,
            date_text: self.date_text.map(str::to_string),
            now: self.now,
            transparent_background: self.transparent_background,
        }
    }
}

/// Render `slide` in parallel horizontal strips on the rayon pool, each strip using a single-
/// threaded `vello_cpu::RenderContext` (safe with blur filters and scaling across all cores).
#[cfg(not(target_arch = "wasm32"))]
fn render_slide_striped(pres: &Presentation, slide: &Slide, index: usize, opts: &RenderOpts, w: u16, h: u16) -> (Image, Option<Rect>) {
    use rayon::prelude::{IndexedParallelIterator, ParallelIterator, ParallelSliceMut};
    let pad = max_filter_pad_px(pres, slide, opts.scale);
    let n_strips = (opts.threads as usize).min((h as usize) / 128).clamp(2, 8);
    let strip_h = (h as usize).div_ceil(n_strips).max(128);
    let row_bytes = w as usize * 4;
    let base = StripBase::from_opts(opts);
    let mut pixels = vec![0u8; h as usize * row_bytes];
    let drawn: Option<Rect> = pixels
        .par_chunks_mut(strip_h * row_bytes)
        .enumerate()
        .map(|(si, dst)| {
            let y0 = (si * strip_h) as u32;
            let out_h = (dst.len() / row_bytes) as u32;
            let y1 = y0 + out_h;
            let py0 = y0.saturating_sub(pad);
            let py1 = (y1 + pad).min(u32::from(h));
            let ph = py1.saturating_sub(py0).max(1);
            let strip_opts = base.strip(w, py0, ph);
            let (strip_img, strip_drawn) = RENDERER.with(|r| {
                let mut r = r.borrow_mut();
                r.drawn = None;
                let img = r.slide(pres, slide, index, &strip_opts);
                (img, r.drawn.take())
            });
            let src_start = (y0 - py0) as usize * row_bytes;
            let src_end = src_start + dst.len();
            if let Some(slice) = strip_img.pixels.get(src_start..src_end) {
                dst.copy_from_slice(slice);
            }
            strip_drawn.map(|d| Rect::new(d.x0, d.y0 + f64::from(py0), d.x1, d.y1 + f64::from(py0)))
        })
        .reduce(
            || None,
            |a, b| match (a, b) {
                (Some(a), Some(b)) => Some(a.union(b)),
                (a, b) => a.or(b),
            },
        );
    (Image { width: u32::from(w), height: u32::from(h), pixels }, drawn)
}

/// Render one part of `slide` (backdrop or content) in parallel horizontal strips on the rayon pool.
#[cfg(not(target_arch = "wasm32"))]
fn render_part_striped(pres: &Presentation, slide: &Slide, index: usize, part: SlidePart, opts: &RenderOpts, w: u16, h: u16) -> Image {
    use rayon::prelude::{IndexedParallelIterator, ParallelIterator, ParallelSliceMut};
    let pad = max_filter_pad_px(pres, slide, opts.scale);
    let n_strips = (opts.threads as usize).min((h as usize) / 128).clamp(2, 8);
    let strip_h = (h as usize).div_ceil(n_strips).max(128);
    let row_bytes = w as usize * 4;
    let base = StripBase::from_opts(opts);
    let mut pixels = vec![0u8; h as usize * row_bytes];
    pixels.par_chunks_mut(strip_h * row_bytes).enumerate().for_each(|(si, dst)| {
        let y0 = (si * strip_h) as u32;
        let out_h = (dst.len() / row_bytes) as u32;
        let y1 = y0 + out_h;
        let py0 = y0.saturating_sub(pad);
        let py1 = (y1 + pad).min(u32::from(h));
        let ph = py1.saturating_sub(py0).max(1);
        let strip_opts = base.strip(w, py0, ph);
        let strip_img = RENDERER.with(|r| r.borrow_mut().slide_part(pres, slide, index, part, &strip_opts));
        let src_start = (y0 - py0) as usize * row_bytes;
        let src_end = src_start + dst.len();
        if let Some(slice) = strip_img.pixels.get(src_start..src_end) {
            dst.copy_from_slice(slice);
        }
    });
    Image { width: u32::from(w), height: u32::from(h), pixels }
}

/// Does the shape's text have a shadow or glow (on a run, in its paragraph's `defRPr`, in its list
/// style, or in the master's or presentation's text styles it inherits)? Such text is blurred,
/// which needs filters.
fn text_has_effects(rctx: &Ctx, s: &Shape) -> bool {
    use deckcraft_model::text::{ListStyle, RunProps};
    let fx = |r: &RunProps| r.shadow.as_ref().is_some_and(|s| !s.inner) || r.glow.as_ref().is_some_and(|g| g.radius > 0.0);
    let styled = |l: &ListStyle| l.levels.iter().flatten().any(|lv| fx(&lv.run));
    let Some(t) = &s.text else { return false };
    t.paragraphs.iter().any(|p| p.runs.iter().any(|r| fx(&r.props)) || fx(&p.end_props) || fx(&p.def_props))
        || styled(&t.list_style)
        || styled(&rctx.master.title_style)
        || styled(&rctx.master.body_style)
        || styled(&rctx.master.other_style)
        || styled(&rctx.pres.default_text_style)
}

/// Render slide `index` at `opts.scale` pixels per point. A panic inside the renderer becomes a
/// blank image (logged), never a crash.
pub fn render_slide(pres: &Presentation, index: usize, opts: &RenderOpts) -> Image {
    render_slide_drawn(pres, index, opts).0
}

/// [`render_slide`], also returning how far the drawing reached, in slide space (at least the
/// slide; off it, what the shapes, their effects and their text drew, the parts outside the output
/// included). The editor grows its pasteboard to it ([`pasteboard_region`]).
pub fn render_slide_drawn(pres: &Presentation, index: usize, opts: &RenderOpts) -> (Image, Rect) {
    let page = Rect::new(0.0, 0.0, pres.slide_size.width, pres.slide_size.height);
    let Some(slide) = pres.slides.get(index) else { return (Image::default(), page) };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (w, h) = output_size(pres, opts);
            if use_parallel_strips(opts, w, h) {
                return render_slide_striped(pres, slide, index, opts, w, h);
            }
        }
        RENDERER.with(|r| {
            let mut r = r.borrow_mut();
            r.drawn = None;
            let img = r.slide(pres, slide, index, opts);
            (img, r.drawn.take())
        })
    })) {
        Ok((img, drawn)) => {
            let k = opts.scale;
            let to_slide =
                |d: Rect| Rect::new((d.x0 - opts.offset.0) / k, (d.y0 - opts.offset.1) / k, (d.x1 - opts.offset.0) / k, (d.y1 - opts.offset.1) / k);
            let extent = match drawn {
                Some(d) if k.is_finite() && k > 0.0 && to_slide(d).is_finite() => page.union(to_slide(d)),
                _ => page,
            };
            (img, extent)
        }
        Err(_) => {
            log::error!("rendering slide {index} panicked; showing a blank slide");
            note_panic();
            RENDERER.with(|r| *r.borrow_mut() = Renderer::default());
            let (w, h) = output_size(pres, opts);
            (Image { width: w as u32, height: h as u32, pixels: vec![255; w as usize * h as usize * 4] }, page)
        }
    }
}

/// Which part of a slide [`render_slide_part`] draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlidePart {
    /// The background fill with the master and layout graphics.
    Backdrop,
    /// The slide's own shapes over transparency.
    Content,
}

/// Render one part of slide `index` (transitions that move the contents over the backgrounds).
/// A panic inside the renderer becomes a transparent image (logged), never a crash.
pub fn render_slide_part(pres: &Presentation, index: usize, part: SlidePart, opts: &RenderOpts) -> Image {
    let Some(slide) = pres.slides.get(index) else { return Image::default() };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (w, h) = output_size(pres, opts);
            if use_parallel_strips(opts, w, h) {
                return render_part_striped(pres, slide, index, part, opts, w, h);
            }
        }
        RENDERER.with(|r| r.borrow_mut().slide_part(pres, slide, index, part, opts))
    })) {
        Ok(img) => img,
        Err(_) => {
            log::error!("rendering part of slide {index} panicked; showing nothing");
            note_panic();
            RENDERER.with(|r| *r.borrow_mut() = Renderer::default());
            let (w, h) = output_size(pres, opts);
            Image { width: w as u32, height: h as u32, pixels: vec![0; w as usize * h as usize * 4] }
        }
    }
}

/// Render a frame between slides `old` and `new` (indices into `pres.slides`), e.g. of Morph: the
/// backdrop (background, master and layout graphics) of `old` cross-fading into that of `new` by
/// `mix` (0..1), then `shapes` in order, each resolved against the slide it comes from (`true`:
/// `old`). Pairs of shapes in `text` draw their boxes as usual but their texts morph by words or
/// characters ([`TextMorph`]), on top of the later shape of the pair. Shapes listed in `paths` draw
/// an outline morphing from another geometry into their own ([`PathMorph`]). `opts.state` applies
/// to `shapes` only.
pub fn render_blend(
    pres: &Presentation,
    (old, new): (usize, usize),
    mix: f64,
    shapes: &[(Shape, bool)],
    text: &[TextMorph],
    paths: &[PathMorph],
    opts: &RenderOpts,
) -> Image {
    let (Some(a), Some(b)) = (pres.slides.get(old), pres.slides.get(new)) else { return Image::default() };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        RENDERER.with(|r| r.borrow_mut().blend(pres, (a, old), (b, new), mix, shapes, text, paths, opts))
    })) {
        Ok(img) => img,
        Err(_) => {
            log::error!("rendering a frame between slides {old} and {new} panicked; showing the new slide");
            note_panic();
            RENDERER.with(|r| *r.borrow_mut() = Renderer::default());
            render_slide(pres, new, opts)
        }
    }
}

/// Render a layout (Slide Master view thumbnail and canvas).
pub fn render_layout(pres: &Presentation, master: usize, layout: Option<usize>, opts: &RenderOpts) -> Image {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| RENDERER.with(|r| r.borrow_mut().layout(pres, master, layout, opts)))) {
        Ok(img) => img,
        Err(_) => {
            log::error!("rendering a layout panicked; showing a blank image");
            note_panic();
            RENDERER.with(|r| *r.borrow_mut() = Renderer::default());
            Image::default()
        }
    }
}

pub(crate) fn output_size(pres: &Presentation, opts: &RenderOpts) -> (u16, u16) {
    let (w, h) = opts
        .size
        .unwrap_or(((pres.slide_size.width * opts.scale).round().max(1.0) as u32, (pres.slide_size.height * opts.scale).round().max(1.0) as u32));
    (w.clamp(1, MAX_SIDE) as u16, h.clamp(1, MAX_SIDE) as u16)
}

/// Render `ids` together onto a transparent canvas, in their slide positions (copy as a picture).
pub fn render_shapes(pres: &Presentation, slide: &Slide, ids: &[ShapeId], scale: f64) -> Option<Image> {
    if ids.is_empty() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let rctx = Ctx::for_slide(pres, slide)?;
    let mut items = Vec::new();
    let mut bounds: Option<Rect> = None;
    for id in ids.iter().take(256) {
        let Some(s) = slide.shape(*id) else { continue };
        let b = resolve::xfrm(&rctx, s).bounds();
        if !b.width().is_finite() || !b.height().is_finite() || b.width() < 0.0 || b.height() < 0.0 {
            continue;
        }
        bounds = Some(match bounds {
            Some(u) => u.union(b),
            None => b,
        });
        items.push(s);
    }
    let b = bounds?.inflate(8.0, 8.0);
    if !(b.width() > 0.0 && b.height() > 0.0 && b.width().is_finite() && b.height().is_finite()) {
        return None;
    }
    let fit = (2048.0 / b.width().max(b.height())).min(scale);
    if !(fit.is_finite() && fit > 0.0) {
        return None;
    }
    let w = (b.width() * fit).ceil().clamp(1.0, 2048.0) as u16;
    let h = (b.height() * fit).ceil().clamp(1.0, 2048.0) as u16;
    let mut ctx = RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: 0, ..Default::default() });
    let opts = RenderOpts { scale: fit, ..Default::default() };
    let f = Frame { pres, opts: &opts, fields: SlideFields::new(1, String::new(), &opts) };
    let view = Affine::scale(fit) * Affine::translate(-b.origin().to_vec2());
    RENDERER.with(|r| {
        let mut r = r.borrow_mut();
        for s in items {
            r.shape(&mut ctx, &f, &rctx, s, view, 0);
        }
        Some(r.finish(ctx, w, h))
    })
}

/// Render one shape alone onto a transparent canvas (drag previews, copy as picture).
pub fn render_shape(pres: &Presentation, slide: &Slide, id: ShapeId, scale: f64) -> Option<Image> {
    let rctx = Ctx::for_slide(pres, slide)?;
    let s = slide.shape(id)?;
    let x = resolve::xfrm(&rctx, s);
    let b = x.bounds().inflate(8.0, 8.0);
    let w = (b.width() * scale).ceil().clamp(1.0, MAX_SIDE as f64) as u16;
    let h = (b.height() * scale).ceil().clamp(1.0, MAX_SIDE as f64) as u16;
    let mut ctx = RenderContext::new_with(w, h, vello_cpu::RenderSettings { num_threads: 0, ..Default::default() });
    let opts = RenderOpts { scale, ..Default::default() };
    let f = Frame { pres, opts: &opts, fields: SlideFields::new(1, String::new(), &opts) };
    let view = Affine::scale(scale) * Affine::translate(-b.origin().to_vec2());
    RENDERER.with(|r| {
        let mut r = r.borrow_mut();
        r.shape(&mut ctx, &f, &rctx, s, view, 0);
        Some(r.finish(ctx, w, h))
    })
}
