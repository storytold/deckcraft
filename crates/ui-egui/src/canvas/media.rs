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

/// Appends live video frames and Cameo camera frames in slide stack order, each followed by the
/// overlay of the static shapes stacked strictly above it, masked to that frame: outside the live
/// frames the base slide already draws the same shapes, and each region of the overlay is painted
/// once by the topmost live frame covering it.
pub(crate) fn show_frames(app: &mut SlideApp, ui: &mut Ui, space: &CanvasSpace) {
    let Some((uid, doc, slide, target)) = app.session.active().map(|d| (d.uid, d.doc.clone(), d.selection.slide, d.selection.target)) else { return };
    if target != Target::Slides {
        return;
    }
    let anim = app.anim_preview_draw();
    let cameos = crate::camera::preview_layers(app, ui.ctx(), &space.view);
    let cameo_ids: Vec<deckcraft_model::ShapeId> = cameos.iter().map(|(id, _)| *id).collect();
    let mut cameo_layers: Vec<Vec<egui::Shape>> = cameos.into_iter().map(|(_, shapes)| shapes).collect();
    let mut videos: Vec<(
        deckcraft_model::ShapeId,
        deckcraft_geom::Xfrm,
        deckcraft_model::MediaClip,
        Rect,
        Option<[f64; 4]>,
        f64,
        Option<crate::media::CameoPlacement>,
    )> = Vec::new();
    if app.media.any_active() {
        for m in crate::media::slide_media(&doc, slide) {
            let id = m.id;
            if m.clip.video && app.media.texture_in(uid, id).is_some() {
                let recorded = crate::media::is_recorded_cameo(&doc, slide, id);
                let state = anim.as_ref().and_then(|(timeline, time)| {
                    recorded.then(|| crate::camera::effective_shape_state(timeline, &doc.slides[slide].shapes, id, *time))
                });
                let opacity = state.as_ref().map_or(1.0, |state| if state.visible { state.opacity } else { 0.0 });
                if opacity <= 0.0 {
                    continue;
                }
                let reveal = state.as_ref().and_then(|state| state.clip);
                let default = deckcraft_render::ShapeState::default();
                let animated = crate::media::animated_affine(m.affine, m.local, state.as_ref().unwrap_or(&default));
                let cameo = recorded.then(|| crate::media::CameoPlacement {
                    screen: space.view.affine() * animated,
                    size: m.local,
                    slide: m.grouped.then_some(animated),
                });
                let rect = if let Some(cameo) = &cameo { cameo.screen_rect() } else { screen_rect(space, &m.xfrm) };
                videos.push((id, m.xfrm, m.clip, rect, reveal, opacity, cameo));
            }
        }
    }
    let Some(slide_shapes) = doc.slides.get(slide).map(|s| s.shapes.as_slice()) else { return };
    let mut paint: Vec<deckcraft_model::ShapeId> = Vec::new();
    for shape in slide_shapes {
        deckcraft_model::walk(std::slice::from_ref(shape), &mut |sh, _| paint.push(sh.id));
    }
    let order = |id: deckcraft_model::ShapeId| paint.iter().position(|&x| x == id).unwrap_or(usize::MAX);
    let mut layers: Vec<(usize, bool, usize)> =
        (0..videos.len()).map(|i| (order(videos[i].0), false, i)).chain((0..cameo_layers.len()).map(|i| (order(cameo_ids[i]), true, i))).collect();
    layers.sort();
    let live_ids: Vec<deckcraft_model::ShapeId> =
        layers.iter().map(|(_, is_cameo, i)| if *is_cameo { cameo_ids[*i] } else { videos[*i].0 }).collect();
    let corner = |x: f64, y: f64| space.view.to_screen(craft::behavior::kurbo::Point::new(x, y));
    let slide_rect = Rect::from_min_max(corner(0.0, 0.0), corner(doc.slide_size.width, doc.slide_size.height));
    let mut shapes = Vec::new();
    for (_, is_cameo, i) in layers.iter() {
        let mut meshes = Vec::new();
        let mut rects = Vec::new();
        let target = if *is_cameo {
            let layer = std::mem::take(&mut cameo_layers[*i]);
            if let Some(mask) = crate::camera::mask_of(&layer) {
                meshes.push(mask);
            }
            shapes.extend(layer);
            cameo_ids[*i]
        } else {
            let (id, x, clip, rect, reveal, opacity, cameo) = &videos[*i];
            // A recording inside a group with a reveal clip follows the group's clip like the
            // poster renderer and the live preview.
            let ancestor_quads = match (cameo.is_some(), anim.as_ref()) {
                (true, Some((tl, time))) => crate::camera::ancestor_reveal_quads(&doc.slides[slide].shapes, *id, tl, *time, &space.view),
                _ => Some(Vec::new()),
            };
            if let Some(ancestor_quads) = ancestor_quads {
                let clip_mesh = |mut mesh: egui::Mesh| -> egui::Mesh {
                    for quad in &ancestor_quads {
                        mesh = crate::media::clip_mesh_to_quad(&mesh, *quad);
                        if mesh.is_empty() {
                            break;
                        }
                    }
                    mesh
                };
                let clip_to_ancestors = |mut shapes: Vec<egui::Shape>| -> Vec<egui::Shape> {
                    for quad in &ancestor_quads {
                        shapes = shapes
                            .into_iter()
                            .filter_map(|shape| match shape {
                                egui::Shape::Mesh(mesh) => {
                                    let clipped = crate::media::clip_mesh_to_quad(&mesh, *quad);
                                    (!clipped.is_empty()).then(|| egui::Shape::mesh(clipped))
                                }
                                other => Some(other),
                            })
                            .collect();
                        if shapes.is_empty() {
                            break;
                        }
                    }
                    shapes
                };
                let mut frame = Vec::new();
                if crate::media::paint_clip_clipped(&mut frame, &app.media, &doc, slide, *id, (uid, *x, *rect, *cameo), clip, *reveal) {
                    frame = clip_to_ancestors(frame);
                    if !frame.is_empty() {
                        if let Some(mask) = cameo.and_then(|c| crate::media::cameo_clip_mask_clipped(&doc, slide, *id, c, clip.crop, *reveal)) {
                            let mask = clip_mesh(mask);
                            if !mask.is_empty() {
                                meshes.push(mask);
                            }
                        } else {
                            rects.push(*rect);
                        }
                        if *opacity < 1.0 {
                            for shape in &mut frame {
                                if let egui::Shape::Mesh(mesh) = shape {
                                    let mut faded = mesh.as_ref().clone();
                                    for vertex in &mut faded.vertices {
                                        let f = *opacity as f32;
                                        vertex.color = egui::Color32::from_rgba_premultiplied(
                                            (vertex.color.r() as f32 * f).round() as u8,
                                            (vertex.color.g() as f32 * f).round() as u8,
                                            (vertex.color.b() as f32 * f).round() as u8,
                                            (vertex.color.a() as f32 * f).round() as u8,
                                        );
                                    }
                                    *shape = egui::Shape::mesh(faded);
                                }
                            }
                        }
                        shapes.extend(frame);
                    }
                }
            }
            *id
        };
        if let Some(skip) = crate::show::render::overlay_skip(&doc, slide, &live_ids, target)
            && let Some(texture) = crate::camera::overlay_for(app, &space.view, ui.ctx(), &skip)
            && let Some(over) =
                crate::camera::masked_overlay(texture.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), &meshes, &rects, slide_rect)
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
    // A recorded Cameo plays in its picture frame but has no media bar of its own: it is edited
    // through the Camera Format tab, not the media control bar.
    let media: Vec<_> = crate::media::slide_media(&d.doc, d.selection.slide)
        .into_iter()
        .filter(|m| !crate::media::is_recorded_cameo(&d.doc, d.selection.slide, m.id))
        .collect();
    let pick = media.iter().find(|m| d.selection.shapes.len() == 1 && d.selection.shapes[0] == m.id).or_else(|| {
        media.iter().find(|m| {
            let r = screen_rect(space, &m.xfrm);
            app.media.status_in(d.uid, m.id).is_some() || pointer.is_some_and(|p| r.expand2(vec2(0.0, 40.0)).contains(p))
        })
    });
    let Some(pick) = pick.cloned() else { return };
    let (id, x, clip) = (pick.id, pick.xfrm, pick.clip);
    let Some(shape) = d.doc.slides[d.selection.slide].shape(id) else { return };
    let name = shape.name.clone();
    let (uid, doc) = (d.uid, d.doc.clone());
    let r = screen_rect(space, &x);
    let width = r.width().max(230.0);
    let top = r.max.y + 6.0;
    let room = Rect::from_min_size(pos2(r.center().x - width / 2.0, top), vec2(width, (space.view.rect.max.y - top).max(0.0)));
    let status = app.media.status_in(uid, id);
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
    let slide_id = doc.slides.get(d.selection.slide).map(|s| s.id);
    if toggle {
        app.media.toggle(uid, &doc, id, &clip, crate::media::Owner::Editor);
        if let Some(slide_id) = slide_id {
            app.media.mark_voice_slide_in(uid, id, slide_id);
        }
    }
    if let Some(dt) = nudge {
        app.media.seek(uid, &doc, id, &clip, (position + dt).max(0.0), crate::media::Owner::Editor);
        if let Some(slide_id) = slide_id {
            app.media.mark_voice_slide_in(uid, id, slide_id);
        }
    }
    if let Some(t) = seek {
        app.media.seek(uid, &doc, id, &clip, t, crate::media::Owner::Editor);
        if let Some(slide_id) = slide_id {
            app.media.mark_voice_slide_in(uid, id, slide_id);
        }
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
