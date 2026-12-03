//! The track a selected shape's keyframes effect moves it along, drawn over the slide so its
//! place at every moment shows: the path through the keyframes and a mark at each of them.

use craft::behavior::kurbo::Point;
use craft::ui::canvas::CanvasSpace;
use craft::ui::primitives::{HandleShape, PaintShape, StrokeWidth};
use deckcraft_model::anim::KEYFRAMES_EFFECT;

use super::handles::paint_handle;
use crate::SlideApp;

/// Samples between two keyframes: enough for eased segments to read as curves.
const PER_SEGMENT: usize = 24;

pub(crate) fn show(app: &SlideApp, ui: &mut egui::Ui, space: &CanvasSpace) {
    let Some(st) = app.session.active() else { return };
    let Some(slide) = st.current_slide() else { return };
    for a in slide.animations.iter().filter(|a| a.effect == KEYFRAMES_EFFECT && st.selection.shapes.contains(&a.shape)) {
        let Some(sh) = st.shape(a.shape) else { continue };
        let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
        // The track follows the shape's centre; offsets are slide points.
        let centre = x.affine() * Point::new(x.w / 2.0, x.h / 2.0);
        let at = |(dx, dy): (f64, f64)| space.view.to_screen(Point::new(centre.x + dx, centre.y + dy));
        let track: Vec<egui::Pos2> = deckcraft_anim::keyframe_track(&a.keyframes, PER_SEGMENT).into_iter().map(at).collect();
        space.paint_overlay(ui, |draw, style| {
            let line = draw.role(|c| c.overlay.line);
            if track.len() > 1 {
                draw.stroke(&PaintShape::Path(track.clone()), StrokeWidth::Thin, line);
            }
            for k in &a.keyframes {
                paint_handle(draw, style, HandleShape::Square, at((k.x, k.y)), false, true);
            }
        });
    }
}
