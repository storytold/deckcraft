//! Floating poster navigator minimap for instant spatial orientation and jump-panning when
//! zoomed into a large poster or slide. Reuses the tiled renderer's cached overview texture at
//! zero extra render cost.

#![cfg(not(target_arch = "wasm32"))]

use craft::behavior::CanvasView;
use craft::behavior::kurbo::{Point, Rect as DocRect};
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::tiles::OverviewView;

const MAX_W: f32 = 188.0;
const MAX_H: f32 = 136.0;
const MARGIN: f32 = 22.0;
const PAD: f32 = 6.0;

/// Shows the interactive poster minimap in the bottom-right corner of the canvas when the view is
/// zoomed in enough that part of the slide lies off screen. Returns an updated [`CanvasView`] when
/// the user clicks or drags on the minimap, plus `true` if the user requested Fit-to-Window.
pub(super) fn show(
    ui: &mut Ui,
    canvas_rect: Rect,
    view: CanvasView,
    slide: DocRect,
    overview: &OverviewView,
    zoom_pct: u32,
    lang: crate::i18n::Lang,
) -> (Option<CanvasView>, bool) {
    if canvas_rect.width() < 360.0 || canvas_rect.height() < 260.0 || slide.width() <= 1.0 || slide.height() <= 1.0 {
        return (None, false);
    }
    let vis = view.visible();
    let ix0 = vis.x0.max(slide.x0);
    let iy0 = vis.y0.max(slide.y0);
    let ix1 = vis.x1.min(slide.x1);
    let iy1 = vis.y1.min(slide.y1);
    let shown_area = (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0);
    let slide_area = (slide.width() * slide.height()).max(1.0);
    // Only show when meaningfully zoomed in on the poster/slide.
    if shown_area >= slide_area * 0.88 {
        return (None, false);
    }

    let aspect = (slide.width() / slide.height()).clamp(0.25, 4.0) as f32;
    let (thumb_w, thumb_h) = if aspect >= MAX_W / MAX_H { (MAX_W, MAX_W / aspect) } else { (MAX_H * aspect, MAX_H) };
    let card_size = vec2(thumb_w + PAD * 2.0, thumb_h + PAD * 2.0 + 18.0);
    let card_min = pos2(canvas_rect.max.x - MARGIN - card_size.x, canvas_rect.max.y - MARGIN - card_size.y);
    let card_rect = Rect::from_min_size(card_min, card_size);
    let thumb_rect = Rect::from_min_size(card_min + vec2(PAD, PAD), vec2(thumb_w, thumb_h));

    let id = ui.scope_id().with("poster_minimap");
    let response = ui.interact(card_rect, id, Sense::click_and_drag());
    let accessible_name = format!("{} ({zoom_pct}%)", crate::i18n::tr(lang, "Poster minimap"));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, accessible_name.as_str()));

    let visuals = ui.visuals();
    let dark = visuals.dark_mode;
    let card_bg = if dark { Color32::from_rgba_unmultiplied(28, 30, 36, 224) } else { Color32::from_rgba_unmultiplied(248, 249, 252, 232) };
    let card_border = if dark { Color32::from_rgba_unmultiplied(255, 255, 255, 36) } else { Color32::from_rgba_unmultiplied(0, 0, 0, 38) };
    let accent = visuals.selection.bg_fill;
    let accent_stroke = Color32::from_rgb(accent.r(), accent.g(), accent.b());
    let text_col = visuals.text_color();

    let painter = ui.painter_at(canvas_rect);
    // Subtle card background and border.
    painter.rect_filled(card_rect, CornerRadius::same(8), card_bg);
    painter.rect_stroke(card_rect, CornerRadius::same(8), Stroke::new(1.0, card_border), StrokeKind::Inside);

    // Map overview texture UV so the slide fills `thumb_rect` accurately even if the overview
    // includes pasteboard extent around the slide.
    let ov_w = overview.area.width().max(1.0);
    let ov_h = overview.area.height().max(1.0);
    let u0 = ((slide.x0 - overview.area.x0) / ov_w).clamp(0.0, 1.0) as f32;
    let v0 = ((slide.y0 - overview.area.y0) / ov_h).clamp(0.0, 1.0) as f32;
    let u1 = ((slide.x1 - overview.area.x0) / ov_w).clamp(0.0, 1.0) as f32;
    let v1 = ((slide.y1 - overview.area.y0) / ov_h).clamp(0.0, 1.0) as f32;
    let uv = Rect::from_min_max(pos2(u0, v0), pos2(u1, v1));

    painter.image(overview.texture_id, thumb_rect, uv, Color32::WHITE);
    painter.rect_stroke(thumb_rect, CornerRadius::same(2), Stroke::new(1.0, card_border), StrokeKind::Outside);

    // Viewport indicator rectangle inside `thumb_rect`.
    let map_x = |dx: f64| thumb_rect.min.x + ((dx - slide.x0) / slide.width()).clamp(0.0, 1.0) as f32 * thumb_w;
    let map_y = |dy: f64| thumb_rect.min.y + ((dy - slide.y0) / slide.height()).clamp(0.0, 1.0) as f32 * thumb_h;
    let vp_rect = Rect::from_min_max(pos2(map_x(vis.x0), map_y(vis.y0)), pos2(map_x(vis.x1), map_y(vis.y1)));
    let shade = Color32::from_rgba_unmultiplied(0, 0, 0, 72);
    if vp_rect.min.y > thumb_rect.min.y {
        painter.rect_filled(Rect::from_min_max(thumb_rect.min, pos2(thumb_rect.max.x, vp_rect.min.y)), 0.0, shade);
    }
    if vp_rect.max.y < thumb_rect.max.y {
        painter.rect_filled(Rect::from_min_max(pos2(thumb_rect.min.x, vp_rect.max.y), thumb_rect.max), 0.0, shade);
    }
    if vp_rect.min.x > thumb_rect.min.x {
        painter.rect_filled(Rect::from_min_max(pos2(thumb_rect.min.x, vp_rect.min.y), pos2(vp_rect.min.x, vp_rect.max.y)), 0.0, shade);
    }
    if vp_rect.max.x < thumb_rect.max.x {
        painter.rect_filled(Rect::from_min_max(pos2(vp_rect.max.x, vp_rect.min.y), pos2(thumb_rect.max.x, vp_rect.max.y)), 0.0, shade);
    }
    painter.rect_stroke(vp_rect, CornerRadius::same(2), Stroke::new(1.75, accent_stroke), StrokeKind::Inside);

    // Footer bar: zoom readout + hint.
    let footer_y = thumb_rect.max.y + 9.0;
    painter.text(pos2(thumb_rect.min.x, footer_y), egui::Align2::LEFT_CENTER, format!("{zoom_pct}%"), egui::FontId::proportional(11.0), text_col);
    painter.text(
        pos2(thumb_rect.max.x, footer_y),
        egui::Align2::RIGHT_CENTER,
        crate::i18n::tr(lang, "Drag to pan · 2× Fit"),
        egui::FontId::proportional(10.0),
        text_col.linear_multiply(0.65),
    );

    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    if response.double_clicked() {
        return (None, true);
    }
    let active_pos: Option<Pos2> = if response.dragged() || response.clicked() { response.interact_pointer_pos() } else { None };
    if let Some(p) = active_pos {
        let nx = ((p.x - thumb_rect.min.x) / thumb_w).clamp(0.0, 1.0);
        let ny = ((p.y - thumb_rect.min.y) / thumb_h).clamp(0.0, 1.0);
        let mut next = view;
        next.center = Point::new(slide.x0 + f64::from(nx) * slide.width(), slide.y0 + f64::from(ny) * slide.height());
        return (Some(next), false);
    }
    (None, false)
}
