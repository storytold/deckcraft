use super::render::{
    hidden_on_entry, part_textures, prefetch_job, preview_job, quad_mesh, render_backdrop, render_frame, render_overlay, render_threads,
};
use super::{BackKey, Key, Layer, Presentation, RenderOpts, ShapeId, ShapeState, Show, ShowState, Source, state_for};
use crate::media::MediaHost;
use craft::behavior::{CanvasView, kurbo};
use craft::host::Wake;
use craft::host::queue::{JobQueue, Priority, QueueOptions};
use craft::ui::primitives::{CachedTexture, ContentPainterCx, Revision, TextureStore, TextureStoreOptions, texture_side};
use egui::{Color32, ColorImage, Context, Rect, Vec2};
use std::sync::Arc;
use std::time::Duration;

/// The render identity of a picture owned by the framework store.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum FrameKey {
    /// A slide at a settled step and media state.
    Frame(Key),
    /// An outgoing slide frame filtered by a recording-preview ink cutoff (ms).
    Filtered(Key, u32),
    /// Shapes stacked above videos with decoded frames. The live prefix is part of the identity:
    /// the band image has that prefix's coverage baked into its alpha.
    Overlay(Key, Vec<ShapeId>, Vec<ShapeId>),
    /// Background, master and layout graphics.
    Backdrop(BackKey),
    /// A presenter's first-frame preview.
    Preview {
        /// Document allocation, guarded by the retained source.
        doc: usize,
        /// Slide index.
        slide: usize,
        /// Render resolution.
        size: (u32, u32),
    },
    /// A blended transition frame and its source slide.
    Morph(Key, usize),
    /// A background or content layer of a transition.
    Part {
        /// Document allocation, guarded by the store entry.
        doc: usize,
        /// Departed slide.
        from: Option<usize>,
        /// Arriving slide.
        to: usize,
        /// Render resolution.
        size: (u32, u32),
        /// Old background/content, then new background/content.
        part: usize,
    },
}

impl FrameKey {
    fn revision(&self) -> Revision {
        Revision::of(self)
    }
}

/// Width in pixels of the presenter's next-slide preview: one remote message stays under the texture limit.
const PREVIEW_WIDTH: f32 = 480.0;

/// The coalescing key of the next presenter preview.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct NextPreview;

/// A completed preview, validated against the wanted document and slide before upload.
pub(crate) struct PreviewFrame {
    /// The allocation that supplied the pixels.
    pub doc: Arc<Presentation>,
    /// The slide rendered.
    pub slide: usize,
    /// The rendered slide, every shape shown.
    pub image: ColorImage,
}

struct Prefetch {
    doc: Arc<Presentation>,
    image: ColorImage,
}

struct Backdrop {
    doc: Arc<Presentation>,
    image: Arc<deckcraft_render::Image>,
}

/// CPU frame pixels and their allocation guard, accounted for and evicted with the texture.
pub(crate) struct FrameSource {
    /// The document whose address participates in the render identity.
    pub doc: Arc<Presentation>,
    /// Pixels for presenter transport and automation.
    pub image: ColorImage,
}

struct Queues {
    next: JobQueue<Key, Prefetch>,
    backdrops: JobQueue<BackKey, Backdrop>,
    previews: JobQueue<NextPreview, PreviewFrame>,
}

struct WantedPreview {
    doc: Arc<Presentation>,
    slide: usize,
    size: (u32, u32),
}

/// The live Cameo frames of this pass: the camera texture and each Cameo's box and animation
/// state, painted over the slide texture in stack order. `None` while the camera has no frame or
/// the show's slide has no visible Cameo.
pub(crate) struct CameraLayer {
    pub texture: egui::TextureHandle,
    pub cameos: Vec<(ShapeId, deckcraft_geom::Xfrm, deckcraft_geom::Affine, ShapeState)>,
}

struct PaintFrame {
    key: Key,
    hidden: Vec<ShapeId>,
    live: Option<CameraLayer>,
    /// One overlay per prefix of the live layers (`overlays[k]` covers the first `k` layers), so
    /// content between two live frames paints at its stack position.
    overlays: Vec<Option<FrameKey>>,
    morph: Option<FrameKey>,
    old: Option<FrameKey>,
    parts: [Option<FrameKey>; 4],
    layers: Vec<Layer>,
}

/// Show resources; construction needs neither a UI nor an installed host.
#[derive(Default)]
pub(crate) struct ShowFrames {
    store: Option<TextureStore<FrameKey>>,
    queues: Option<Queues>,
    wanted: Option<WantedPreview>,
    current: Option<(FrameKey, CachedTexture)>,
    next: Option<(FrameKey, CachedTexture)>,
    prepared: Option<PaintFrame>,
    shown: Option<usize>,
}

/// Scheduling options for the independent frame, backdrop and preview queues.
pub(crate) struct ShowFrameOptions {
    /// Navigation prefetch scheduling.
    pub next: QueueOptions,
    /// Animation backdrop scheduling.
    pub backdrops: QueueOptions,
    /// Presenter preview scheduling.
    pub previews: QueueOptions,
}

impl Default for ShowFrameOptions {
    fn default() -> Self {
        let options = |name| QueueOptions { name, lanes: usize::from(!cfg!(target_arch = "wasm32")), ..QueueOptions::default() };
        Self { next: options("show-next"), backdrops: options("show-backdrops"), previews: options("show-previews") }
    }
}

impl ShowFrames {
    fn store(&mut self, ctx: &Context) -> TextureStore<FrameKey> {
        self.store.get_or_insert_with(|| TextureStore::in_context(ctx, "deckcraft.show", TextureStoreOptions::pages())).clone()
    }

    /// Installs queues once, preserving work when initialization repeats in another pass.
    pub(crate) fn initialize(&mut self, ctx: &Context, host: &craft::host::Host, options: ShowFrameOptions) {
        self.store(ctx);
        if self.queues.is_none() {
            let ctx = ctx.clone();
            let wake = Wake::new(move || ctx.request_repaint());
            self.queues = Some(Queues {
                next: JobQueue::new(host.jobs_shared().clone(), wake.clone(), options.next),
                backdrops: JobQueue::new(host.jobs_shared().clone(), wake.clone(), options.backdrops),
                previews: JobQueue::new(host.jobs_shared().clone(), wake, options.previews),
            });
        }
    }

    /// Requests the latest preview; withdrawing or changing it immediately hides the previous picture.
    pub(crate) fn request_preview(&mut self, ctx: &Context, doc: Arc<Presentation>, slide: Option<usize>) {
        let wanted = slide.filter(|&slide| slide < doc.slides.len()).map(|slide| WantedPreview {
            size: render_size(ctx, &doc, Vec2::new(PREVIEW_WIDTH, PREVIEW_WIDTH / slide_aspect(&doc)) * ctx.pixels_per_point()),
            doc,
            slide,
        });
        let unchanged =
            self.wanted.as_ref().zip(wanted.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(&a.doc, &b.doc) && a.slide == b.slide && a.size == b.size);
        if !unchanged {
            self.next = None;
            if let Some(queues) = &self.queues {
                queues.previews.reprioritize(|_, _| None);
            }
        }
        self.wanted = wanted;
        self.queue_preview(ctx);
    }

    fn queue_preview(&self, ctx: &Context) {
        let (Some(wanted), Some(queues)) = (&self.wanted, &self.queues) else { return };
        // Only prepare receives finished previews; a request must not replace one before validation.
        if self.next.is_none() && !queues.previews.contains(&NextPreview) && queues.previews.counts().finished == 0 {
            let (doc, slide, size) = (wanted.doc.clone(), wanted.slide, wanted.size);
            queues.previews.submit(NextPreview, Priority::NEAR, move |cancel| {
                let image = preview_job(doc.clone(), slide, size)(cancel);
                PreviewFrame { doc, slide, image }
            });
        }
        queues.previews.resume();
        if self.next.is_none() {
            ctx.request_repaint();
        }
    }

    /// Runs at most `max_jobs` total jobs, including on hosts without worker lanes.
    pub(crate) fn run_inline(&mut self, max_jobs: usize) {
        if let Some(queues) = &self.queues {
            let remaining = max_jobs.saturating_sub(queues.next.run_inline(max_jobs));
            let remaining = remaining.saturating_sub(queues.backdrops.run_inline(remaining));
            queues.previews.run_inline(remaining);
        }
    }

    fn receive(&mut self, ctx: &Context, doc: &Arc<Presentation>) {
        let store = self.store(ctx);
        let Some(queues) = &self.queues else { return };
        // Results are independent of input: each pass drains only what has landed by that pass.
        while let Some(done) = queues.next.try_recv() {
            if Arc::ptr_eq(&done.result.doc, doc) && done.key.doc == Arc::as_ptr(doc) as usize {
                put_frame(&store, ctx, FrameKey::Frame(done.key), done.result.doc, done.result.image);
            }
        }
        while let Some(done) = queues.previews.try_recv() {
            if let Some(wanted) = &self.wanted
                && Arc::ptr_eq(&done.result.doc, doc)
                && Arc::ptr_eq(&done.result.doc, &wanted.doc)
                && done.result.slide == wanted.slide
                && done.result.image.size == [wanted.size.0 as usize, wanted.size.1 as usize]
            {
                let key = FrameKey::Preview { doc: Arc::as_ptr(doc) as usize, slide: wanted.slide, size: wanted.size };
                let texture = put_frame(&store, ctx, key.clone(), done.result.doc, done.result.image);
                self.next = Some((key, texture));
            }
        }
        if self
            .next
            .as_ref()
            .is_some_and(|(key, _)| store.source::<FrameSource>(ctx, key, key.revision()).is_none_or(|source| !Arc::ptr_eq(&source.doc, doc)))
        {
            self.next = None;
        }
        queues.next.resume();
        queues.backdrops.resume();
        queues.previews.resume();
        self.queue_preview(ctx);
    }

    fn receive_backdrops(&mut self, ctx: &Context, doc: &Arc<Presentation>) {
        let store = self.store(ctx);
        let Some(queues) = &self.queues else { return };
        while let Some(done) = queues.backdrops.try_recv() {
            if Arc::ptr_eq(&done.result.doc, doc) && done.key.doc == Arc::as_ptr(doc) as usize {
                put_backdrop(&store, ctx, done.key, done.result);
            }
        }
    }

    /// Returns the matching CPU backdrop, rendering only after eviction or a cache miss.
    pub(crate) fn backdrop(&mut self, ctx: &Context, doc: &Arc<Presentation>, key: BackKey) -> Arc<deckcraft_render::Image> {
        self.receive_backdrops(ctx, doc);
        let store = self.store(ctx);
        let frame = FrameKey::Backdrop(key);
        if let Some(source) = store.source::<Backdrop>(ctx, &frame, frame.revision())
            && Arc::ptr_eq(&source.doc, doc)
        {
            return source.image.clone();
        }
        if let Some(queues) = &self.queues
            && queues.backdrops.contains(&key)
        {
            queues.backdrops.finish(Duration::from_secs(5));
            self.receive_backdrops(ctx, doc);
            if let Some(source) = store.source::<Backdrop>(ctx, &frame, frame.revision())
                && Arc::ptr_eq(&source.doc, doc)
            {
                return source.image.clone();
            }
        }
        let image = Arc::new(render_backdrop(doc, key, render_threads()));
        put_backdrop(&store, ctx, key, Backdrop { doc: doc.clone(), image: image.clone() });
        image
    }

    /// Queues a backdrop only when neither the store nor the queue already owns it.
    pub(crate) fn prefetch_backdrop(&mut self, ctx: &Context, doc: &Arc<Presentation>, key: BackKey) {
        self.receive_backdrops(ctx, doc);
        let store = self.store(ctx);
        let frame = FrameKey::Backdrop(key);
        if store.source::<Backdrop>(ctx, &frame, frame.revision()).is_some() {
            return;
        }
        if let Some(queues) = &self.queues {
            queues.backdrops.reprioritize(|queued, priority| (*queued == key).then_some(priority));
            if !queues.backdrops.contains(&key) {
                let doc = doc.clone();
                queues.backdrops.submit(key, Priority::BACKGROUND, move |_| {
                    let image = Arc::new(render_backdrop(&doc, key, render_threads()));
                    Backdrop { doc, image }
                });
                ctx.request_repaint();
            }
            queues.backdrops.resume();
        }
    }

    /// The slide painted last, even after navigation selects its successor.
    pub(crate) fn shown_slide(&self) -> Option<usize> {
        self.shown
    }

    /// The prepared current presenter picture.
    pub(crate) fn current_texture(&self) -> Option<&CachedTexture> {
        self.current.as_ref().map(|(_, texture)| texture)
    }

    /// The landed preview for the currently wanted identity.
    pub(crate) fn next_texture(&self) -> Option<&CachedTexture> {
        self.next.as_ref().map(|(_, texture)| texture)
    }

    /// Retained current pixels, if their texture has not been evicted.
    pub(crate) fn current_source(&self, ctx: &Context) -> Option<Arc<FrameSource>> {
        let key = &self.current.as_ref()?.0;
        self.store.as_ref()?.source(ctx, key, key.revision())
    }

    /// Retained preview pixels for the wanted identity, if the store still owns them.
    pub(crate) fn next_source(&self, ctx: &Context) -> Option<Arc<FrameSource>> {
        let key = &self.next.as_ref()?.0;
        self.store.as_ref()?.source(ctx, key, key.revision())
    }
}

fn put_frame(store: &TextureStore<FrameKey>, ctx: &Context, key: FrameKey, doc: Arc<Presentation>, image: ColorImage) -> CachedTexture {
    let bytes = image.pixels.len().saturating_mul(std::mem::size_of::<Color32>());
    let source = Arc::new(FrameSource { doc, image });
    store.put_with_source(ctx, key.clone(), key.revision(), source.image.clone(), source, bytes)
}

fn put_backdrop(store: &TextureStore<FrameKey>, ctx: &Context, key: BackKey, source: Backdrop) {
    let bytes = source.image.pixels.len();
    let image = crate::textures::to_color_image(&source.image, false);
    let key = FrameKey::Backdrop(key);
    store.put_with_source(ctx, key.clone(), key.revision(), image, Arc::new(source), bytes);
}

fn put_picture(store: &TextureStore<FrameKey>, ctx: &Context, key: FrameKey, doc: &Arc<Presentation>, image: ColorImage) {
    store.put_with_source(ctx, key.clone(), key.revision(), image, doc.clone(), 0);
}

fn slide_aspect(doc: &Presentation) -> f32 {
    let aspect = (doc.slide_size.width / doc.slide_size.height) as f32;
    if aspect.is_finite() && aspect > 0.0 { aspect } else { 16.0 / 9.0 }
}

fn render_size(ctx: &Context, doc: &Presentation, pixels: Vec2) -> (u32, u32) {
    let aspect = slide_aspect(doc);
    let limit = texture_side(ctx) as f32;
    let width = pixels.x.max(1.0).min(pixels.y.max(1.0) * aspect).min(limit).min(limit * aspect);
    // Clamp after fitting: rounding a vanishing width up before fitting would make an extreme portrait too tall.
    (width.round().clamp(1.0, limit) as u32, (width / aspect).round().clamp(1.0, limit) as u32)
}

fn entry_key(doc: &Arc<Presentation>, slide: usize, size: (u32, u32)) -> Key {
    Key { slide, step: 0, size, doc: Arc::as_ptr(doc) as usize, hidden: hidden_on_entry(doc, slide), plays: vec![], gif: 0 }
}

fn has_gifs(doc: &Presentation, slide: usize) -> bool {
    fn shapes_have_gifs(doc: &Presentation, shapes: &[deckcraft_model::Shape], depth: usize) -> bool {
        if depth > 32 {
            return true;
        }
        shapes.iter().any(|shape| match &shape.kind {
            deckcraft_model::ShapeKind::Picture { fill } => doc.media(fill.media).is_some_and(|item| item.data.starts_with(b"GIF8")),
            deckcraft_model::ShapeKind::Group { children, .. } => shapes_have_gifs(doc, children, depth + 1),
            _ => false,
        })
    }
    doc.slides.get(slide).is_some_and(|slide| shapes_have_gifs(doc, &slide.shapes, 0))
}

/// Union coverage of the live layers painted so far, in the overlay image's pixel grid: 255 where
/// any Cameo mask or video rectangle covers the pixel, 0 elsewhere. Overlapping masks are unioned
/// once, so a band is never blended twice over the same pixel.
pub(super) fn union_coverage(
    doc: &Presentation,
    slide: usize,
    cameos: &[(ShapeId, deckcraft_geom::Xfrm, deckcraft_geom::Affine, ShapeState)],
    videos: &[(ShapeId, deckcraft_geom::Xfrm)],
    ids: &[ShapeId],
    size: (u32, u32),
) -> Vec<u8> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let mut cov = vec![0u8; w * h];
    let Some(slide_doc) = doc.slides.get(slide) else { return cov };
    let sx = w as f64 / doc.slide_size.width.max(1.0);
    let sy = h as f64 / doc.slide_size.height.max(1.0);
    fn fill_rows(cov: &mut [u8], w: usize, h: usize, edges: &[(f64, f64, f64, f64)]) {
        for y in 0..h {
            let yc = y as f64 + 0.5;
            let mut xs: Vec<f64> = Vec::new();
            for &(x0, y0, x1, y1) in edges {
                if (y0 <= yc && y1 > yc) || (y1 <= yc && y0 > yc) {
                    xs.push(x0 + (yc - y0) * (x1 - x0) / (y1 - y0));
                }
            }
            xs.sort_by(f64::total_cmp);
            for pair in xs.as_chunks::<2>().0 {
                let a = pair[0].max(0.0).floor() as usize;
                let b = pair[1].min(w as f64).ceil() as usize;
                for x in a..b.min(w) {
                    cov[y * w + x] = 255;
                }
            }
        }
    }
    for id in ids {
        if let Some((_, x, parent, st)) = cameos.iter().find(|c| c.0 == *id) {
            let Some(shape) = slide_doc.shape(*id) else { continue };
            let centre = deckcraft_geom::Point::new(x.w / 2.0, x.h / 2.0);
            for fill_ in crate::camera::cameo_fills(shape, x.w, x.h) {
                let mut edges = Vec::new();
                for contour in &fill_.contours {
                    // The reveal is shape-local: clip before the shape's translation and group
                    // affine, or a Cameo away from the origin loses its whole reveal.
                    let local = match st.clip {
                        Some(clip) => clip_polygon(contour, x.w, x.h, clip),
                        None => contour.clone(),
                    };
                    let points: Vec<deckcraft_geom::Point> = local
                        .iter()
                        .map(|p| {
                            let q = *parent * (x.affine() * crate::camera::animated(*p, centre, st) + st.offset);
                            deckcraft_geom::Point::new(q.x * sx, q.y * sy)
                        })
                        .collect();
                    for i in 0..points.len() {
                        let a = points[i];
                        let b = points[(i + 1) % points.len()];
                        edges.push((a.x, a.y, b.x, b.y));
                    }
                }
                fill_rows(&mut cov, w, h, &edges);
            }
        } else if let Some((_, x)) = videos.iter().find(|v| v.0 == *id) {
            let x0 = (x.x * sx).max(0.0).floor() as usize;
            let y0 = (x.y * sy).max(0.0).floor() as usize;
            let x1 = ((x.x + x.w) * sx).min(w as f64).ceil() as usize;
            let y1 = ((x.y + x.h) * sy).min(h as f64).ceil() as usize;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    cov[y * w + x] = 255;
                }
            }
        }
    }
    cov
}

fn clip_polygon(points: &[deckcraft_geom::Point], w: f64, h: f64, clip: [f64; 4]) -> Vec<deckcraft_geom::Point> {
    let rect = (clip[0] * w, clip[1] * h, clip[2] * w, clip[3] * h);
    let mut poly = points.to_vec();
    let edges = [(rect.0, 0u8), (rect.2, 1u8), (rect.1, 2u8), (rect.3, 3u8)];
    for (value, side) in edges {
        if poly.is_empty() {
            break;
        }
        let inside = |p: &deckcraft_geom::Point| match side {
            0 => p.x >= value,
            1 => p.x <= value,
            2 => p.y >= value,
            _ => p.y <= value,
        };
        let cross = |a: &deckcraft_geom::Point, b: &deckcraft_geom::Point| match side {
            0 | 1 => {
                let d = b.x - a.x;
                let t = if d.abs() < f64::EPSILON { 0.0 } else { (value - a.x) / d };
                deckcraft_geom::Point::new(value, a.y + (b.y - a.y) * t)
            }
            _ => {
                let d = b.y - a.y;
                let t = if d.abs() < f64::EPSILON { 0.0 } else { (value - a.y) / d };
                deckcraft_geom::Point::new(a.x + (b.x - a.x) * t, value)
            }
        };
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let cur = poly[i];
            let prev = poly[(i + poly.len() - 1) % poly.len()];
            match (inside(&prev), inside(&cur)) {
                (true, true) => out.push(cur),
                (true, false) => out.push(cross(&prev, &cur)),
                (false, true) => {
                    out.push(cross(&prev, &cur));
                    out.push(cur);
                }
                (false, false) => {}
            }
        }
        poly = out;
    }
    poly
}

/// Prepares this pass's frame at `room_px` device pixels and returns seconds until the earliest media wake.
#[allow(clippy::too_many_arguments)] // camera joins the backdrop/content/overlay inputs
pub(crate) fn prepare(
    show: &mut Show,
    doc: &Arc<Presentation>,
    media: &MediaHost,
    camera: &crate::camera::CameraHost,
    ctx: &Context,
    now: f64,
    gifs: &[crate::media::Gif],
    room_px: Vec2,
    hide_live: bool,
) -> Option<f64> {
    if cfg!(target_arch = "wasm32") {
        show.frames.run_inline(1);
    }
    show.frames.receive(ctx, doc);
    show.frames.receive_backdrops(ctx, doc);
    let store = show.frames.store(ctx);
    let slide = show.state.slide;
    let wake = gifs.iter().filter(|gif| !gif.paused).map(|gif| gif.next).reduce(f64::min);
    if slide >= doc.slides.len() {
        show.frames.current = None;
        show.frames.shown = None;
        show.frames.prepared = None;
        return wake;
    }
    let size = render_size(ctx, doc, room_px);
    let clips = crate::media::slide_media(doc, slide);
    let hidden: Vec<_> = clips
        .iter()
        .filter(|(id, _, clip)| clip.hidden_during_show(media.status(*id).is_some_and(|status| status.state != deckcraft_media::PlayState::Ended)))
        .map(|clip| clip.0)
        .collect();
    let animating = show.state.playing || show.state.trigger_playing();
    let t = if show.state.playing { now - show.step_start } else { 0.0 };
    let plays = show.state.trigger_plays();
    let stamps = show.state.trigger_stamps();
    let times: Vec<_> = gifs.iter().map(|gif| (gif.id, gif.t)).collect();
    let doc_ptr = Arc::as_ptr(doc) as usize;
    let key = Key {
        slide,
        step: show.state.step,
        size,
        // Keep filtered preview frames out of the ordinary-show cache: the high bit makes them a
        // different key, so a later ordinary show cannot reuse an image cut before an ink stamp.
        doc: if show.recording_preview { doc_ptr | (1usize << (usize::BITS - 1)) } else { doc_ptr },
        hidden: hidden.clone(),
        plays: plays.iter().map(|play| (play.trigger, play.step)).collect(),
        gif: crate::media::gif_key(gifs),
    };
    let back_key = BackKey { slide, size, doc: doc_ptr };
    let frame_key = FrameKey::Frame(key.clone());
    // Recording preview filters ink by slide time; a frame cached before a stroke boundary must not
    // satisfy a later filtered request, so preview renders bypass the ordinary frame cache.
    let ink_until_ms = show.recording_preview.then(|| ((now - show.slide_start).max(0.0) * 1000.0) as u32);
    let wake = match (wake, show.next_ink_wake(doc, now)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let mut texture = (!animating && ink_until_ms.is_none()).then(|| store.state(ctx, &frame_key, frame_key.revision()).shown()).flatten();
    if texture.is_none()
        && !animating
        && let Some(queues) = &show.frames.queues
        && queues.next.contains(&key)
    {
        // The preview queue is independent, so this wait cannot wait for a presenter render.
        queues.next.finish(Duration::from_secs(5));
        show.frames.receive(ctx, doc);
        texture = store.state(ctx, &frame_key, frame_key.revision()).shown();
    }
    let tl = show.timeline(doc).clone();
    let rendered = texture.is_none();
    let changed = show.frames.current.as_ref().is_none_or(|(key, _)| key != &frame_key);
    let texture = texture.unwrap_or_else(|| {
        let backdrop = animating.then(|| show.frames.backdrop(ctx, doc, back_key));
        let image = render_frame(
            doc,
            slide,
            tl.clone(),
            key.step,
            t,
            size,
            hidden.clone(),
            &times,
            render_threads(),
            &plays,
            &stamps,
            ink_until_ms,
            backdrop.as_deref(),
        );
        put_frame(&store, ctx, frame_key.clone(), doc.clone(), image)
    });
    show.frames.current = Some((frame_key, texture));
    show.frames.shown = Some(slide);
    if show.remote_opened && show.presenter && (rendered || changed || show.remote_preview.is_none()) {
        show.remote_preview = show.frames.current_source(ctx).and_then(|source| crate::presenter::Preview::from_image(&source.image));
    }
    show.next_preview = show.frames.next.as_ref().and_then(|_| show.frames.wanted.as_ref().map(|wanted| (wanted.doc.clone(), wanted.slide)));
    let framed: Vec<_> =
        clips.iter().filter(|(id, _, clip)| clip.video && !hidden.contains(id) && media.texture(*id).is_some()).map(|clip| clip.0).collect();
    let full_screen = clips.iter().any(|(id, _, clip)| framed.contains(id) && clip.full_screen && media.is_playing(*id));
    // Cameos paint their live frame like a playing video: they are live shapes for the overlay
    // skip list, and the editor paints the same frames (see `crate::camera`).
    // Only a painted camera frame is a live layer: without one the slide texture already shows
    // the shape, and adding its id would double-draw everything above it in the overlay.
    // A screenshot captures the window as painted: omit the live camera layer while a capture is
    // queued or read back, exactly as the editor's canvas does.
    let camera_texture = if hide_live { None } else { camera.texture().cloned() };
    let anim = super::live_state(&tl, key.step, t, &plays, &stamps);
    let cameos: Vec<(ShapeId, deckcraft_geom::Xfrm, deckcraft_geom::Affine, ShapeState)> = if full_screen || camera_texture.is_none() {
        vec![]
    } else {
        crate::camera::cameo_boxes(&doc.slides[slide].shapes)
            .into_iter()
            .filter(|b| crate::camera::live_alpha(b.shape) > 0.0)
            .filter_map(|b| {
                let mut state = anim(b.shape.id);
                let mut parent = deckcraft_geom::Affine::IDENTITY;
                for (ancestor, group_xfrm, child_map) in &b.groups {
                    let group = anim(*ancestor);
                    if !group.visible || group.opacity <= 0.0 {
                        return None;
                    }
                    state.opacity *= group.opacity;
                    // Compose this group's animation in its own local box coordinates around its
                    // box centre, map through B to parent space, then through G to child space.
                    parent *= group_animated_child(&group, group_xfrm, *child_map);
                }
                crate::camera::live_opacity(&hidden, b.shape.id, &state).map(|_| (b.shape.id, b.xfrm, parent, state))
            })
            .collect()
    };
    let videos_geo: Vec<(ShapeId, deckcraft_geom::Xfrm)> =
        crate::media::slide_media(doc, slide).into_iter().filter(|(id, _, _)| framed.contains(id)).map(|(id, x, _)| (id, x)).collect();
    let mut live_order: Vec<ShapeId> = framed.iter().copied().chain(cameos.iter().map(|(id, _, _, _)| *id)).collect();
    let top_order = |id: ShapeId| {
        doc.slides
            .get(slide)
            .and_then(|s| {
                s.shapes.iter().position(|shape| {
                    let mut found = false;
                    deckcraft_model::walk(std::slice::from_ref(shape), &mut |sh, _| found |= sh.id == id);
                    found
                })
            })
            .unwrap_or(usize::MAX)
    };
    live_order.sort_by_key(|id| top_order(*id));
    let mut overlays = Vec::with_capacity(live_order.len() + 1);
    overlays.push(None);
    // Content between two live frames is one band, rendered once and painted at that stack
    // position. The overlay therefore contains only that band: cumulative overlays repaint an
    // intermediate shape over a later frame.
    if !full_screen {
        for k in 1..=live_order.len() {
            let lower = live_order[k - 1];
            let upper = live_order.get(k).copied();
            let band = band_ids(doc, slide, lower, upper);
            if band.is_empty() {
                overlays.push(None);
                continue;
            }
            let skip = band_skip(doc, slide, &band);
            let overlay = FrameKey::Overlay(key.clone(), skip.clone(), live_order[..k].to_vec());
            if animating || ink_until_ms.is_some() || store.state(ctx, &overlay, overlay.revision()).shown().is_none() {
                let mut image = render_overlay(
                    doc,
                    slide,
                    tl.clone(),
                    key.step,
                    t,
                    size,
                    hidden.clone(),
                    &skip,
                    &times,
                    render_threads(),
                    &plays,
                    &stamps,
                    ink_until_ms,
                );
                let cover = union_coverage(doc, slide, &cameos, &videos_geo, &live_order[..k], size);
                for (px, c) in image.pixels.iter_mut().zip(cover) {
                    if c == 0 {
                        *px = Color32::TRANSPARENT;
                    }
                }
                put_picture(&store, ctx, overlay.clone(), doc, image);
            }
            overlays.push(Some(overlay));
        }
    } else {
        overlays.resize(live_order.len() + 1, None);
    }
    let live = camera_texture.filter(|_| !cameos.is_empty()).map(|texture| CameraLayer { texture, cameos });
    let mut prepared =
        PaintFrame { key: key.clone(), hidden, live, overlays, morph: None, old: None, parts: [None, None, None, None], layers: vec![] };
    prepare_transition(show, doc, ctx, now, &tl, &store, &mut prepared);
    show.frames.prepared = Some(prepared);
    if !animating && !tl.is_empty() {
        show.frames.prefetch_backdrop(ctx, doc, back_key);
    }
    let wanted =
        (!animating && show.trans.is_none() && !show.preview_only).then(|| show.state.peek_next(doc)).flatten().filter(|&next| !has_gifs(doc, next));
    if let Some(queues) = &show.frames.queues {
        let wanted = wanted.map(|slide| entry_key(doc, slide, size));
        queues.next.reprioritize(|queued, priority| (wanted.as_ref() == Some(queued)).then_some(priority));
        if let Some(wanted) = wanted {
            let frame = FrameKey::Frame(wanted.clone());
            if store.state(ctx, &frame, frame.revision()).shown().is_none() && !queues.next.contains(&wanted) {
                let doc = doc.clone();
                let next = wanted.slide;
                queues.next.submit(wanted, Priority::BACKGROUND, move |cancel| {
                    let image = prefetch_job(doc.clone(), next, size)(cancel);
                    Prefetch { doc, image }
                });
                ctx.request_repaint();
            }
        }
    }
    if animating || show.trans.is_some() || clips.iter().any(|(id, _, _)| media.is_playing(*id)) { Some(0.0) } else { wake }
}

fn prepare_transition(
    show: &mut Show,
    doc: &Arc<Presentation>,
    ctx: &Context,
    now: f64,
    tl: &super::Timeline,
    store: &TextureStore<FrameKey>,
    frame: &mut PaintFrame,
) {
    let Some(tr) = &mut show.trans else { return };
    let p = tr.progress(now);
    if p >= 1.0 {
        return;
    }
    let (slide, size) = (frame.key.slide, frame.key.size);
    let ink_until_ms = show.recording_preview.then(|| ((now - show.slide_start).max(0.0) * 1000.0) as u32);
    if tr.kind == "morph"
        && let Some(from) = tr.from
        && let Some(a) = doc.slides.get(from)
        && let Some(b) = doc.slides.get(slide)
    {
        let hidden = |id| {
            let state = state_for(tl, id, 0, 0.0, &[], &[]);
            !state.visible || state.opacity <= 0.0 || frame.hidden.contains(&id)
        };
        // The outgoing slide keeps the cutoff it had at departure.
        let old_ink_until_ms = tr.old_ink_until_ms.or(ink_until_ms.map(|_| u32::MAX));
        let morph = deckcraft_anim::morph_frame(doc, a, b, p, &hidden, deckcraft_anim::InkCutoffs { old_ms: old_ink_until_ms, new_ms: ink_until_ms });
        let state = |id| ShapeState { opacity: morph.opacity_of(id), ..Default::default() };
        let opts = RenderOpts {
            scale: size.0 as f64 / doc.slide_size.width.max(1.0),
            size: Some(size),
            state: Some(&state),
            threads: render_threads(),
            ink_until_ms,
            old_ink_until_ms,
            ..Default::default()
        };
        let text: Vec<_> = morph
            .text
            .iter()
            .map(|text| deckcraft_render::TextMorph { old: text.old, new: text.new, from: text.from, to: text.to, chars: text.chars, t: morph.mix })
            .collect();
        let paths: Vec<_> = morph
            .paths
            .iter()
            .map(|path| deckcraft_render::PathMorph {
                id: path.id,
                from: path.from.clone(),
                from_box: path.from_box,
                to_box: path.to_box,
                t: morph.mix,
            })
            .collect();
        let image = deckcraft_render::render_blend(doc, (from, slide), morph.mix, &morph.shapes, &text, &paths, &opts);
        let key = FrameKey::Morph(frame.key.clone(), from);
        put_picture(store, ctx, key.clone(), doc, crate::textures::to_color_image(&image, false));
        frame.morph = Some(key);
    } else {
        if deckcraft_anim::uses_slide_parts(&tr.kind, &tr.option) {
            let keys: [FrameKey; 4] = std::array::from_fn(|part| FrameKey::Part { doc: frame.key.doc, from: tr.from, to: slide, size, part });
            let missing = ink_until_ms.is_some()
                || keys
                    .iter()
                    .enumerate()
                    .any(|(part, key)| (part >= 2 || tr.from.is_some()) && store.state(ctx, key, key.revision()).shown().is_none());
            if missing {
                let old_ink = tr.old_ink_until_ms.or(ink_until_ms.map(|_| u32::MAX));
                for (key, image) in keys.iter().zip(part_textures(doc, tr.from, slide, size, ink_until_ms, old_ink)) {
                    if let Some(image) = image {
                        put_picture(store, ctx, key.clone(), doc, image);
                    }
                }
            }
            frame.parts = std::array::from_fn(|part| (part >= 2 || tr.from.is_some()).then(|| keys[part].clone()));
        } else if let Some(from) = tr.from {
            let timeline = ShowState::timeline(doc, from);
            let step = timeline.steps();
            let mut key = entry_key(doc, from, size);
            key.step = step;
            key.hidden.clear();
            let key = match tr.old_ink_until_ms {
                Some(ink) => FrameKey::Filtered(key, ink),
                None => FrameKey::Frame(key),
            };
            if store.state(ctx, &key, key.revision()).shown().is_none() {
                let image = render_frame(doc, from, timeline, step, 0.0, size, vec![], &[], render_threads(), &[], &[], tr.old_ink_until_ms, None);
                put_frame(store, ctx, key.clone(), doc.clone(), image);
            }
            frame.old = Some(key);
        }
        frame.layers = transition_layers(&tr.kind, &tr.option, tr.reverse, p, doc.slide_size.width / doc.slide_size.height.max(1.0));
    }
    ctx.request_repaint();
}

/// Paints this pass's frame and media through the document view, followed by transition layers.
pub(crate) fn paint(frames: &ShowFrames, media: &MediaHost, doc: &Presentation, cx: &ContentPainterCx<'_>, view: CanvasView) {
    let (Some(store), Some(frame)) = (&frames.store, &frames.prepared) else { return };
    let ctx = cx.painter.ctx();
    let texture = |key: &FrameKey| store.state(ctx, key, key.revision()).shown();
    let slide = kurbo::Rect::new(0.0, 0.0, doc.slide_size.width, doc.slide_size.height);
    let rect = Rect::from_points(&view.quad(slide));
    let image = |texture: CachedTexture| cx.painter.image(texture.id, rect, texture.uv(), Color32::WHITE);
    if let Some(texture) = texture(&FrameKey::Frame(frame.key.clone())) {
        image(texture);
    }
    // Live frames paint in slide stack order: a video above a Cameo keeps its frame, and a
    // Cameo above a video keeps its own.
    let order = |id: ShapeId| {
        doc.slides.get(frame.key.slide).and_then(|slide| {
            slide.shapes.iter().position(|s| {
                let mut found = false;
                deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| found |= sh.id == id);
                found
            })
        })
    };
    let mut videos: Vec<(usize, ShapeId, Rect, [f64; 4])> = Vec::new();
    for (id, x, clip) in crate::media::slide_media(doc, frame.key.slide) {
        if !clip.video || frame.hidden.contains(&id) || media.texture(id).is_none() {
            continue;
        }
        let rect = if clip.full_screen && media.is_playing(id) {
            view.rect
        } else {
            Rect::from_points(&view.quad(kurbo::Rect::new(x.x, x.y, x.x + x.w, x.y + x.h)))
        };
        videos.push((order(id).unwrap_or(usize::MAX), id, rect, clip.crop));
    }
    let mut layers: Vec<(usize, bool, usize)> = (0..videos.len())
        .map(|i| (videos[i].0, false, i))
        .chain((0..frame.live.as_ref().map_or(0, |l| l.cameos.len())).map(|i| {
            let id = frame.live.as_ref().map_or(ShapeId(0), |l| l.cameos[i].0);
            (order(id).unwrap_or(usize::MAX), true, i)
        }))
        .collect();
    layers.sort();
    let slide_rect = Rect::from_points(&view.quad(kurbo::Rect::new(0.0, 0.0, doc.slide_size.width, doc.slide_size.height)));
    // Overlay alpha is already multiplied by the union coverage of the live frames below it
    // during preparation; painting the whole slide quad cannot double-blend any pixel.
    let over = |k: usize, painter: &egui::Painter| {
        let Some(key) = frame.overlays.get(k).and_then(Option::as_ref) else { return };
        let Some(tex) = texture(key) else { return };
        let mut mesh = egui::Mesh::with_texture(tex.id);
        for (p, uv) in [
            (slide_rect.min, egui::pos2(0.0, 0.0)),
            (egui::pos2(slide_rect.max.x, slide_rect.min.y), egui::pos2(1.0, 0.0)),
            (slide_rect.max, egui::pos2(1.0, 1.0)),
            (egui::pos2(slide_rect.min.x, slide_rect.max.y), egui::pos2(0.0, 1.0)),
        ] {
            mesh.vertices.push(egui::epaint::Vertex { pos: p, uv, color: Color32::WHITE });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
    };
    for (k, (_, is_cameo, i)) in layers.iter().enumerate() {
        over(k, &cx.painter);
        if *is_cameo {
            let Some(live) = frame.live.as_ref() else { continue };
            let (id, x, parent, st) = &live.cameos[*i];
            let Some(shape) = doc.slides.get(frame.key.slide).and_then(|slide| slide.shape(*id)) else { continue };
            let centre = deckcraft_geom::Point::new(x.w / 2.0, x.h / 2.0);
            let to_screen = |p: deckcraft_geom::Point| {
                let q = *parent * (x.affine() * crate::camera::animated(p, centre, st) + st.offset);
                view.to_screen(kurbo::Point::new(q.x, q.y))
            };
            // A wipe reveal clips the slide's Cameo geometry in shape-local space, matching the
            // coverage baked into the band overlay.
            // Clip the geometry itself in shape-local space: an axis-aligned scissor would not
            // match the reveal polygon of a rotated Cameo.
            let clipped = cx.painter.with_clip_rect(slide_rect);
            crate::camera::paint_cameo_clipped(&clipped, &live.texture, shape, *x, st.opacity, st.clip, &to_screen);
        } else {
            // A video stacked below a later Cameo must reach the painter before it, so each live
            // frame is added at its own position in the merged order.
            let (_, id, rect, crop) = videos[*i];
            let mut video_shapes = Vec::new();
            if crate::media::paint_frame(&mut video_shapes, media, id, rect, crop) {
                cx.painter.extend(video_shapes);
            }
        }
    }
    over(layers.len(), &cx.painter);
    if let Some(texture) = frame.morph.as_ref().and_then(texture) {
        image(texture);
    } else {
        for layer in &frame.layers {
            let key = match layer.source {
                Source::Old => frame.old.as_ref(),
                Source::New => frames.current.as_ref().map(|(key, _)| key),
                Source::OldBack => frame.parts[0].as_ref().or(frame.old.as_ref()),
                Source::NewBack => frame.parts[2].as_ref().or_else(|| frames.current.as_ref().map(|(key, _)| key)),
                Source::OldContent => frame.parts[1].as_ref(),
                Source::NewContent => frame.parts[3].as_ref(),
                Source::Black | Source::White => None,
            };
            let picture = key.and_then(texture);
            if picture.is_none() && matches!(layer.source, Source::OldContent | Source::NewContent) {
                continue;
            }
            let color = if layer.source == Source::White || picture.is_some() { Color32::WHITE } else { Color32::BLACK };
            cx.painter.add(egui::Shape::mesh(quad_mesh(picture.map(|texture| texture.id), rect, layer, color)));
        }
    }
}

/// The skip list for a band overlay: everything outside the band, except the ancestors of band
/// members. A skipped group would make the renderer return before its band child is reached.
pub(super) fn band_skip(doc: &Presentation, slide: usize, band: &[ShapeId]) -> Vec<ShapeId> {
    fn keep_band(shapes: &[deckcraft_model::Shape], band: &[ShapeId], keep: &mut Vec<ShapeId>) -> bool {
        let mut holds = false;
        for shape in shapes {
            let child_holds = match &shape.kind {
                deckcraft_model::ShapeKind::Group { children, .. } => keep_band(children, band, keep),
                _ => false,
            };
            if child_holds || band.contains(&shape.id) {
                keep.push(shape.id);
                holds = true;
            }
        }
        holds
    }
    let Some(slide_doc) = doc.slides.get(slide) else { return vec![] };
    let mut keep = Vec::new();
    keep_band(&slide_doc.shapes, band, &mut keep);
    let mut all = Vec::new();
    deckcraft_model::walk(&slide_doc.shapes, &mut |sh, _| all.push(sh.id));
    all.into_iter().filter(|id| !keep.contains(id)).collect()
}

/// One ancestor group's animated mapping into its child space —
/// `translate(offset) * B * around * B^-1 * G` — so offset/scale/rotation apply in the group's
/// own local box coordinates rather than in slide space.
fn group_animated_child(
    state: &deckcraft_render::ShapeState,
    xfrm: &deckcraft_geom::Xfrm,
    child_map: deckcraft_geom::Affine,
) -> deckcraft_geom::Affine {
    if state.offset == deckcraft_geom::Vec2::ZERO && state.scale == (1.0, 1.0) && state.rotate == 0.0 {
        return child_map;
    }
    let b = xfrm.affine();
    let c = deckcraft_geom::Point::new(xfrm.w / 2.0, xfrm.h / 2.0);
    let around = deckcraft_geom::Affine::translate(c.to_vec2())
        * deckcraft_geom::Affine::rotate(state.rotate.to_radians())
        * deckcraft_geom::Affine::scale_non_uniform(state.scale.0, state.scale.1)
        * deckcraft_geom::Affine::translate(-c.to_vec2());
    deckcraft_geom::Affine::translate(state.offset) * b * around * b.inverse() * child_map
}

/// Shape ids stacked strictly between `lower` and `upper` (exclusive), in paint order. `upper`
/// `None` means everything above `lower`. Used to render one inter-frame overlay band.
pub(super) fn band_ids(doc: &Presentation, slide: usize, lower: ShapeId, upper: Option<ShapeId>) -> Vec<ShapeId> {
    let Some(s) = doc.slides.get(slide) else { return vec![] };
    let mut all = Vec::new();
    deckcraft_model::walk(&s.shapes, &mut |sh, _| all.push(sh.id));
    let lo = all.iter().position(|id| *id == lower);
    let hi = upper.and_then(|u| all.iter().position(|id| *id == u));
    match (lo, hi) {
        (Some(lo), Some(hi)) => all[lo + 1..hi].to_vec(),
        (Some(lo), None) => all[lo + 1..].to_vec(),
        _ => vec![],
    }
}

/// Transition layers at `p`; going back exchanges sources while running the departed slide's transition backwards.
pub(super) fn transition_layers(kind: &str, option: &str, reverse: bool, p: f64, aspect: f64) -> Vec<Layer> {
    if !reverse {
        return deckcraft_anim::transition_frame(kind, option, p, aspect);
    }
    let mut layers = deckcraft_anim::transition_frame(kind, option, 1.0 - p, aspect);
    for layer in &mut layers {
        layer.source = swap_old_new(layer.source);
    }
    layers
}

fn swap_old_new(source: Source) -> Source {
    match source {
        Source::Old => Source::New,
        Source::New => Source::Old,
        Source::OldBack => Source::NewBack,
        Source::NewBack => Source::OldBack,
        Source::OldContent => Source::NewContent,
        Source::NewContent => Source::OldContent,
        Source::Black | Source::White => source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_group_animation_composes_in_parent_child_space() {
        let outer_child = deckcraft_geom::Affine::translate(deckcraft_geom::Vec2::new(2.0, 3.0));
        let inner_child = deckcraft_geom::Affine::translate(deckcraft_geom::Vec2::new(4.0, 5.0));
        let outer_xfrm = deckcraft_geom::Xfrm { x: 10.0, y: 20.0, w: 8.0, h: 6.0, rot: 0.0, flip_h: false, flip_v: false };
        let inner_xfrm = deckcraft_geom::Xfrm { x: 1.0, y: 2.0, w: 4.0, h: 4.0, rot: 0.0, flip_h: false, flip_v: false };
        let outer = ShapeState::default();
        let inner = ShapeState { offset: deckcraft_geom::Vec2::new(7.0, -3.0), ..Default::default() };
        let mut parent = deckcraft_geom::Affine::IDENTITY;
        for (state, xfrm, child) in [(&outer, &outer_xfrm, outer_child), (&inner, &inner_xfrm, inner_child)] {
            parent *= group_animated_child(state, xfrm, child);
        }
        let expected: deckcraft_geom::Affine = outer_child * deckcraft_geom::Affine::translate(deckcraft_geom::Vec2::new(7.0, -3.0)) * inner_child;
        let p = deckcraft_geom::Point::new(1.0, 0.0);
        let got = parent * p;
        let want = expected * p;
        assert!((got.x - want.x).abs() < 1e-6 && (got.y - want.y).abs() < 1e-6, "got {got:?} want {want:?}");
    }
}
