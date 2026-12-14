use super::render::{
    below_playing_video, hidden_on_entry, part_textures, prefetch_job, preview_job, quad_mesh, render_backdrop, render_frame, render_overlay,
    render_threads,
};
use super::{BackKey, Key, Layer, ParaState, Presentation, RenderOpts, ShapeId, ShapeState, Show, ShowState, Source, state_for};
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
        /// The slide's key the layer was rendered in: the departing slide's captured frame, or
        /// this pass's frame for the arriving one. The state is part of the identity, so a revisit
        /// in a different state renders anew instead of reusing a stale texture.
        state: Key,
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

    /// The frame the shown slide was last prepared under, when it is slide `slide`: the picture a
    /// departing transition carries the slide off with, so it leaves in the state it was shown in
    /// and shapes with untriggered entrance animations do not flash.
    pub(super) fn shown_frame(&self, slide: Option<usize>) -> Option<FrameKey> {
        let slide = slide?;
        self.current.as_ref().filter(|(key, _)| matches!(key, FrameKey::Frame(k) if k.slide == slide)).map(|(key, _)| key.clone())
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
    Key {
        slide,
        step: 0,
        size,
        doc: Arc::as_ptr(doc) as usize,
        hidden: hidden_on_entry(doc, slide),
        plays: vec![],
        stamps: vec![],
        // Nothing plays on the entry state: the settled step evaluates at no elapsed time.
        elapsed: 0f64.to_bits(),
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
    // A slide whose first step Begins After Previous starts its clock when the transition ends
    // (#2089), so elapsed is negative until then. The elapsed time feeds the frame's identity:
    // clamp it so every pass before the step starts hashes the same key instead of re-keying the
    // frame on each pass while the transition plays.
    let t = if show.state.playing { (now - show.step_start).max(0.0) } else { 0.0 };
    let plays = show.state.trigger_plays();
    let stamps = show.state.trigger_stamps();
    let times: Vec<_> = gifs.iter().map(|gif| (gif.id, gif.t)).collect();
    let key = Key {
        slide,
        step: show.state.step,
        size,
        doc: Arc::as_ptr(doc) as usize,
        hidden: hidden.clone(),
        plays: plays.iter().map(|play| (play.trigger, play.step, play.t.to_bits())).collect(),
        stamps: stamps.iter().map(|stamp| (stamp.trigger, stamp.step, stamp.at)).collect(),
        elapsed: t.to_bits(),
        gif: crate::media::gif_key(gifs),
    };
    let back_key = BackKey { slide, size, doc: key.doc };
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
    let tl = show.timeline(doc).clone();
    let rendered = texture.is_none();
    let changed = show.frames.current.as_ref().is_none_or(|(key, _)| key != &frame_key);
    let texture = texture.unwrap_or_else(|| {
        let backdrop = animating.then(|| show.frames.backdrop(ctx, doc, back_key));
        let image =
            render_frame(doc, slide, tl.clone(), key.step, t, size, hidden.clone(), &times, render_threads(), &plays, &stamps, backdrop.as_deref());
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
        // Each frame shape draws in the state its own slide shows it in, not fully built: the
        // arriving slide at this pass's frame, the departing slide in the state it was shown in,
        // its recorded trigger plays included. Paragraph reveals ride along, so a shape whose
        // entrance was never triggered draws nothing here, as the slide itself hides it. Without a
        // captured picture (a preview, or the show's first frames) the departing slide leaves fully
        // built.
        let tl_a = ShowState::timeline(doc, from);
        let (step_a, t_a, plays_a, stamps_a) = match &tr.old {
            Some(FrameKey::Frame(k)) => (k.step, k.elapsed_secs(), k.shown_plays(), k.shown_stamps()),
            _ => (tl_a.steps(), 0.0, vec![], vec![]),
        };
        let step_b = frame.key.step;
        // The map's keys are the frame's ids: morph_frame gives its shapes and the shapes inside
        // their groups fresh ids and records each one's origin, so two groups repeating a child
        // id keep their own states; the renderer queries every shape, children included, by its
        // frame id.
        let source: std::collections::HashMap<ShapeId, (ShapeId, bool)> = morph.sources.iter().map(|s| (s.id, (s.original, s.old))).collect();
        let merged: std::collections::HashMap<ShapeId, ShapeId> =
            morph.sources.iter().filter_map(|s| s.merged.map(|partner| (s.id, partner))).collect();
        let slide_state = |id: ShapeId| -> Option<ShapeState> {
            let (orig, old) = source.get(&id)?;
            // The departing side leaves in the state the clicks left it in, at the time the
            // captured frame had reached: the stamps order the triggered effects as they were
            // started, not as the Animation Pane lists them.
            Some(if *old { state_for(&tl_a, *orig, step_a, t_a, &plays_a, &stamps_a) } else { state_for(tl, *orig, step_b, 0.0, &[], &[]) })
        };
        let state = |id: ShapeId| {
            let Some(mut st) = slide_state(id) else {
                return ShapeState { opacity: morph.opacity_of(id), ..Default::default() };
            };
            // A merged pair stands for both shapes of its pair and only the arriving one is in the
            // frame: cross-fade the two slides' displayed opacities, so a shape one slide hides
            // does not flash while the other shows it — it fades in, or fades out, with the morph.
            if let Some(partner) = merged.get(&id) {
                let shown = state_for(&tl_a, *partner, step_a, t_a, &plays_a, &stamps_a);
                let dep = if shown.visible && shown.opacity > 0.0 { shown.opacity } else { 0.0 };
                let arr = if st.visible && st.opacity > 0.0 { st.opacity } else { 0.0 };
                st.opacity = morph.opacity_of(id) * (dep * (1.0 - morph.mix) + arr * morph.mix);
                st.visible = st.visible || dep > 0.0;
                // The paragraphs fade between the two slides' displayed states like the shape's
                // opacity: text the departing slide shows must not be hidden at the transition's
                // start because the arriving slide's paragraph entrance was never triggered.
                st.paras = blend_paras(&st.paras, &shown.paras, morph.mix);
            } else {
                st.opacity *= morph.opacity_of(id);
            }
            st
        };
        let opts = RenderOpts {
            scale: size.0 as f64 / doc.slide_size.width.max(1.0),
            size: Some(size),
            state: Some(&state),
            threads: render_threads(),
            ..Default::default()
        };
        // The renderer's text morph draws its pair without any animation state, so a pair rides
        // only where both shapes show fully on their slides; otherwise the ordinary state-aware
        // text path draws it, hiding what the slides hide.
        let fully_shown = |id: ShapeId| {
            slide_state(id).is_none_or(|st| st.visible && st.opacity > 0.0 && st.paras.iter().all(|(_, para)| para.visible && para.opacity > 0.0))
        };
        let text: Vec<_> = morph
            .text
            .iter()
            .filter(|t| fully_shown(t.old) && fully_shown(t.new))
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
        // Retained with its pixels, like the departing slide's picture, so the frame can be read back.
        put_frame(store, ctx, key.clone(), doc.clone(), crate::textures::to_color_image(&image, false));
        frame.morph = Some(key);
    } else {
        if deckcraft_anim::uses_slide_parts(&tr.kind, &tr.option) {
            // The departing side leaves in the state its captured frame describes — fully built
            // when no picture was captured for it — and the arriving side shows this pass's frame,
            // its GIF clock zeroed because layer pixels do not advance with it.
            let old_state = match &tr.old {
                Some(FrameKey::Frame(k)) => Some(k.clone()),
                _ => tr.from.map(|i| {
                    let mut key = entry_key(doc, i, size);
                    key.step = ShowState::timeline(doc, i).steps();
                    key
                }),
            };
            let mut new_state = frame.key.clone();
            new_state.gif = 0;
            let keys: [FrameKey; 4] = std::array::from_fn(|part| {
                let state = if part >= 2 { &new_state } else { old_state.as_ref().unwrap_or(&new_state) };
                FrameKey::Part { state: state.clone(), part }
            });
            let missing = keys
                .iter()
                .enumerate()
                .any(|(part, key)| (part >= 2 || tr.from.is_some()) && store.state(ctx, key, key.revision()).shown().is_none());
            if missing {
                for (key, image) in keys.iter().zip(part_textures(doc, tr.from, slide, size, old_state.as_ref(), &new_state)) {
                    if let Some(image) = image {
                        put_picture(store, ctx, key.clone(), doc, image);
                    }
                }
            }
            frame.parts = std::array::from_fn(|part| (part >= 2 || tr.from.is_some()).then(|| keys[part].clone()));
        } else if let Some(from) = tr.from {
            let timeline = ShowState::timeline(doc, from);
            // The departing slide leaves with the picture it was shown with: a slide left
            // mid-build must not flash shapes whose entrance animations were never triggered.
            // Without a captured picture (a preview) it leaves fully built.
            let key = tr.old.clone().unwrap_or_else(|| {
                let step = timeline.steps();
                let media_hidden = hidden_on_entry(doc, from);
                // Every shape counts, nested groups included: media a slide hides stays hidden
                // there, as the picture a transition carries off must match the slide's own.
                let mut hidden: Vec<ShapeId> = vec![];
                if let Some(s) = doc.slides.get(from) {
                    deckcraft_model::walk(&s.shapes, &mut |sh, _| {
                        let state = state_for(&timeline, sh.id, step, 0.0, &[], &[]);
                        if !state.visible || state.opacity <= 0.0 || media_hidden.contains(&sh.id) {
                            hidden.push(sh.id);
                        }
                    });
                }
                let mut key = entry_key(doc, from, size);
                key.step = step;
                key.hidden = hidden;
                FrameKey::Frame(key)
            });
            if store.state(ctx, &key, key.revision()).shown().is_none() {
                // The captured picture is gone: redraw the departing slide in the state it was
                // shown in, at the time its captured frame had reached, from the captured key.
                // The picture belongs to that key, so it is drawn at the size the key carries:
                // the room may have been resized while the transition ran, and a later visit to
                // the captured size must find the picture it expects, not one drawn at today's
                // room.
                let (step, t, draw_size, hidden, plays, stamps) = match &key {
                    FrameKey::Frame(k) => (k.step, k.elapsed_secs(), k.size, k.hidden.clone(), k.shown_plays(), k.shown_stamps()),
                    _ => (timeline.steps(), 0.0, size, hidden_on_entry(doc, from), vec![], vec![]),
                };
                let image = render_frame(doc, from, timeline, step, t, draw_size, hidden, &[], render_threads(), &plays, &stamps, None);
                put_frame(store, ctx, key.clone(), doc.clone(), image);
            }
            frame.old = Some(key);
        }
        frame.layers = transition_layers(&tr.kind, &tr.option, tr.reverse, p, doc.slide_size.width / doc.slide_size.height.max(1.0));
    }
    ctx.request_repaint();
}

/// The paragraphs of a merged morph pair fade between the two slides' displayed states like the
/// shape's opacity does, so text one slide hides does not flash while the other shows it. A
/// paragraph only one side animates fades from the other side's visible default; the offset and
/// the desaturation follow the same fade.
fn blend_paras(arriving: &[(usize, ParaState)], departing: &[(usize, ParaState)], mix: f64) -> Vec<(usize, ParaState)> {
    let at = |list: &[(usize, ParaState)], i: usize| list.iter().find(|(j, _)| *j == i).map(|(_, p)| *p).unwrap_or_default();
    let mut idx: Vec<usize> = arriving.iter().map(|(i, _)| *i).chain(departing.iter().map(|(i, _)| *i)).collect();
    idx.sort_unstable();
    idx.dedup();
    idx.into_iter()
        .map(|i| {
            let (d, a) = (at(departing, i), at(arriving, i));
            let (dv, av) = (d.visible && d.opacity > 0.0, a.visible && a.opacity > 0.0);
            let (dop, aop) = (if dv { d.opacity } else { 0.0 }, if av { a.opacity } else { 0.0 });
            (
                i,
                ParaState {
                    visible: dv || av,
                    opacity: dop * (1.0 - mix) + aop * mix,
                    offset: d.offset + (a.offset - d.offset) * mix,
                    text_desaturation: d.text_desaturation * (1.0 - mix) + a.text_desaturation * mix,
                },
            )
        })
        .collect()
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

    /// Entrance animations triggered by a later click must not flash on the arriving slide while
    /// the transition brings it in: it is cached in its entry state, with those shapes hidden.
    #[test]
    fn entrance_animations_hidden_during_transition() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        // Two click groups of entrance effects on visibly filled shapes, like a real build slide:
        // click 1 brings in shapes 10 and 17 together, click 2 brings in 16 and 18.
        let ids = [ShapeId(10), ShapeId(17), ShapeId(16), ShapeId(18)];
        let colors = [Rgba::rgb(0xE0, 0x20, 0x20), Rgba::rgb(0x20, 0xC0, 0x20), Rgba::rgb(0x20, 0x40, 0xE0), Rgba::rgb(0xE0, 0xC0, 0x20)];
        session.edit(|doc, _| {
            let slide = Arc::make_mut(&mut doc.slides[1]);
            slide.shapes = ids
                .iter()
                .enumerate()
                .map(|(k, &id)| Shape {
                    id,
                    xfrm: Some(Xfrm::new(60.0 + 160.0 * k as f64, 60.0 + 140.0 * k as f64, 90.0, 70.0)),
                    kind: ShapeKind::Shape,
                    fill: Some(Fill::solid(ColorRef::rgb(colors[k]))),
                    line: Some(Line::none()),
                    ..Default::default()
                })
                .collect();
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 500}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [10], "start": "onClick", "duration": 300}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [17], "start": "withPrevious", "duration": 300}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [16], "start": "onClick", "duration": 300}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [18], "start": "withPrevious", "duration": 300}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        show.frames.shown = Some(0);
        let enter = show.state.goto(&doc, 1);
        assert!(show.apply(enter, &doc, 0.0));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.1, &[], egui::vec2(480.0, 270.0));
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let key = FrameKey::Frame(prepared.key.clone());
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &key, key.revision()).ok_or("arriving pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let timeline = ShowState::timeline(&doc, 1);
        let entry = render_frame(&doc, 1, timeline.clone(), 0, 0.0, size, vec![], &[], 0, &[], &[], None);
        let steps = timeline.steps();
        let built = render_frame(&doc, 1, timeline, steps, 0.0, size, vec![], &[], 0, &[], &[], None);
        // Fixture guard: the entrance shapes must draw, so the comparison is not blank against blank.
        assert_ne!(entry.pixels, built.pixels, "fixture: the entrance shapes must draw");
        assert_eq!(source.image.pixels, entry.pixels, "the arriving slide must be cached in its entry state, untriggered shapes hidden");
        Ok(())
    }

    /// A slide left mid-build must leave in the state it was shown in: the departing picture keeps
    /// the triggered group and hides the never-triggered one, instead of flashing them fully built
    /// for the transition's duration.
    #[test]
    fn departing_slide_leaves_in_its_shown_state() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let ids = [ShapeId(10), ShapeId(17), ShapeId(16), ShapeId(18)];
        let colors = [Rgba::rgb(0xE0, 0x20, 0x20), Rgba::rgb(0x20, 0xC0, 0x20), Rgba::rgb(0x20, 0x40, 0xE0), Rgba::rgb(0xE0, 0xC0, 0x20)];
        session.edit(|doc, sel| {
            // The animations must land on the slide the selection points at.
            sel.slide = 0;
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = ids
                .iter()
                .enumerate()
                .map(|(k, &id)| Shape {
                    id,
                    xfrm: Some(Xfrm::new(60.0 + 160.0 * k as f64, 60.0 + 140.0 * k as f64, 90.0, 70.0)),
                    kind: ShapeKind::Shape,
                    fill: Some(Fill::solid(ColorRef::rgb(colors[k]))),
                    line: Some(Line::none()),
                    ..Default::default()
                })
                .collect();
            Ok(())
        })?;
        // The fade belongs to the arriving slide 1, as a transition always does.
        session.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 500}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [10], "start": "onClick", "duration": 300}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [17], "start": "withPrevious", "duration": 300}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [16], "start": "onClick", "duration": 300}))?;
        session.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [18], "start": "withPrevious", "duration": 300}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // Display slide 0 mid-build: the first click group has played, the second has not.
        let play = show.state.next(&doc);
        assert!(show.apply(play, &doc, 0.0));
        let done = show.state.step_done(&doc);
        assert!(show.apply(done, &doc, 0.02));
        assert_eq!(show.state.step, 1, "fixture: the show must be mid-build");
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.05, &[], egui::vec2(480.0, 270.0));
        // Leave through the fade, as the wheel or a slide jump does.
        let leave = show.state.goto(&doc, 1);
        assert!(show.apply(leave, &doc, 0.06));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.1, &[], egui::vec2(480.0, 270.0));
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let old = prepared.old.as_ref().ok_or("fade has no departing texture")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, old, old.revision()).ok_or("departing pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let timeline = ShowState::timeline(&doc, 0);
        let entry = render_frame(&doc, 0, timeline.clone(), 0, 0.0, size, vec![], &[], 0, &[], &[], None);
        let mid = render_frame(&doc, 0, timeline.clone(), 1, 0.0, size, vec![], &[], 0, &[], &[], None);
        let steps = timeline.steps();
        let built = render_frame(&doc, 0, timeline, steps, 0.0, size, vec![], &[], 0, &[], &[], None);
        // Fixture guards: the three states must differ, so the comparison is not blank against blank.
        assert_ne!(entry.pixels, mid.pixels, "fixture: click group 1 must differ from the entry state");
        assert_ne!(mid.pixels, built.pixels, "fixture: click group 2 must differ from click group 1");
        assert_ne!(source.image.pixels, built.pixels, "the never-triggered group must not flash on the departing slide");
        assert_eq!(source.image.pixels, mid.pixels, "the departing slide must leave in the state it was shown in");
        Ok(())
    }

    /// A text box whose paragraphs carry entrance effects (the timeline knows them only per
    /// paragraph) plus a shape-level entrance rectangle: nothing triggered when a morph transition
    /// brings the slide in. The morph frame must draw none of them, as the slide itself hides them.
    #[test]
    fn morph_arriving_slide_hides_untriggered_shapes() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let text = ShapeId(6);
        let rect = ShapeId(10);
        session.edit(|doc, sel| {
            // The effects land on the slide the selection points at.
            sel.slide = 2;
            let slide = Arc::make_mut(&mut doc.slides[2]);
            slide.shapes = vec![
                Shape {
                    id: text,
                    xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
                    kind: ShapeKind::Shape,
                    text: Some(TextBody::from_text("Alpha\nBeta")),
                    ..Default::default()
                },
                Shape {
                    id: rect,
                    xfrm: Some(Xfrm::new(60.0, 210.0, 120.0, 80.0)),
                    kind: ShapeKind::Shape,
                    fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                    line: Some(Line::none()),
                    ..Default::default()
                },
            ];
            slide.animations = vec![
                // A click group of paragraph entrances, then the rectangle's own: nothing is
                // triggered when the transition brings the slide in.
                Animation { shape: text, paragraph: Some(0), start: AnimStart::OnClick, ..Default::default() },
                Animation { shape: text, paragraph: Some(1), start: AnimStart::WithPrevious, ..Default::default() },
                Animation { shape: rect, start: AnimStart::OnClick, ..Default::default() },
            ];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 2, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 1, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.next(&doc);
        assert!(show.apply(go, &doc, 0.05));
        // Prime the transition's clock, start it, then run it mid-flight.
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[1], &doc.slides[2]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        // What the frame must show: nothing of the arriving slide yet, only the cross-faded backdrops.
        let clean_m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| true);
        let clean = crate::textures::to_color_image(
            &deckcraft_render::render_blend(
                &doc,
                (1, 2),
                clean_m.mix,
                &clean_m.shapes,
                &[],
                &[],
                &RenderOpts { scale, size: Some(size), threads: render_threads(), ..Default::default() },
            ),
            false,
        );
        // Fixture: shown, the untriggered text and the rectangle do draw.
        let full_m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        let full_state = |id: ShapeId| ShapeState { opacity: full_m.opacity_of(id), ..Default::default() };
        let full = crate::textures::to_color_image(
            &deckcraft_render::render_blend(
                &doc,
                (1, 2),
                full_m.mix,
                &full_m.shapes,
                &[],
                &[],
                &RenderOpts { scale, size: Some(size), state: Some(&full_state), threads: render_threads(), ..Default::default() },
            ),
            false,
        );
        assert_ne!(clean.pixels, full.pixels, "fixture: the untriggered shapes must draw when shown");
        assert_eq!(source.image.pixels, clean.pixels, "the morph must not flash the arriving slide's untriggered shapes");
        Ok(())
    }

    /// A morph carries the departing slide off in the state it was shown in: a slide left at its
    /// entry, with its click groups untriggered, must not flash them while it morphs back.
    #[test]
    fn morph_departing_slide_leaves_in_its_shown_state() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let text = ShapeId(6);
        let rect = ShapeId(10);
        session.edit(|doc, sel| {
            sel.slide = 2;
            let slide = Arc::make_mut(&mut doc.slides[2]);
            slide.shapes = vec![
                Shape {
                    id: text,
                    xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
                    kind: ShapeKind::Shape,
                    text: Some(TextBody::from_text("Alpha\nBeta")),
                    ..Default::default()
                },
                Shape {
                    id: rect,
                    xfrm: Some(Xfrm::new(60.0, 210.0, 120.0, 80.0)),
                    kind: ShapeKind::Shape,
                    fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                    line: Some(Line::none()),
                    ..Default::default()
                },
            ];
            slide.animations = vec![
                Animation { shape: text, paragraph: Some(0), start: AnimStart::OnClick, ..Default::default() },
                Animation { shape: text, paragraph: Some(1), start: AnimStart::WithPrevious, ..Default::default() },
                Animation { shape: rect, start: AnimStart::OnClick, ..Default::default() },
            ];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 2, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 2, false, false);
        // Display slide 2 at its entry: both groups untriggered, as the slide itself hides them.
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let back = show.state.prev(&doc);
        assert!(show.apply(back, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[2], &doc.slides[1]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        // What the frame must show: the departing slide in its displayed state — nothing of it
        // drawn — over the cross-faded backdrops. An emptied slide stands in for the shown state.
        let a_shown = deckcraft_model::Slide::default();
        let clean_m = deckcraft_anim::morph_frame(&doc, &a_shown, b, p, &|_| true);
        let clean = crate::textures::to_color_image(
            &deckcraft_render::render_blend(
                &doc,
                (2, 1),
                clean_m.mix,
                &clean_m.shapes,
                &[],
                &[],
                &RenderOpts { scale, size: Some(size), threads: render_threads(), ..Default::default() },
            ),
            false,
        );
        // Fixture: fully built, the untriggered text and the rectangle do draw.
        let full_m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        let full_state = |id: ShapeId| ShapeState { opacity: full_m.opacity_of(id), ..Default::default() };
        let full = crate::textures::to_color_image(
            &deckcraft_render::render_blend(
                &doc,
                (2, 1),
                full_m.mix,
                &full_m.shapes,
                &[],
                &[],
                &RenderOpts { scale, size: Some(size), state: Some(&full_state), threads: render_threads(), ..Default::default() },
            ),
            false,
        );
        assert_ne!(clean.pixels, full.pixels, "fixture: the untriggered shapes must draw when shown");
        assert_eq!(source.image.pixels, clean.pixels, "the departing slide must leave in the state it was shown in");
        Ok(())
    }

    /// The morph applies each slide's animation state to the shapes inside its groups, not only to
    /// the top-level ones: a group child whose entrance was never triggered draws nothing while
    /// the transition brings the slide in, as the slide itself hides it.
    #[test]
    fn morph_applies_state_to_group_children() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let group = ShapeId(20);
        let child = ShapeId(21);
        session.edit(|doc, _| {
            let slide = Arc::make_mut(&mut doc.slides[2]);
            slide.shapes = vec![Shape {
                id: group,
                xfrm: Some(Xfrm::new(60.0, 60.0, 120.0, 90.0)),
                kind: ShapeKind::Group {
                    children: vec![Shape {
                        id: child,
                        xfrm: Some(Xfrm::new(0.0, 0.0, 120.0, 90.0)),
                        kind: ShapeKind::Shape,
                        fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                        line: Some(Line::none()),
                        ..Default::default()
                    }],
                    child: Xfrm::new(0.0, 0.0, 120.0, 90.0),
                },
                ..Default::default()
            }];
            slide.animations = vec![Animation { shape: child, start: AnimStart::OnClick, ..Default::default() }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 2, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 1, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 2);
        assert!(show.apply(go, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[1], &doc.slides[2]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        // The frame gives the group's child a fresh id; the state map keys the child's slide state
        // by that frame id, which the renderer queries.
        let frame_child = m
            .shapes
            .iter()
            .find_map(|(s, _)| match &s.kind {
                ShapeKind::Group { children, .. } => children.first().map(|c| c.id),
                _ => None,
            })
            .ok_or("fixture: the group must be in the morph frame")?;
        let render = |hide_child: bool| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                if hide_child && id == frame_child {
                    st.visible = false;
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (1, 2),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let hidden = render(true);
        let shown = render(false);
        assert_ne!(hidden.pixels, shown.pixels, "fixture: the group child must draw when shown");
        assert_eq!(source.image.pixels, hidden.pixels, "the morph must apply the slide's state to the shapes inside its groups");
        Ok(())
    }

    /// Two unmatched groups that repeat a child id keep their own states: the departing child waits
    /// for a click the show never gives it and stays out of the morph, while the arriving child its
    /// slide shows draws — instead of the first group's hidden state covering both children.
    #[test]
    fn morph_group_children_keep_their_own_states_when_ids_collide() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let group = ShapeId(20);
        let other_group = ShapeId(30);
        let child = ShapeId(21);
        session.edit(|doc, _| {
            let group_at = |id: ShapeId, name: &str, color: u8| Shape {
                id,
                name: name.into(),
                xfrm: Some(Xfrm::new(60.0, 60.0, 120.0, 90.0)),
                kind: ShapeKind::Group {
                    children: vec![Shape {
                        // The same child id on both slides: the repair of duplicate ids only
                        // ever runs within one slide.
                        id: child,
                        xfrm: Some(Xfrm::new(0.0, 0.0, 120.0, 90.0)),
                        kind: ShapeKind::Shape,
                        fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(color, 0x20, 0x20)))),
                        line: Some(Line::none()),
                        ..Default::default()
                    }],
                    child: Xfrm::new(0.0, 0.0, 120.0, 90.0),
                },
                ..Default::default()
            };
            let slide = Arc::make_mut(&mut doc.slides[1]);
            slide.shapes = vec![group_at(group, "departing", 0xE0)];
            // The departing child's entrance waits for a click the show never gives it.
            slide.animations = vec![Animation { shape: child, start: AnimStart::OnClick, ..Default::default() }];
            let slide = Arc::make_mut(&mut doc.slides[2]);
            slide.shapes = vec![group_at(other_group, "arriving", 0x20)];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 2, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 1, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 2);
        assert!(show.apply(go, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[1], &doc.slides[2]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        // The frame's two children, told apart by the slide they came from.
        let mut departed_child = None;
        let mut arriving_child = None;
        for (s, old) in &m.shapes {
            if let ShapeKind::Group { children, .. } = &s.kind
                && let Some(c) = children.first()
            {
                if *old {
                    departed_child = Some(c.id);
                } else {
                    arriving_child = Some(c.id);
                }
            }
        }
        let (departed_child, arriving_child) = (
            departed_child.ok_or("fixture: the morph must carry the departing group")?,
            arriving_child.ok_or("fixture: the morph must carry the arriving group")?,
        );
        assert_ne!(departed_child, arriving_child, "the morph must give each group's child a distinct frame id");
        let render = |keep_arriving: bool| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                // The departing child waits for its click; the arriving child draws on its slide.
                if id == departed_child || (!keep_arriving && id == arriving_child) {
                    st.visible = false;
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (1, 2),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let kept = render(true);
        let dropped = render(false);
        assert_ne!(kept.pixels, dropped.pixels, "fixture: the arriving child must draw when it keeps its own state");
        assert_eq!(source.image.pixels, kept.pixels, "the morph must give each group's child its own slide state");
        Ok(())
    }

    /// A morph carries the departing slide off in the state it was shown in, trigger clicks
    /// included: a shape a click revealed must keep drawing while the slide leaves, instead of
    /// popping out at the transition's start.
    #[test]
    fn morph_departing_slide_keeps_click_revealed_shapes() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, _| {
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            // The entrance rides a triggered sequence, the one a click on the shape starts.
            slide.animations = vec![Animation { shape: rect, trigger: Some(rect), start: AnimStart::OnClick, ..Default::default() }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 1, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // Click the shape's trigger twice: the first click starts the entrance, the second plays
        // it to its end, so the slide shows the shape when it leaves.
        let tl = ShowState::timeline(&doc, 0);
        let hits = [deckcraft_anim::HitShape { id: rect, parent: None, is_group: false, link: None, under_pointer: true }];
        let first = show.state.click(&doc, &tl, &hits, &|_| true, 0.0, None);
        assert!(matches!(first, deckcraft_anim::Click::Animated), "fixture: the click must start the trigger");
        let second = show.state.click(&doc, &tl, &hits, &|_| true, 0.0, None);
        assert!(matches!(second, deckcraft_anim::Click::Animated), "fixture: the second click must complete it");
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[0], &doc.slides[1]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        let departed = m.sources.iter().find(|s| s.old).map(|s| s.id).ok_or("fixture: the morph must carry the departing shape")?;
        let render = |keep: bool| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                if id == departed && !keep {
                    st.visible = false;
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (0, 1),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let kept = render(true);
        let dropped = render(false);
        assert_ne!(kept.pixels, dropped.pixels, "fixture: the revealed shape must draw while the slide leaves");
        assert_eq!(source.image.pixels, kept.pixels, "the morph must keep the departing slide's click-revealed shape");
        Ok(())
    }

    /// A morph carries an entrance the show left mid-play part way in, not reset to not started:
    /// navigation after 0.5 s of a 1 s fade must keep the shape half drawn while the slide leaves.
    #[test]
    fn morph_departing_slide_keeps_a_mid_play_entrance_part_way_in() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, sel| {
            // The animation must land on the slide the selection points at.
            sel.slide = 0;
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            slide.animations = vec![Animation {
                shape: rect,
                class: AnimClass::Entrance,
                effect: "fade".into(),
                start: AnimStart::OnClick,
                duration_ms: 1000,
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 1, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        // The click starts the entrance; the show leaves 0.5 s into its 1 s fade.
        let play = show.state.next(&doc);
        assert!(show.apply(play, &doc, 0.0));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.5, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.55));
        for now in [0.55, 0.6, 0.7] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.7));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[0], &doc.slides[1]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        let departed =
            m.sources.iter().find(|s| s.old && s.original == rect).map(|s| s.id).ok_or("fixture: the morph must carry the departing shape")?;
        let tl_a = ShowState::timeline(&doc, 0);
        let render = |t: f64| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                if id == departed {
                    // The departing shape's state at elapsed time `t`, under the morph's own opacity.
                    st = state_for(&tl_a, rect, 0, t, &[], &[]);
                    st.opacity *= m.opacity_of(id);
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (0, 1),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let mid = render(0.5);
        let not_started = render(0.0);
        assert_ne!(mid.pixels, not_started.pixels, "fixture: the entrance must be part way in at 0.5 s");
        assert_eq!(source.image.pixels, mid.pixels, "the morph must carry the entrance part way in, not reset it to not started");
        Ok(())
    }

    /// A merged morph pair stands for both of its shapes and only the arriving one is in the
    /// frame: it fades in between the departing shape's hidden state and the arriving shape's
    /// shown one, instead of flashing fully built at the transition's start.
    #[test]
    fn morph_merged_pair_fades_between_the_slides_states() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        let shape = || Shape {
            id: rect,
            name: "t".into(),
            xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
            kind: ShapeKind::Shape,
            fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
            line: Some(Line::none()),
            ..Default::default()
        };
        session.edit(|doc, _| {
            // The same named shape on both slides merges into one frame shape. The departing
            // slide hides it until a click; the arriving one shows it.
            let a = Arc::make_mut(&mut doc.slides[0]);
            a.shapes = vec![shape()];
            a.animations = vec![Animation { shape: rect, start: AnimStart::OnClick, ..Default::default() }];
            Arc::make_mut(&mut doc.slides[1]).shapes = vec![shape()];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 1, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let (a, b) = (&doc.slides[0], &doc.slides[1]);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let m = deckcraft_anim::morph_frame(&doc, a, b, p, &|_| false);
        let merged = m.sources.iter().find_map(|s| s.merged.map(|_| s.id)).ok_or("fixture: the morph must merge the pair")?;
        let render = |opacity: f64| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                if id == merged {
                    st.opacity = opacity;
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (0, 1),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        // The departing slide hides the shape, the arriving one shows it: the morph fades it in
        // with the eased mix, not with the raw progress.
        let faded = render(m.mix);
        let flashed = render(1.0);
        assert_ne!(faded.pixels, flashed.pixels, "fixture: the merged shape must draw at both opacities");
        assert_eq!(source.image.pixels, faded.pixels, "the merged pair must fade in from the departing slide's hidden state");
        Ok(())
    }

    /// Slide-part transition textures hide the media a slide hides, nested groups included: the
    /// hidden mask covers every shape of the slide, not only the top-level ones.
    #[test]
    fn slide_part_textures_keep_nested_hidden_media_hidden() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{MediaClip, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let group = ShapeId(20);
        let audio = ShapeId(21);
        session.edit(|doc, _| {
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: group,
                xfrm: Some(Xfrm::new(60.0, 60.0, 120.0, 90.0)),
                kind: ShapeKind::Group {
                    children: vec![Shape {
                        id: audio,
                        xfrm: Some(Xfrm::new(0.0, 0.0, 120.0, 90.0)),
                        kind: ShapeKind::Media(MediaClip { hide_while_not_playing: true, ..Default::default() }),
                        ..Default::default()
                    }],
                    child: Xfrm::new(0.0, 0.0, 120.0, 90.0),
                },
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "reveal", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let size = (480, 270);
        let old = entry_key(&doc, 0, size);
        let new = entry_key(&doc, 1, size);
        let parts = part_textures(&doc, Some(0), 1, size, Some(&old), &new);
        let content = parts[1].as_ref().ok_or("no departing content texture")?;
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let part = |hide_audio: bool| {
            let state = |id: ShapeId| ShapeState { visible: !(hide_audio && id == audio), ..Default::default() };
            crate::textures::to_color_image(
                &deckcraft_render::render_slide_part(
                    &doc,
                    0,
                    deckcraft_render::SlidePart::Content,
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let hidden = part(true);
        let shown = part(false);
        assert_ne!(hidden.pixels, shown.pixels, "fixture: the nested audio glyph must draw when shown");
        assert_eq!(content.pixels, hidden.pixels, "the part texture must keep media a slide hides hidden, nested groups included");
        Ok(())
    }

    /// The arriving slide's part texture shows the state the transition brings it in with: a
    /// click exit the show has not reached yet still draws, instead of the fully built slide
    /// dropping it for the transition's duration.
    #[test]
    fn slide_part_textures_keep_arriving_click_exits_visible() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, _| {
            Arc::make_mut(&mut doc.slides[1]).shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            Arc::make_mut(&mut doc.slides[1]).animations =
                vec![Animation { shape: rect, class: AnimClass::Exit, start: AnimStart::OnClick, ..Default::default() }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "reveal", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let size = (480, 270);
        let old = entry_key(&doc, 0, size);
        let new = entry_key(&doc, 1, size);
        let parts = part_textures(&doc, Some(0), 1, size, Some(&old), &new);
        let content = parts[3].as_ref().ok_or("no arriving content texture")?;
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let part = |hide_rect: bool| {
            let state = |id: ShapeId| ShapeState { visible: !(hide_rect && id == rect), ..Default::default() };
            crate::textures::to_color_image(
                &deckcraft_render::render_slide_part(
                    &doc,
                    1,
                    deckcraft_render::SlidePart::Content,
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let shown = part(false);
        let dropped = part(true);
        assert_ne!(shown.pixels, dropped.pixels, "fixture: the exit shape must draw when shown");
        assert_eq!(content.pixels, shown.pixels, "the arriving part texture must keep a click exit the show has not reached yet");
        Ok(())
    }

    /// The part texture keeps a paragraph build hidden: a text box whose paragraphs each wait for
    /// a click draws none of them in the transition's picture, instead of the whole text flashing
    /// while the slide leaves.
    #[test]
    fn slide_part_textures_keep_a_paragraph_build_hidden() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let text = ShapeId(6);
        session.edit(|doc, _| {
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![Shape {
                id: text,
                xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
                kind: ShapeKind::Shape,
                text: Some(TextBody::from_text("Alpha\nBeta")),
                ..Default::default()
            }];
            // Both paragraphs wait for their clicks: at the entry state the slide shows neither.
            slide.animations = vec![
                Animation { shape: text, paragraph: Some(0), start: AnimStart::OnClick, ..Default::default() },
                Animation { shape: text, paragraph: Some(1), start: AnimStart::OnClick, ..Default::default() },
            ];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "reveal", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let size = (480, 270);
        let old = entry_key(&doc, 0, size);
        let new = entry_key(&doc, 1, size);
        let parts = part_textures(&doc, Some(0), 1, size, Some(&old), &new);
        let content = parts[1].as_ref().ok_or("no departing content texture")?;
        let tl = ShowState::timeline(&doc, 0);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let part = |state: &dyn Fn(ShapeId) -> ShapeState| {
            crate::textures::to_color_image(
                &deckcraft_render::render_slide_part(
                    &doc,
                    0,
                    deckcraft_render::SlidePart::Content,
                    &RenderOpts { scale, size: Some(size), state: Some(state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        // The reduced visibility flag draws every paragraph (none recorded); the slide's own state
        // hides both until their clicks.
        let flagged = part(&|_| ShapeState::default());
        let built = part(&|id| state_for(&tl, id, 0, 0.0, &[], &[]));
        assert_ne!(flagged.pixels, built.pixels, "fixture: the paragraphs must draw when shown");
        assert_eq!(content.pixels, built.pixels, "the part texture must keep a paragraph build hidden until its click");
        Ok(())
    }

    /// The part texture keeps a triggered entrance part way in: navigation after 0.5 s of a 1 s
    /// triggered fade must carry the shape half drawn while the slide leaves, not reset it to not
    /// started and drop it for the transition's duration.
    #[test]
    fn slide_part_textures_keep_a_mid_play_trigger_part_way_in() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, sel| {
            // The animation must land on the slide the selection points at.
            sel.slide = 0;
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            // The entrance rides a triggered sequence, the one a click on the shape starts.
            slide.animations = vec![Animation {
                shape: rect,
                trigger: Some(rect),
                class: AnimClass::Entrance,
                effect: "fade".into(),
                start: AnimStart::OnClick,
                duration_ms: 1000,
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "reveal", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        let tl = ShowState::timeline(&doc, 0);
        let hits = [deckcraft_anim::HitShape { id: rect, parent: None, is_group: false, link: None, under_pointer: true }];
        let first = show.state.click(&doc, &tl, &hits, &|_| true, 0.0, None);
        assert!(matches!(first, deckcraft_anim::Click::Animated), "fixture: the click must start the trigger");
        // The trigger plays to 0.5 s of its 1 s fade when the show leaves.
        show.state.tick(&tl, 0.5);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.5, &[], egui::vec2(480.0, 270.0));
        let leave = show.state.goto(&doc, 1);
        assert!(show.apply(leave, &doc, 0.55));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.6, &[], egui::vec2(480.0, 270.0));
        // The departing key the transition captured and the arriving key this pass prepared.
        let old = match show.trans.as_ref().and_then(|tr| tr.old.as_ref()) {
            Some(FrameKey::Frame(k)) => k.clone(),
            _ => return Err("the transition must capture the departing frame".into()),
        };
        let new = show.frames.prepared.as_ref().ok_or("no prepared frame")?.key.clone();
        let size = (480, 270);
        let parts = part_textures(&doc, Some(0), 1, size, Some(&old), &new);
        let content = parts[1].as_ref().ok_or("no departing content texture")?;
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let part_at = |elapsed: f64| {
            let plays = [deckcraft_anim::TriggerPlay { trigger: rect, step: 0, t: elapsed }];
            let state = |id: ShapeId| state_for(&tl, id, 0, 0.0, &plays, &[]);
            crate::textures::to_color_image(
                &deckcraft_render::render_slide_part(
                    &doc,
                    0,
                    deckcraft_render::SlidePart::Content,
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let mid = part_at(0.5);
        let not_started = part_at(0.0);
        assert_ne!(mid.pixels, not_started.pixels, "fixture: the entrance must be part way in at 0.5 s");
        assert_eq!(content.pixels, mid.pixels, "the part texture must keep the triggered entrance part way in");
        Ok(())
    }

    /// The part texture keeps a main-step entrance part way in: navigation after 0.5 s of a 1 s
    /// fade must carry the shape half drawn while the slide leaves, not reset the step to not
    /// started and drop the shape for the transition's duration.
    #[test]
    fn slide_part_textures_keep_a_mid_play_entrance_part_way_in() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, sel| {
            // The animation must land on the slide the selection points at.
            sel.slide = 0;
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            slide.animations = vec![Animation {
                shape: rect,
                class: AnimClass::Entrance,
                effect: "fade".into(),
                start: AnimStart::OnClick,
                duration_ms: 1000,
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "reveal", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // The click starts the entrance; the show leaves 0.5 s into its 1 s fade.
        let play = show.state.next(&doc);
        assert!(show.apply(play, &doc, 0.0));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.5, &[], egui::vec2(480.0, 270.0));
        let leave = show.state.goto(&doc, 1);
        assert!(show.apply(leave, &doc, 0.55));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.6, &[], egui::vec2(480.0, 270.0));
        // The departing key the transition captured and the arriving key this pass prepared.
        let old = match show.trans.as_ref().and_then(|tr| tr.old.as_ref()) {
            Some(FrameKey::Frame(k)) => k.clone(),
            _ => return Err("the transition must capture the departing frame".into()),
        };
        let new = show.frames.prepared.as_ref().ok_or("no prepared frame")?.key.clone();
        let tl = ShowState::timeline(&doc, 0);
        let size = (480, 270);
        let parts = part_textures(&doc, Some(0), 1, size, Some(&old), &new);
        let content = parts[1].as_ref().ok_or("no departing content texture")?;
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let part_at = |t: f64| {
            let state = |id: ShapeId| state_for(&tl, id, 0, t, &[], &[]);
            crate::textures::to_color_image(
                &deckcraft_render::render_slide_part(
                    &doc,
                    0,
                    deckcraft_render::SlidePart::Content,
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let mid = part_at(0.5);
        let not_started = part_at(0.0);
        assert_ne!(mid.pixels, not_started.pixels, "fixture: the entrance must be part way in at 0.5 s");
        assert_eq!(content.pixels, mid.pixels, "the part texture must keep the entrance part way in");
        Ok(())
    }

    /// The departing slide's redraw after its picture was evicted keeps a mid-play entrance part
    /// way in: the captured key says how far into the step the slide had got, and the redraw
    /// evaluates the step at that time instead of resetting it to not started.
    #[test]
    fn departing_slide_redraw_keeps_a_mid_play_entrance() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, sel| {
            // The animation must land on the slide the selection points at.
            sel.slide = 0;
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            slide.animations = vec![Animation {
                shape: rect,
                class: AnimClass::Entrance,
                effect: "fade".into(),
                start: AnimStart::OnClick,
                duration_ms: 1000,
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "fade", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // The click starts the entrance; the show leaves 0.5 s into its 1 s fade.
        let play = show.state.next(&doc);
        assert!(show.apply(play, &doc, 0.0));
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.5, &[], egui::vec2(480.0, 270.0));
        let leave = show.state.goto(&doc, 1);
        assert!(show.apply(leave, &doc, 0.55));
        // The captured picture is evicted before the transition needs it.
        let captured = show.trans.as_ref().and_then(|tr| tr.old.clone()).ok_or("fade must capture the departing frame")?;
        match show.frames.store.as_ref() {
            Some(store) => store.forget(&ctx, &captured),
            None => return Err("no texture store".into()),
        }
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.6, &[], egui::vec2(480.0, 270.0));
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let old = prepared.old.as_ref().ok_or("fade has no departing texture")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, old, old.revision()).ok_or("the redrawn pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let timeline = ShowState::timeline(&doc, 0);
        let frame_at = |t: f64| render_frame(&doc, 0, timeline.clone(), 0, t, size, vec![], &[], render_threads(), &[], &[], None);
        let mid = frame_at(0.5);
        let not_started = frame_at(0.0);
        assert_ne!(mid.pixels, not_started.pixels, "fixture: the entrance must be part way in at 0.5 s");
        assert_eq!(source.image.pixels, mid.pixels, "the redraw must keep the entrance part way in");
        Ok(())
    }

    /// Same-slide navigation arrives in the state the show restores the slide to, not the earlier
    /// captured one: typing the current slide number while a step plays completes it, and the
    /// transition's arriving side must show it even though the departing side leaves with the
    /// captured frame.
    #[test]
    fn slide_part_textures_same_slide_navigation_arrives_in_its_new_state() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimStart, Animation, ColorRef, Fill, Line, Rgba, Shape, ShapeKind};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let rect = ShapeId(10);
        session.edit(|doc, _| {
            let slide = Arc::make_mut(&mut doc.slides[1]);
            slide.shapes = vec![Shape {
                id: rect,
                xfrm: Some(Xfrm::new(60.0, 60.0, 90.0, 70.0)),
                kind: ShapeKind::Shape,
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xE0, 0x20, 0x20)))),
                line: Some(Line::none()),
                ..Default::default()
            }];
            slide.animations = vec![Animation { shape: rect, start: AnimStart::OnClick, ..Default::default() }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "reveal", "index": 1, "duration": 500}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let size = (480, 270);
        // The show leaves and re-enters slide 1: the captured frame is the entry state, the
        // restored one has the click played. Both endpoints are slide 1.
        let old = entry_key(&doc, 1, size);
        let mut new = entry_key(&doc, 1, size);
        new.step = ShowState::timeline(&doc, 1).steps();
        let parts = part_textures(&doc, Some(1), 1, size, Some(&old), &new);
        let tl = ShowState::timeline(&doc, 1);
        let scale = size.0 as f64 / doc.slide_size.width.max(1.0);
        let part = |step: usize| {
            let state = |id: ShapeId| state_for(&tl, id, step, 0.0, &[], &[]);
            crate::textures::to_color_image(
                &deckcraft_render::render_slide_part(
                    &doc,
                    1,
                    deckcraft_render::SlidePart::Content,
                    &RenderOpts { scale, size: Some(size), state: Some(&state), threads: render_threads(), ..Default::default() },
                ),
                false,
            )
        };
        let left = part(0);
        let arrived = part(new.step);
        assert_ne!(left.pixels, arrived.pixels, "fixture: the entrance shape must draw once played");
        let departing = parts[1].as_ref().ok_or("no departing content texture")?;
        let arriving = parts[3].as_ref().ok_or("no arriving content texture")?;
        assert_eq!(departing.pixels, left.pixels, "the departing side must leave in the captured state");
        assert_eq!(arriving.pixels, arrived.pixels, "same-slide navigation must arrive in the state the show restores");
        Ok(())
    }

    /// A morph carries the departing slide off in the order its triggers were clicked in, not the
    /// Animation Pane's: an exit clicked before an entrance of the same paragraph leaves the
    /// paragraph shown, and the morph must keep it shown instead of dropping it because the pane
    /// lists the entrance first.
    #[test]
    fn morph_departing_slide_keeps_the_order_its_triggers_were_clicked_in() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let text = ShapeId(6);
        let hide = ShapeId(30);
        let reveal = ShapeId(31);
        session.edit(|doc, _| {
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes = vec![
                Shape {
                    id: text,
                    xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
                    kind: ShapeKind::Shape,
                    text: Some(TextBody::from_text("Alpha")),
                    ..Default::default()
                },
                Shape { id: hide, xfrm: Some(Xfrm::new(60.0, 220.0, 90.0, 70.0)), ..Default::default() },
                Shape { id: reveal, xfrm: Some(Xfrm::new(180.0, 220.0, 90.0, 70.0)), ..Default::default() },
            ];
            // The pane lists the entrance before the exit, while the clicks below run the other way.
            slide.animations = vec![
                Animation {
                    shape: text,
                    paragraph: Some(0),
                    class: AnimClass::Entrance,
                    trigger: Some(reveal),
                    start: AnimStart::OnClick,
                    ..Default::default()
                },
                Animation {
                    shape: text,
                    paragraph: Some(0),
                    class: AnimClass::Exit,
                    trigger: Some(hide),
                    start: AnimStart::OnClick,
                    ..Default::default()
                },
            ];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 1, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // Click the exit trigger to its end, then the entrance trigger to its end (each takes a
        // click to start and one to complete): the clicks leave the paragraph shown, the pane's
        // order would leave it hidden.
        let tl = ShowState::timeline(&doc, 0);
        let hit = |id: ShapeId| [deckcraft_anim::HitShape { id, parent: None, is_group: false, link: None, under_pointer: true }];
        for _ in 0..2 {
            assert!(matches!(show.state.click(&doc, &tl, &hit(hide), &|_| true, 0.0, None), deckcraft_anim::Click::Animated));
        }
        for _ in 0..2 {
            assert!(matches!(show.state.click(&doc, &tl, &hit(reveal), &|_| true, 0.0, None), deckcraft_anim::Click::Animated));
        }
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let m = deckcraft_anim::morph_frame(&doc, &doc.slides[0], &doc.slides[1], p, &|_| false);
        // The frame's id of the departing text shape.
        let text_id =
            m.sources.iter().find(|s| s.old && s.original == text).map(|s| s.id).ok_or("fixture: the morph must carry the departing text")?;
        let render = |para_shown: bool| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                if id == text_id {
                    st.paras = vec![(0, deckcraft_render::ParaState { visible: para_shown, ..Default::default() })];
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (0, 1),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts {
                        scale: size.0 as f64 / doc.slide_size.width.max(1.0),
                        size: Some(size),
                        state: Some(&state),
                        threads: render_threads(),
                        ..Default::default()
                    },
                ),
                false,
            )
        };
        let shown = render(true);
        let dropped = render(false);
        assert_ne!(shown.pixels, dropped.pixels, "fixture: the paragraph must draw when shown");
        assert_eq!(source.image.pixels, shown.pixels, "the morph must leave the paragraph as the clicks left it, not as the pane orders it");
        Ok(())
    }

    /// A merged morph pair's paragraphs fade between the two slides' displayed states like its
    /// opacity does: text the departing slide shows does not hide at the transition's start
    /// because the arriving slide's paragraph entrance was never triggered.
    #[test]
    fn morph_merged_pair_paragraphs_fade_between_the_slides_states() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let text = ShapeId(6);
        let shape = || Shape {
            id: text,
            name: "t".into(),
            xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
            kind: ShapeKind::Shape,
            text: Some(TextBody::from_text("Alpha")),
            ..Default::default()
        };
        session.edit(|doc, _| {
            // The same named text box on both slides merges into one frame shape. The departing
            // slide shows it; the arriving slide hides its paragraph until a click that never comes.
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![shape()];
            let b = Arc::make_mut(&mut doc.slides[1]);
            b.shapes = vec![shape()];
            b.animations =
                vec![Animation { shape: text, paragraph: Some(0), class: AnimClass::Entrance, start: AnimStart::OnClick, ..Default::default() }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "morph", "index": 1, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.05));
        for now in [0.05, 0.1, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
        }
        let p = show.trans.as_mut().map_or(f64::NAN, |tr| tr.progress(0.3));
        assert!(p > 0.0 && p < 1.0, "fixture: the transition must be mid-flight, got {p}");
        let prepared = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
        let morph = prepared.morph.clone().ok_or("the morph transition prepared no morph frame")?;
        let store = show.frames.store.as_ref().ok_or("no texture store")?;
        let source = store.source::<FrameSource>(&ctx, &morph, morph.revision()).ok_or("morph pixels were not retained")?;
        let size = (source.image.size[0] as u32, source.image.size[1] as u32);
        let m = deckcraft_anim::morph_frame(&doc, &doc.slides[0], &doc.slides[1], p, &|_| false);
        let merged = m.sources.iter().find_map(|s| s.merged.map(|_| s.id)).ok_or("fixture: the morph must merge the pair")?;
        let render = |para: deckcraft_render::ParaState| {
            let state = |id: ShapeId| {
                let mut st = ShapeState { opacity: m.opacity_of(id), ..Default::default() };
                if id == merged {
                    // The merged shape's own opacity, cross-faded between the two shown states
                    // exactly as the frame's blend computes it.
                    st.opacity = m.opacity_of(id) * (1.0 * (1.0 - m.mix) + 1.0 * m.mix);
                    st.paras = vec![(0, para)];
                }
                st
            };
            crate::textures::to_color_image(
                &deckcraft_render::render_blend(
                    &doc,
                    (0, 1),
                    m.mix,
                    &m.shapes,
                    &[],
                    &[],
                    &RenderOpts {
                        scale: size.0 as f64 / doc.slide_size.width.max(1.0),
                        size: Some(size),
                        state: Some(&state),
                        threads: render_threads(),
                        ..Default::default()
                    },
                ),
                false,
            )
        };
        // The departing slide shows the paragraph, the arriving slide's entrance was never
        // triggered: the merged pair fades it out with the eased mix, not drops it at the start.
        let faded = render(deckcraft_render::ParaState { visible: true, opacity: 1.0 - m.mix, ..Default::default() });
        let dropped = render(deckcraft_render::ParaState { visible: false, ..Default::default() });
        assert_ne!(faded.pixels, dropped.pixels, "fixture: the paragraph must draw at both states");
        assert_eq!(source.image.pixels, faded.pixels, "the merged pair must fade its paragraphs between the slides' states");
        Ok(())
    }

    /// A slide whose first step Begins After Previous starts its clock when the transition ends
    /// (#2089): until then the elapsed time stays clamped at zero, so every pass of the running
    /// transition hashes the same frame key and part keys instead of re-keying them each pass.
    #[test]
    fn pre_start_elapsed_does_not_rekey_the_transition_layers() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{AnimClass, AnimStart, Animation, Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.edit(|doc, _| {
            let b = Arc::make_mut(&mut doc.slides[1]);
            b.shapes = vec![Shape {
                id: ShapeId(6),
                name: "t".into(),
                xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
                kind: ShapeKind::Shape,
                text: Some(TextBody::from_text("Alpha")),
                ..Default::default()
            }];
            // Begins After Previous: an auto step whose clock starts when the slide's transition
            // has finished, so the slide plays while the step has not started yet.
            b.animations = vec![Animation { shape: ShapeId(6), class: AnimClass::Entrance, start: AnimStart::AfterPrevious, ..Default::default() }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "pan", "index": 1, "duration": 800}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.05));
        // The transition runs to 0.85 and the step's clock starts then, so the elapsed time is
        // negative on every pass until the transition ends.
        let mut keys = Vec::new();
        let mut parts = Vec::new();
        for now in [0.1, 0.2, 0.3] {
            let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, now, &[], egui::vec2(480.0, 270.0));
            let frame = show.frames.prepared.as_ref().ok_or("no prepared frame")?;
            keys.push(frame.key.clone());
            parts.push(frame.parts.clone());
        }
        assert_eq!(keys[0], keys[1], "the frame must not re-key between passes before the step starts");
        assert_eq!(keys[1], keys[2], "the frame must not re-key between passes before the step starts");
        assert_eq!(parts[0], parts[1], "the part keys must not re-key between passes before the step starts");
        assert_eq!(parts[1], parts[2], "the part keys must not re-key between passes before the step starts");
        assert_eq!(keys[0].elapsed, 0f64.to_bits(), "elapsed must clamp at zero before the step starts");
        Ok(())
    }

    /// A departing picture the store evicted is redrawn at the size its captured key carries, not
    /// at today's room: the room may have been resized while the transition ran, and a later visit
    /// to the captured size must find the picture it expects.
    #[test]
    fn an_evicted_departing_picture_is_redrawn_at_its_captured_size() -> Result<(), Box<dyn std::error::Error>> {
        use deckcraft_geom::Xfrm;
        use deckcraft_model::{Shape, ShapeKind, TextBody};
        use serde_json::json;

        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        session.edit(|doc, _| {
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: ShapeId(6),
                name: "t".into(),
                xfrm: Some(Xfrm::new(60.0, 60.0, 300.0, 120.0)),
                kind: ShapeKind::Shape,
                text: Some(TextBody::from_text("Alpha")),
                ..Default::default()
            }];
            Ok(())
        })?;
        session.execute("transition.set", &json!({"kind": "fade", "index": 1}))?;
        let doc = session.active().ok_or("no document")?.doc.clone();
        let ctx = Context::default();
        let mut show = Show::new(&doc, 0, false, false);
        // The departing slide is displayed at a large room, then the show moves on.
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.0, &[], egui::vec2(480.0, 270.0));
        show.frames.shown = Some(0);
        let go = show.state.goto(&doc, 1);
        assert!(show.apply(go, &doc, 0.05));
        let old = show.trans.as_ref().and_then(|tr| tr.old.clone()).ok_or("the fade captured no departing key")?;
        let captured = match &old {
            FrameKey::Frame(k) => k.size,
            _ => (0, 0),
        };
        assert_ne!(captured, (96, 54), "fixture: the two rooms must render at different sizes");
        // The store evicts the captured picture; the next pass at a small room redraws it.
        {
            let store = show.frames.store.as_ref().ok_or("no texture store")?;
            store.forget(&ctx, &old);
        }
        let _ = prepare(&mut show, &doc, &MediaHost::default(), &ctx, 0.2, &[], egui::vec2(96.0, 54.0));
        let source = show
            .frames
            .store
            .as_ref()
            .ok_or("no texture store")?
            .source::<FrameSource>(&ctx, &old, old.revision())
            .ok_or("the evicted departing picture was not redrawn")?;
        let redrawn = (source.image.size[0] as u32, source.image.size[1] as u32);
        assert_eq!(redrawn, captured, "the redrawn picture must carry its captured key's size, not today's room");
        Ok(())
    }
}
