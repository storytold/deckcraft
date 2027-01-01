use super::{BackKey, Color32, Layer, Mesh, Presentation, Rect, RenderOpts, ShapeId, ShowState, StepStamp, Timeline, TriggerPlay, pos2, state_for};

pub(crate) fn render_threads() -> u16 {
    if cfg!(target_arch = "wasm32") { 0 } else { std::thread::available_parallelism().map(|n| n.get().min(8) as u16).unwrap_or(0) }
}

/// Fit the slide into `room` for the Record view's canvas, keeping its aspect ratio.
pub(super) fn fit(room: Rect, doc: &Presentation) -> Rect {
    let aspect = super::zoom::slide_aspect(doc);
    let (w, h) =
        if room.width() / room.height().max(1.0) > aspect { (room.height() * aspect, room.height()) } else { (room.width(), room.width() / aspect) };
    Rect::from_center_size(room.center(), egui::vec2(w, h))
}

pub(super) fn render_backdrop(doc: &Presentation, key: BackKey, threads: u16) -> deckcraft_render::Image {
    let opts = RenderOpts { scale: key.size.0 as f64 / doc.slide_size.width.max(1.0), size: Some(key.size), threads, ..Default::default() };
    deckcraft_render::render_slide_part(doc, key.slide, deckcraft_render::SlidePart::Backdrop, &opts)
}

/// `top` laid over `back` (both premultiplied RGBA of the same size; `top` alone otherwise).
fn over(back: &deckcraft_render::Image, top: &deckcraft_render::Image) -> egui::ColorImage {
    if back.width != top.width || back.height != top.height || back.pixels.len() != top.pixels.len() {
        return crate::textures::to_color_image(top, false);
    }
    let px = back
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(top.pixels.as_chunks::<4>().0)
        .map(|(b, t)| {
            let k = 255 - t[3] as u32;
            let mix = |i: usize| (t[i] as u32 + (b[i] as u32 * k + 127) / 255).min(255) as u8;
            Color32::from_rgba_premultiplied(mix(0), mix(1), mix(2), mix(3))
        })
        .collect();
    egui::ColorImage::new([top.width as usize, top.height as usize], px)
}

#[allow(clippy::too_many_arguments)]
/// Slide `idx` at `step`, `t` seconds into it, `size` pixels, with `hidden` media hidden. With a
/// `backdrop` (of this slide, at this size), only the slide's shapes are rendered, over it.
pub(super) fn render_frame(
    doc: &Presentation,
    idx: usize,
    tl: Timeline,
    step: usize,
    t: f64,
    size: (u32, u32),
    hidden: Vec<ShapeId>,
    times: &[(ShapeId, f64)],
    threads: u16,
    plays: &[TriggerPlay],
    stamps: &[StepStamp],
    ink_until_ms: Option<u32>,
    skip_picture_fill: &[ShapeId],
    skip: &[ShapeId],
    backdrop: Option<&deckcraft_render::Image>,
) -> egui::ColorImage {
    let f = move |id: ShapeId| {
        let mut st = state_for(&tl, id, step, t, plays, stamps);
        if hidden.contains(&id) {
            st.visible = false;
        }
        st
    };
    let opts = RenderOpts {
        scale: size.0 as f64 / doc.slide_size.width.max(1.0),
        size: Some(size),
        state: Some(&f),
        gif_times: times,
        threads,
        ink_until_ms,
        skip_picture_fill,
        skip,
        ..Default::default()
    };
    match backdrop {
        Some(back) => over(back, &deckcraft_render::render_slide_part(doc, idx, deckcraft_render::SlidePart::Content, &opts)),
        None => crate::textures::to_color_image(&deckcraft_render::render_slide(doc, idx, &opts), false),
    }
}

/// Render only the slide's own shapes except `skip`, over transparency: what is stacked above a
/// playing video, to be drawn over the video frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_overlay(
    doc: &Presentation,
    idx: usize,
    tl: Timeline,
    step: usize,
    t: f64,
    size: (u32, u32),
    hidden: Vec<ShapeId>,
    skip: &[ShapeId],
    times: &[(ShapeId, f64)],
    threads: u16,
    plays: &[TriggerPlay],
    stamps: &[StepStamp],
    ink_until_ms: Option<u32>,
) -> egui::ColorImage {
    let f = move |id: ShapeId| {
        let mut st = state_for(&tl, id, step, t, plays, stamps);
        if hidden.contains(&id) {
            st.visible = false;
        }
        st
    };
    let opts = RenderOpts {
        scale: size.0 as f64 / doc.slide_size.width.max(1.0),
        size: Some(size),
        state: Some(&f),
        skip,
        gif_times: times,
        threads,
        ink_until_ms,
        ..Default::default()
    };
    let img = deckcraft_render::render_slide_part(doc, idx, deckcraft_render::SlidePart::Content, &opts);
    crate::textures::to_color_image(&img, false)
}

fn has_shape(shapes: &[deckcraft_model::Shape], target: ShapeId) -> bool {
    shapes.iter().any(|s| {
        let mut found = false;
        deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| found |= sh.id == target);
        found
    })
}

/// IDs of the shapes stacked strictly above `target`, including siblings after a live-bearing
/// group's live child and every shape after the containing path at each ancestor level.
fn collect_above(shapes: &[deckcraft_model::Shape], target: ShapeId, above: &mut std::collections::HashSet<ShapeId>) -> bool {
    let mut found = false;
    for s in shapes {
        if found {
            deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| {
                above.insert(sh.id);
            });
            continue;
        }
        if s.id == target {
            found = true;
            continue;
        }
        if has_shape(std::slice::from_ref(s), target) {
            if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind {
                collect_above(children, target, above);
            }
            found = true;
        }
    }
    found
}

/// Every shape's ancestors on the slide, collected in one traversal.
type AncestorMap = std::collections::HashMap<ShapeId, Vec<ShapeId>>;

fn ancestor_map(shapes: &[deckcraft_model::Shape]) -> AncestorMap {
    fn walk(shapes: &[deckcraft_model::Shape], chain: &mut Vec<ShapeId>, out: &mut AncestorMap) {
        for s in shapes {
            out.insert(s.id, chain.clone());
            if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind {
                chain.push(s.id);
                walk(children, chain, out);
                chain.pop();
            }
        }
    }
    let mut out = AncestorMap::new();
    walk(shapes, &mut Vec::new(), &mut out);
    out
}

/// The ids of shapes whose box reaches past the slide's edge, including every ancestor group
/// needed to reach a crossing descendant and every descendant of a crossing shape: the base
/// raster must keep them so their off-slide part stays visible.
pub(crate) fn shapes_off_slide(doc: &Presentation, idx: usize) -> std::collections::HashSet<ShapeId> {
    fn walk(
        shapes: &[deckcraft_model::Shape],
        parent: deckcraft_geom::Affine,
        slide: (f64, f64),
        out: &mut std::collections::HashSet<ShapeId>,
    ) -> bool {
        let mut crossing = false;
        for s in shapes {
            let Some(x) = s.xfrm else {
                if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind
                    && walk(children, parent, slide, out)
                {
                    out.insert(s.id);
                    crossing = true;
                }
                continue;
            };
            let m = parent * x.affine();
            let corners = [
                m * deckcraft_geom::Point::new(0.0, 0.0),
                m * deckcraft_geom::Point::new(x.w, 0.0),
                m * deckcraft_geom::Point::new(0.0, x.h),
                m * deckcraft_geom::Point::new(x.w, x.h),
            ];
            let off = corners.iter().any(|p| p.x < -0.01 || p.y < -0.01 || p.x > slide.0 + 0.01 || p.y > slide.1 + 0.01);
            if off {
                deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| {
                    out.insert(sh.id);
                });
                crossing = true;
            } else if let deckcraft_model::ShapeKind::Group { children, child } = &s.kind {
                let ch = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                let gm = parent * deckcraft_geom::group_child_affine(&x, ch);
                if walk(children, gm, slide, out) {
                    out.insert(s.id);
                    crossing = true;
                }
            }
        }
        crossing
    }
    let mut out = std::collections::HashSet::new();
    if let Some(slide) = doc.slides.get(idx) {
        walk(&slide.shapes, deckcraft_geom::Affine::IDENTITY, (doc.slide_size.width, doc.slide_size.height), &mut out);
    }
    out
}

/// The editor base raster's skip and pasteboard-only lists for slide `idx` with `live` layers:
/// foreground shapes are omitted from the base, except those crossing the slide edge, whose
/// pasteboard portion stays in the base while the slide-sized live overlay paints the on-slide
/// portion once.
pub(crate) fn editor_base_lists(doc: &Presentation, idx: usize, live: &[ShapeId]) -> (Vec<ShapeId>, Vec<ShapeId>) {
    let masks = live_masks(doc, idx, live);
    let off = shapes_off_slide(doc, idx);
    let mut skip = Vec::new();
    let mut pasteboard = Vec::new();
    for id in masks.base_skip {
        if off.contains(&id) {
            pasteboard.push(id);
        } else {
            skip.push(id);
        }
    }
    (skip, pasteboard)
}

/// The skip lists for a slide's live layers (`live`, in paint order) and its base frame.
#[derive(Default)]
pub(crate) struct LiveMasks {
    /// Static shapes left out of the base slide frame: everything stacked above the lowest live
    /// layer, so each bucket paints once at its own stack position over the live frames.
    pub(crate) base_skip: Vec<ShapeId>,
    /// One overlay skip list per live layer: everything except the static shapes stacked above
    /// `live[i]` and below `live[i + 1]`. `None` when that bucket is empty.
    pub(crate) overlays: Vec<Option<Vec<ShapeId>>>,
}

/// Split the static shapes above the live layers into one bucket per layer, and compute the skip
/// list for each bucket's overlay plus the base-frame skip list. This lets a live reflection sit
/// under the static foreground while translucent foreground composes over it exactly once.
pub(crate) fn live_masks(doc: &Presentation, idx: usize, live: &[ShapeId]) -> LiveMasks {
    let Some(slide) = doc.slides.get(idx) else { return LiveMasks::default() };
    if live.is_empty() {
        return LiveMasks::default();
    }
    let mut all_ids = Vec::new();
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| all_ids.push(sh.id));
    let ancestors = ancestor_map(&slide.shapes);
    let live_set: std::collections::HashSet<ShapeId> = live.iter().copied().collect();
    // A live group's descendants are part of that live layer, not foreground buckets.
    let mut live_subtree = std::collections::HashSet::new();
    fn collect_live_subtree(
        shapes: &[deckcraft_model::Shape],
        live: &std::collections::HashSet<ShapeId>,
        out: &mut std::collections::HashSet<ShapeId>,
    ) {
        for shape in shapes {
            if live.contains(&shape.id) {
                deckcraft_model::walk(std::slice::from_ref(shape), &mut |sh, _| {
                    out.insert(sh.id);
                });
            } else if let deckcraft_model::ShapeKind::Group { children, .. } = &shape.kind {
                collect_live_subtree(children, live, out);
            }
        }
    }
    collect_live_subtree(&slide.shapes, &live_set, &mut live_subtree);
    let above: Vec<std::collections::HashSet<ShapeId>> = live
        .iter()
        .map(|target| {
            let mut set = std::collections::HashSet::new();
            collect_above(&slide.shapes, *target, &mut set);
            set
        })
        .collect();
    let mut buckets: Vec<std::collections::HashSet<ShapeId>> = Vec::with_capacity(live.len());
    for (i, above_i) in above.iter().enumerate() {
        let above_next = above.get(i + 1);
        let mut bucket = std::collections::HashSet::new();
        for id in above_i {
            if live_subtree.contains(id) || above_next.is_some_and(|next| next.contains(id)) {
                continue;
            }
            bucket.insert(*id);
        }
        buckets.push(bucket);
    }
    let mut base_skip: std::collections::HashSet<ShapeId> = buckets.iter().flatten().copied().collect();
    base_skip.retain(|id| !live_subtree.contains(id));
    for target in live {
        if let Some(chain) = ancestors.get(target) {
            for ancestor in chain {
                base_skip.remove(ancestor);
            }
        }
    }
    let mut overlays = Vec::with_capacity(live.len());
    for bucket in buckets {
        if bucket.is_empty() {
            overlays.push(None);
            continue;
        }
        let mut allowed = bucket;
        let current: Vec<ShapeId> = allowed.iter().copied().collect();
        for id in current {
            if let Some(chain) = ancestors.get(&id) {
                allowed.extend(chain.iter().copied());
            }
        }
        let skip: Vec<ShapeId> = all_ids.iter().copied().filter(|id| !allowed.contains(id)).collect();
        overlays.push(Some(skip));
    }
    LiveMasks { base_skip: all_ids.into_iter().filter(|id| base_skip.contains(id)).collect(), overlays }
}

/// Media on slide `idx` hidden until it plays, as it is when the slide is entered.
pub(crate) fn hidden_on_entry(doc: &Presentation, idx: usize) -> Vec<ShapeId> {
    crate::media::slide_media(doc, idx).into_iter().filter(|(_, _, clip)| clip.hide_while_not_playing).map(|m| m.0).collect()
}

/// Makes the first-frame render job shared by navigation prefetch and presenter previews.
pub(super) fn prefetch_job(
    doc: std::sync::Arc<Presentation>,
    next: usize,
    size: (u32, u32),
) -> impl FnOnce(&craft::host::queue::Cancel) -> egui::ColorImage + Send {
    move |_cancel| {
        let hidden = hidden_on_entry(&doc, next);
        // Leave a core for the UI thread; wasm's renderer must remain sequential.
        let threads = if cfg!(target_arch = "wasm32") { 0 } else { render_threads().saturating_sub(1).max(1) };
        let tl = ShowState::timeline(&doc, next);
        render_frame(&doc, next, tl, 0, 0.0, size, hidden, &[], threads, &[], &[], None, &[], &[], None)
    }
}

/// The Presenter View's picture of slide `next`: the whole slide, every shape shown, not the frame it enters with,
/// so the presenter sees what the slide holds before its builds play.
pub(super) fn preview_job(
    doc: std::sync::Arc<Presentation>,
    next: usize,
    size: (u32, u32),
) -> impl FnOnce(&craft::host::queue::Cancel) -> egui::ColorImage + Send {
    move |_cancel| {
        // Leave a core for the UI thread; wasm's renderer must remain sequential.
        let threads = if cfg!(target_arch = "wasm32") { 0 } else { render_threads().saturating_sub(1).max(1) };
        let opts = RenderOpts { scale: f64::from(size.0) / doc.slide_size.width.max(1.0), size: Some(size), threads, ..Default::default() };
        crate::textures::to_color_image(&deckcraft_render::render_slide(&doc, next, &opts), false)
    }
}

/// A transition layer as an egui mesh: [`deckcraft_anim::layer_mesh`]'s triangles (perspective
/// cards subdivided so their pictures stay straight) with per-vertex opacity.
pub(super) fn quad_mesh(tex: Option<egui::TextureId>, rect: Rect, l: &Layer, color: Color32) -> Mesh {
    let mut m = match tex {
        Some(id) => Mesh::with_texture(id),
        None => Mesh::default(),
    };
    let (verts, tris) = deckcraft_anim::layer_mesh(l);
    for v in &verts {
        let a = if v.a.is_finite() { v.a.clamp(0.0, 1.0) } else { 0.0 };
        let col = if tex.is_some() { Color32::from_white_alpha((a * 255.0).round() as u8) } else { color.gamma_multiply(a as f32) };
        let p = pos2(rect.min.x + v.pos[0] as f32 * rect.width(), rect.min.y + v.pos[1] as f32 * rect.height());
        m.vertices.push(egui::epaint::Vertex { pos: p, uv: pos2(v.uv[0] as f32, v.uv[1] as f32), color: col });
    }
    for t in tris {
        m.add_triangle(t[0], t[1], t[2]);
    }
    m
}

/// Renders the backgrounds and contents of a transition's two slides once.
pub(super) fn part_textures(doc: &Presentation, from: Option<usize>, to: usize, size: (u32, u32)) -> [Option<egui::ColorImage>; 4] {
    use deckcraft_render::SlidePart;
    let threads = render_threads();
    let opts = RenderOpts { scale: size.0 as f64 / doc.slide_size.width.max(1.0), size: Some(size), threads, ..Default::default() };
    let tex = |i: usize, part: SlidePart| {
        let img = deckcraft_render::render_slide_part(doc, i, part, &opts);
        crate::textures::to_color_image(&img, false)
    };
    [
        from.map(|i| tex(i, SlidePart::Backdrop)),
        from.map(|i| tex(i, SlidePart::Content)),
        Some(tex(to, SlidePart::Backdrop)),
        Some(tex(to, SlidePart::Content)),
    ]
}
