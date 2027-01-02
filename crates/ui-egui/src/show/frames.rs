use super::render::{
    band_skip, base_skip, hidden_on_entry, part_textures, prefetch_job, preview_job, quad_mesh, render_backdrop, render_frame, render_overlay,
    render_threads,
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
    /// Shapes stacked above videos with decoded frames.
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
        /// Recording-preview ink visibility for the arriving slide.
        ink: Option<usize>,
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
    pub cameos: Vec<(ShapeId, crate::camera::LiveCameo, ShapeState, egui::TextureHandle, bool)>,
}

struct PaintFrame {
    key: Key,
    hidden: Vec<ShapeId>,
    live: Option<CameraLayer>,
    /// Animation state for recorded Cameo pictures painted as live video frames.
    clip_states: Vec<(ShapeId, ShapeState)>,
    /// Transformed reveal windows of the animated ancestors of each live layer (live Cameos and
    /// recorded Cameo frames), outer to inner: `(clip, group affine, group box size)`.
    reveals: Vec<(ShapeId, Vec<AncestorReveal>)>,
    /// One band per live layer (`overlays[k]` covers the shapes stacked above layer `k` and below
    /// layer `k + 1`, or above the top layer), rendered with a transparent background and painted
    /// over the whole slide at its stack position, so translucent static content composites once.
    overlays: Vec<(ShapeId, Option<FrameKey>)>,
    /// The complete image of the incoming slide while a transition plays, so its bands are not
    /// lost beneath the transition layers.
    incoming: Option<FrameKey>,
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
    /// The complete current slide for Presenter View and remote previews: the split base plus
    /// the bands above the live layers and the Cameo posters, so presenters see every shape.
    complete: Option<(FrameKey, CachedTexture)>,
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
    #[cfg(test)]
    pub(crate) fn current_texture(&self) -> Option<&CachedTexture> {
        self.current.as_ref().map(|(_, texture)| texture)
    }

    /// The complete current-slide picture for Presenter View, falling back to the current frame
    /// when the slide has no split layers.
    pub(crate) fn presenter_texture(&self) -> Option<&CachedTexture> {
        self.complete.as_ref().map(|(_, texture)| texture).or_else(|| self.current.as_ref().map(|(_, texture)| texture))
    }

    /// The landed preview for the currently wanted identity.
    pub(crate) fn next_texture(&self) -> Option<&CachedTexture> {
        self.next.as_ref().map(|(_, texture)| texture)
    }

    /// Retained current pixels, if their texture has not been evicted.
    #[cfg(test)]
    pub(crate) fn current_source(&self, ctx: &Context) -> Option<Arc<FrameSource>> {
        let key = &self.current.as_ref()?.0;
        self.store.as_ref()?.source(ctx, key, key.revision())
    }

    /// Retained complete current-slide pixels for remote presenter previews, falling back to the
    /// current frame when the slide has no split layers.
    pub(crate) fn presenter_source(&self, ctx: &Context) -> Option<Arc<FrameSource>> {
        let key = self.complete.as_ref().map(|(key, _)| key).or_else(|| self.current.as_ref().map(|(key, _)| key))?;
        self.store.as_ref()?.source(ctx, key, key.revision())
    }

    /// Retained incoming pixels of a transition, including the bands the split base leaves out.
    #[cfg(test)]
    pub(crate) fn incoming_source(&self, ctx: &Context) -> Option<Arc<FrameSource>> {
        let key = self.prepared.as_ref()?.incoming.as_ref()?;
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
    Key {
        slide,
        step: 0,
        size,
        doc: Arc::as_ptr(doc) as usize,
        hidden: hidden_on_entry(doc, slide),
        skip: vec![],
        fill: vec![],
        plays: vec![],
        gif: 0,
        ink: None,
    }
}

/// Whether a group may be split at a live child: an opaque group. A translucent group draws as
/// one opacity layer, so splitting it would apply the opacity twice and let overlapping siblings
/// show through each other. An outer shadow is cast once in the base pass (its shadow pass draws
/// every child, including the ones a band carries) while the band suppresses the repeated group
/// shadow, so a shadowed group still splits and later children stay above the live frame.
pub(crate) fn splits_around_live(_shape: &deckcraft_model::Shape, state: &ShapeState) -> bool {
    state.opacity >= 0.999
}

/// A live layer's ancestor reveal window: the ancestor's animated clip in its own normalized box,
/// the affine mapping that box into slide space, and the box size.
#[derive(Clone, Copy)]
pub(crate) struct AncestorReveal {
    pub(crate) clip: [f64; 4],
    pub(crate) affine: deckcraft_geom::Affine,
    pub(crate) size: (f64, f64),
}

/// The transformed reveal windows of `id`'s animated ancestors, outer to inner. An invalid clip
/// (an empty reveal window) hides the shape completely.
fn ancestor_reveals(shapes: &[deckcraft_model::Shape], id: ShapeId, anim: &impl Fn(ShapeId) -> ShapeState) -> Vec<AncestorReveal> {
    let mut ancestors = Vec::new();
    crate::camera::group_ancestors(shapes, id, deckcraft_geom::Affine::IDENTITY, &mut ancestors);
    let mut out = Vec::new();
    for (ancestor, affine, size) in ancestors {
        let state = anim(ancestor);
        // The ancestor's own animation transform (offset, scale, rotation about its box centre)
        // applies before its clip reveal window, as the slide renderer composes it.
        let affine = crate::media::animated_affine(affine, size, &state);
        let Some(clip) = state.clip else { continue };
        let [l, t, r, b] = clip;
        if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite() && l < r && t < b) {
            out.clear();
            out.push(AncestorReveal { clip: [0.0, 0.0, 0.0, 0.0], affine, size });
            break;
        }
        out.push(AncestorReveal { clip, affine, size });
    }
    out
}

/// Clip paint shapes to the reveal windows of their ancestors, in outer-to-inner order.
fn clip_by_ancestors(shapes: &mut Vec<egui::Shape>, reveals: Option<&[AncestorReveal]>, view: &CanvasView) {
    let Some(reveals) = reveals else { return };
    for reveal in reveals {
        let [l, t, r, b] = reveal.clip;
        if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite() && l < r && t < b) {
            shapes.clear();
            return;
        }
        let corner = |px: f64, py: f64| {
            let q = reveal.affine * deckcraft_geom::Point::new(px * reveal.size.0, py * reveal.size.1);
            view.to_screen(kurbo::Point::new(q.x, q.y))
        };
        let quad = [corner(l, t), corner(r, t), corner(r, b), corner(l, b)];
        let shapes_taken = std::mem::take(shapes);
        *shapes = crate::camera::clip_shapes_to_quad(shapes_taken, quad);
        if shapes.is_empty() {
            return;
        }
    }
}

/// The groups with an outer shadow that a pass draws: the ones its skip list leaves out. Such a
/// group casts its shadow in that pass.
pub(crate) fn shadow_groups_drawn(doc: &Presentation, slide: usize, skip: &[ShapeId]) -> Vec<ShapeId> {
    let Some(slide) = doc.slides.get(slide) else { return vec![] };
    let mut out = Vec::new();
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
        if matches!(sh.kind, deckcraft_model::ShapeKind::Group { .. })
            && sh.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some()
            && !skip.contains(&sh.id)
        {
            out.push(sh.id);
        }
    });
    out
}

/// The groups whose outer shadow a pass must not cast: the ones an earlier pass already cast.
/// A group casts its shadow once, in the first pass that draws it, so the base frame and every
/// later band do not cast it again.
pub(crate) fn suppress_cast_shadows(
    cast: &mut std::collections::HashSet<ShapeId>,
    doc: &Presentation,
    slide: usize,
    skip: &[ShapeId],
) -> Vec<ShapeId> {
    let drawn = shadow_groups_drawn(doc, slide, skip);
    let suppress: Vec<ShapeId> = drawn.iter().copied().filter(|id| cast.contains(id)).collect();
    cast.extend(drawn);
    suppress
}

fn next_ink_due(doc: &Presentation, slide: usize, cutoff: u32) -> Option<u32> {
    fn walk(shapes: &[deckcraft_model::Shape], cutoff: u32, depth: usize) -> Option<u32> {
        if depth > 32 {
            return None;
        }
        shapes
            .iter()
            .filter_map(|shape| match &shape.kind {
                deckcraft_model::ShapeKind::Ink { strokes } => strokes.iter().filter_map(|s| s.at_ms).filter(|&at| at > cutoff).min(),
                deckcraft_model::ShapeKind::Group { children, .. } => walk(children, cutoff, depth + 1),
                _ => None,
            })
            .min()
    }
    doc.slides.get(slide).and_then(|slide| walk(&slide.shapes, cutoff, 0))
}

pub(crate) fn ancestors_of(shapes: &[deckcraft_model::Shape], target: ShapeId) -> Vec<ShapeId> {
    fn walk(shapes: &[deckcraft_model::Shape], target: ShapeId, stack: &mut Vec<ShapeId>, out: &mut Vec<ShapeId>) -> bool {
        for shape in shapes {
            if shape.id == target {
                *out = stack.clone();
                return true;
            }
            if let deckcraft_model::ShapeKind::Group { children, .. } = &shape.kind {
                stack.push(shape.id);
                if walk(children, target, stack, out) {
                    return true;
                }
                stack.pop();
            }
        }
        false
    }
    let mut out = Vec::new();
    walk(shapes, target, &mut Vec::new(), &mut out);
    out
}

fn visible_ink_count(doc: &Presentation, slide: usize, cutoff: u32) -> usize {
    fn walk(shapes: &[deckcraft_model::Shape], cutoff: u32, depth: usize) -> usize {
        if depth > 32 {
            return 0;
        }
        shapes
            .iter()
            .map(|shape| match &shape.kind {
                deckcraft_model::ShapeKind::Ink { strokes } => strokes.iter().filter(|s| s.at_ms.is_some_and(|at| at <= cutoff)).count(),
                deckcraft_model::ShapeKind::Group { children, .. } => walk(children, cutoff, depth + 1),
                _ => 0,
            })
            .sum()
    }
    doc.slides.get(slide).map_or(0, |slide| walk(&slide.shapes, cutoff, 0))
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

/// Prepares this pass's frame at `room_px` device pixels and returns seconds until the earliest media wake.
#[allow(clippy::too_many_arguments)] // camera joins the backdrop/content/overlay inputs
pub(crate) fn prepare(
    show: &mut Show,
    doc: &Arc<Presentation>,
    media: &MediaHost,
    camera: &mut crate::camera::CameraHost,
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
    let mut wake = gifs.iter().filter(|gif| !gif.paused).map(|gif| gif.next).reduce(f64::min);
    if slide >= doc.slides.len() {
        show.frames.current = None;
        show.frames.complete = None;
        show.frames.shown = None;
        show.frames.prepared = None;
        return wake;
    }
    let size = render_size(ctx, doc, room_px);
    let clips = crate::media::slide_media(doc, slide);
    let hidden: Vec<_> = clips
        .iter()
        .filter(|m| {
            m.clip.hidden_during_show(media.status_in(show.doc_uid, m.id).is_some_and(|status| status.state != deckcraft_media::PlayState::Ended))
        })
        .map(|m| m.id)
        .collect();
    let mut shape_hidden = hidden.clone();
    let animating = show.state.playing || show.state.trigger_playing();
    let t = if show.state.playing { show.animation_now(now) - show.step_start } else { 0.0 };
    let plays = show.state.trigger_plays();
    let stamps = show.state.trigger_stamps();
    let times: Vec<_> = gifs.iter().map(|gif| (gif.id, gif.t)).collect();
    let slide_ms = ((now - show.slide_start).max(0.0) * 1000.0).min(f64::from(u32::MAX));
    let ink_until_ms = show.recording_preview.then_some(slide_ms as u32);
    if let Some(cutoff) = ink_until_ms
        && let Some(due) = next_ink_due(doc, slide, cutoff)
    {
        let deadline = show.slide_start + f64::from(due) / 1000.0;
        wake = Some(wake.map_or(deadline, |w| w.min(deadline)));
    }
    let tl = show.timeline(doc).clone();
    let anim = super::live_state(&tl, show.state.step, t, &plays, &stamps);
    shape_hidden.extend(
        clips
            .iter()
            .filter(|m| {
                if !m.clip.video
                    || hidden.contains(&m.id)
                    || !crate::media::is_recorded_cameo(doc, slide, m.id)
                    || media.texture_in(show.doc_uid, m.id).is_none()
                    || show.trans.is_some()
                {
                    return false;
                }
                let alpha = doc.slides.get(slide).and_then(|s| s.shape(m.id)).map_or(1.0, |shape| match &shape.kind {
                    deckcraft_model::ShapeKind::Picture { fill } => fill.alpha.unwrap_or(1.0),
                    _ => 1.0,
                });
                let soft_edge = doc
                    .slides
                    .get(slide)
                    .and_then(|s| s.shape(m.id))
                    .and_then(|shape| shape.effects.as_ref())
                    .and_then(|effects| effects.soft_edge)
                    .is_some_and(|radius| radius > 0.0);
                let state = anim(m.id);
                let mut opacity = if state.visible { state.opacity } else { 0.0 };
                for ancestor in ancestors_of(&doc.slides[slide].shapes, m.id) {
                    let parent = anim(ancestor);
                    if !parent.visible || hidden.contains(&ancestor) {
                        opacity = 0.0;
                        break;
                    }
                    opacity *= parent.opacity;
                }
                alpha < 1.0 || opacity < 1.0 || soft_edge
            })
            .map(|m| m.id),
    );
    let media_uid = show.doc_uid;
    let clip_states: Vec<(ShapeId, ShapeState)> = clips
        .iter()
        .filter(|m| crate::media::is_recorded_cameo(doc, slide, m.id))
        .map(|m| {
            let mut state = anim(m.id);
            for ancestor in ancestors_of(&doc.slides[slide].shapes, m.id) {
                let parent = anim(ancestor);
                state.visible &= parent.visible && !hidden.contains(&ancestor);
                state.opacity *= parent.opacity;
            }
            (m.id, state)
        })
        .collect();
    let clip_state = |id: ShapeId| clip_states.iter().find(|(state_id, _)| *state_id == id).map(|(_, state)| state);
    // A recorded Cameo the animation hides (or fades fully out) is not painted as a live layer, so
    // it must not own a band either: the band would never paint, and the static content above it
    // moved out of the base would disappear.
    let framed: Vec<_> = clips
        .iter()
        .filter(|m| {
            m.clip.video
                && !hidden.contains(&m.id)
                && media.texture_in(media_uid, m.id).is_some()
                && clip_state(m.id).is_none_or(|state| state.visible && state.opacity > 0.0)
        })
        .map(|m| m.id)
        .collect();
    let full_screen = clips.iter().any(|m| {
        framed.contains(&m.id)
            && m.clip.full_screen
            && media.is_playing_in(media_uid, m.id)
            && (!crate::media::is_recorded_cameo(doc, slide, m.id) || {
                let mut state = anim(m.id);
                for ancestor in ancestors_of(&doc.slides[slide].shapes, m.id) {
                    let parent = anim(ancestor);
                    state.visible &= parent.visible && !hidden.contains(&ancestor);
                    state.opacity *= parent.opacity;
                }
                state.visible && state.opacity > 0.0
            })
    });
    // Cameos paint their live frame like a playing video: they are live shapes for the band
    // splits, and the editor paints the same frames (see `crate::camera`).
    // Only a painted camera frame is a live layer: without one the slide texture already shows
    // the shape, and adding its id would double-draw everything above it in the band.
    let has_camera = camera.texture().is_some();
    let cameos: Vec<(ShapeId, crate::camera::LiveCameo, ShapeState, egui::TextureHandle, bool)> = if full_screen || !has_camera {
        vec![]
    } else {
        {
            let _ctx = deckcraft_model::resolve::Ctx::for_slide(&doc, &doc.slides[slide]);
            crate::camera::cameo_boxes_with(&doc.slides[slide].shapes, _ctx.as_ref())
        }
        .into_iter()
        .filter_map(|(shape, x)| {
            let mut state = anim(shape.id);
            for ancestor in ancestors_of(&doc.slides[slide].shapes, shape.id) {
                let parent = anim(ancestor);
                state.visible &= parent.visible && !hidden.contains(&ancestor);
                state.opacity *= parent.opacity;
            }
            crate::camera::live_opacity(&hidden, shape.id, &state)?;
            let adjust = match &shape.kind {
                deckcraft_model::ShapeKind::Picture { fill } => fill.adjust.clone(),
                _ => deckcraft_model::style::PictureAdjust::default(),
            };
            let texture = camera.texture_for(ctx, &adjust)?;
            let opaque = camera.frame_opaque();
            Some((shape.id, x, state, texture, opaque))
        })
        .collect()
    };
    // A fading live camera frame paints its translucent picture over the slide: the Cameo's poster
    // (its picture fill) must not sit behind it or it shows through instead of the slide. Only a
    // Cameo that actually has a camera texture to paint is skipped; without one the poster stays.
    let fill_skip: Vec<ShapeId> = cameos.iter().map(|(id, _, _, _, _)| *id).collect();
    let mut live_order: Vec<ShapeId> = framed.iter().copied().chain(cameos.iter().map(|(id, _, _, _, _)| *id)).collect();
    let mut paint: Vec<ShapeId> = Vec::new();
    if let Some(s) = doc.slides.get(slide) {
        for shape in &s.shapes {
            deckcraft_model::walk(std::slice::from_ref(shape), &mut |sh, _| paint.push(sh.id));
        }
    }
    let top_order = |id: ShapeId| paint.iter().position(|&x| x == id).unwrap_or(usize::MAX);
    live_order.sort_by_key(|id| top_order(*id));
    let reveals: Vec<(ShapeId, Vec<AncestorReveal>)> =
        live_order.iter().map(|&id| (id, doc.slides.get(slide).map_or_else(Vec::new, |s| ancestor_reveals(&s.shapes, id, &anim)))).collect();
    // A group the animation makes translucent is drawn as its own opacity layer; splitting its
    // children around a live child would apply that opacity twice and let overlapping siblings
    // show through each other, so its split stops at the group. Its children therefore stay in the
    // base and the live frame paints over them while the group is translucent, so a sibling after
    // the live child sits behind the live frame until the group becomes opaque again. The egui
    // painter has no group opacity layer to composite the live frame inside; the alternative (a
    // band at the group's opacity) is the visible double-fade this guard prevents. A group with an
    // outer shadow is drawn as one layer for the same reason: splitting its children would cast the
    // group shadow from the lower child in the base and again from the upper child in the band,
    // darkening the overlap.
    let split = |shape: &deckcraft_model::Shape| splits_around_live(shape, &anim(shape.id));
    let frame_skip = if full_screen { vec![] } else { base_skip(doc, slide, &live_order, &split) };
    let key = Key {
        slide,
        step: show.state.step,
        size,
        doc: Arc::as_ptr(doc) as usize,
        hidden: shape_hidden.clone(),
        skip: frame_skip.clone(),
        fill: fill_skip.clone(),
        plays: plays.iter().map(|play| (play.trigger, play.step)).collect(),
        gif: crate::media::gif_key(gifs),
        ink: ink_until_ms.map(|cutoff| visible_ink_count(doc, slide, cutoff)),
    };
    let back_key = BackKey { slide, size, doc: key.doc };
    // A transition's incoming layer is the complete slide: the split base leaves the bands above
    // the lowest live layer out, and those bands paint beneath the transition layers, so using it
    // would drop foreground text above a live Cameo until the transition ends.
    // The transition is drawn while `Transition::progress` has not reached its end: its clock
    // starts on the second rendered frame, so measuring from `tr.start` would expire the complete
    // incoming frame after a slow first render even though the drawn transition is still at zero.
    let transiting = show.trans.as_ref().is_some_and(|tr| tr.kind != "morph" && !tr.finished(now));
    let incoming = if transiting {
        let mut full = key.clone();
        full.skip = Vec::new();
        // The complete incoming image keeps the Cameo's poster: the camera paints before the
        // transition layers, so a poster-less incoming image would cover the live frame with
        // background pixels until the transition ends.
        full.fill = Vec::new();
        let full = FrameKey::Frame(full);
        if animating || store.state(ctx, &full, full.revision()).shown().is_none() {
            let image = render_frame(
                doc,
                slide,
                tl.clone(),
                key.step,
                t,
                size,
                shape_hidden.clone(),
                &[],
                &[],
                &times,
                render_threads(),
                &plays,
                &stamps,
                None,
                ink_until_ms,
            );
            put_frame(&store, ctx, full.clone(), doc.clone(), image);
        }
        Some(full)
    } else {
        None
    };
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
            shape_hidden.clone(),
            &frame_skip,
            &fill_skip,
            &times,
            render_threads(),
            &plays,
            &stamps,
            backdrop.as_deref(),
            ink_until_ms,
        );
        put_frame(&store, ctx, frame_key.clone(), doc.clone(), image)
    });
    show.frames.current = Some((frame_key, texture));
    let complete = if !show.presenter || (key.skip.is_empty() && key.fill.is_empty()) {
        None
    } else {
        let mut full_key = key.clone();
        full_key.skip = Vec::new();
        full_key.fill = Vec::new();
        let full = FrameKey::Frame(full_key);
        let cached = (!animating).then(|| store.state(ctx, &full, full.revision()).shown()).flatten();
        let texture = cached.unwrap_or_else(|| {
            let backdrop = animating.then(|| show.frames.backdrop(ctx, doc, back_key));
            let image = render_frame(
                doc,
                slide,
                tl.clone(),
                key.step,
                t,
                size,
                shape_hidden.clone(),
                &[],
                &[],
                &times,
                render_threads(),
                &plays,
                &stamps,
                backdrop.as_deref(),
                ink_until_ms,
            );
            put_frame(&store, ctx, full.clone(), doc.clone(), image)
        });
        Some((full, texture))
    };
    show.frames.complete = complete;
    show.frames.shown = Some(slide);
    if show.remote_opened && show.presenter && (rendered || changed || show.remote_preview.is_none()) {
        show.remote_preview = show.frames.presenter_source(ctx).and_then(|source| crate::presenter::Preview::from_image(&source.image));
    }
    show.next_preview = show.frames.next.as_ref().and_then(|_| show.frames.wanted.as_ref().map(|wanted| (wanted.doc.clone(), wanted.slide)));
    // The groups whose outer shadow the base frame already casts: a band that draws them again
    // must not cast their shadow a second time.
    let mut cast_shadows: std::collections::HashSet<ShapeId> = shadow_groups_drawn(doc, slide, &frame_skip).into_iter().collect();
    let mut overlays = Vec::with_capacity(live_order.len());
    for (i, &target) in live_order.iter().enumerate() {
        let skip = if full_screen { None } else { band_skip(doc, slide, &live_order, i, &split) };
        let Some(skip) = skip else {
            overlays.push((target, None));
            continue;
        };
        // Shadow ownership is tracked for every band, cached or not: a cached band already
        // contains the shadow it cast, so a later band must not cast that shadow again. The
        // exclusions are part of the overlay identity because they change what it painted.
        let shadow_groups = suppress_cast_shadows(&mut cast_shadows, doc, slide, &skip);
        let overlay = FrameKey::Overlay(key.clone(), skip.clone(), shadow_groups.clone());
        if animating || store.state(ctx, &overlay, overlay.revision()).shown().is_none() {
            let image = render_overlay(
                doc,
                slide,
                tl.clone(),
                key.step,
                t,
                size,
                shape_hidden.clone(),
                &skip,
                &fill_skip,
                &shadow_groups,
                &times,
                render_threads(),
                &plays,
                &stamps,
                ink_until_ms,
            );
            put_picture(&store, ctx, overlay.clone(), doc, image);
        }
        overlays.push((target, Some(overlay)));
    }
    let live = (!cameos.is_empty()).then_some(CameraLayer { cameos });
    let mut prepared = PaintFrame {
        key: key.clone(),
        hidden,
        live,
        clip_states,
        reveals,
        overlays,
        incoming,
        morph: None,
        old: None,
        parts: [None, None, None, None],
        layers: vec![],
    };
    prepare_transition(show, doc, ctx, now, &tl, &store, &mut prepared, ink_until_ms);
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
    let animating = animating && show.record_paused_at.is_none();
    if animating || show.trans.is_some() || clips.iter().any(|m| media.is_playing_in(show.doc_uid, m.id)) { Some(0.0) } else { wake }
}

#[allow(clippy::too_many_arguments)]
fn prepare_transition(
    show: &mut Show,
    doc: &Arc<Presentation>,
    ctx: &Context,
    now: f64,
    tl: &super::Timeline,
    store: &TextureStore<FrameKey>,
    frame: &mut PaintFrame,
    ink_until_ms: Option<u32>,
) {
    let outgoing_ink = show.trans_ink;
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
            ink_until_ms,
            outgoing_ink_until_ms: outgoing_ink,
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
            let ink_key = ink_until_ms.map(|cutoff| visible_ink_count(doc, slide, cutoff));
            let from_ink_key = tr.from.and_then(|from| outgoing_ink.map(|cutoff| visible_ink_count(doc, from, cutoff)));
            let keys: [FrameKey; 4] = std::array::from_fn(|part| FrameKey::Part {
                doc: frame.key.doc,
                from: tr.from,
                to: slide,
                size,
                part,
                ink: if part >= 2 { ink_key } else { from_ink_key },
            });
            let missing = keys
                .iter()
                .enumerate()
                .any(|(part, key)| (part >= 2 || tr.from.is_some()) && store.state(ctx, key, key.revision()).shown().is_none());
            if missing {
                for (key, image) in keys.iter().zip(part_textures(doc, tr.from, slide, size, outgoing_ink, ink_until_ms)) {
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
            key.ink = outgoing_ink.map(|cutoff| visible_ink_count(doc, from, cutoff));
            let key = FrameKey::Frame(key);
            if store.state(ctx, &key, key.revision()).shown().is_none() {
                let image = render_frame(doc, from, timeline, step, 0.0, size, vec![], &[], &[], &[], render_threads(), &[], &[], None, outgoing_ink);
                put_frame(store, ctx, key.clone(), doc.clone(), image);
            }
            frame.old = Some(key);
        }
        frame.layers = transition_layers(&tr.kind, &tr.option, tr.reverse, p, doc.slide_size.width / doc.slide_size.height.max(1.0));
    }
    ctx.request_repaint();
}

/// Paints this pass's frame and media through the document view, followed by transition layers.
pub(crate) fn paint(frames: &ShowFrames, media: &MediaHost, doc_uid: u64, doc: &Presentation, cx: &ContentPainterCx<'_>, view: CanvasView) {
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
    let mut paint: Vec<ShapeId> = Vec::new();
    if let Some(slide) = doc.slides.get(frame.key.slide) {
        for shape in &slide.shapes {
            deckcraft_model::walk(std::slice::from_ref(shape), &mut |sh, _| paint.push(sh.id));
        }
    }
    let order = |id: ShapeId| paint.iter().position(|&x| x == id).unwrap_or(usize::MAX);
    let mut videos: Vec<(
        usize,
        ShapeId,
        deckcraft_geom::Xfrm,
        Rect,
        deckcraft_model::MediaClip,
        f64,
        Option<ShapeState>,
        Option<crate::media::CameoPlacement>,
    )> = Vec::new();
    for m in crate::media::slide_media(doc, frame.key.slide) {
        let id = m.id;
        let state = frame.clip_states.iter().find(|(state_id, _)| *state_id == id).map(|(_, state)| state.clone());
        let opacity = state.as_ref().map_or(1.0, |state| if state.visible { state.opacity } else { 0.0 });
        if !m.clip.video || frame.hidden.contains(&id) || media.texture_in(doc_uid, id).is_none() || opacity <= 0.0 {
            continue;
        }
        let recorded = crate::media::is_recorded_cameo(doc, frame.key.slide, id);
        let full_screen = m.clip.full_screen && media.is_playing_in(doc_uid, id);
        // A full-screen recording paints into the view rect; only a framed one takes the Cameo's
        // placement, or `paint_clip_clipped` would keep it in its shape box.
        let cameo = (recorded && !full_screen).then(|| {
            let default = ShapeState::default();
            let animated = crate::media::animated_affine(m.affine, m.local, state.as_ref().unwrap_or(&default));
            crate::media::CameoPlacement { screen: view.affine() * animated, size: m.local, slide: m.grouped.then_some(animated) }
        });
        let rect = if full_screen {
            view.rect
        } else if let Some(cameo) = &cameo {
            cameo.screen_rect()
        } else {
            Rect::from_points(&view.quad(kurbo::Rect::new(m.xfrm.x, m.xfrm.y, m.xfrm.x + m.xfrm.w, m.xfrm.y + m.xfrm.h)))
        };
        videos.push((order(id), id, m.xfrm, rect, m.clip, opacity, state, cameo));
    }
    let mut layers: Vec<(usize, bool, usize)> = (0..videos.len())
        .map(|i| (videos[i].0, false, i))
        .chain((0..frame.live.as_ref().map_or(0, |l| l.cameos.len())).map(|i| {
            let id = frame.live.as_ref().map_or(ShapeId(0), |l| l.cameos[i].0);
            (order(id), true, i)
        }))
        .collect();
    layers.sort();
    let slide_rect = Rect::from_points(&view.quad(kurbo::Rect::new(0.0, 0.0, doc.slide_size.width, doc.slide_size.height)));
    // Each band is painted over the whole slide right after its live layer: its texture holds only
    // the content between this layer and the next (transparent elsewhere), so the base needs no
    // copy of that content and translucent static shapes composite once over a fading frame.
    let over = |id: ShapeId, painter: &egui::Painter| {
        let Some(key) = frame.overlays.iter().find(|(layer_id, _)| *layer_id == id).and_then(|(_, overlay)| overlay.as_ref()) else { return };
        let Some(tex) = texture(key) else { return };
        painter.with_clip_rect(slide_rect).image(tex.id, rect, tex.uv(), Color32::WHITE);
    };
    for (_, is_cameo, i) in layers.iter() {
        let layer_id;
        if *is_cameo {
            let Some(live) = frame.live.as_ref() else { continue };
            let (id, x, st, texture, opaque) = &live.cameos[*i];
            layer_id = *id;
            let Some(shape) = doc.slides.get(frame.key.slide).and_then(|slide| slide.shape(*id)) else { continue };
            let centre = deckcraft_geom::Point::new(x.local.0 / 2.0, x.local.1 / 2.0);
            let to_screen = |p: deckcraft_geom::Point| {
                let q = x.affine * crate::camera::animated(p, centre, st) + st.offset;
                view.to_screen(kurbo::Point::new(q.x, q.y))
            };
            let clipped = cx.painter.with_clip_rect(slide_rect);
            let effective = crate::camera::live_cameo_geometry(x, st);
            let mut shapes = crate::camera::cameo_shapes(texture, shape, x.local, st.opacity, st.clip, effective, *opaque, &to_screen);
            let reveals = frame.reveals.iter().find(|(id, _)| *id == layer_id).map(|(_, reveals)| reveals.as_slice());
            clip_by_ancestors(&mut shapes, reveals, &view);
            clipped.extend(shapes);
        } else {
            // A video stacked below a later Cameo must reach the painter before it, so each live
            // frame is added at its own position in the merged order.
            let (_, id, x, rect, clip, opacity, state, cameo) = &videos[*i];
            layer_id = *id;
            let reveal = state.as_ref().and_then(|state| state.clip);
            let mut video_shapes = Vec::new();
            if crate::media::paint_clip_clipped(&mut video_shapes, media, doc, frame.key.slide, *id, (doc_uid, *x, *rect, *cameo), clip, reveal) {
                let reveals = frame.reveals.iter().find(|(id, _)| *id == layer_id).map(|(_, reveals)| reveals.as_slice());
                clip_by_ancestors(&mut video_shapes, reveals, &view);
                let video_clip = if clip.full_screen && media.is_playing_in(doc_uid, *id) { view.rect } else { slide_rect };
                let mut clipped = cx.painter.with_clip_rect(video_clip);
                if *opacity < 1.0 {
                    clipped.multiply_opacity(*opacity as f32);
                }
                clipped.extend(video_shapes);
            }
        }
        over(layer_id, &cx.painter);
    }
    if let Some(texture) = frame.morph.as_ref().and_then(texture) {
        image(texture);
    } else {
        for layer in &frame.layers {
            let key = match layer.source {
                Source::Old => frame.old.as_ref(),
                Source::New => frame.incoming.as_ref().or_else(|| frames.current.as_ref().map(|(key, _)| key)),
                Source::OldBack => frame.parts[0].as_ref().or(frame.old.as_ref()),
                Source::NewBack => frame.parts[2].as_ref().or(frame.incoming.as_ref()).or_else(|| frames.current.as_ref().map(|(key, _)| key)),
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
mod reveal_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// An ancestor's reveal clip is carried as a window in its own box plus the affine mapping
    /// that box into slide space, so both live and recorded Cameo frames can be clipped to it.
    #[test]
    fn ancestor_reveals_maps_a_group_clip_to_slide_space() {
        let child = deckcraft_model::Shape { id: ShapeId(2), xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)), ..Default::default() };
        let group = deckcraft_model::Shape {
            id: ShapeId(1),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 50.0, 200.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 200.0, 100.0) },
            ..Default::default()
        };
        let state = |id: ShapeId| {
            if id == ShapeId(1) { ShapeState { clip: Some([0.25, 0.0, 0.75, 1.0]), ..Default::default() } } else { ShapeState::default() }
        };
        let reveals = ancestor_reveals(&[group], ShapeId(2), &state);
        assert_eq!(reveals.len(), 1, "one revealing ancestor");
        assert_eq!(reveals[0].clip, [0.25, 0.0, 0.75, 1.0]);
        assert_eq!(reveals[0].size, (200.0, 100.0));
        let p = reveals[0].affine * deckcraft_geom::Point::new(0.25 * 200.0, 0.0);
        assert!((p.x - 150.0).abs() < 1e-9 && (p.y - 50.0).abs() < 1e-9, "the clip corner lands where the group draws it: {p:?}");
    }

    /// The ancestor's own animation transform (offset here) moves its reveal window before the
    /// clip is mapped into slide space, matching the slide renderer.
    #[test]
    fn an_ancestors_animation_transform_moves_its_reveal_window() {
        let child = deckcraft_model::Shape { id: ShapeId(2), xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)), ..Default::default() };
        let group = deckcraft_model::Shape {
            id: ShapeId(1),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 50.0, 200.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 200.0, 100.0) },
            ..Default::default()
        };
        let state = |id: ShapeId| {
            if id == ShapeId(1) {
                ShapeState { clip: Some([0.25, 0.0, 0.75, 1.0]), offset: deckcraft_geom::Vec2::new(-30.0, 0.0), ..Default::default() }
            } else {
                ShapeState::default()
            }
        };
        let reveals = ancestor_reveals(&[group], ShapeId(2), &state);
        let p = reveals[0].affine * deckcraft_geom::Point::new(0.25 * 200.0, 0.0);
        assert!((p.x - 120.0).abs() < 1e-9, "the reveal window moves with the group's offset: {p:?}");
        assert!((p.y - 50.0).abs() < 1e-9, "the vertical placement is unchanged: {p:?}");
    }

    /// An invalid ancestor reveal window hides the shape completely.
    #[test]
    fn an_invalid_ancestor_reveal_clips_everything_out() {
        let child = deckcraft_model::Shape { id: ShapeId(2), xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)), ..Default::default() };
        let group = deckcraft_model::Shape {
            id: ShapeId(1),
            xfrm: Some(deckcraft_geom::Xfrm::default()),
            kind: deckcraft_model::ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::default() },
            ..Default::default()
        };
        let reveals = ancestor_reveals(&[group], ShapeId(2), &|_| ShapeState { clip: Some([0.5, 0.0, 0.2, 1.0]), ..Default::default() });
        assert_eq!(reveals.len(), 1);
        assert_eq!(reveals[0].clip, [0.0, 0.0, 0.0, 0.0], "an inverted clip becomes an empty window");
    }
}
