//! Tool-owned drawing previews, mapped through the current canvas space.

use craft::behavior::CanvasView;
use craft::behavior::kurbo::Point;
use craft::ui::canvas::ToolContext;
use craft::ui::canvas_controls::{Marquee, MarqueeLook, SmartGuides, SmartLine};
use craft::ui::primitives::{DataWidth, Draw, HandleShape, PaintShape, StrokeWidth};
use craft::ui::style::DataColor;
use deckcraft_engine::ToolKind;

use super::handles::paint_handle;
use crate::SlideApp;

/// Paints the active tool's held preview without consuming input or producing edits.
pub(crate) fn paint(draw: &Draw<'_>, cx: &ToolContext<'_>, app: &SlideApp) {
    if app.anim_preview_active() {
        return;
    }
    let Some(space) = cx.space() else { return };
    let Some(style) = cx.style() else { return };
    let view = &space.view;
    let tool = &app.session.tool;
    let accent = draw.role(|c| c.accent.indicator);
    let lines: Vec<SmartLine> = tool
        .guides
        .iter()
        .map(|g| {
            let (a, b) =
                if g.vertical { (Point::new(g.pos, g.from), Point::new(g.pos, g.to)) } else { (Point::new(g.from, g.pos), Point::new(g.to, g.pos)) };
            SmartLine::new(a, b).dashed()
        })
        .collect();
    // Smart guides take the accent, as a dragged guide does.
    cx.paint_smart_guides(&SmartGuides::new(&lines, &[]).color(DataColor::new(accent.egui())));
    if let Some(rect) = tool.marquee {
        cx.paint_marquee(&Marquee::rect("Selection band", rect).look(MarqueeLook::Band));
    }
    if let Some(preview) = tool.preview {
        paint_shape(draw, view, &tool.kind, preview);
    }
    let path = &tool.path_preview;
    if path.len() > 1 {
        let points = if tool.path_smooth && path.len() > 2 {
            let data = deckcraft_engine::cmd::shape::freeform_path(path, false, true);
            let outline = deckcraft_render::parse_path(&data);
            let mut points = Vec::new();
            deckcraft_geom::preset_flatten(&outline, &mut |element| match element {
                deckcraft_geom::PathEl::MoveTo(p) | deckcraft_geom::PathEl::LineTo(p) => points.push(view.to_screen(p)),
                _ => {}
            });
            points
        } else {
            path.iter().map(|p| view.to_screen(*p)).collect()
        };
        draw.stroke(&PaintShape::Path(points), StrokeWidth::Medium, accent);
        if tool.path_closing
            && let Some(first) = path.first()
        {
            paint_handle(draw, style, HandleShape::Circle, view.to_screen(*first), true, false);
        }
    }
    for site in &tool.sites {
        paint_handle(draw, style, HandleShape::Circle, view.to_screen(*site), false, false);
    }
    if let Some(glue) = tool.glue {
        paint_handle(draw, style, HandleShape::Circle, view.to_screen(glue), true, false);
    }
    if tool.ink_preview.len() > 1
        && let ToolKind::Ink { color, width, mode } = &tool.kind
    {
        let points = &tool.ink_preview;
        let legacy = deckcraft_engine::model::ink_pressure_is_legacy(points);
        #[expect(clippy::disallowed_methods, reason = "a document colour, not chrome: no theme token names it")]
        let color = DataColor::new(egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a));
        let stroke = |draw: &Draw<'_>| {
            if legacy || mode == "highlighter" {
                // One translucent path avoids dark joints where highlighter segments meet.
                let path = points.iter().map(|(x, y, _)| view.to_screen(Point::new(*x, *y))).collect();
                draw.stroke(&PaintShape::Path(path), DataWidth::points((*width * view.zoom.abs()).max(1.0) as f32), color);
            } else {
                for pair in points.windows(2) {
                    let [a, b] = pair else { continue };
                    let wa = deckcraft_engine::model::ink_sample_width(*width, a.2, legacy);
                    let wb = deckcraft_engine::model::ink_sample_width(*width, b.2, legacy);
                    let width = ((wa + wb) * 0.5 * view.zoom.abs()).max(1.0) as f32;
                    let path = vec![view.to_screen(Point::new(a.0, a.1)), view.to_screen(Point::new(b.0, b.1))];
                    draw.stroke(&PaintShape::Path(path), DataWidth::points(width), color);
                }
            }
        };
        if mode == "highlighter" {
            draw.faded(0.45, stroke);
        } else {
            stroke(draw);
        }
    }
}

fn paint_shape(draw: &Draw<'_>, view: &CanvasView, tool: &ToolKind, x: deckcraft_geom::Xfrm) {
    let preset = match tool {
        ToolKind::Shape { preset } => preset.as_str(),
        _ => "rect",
    };
    let accent = draw.role(|c| c.accent.indicator);
    let diagonal = || {
        let a = x.affine();
        PaintShape::Path(vec![view.to_screen(a * Point::ZERO), view.to_screen(a * Point::new(x.w, x.h))])
    };
    if preset == deckcraft_engine::tools::DRAW_TABLE {
        if x.w < 0.5 || x.h < 0.5 {
            draw.stroke(&diagonal(), StrokeWidth::Medium, accent);
        } else {
            let rect = craft::behavior::kurbo::Rect::new(x.x, x.y, x.x + x.w, x.y + x.h);
            draw.stroke(&PaintShape::Polygon(view.quad(rect).to_vec()), StrokeWidth::Thin, accent);
        }
        return;
    }
    if deckcraft_geom::preset::is_line_like(preset) {
        draw.stroke(&diagonal(), StrokeWidth::Medium, accent);
        return;
    }
    let rect = egui::Rect::from_two_pos(view.to_screen(Point::new(x.x, x.y)), view.to_screen(Point::new(x.x + x.w, x.y + x.h)));
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    for points in crate::ribbon::preset_outline(rect, preset) {
        let shape = PaintShape::Polygon(points);
        draw.faded(0.25, |draw| draw.fill(&shape, accent));
        draw.stroke(&shape, StrokeWidth::Medium, accent);
    }
}
