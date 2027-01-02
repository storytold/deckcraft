use super::{
    BackKey, Color32, Key, Layer, Mesh, Presentation, Rect, RenderOpts, ShapeId, Show, ShowState, StepStamp, Timeline, TriggerPlay, pos2, state_for,
};
use std::sync::Arc;

/// Playback inputs shared by GPU frame preparation and CPU-only presenter previews.
pub(super) struct FrameInputs {
    pub key: Key,
    pub clips: Vec<(ShapeId, deckcraft_geom::Xfrm, deckcraft_model::MediaClip)>,
    pub animating: bool,
    pub t: f64,
    pub plays: Vec<TriggerPlay>,
    pub stamps: Vec<StepStamp>,
    pub times: Vec<(ShapeId, f64)>,
}

pub(super) fn frame_inputs(
    show: &Show,
    doc: &Arc<Presentation>,
    media: &crate::media::MediaHost,
    now: f64,
    gifs: &[crate::media::Gif],
    size: (u32, u32),
) -> FrameInputs {
    let clips = crate::media::slide_media(doc, show.state.slide);
    let hidden = clips
        .iter()
        .filter(|(id, _, clip)| clip.hidden_during_show(media.status(*id).is_some_and(|status| status.state != deckcraft_media::PlayState::Ended)))
        .map(|clip| clip.0)
        .collect();
    let plays = show.state.trigger_plays();
    let key = Key {
        slide: show.state.slide,
        step: show.state.step,
        size,
        doc: Arc::as_ptr(doc) as usize,
        hidden,
        plays: plays.iter().map(|play| (play.trigger, play.step)).collect(),
        gif: crate::media::gif_key(gifs),
    };
    FrameInputs {
        key,
        clips,
        animating: show.state.playing || show.state.trigger_playing(),
        t: if show.state.playing { now - show.step_start } else { 0.0 },
        plays,
        stamps: show.state.trigger_stamps(),
        times: gifs.iter().map(|gif| (gif.id, gif.t)).collect(),
    }
}

pub(super) fn render_threads() -> u16 {
    if cfg!(target_arch = "wasm32") { 0 } else { std::thread::available_parallelism().map(|n| n.get().min(8) as u16).unwrap_or(0) }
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
    #[expect(clippy::disallowed_methods, reason = "slide pixels blended for a transition, not chrome")]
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
pub(super) fn render_overlay(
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
        ..Default::default()
    };
    let img = deckcraft_render::render_slide_part(doc, idx, deckcraft_render::SlidePart::Content, &opts);
    crate::textures::to_color_image(&img, false)
}

/// The shapes of slide `idx` to leave out when drawing what is stacked above the lowest of the
/// playing `videos` (that video, everything below it and the other videos). Empty when nothing
/// is above a video: the video frame is then painted last.
pub(super) fn below_playing_video(doc: &Presentation, idx: usize, videos: &[ShapeId]) -> Vec<ShapeId> {
    if videos.is_empty() {
        return vec![];
    }
    let Some(slide) = doc.slides.get(idx) else { return vec![] };
    fn walk(shapes: &[deckcraft_model::Shape], videos: &[ShapeId], depth: usize, seen: &mut bool, above: &mut bool, skip: &mut Vec<ShapeId>) {
        if depth > 32 {
            return;
        }
        for shape in shapes {
            if let deckcraft_model::ShapeKind::Group { children, .. } = &shape.kind {
                // Keep ancestors: skipping a group would also discard its children above the video,
                // and rendering the children separately would lose their transforms and inherited style.
                walk(children, videos, depth + 1, seen, above, skip);
            } else if videos.contains(&shape.id) {
                *seen = true;
                skip.push(shape.id);
            } else if !*seen {
                skip.push(shape.id);
            } else {
                *above = true;
            }
        }
    }
    let (mut seen, mut above, mut skip) = (false, false, Vec::new());
    walk(&slide.shapes, videos, 0, &mut seen, &mut above, &mut skip);
    if above { skip } else { vec![] }
}

/// Media hidden on slide `idx` before playback starts.
pub(super) fn hidden_on_entry(doc: &Presentation, idx: usize) -> Vec<ShapeId> {
    crate::media::slide_media(doc, idx).into_iter().filter(|(_, _, clip)| clip.hidden_during_show(false)).map(|m| m.0).collect()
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
        render_frame(&doc, next, tl, 0, 0.0, size, hidden, &[], threads, &[], &[], None)
    }
}

/// The Presenter View's picture of slide `next`: all animation builds shown, but media hidden
/// on entry stays hidden, so the presenter sees the slide's contents without hidden audio icons.
pub(super) fn preview_job(
    doc: std::sync::Arc<Presentation>,
    next: usize,
    size: (u32, u32),
) -> impl FnOnce(&craft::host::queue::Cancel) -> egui::ColorImage + Send {
    move |_cancel| render_preview(&doc, next, size)
}

/// All animation builds shown, with the same media-on-entry policy as queued previews.
pub(super) fn render_preview(doc: &Presentation, next: usize, size: (u32, u32)) -> egui::ColorImage {
    // Leave a core for the UI thread; wasm's renderer must remain sequential.
    let threads = if cfg!(target_arch = "wasm32") { 0 } else { render_threads().saturating_sub(1).max(1) };
    let hidden = hidden_on_entry(doc, next);
    let state = |id| deckcraft_render::ShapeState { visible: !hidden.contains(&id), ..Default::default() };
    let opts =
        RenderOpts { scale: f64::from(size.0) / doc.slide_size.width.max(1.0), size: Some(size), threads, state: Some(&state), ..Default::default() };
    crate::textures::to_color_image(&deckcraft_render::render_slide(doc, next, &opts), false)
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
        #[expect(clippy::disallowed_methods, reason = "a slide layer's own opacity, not chrome")]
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
    let tex = |i: usize, part: SlidePart| {
        let hidden = hidden_on_entry(doc, i);
        let state = move |id: ShapeId| deckcraft_render::ShapeState { visible: !hidden.contains(&id), ..Default::default() };
        let opts =
            RenderOpts { scale: size.0 as f64 / doc.slide_size.width.max(1.0), size: Some(size), state: Some(&state), threads, ..Default::default() };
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
