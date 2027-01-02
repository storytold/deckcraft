use super::render::{
    below_playing_video, hidden_on_entry, part_textures, prefetch_job, preview_job, quad_mesh, render_backdrop, render_frame, render_overlay,
    render_threads,
};
use super::{BackKey, Key, Layer, Presentation, RenderOpts, ShapeId, ShapeState, Show, ShowState, Source, state_for};
use crate::media::MediaHost;
use craft::behavior::{CanvasView, kurbo};
use craft::host::Wake;
use craft::host::queue::{JobQueue, Priority, QueueOptions, QueueOrder};
use craft::ui::primitives::{CachedTexture, ContentPainterCx, Revision, TextureStore, TextureStoreOptions, texture_side};
use egui::{Color32, ColorImage, Context, Rect, Vec2};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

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
    morphs: JobQueue<MorphJob, ColorImage>,
    /// Lanes of `morphs`: with none, Morph renders each frame in the pass that shows it.
    morph_lanes: usize,
}

/// Frames per second at which a Morph is rendered ahead on worker lanes.
const MORPH_FPS: f64 = 60.0;
/// The longest a Morph waits, after its first frame, for frames rendered ahead before its clock
/// starts anyway.
const MORPH_LEAD_WAIT: f64 = 0.35;
/// Memory for Morph frames rendered ahead and not yet shown.
const MORPH_AHEAD_BYTES: usize = 384 << 20;

/// What a Morph's frames are rendered for. A frame of another Morph, or of this one at another
/// size, is never shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MorphId {
    doc: usize,
    from: usize,
    to: usize,
    size: (u32, u32),
    /// Shapes of the arriving slide left out of the frame (entrance animations, hidden media).
    hidden: Arc<[ShapeId]>,
}

/// One frame of a Morph rendered on a worker lane.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MorphJob {
    id: MorphId,
    index: usize,
}

/// A Morph rendered ahead: drawing a frame takes far longer than a display refresh, so each pass
/// shows the frame due by the clock from those worker lanes have finished, instead of rendering
/// one itself and dropping the refreshes it takes.
struct MorphPlan {
    id: MorphId,
    /// Where its frames are shown: kept for the plan, as the frame key changes with what an
    /// animated GIF shows while the Morph stays the same.
    texture: FrameKey,
    /// Frames from the start (0) to just before the end; frame `i` is at progress `i / frames`.
    frames: usize,
    /// Frames submitted so far, in order.
    submitted: usize,
    /// How many frames may be held at once, rendering or finished and not shown yet.
    ahead: usize,
    /// Frames submitted whose result has not come back: each holds its image while it renders,
    /// even once playback has passed it.
    rendering: usize,
    /// Finished frames not shown yet.
    ready: BTreeMap<usize, ColorImage>,
    /// The frame on screen.
    shown: usize,
    /// When the first frame was shown.
    since: f64,
}

impl MorphPlan {
    /// Frames rendered ahead of the one shown, one after another with none missing.
    fn lead(&self) -> usize {
        (self.shown + 1..self.frames).take_while(|i| self.ready.contains_key(i)).count()
    }
}

struct WantedPreview {
    doc: Arc<Presentation>,
    slide: usize,
    size: (u32, u32),
}

struct PaintFrame {
    key: Key,
    hidden: Vec<ShapeId>,
    overlay: Option<FrameKey>,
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
    morph: Option<MorphPlan>,
    /// The current frame shows a slide whose step waits for its transition (see `prepare`).
    still: Option<FrameKey>,
}

/// Scheduling options for the independent frame, backdrop and preview queues.
pub(crate) struct ShowFrameOptions {
    /// Navigation prefetch scheduling.
    pub next: QueueOptions,
    /// Animation backdrop scheduling.
    pub backdrops: QueueOptions,
    /// Presenter preview scheduling.
    pub previews: QueueOptions,
    /// Morph frames rendered ahead, one per lane, in order.
    pub morphs: QueueOptions,
}

impl Default for ShowFrameOptions {
    fn default() -> Self {
        let options = |name| QueueOptions { name, lanes: usize::from(!cfg!(target_arch = "wasm32")), ..QueueOptions::default() };
        Self {
            next: options("show-next"),
            backdrops: options("show-backdrops"),
            previews: options("show-previews"),
            // One lane fewer than the default leaves a core to the UI thread and the compositor,
            // which show the frames the lanes render. None on wasm32, whose host runs a lane's
            // job before `submit` returns: there each pass renders only the frame it shows.
            morphs: QueueOptions {
                lanes: if cfg!(target_arch = "wasm32") { 0 } else { QueueOptions::default_lanes().saturating_sub(1).max(1) },
                name: "show-morph",
                order: QueueOrder::OldestFirst,
            },
        }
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
                previews: JobQueue::new(host.jobs_shared().clone(), wake.clone(), options.previews),
                morph_lanes: options.morphs.lanes,
                morphs: JobQueue::new(host.jobs_shared().clone(), wake, options.morphs),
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

    /// Whether a Morph is rendered ahead, which starts the transition's clock itself once its
    /// first frames are ready.
    pub(super) fn morph_starts_clock(&self) -> bool {
        self.morph.is_some()
    }

    /// Forgets the Morph rendered ahead and cancels the frames still rendering.
    fn drop_morph(&mut self) {
        if self.morph.take().is_some()
            && let Some(queues) = &self.queues
        {
            queues.morphs.reprioritize(|_, _| None);
            while queues.morphs.try_recv().is_some() {}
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

    /// Media excluded from the prepared frame of `slide`, shared by painting and hit testing.
    pub(super) fn hidden(&self, slide: usize) -> Option<&[ShapeId]> {
        self.prepared.as_ref().filter(|frame| frame.key.slide == slide).map(|frame| frame.hidden.as_slice())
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

/// Prepares this pass's frame at `room_px` device pixels and returns seconds until the earliest media wake.
pub(crate) fn prepare(
    show: &mut Show,
    doc: &Arc<Presentation>,
    media: &MediaHost,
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
    let key = Key {
        slide,
        step: show.state.step,
        size,
        doc: Arc::as_ptr(doc) as usize,
        hidden: hidden.clone(),
        plays: plays.iter().map(|play| (play.trigger, play.step)).collect(),
        gif: crate::media::gif_key(gifs),
    };
    let back_key = BackKey { slide, size, doc: key.doc };
    let frame_key = FrameKey::Frame(key.clone());
    let mut texture = (!animating).then(|| store.state(ctx, &frame_key, frame_key.revision()).shown()).flatten();
    // A step that waits for the slide's transition to end does not move yet: the slide drawn when
    // the wait began stays right, so a Morph is not slowed by redrawing it on every pass.
    let waiting = show.state.playing && !show.state.trigger_playing() && t < 0.0 && show.trans.is_some();
    if texture.is_none() && waiting && show.frames.still.as_ref() == Some(&frame_key) {
        texture = show.frames.current.as_ref().filter(|(current, _)| current == &frame_key).map(|(_, texture)| *texture);
    }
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
        let image =
            render_frame(doc, slide, tl.clone(), key.step, t, size, hidden.clone(), &times, render_threads(), &plays, &stamps, backdrop.as_deref());
        put_frame(&store, ctx, frame_key.clone(), doc.clone(), image)
    });
    show.frames.still = waiting.then(|| frame_key.clone());
    show.frames.current = Some((frame_key, texture));
    show.frames.shown = Some(slide);
    if show.remote_opened && show.presenter && (rendered || changed || show.remote_preview.is_none()) {
        show.remote_preview = show.frames.current_source(ctx).and_then(|source| crate::presenter::Preview::from_image(&source.image));
    }
    show.next_preview = show.frames.next.as_ref().and_then(|_| show.frames.wanted.as_ref().map(|wanted| (wanted.doc.clone(), wanted.slide)));
    let framed: Vec<_> =
        clips.iter().filter(|(id, _, clip)| clip.video && !hidden.contains(id) && media.texture(*id).is_some()).map(|clip| clip.0).collect();
    let full_screen = clips.iter().any(|(id, _, clip)| framed.contains(id) && clip.full_screen && media.is_playing(*id));
    let skip = if full_screen { vec![] } else { below_playing_video(doc, slide, &framed) };
    let overlay = if skip.is_empty() {
        None
    } else {
        let overlay = FrameKey::Overlay(key.clone(), skip.clone());
        if animating || store.state(ctx, &overlay, overlay.revision()).shown().is_none() {
            let image = render_overlay(doc, slide, tl.clone(), key.step, t, size, hidden.clone(), &skip, &times, render_threads(), &plays, &stamps);
            put_picture(&store, ctx, overlay.clone(), doc, image);
        }
        Some(overlay)
    };
    let mut prepared = PaintFrame { key: key.clone(), hidden, overlay, morph: None, old: None, parts: [None, None, None, None], layers: vec![] };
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

/// Clears a transition that has run its course, with any Morph frames rendered ahead for it.
fn end_transition(show: &mut Show, ctx: &Context) {
    show.trans = None;
    show.frames.drop_morph();
    // The preview's exit check ran before preparation cleared its transition.
    if show.preview_only && !show.autoplay {
        ctx.request_repaint();
    }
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
    let Some(tr) = &mut show.trans else {
        show.frames.drop_morph();
        return;
    };
    let (slide, size) = (frame.key.slide, frame.key.size);
    if tr.kind == "morph"
        && let Some(from) = tr.from
        && let Some(b) = doc.slides.get(slide)
        && from < doc.slides.len()
    {
        let mut hidden = vec![];
        deckcraft_model::walk(&b.shapes, &mut |s, _| {
            let state = state_for(tl, s.id, 0, 0.0, &[], &[]);
            if !state.visible || state.opacity <= 0.0 || frame.hidden.contains(&s.id) {
                hidden.push(s.id);
            }
        });
        if tr.finished(now) {
            end_transition(show, ctx);
            return;
        }
        let id = MorphId { doc: frame.key.doc, from, to: slide, size, hidden: hidden.into() };
        let texture = FrameKey::Morph(frame.key.clone(), from);
        let lanes = show.frames.queues.as_ref().map_or(0, |queues| queues.morph_lanes);
        let playing = if lanes == 0 {
            // No worker lanes (wasm32, tests): each pass renders the frame it shows.
            let p = tr.progress(now);
            (p < 1.0).then(|| {
                put_picture(store, ctx, texture.clone(), doc, render_morph(doc, &id, p, render_threads()));
                texture
            })
        } else {
            play_morph(&mut show.frames, tr, id, now, doc, ctx, texture)
        };
        if let Some(texture) = playing {
            frame.morph = Some(texture);
            ctx.request_repaint();
        } else {
            end_transition(show, ctx);
        }
        return;
    }
    show.frames.drop_morph();
    let p = tr.progress(now);
    if p >= 1.0 {
        end_transition(show, ctx);
        return;
    }
    if deckcraft_anim::uses_slide_parts(&tr.kind, &tr.option) {
        let keys: [FrameKey; 4] = std::array::from_fn(|part| FrameKey::Part { doc: frame.key.doc, from: tr.from, to: slide, size, part });
        let missing =
            keys.iter().enumerate().any(|(part, key)| (part >= 2 || tr.from.is_some()) && store.state(ctx, key, key.revision()).shown().is_none());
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
        let key = FrameKey::Frame(key);
        if store.state(ctx, &key, key.revision()).shown().is_none() {
            let hidden = hidden_on_entry(doc, from);
            let image = render_frame(doc, from, timeline, step, 0.0, size, hidden, &[], render_threads(), &[], &[], None);
            put_frame(store, ctx, key.clone(), doc.clone(), image);
        }
        frame.old = Some(key);
    }
    frame.layers = transition_layers(&tr.kind, &tr.option, tr.reverse, p, doc.slide_size.width / doc.slide_size.height.max(1.0));
    ctx.request_repaint();
}

/// Morph frame `id` at progress `p`, rendered with `threads` (0: on the calling thread alone).
fn render_morph(doc: &Presentation, id: &MorphId, p: f64, threads: u16) -> ColorImage {
    let (Some(a), Some(b)) = (doc.slides.get(id.from), doc.slides.get(id.to)) else { return ColorImage::default() };
    let morph = deckcraft_anim::morph_frame(doc, a, b, p, &|shape| id.hidden.contains(&shape));
    let state = |shape| ShapeState { opacity: morph.opacity_of(shape), ..Default::default() };
    let opts = RenderOpts {
        scale: id.size.0 as f64 / doc.slide_size.width.max(1.0),
        size: Some(id.size),
        state: Some(&state),
        threads,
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
        .map(|path| deckcraft_render::PathMorph { id: path.id, from: path.from.clone(), from_box: path.from_box, to_box: path.to_box, t: morph.mix })
        .collect();
    let image = deckcraft_render::render_blend(doc, (id.from, id.to), morph.mix, &morph.shapes, &text, &paths, &opts);
    crate::textures::to_color_image(&image, false)
}

/// Puts the frame of Morph `id` due at `now` under `texture`, rendering the frames after it on
/// worker lanes. The first frame renders here, so the departed slide stays on screen; the clock
/// waits for a few frames to be ready, at most [`MORPH_LEAD_WAIT`], so playback starts ahead of
/// the lanes. A Morph already under way (the window changed size) goes on from the frame its clock
/// has reached. Returns where the frame is, while the Morph is still playing.
fn play_morph(
    frames: &mut ShowFrames,
    tr: &mut super::Transition,
    id: MorphId,
    now: f64,
    doc: &Arc<Presentation>,
    ctx: &Context,
    texture: FrameKey,
) -> Option<FrameKey> {
    let store = frames.store(ctx);
    let queues = frames.queues.as_ref()?;
    if frames.morph.as_ref().is_none_or(|plan| plan.id != id) {
        queues.morphs.reprioritize(|_, _| None);
        while queues.morphs.try_recv().is_some() {}
        let count = ((tr.dur * MORPH_FPS).ceil() as usize).max(2);
        // Frame 0 for a Morph whose clock has not started, else the one it has reached.
        let p = tr.clock.map_or(0.0, |clock| ((now - clock) / tr.dur.max(0.01)).clamp(0.0, 1.0));
        let first = ((p * count as f64) as usize).min(count - 1);
        put_picture(&store, ctx, texture.clone(), doc, render_morph(doc, &id, first as f64 / count as f64, render_threads()));
        let bytes = (id.size.0 as usize * id.size.1 as usize * 4).max(1);
        // As many as the memory budget holds (at least one), but no more than there are after
        // the first.
        let ahead = (MORPH_AHEAD_BYTES / bytes).max(1).min(count - 1);
        frames.morph = Some(MorphPlan {
            id,
            texture,
            frames: count,
            submitted: first + 1,
            ahead,
            rendering: 0,
            ready: BTreeMap::new(),
            shown: first,
            since: now,
        });
    }
    let plan = frames.morph.as_mut()?;
    let texture = plan.texture.clone();
    while let Some(done) = queues.morphs.try_recv() {
        if done.key.id == plan.id {
            plan.rendering = plan.rendering.saturating_sub(1);
            // An empty image is a render that failed: the last good frame stays on screen.
            if done.key.index > plan.shown && done.result.size.iter().all(|&side| side > 0) {
                plan.ready.insert(done.key.index, done.result);
            }
        }
    }
    // Frames still rendering count until they come back, also those playback has skipped.
    while plan.submitted < plan.frames && plan.rendering + plan.ready.len() < plan.ahead {
        let job = MorphJob { id: plan.id.clone(), index: plan.submitted };
        let p = plan.submitted as f64 / plan.frames as f64;
        let (doc, id) = (doc.clone(), plan.id.clone());
        // Lanes render frames side by side, so each one renders alone. A frame whose render
        // panics still comes back (empty, never shown), or it would hold its place for good.
        queues.morphs.submit(job, Priority::NEAR, move |cancel| {
            if cancel.is_cancelled() {
                return ColorImage::default();
            }
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render_morph(&doc, &id, p, 0))).unwrap_or_default()
        });
        plan.submitted += 1;
        plan.rendering += 1;
    }
    queues.morphs.resume();
    // No more than the plan may submit, or a full queue would still wait out the hold.
    let wanted = (queues.morph_lanes * 2).min(plan.ahead).min(plan.frames - 1 - plan.shown);
    let p = tr.progress_held(now, plan.lead() >= wanted || now - plan.since >= MORPH_LEAD_WAIT);
    if p >= 1.0 {
        frames.drop_morph();
        return None;
    }
    let due = ((p * plan.frames as f64) as usize).min(plan.frames - 1);
    if let Some(index) = plan.ready.range(..=due).next_back().map(|(index, _)| *index) {
        plan.ready.retain(|&i, _| i >= index);
        if let Some(image) = plan.ready.remove(&index) {
            put_picture(&store, ctx, texture.clone(), doc, image);
            plan.shown = index;
        }
    }
    Some(texture)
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
    let mut shapes = vec![];
    for (id, x, clip) in crate::media::slide_media(doc, frame.key.slide) {
        if !clip.video || frame.hidden.contains(&id) {
            continue;
        }
        let rect = if clip.full_screen && media.is_playing(id) {
            view.rect
        } else {
            Rect::from_points(&view.quad(kurbo::Rect::new(x.x, x.y, x.x + x.w, x.y + x.h)))
        };
        crate::media::paint_frame(&mut shapes, media, id, rect, clip.crop);
    }
    cx.painter.extend(shapes);
    if let Some(texture) = frame.overlay.as_ref().and_then(texture) {
        image(texture);
    }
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
    fn fade_departing_texture_keeps_hidden_audio_invisible() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{MediaClip, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let audio = ShapeId(5000);
        session.edit(|doc, _| {
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: audio,
                xfrm: Some(Xfrm::new(80.0, 80.0, 240.0, 240.0)),
                kind: ShapeKind::Media(MediaClip { hide_while_not_playing: true, ..Default::default() }),
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "fade", "index": 1}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // The departing slide was displayed, but its cached picture is absent.
        show.frames.shown = Some(0);
        let enter = show.state.goto(&doc, 1);
        assert!(show.apply(enter, &doc, 0.0));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.1, &[], egui::vec2(96.0, 54.0));
        let old = show.frames.prepared.as_ref().and_then(|frame| frame.old.as_ref()).ok_or("fade has no departing texture")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, old, old.revision()).ok_or("departing pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let timeline = ShowState::timeline(&doc, 0);
        let step = timeline.steps();
        let visible = render_frame(&doc, 0, timeline.clone(), step, 0.0, size, vec![], &[], 0, &[], &[], None);
        let hidden = render_frame(&doc, 0, timeline, step, 0.0, size, vec![audio], &[], 0, &[], &[], None);
        assert_ne!(visible.pixels, hidden.pixels, "the fixture's audio glyph must be visible without the hidden mask");
        assert_eq!(source.image.pixels, hidden.pixels, "the fade must not reveal audio hidden on the departing slide");
        Ok(())
    }

    #[test]
    fn finished_transition_clears_trans_stops_idle_wake_and_resumes_prefetch() -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let h = crate::test_harness::harness(session, crate::Services::default());
        let ctx = &h.ctx;
        let media = MediaHost::default();
        let room_px = egui::vec2(96.0, 54.0);
        let size = render_size(ctx, &doc, room_px);
        let next_key = entry_key(&doc, 2, size);

        let mut show = Show::new(&doc, 0, false, false);
        show.frames.initialize(
            ctx,
            &h.state().host,
            ShowFrameOptions {
                next: QueueOptions { lanes: 0, ..Default::default() },
                backdrops: QueueOptions { lanes: 0, ..Default::default() },
                previews: QueueOptions { lanes: 0, ..Default::default() },
                morphs: QueueOptions { lanes: 0, ..Default::default() },
            },
        );
        show.frames.shown = Some(0);
        let enter = show.state.goto(&doc, 1);
        assert!(show.apply(enter, &doc, 0.0));

        // Prime (p = 0.0), bind clock (p = 0.0), and mid-transition (p = 0.5): transition stays active and blocks prefetch.
        for now in [0.0, 0.5, 0.75] {
            let wake = prepare(&mut show, &doc, &media, ctx, now, &[], room_px);
            assert_eq!(wake, Some(0.0), "active transition must keep requesting frames at {now}");
            assert!(show.trans.is_some(), "transition must remain active at {now}");
            let queues = show.frames.queues.as_ref().ok_or("no queues")?;
            assert!(!queues.next.contains(&next_key), "prefetch must stay blocked while transition runs at {now}");
        }

        // At p == 1.0 (now = 1.0), transition clears, idle wake stops, and slide 2 prefetch is queued.
        let wake = prepare(&mut show, &doc, &media, ctx, 1.0, &[], room_px);
        assert!(show.trans.is_none(), "transition must clear once progress reaches 1.0");
        assert_eq!(wake, None, "finished transition must stop forcing 0s repaint wakes");
        assert!(show.frames.queues.as_ref().ok_or("no queues")?.next.contains(&next_key), "next-slide prefetch must resume once transition clears");

        // Once the prefetched frame lands and the pointer idles past POINTER_IDLE, no wake remains.
        show.frames.run_inline(16);
        let wake = prepare(&mut show, &doc, &media, ctx, 3.0, &[], room_px);
        assert_eq!(wake, None);
        assert_eq!(show.next_wake(&doc, &media, 3.0), None);
        assert!(!show.frames.queues.as_ref().ok_or("no queues")?.next.contains(&next_key));
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let next_frame = FrameKey::Frame(next_key);
        assert!(store.state(ctx, &next_frame, next_frame.revision()).shown().is_some(), "slide 2 prefetch must finish and populate the cache");
        Ok(())
    }
}
