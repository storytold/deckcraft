use craft::behavior::{IconId, Proposal, kurbo::Point};
use craft::theme::ControlSize;
// PLAN: plan error: crates/ui-egui/Cargo.toml lacks the craft timeline feature required by cv.F22 (shell-w11).
use craft::timeline::ui::MediaControls;
use craft::ui::bars::BarBackgroundPress;
use craft::ui::buttons::IconButton;
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::{Props as _, Show as _, clicked};
use deckcraft_engine::Target;
use deckcraft_geom::Xfrm;
use deckcraft_media::PlayState;
use egui::{Rect, Ui, UiBuilder, pos2, vec2};
use serde_json::json;

use crate::SlideApp;

fn screen_rect(space: &CanvasSpace, x: &Xfrm) -> Rect {
    Rect::from_min_max(space.view.to_screen(Point::new(x.x, x.y)), space.view.to_screen(Point::new(x.x + x.w, x.y + x.h)))
}

/// The live shape ids of the editor slide `slide`, in paint order: visible Cameos and videos
/// whose texture is ready. `cameos` is the subset whose poster fill the base slide texture omits.
pub(super) fn editor_live_frames(
    app: &SlideApp,
    doc: &deckcraft_model::Presentation,
    slide: usize,
    anim: Option<(&deckcraft_anim::Timeline, f64)>,
) -> (Vec<deckcraft_model::ShapeId>, Vec<deckcraft_model::ShapeId>) {
    let cameos = crate::camera::live_cameo_ids_for_editor(app, doc, slide, anim);
    let mut videos = Vec::new();
    if app.media.any_active() {
        for (id, _, _) in crate::media::slide_media(doc, slide) {
            if app.media.texture(id).is_some() {
                videos.push(id);
            }
        }
    }
    let Some(slide_shapes) = doc.slides.get(slide).map(|s| s.shapes.as_slice()) else { return (cameos, vec![]) };
    let order = |id: deckcraft_model::ShapeId| {
        slide_shapes
            .iter()
            .position(|s| {
                let mut found = false;
                deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| found |= sh.id == id);
                found
            })
            .unwrap_or(usize::MAX)
    };
    let mut live: Vec<deckcraft_model::ShapeId> = cameos.iter().copied().chain(videos).collect();
    live.sort_by_key(|id| order(*id));
    (cameos, live)
}

/// Appends live video frames and Cameo camera frames in slide stack order, each followed by the
/// overlay of the static shapes strictly above it and below the next live layer: the base slide
/// texture omits those shapes, so each bucket paints once at its own stack position.
pub(crate) fn show_frames(app: &mut SlideApp, ui: &mut Ui, space: &CanvasSpace) {
    let Some((doc, slide, target)) = app.session.active().map(|d| (d.doc.clone(), d.selection.slide, d.selection.target)) else { return };
    if target != Target::Slides {
        return;
    }
    let cameos = crate::camera::preview_layers(app, &space.view, ui.ctx());
    let cameo_ids: Vec<deckcraft_model::ShapeId> = cameos.iter().map(|(id, _)| *id).collect();
    let mut cameo_layers: Vec<Vec<egui::Shape>> = cameos.into_iter().map(|(_, shapes)| shapes).collect();
    let mut videos: Vec<(deckcraft_model::ShapeId, deckcraft_geom::Xfrm, deckcraft_model::MediaClip, Rect)> = Vec::new();
    if app.media.any_active() {
        for (id, x, clip) in crate::media::slide_media(&doc, slide) {
            if app.media.texture(id).is_some() {
                videos.push((id, x, clip, screen_rect(space, &x)));
            }
        }
    }
    let Some(slide_shapes) = doc.slides.get(slide).map(|s| s.shapes.as_slice()) else { return };
    let order = |id: deckcraft_model::ShapeId| {
        slide_shapes
            .iter()
            .position(|s| {
                let mut found = false;
                deckcraft_model::walk(std::slice::from_ref(s), &mut |sh, _| found |= sh.id == id);
                found
            })
            .unwrap_or(usize::MAX)
    };
    let mut layers: Vec<(usize, bool, usize)> =
        (0..videos.len()).map(|i| (order(videos[i].0), false, i)).chain((0..cameo_layers.len()).map(|i| (order(cameo_ids[i]), true, i))).collect();
    layers.sort();
    let live_ids: Vec<deckcraft_model::ShapeId> =
        layers.iter().map(|(_, is_cameo, i)| if *is_cameo { cameo_ids[*i] } else { videos[*i].0 }).collect();
    let masks = crate::show::render::live_masks(&doc, slide, &live_ids);
    let corner = |x: f64, y: f64| space.view.to_screen(craft::behavior::kurbo::Point::new(x, y));
    let slide_rect = Rect::from_min_max(corner(0.0, 0.0), corner(doc.slide_size.width, doc.slide_size.height));
    let mut shapes = Vec::new();
    for (k, (_, is_cameo, i)) in layers.iter().enumerate() {
        if *is_cameo {
            let layer = std::mem::take(&mut cameo_layers[*i]);
            shapes.extend(layer);
        } else {
            let (id, _, clip, rect) = &videos[*i];
            let mut frame = Vec::new();
            if crate::media::paint_frame(&mut frame, &app.media, *id, *rect, clip.crop) {
                shapes.extend(frame);
            }
        }
        if let Some(skip) = masks.overlays.get(k).and_then(Option::as_ref)
            && let Some(texture) = crate::camera::overlay_for(app, &space.view, ui.ctx(), skip)
            && let Some(over) = crate::camera::masked_overlay(texture.id(), &[], &[slide_rect], slide_rect)
        {
            shapes.push(over);
        }
    }
    if !shapes.is_empty() {
        space.paint_picture(ui.ctx(), shapes);
    }
}

/// Hosts the selected or hovered clip's controls within the canvas clip.
pub(crate) fn show_controls(app: &mut SlideApp, ui: &mut Ui, space: &CanvasSpace) {
    let Some(d) = app.session.active() else { return };
    if d.selection.target != Target::Slides || d.selection.text.is_some() || app.session.tool.dragging() {
        return;
    }
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let media = crate::media::slide_media(&d.doc, d.selection.slide);
    let pick = media.iter().find(|(id, _, _)| d.selection.shapes.len() == 1 && d.selection.shapes[0] == *id).or_else(|| {
        media.iter().find(|(id, x, _)| {
            let r = screen_rect(space, x);
            app.media.status(*id).is_some() || pointer.is_some_and(|p| r.expand2(vec2(0.0, 40.0)).contains(p))
        })
    });
    let Some((id, x, clip)) = pick.cloned() else { return };
    let Some(shape) = d.doc.slides[d.selection.slide].shape(id) else { return };
    let name = shape.name.clone();
    let (uid, doc) = (d.uid, d.doc.clone());
    let r = screen_rect(space, &x);
    let width = r.width().max(230.0);
    let top = r.max.y + 6.0;
    let room = Rect::from_min_size(pos2(r.center().x - width / 2.0, top), vec2(width, (space.view.rect.max.y - top).max(0.0)));
    let status = app.media.status(id);
    let position = status.as_ref().map_or(clip.trim_start_ms as f64 / 1000.0, |s| s.position);
    let duration = status.as_ref().map(|s| s.duration).filter(|d| *d > 0.0).unwrap_or(clip.duration_ms as f64 / 1000.0);
    let playing = status.as_ref().is_some_and(|s| matches!(s.state, PlayState::Playing | PlayState::Loading));
    let error = status.as_ref().and_then(|s| s.error.as_ref()).map(|err| format!("No sound: {err}"));
    let (toggle, nudge, seek): (bool, Option<f64>, Option<f64>) = ui
        .scope_builder(UiBuilder::new().id_salt(("media_controls", id.0)).max_rect(room), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(space.view.rect));
            let controls = MediaControls::new(name, position, duration)
                .over_picture()
                .playing(playing)
                .trim((clip.trim_start_ms as f64 / 1000.0, duration - clip.trim_end_ms as f64 / 1000.0))
                .background_press(BarBackgroundPress::Absorb);
            let controls = if let Some(error) = error { controls.error(error) } else { controls };
            let output = controls.show(ui);
            (output.toggle, output.nudge, output.seek.value().copied())
        })
        .inner;
    // Hover is a held fact used only for visibility. Actions come from this pass's control output,
    // so a second pass with no input cannot replay a toggle, nudge or seek.
    if toggle {
        app.media.toggle(uid, &doc, id, &clip, crate::media::Owner::Editor);
    }
    if let Some(dt) = nudge {
        app.media.seek(uid, &doc, id, &clip, (position + dt).max(0.0), crate::media::Owner::Editor);
    }
    if let Some(t) = seek {
        app.media.seek(uid, &doc, id, &clip, t, crate::media::Owner::Editor);
    }
}

/// Hosts play/pause buttons on the selected GIF or GIFs under the pointer.
pub(crate) fn gif_buttons(app: &mut SlideApp, ui: &mut Ui, space: &CanvasSpace, gifs: &[crate::media::Gif]) {
    let Some(d) = app.session.active() else { return };
    if d.selection.text.is_some() || app.session.tool.dragging() {
        return;
    }
    let only = if d.selection.shapes.len() == 1 { d.selection.shapes.first().copied() } else { None };
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let mut toggle = None;
    for g in gifs {
        let r = screen_rect(space, &g.rect);
        if only != Some(g.id) && !pointer.is_some_and(|p| r.contains(p)) {
            continue;
        }
        let rect = crate::media::gif_button_rect(r);
        let mut button = IconButton::new(IconId::new(if g.paused { "play" } else { "pause" }))
            .id_salt(("gif_button", g.id.0))
            .variant(IconButton::OVER_PICTURE)
            .label(tl!(if g.paused { "Play animated GIF" } else { "Pause animated GIF" }));
        if rect.width() < button.measure_in(ui, Proposal::Ideal).x {
            button = button.size(ControlSize::Sm);
        }
        let size = button.measure_in(ui, Proposal::Ideal);
        if clicked(&button.show_at(ui, Rect::from_center_size(rect.center(), size))) {
            toggle = Some(g.id);
        }
    }
    // Only the pass receiving the activation emits a command; hover never becomes an event.
    if let Some(id) = toggle {
        let _ = app.run("media.gifPlay", json!({"id": id}));
    }
}
