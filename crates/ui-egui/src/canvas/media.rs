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
use deckcraft_model::{MediaClip, ShapeId};
use egui::{Rect, Ui, UiBuilder, pos2, vec2};
use serde_json::json;

use crate::SlideApp;

fn screen_rect(space: &CanvasSpace, x: &Xfrm) -> Rect {
    Rect::from_min_max(space.view.to_screen(Point::new(x.x, x.y)), space.view.to_screen(Point::new(x.x + x.w, x.y + x.h)))
}

/// Appends live video frames to the slide picture's paint slot.
pub(crate) fn show_frames(app: &mut SlideApp, ui: &mut Ui, space: &CanvasSpace) {
    let Some(d) = app.session.active() else { return };
    if d.selection.target != Target::Slides || !app.media.any_active() {
        return;
    }
    // @rcmola 2026-12-03 (#2455): a playing frame is drawn over the faded picture, so it takes
    // Isolate's fade too (`slide_media` lists top-level shapes, the ids the fade lists).
    let fade = super::canvas_fade(app);
    // @rcmola 2026-12-03 (#2455): `faded_frames` hides the poster of every faded video this loop
    // draws a frame for; a video this loop skips must be skipped there too.
    let mut shapes = Vec::new();
    for (id, x, clip) in crate::media::slide_media(&d.doc, d.selection.slide) {
        if clip.video {
            crate::media::paint_frame(&mut shapes, &app.media, id, screen_rect(space, &x), clip.crop, fade.opacity_of(id) as f32);
        }
    }
    space.paint_picture(ui.ctx(), shapes);
}

/// The faded videos `show_frames` draws a decoded frame for: the picture leaves their poster out.
// @rcmola 2026-12-03 (#2455): a faded frame is translucent, so the poster the picture draws under
// it would show through (the opaque frame used to hide it). Same conditions as `show_frames`.
pub(crate) fn faded_frames(app: &SlideApp, fade: &super::fade::Fade) -> Vec<ShapeId> {
    let Some(d) = app.session.active() else { return vec![] };
    if fade.is_empty() || d.selection.target != Target::Slides || !app.media.any_active() {
        return vec![];
    }
    covered(fade, &crate::media::slide_media(&d.doc, d.selection.slide), |id| app.media.texture(id).is_some())
}

// @rcmola 2026-12-03 (#2455): the rule apart from the media host, so a test can give it frames.
fn covered(fade: &super::fade::Fade, media: &[(ShapeId, Xfrm, MediaClip)], has_frame: impl Fn(ShapeId) -> bool) -> Vec<ShapeId> {
    media.iter().filter(|(id, _, clip)| clip.video && fade.opacity_of(*id) < 1.0 && has_frame(*id)).map(|(id, _, _)| *id).collect()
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

// @rcmola 2026-12-03 (#2455): which posters the picture leaves out under Isolate.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::fade::Fade;

    // @rcmola 2026-12-03 (#2455): only a faded video with a decoded frame loses its poster; a
    // selected one, one with no frame yet, and audio keep theirs.
    #[test]
    fn only_a_faded_video_with_a_frame_loses_its_poster() {
        let video = MediaClip { video: true, ..Default::default() };
        let audio = MediaClip { video: false, ..Default::default() };
        let x = Xfrm::default();
        let media = [(ShapeId(1), x, video.clone()), (ShapeId(2), x, video.clone()), (ShapeId(3), x, video), (ShapeId(4), x, audio)];
        let fade = Fade::new(vec![ShapeId(1), ShapeId(3), ShapeId(4)], 0.1);
        let playing = |id: ShapeId| id != ShapeId(3);
        assert_eq!(covered(&fade, &media, playing), vec![ShapeId(1)]);
        assert!(covered(&Fade::default(), &media, playing).is_empty(), "with nothing faded every poster stays");
    }
}
