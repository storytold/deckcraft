//! The current Find result is a paint-only overlay. The dialog owns its lifetime.

use craft::behavior::geometry::quad::BoxState;
use craft::ui::canvas::CanvasSpace;
use craft::ui::primitives::{PaintShape, StrokeWidth};
use deckcraft_engine::cmd::{text, xfrm_of};
use deckcraft_engine::{DocState, TextSel};
use deckcraft_geom::Affine;
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{RunKind, TextBody};
use deckcraft_model::{ShapeKind, Table};
use deckcraft_text::{Pos, TextLayout};
use egui::Ui;

use crate::SlideApp;

pub(super) fn show(app: &SlideApp, ui: &mut Ui, space: &CanvasSpace) {
    let Some(target) = app.dialogs.find.highlighted_target(&app.session) else { return };
    let Some(state) = app.session.active() else { return };
    let Some((layout, to_slide)) = find_frame(state, target) else { return };
    let (para, start) = target.anchor;
    let (_, end) = target.caret;
    space.paint_overlay(ui, |draw, _| {
        let fill = draw.role(|c| c.state.text_selection);
        let ink = draw.role(|c| c.accent.indicator);
        for rect in layout.selection_rects(Pos { para, ch: start }, Pos { para, ch: end }) {
            let points = BoxState::from_rect(rect).quad.map(|p| space.view.to_screen(to_slide * p));
            let marker = PaintShape::Polygon(points.to_vec());
            draw.fill(&marker, fill);
            draw.stroke(&marker, StrokeWidth::Thin, ink);
        }
    });
}

/// The engine's text frame is safe for top-level, planar text whose rendered layout
/// uses the same character stream as the stored search result.
fn find_frame(state: &DocState, target: &TextSel) -> Option<(TextLayout, Affine)> {
    let shape = state.shapes().iter().find(|s| s.id == target.shape && !s.hidden)?;
    match (&shape.kind, target.cell) {
        (ShapeKind::Shape, None) => {
            let ctx = Ctx::for_slide(&state.doc, state.current_slide()?)?;
            let x = xfrm_of(&state.doc, &state.selection, shape);
            if !x.is_finite() || resolve::body(&ctx, shape).warp.is_some() || deckcraft_render::camera_turn(&ctx, shape, x.w, x.h).is_some() {
                return None;
            }
        }
        (ShapeKind::Table(table), Some(_)) if table_has_fixed_text(table) => {}
        _ => return None,
    }
    let body = text::body_of(state, target)?;
    if !has_fixed_text(body) {
        return None;
    }
    let (para, start) = target.anchor;
    let (_, end) = target.caret;
    let len: usize = body.paragraphs.get(para)?.runs.iter().map(|run| run.char_len()).sum();
    if start >= end || end > len {
        return None;
    }
    text::text_frame(state, target)
}

// Displayed field values can change wrapping and offsets. A table's other
// cells can also change the row geometry through their displayed values.
fn table_has_fixed_text(table: &Table) -> bool {
    table.rows.iter().flat_map(|row| &row.cells).all(|cell| has_fixed_text(&cell.text))
}

fn has_fixed_text(body: &TextBody) -> bool {
    body.paragraphs.iter().flat_map(|para| &para.runs).all(|run| matches!(run.kind, RunKind::Text | RunKind::Break))
}

#[cfg(test)]
mod tests;
