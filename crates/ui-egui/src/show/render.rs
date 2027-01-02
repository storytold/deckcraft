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
    skip: &[ShapeId],
    skip_fill: &[ShapeId],
    times: &[(ShapeId, f64)],
    threads: u16,
    plays: &[TriggerPlay],
    stamps: &[StepStamp],
    backdrop: Option<&deckcraft_render::Image>,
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
        skip_fill,
        gif_times: times,
        threads,
        ink_until_ms,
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
    skip_fill: &[ShapeId],
    skip_group_shadow: &[ShapeId],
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
        skip_fill,
        skip_group_shadow,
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
///
/// A group `split` rejects (a translucent group, which the renderer draws as its own opacity
/// layer) is not split at the live child: its children stay on one side of the live layer instead
/// of being composited in two separate opacity layers, where overlapping siblings would show
/// through each other. That puts a translucent group's children after the live child behind the
/// live frame until the group turns opaque: compositing the live frame inside the group's opacity
/// layer in the right order needs an offscreen layer the egui painter does not provide, while
/// splitting the group would regress the double-opacity compositing the renderer avoids.
fn collect_above(
    shapes: &[deckcraft_model::Shape],
    target: ShapeId,
    above: &mut std::collections::HashSet<ShapeId>,
    split: &dyn Fn(&deckcraft_model::Shape) -> bool,
) -> bool {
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
            if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind
                && split(s)
            {
                collect_above(children, target, above, split);
            }
            found = true;
        }
    }
    found
}

/// Insert into `out` every ancestor group of any shape id in `targets`, walking `shapes` once.
fn collect_ancestors_of(
    shapes: &[deckcraft_model::Shape],
    targets: &std::collections::HashSet<ShapeId>,
    stack: &mut Vec<ShapeId>,
    out: &mut std::collections::HashSet<ShapeId>,
) {
    for s in shapes {
        if targets.contains(&s.id) {
            out.extend(stack.iter().copied());
        }
        if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind {
            stack.push(s.id);
            collect_ancestors_of(children, targets, stack, out);
            stack.pop();
        }
    }
}

fn collect_ancestors(shapes: &[deckcraft_model::Shape], target: ShapeId, out: &mut std::collections::HashSet<ShapeId>) -> bool {
    for s in shapes {
        if s.id == target {
            return true;
        }
        if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind
            && has_shape(children, target)
            && collect_ancestors(children, target, out)
        {
            out.insert(s.id);
            return true;
        }
    }
    false
}

/// The shapes of slide `idx` to leave out of the overlay drawn over the live shape `target`
/// (one of `live`, the UI-painted frames on this slide) — everything at or below `target` plus
/// every other live shape, so only the static content stacked strictly above `target` remains.
/// `None` when nothing static is above `target`: no overlay is then needed. A group holding a
/// live shape is split at the live child, so its later children stay in the overlay.
pub(crate) fn overlay_skip(doc: &Presentation, idx: usize, live: &[ShapeId], target: ShapeId) -> Option<Vec<ShapeId>> {
    let slide = doc.slides.get(idx)?;
    if !has_shape(&slide.shapes, target) {
        return None;
    }
    let mut above = std::collections::HashSet::new();
    collect_above(&slide.shapes, target, &mut above, &|_| true);
    if !above.iter().any(|id| !live.contains(id)) {
        return None;
    }
    let mut ancestors = std::collections::HashSet::new();
    collect_ancestors(&slide.shapes, target, &mut ancestors);
    let mut skip = Vec::new();
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
        if live.contains(&sh.id) || (!above.contains(&sh.id) && !ancestors.contains(&sh.id)) {
            skip.push(sh.id);
        }
    });
    Some(skip)
}

/// The skip list for the base frame when live layers are present: everything stacked strictly
/// above the lowest live layer moves to the band textures painted after their own layer, so a
/// translucent live frame never shows the same stacked content through itself and again in its
/// overlay. The lowest live layer's own shape stays in the base (its poster/decorations render
/// under the live frame; translucent ones are hidden by the state's `shape_hidden`). `split` says
/// whether a group may be split at a live child (see [`collect_above`]).
pub(crate) fn base_skip(doc: &Presentation, idx: usize, live: &[ShapeId], split: &dyn Fn(&deckcraft_model::Shape) -> bool) -> Vec<ShapeId> {
    let Some(&lowest) = live.first() else { return vec![] };
    let Some(slide) = doc.slides.get(idx) else { return vec![] };
    if !has_shape(&slide.shapes, lowest) {
        return vec![];
    }
    let mut above = std::collections::HashSet::new();
    collect_above(&slide.shapes, lowest, &mut above, split);
    let mut skip = Vec::new();
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
        if above.contains(&sh.id) {
            skip.push(sh.id);
        }
    });
    skip
}

/// The skip list for the band painted after live layer `i`: the shapes stacked above layer `i` but
/// not above live layer `i + 1` (or everything above the top layer for the last one), with their
/// ancestor groups kept so the renderer can reach them. `None` when the band is empty.
pub(crate) fn band_skip(
    doc: &Presentation,
    idx: usize,
    live: &[ShapeId],
    i: usize,
    split: &dyn Fn(&deckcraft_model::Shape) -> bool,
) -> Option<Vec<ShapeId>> {
    let slide = doc.slides.get(idx)?;
    let target = *live.get(i)?;
    if !has_shape(&slide.shapes, target) {
        return None;
    }
    let mut above = std::collections::HashSet::new();
    collect_above(&slide.shapes, target, &mut above, split);
    if let Some(next) = live.get(i + 1) {
        let mut above_next = std::collections::HashSet::new();
        collect_above(&slide.shapes, *next, &mut above_next, split);
        above.retain(|id| !above_next.contains(id));
    }
    if above.is_empty() {
        return None;
    }
    let mut keep = above.clone();
    let mut ancestors = std::collections::HashSet::new();
    collect_ancestors_of(&slide.shapes, &above, &mut Vec::new(), &mut ancestors);
    keep.extend(ancestors);
    let mut skip = Vec::new();
    deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
        if !keep.contains(&sh.id) {
            skip.push(sh.id);
        }
    });
    Some(skip)
}

/// Media on slide `idx` hidden until it plays, as it is when the slide is entered.
pub(crate) fn hidden_on_entry(doc: &Presentation, idx: usize) -> Vec<ShapeId> {
    crate::media::slide_media(doc, idx).into_iter().filter(|m| m.clip.hide_while_not_playing).map(|m| m.id).collect()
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
        render_frame(&doc, next, tl, 0, 0.0, size, hidden, &[], &[], &[], threads, &[], &[], None, None)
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
    from_ink_until_ms: Option<u32>,
    ink_until_ms: Option<u32>,
) -> [Option<egui::ColorImage>; 4] {
    use deckcraft_render::SlidePart;
    let threads = render_threads();
    let opts = |ink_until_ms| RenderOpts {
        scale: size.0 as f64 / doc.slide_size.width.max(1.0),
        size: Some(size),
        threads,
        ink_until_ms,
        ..Default::default()
    };
    let tex = |i: usize, part: SlidePart, ink_until_ms| {
        let img = deckcraft_render::render_slide_part(doc, i, part, &opts(ink_until_ms));
        crate::textures::to_color_image(&img, false)
    };
    [
        from.map(|i| tex(i, SlidePart::Backdrop, from_ink_until_ms)),
        from.map(|i| tex(i, SlidePart::Content, from_ink_until_ms)),
        Some(tex(to, SlidePart::Backdrop, ink_until_ms)),
        Some(tex(to, SlidePart::Content, ink_until_ms)),
    ]
}
