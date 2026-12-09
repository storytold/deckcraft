//! Multi-resolution asynchronous tiled canvas renderer for large slides and posters.
//!
//! Large posters (e.g. A0 / 39"×27") exceed tens of millions of pixels when zoomed in. Rendering
//! one monolithic texture blocks the UI thread and consumes hundreds of megabytes. This module
//! keeps:
//! - a compact, linearly filtered overview texture of the whole slide (instant fallback during fast
//!   pan/zoom and shared with the poster minimap; deferred asynchronously when zoomed in so
//!   off-screen media is never decoded eagerly),
//! - a bounded LRU + camera-distance cache of 512×512 device-pixel tiles at quantized LOD scales
//!   (plus exact native device pixels once zoom settles), using stale-while-revalidate so edits
//!   never flash back to the blurry overview,
//! - a live GPU interactive sprite layer during shape/image Move, Resize, Rotate, and Duplicate
//!   drags so dragging runs at full display frame rate with zero tile thrashing,
//! - immediate same-frame refresh of small localized dirty regions (such as typing text) touching
//!   at most a few visible tiles, and
//! - a background worker pool that streams visible tiles center-outward plus camera-velocity
//!   lookahead without blocking input or frame pacing.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

use craft::behavior::CanvasView;
use craft::behavior::kurbo::Rect as DocRect;
use craft::ui::primitives::Draw;
use deckcraft_geom::{Affine, Point, Rect};
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::{Master, Presentation, ShapeId, Slide};
use deckcraft_render::{Region, RenderOpts};
use egui::{ColorImage, Context, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode};

/// Side length (device pixels) of one square canvas tile.
pub(super) const TILE_PX: i32 = 512;
/// Longest side (device pixels) of the whole-slide overview fallback texture.
const OVERVIEW_MAX_SIDE: u32 = 768;
/// Minimum visible fraction of the slide to synchronously render the overview on first open.
/// When zoomed in below this threshold, only on-screen tiles load first and overview streams async.
const SYNC_OVERVIEW_COVERAGE: f64 = 0.65;
/// Tile-units-per-frame speed threshold above which directional camera-velocity streaming engages.
const PAN_VELOCITY_EPS: f64 = 0.05;
/// Maximum tiles retained in GPU memory (48 × 512×512×4 ≈ 48 MiB worst case).
const MAX_CACHED_TILES: usize = 48;
/// Maximum newly finished tile images uploaded to the GPU in a single UI frame.
const MAX_UPLOADS_PER_FRAME: usize = 6;
/// Milliseconds after the last zoom change before snapping tiles to exact 1:1 device scale.
const ZOOM_SETTLE_MS: f64 = 85.0;
/// Milliseconds after the last localized edit before refreshing the minimap overview in background.
const OVERVIEW_DEBOUNCE_MS: f64 = 400.0;
/// Maximum visible dirty tiles rendered synchronously for instant zero-lag typing / drag handoff.
const MAX_SYNC_DIRTY_TILES: usize = 4;
/// Maximum simultaneous shapes composited on the live GPU drag sprite layer.
const MAX_DRAG_SPRITES: usize = 32;
/// Longest pixel side of an interactive drag sprite texture (keeps drag-start capture ~2–6 ms).
const DRAG_SPRITE_MAX_SIDE: f64 = 1024.0;
/// Full-slide pixel side threshold above which tiled async rendering activates.
pub(super) const TILED_THRESHOLD_PX: u32 = 1280;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct TileKey {
    scale_bits: u64,
    tx: i32,
    ty: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum JobKind {
    Tile(TileKey),
    Overview,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct JobId {
    generation: u64,
    kind: JobKind,
}

struct TileJob {
    id: JobId,
    doc: Arc<Presentation>,
    slide_index: usize,
    layout: Option<(usize, Option<usize>)>,
    scale: f64,
    region: Region,
    skip_ids: Arc<[ShapeId]>,
    editing_text: Option<ShapeId>,
    grayscale: bool,
    ctx: Context,
}

struct TileResult {
    id: JobId,
    scale: f64,
    region: Region,
    image: ColorImage,
    render_ms: f64,
}

#[derive(Default)]
struct QueueState {
    generation: u64,
    shutdown: bool,
    pending: VecDeque<TileJob>,
    in_flight: HashSet<JobId>,
    ready: VecDeque<TileResult>,
}

struct WorkerPool {
    shared: Arc<(Mutex<QueueState>, Condvar)>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl WorkerPool {
    fn new() -> Self {
        let shared = Arc::new((Mutex::new(QueueState::default()), Condvar::new()));
        let count = std::thread::available_parallelism().map(|n| (n.get() / 2).clamp(2, 4)).unwrap_or(2);
        let mut handles = Vec::with_capacity(count);
        for i in 0..count {
            let shared = Arc::clone(&shared);
            let builder = std::thread::Builder::new().name(format!("deckcraft-tile-{i}"));
            if let Ok(handle) = builder.spawn(move || worker_loop(shared)) {
                handles.push(handle);
            }
        }
        Self { shared, handles }
    }

    fn set_generation(&self, generation: u64) {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        q.generation = generation;
        q.pending.retain(|job| job.id.generation == generation);
        q.ready.retain(|res| res.id.generation == generation);
        cv.notify_all();
    }

    fn drain_ready(&self, generation: u64, limit: usize) -> (Vec<TileResult>, bool) {
        let (lock, _) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = Vec::with_capacity(limit.min(q.ready.len()));
        while out.len() < limit {
            let Some(res) = q.ready.pop_front() else { break };
            if res.id.generation == generation {
                out.push(res);
            }
        }
        let more = !q.ready.is_empty();
        (out, more)
    }

    fn replace_pending(&self, generation: u64, jobs: Vec<TileJob>) {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        q.generation = generation;
        q.pending.clear();
        for job in jobs {
            if !q.in_flight.contains(&job.id) {
                q.pending.push_back(job);
            }
        }
        if !q.pending.is_empty() {
            cv.notify_all();
        }
    }

    fn has_pending_or_inflight(&self, id: JobId) -> bool {
        let (lock, _) = &*self.shared;
        let q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        q.in_flight.contains(&id) || q.pending.iter().any(|j| j.id == id)
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        {
            let mut q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            q.shutdown = true;
            q.pending.clear();
            cv.notify_all();
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker_loop(shared: Arc<(Mutex<QueueState>, Condvar)>) {
    let (lock, cv) = &*shared;
    loop {
        let job = {
            let mut q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(job) = q.pending.pop_front() {
                    if job.id.generation != q.generation {
                        continue;
                    }
                    q.in_flight.insert(job.id);
                    break job;
                }
                q = cv.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        let t0 = craft::platform::clock::monotonic_ms();
        let opts = RenderOpts {
            scale: job.scale,
            edit: true,
            threads: 0,
            skip: &job.skip_ids,
            offset: job.region.offset(),
            size: Some(job.region.size()),
            editing_text: job.editing_text,
            ..Default::default()
        };
        let rendered = match job.layout {
            Some((master, layout)) => deckcraft_render::render_layout(&job.doc, master, layout, &opts),
            None => deckcraft_render::render_slide(&job.doc, job.slide_index, &opts),
        };
        let color_image = crate::textures::to_color_image(&rendered, job.grayscale);
        let render_ms = craft::platform::clock::monotonic_ms() - t0;
        let wake = {
            let mut q = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            q.in_flight.remove(&job.id);
            if job.id.generation == q.generation && !q.shutdown {
                q.ready.push_back(TileResult { id: job.id, scale: job.scale, region: job.region, image: color_image, render_ms });
                true
            } else {
                false
            }
        };
        if wake {
            job.ctx.request_repaint();
        }
    }
}

struct TileEntry {
    texture: TextureHandle,
    scale: f64,
    region: Region,
    stamp: u64,
    stale: bool,
}

struct OverviewEntry {
    texture: TextureHandle,
    scale: f64,
    region: Region,
    doc_generation: u64,
}

struct DragSprite {
    id: ShapeId,
    texture: TextureHandle,
    base_corners: [Point; 4],
    inv_unit: Affine,
    live_corners: [Point; 4],
}

struct ActiveDrag {
    ids: Arc<[ShapeId]>,
    sprites: Vec<DragSprite>,
}

#[derive(Clone, PartialEq)]
struct SourceIdentity {
    uid: u64,
    slide_index: usize,
    layout: Option<(usize, Option<usize>)>,
    dimensions: (u64, u64),
    grayscale: bool,
}

/// Inputs describing the current canvas frame for [`TiledCanvas::prepare`].
pub(super) struct TiledFrame<'a> {
    pub(super) ctx: &'a Context,
    pub(super) doc: Arc<Presentation>,
    pub(super) uid: u64,
    pub(super) slide_index: usize,
    pub(super) layout: Option<(usize, Option<usize>)>,
    pub(super) slide: Option<Arc<Slide>>,
    pub(super) master: Option<Arc<Master>>,
    pub(super) dimensions: (u64, u64),
    pub(super) extent: Rect,
    pub(super) scale: f64,
    pub(super) visible_doc: DocRect,
    pub(super) editing_text: Option<ShapeId>,
    pub(super) drag_ids: Vec<ShapeId>,
    pub(super) grayscale: bool,
}

/// Cached overview texture information for sharing with the poster minimap.
pub(super) struct OverviewView {
    pub(super) texture_id: egui::TextureId,
    pub(super) area: DocRect,
}

/// Multi-resolution tiled texture pyramid with asynchronous background rendering and a live GPU
/// interactive sprite layer during shape/image transforms.
pub(super) struct TiledCanvas {
    pool: WorkerPool,
    generation: u64,
    identity: Option<SourceIdentity>,
    last_slide: Option<Arc<Slide>>,
    last_master: Option<Arc<Master>>,
    last_editing_text: Option<ShapeId>,
    active_drag: Option<ActiveDrag>,
    tiles: HashMap<TileKey, TileEntry>,
    overview: Option<OverviewEntry>,
    last_edit_ms: f64,
    clock: u64,
    last_scale_bits: u64,
    last_scale_change_ms: f64,
    last_cam_center: Option<(f64, f64)>,
    cam_velocity: (f64, f64),
    pub(super) last_render_ms: f64,
    pub(super) renders: u64,
}

impl Default for TiledCanvas {
    fn default() -> Self {
        Self {
            pool: WorkerPool::new(),
            generation: 1,
            identity: None,
            last_slide: None,
            last_master: None,
            last_editing_text: None,
            active_drag: None,
            tiles: HashMap::new(),
            overview: None,
            last_edit_ms: 0.0,
            clock: 0,
            last_scale_bits: 0,
            last_scale_change_ms: 0.0,
            last_cam_center: None,
            cam_velocity: (0.0, 0.0),
            last_render_ms: 0.0,
            renders: 0,
        }
    }
}

fn tile_texture_options() -> TextureOptions {
    TextureOptions {
        magnification: TextureFilter::Linear,
        minification: TextureFilter::Linear,
        wrap_mode: TextureWrapMode::ClampToEdge,
        mipmap_mode: None,
    }
}

/// Quantize `scale` to quarter-octave steps during active zoom motion to avoid thrashing the tile cache.
fn quantized_lod_scale(scale: f64) -> f64 {
    let steps = (scale.max(0.05).log2() * 4.0).round();
    2.0_f64.powf(steps / 4.0)
}

fn region_doc_rect(region: Region, scale: f64) -> DocRect {
    DocRect::new(
        f64::from(region.x) / scale,
        f64::from(region.y) / scale,
        (f64::from(region.x) + f64::from(region.w)) / scale,
        (f64::from(region.y) + f64::from(region.h)) / scale,
    )
}

fn rects_intersect(a: DocRect, b: DocRect) -> bool {
    a.x1 >= b.x0 && a.y1 >= b.y0 && a.x0 <= b.x1 && a.y0 <= b.y1
}

fn union_opt(a: Option<DocRect>, b: Option<DocRect>) -> Option<DocRect> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.union(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn shape_dirty_box(doc: &Presentation, slide: &Slide, id: ShapeId) -> Option<DocRect> {
    let rctx = Ctx::for_slide(doc, slide)?;
    let s = slide.shape(id)?;
    let x = resolve::xfrm(&rctx, s);
    if !x.is_finite() {
        return None;
    }
    let b = x.bounds().inflate(96.0, 96.0);
    Some(DocRect::new(b.x0, b.y0, b.x1, b.y1))
}

/// Compute the slide-space dirty bounding box between two versions of the same slide.
/// Returns `Ok(None)` if identical, `Ok(Some(rect))` if localized to specific shapes, or `Err(())`
/// if slide-wide properties (background, layout, color map, master visibility) changed.
fn diff_slide_dirty_rect(doc: &Presentation, old: &Slide, new: &Slide) -> Result<Option<DocRect>, ()> {
    if old.layout != new.layout
        || old.background != new.background
        || old.color_map != new.color_map
        || old.show_master_shapes != new.show_master_shapes
    {
        return Err(());
    }
    let Some(rctx) = Ctx::for_slide(doc, new) else {
        return Err(());
    };
    let mut dirty: Option<DocRect> = None;
    let mut add_shape = |s: &deckcraft_model::Shape| {
        let x = resolve::xfrm(&rctx, s);
        if !x.is_finite() {
            return;
        }
        let b = x.bounds().inflate(96.0, 96.0);
        let r = DocRect::new(b.x0, b.y0, b.x1, b.y1);
        dirty = Some(dirty.map_or(r, |acc| acc.union(r)));
    };
    let old_by_id: HashMap<ShapeId, (usize, &deckcraft_model::Shape)> = old.shapes.iter().enumerate().map(|(i, s)| (s.id, (i, s))).collect();
    let new_by_id: HashMap<ShapeId, (usize, &deckcraft_model::Shape)> = new.shapes.iter().enumerate().map(|(i, s)| (s.id, (i, s))).collect();
    for (i, s) in new.shapes.iter().enumerate() {
        match old_by_id.get(&s.id) {
            Some(&(oi, os)) if oi == i && *os == *s => {}
            Some(&(_, os)) => {
                add_shape(os);
                add_shape(s);
            }
            None => add_shape(s),
        }
    }
    for s in &old.shapes {
        if !new_by_id.contains_key(&s.id) {
            add_shape(s);
        }
    }
    Ok(dirty)
}

fn build_drag_sprites(frame: &TiledFrame<'_>, drag_ids: &[ShapeId], scale: f64) -> Option<Vec<DragSprite>> {
    if frame.layout.is_some() || drag_ids.is_empty() || drag_ids.len() > MAX_DRAG_SPRITES {
        return None;
    }
    let slide = frame.slide.as_deref()?;
    let rctx = Ctx::for_slide(&frame.doc, slide)?;
    let mut sprites = Vec::with_capacity(drag_ids.len());
    for &id in drag_ids {
        // Restrict the GPU sprite layer to top-level shapes (including whole groups) so xfrm is directly in slide space.
        let shape = slide.shapes.iter().find(|s| s.id == id)?;
        let x = resolve::xfrm(&rctx, shape);
        if !x.is_finite() || x.w.abs() <= 1e-3 || x.h.abs() <= 1e-3 {
            return None;
        }
        let unit = x.affine() * Affine::scale_non_uniform(x.w, x.h);
        if !unit.determinant().is_finite() || unit.determinant().abs() <= 1e-6 {
            return None;
        }
        let b = x.bounds().inflate(8.0, 8.0);
        if !b.width().is_finite() || !b.height().is_finite() || b.width() <= 0.0 || b.height() <= 0.0 {
            return None;
        }
        let sprite_scale = (DRAG_SPRITE_MAX_SIDE / b.width().max(b.height()).max(1.0)).min(scale).max(0.25);
        let img = deckcraft_render::render_shape(&frame.doc, slide, id, sprite_scale)?;
        let color = crate::textures::to_color_image(&img, frame.grayscale);
        let x0 = b.x0;
        let y0 = b.y0;
        let x1 = b.x0 + f64::from(img.width) / sprite_scale;
        let y1 = b.y0 + f64::from(img.height) / sprite_scale;
        let corners = [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];
        let texture = frame.ctx.load_texture(format!("slide-drag-{}", id.0), color, tile_texture_options());
        sprites.push(DragSprite { id, texture, base_corners: corners, inv_unit: unit.inverse(), live_corners: corners });
    }
    Some(sprites)
}

fn update_drag_sprites(active: &mut ActiveDrag, doc: &Presentation, slide: &Slide) -> bool {
    let Some(rctx) = Ctx::for_slide(doc, slide) else { return false };
    for sprite in &mut active.sprites {
        let Some(shape) = slide.shapes.iter().find(|s| s.id == sprite.id) else { return false };
        let x = resolve::xfrm(&rctx, shape);
        if !x.is_finite() {
            return false;
        }
        let unit = x.affine() * Affine::scale_non_uniform(x.w, x.h);
        let delta = unit * sprite.inv_unit;
        for (dst, src) in sprite.live_corners.iter_mut().zip(sprite.base_corners.iter()) {
            let p = delta * *src;
            if !p.x.is_finite() || !p.y.is_finite() {
                return false;
            }
            *dst = p;
        }
    }
    true
}

fn drag_sprites_bounds(sprites: &[DragSprite]) -> Option<DocRect> {
    let mut rect: Option<DocRect> = None;
    for sprite in sprites {
        for p in sprite.live_corners {
            let r = DocRect::new(p.x, p.y, p.x, p.y);
            rect = Some(rect.map_or(r, |acc| acc.union(r)));
        }
    }
    rect.map(|r| r.inflate(96.0, 96.0))
}

impl TiledCanvas {
    /// Returns the currently cached overview texture if available, for zero-cost minimap rendering.
    pub(super) fn overview_view(&self) -> Option<OverviewView> {
        let ov = self.overview.as_ref()?;
        Some(OverviewView { texture_id: ov.texture.id(), area: region_doc_rect(ov.region, ov.scale) })
    }

    fn current_skip_ids(&self) -> Arc<[ShapeId]> {
        self.active_drag.as_ref().map_or_else(|| Arc::from([]), |d| Arc::clone(&d.ids))
    }

    /// Synchronize cache invalidation, live interactive drag sprites, completed background tiles,
    /// and enqueue missing visible + velocity-lookahead tiles for the current frame.
    pub(super) fn prepare(&mut self, frame: TiledFrame<'_>) {
        let now_ms = craft::platform::clock::monotonic_ms();
        let target_scale = self.resolve_target_scale(&frame, now_ms);
        let target_bits = target_scale.to_bits();
        let cam_center = self.update_camera_motion(frame.visible_doc, target_scale);

        let sync_dirty = self.sync_document_state(&frame, target_scale, now_ms);
        if let Some(dirty) = sync_dirty {
            self.refresh_visible_stale_sync(&frame, target_scale, dirty);
        }

        // Only render the compact overview synchronously when most of the slide is already visible.
        // When zoomed into a region, stream only on-screen tiles first so off-screen media is not decoded eagerly.
        self.ensure_overview(&frame);

        // Drain completed background renders (capped per frame to keep UI frame pacing smooth).
        let (ready, more_ready) = self.pool.drain_ready(self.generation, MAX_UPLOADS_PER_FRAME);
        for res in ready {
            self.last_render_ms = res.render_ms;
            self.renders += 1;
            match res.id.kind {
                JobKind::Overview => {
                    let texture = frame.ctx.load_texture("slide-overview", res.image, tile_texture_options());
                    self.overview = Some(OverviewEntry { texture, scale: res.scale, region: res.region, doc_generation: self.generation });
                }
                JobKind::Tile(key) if key.scale_bits == target_bits => {
                    self.clock = self.clock.wrapping_add(1);
                    let stamp = self.clock;
                    let name = format!("slide-tile-{}-{}-{}", key.scale_bits, key.tx, key.ty);
                    let texture = frame.ctx.load_texture(name, res.image, tile_texture_options());
                    self.tiles.insert(key, TileEntry { texture, scale: res.scale, region: res.region, stamp, stale: false });
                }
                JobKind::Tile(_) => {}
            }
        }
        if more_ready {
            frame.ctx.request_repaint();
        }
        self.evict_lru(target_bits, cam_center);

        // Plan strictly visible tiles first, then camera-velocity lookahead, then debounced async overview.
        let jobs = self.plan_jobs(&frame, target_scale, now_ms);
        self.pool.replace_pending(self.generation, jobs);
    }

    fn resolve_target_scale(&mut self, frame: &TiledFrame<'_>, now_ms: f64) -> f64 {
        let scale_bits = frame.scale.to_bits();
        if self.last_scale_bits != scale_bits {
            self.last_scale_bits = scale_bits;
            self.last_scale_change_ms = now_ms;
        }
        let settled = (now_ms - self.last_scale_change_ms) >= ZOOM_SETTLE_MS;
        if !settled {
            frame.ctx.request_repaint_after(std::time::Duration::from_millis(ZOOM_SETTLE_MS as u64 + 5));
        }
        if settled { frame.scale } else { quantized_lod_scale(frame.scale) }
    }

    /// Reconcile slide/master/text-edit/drag changes against cached tiles.
    /// Returns an optional localized dirty rect eligible for instant same-frame tile refresh.
    fn sync_document_state(&mut self, frame: &TiledFrame<'_>, target_scale: f64, now_ms: f64) -> Option<DocRect> {
        let identity = SourceIdentity {
            uid: frame.uid,
            slide_index: frame.slide_index,
            layout: frame.layout,
            dimensions: frame.dimensions,
            grayscale: frame.grayscale,
        };
        if self.identity.as_ref() != Some(&identity) {
            self.reset_for_new_source(identity, frame);
            return None;
        }
        let same_master = match (&self.last_master, &frame.master) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_master {
            self.active_drag = None;
            self.mark_all_stale(frame, now_ms);
            return None;
        }

        // Handle live GPU interactive drag sprite lifecycle (Move / Resize / Rotate / Duplicate).
        if let Some(drag_dirty) = self.sync_active_drag(frame, target_scale, now_ms) {
            return drag_dirty;
        }

        // Detect entering/exiting text editing locally without wiping the whole tile cache.
        let mut extra_dirty: Option<DocRect> = None;
        if self.last_editing_text != frame.editing_text {
            if let Some(slide) = frame.slide.as_deref() {
                for id in [self.last_editing_text, frame.editing_text].into_iter().flatten() {
                    extra_dirty = union_opt(extra_dirty, shape_dirty_box(&frame.doc, slide, id));
                }
            }
            self.last_editing_text = frame.editing_text;
        }

        let same_slide = match (&self.last_slide, &frame.slide) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same_slide && extra_dirty.is_none() {
            return None;
        }

        let slide_dirty = if same_slide {
            Ok(None)
        } else if let (Some(old), Some(new)) = (self.last_slide.as_deref(), frame.slide.as_deref()) {
            diff_slide_dirty_rect(&frame.doc, old, new)
        } else {
            Err(())
        };

        if let Ok(dirty_opt) = slide_dirty {
            let dirty = union_opt(dirty_opt, extra_dirty);
            let page_area = (frame.doc.slide_size.width * frame.doc.slide_size.height).max(1.0);
            match dirty {
                None => {
                    self.last_slide = frame.slide.clone();
                    return None;
                }
                Some(rect) if rect.width() * rect.height() < page_area * 0.6 => {
                    self.mark_dirty_stale(rect, frame.slide.clone(), now_ms);
                    return Some(rect);
                }
                Some(_) => {}
            }
        }
        self.mark_all_stale(frame, now_ms);
        None
    }

    /// Returns `Some(opt_dirty)` if the interactive drag layer handled this frame's slide update
    /// (so normal slide-diff invalidation should be skipped), or `None` to fall through normally.
    fn sync_active_drag(&mut self, frame: &TiledFrame<'_>, target_scale: f64, now_ms: f64) -> Option<Option<DocRect>> {
        // Case 1: Already in an active drag with matching shape IDs -> update GPU sprite quads in O(1)!
        if let Some(active) = self.active_drag.as_mut()
            && !frame.drag_ids.is_empty()
            && active.ids.as_ref() == frame.drag_ids.as_slice()
        {
            if let Some(slide) = frame.slide.as_deref()
                && update_drag_sprites(active, &frame.doc, slide)
            {
                self.last_slide = frame.slide.clone();
                self.last_editing_text = frame.editing_text;
                return Some(None);
            }
            // Shape vanished or became degenerate mid-drag: exit sprite layer cleanly.
            self.active_drag = None;
            return None;
        }

        // Case 2: Drag just ended (mouse up) -> bake final landing position into crisp tiles atomically!
        if let Some(ended) = self.active_drag.take() {
            let mut dirty = drag_sprites_bounds(&ended.sprites);
            if let (Some(old), Some(new)) = (self.last_slide.as_deref(), frame.slide.as_deref())
                && let Ok(extra) = diff_slide_dirty_rect(&frame.doc, old, new)
            {
                dirty = union_opt(dirty, extra);
            }
            self.last_editing_text = frame.editing_text;
            if let Some(rect) = dirty {
                self.mark_dirty_stale(rect, frame.slide.clone(), now_ms);
                return Some(Some(rect));
            }
            self.mark_all_stale(frame, now_ms);
            return Some(None);
        }

        // Case 3: Drag just started -> capture dragged shape sprites ONCE and erase old footprint ONCE!
        if !frame.drag_ids.is_empty()
            && let Some(sprites) = build_drag_sprites(frame, &frame.drag_ids, target_scale)
        {
            let mut dirty = drag_sprites_bounds(&sprites);
            if let Some(old_slide) = self.last_slide.as_deref() {
                for &id in &frame.drag_ids {
                    dirty = union_opt(dirty, shape_dirty_box(&frame.doc, old_slide, id));
                }
            }
            let ids: Arc<[ShapeId]> = Arc::from(frame.drag_ids.as_slice());
            self.active_drag = Some(ActiveDrag { ids, sprites });
            self.last_editing_text = frame.editing_text;
            if let Some(rect) = dirty {
                self.mark_dirty_stale(rect, frame.slide.clone(), now_ms);
                return Some(Some(rect));
            }
            self.last_slide = frame.slide.clone();
            return Some(None);
        }

        None
    }

    fn reset_for_new_source(&mut self, identity: SourceIdentity, frame: &TiledFrame<'_>) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.identity = Some(identity);
        self.last_slide = frame.slide.clone();
        self.last_master = frame.master.clone();
        self.last_editing_text = frame.editing_text;
        self.active_drag = None;
        self.tiles.clear();
        self.overview = None;
        self.last_cam_center = None;
        self.cam_velocity = (0.0, 0.0);
        self.pool.set_generation(self.generation);
    }

    fn mark_all_stale(&mut self, frame: &TiledFrame<'_>, now_ms: f64) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.last_slide = frame.slide.clone();
        self.last_master = frame.master.clone();
        self.last_editing_text = frame.editing_text;
        self.last_edit_ms = now_ms;
        // Stale-while-revalidate: keep existing crisp tiles on screen until replacements arrive.
        for entry in self.tiles.values_mut() {
            entry.stale = true;
        }
        self.pool.set_generation(self.generation);
    }

    fn mark_dirty_stale(&mut self, dirty: DocRect, slide: Option<Arc<Slide>>, now_ms: f64) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.last_slide = slide;
        self.last_edit_ms = now_ms;
        // Stale-while-revalidate: never delete tiles and expose the blurry overview!
        for entry in self.tiles.values_mut() {
            if rects_intersect(region_doc_rect(entry.region, entry.scale), dirty) {
                entry.stale = true;
            }
        }
        self.pool.set_generation(self.generation);
    }

    /// Synchronously render up to [`MAX_SYNC_DIRTY_TILES`] visible stale tiles intersecting `dirty`
    /// so text typing and drag start/end handoffs appear crisply in the very same frame (~4–12 ms).
    fn refresh_visible_stale_sync(&mut self, frame: &TiledFrame<'_>, target_scale: f64, dirty: DocRect) {
        let target_bits = target_scale.to_bits();
        let bounds = extent_to_region(frame.extent, target_scale);
        let vis = visible_tile_bounds(frame.visible_doc, target_scale, bounds);
        let mut to_render: Vec<(TileKey, Region)> = Vec::new();
        for ty in vis.1..=vis.3 {
            for tx in vis.0..=vis.2 {
                let Some(region) = tile_region(tx, ty, bounds) else { continue };
                if !rects_intersect(region_doc_rect(region, target_scale), dirty) {
                    continue;
                }
                let key = TileKey { scale_bits: target_bits, tx, ty };
                let needs = self.tiles.get(&key).is_none_or(|e| e.stale);
                if needs {
                    to_render.push((key, region));
                    if to_render.len() > MAX_SYNC_DIRTY_TILES {
                        return;
                    }
                }
            }
        }
        if to_render.is_empty() {
            return;
        }
        let skip_ids = self.current_skip_ids();
        for (key, region) in to_render {
            let t0 = craft::platform::clock::monotonic_ms();
            let opts = RenderOpts {
                scale: target_scale,
                edit: true,
                threads: 0,
                skip: &skip_ids,
                offset: region.offset(),
                size: Some(region.size()),
                editing_text: frame.editing_text,
                ..Default::default()
            };
            let rendered = match frame.layout {
                Some((master, layout)) => deckcraft_render::render_layout(&frame.doc, master, layout, &opts),
                None => deckcraft_render::render_slide(&frame.doc, frame.slide_index, &opts),
            };
            let color = crate::textures::to_color_image(&rendered, frame.grayscale);
            self.last_render_ms = craft::platform::clock::monotonic_ms() - t0;
            self.renders += 1;
            self.clock = self.clock.wrapping_add(1);
            let stamp = self.clock;
            let name = format!("slide-tile-{}-{}-{}", key.scale_bits, key.tx, key.ty);
            let texture = frame.ctx.load_texture(name, color, tile_texture_options());
            self.tiles.insert(key, TileEntry { texture, scale: target_scale, region, stamp, stale: false });
        }
    }

    fn update_camera_motion(&mut self, visible_doc: DocRect, target_scale: f64) -> (f64, f64) {
        let cx = (visible_doc.x0 + visible_doc.x1) * 0.5;
        let cy = (visible_doc.y0 + visible_doc.y1) * 0.5;
        if let Some((px, py)) = self.last_cam_center {
            let tile_doc = f64::from(TILE_PX) / target_scale.max(1e-4);
            let dvx = (cx - px) / tile_doc;
            let dvy = (cy - py) / tile_doc;
            self.cam_velocity = (self.cam_velocity.0 * 0.5 + dvx * 0.5, self.cam_velocity.1 * 0.5 + dvy * 0.5);
        }
        self.last_cam_center = Some((cx, cy));
        (cx, cy)
    }

    fn ensure_overview(&mut self, frame: &TiledFrame<'_>) {
        if self.overview.is_some() || visible_coverage(frame.visible_doc, frame.extent) < SYNC_OVERVIEW_COVERAGE {
            return;
        }
        let (ov_scale, region) = overview_region(frame.extent, frame.doc.slide_size);
        let t0 = craft::platform::clock::monotonic_ms();
        let threads = std::thread::available_parallelism().map(|n| n.get().min(8) as u16).unwrap_or(2);
        let skip_ids = self.current_skip_ids();
        let opts = RenderOpts {
            scale: ov_scale,
            edit: true,
            threads,
            skip: &skip_ids,
            offset: region.offset(),
            size: Some(region.size()),
            editing_text: frame.editing_text,
            ..Default::default()
        };
        let img = match frame.layout {
            Some((master, layout)) => deckcraft_render::render_layout(&frame.doc, master, layout, &opts),
            None => deckcraft_render::render_slide(&frame.doc, frame.slide_index, &opts),
        };
        let color = crate::textures::to_color_image(&img, frame.grayscale);
        self.last_render_ms = craft::platform::clock::monotonic_ms() - t0;
        self.renders += 1;
        let texture = frame.ctx.load_texture("slide-overview", color, tile_texture_options());
        self.overview = Some(OverviewEntry { texture, scale: ov_scale, region, doc_generation: self.generation });
    }

    fn plan_jobs(&mut self, frame: &TiledFrame<'_>, target_scale: f64, now_ms: f64) -> Vec<TileJob> {
        let target_bits = target_scale.to_bits();
        let bounds = extent_to_region(frame.extent, target_scale);
        let vis = visible_tile_bounds(frame.visible_doc, target_scale, bounds);
        let center_x = ((frame.visible_doc.x0 + frame.visible_doc.x1) * 0.5 * target_scale) / f64::from(TILE_PX);
        let center_y = ((frame.visible_doc.y0 + frame.visible_doc.y1) * 0.5 * target_scale) / f64::from(TILE_PX);
        let vel = self.cam_velocity;
        let (min_tx, min_ty, max_tx, max_ty) = prefetch_bounds(vis, bounds, vel);
        let skip_ids = self.current_skip_ids();

        let mut wanted: Vec<(i32, f64, TileKey, Region)> = Vec::new();
        for ty in min_ty..=max_ty {
            for tx in min_tx..=max_tx {
                let key = TileKey { scale_bits: target_bits, tx, ty };
                if let Some(entry) = self.tiles.get_mut(&key) {
                    self.clock = self.clock.wrapping_add(1);
                    entry.stamp = self.clock;
                    if !entry.stale {
                        continue;
                    }
                }
                let Some(region) = tile_region(tx, ty, bounds) else { continue };
                let dx = f64::from(tx) + 0.5 - center_x;
                let dy = f64::from(ty) + 0.5 - center_y;
                let Some(priority) = tile_priority(tx, ty, vis, dx, dy, vel) else { continue };
                wanted.push((priority, dx * dx + dy * dy, key, region));
            }
        }

        wanted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

        let mut jobs: Vec<TileJob> = Vec::with_capacity(wanted.len() + 1);
        for (_, _, key, region) in wanted {
            let id = JobId { generation: self.generation, kind: JobKind::Tile(key) };
            jobs.push(TileJob {
                id,
                doc: Arc::clone(&frame.doc),
                slide_index: frame.slide_index,
                layout: frame.layout,
                scale: target_scale,
                region,
                skip_ids: Arc::clone(&skip_ids),
                editing_text: frame.editing_text,
                grayscale: frame.grayscale,
                ctx: frame.ctx.clone(),
            });
        }

        // Stream the compact 768px overview asynchronously at lowest priority (after visible tiles),
        // debounced while editing or dragging so typing/dragging never spawns wasted overview renders.
        let overview_missing = self.overview.is_none();
        let overview_stale = self.overview.as_ref().is_some_and(|ov| ov.doc_generation != self.generation);
        let edit_settled = self.active_drag.is_none() && (now_ms - self.last_edit_ms) >= OVERVIEW_DEBOUNCE_MS;
        if overview_stale && !edit_settled && self.active_drag.is_none() {
            frame.ctx.request_repaint_after(std::time::Duration::from_millis(OVERVIEW_DEBOUNCE_MS as u64 + 10));
        }
        if overview_missing || (overview_stale && edit_settled) {
            let id = JobId { generation: self.generation, kind: JobKind::Overview };
            if !self.pool.has_pending_or_inflight(id) {
                let (ov_scale, ov_region) = overview_region(frame.extent, frame.doc.slide_size);
                jobs.push(TileJob {
                    id,
                    doc: Arc::clone(&frame.doc),
                    slide_index: frame.slide_index,
                    layout: frame.layout,
                    scale: ov_scale,
                    region: ov_region,
                    skip_ids: Arc::from([]),
                    editing_text: frame.editing_text,
                    grayscale: frame.grayscale,
                    ctx: frame.ctx.clone(),
                });
            }
        }
        jobs
    }

    fn evict_lru(&mut self, active_scale_bits: u64, cam_center: (f64, f64)) {
        if self.tiles.len() <= MAX_CACHED_TILES {
            return;
        }
        let excess = self.tiles.len() - MAX_CACHED_TILES;
        let mut candidates: Vec<(bool, f64, u64, TileKey)> = self
            .tiles
            .iter()
            .map(|(&k, e)| {
                let area = region_doc_rect(e.region, e.scale);
                let dx = (area.x0 + area.x1) * 0.5 - cam_center.0;
                let dy = (area.y0 + area.y1) * 0.5 - cam_center.1;
                (k.scale_bits == active_scale_bits, dx * dx + dy * dy, e.stamp, k)
            })
            .collect();
        // Evict non-active LOD tiles first, then tiles farthest from the camera, then oldest stamps.
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
        for (_, _, _, key) in candidates.into_iter().take(excess) {
            self.tiles.remove(&key);
        }
    }

    /// Paint the overview base texture, cached fallback LOD tiles, crisp target tiles (including
    /// stale-while-revalidate tiles so edits never flash blurry), and any live GPU drag sprites.
    pub(super) fn paint(&self, draw: &Draw<'_>, view: CanvasView, ppp: f32, current_scale: f64) {
        let full_uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let vis = view.visible();
        if let Some(ov) = &self.overview {
            let area = region_doc_rect(ov.region, ov.scale);
            draw.texture_quad(view.quad(area), ov.texture.id(), full_uv);
        }

        // Partition cached visible tiles into fallback LODs (drawn coarsest-to-finest) and exact match.
        let mut fallback: Vec<&TileEntry> = Vec::new();
        let mut exact: Vec<&TileEntry> = Vec::new();
        for entry in self.tiles.values() {
            let area = region_doc_rect(entry.region, entry.scale);
            if !rects_intersect(area, vis) {
                continue;
            }
            if (entry.scale - current_scale).abs() <= current_scale * 1e-4 {
                exact.push(entry);
            } else {
                fallback.push(entry);
            }
        }
        fallback.sort_by(|a, b| a.scale.total_cmp(&b.scale));
        for entry in fallback {
            let area = region_doc_rect(entry.region, entry.scale);
            draw.texture_quad(view.quad(area), entry.texture.id(), full_uv);
        }
        for entry in exact {
            let area = region_doc_rect(entry.region, entry.scale);
            let quad = snapped_tile_quad(view, area, ppp);
            draw.texture_quad(quad, entry.texture.id(), full_uv);
        }

        // Composite actively dragged/resized/rotated shapes on the live GPU sprite layer at 120 FPS.
        if let Some(active) = &self.active_drag {
            for sprite in &active.sprites {
                let quad = sprite.live_corners.map(|p| view.to_screen(p));
                draw.texture_quad(quad, sprite.texture.id(), full_uv);
            }
        }
    }
}

fn snapped_tile_quad(view: CanvasView, area: DocRect, ppp: f32) -> [egui::Pos2; 4] {
    let corners = view.quad(area);
    if view.layer_transform().is_some() {
        let rect = crate::textures::device_pixel_rect(egui::Rect::from_points(&corners), ppp);
        [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()]
    } else {
        corners
    }
}

fn overview_region(extent: Rect, slide_size: deckcraft_geom::Size) -> (f64, Region) {
    let w = extent.width().max(slide_size.width).max(1.0);
    let h = extent.height().max(slide_size.height).max(1.0);
    let scale = (f64::from(OVERVIEW_MAX_SIDE) / w.max(h)).clamp(0.05, 1.5);
    (scale, extent_to_region(extent, scale))
}

fn extent_to_region(extent: Rect, scale: f64) -> Region {
    let lim = i32::MAX as f64 / 4.0;
    let x0 = (extent.x0 * scale).floor().clamp(-lim, lim) as i32;
    let y0 = (extent.y0 * scale).floor().clamp(-lim, lim) as i32;
    let x1 = (extent.x1 * scale).ceil().clamp(-lim, lim) as i32;
    let y1 = (extent.y1 * scale).ceil().clamp(-lim, lim) as i32;
    Region { x: x0, y: y0, w: (x1 - x0).max(1) as u32, h: (y1 - y0).max(1) as u32 }
}

fn visible_tile_bounds(vis_doc: DocRect, scale: f64, bounds: Region) -> (i32, i32, i32, i32) {
    let lim = i32::MAX as f64 / 4.0;
    let vx0 = (vis_doc.x0 * scale).floor().clamp(-lim, lim) as i32;
    let vy0 = (vis_doc.y0 * scale).floor().clamp(-lim, lim) as i32;
    let vx1 = (vis_doc.x1 * scale).ceil().clamp(-lim, lim) as i32;
    let vy1 = (vis_doc.y1 * scale).ceil().clamp(-lim, lim) as i32;
    let min_x = bounds.x;
    let min_y = bounds.y;
    let max_x = bounds.x.saturating_add(bounds.w as i32).saturating_sub(1);
    let max_y = bounds.y.saturating_add(bounds.h as i32).saturating_sub(1);
    (
        vx0.clamp(min_x, max_x).div_euclid(TILE_PX),
        vy0.clamp(min_y, max_y).div_euclid(TILE_PX),
        vx1.clamp(min_x, max_x).div_euclid(TILE_PX),
        vy1.clamp(min_y, max_y).div_euclid(TILE_PX),
    )
}

fn visible_coverage(visible_doc: DocRect, extent: Rect) -> f64 {
    let ix0 = visible_doc.x0.max(extent.x0);
    let iy0 = visible_doc.y0.max(extent.y0);
    let ix1 = visible_doc.x1.min(extent.x1);
    let iy1 = visible_doc.y1.min(extent.y1);
    let inter = (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0);
    let total = (extent.width() * extent.height()).max(1.0);
    (inter / total).clamp(0.0, 1.0)
}

fn prefetch_bounds(vis: (i32, i32, i32, i32), bounds: Region, vel: (f64, f64)) -> (i32, i32, i32, i32) {
    let grid_min_x = bounds.x.div_euclid(TILE_PX);
    let grid_max_x = (bounds.x + bounds.w as i32 - 1).div_euclid(TILE_PX);
    let grid_min_y = bounds.y.div_euclid(TILE_PX);
    let grid_max_y = (bounds.y + bounds.h as i32 - 1).div_euclid(TILE_PX);
    let speed = vel.0.hypot(vel.1);
    let (pad_l, pad_r, pad_t, pad_b) = if speed > PAN_VELOCITY_EPS {
        (
            if vel.0 < -PAN_VELOCITY_EPS { 2 } else { 0 },
            if vel.0 > PAN_VELOCITY_EPS { 2 } else { 0 },
            if vel.1 < -PAN_VELOCITY_EPS { 2 } else { 0 },
            if vel.1 > PAN_VELOCITY_EPS { 2 } else { 0 },
        )
    } else {
        (1, 1, 1, 1)
    };
    ((vis.0 - pad_l).max(grid_min_x), (vis.1 - pad_t).max(grid_min_y), (vis.2 + pad_r).min(grid_max_x), (vis.3 + pad_b).min(grid_max_y))
}

fn tile_priority(tx: i32, ty: i32, vis: (i32, i32, i32, i32), dx: f64, dy: f64, vel: (f64, f64)) -> Option<i32> {
    if tx >= vis.0 && tx <= vis.2 && ty >= vis.1 && ty <= vis.3 {
        return Some(0);
    }
    let speed = vel.0.hypot(vel.1);
    if speed > PAN_VELOCITY_EPS {
        let dist = dx.hypot(dy).max(1e-4);
        let align = (dx * vel.0 + dy * vel.1) / (dist * speed);
        (align >= 0.25).then_some(1)
    } else {
        Some(2)
    }
}

fn tile_region(tx: i32, ty: i32, bounds: Region) -> Option<Region> {
    let x0 = tx.saturating_mul(TILE_PX).max(bounds.x);
    let y0 = ty.saturating_mul(TILE_PX).max(bounds.y);
    let x1 = (tx.saturating_add(1).saturating_mul(TILE_PX)).min(bounds.x.saturating_add(bounds.w as i32));
    let y1 = (ty.saturating_add(1).saturating_mul(TILE_PX)).min(bounds.y.saturating_add(bounds.h as i32));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Region { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_model::{Shape, ShapeId, Xfrm};

    #[test]
    fn quantized_lod_scale_snaps_to_quarter_octave_steps() {
        assert!((quantized_lod_scale(1.0) - 1.0).abs() < 1e-9);
        assert!((quantized_lod_scale(2.0) - 2.0).abs() < 1e-9);
        // Slightly differing scales within the same quarter-octave snap identically.
        assert!((quantized_lod_scale(1.18) - quantized_lod_scale(1.20)).abs() < 1e-9);
        assert!(quantized_lod_scale(0.001) >= 0.05);
    }

    #[test]
    fn diff_slide_dirty_rect_isolates_moved_shape_and_detects_slide_wide_changes() {
        let mut doc = Presentation::default();
        let sh = Shape { id: ShapeId(901), xfrm: Some(Xfrm::new(100.0, 100.0, 80.0, 60.0)), ..Default::default() };
        let mut s_old = (*doc.slides[0]).clone();
        s_old.shapes = vec![sh];
        doc.slides[0] = Arc::new(s_old.clone());

        assert_eq!(diff_slide_dirty_rect(&doc, &s_old, &s_old), Ok(None));

        let mut s_moved = s_old.clone();
        s_moved.shapes[0].xfrm = Some(Xfrm::new(400.0, 220.0, 80.0, 60.0));
        let dirty = diff_slide_dirty_rect(&doc, &s_old, &s_moved).expect("localized diff").expect("non-empty dirty box");
        assert!(dirty.x0 <= 100.0 && dirty.x1 >= 480.0);
        assert!(dirty.y0 <= 100.0 && dirty.y1 >= 280.0);

        let mut s_wide = s_old.clone();
        s_wide.show_master_shapes = !s_old.show_master_shapes;
        assert_eq!(diff_slide_dirty_rect(&doc, &s_old, &s_wide), Err(()));
    }

    #[test]
    fn prefetch_bounds_and_priority_follow_pan_velocity() {
        let bounds = Region { x: 0, y: 0, w: 4096, h: 4096 };
        let vis = (2, 2, 3, 3);
        let vel = (400.0, 0.0);
        let pref = prefetch_bounds(vis, bounds, vel);
        // Fast rightward pan expands only on the right side, not backward.
        assert_eq!(pref.0, vis.0);
        assert!(pref.2 > vis.2);

        assert_eq!(tile_priority(2, 2, vis, 0.0, 0.0, vel), Some(0));
        assert_eq!(tile_priority(4, 2, vis, 1.5, 0.0, vel), Some(1));
        assert_eq!(tile_priority(1, 2, vis, -1.5, 0.0, vel), None);
    }
}
