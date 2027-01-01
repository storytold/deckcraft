//! The editing picture, rendered before painting and retained by the framework texture store.

use std::sync::Arc;

use craft::behavior::kurbo::Rect as DocRect;
use craft::behavior::{CanvasView, PixelSize};
use craft::ui::canvas::{AppPaint, CanvasSpace, Extent, PixelRect, RasterDisplay};
use craft::ui::contract::Show as _;
use craft::ui::primitives::{Revision, StrokeWidth, TextureState, TextureStore, TextureStoreOptions, texture_side};
use deckcraft_engine::Target;
use deckcraft_geom::Rect;
use deckcraft_model::{Master, ShapeId, Slide};
use deckcraft_render::{Region, RenderOpts};

use crate::{SlideApp, thumb_source};

/// The cached slide picture, its bounds and render statistics.
#[derive(Default)]
pub struct SlidePicture {
    /// Actual raster renders, including a second render to cover overflowing text.
    pub canvas_renders: u64,
    /// The cached picture's bounds through the current canvas view.
    pub region: Option<egui::Rect>,
    /// Milliseconds spent on the most recent render; an idle pass keeps this value.
    pub last_render_ms: f64,
    source: Option<Reach>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    Slide(usize),
    Master(usize),
    Layout { master: usize, layout: usize },
    Handout,
    NotesMaster,
}

struct Reach {
    uid: u64,
    page: Page,
    dimensions: (u64, u64),
    // Retaining the allocations prevents address reuse while their revision is stored.
    slide: Option<Arc<Slide>>,
    master: Option<Arc<Master>>,
    estimate: Rect,
    drawn: Rect,
}

fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Zero identifies the at-rest picture; a preview at zero seconds still hides entrances.
fn anim_key(anim: Option<(&deckcraft_anim::Timeline, f64)>) -> u64 {
    let Some((_, t)) = anim else { return 0 };
    let ms = if t.is_finite() { (t * 1000.0).clamp(0.0, 1.0e12) as u64 } else { 0 };
    ms.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn threads() -> u16 {
    if cfg!(target_arch = "wasm32") { 0 } else { std::thread::available_parallelism().map(|n| n.get().min(8) as u16).unwrap_or(0) }
}

/// The current slide's GIFs, sharing their clocks with the canvas controls.
pub(super) fn slide_gifs(app: &mut SlideApp, now: f64) -> Vec<crate::media::Gif> {
    match app.session.active() {
        Some(d) if d.selection.target == Target::Slides => app.media.gifs(d.uid, &d.doc, d.selection.slide, now, &app.session.gif_paused),
        _ => vec![],
    }
}

/// Replace pixels outside the slide rectangle with the full (unskipped) base render, preserving
/// pasteboard content above a live Cameo that slide-sized live overlays do not repaint.
fn copy_pasteboard_from_full(image: &mut deckcraft_render::Image, full: &deckcraft_render::Image, region: Region, slide: (u32, u32)) {
    let (w, h) = (region.w as usize, region.h as usize);
    if full.pixels.len() != image.pixels.len() || full.width != region.w || full.height != region.h {
        return;
    }
    for py in 0..h {
        let ay = i64::from(region.y) + py as i64;
        for px in 0..w {
            let ax = i64::from(region.x) + px as i64;
            if ax < 0 || ay < 0 || ax >= i64::from(slide.0) || ay >= i64::from(slide.1) {
                let i = (py * w + px) * 4;
                image.pixels[i..i + 4].copy_from_slice(&full.pixels[i..i + 4]);
            }
        }
    }
}

/// Shows the slide picture through the raster display.
pub(crate) fn show(app: &mut SlideApp, ui: &mut egui::Ui, space: &CanvasSpace) {
    app.picture.region = None;
    let gifs = slide_gifs(app, ui.input(|i| i.time));
    crate::media::gif_repaint(ui.ctx(), &gifs);
    let times: Vec<_> = gifs.iter().map(|g| (g.id, g.t)).collect();
    let anim = app.anim_preview_draw();
    let anim = anim.as_ref().map(|(timeline, time)| (timeline, *time));
    let Some(d) = app.session.active() else { return };
    let doc = d.doc.clone();
    let (uid, index, target) = (d.uid, d.selection.slide, d.selection.target);
    let editing_text = d.selection.text.as_ref().filter(|t| !t.notes).map(|t| t.shape);
    let (page, slide, master, layout) = match target {
        Target::Slides => {
            let Some(slide) = doc.slides.get(index).cloned() else { return };
            let master = crate::textures::master_of(&doc, &slide);
            (Page::Slide(index), Some(slide), master, None)
        }
        Target::Master { master } => (Page::Master(master), None, doc.masters.get(master).cloned(), Some((master, None))),
        Target::Layout { master, layout } => {
            if doc.masters.get(master).and_then(|m| m.layouts.get(layout)).is_none() {
                return;
            }
            (Page::Layout { master, layout }, None, doc.masters.get(master).cloned(), Some((master, Some(layout))))
        }
        Target::Handout => (Page::Handout, None, doc.handout_master.clone(), Some((0, None))),
        Target::NotesMaster => (Page::NotesMaster, None, doc.notes_master.clone(), Some((0, None))),
    };
    if slide.is_none() && master.is_none() {
        return;
    }
    let page_doc = target.is_page_master().then(|| deckcraft_engine::master_page(&doc, target)).flatten();
    let render_doc = page_doc.as_ref().unwrap_or(&doc);
    let page_size = render_doc.slide_size;
    let dimensions = (page_size.width.to_bits(), page_size.height.to_bits());
    let ppp = ui.ctx().pixels_per_point();
    let scale = space.view.zoom * f64::from(ppp);
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let size = ((page_size.width * scale).round().max(1.0) as u32, (page_size.height * scale).round().max(1.0) as u32);
    let visible = visible_region(space.view.visible(), scale);
    let live_cameos = crate::camera::live_cameo_ids(app);
    // Cameos inside a fading group are drawn by the renderer with the camera frame, so the
    // group's children composite before the group's opacity applies.
    let baked_cameos = crate::camera::baked_cameo_ids(app);
    let camera_image = if baked_cameos.is_empty() { None } else { crate::camera::frame_image(&app.camera) };
    let camera_seq = if camera_image.is_some() { app.camera.frame_seq() } else { 0 };
    let camera_frames: Vec<(ShapeId, &deckcraft_render::Image)> = match &camera_image {
        Some(image) => baked_cameos.iter().map(|id| (*id, image)).collect(),
        None => Vec::new(),
    };
    // Content above the lowest live frame is painted by the live stack (band overlays in
    // canvas/media) over the camera, not baked into the base slide; otherwise a translucent
    // camera would blend the same upper shapes twice.
    let upper_skip: Vec<ShapeId> = if live_cameos.is_empty() {
        Vec::new()
    } else {
        let mut all = Vec::new();
        deckcraft_model::walk(&render_doc.slides[index].shapes, &mut |sh, _| all.push(sh.id));
        let low = all.iter().position(|id| live_cameos.contains(id)).unwrap_or(all.len());
        all[low..].iter().copied().filter(|id| !live_cameos.contains(id)).collect()
    };
    let picture = &mut app.picture;
    let source = picture.source.get_or_insert(Reach { uid, page, dimensions, slide: None, master: None, estimate: Rect::ZERO, drawn: Rect::ZERO });
    if source.uid != uid || source.page != page || source.dimensions != dimensions || !same(&source.slide, &slide) || !same(&source.master, &master) {
        let estimate = match layout {
            Some((master, layout)) => deckcraft_render::layout_extent(render_doc, master, layout),
            None => deckcraft_render::slide_extent(render_doc, index),
        };
        let drawn = if source.uid == uid && source.page == page && source.dimensions == dimensions { source.drawn } else { estimate };
        *source = Reach { uid, page, dimensions, slide, master, estimate, drawn };
    }
    let limit = texture_side(ui.ctx());
    let region_for = |reach| fit_texture(deckcraft_render::pasteboard_region(size, scale, reach, visible), visible, limit);
    let mut region = region_for(source.estimate.union(source.drawn));
    let revision_of = |region| {
        Revision::of(&(
            (uid, page, dimensions, source.slide.as_ref().map(|s| Arc::as_ptr(s) as usize), source.master.as_ref().map(|m| Arc::as_ptr(m) as usize)),
            (size, scale.to_bits(), region, editing_text, crate::media::gif_key(&gifs), anim_key(anim), app.ui.grayscale),
            live_cameos.clone(),
            upper_skip.clone(),
            baked_cameos.clone(),
            camera_seq,
        ))
    };
    let store = TextureStore::in_context(ui.ctx(), "slide-canvas", TextureStoreOptions::pages().filter(crate::textures::editor_texture_options()));
    let revision = revision_of(region);
    let texture = match store.state(ui.ctx(), &(), revision) {
        TextureState::Ready(texture) => texture,
        _ => {
            let t0 = craft::platform::clock::monotonic_ms();
            let state_of = |id: ShapeId| anim.map(|(tl, time)| crate::preview::shape_state_at(tl, id, time)).unwrap_or_default();
            let state: Option<&dyn Fn(ShapeId) -> deckcraft_render::ShapeState> = if anim.is_some() { Some(&state_of) } else { None };
            let render = |region: Region, skip: &[ShapeId]| {
                let opts = RenderOpts {
                    scale,
                    edit: true,
                    gif_times: &times,
                    threads: threads(),
                    offset: region.offset(),
                    size: Some(region.size()),
                    state,
                    editing_text,
                    skip,
                    skip_fill: &live_cameos,
                    camera_frames: &camera_frames,
                    ..Default::default()
                };
                match layout {
                    Some((master, layout)) => (deckcraft_render::render_layout(render_doc, master, layout, &opts), source.estimate),
                    None => deckcraft_render::render_slide_drawn(render_doc, index, &opts),
                }
            };
            let (mut image, mut drawn) = render(region, &upper_skip);
            picture.canvas_renders += 1;
            // Text can spill beyond its box. Store the expanded region's revision so the next
            // pass reuses it, rather than repeating the first, too-small render.
            let expanded = region_for(source.estimate.union(source.drawn).union(drawn));
            if !region.contains(&expanded) {
                region = expanded;
                let second = render(region, &upper_skip);
                image = second.0;
                drawn = drawn.union(second.1);
                picture.canvas_renders += 1;
            }
            // The live stack paints upper shapes in slide-sized overlays. Pasteboard content
            // above the camera is outside those overlays, so take it from a full base render
            // that does not skip upper shapes, and keep the skipped slide area. The full render
            // also measures skipped upper text so its overflow can expand the region.
            if !upper_skip.is_empty() {
                let (full, full_drawn) = render(region, &[]);
                picture.canvas_renders += 1;
                drawn = drawn.union(full_drawn);
                let expanded = region_for(source.estimate.union(source.drawn).union(drawn));
                if !region.contains(&expanded) {
                    region = expanded;
                    let (skip_img, skip_drawn) = render(region, &upper_skip);
                    image = skip_img;
                    drawn = drawn.union(skip_drawn);
                    let (full2, _) = render(region, &[]);
                    copy_pasteboard_from_full(&mut image, &full2, region, (size.0, size.1));
                    picture.canvas_renders += 2;
                } else if region.beyond((size.0, size.1)) {
                    copy_pasteboard_from_full(&mut image, &full, region, (size.0, size.1));
                }
            }
            let revision = revision_of(region);
            source.drawn = source.drawn.union(drawn);
            picture.last_render_ms = craft::platform::clock::monotonic_ms() - t0;
            store.put(ui.ctx(), (), revision, crate::textures::to_color_image(&image, app.ui.grayscale))
        }
    };
    // RasterDisplay's document and extent are slide points; only the raster uses device pixels.
    let area = DocRect::new(
        f64::from(region.x) / scale,
        f64::from(region.y) / scale,
        (f64::from(region.x) + f64::from(region.w)) / scale,
        (f64::from(region.y) + f64::from(region.h)) / scale,
    );
    picture.region = Some(egui::Rect::from_points(&picture_quad(space.view, area, ppp)));
    let notes = (target == Target::NotesMaster)
        .then(|| {
            let frame = doc.notes_master.as_ref()?.shapes.iter().find(|s| s.ph_type() == Some(deckcraft_model::PhType::SlideImage))?.xfrm?;
            let slide = doc.slides.get(index.min(doc.slides.len().saturating_sub(1)))?;
            if frame.w <= 1.0 || frame.h <= 1.0 {
                return None;
            }
            let aspect = doc.slide_size.width / doc.slide_size.height.max(1.0);
            let (w, h) = if frame.w / frame.h > aspect { (frame.h * aspect, frame.h) } else { (frame.w, frame.w / aspect) };
            let area = DocRect::new(
                frame.x + (frame.w - w) / 2.0,
                frame.y + (frame.h - h) / 2.0,
                frame.x + (frame.w + w) / 2.0,
                frame.y + (frame.h + h) / 2.0,
            );
            Some((thumb_source::ThumbKey::Slide(slide.id), area))
        })
        .flatten();
    let thumbs = notes.map(|_| thumb_source::thumbnails(ui.ctx()));
    let source = notes.map(|_| thumb_source::DeckThumbs::new(doc.clone(), app.ui.grayscale));
    let boxes = if target == Target::Handout {
        deckcraft_engine::pdf::handout_boxes(
            app.ui.handout_per_page,
            (doc.notes_size.width, doc.notes_size.height),
            doc.slide_size.width / doc.slide_size.height.max(1.0),
        )
    } else {
        vec![]
    };
    RasterDisplay::painted(
        "Slide picture",
        PixelSize::new(page_size.width.ceil().max(1.0) as u32, page_size.height.ceil().max(1.0) as u32),
        AppPaint::new(|cx, view| {
            cx.with_draw(|draw| draw.texture_quad(picture_quad(view, area, ppp), texture.id, texture.uv()));
            if let (Some((key, area)), Some(thumbs), Some(source)) = (notes, &thumbs, &source) {
                thumb_source::paint(cx, egui::Rect::from_points(&view.quad(area)), key, thumbs, source);
            }
            let style = cx.style_cx();
            let line = style.color(style.tokens.color.overlay.line);
            cx.with_draw(|draw| {
                for b in &boxes {
                    let corners = view.quad(DocRect::new(b.x0, b.y0, b.x1, b.y1));
                    draw.dashed(&[corners[0], corners[1], corners[2], corners[3], corners[0]], draw.dashes(), StrokeWidth::Thin, line);
                }
            });
        }),
    )
    .picture()
    .extent(Extent::Region(PixelRect::new(area.x0.floor() as i32, area.y0.floor() as i32, area.x1.ceil() as i32, area.y1.ceil() as i32)))
    .show_at(ui, space.view.rect);
}

fn picture_quad(view: CanvasView, area: DocRect, ppp: f32) -> [egui::Pos2; 4] {
    let corners = view.quad(area);
    if view.layer_transform().is_some() {
        let rect = crate::textures::device_pixel_rect(egui::Rect::from_points(&corners), ppp);
        [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()]
    } else {
        corners
    }
}

fn visible_region(rect: DocRect, scale: f64) -> Region {
    let lim = i32::MAX as f64 / 4.0;
    let (x, y) = ((rect.x0 * scale).floor().clamp(-lim, lim), (rect.y0 * scale).floor().clamp(-lim, lim));
    Region {
        x: x as i32,
        y: y as i32,
        w: ((rect.x1 * scale).ceil() - x).clamp(1.0, u32::MAX as f64) as u32,
        h: ((rect.y1 * scale).ceil() - y).clamp(1.0, u32::MAX as f64) as u32,
    }
}

/// Cuts `r` to the texture limit, keeping as much of `visible` as fits.
fn fit_texture(mut r: Region, visible: Region, max: u32) -> Region {
    fn axis(start: &mut i32, len: &mut u32, vis: i32, max: u32) {
        if *len > max {
            let hi = *start as i64 + (*len - max) as i64;
            *start = (vis as i64).clamp(*start as i64, hi) as i32;
            *len = max;
        }
    }
    axis(&mut r.x, &mut r.w, visible.x, max);
    axis(&mut r.y, &mut r.h, visible.y, max);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_engine::Session;
    use egui_kittest::Harness;
    use serde_json::json;

    #[test]
    fn canvas_textures_stay_within_the_texture_limit() {
        let ctx = egui::Context::default();
        ctx.input_mut(|i| i.max_texture_side = 2048);
        let limit = crate::textures::max_side(&ctx);
        let r = Region { x: -100, y: -50, w: 5000, h: 1000 };
        let visible = Region { x: 300, y: 0, w: 800, h: 600 };
        let far = Region { x: 4800, ..visible };
        // Transpose the cases so the pasteboard offset and both ends are checked on both axes.
        let transpose = |r: Region| Region { x: r.y, y: r.x, w: r.h, h: r.w };
        for (r, visible, far) in [(r, visible, far), (transpose(r), transpose(visible), transpose(far))] {
            let cut = fit_texture(r, visible, limit);
            assert!(r.contains(&cut) && cut.w <= limit && cut.h <= limit);
            assert!(cut.contains(&visible));
            if r.w > limit {
                assert_eq!(cut.x, visible.x);
                assert_eq!((cut.y, cut.h), (r.y, r.h));
            } else {
                assert_eq!(cut.y, visible.y);
                assert_eq!((cut.x, cut.w), (r.x, r.w));
            }
            let pinned = fit_texture(r, far, limit);
            assert!(r.contains(&pinned));
            assert_eq!(i64::from(pinned.x) + i64::from(pinned.w), i64::from(r.x) + i64::from(r.w));
            assert_eq!(i64::from(pinned.y) + i64::from(pinned.h), i64::from(r.y) + i64::from(r.h));
            assert_eq!(fit_texture(r, r, r.w.max(r.h)), r);
        }
    }

    // Original procedural fixture: two one-pixel GIF frames in a red/blue palette. Each
    // three-bit LZW stream is clear, palette index, end; no external asset is embedded.
    fn animated_picture() -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&[1, 0, 1, 0, 0x80, 0, 0, 255, 0, 0, 0, 0, 255]);
        for index in [0u8, 1] {
            bytes.extend_from_slice(&[0x21, 0xf9, 4, 0, 100, 0, 0, 0]);
            bytes.extend_from_slice(&[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
            bytes.extend_from_slice(&[2, 2, 0x44 | (index << 3), 1, 0]);
        }
        bytes.push(0x3b);
        bytes
    }

    fn one_render(h: &mut Harness<'_, SlideApp>, command: &str, params: serde_json::Value) -> Result<(), String> {
        let before = h.state().picture.canvas_renders;
        h.state_mut().run(command, params)?;
        h.run_steps(1);
        assert_eq!(h.state().picture.canvas_renders, before + 1, "{command} invalidates once, including a second pass");
        h.run_steps(1);
        assert_eq!(h.state().picture.canvas_renders, before + 1, "{command} settles without another render");
        Ok(())
    }

    #[test]
    fn the_picture_renders_again_only_when_its_revision_changes() -> Result<(), Box<dyn std::error::Error>> {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let inserted = session.execute(
            "insert.picture",
            &json!({"name": "revision.gif", "data": deckcraft_engine::cmd::base64_encode(&animated_picture()), "rect": [40, 40, 80, 80]}),
        )?;
        let gif = inserted["id"].clone();
        session.execute("media.gifPlay", &json!({"id": gif, "play": false}))?;
        let mut h = crate::test_harness::harness_with(
            session,
            crate::Services::default(),
            Harness::builder().with_size(egui::vec2(1200.0, 800.0)).with_step_dt(0.05),
            |_| {},
        );
        h.run_steps(3);
        h.ctx.on_end_pass(
            "picture-revision-second-pass",
            Arc::new(|ui| {
                if ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("exercise picture reuse in the same frame");
                }
            }),
        );
        let before = h.state().picture.canvas_renders;
        let render_ms = h.state().picture.last_render_ms;
        h.run_steps(2);
        assert!(h.state().picture.region.is_some(), "the app's canvas showed a picture");
        assert_eq!(h.state().picture.canvas_renders, before, "idle passes reuse the picture");
        assert_eq!(h.state().picture.last_render_ms, render_ms, "idle passes retain the last render's timing");

        one_render(&mut h, "shape.insert", json!({"preset": "rect", "rect": [200, 200, 120, 80]}))?;
        one_render(&mut h, "view.grayscale", json!({"on": true}))?;
        one_render(&mut h, "view.zoom", json!({"percent": 125}))?;

        h.state_mut().run("media.gifPlay", json!({"id": gif, "play": true}))?;
        let before = h.state().picture.canvas_renders;
        // The host clock, reached through app logic and the picture path, chooses the frame.
        for _ in 0..30 {
            h.run_steps(1);
            if h.state().picture.canvas_renders > before {
                break;
            }
        }
        assert_eq!(h.state().picture.canvas_renders, before + 1, "a GIF frame invalidates once across both passes");
        h.state_mut().run("media.gifPlay", json!({"id": gif, "play": false}))?;
        h.run_steps(2);
        let paused = h.state().picture.canvas_renders;
        h.run_steps(2);
        assert_eq!(h.state().picture.canvas_renders, paused, "a held GIF frame reuses the picture");

        h.state_mut().run("animation.set", json!({"effect": "fade", "duration": 10000}))?;
        h.run_steps(2);
        let before = h.state().picture.canvas_renders;
        h.state_mut().run("animation.preview", json!({"on": true}))?;
        h.run_steps(1);
        assert_eq!(h.state().picture.canvas_renders, before + 1, "preview at zero differs from rest");
        h.run_steps(1);
        assert_eq!(h.state().picture.canvas_renders, before + 2, "the next preview frame renders once");
        one_render(&mut h, "animation.preview", json!({"on": false}))?;
        Ok(())
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn pasteboard_copy_restores_outside_slide_only() {
        let mut skipped = deckcraft_render::Image { width: 3, height: 2, pixels: vec![0; 3 * 2 * 4] };
        let mut full = vec![0u8; 3 * 2 * 4];
        for (i, px) in full.chunks_mut(4).enumerate() {
            px[0] = i as u8 + 1;
        }
        let full = deckcraft_render::Image { width: 3, height: 2, pixels: full };
        copy_pasteboard_from_full(&mut skipped, &full, Region { x: -1, y: 0, w: 3, h: 2 }, (2, 1));
        // Slide covers abs x 0..2 and y 0..1; only (-1,0), (2,0), (-1,1), (2,1) are pasteboard.
        for (i, px) in skipped.pixels.chunks(4).enumerate() {
            let (col, row) = (i % 3, i / 3);
            let ax = -1 + col as i32;
            let inside = (0..2).contains(&ax) && row == 0;
            assert_eq!(px[0], if inside { 0 } else { i as u8 + 1 }, "pixel {i}");
        }
    }
}
