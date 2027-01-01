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
    backdrop: Option<&deckcraft_render::Image>,
    skip: &[ShapeId],
    live: &[ShapeId],
    camera_frames: &[(ShapeId, &deckcraft_render::Image)],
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
        ink_until_ms,
        threads,
        skip,
        skip_fill: live,
        camera_frames,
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
    camera_frames: &[(ShapeId, &deckcraft_render::Image)],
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
        ink_until_ms,
        threads,
        camera_frames,
        ..Default::default()
    };
    let img = deckcraft_render::render_slide_part(doc, idx, deckcraft_render::SlidePart::Content, &opts);
    crate::textures::to_color_image(&img, false)
}

/// The shapes of slide `idx` to leave out when drawing what is stacked above the lowest of the
/// playing `videos` (that video, everything below it and the other videos). Empty when nothing
/// is above a video: the video frame is then painted last.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn below_playing_video(doc: &Presentation, idx: usize, videos: &[ShapeId]) -> Vec<ShapeId> {
    below_live(doc, idx, videos)
}

/// The shapes of slide `idx` to leave out when drawing what is stacked above the lowest of the
/// `live` shapes — those the UI paints itself (a playing video's frame, a Cameo's camera): the
/// shape itself, everything below it and the other live shapes. Empty when nothing is above a
/// live shape: its frame is then painted last.
///
/// A group that holds a live shape is split at the live child: its children at and below that
/// child are left to the live layer, while children above it stay out of the skip list and are
/// drawn over the frame. (The group's own fill, when it has one, still rides in the overlay; a
/// live child's frame is normally the only content above it.)
/// Skip list for an intermediate overlay: content at/below `lower` and at/above `upper` is
/// excluded, leaving only the band between consecutive live layers.
pub(crate) fn between_live(doc: &Presentation, idx: usize, lower: &[ShapeId], upper: &[ShapeId]) -> Vec<ShapeId> {
    // Before the first live frame nothing has been painted yet: the base slide texture already
    // holds every shape below it, so there is no band to overlay.
    if lower.is_empty() {
        return vec![];
    }
    if upper.is_empty() {
        return below_live(doc, idx, lower);
    }
    let Some(slide) = doc.slides.get(idx) else { return vec![] };
    let mut skip = below_live(doc, idx, lower);
    let mut all = Vec::new();
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| all.push(sh.id));
    let Some(pos) = all.iter().position(|id| upper.contains(id)) else { return skip };
    for id in &all[pos..] {
        if !lower.contains(id) {
            skip.push(*id);
        }
    }
    skip
}

pub(crate) fn below_live(doc: &Presentation, idx: usize, live: &[ShapeId]) -> Vec<ShapeId> {
    let Some(slide) = doc.slides.get(idx) else { return vec![] };
    if live.is_empty() {
        return vec![];
    }
    // Nothing is stacked above the lowest live frame: the frames paint last and no overlay is
    // needed.
    if !live_above(&slide.shapes, live) {
        return vec![];
    }
    let mut skip = Vec::new();
    marked_below(&slide.shapes, live, &mut skip);
    skip
}

/// Adds `shapes`' content at and below the lowest live shape to `out`. Returns whether `shapes`
/// holds a live shape (or one of its descendants). A live-bearing group is split at its live
/// child: the children at and below it are left to the live layer, while children above it stay
/// out of the skip list and so paint over the frame.
fn marked_below(shapes: &[deckcraft_model::Shape], live: &[ShapeId], out: &mut Vec<ShapeId>) -> bool {
    let Some(top) = shapes.iter().rposition(|s| subtree_live(s, live)) else { return false };
    for (i, s) in shapes[..=top].iter().enumerate() {
        if i < top {
            // Whole sibling below the topmost live-bearing one is part of the live layer or
            // covered by it; do not split it, or its above-live children join the final overlay.
            out.push(s.id);
        } else if live.contains(&s.id) {
            out.push(s.id);
        } else if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind {
            marked_below(children, live, out);
        } else {
            out.push(s.id);
        }
    }
    true
}

fn subtree_live(s: &deckcraft_model::Shape, live: &[ShapeId]) -> bool {
    let mut found = live.contains(&s.id);
    if !found {
        deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| found |= live.contains(&sh.id));
    }
    found
}

/// Whether `shapes` holds content stacked above the lowest live shape, counting only content not
/// part of `live` itself (so a second live frame above the first is not overlay content). Within a
/// live-bearing group, a sibling above the live child counts.
fn live_above(shapes: &[deckcraft_model::Shape], live: &[ShapeId]) -> bool {
    let Some(top) = shapes.iter().rposition(|s| subtree_live(s, live)) else { return false };
    if let deckcraft_model::ShapeKind::Group { children, .. } = &shapes[top].kind
        && live_above(children, live)
    {
        return true;
    }
    shapes[top + 1..].iter().any(|s| !live.contains(&s.id))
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
        render_frame(&doc, next, tl, 0, 0.0, size, hidden, &[], threads, &[], &[], None, None, &[], &[], &[])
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
pub(super) fn part_textures(
    doc: &Presentation,
    from: Option<usize>,
    to: usize,
    size: (u32, u32),
    ink_until_ms: Option<u32>,
    old_ink_until_ms: Option<u32>,
) -> [Option<egui::ColorImage>; 4] {
    use deckcraft_render::SlidePart;
    let threads = render_threads();
    let tex = |i: usize, part: SlidePart, ink| {
        let opts =
            RenderOpts { scale: size.0 as f64 / doc.slide_size.width.max(1.0), size: Some(size), threads, ink_until_ms: ink, ..Default::default() };
        let img = deckcraft_render::render_slide_part(doc, i, part, &opts);
        crate::textures::to_color_image(&img, false)
    };
    [
        from.map(|i| tex(i, SlidePart::Backdrop, old_ink_until_ms)),
        from.map(|i| tex(i, SlidePart::Content, old_ink_until_ms)),
        Some(tex(to, SlidePart::Backdrop, ink_until_ms)),
        Some(tex(to, SlidePart::Content, ink_until_ms)),
    ]
}
