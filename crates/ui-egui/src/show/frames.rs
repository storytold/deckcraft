use super::render::{
    hidden_on_entry, overlay_skip, part_textures, prefetch_job, preview_job, quad_mesh, render_backdrop, render_frame, render_overlay, render_threads,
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

/// Whether a cached foreground overlay should paint during a live Cameo fade. The base slide
/// already carries that foreground under the fading camera mesh.
pub(crate) fn overlay_during_cameo_fade(opacity: f64) -> bool {
    opacity >= 0.999
}

/// The render identity of a picture owned by the framework store.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum FrameKey {
    /// A slide at a settled step and media state.
    Frame(Key),
    /// Shapes stacked above videos with decoded frames.
    Overlay(Key, Vec<ShapeId>),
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
    /// The frame carries no transparency, so its Cameo mesh needs no black backing.
    pub opaque: bool,
    pub cameos: Vec<(
        ShapeId,
        deckcraft_geom::Xfrm,
        deckcraft_geom::Affine,
        deckcraft_geom::Affine,
        ShapeState,
        Option<deckcraft_geom::Affine>,
        egui::TextureHandle,
    )>,
}

struct PaintFrame {
    key: Key,
    hidden: Vec<ShapeId>,
    live: Option<CameraLayer>,
    /// One overlay per live layer (`overlays[k]` covers the static shapes stacked strictly above
    /// layer `k`), so content between two live frames paints at its stack position.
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
    /// The poster-filled raster of the current slide when a live Cameo claims the face: Presenter
    /// View and transition layers need the complete picture, the live camera layer needs the
    /// poster-free base.
    poster: Option<(FrameKey, CachedTexture)>,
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

    /// The prepared current presenter picture: poster-filled when a live Cameo replaces the face.
    pub(crate) fn current_texture(&self) -> Option<&CachedTexture> {
        self.poster.as_ref().or(self.current.as_ref()).map(|(_, texture)| texture)
    }

    /// The landed preview for the currently wanted identity.
    pub(crate) fn next_texture(&self) -> Option<&CachedTexture> {
        self.next.as_ref().map(|(_, texture)| texture)
    }

    /// Retained current pixels, if their texture has not been evicted.
    pub(crate) fn current_source(&self, ctx: &Context) -> Option<Arc<FrameSource>> {
        let key = &self.poster.as_ref().or(self.current.as_ref())?.0;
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

fn master_ptr(doc: &Presentation, slide: usize) -> usize {
    doc.slides.get(slide).and_then(|s| doc.layout(s.layout)).map_or(0, |(master, _)| master as *const deckcraft_model::Master as usize)
}

fn entry_key(doc: &Arc<Presentation>, slide: usize, size: (u32, u32)) -> Key {
    Key {
        slide,
        step: 0,
        size,
        doc: Arc::as_ptr(doc) as usize,
        master: master_ptr(doc, slide),
        ink_until_ms: None,
        hidden: hidden_on_entry(doc, slide),
        skip_picture_fill: vec![],
        plays: vec![],
        gif: 0,
    }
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

/// The key of the poster-filled companion raster, when one is needed: a live Cameo replaces the
/// face in the base frame, and only presenter consumers or transition layers need the poster.
fn poster_key(key: &Key, presenter: bool, remote: bool, transition: bool) -> Option<Key> {
    if key.skip_picture_fill.is_empty() || !(presenter || remote || transition) {
        return None;
    }
    let mut poster = key.clone();
    poster.skip_picture_fill.clear();
    Some(poster)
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
        show.frames.poster = None;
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
    let tl = show.timeline(doc).clone();
    let framed: Vec<_> =
        clips.iter().filter(|(id, _, clip)| clip.video && !hidden.contains(id) && media.texture(*id).is_some()).map(|clip| clip.0).collect();
    let full_screen = clips.iter().any(|(id, _, clip)| framed.contains(id) && clip.full_screen && media.is_playing(*id));
    // Cameos paint their live frame like a playing video: they are live shapes for the overlay
    // skip list, and the editor paints the same frames (see `crate::camera`).
    // Only a painted camera frame is a live layer: without one the slide texture already shows
    // the shape, and adding its id would double-draw everything above it in the overlay.
    let camera_texture = camera.texture().cloned();
    let camera_opaque = camera.frame().is_none_or(|f| f.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    let anim = super::live_state(&tl, show.state.step, t, &plays, &stamps);
    let cameos: Vec<(
        ShapeId,
        deckcraft_geom::Xfrm,
        deckcraft_geom::Affine,
        deckcraft_geom::Affine,
        ShapeState,
        Option<deckcraft_geom::Affine>,
        egui::TextureHandle,
    )> = if full_screen || camera_texture.is_none() {
        vec![]
    } else {
        deckcraft_model::resolve::Ctx::for_slide(doc, &doc.slides[slide])
            .map(|slide_ctx| {
                crate::camera::cameo_placements(&slide_ctx, &doc.slides[slide].shapes)
                    .into_iter()
                    .filter_map(|placement| {
                        let shape = placement.shape;
                        let (x, parent, affine) = (placement.x, placement.parent, placement.affine);
                        let turn =
                            shape.effects.as_ref().and_then(|e| e.raw3d.as_deref()).and_then(|raw| deckcraft_render::camera_rotation(raw, x.w, x.h));
                        let mut state = anim(shape.id);
                        let (ancestor_opacity, ancestor_clip) = crate::camera::ancestor_state(&placement, &anim);
                        if ancestor_opacity <= 0.0 {
                            return None;
                        }
                        state.opacity *= ancestor_opacity;
                        state.clip = crate::camera::intersect_clip(state.clip, ancestor_clip);
                        let picture = match &shape.kind {
                            deckcraft_model::ShapeKind::Picture { fill } => Some(fill),
                            _ => match shape.fill.as_ref() {
                                Some(deckcraft_model::style::Fill::Picture(fill)) => Some(fill),
                                _ => None,
                            },
                        };
                        if let Some(p) = picture {
                            state.opacity *= p.alpha.unwrap_or(1.0).clamp(0.0, 1.0);
                        }
                        let shape_texture = camera.cameo_texture(shape, Some(&slide_ctx), false, ctx).or_else(|| camera_texture.clone())?;
                        crate::camera::live_opacity(&hidden, shape.id, &state).map(|_| (shape.id, x, parent, affine, state, turn, shape_texture))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let skip_picture_fill: Vec<ShapeId> = cameos.iter().map(|(id, ..)| *id).collect();
    let key = Key {
        slide,
        step: show.state.step,
        size,
        doc: Arc::as_ptr(doc) as usize,
        master: master_ptr(doc, slide),
        ink_until_ms: show.ink_until_ms(doc, slide, now),
        hidden: hidden.clone(),
        skip_picture_fill,
        plays: plays.iter().map(|play| (play.trigger, play.step)).collect(),
        gif: crate::media::gif_key(gifs),
    };
    let back_key = BackKey { slide, size, doc: key.doc, master: key.master };
    let frame_key = FrameKey::Frame(key.clone());
    let mut texture = (!animating).then(|| store.state(ctx, &frame_key, frame_key.revision()).shown()).flatten();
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
            key.ink_until_ms,
            &key.skip_picture_fill,
            backdrop.as_deref(),
        );
        put_frame(&store, ctx, frame_key.clone(), doc.clone(), image)
    });
    show.frames.current = Some((frame_key, texture));
    // Presenter View and transition layers never receive the live camera layer, so when a live
    // Cameo omits its poster from the base frame they render a complete poster-filled raster.
    let poster = poster_key(&key, show.presenter, show.remote_opened, show.trans.is_some()).map(|poster_key| {
        let frame = FrameKey::Frame(poster_key);
        let cached = (!animating).then(|| store.state(ctx, &frame, frame.revision()).shown()).flatten();
        let texture = cached.unwrap_or_else(|| {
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
                key.ink_until_ms,
                &[],
                backdrop.as_deref(),
            );
            put_frame(&store, ctx, frame.clone(), doc.clone(), image)
        });
        (frame, texture)
    });
    show.frames.poster = poster;
    show.frames.shown = Some(slide);
    if show.remote_opened && show.presenter && (rendered || changed || show.remote_preview.is_none()) {
        show.remote_preview = show.frames.current_source(ctx).and_then(|source| crate::presenter::Preview::from_image(&source.image));
    }
    show.next_preview = show.frames.next.as_ref().and_then(|_| show.frames.wanted.as_ref().map(|wanted| (wanted.doc.clone(), wanted.slide)));
    let mut live_order: Vec<ShapeId> = framed.iter().copied().chain(cameos.iter().map(|(id, ..)| *id)).collect();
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
    let mut overlays = Vec::with_capacity(live_order.len());
    for &target in &live_order {
        let skip = if full_screen { None } else { overlay_skip(doc, slide, &live_order, target) };
        let Some(skip) = skip else {
            overlays.push(None);
            continue;
        };
        let overlay = FrameKey::Overlay(key.clone(), skip.clone());
        if animating || store.state(ctx, &overlay, overlay.revision()).shown().is_none() {
            let image = render_overlay(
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
                key.ink_until_ms,
            );
            put_picture(&store, ctx, overlay.clone(), doc, image);
        }
        overlays.push(Some(overlay));
    }
    let live = camera_texture.filter(|_| !cameos.is_empty()).map(|_| CameraLayer { opaque: camera_opaque, cameos });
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
    if tr.kind == "morph"
        && let Some(from) = tr.from
        && let Some(a) = doc.slides.get(from)
        && let Some(b) = doc.slides.get(slide)
    {
        let hidden = |id| {
            let state = state_for(tl, id, 0, 0.0, &[], &[]);
            !state.visible || state.opacity <= 0.0 || frame.hidden.contains(&id)
        };
        let morph = deckcraft_anim::morph_frame(doc, a, b, p, &hidden);
        let state = |id| ShapeState { opacity: morph.opacity_of(id), ..Default::default() };
        let opts = RenderOpts {
            scale: size.0 as f64 / doc.slide_size.width.max(1.0),
            size: Some(size),
            state: Some(&state),
            threads: render_threads(),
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
            let missing = keys
                .iter()
                .enumerate()
                .any(|(part, key)| (part >= 2 || tr.from.is_some()) && store.state(ctx, key, key.revision()).shown().is_none());
            if missing {
                for (key, image) in keys.iter().zip(part_textures(doc, tr.from, slide, size)) {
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
            key.ink_until_ms = tr.from_ink;
            let key = FrameKey::Frame(key);
            if store.state(ctx, &key, key.revision()).shown().is_none() {
                let image = render_frame(doc, from, timeline, step, 0.0, size, vec![], &[], render_threads(), &[], &[], tr.from_ink, &[], None);
                put_frame(store, ctx, key.clone(), doc.clone(), image);
            }
            frame.old = Some(key);
        }
        frame.layers = transition_layers(&tr.kind, &tr.option, tr.reverse, p, doc.slide_size.width / doc.slide_size.height.max(1.0));
    }
    ctx.request_repaint();
}

/// Whether the slide carries recorded ink whose visible set changes with the playback cutoff.
pub(super) fn slide_has_timed_ink(doc: &Presentation, slide: usize) -> bool {
    let Some(slide) = doc.slides.get(slide) else { return false };
    let mut timed = false;
    deckcraft_model::walk(&slide.shapes, &mut |shape, _| {
        if let deckcraft_model::ShapeKind::Ink { strokes } = &shape.kind {
            timed |= strokes.iter().any(|stroke| stroke.at_ms.is_some());
        }
    });
    timed
}

/// Adds a live-frame overlay clipped to the slide: foreground shapes above a Cameo must not
/// extend into a letterboxed show's black bars.
fn add_clipped_overlay(painter: &egui::Painter, slide_rect: Rect, shape: egui::Shape) {
    painter.with_clip_rect(slide_rect).add(shape);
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
    let scheme = doc
        .slides
        .get(frame.key.slide)
        .and_then(|s| deckcraft_model::resolve::Ctx::for_slide(doc, s))
        .map_or_else(|| doc.masters.first().map(|m| m.scheme()).unwrap_or_else(|| deckcraft_model::Theme::default().colors), |c| c.scheme);
    // The overlay for each live layer is masked to that layer only: outside the live frames the
    // base slide already draws the same shapes, and a later frame covers earlier ones before its
    // own overlay paints once over its region.
    let over = |k: usize, painter: &egui::Painter, meshes: &[egui::Mesh], rects: &[Rect]| {
        let Some(key) = frame.overlays.get(k).and_then(Option::as_ref) else { return };
        let Some(tex) = texture(key) else { return };
        if let Some(shape) = crate::camera::masked_overlay(tex.id, meshes, rects, slide_rect) {
            add_clipped_overlay(painter, slide_rect, shape);
        }
    };
    for (k, (_, is_cameo, i)) in layers.iter().enumerate() {
        let mut meshes: Vec<egui::Mesh> = Vec::new();
        let mut rects: Vec<Rect> = Vec::new();
        if *is_cameo {
            let Some(live) = frame.live.as_ref() else { continue };
            let (id, x, parent, _affine, st, turn, texture) = &live.cameos[*i];
            let Some(shape) = doc.slides.get(frame.key.slide).and_then(|slide| slide.shape(*id)) else { continue };
            let centre = deckcraft_geom::Point::new(x.w / 2.0, x.h / 2.0);
            let shape_affine = x.affine();
            let to_screen = |p: deckcraft_geom::Point| {
                let p = turn.map_or(p, |turn| turn * p);
                let q = *parent * (shape_affine * crate::camera::animated(p, centre, st) + st.offset);
                view.to_screen(kurbo::Point::new(q.x, q.y))
            };
            if let Some(mask) = crate::camera::cameo_mask(shape, *x, st.clip, &to_screen) {
                meshes.push(mask);
            }
            let clipped = cx.painter.with_clip_rect(slide_rect);
            crate::camera::paint_cameo_clipped(&clipped, texture, shape, *x, st.opacity, live.opaque, st.clip, &to_screen, &scheme);
        } else {
            // A video stacked below a later Cameo must reach the painter before it, so each live
            // frame is added at its own position in the merged order.
            let (_, id, rect, crop) = videos[*i];
            let mut video_shapes = Vec::new();
            if crate::media::paint_frame(&mut video_shapes, media, id, rect, crop) {
                rects.push(rect);
                cx.painter.extend(video_shapes);
            }
        }
        // During a live Cameo fade the base slide already carries the foreground under the
        // partially transparent camera mesh; repainting the cached foreground here would
        // composite it twice.
        let fading_cameo = *is_cameo && frame.live.as_ref().is_some_and(|live| !overlay_during_cameo_fade(live.cameos[*i].4.opacity));
        if !fading_cameo {
            over(k, &cx.painter, &meshes, &rects);
        }
    }
    if let Some(texture) = frame.morph.as_ref().and_then(texture) {
        image(texture);
    } else {
        for layer in &frame.layers {
            // Incoming transitions show the complete poster-filled raster when a live Cameo
            // claims the face: the camera layer paints under the transition layers, not inside it.
            let incoming = frames.poster.as_ref().or(frames.current.as_ref()).map(|(key, _)| key);
            let key = match layer.source {
                Source::Old => frame.old.as_ref(),
                Source::New => incoming,
                Source::OldBack => frame.parts[0].as_ref().or(frame.old.as_ref()),
                Source::NewBack => frame.parts[2].as_ref().or(incoming),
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
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn a_presenter_or_transition_gets_the_poster_filled_raster() {
        let key = Key {
            slide: 0,
            step: 0,
            size: (640, 360),
            doc: 0,
            master: 0,
            ink_until_ms: None,
            hidden: vec![],
            skip_picture_fill: vec![ShapeId(42)],
            plays: vec![],
            gif: 0,
        };
        assert!(poster_key(&key, false, false, false).is_none(), "the audience base stays poster-free");
        for (presenter, remote, transition) in [(true, false, false), (false, true, false), (false, false, true)] {
            let poster = poster_key(&key, presenter, remote, transition).expect("these consumers need the poster");
            assert!(poster.skip_picture_fill.is_empty(), "the companion raster keeps the poster");
            assert_eq!(poster.slide, key.slide);
        }
        let no_cameo = Key { skip_picture_fill: vec![], ..key };
        assert!(poster_key(&no_cameo, true, true, true).is_none(), "without a live Cameo the base already has the poster");
    }

    #[test]
    fn the_live_overlay_is_clipped_to_the_slide_rect() {
        let ctx = Context::default();
        let slide = Rect::from_min_max(egui::pos2(100.0, 80.0), egui::pos2(500.0, 380.0));
        let raw = || egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw(), |ui| {
            add_clipped_overlay(
                ui.painter(),
                slide,
                egui::Shape::rect_filled(Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 1000.0)), 0.0, Color32::WHITE),
            );
        });
        out.textures_delta.clear();
        let painted: Vec<_> = out.shapes.iter().filter(|cs| matches!(cs.shape, egui::Shape::Rect(_))).collect();
        assert_eq!(painted.len(), 1, "the overlay shape is painted");
        let clip = painted[0].clip_rect;
        assert!(
            (clip.min.x - slide.min.x).abs() < 0.01
                && (clip.min.y - slide.min.y).abs() < 0.01
                && (clip.max.x - slide.max.x).abs() < 0.01
                && (clip.max.y - slide.max.y).abs() < 0.01,
            "the foreground overlay is clipped to the slide: {clip:?} vs {slide:?}"
        );
    }
}
