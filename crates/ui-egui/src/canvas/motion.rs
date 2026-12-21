//! The track a selected shape's keyframes effect moves it along, drawn over the slide so its
//! place at every moment shows: the path through the keyframes and a mark at each of them.
//! A mark can be dragged, or focused (click or Tab) and nudged with the arrow keys, to move
//! where the shape is at that keyframe.

use craft::behavior::kurbo::{Point, Vec2};
use craft::ui::canvas::CanvasSpace;
use craft::ui::primitives::{HandleShape, PaintShape, StrokeWidth};
use deckcraft_model::anim::{KEYFRAMES_EFFECT, Keyframe};
use serde_json::json;

use super::handles::paint_handle;
use crate::SlideApp;

/// Samples between two keyframes: enough for eased segments to read as curves.
const PER_SEGMENT: usize = 24;
/// Side of the square a keyframe mark can be grabbed by, in screen points.
const GRAB: f32 = 14.0;
/// An arrow key moves a mark this far (in slide points); with Shift, ten times as far.
const NUDGE: f64 = 1.0;

/// One keyframes effect of a selected shape: its place in the slide's list, keys and centre.
struct Track {
    index: usize,
    keys: Vec<Keyframe>,
    centre: Point,
}

pub(crate) fn show(app: &mut SlideApp, ui: &mut egui::Ui, space: &CanvasSpace) {
    // Marks of an earlier pass must not keep taking presses once they are gone.
    app.anim_pane.keys.marks.clear();
    // One drag at a time: which mark, and how far it has gone (slide points).
    let drag_id = ui.scope_id().with("keyframe-mark-drag");
    let drag: Option<(egui::Id, Vec2)> = ui.data(|d| d.get_temp(drag_id));
    if !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
        // Let go with the mark gone (another slide, the shape deselected): nothing to keep.
        ui.data_mut(|d| d.remove::<(egui::Id, Vec2)>(drag_id));
    }
    let Some(st) = app.session.active() else { return };
    let slide_no = st.selection.slide;
    let Some(slide) = st.current_slide() else { return };
    let tracks: Vec<Track> = slide
        .animations
        .iter()
        .enumerate()
        .filter(|(_, a)| a.effect == KEYFRAMES_EFFECT && st.selection.shapes.contains(&a.shape))
        .filter_map(|(index, a)| {
            let sh = st.shape(a.shape)?;
            let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
            // The track follows the shape's centre; offsets are slide points.
            Some(Track { index, keys: a.keyframes.clone(), centre: x.affine() * Point::new(x.w / 2.0, x.h / 2.0) })
        })
        .collect();
    let mut commands = Vec::new();
    let mut marks = Vec::new();
    let mut stand = None;
    for t in tracks {
        let at = |(dx, dy): (f64, f64)| space.view.to_screen(Point::new(t.centre.x + dx, t.centre.y + dy));
        let mut keys = t.keys.clone();
        let mut active = None;
        for (i, k) in t.keys.iter().enumerate() {
            let id = ui.scope_id().with(("keyframe-mark", slide_no, t.index, k.at_ms));
            let rect = egui::Rect::from_center_size(at((k.x, k.y)), egui::vec2(GRAB, GRAB));
            let label = format!("{} {:.2} s ({} {})", tl!("Keyframe at"), f64::from(k.at_ms) / 1000.0, tl!("effect"), t.index + 1);
            marks.push(rect);
            let r = ui.interact(rect, id, egui::Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Move);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
            if r.clicked() || r.drag_started() {
                r.request_focus();
                // Like the timeline: picking a keyframe shows the slide at that moment.
                stand = Some((t.index, k.at_ms));
            }
            // The drag so far, in slide points, shown on the track until it is let go.
            let mut moved: Vec2 = drag.filter(|(of, _)| *of == id).map(|(_, v)| v).unwrap_or_default();
            if r.dragged() {
                let d = space.view.unmap_vec(r.drag_delta());
                moved += Vec2::new(d.x, d.y);
                ui.data_mut(|data| data.insert_temp(drag_id, (id, moved)));
            }
            let mut commit = r.drag_stopped().then_some(moved);
            if r.drag_stopped() {
                ui.data_mut(|data| data.remove::<(egui::Id, Vec2)>(drag_id));
            }
            if r.has_focus() {
                // The arrows nudge the mark instead of moving focus to another control.
                let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(id, arrows));
                for (key, dir) in [
                    (egui::Key::ArrowLeft, Vec2::new(-1.0, 0.0)),
                    (egui::Key::ArrowRight, Vec2::new(1.0, 0.0)),
                    (egui::Key::ArrowUp, Vec2::new(0.0, -1.0)),
                    (egui::Key::ArrowDown, Vec2::new(0.0, 1.0)),
                ] {
                    // Shift first: a plain match would also take a Shift press.
                    for (mods, step) in [(egui::Modifiers::SHIFT, NUDGE * 10.0), (egui::Modifiers::NONE, NUDGE)] {
                        if ui.input_mut(|input| input.consume_key(mods, key)) {
                            commit = Some(commit.unwrap_or_default() + dir * step);
                        }
                    }
                }
            }
            if let Some(m) = commit.filter(|m| m.x != 0.0 || m.y != 0.0) {
                commands.push(json!({"index": t.index, "at": k.at_ms, "x": k.x + m.x, "y": k.y + m.y}));
            }
            if let Some(shown) = keys.get_mut(i) {
                shown.x += moved.x;
                shown.y += moved.y;
            }
            if r.has_focus() || r.dragged() {
                active = Some(i);
            }
        }
        let track: Vec<egui::Pos2> = deckcraft_anim::keyframe_track(&keys, PER_SEGMENT).into_iter().map(at).collect();
        space.paint_overlay(ui, |draw, style| {
            let line = draw.role(|c| c.overlay.line);
            if track.len() > 1 {
                draw.stroke(&PaintShape::Path(track.clone()), StrokeWidth::Thin, line);
            }
            for (i, k) in keys.iter().enumerate() {
                paint_handle(draw, style, HandleShape::Square, at((k.x, k.y)), active == Some(i), false);
            }
        });
    }
    app.anim_pane.keys.marks = marks;
    if let Some((index, ms)) = stand {
        crate::panels::keyframes::stand_on(app, index, ms);
    }
    for p in commands {
        if let Err(e) = app.run("animation.keyframe", p) {
            app.notify(e);
        }
    }
}
