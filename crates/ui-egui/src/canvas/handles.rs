//! Selection decoration; engine pointer gestures own every document edit.

use craft::behavior::geometry::quad::{BoxAllow, BoxRules, BoxState};
use craft::behavior::kurbo::{Point, Rect};
use craft::draw::ui::transform::TransformReach;
use craft::draw::ui::{AdjustHandles, BoxLook, RotateZone, TransformBox};
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::primitives::{Draw, HandleShape, PaintShape, StrokeWidth};
use craft::ui::style::{Flags, State, StateSet, StyleCx};
use deckcraft_geom::Xfrm;
use egui::{Color32, Pos2, Stroke, pos2};

use crate::SlideApp;

/// Shows selection controls and table-cell highlights in the canvas's current view.
pub(crate) fn show(app: &mut SlideApp, ui: &mut egui::Ui, space: &CanvasSpace) {
    if app.session.active().is_none_or(|st| app.session.tool.cropping(st).is_none()) {
        forget_crop_ghost(ui.ctx());
    }
    if app.anim_preview_active() {
        return;
    }
    let Some(st) = app.session.active() else { return };
    let editing = st.selection.text.as_ref();
    for id in &st.selection.shapes {
        let Some(sh) = st.shape(*id) else { continue };
        let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
        let a = x.affine();
        if sh.is_line() {
            let glued = match &sh.kind {
                deckcraft_model::ShapeKind::Connector { start, end, .. } => [start.is_some(), end.is_some()],
                _ => [false, false],
            };
            space.paint_overlay(ui, |draw, style| {
                for (point, glued) in [Point::ZERO, Point::new(x.w, x.h)].into_iter().zip(glued) {
                    paint_handle(draw, style, HandleShape::Circle, space.view.to_screen(a * point), glued, sh.locked);
                }
            });
            continue;
        }
        if app.session.tool.cropping(st) == Some(sh.id)
            && let deckcraft_model::ShapeKind::Picture { fill } = &sh.kind
        {
            crop_overlay(ui, &st.doc, space, &x, fill);
            continue;
        }
        if app.session.tool.editing_points(st) == Some(sh.id) {
            space.paint_overlay(ui, |draw, style| {
                let line = draw.role(|c| c.overlay.line);
                if let Some((path, index)) = app.session.tool.edit_vertex
                    && let Some((hin, hout, vertex)) = deckcraft_engine::cmd::points::slide_handles(&st.doc, &st.selection, sh, path, index)
                {
                    for h in [hin, hout].into_iter().flatten() {
                        let at = space.view.to_screen(h);
                        draw.stroke(&PaintShape::Path(vec![space.view.to_screen(vertex), at]), StrokeWidth::Thin, line);
                        paint_handle(draw, style, HandleShape::Square, at, false, sh.locked);
                    }
                }
                for (path, vertices) in deckcraft_engine::cmd::points::slide_vertices(&st.doc, &st.selection, sh).into_iter().enumerate() {
                    for (index, point) in vertices.into_iter().enumerate() {
                        let selected = app.session.tool.edit_vertex == Some((path, index));
                        paint_handle(draw, style, HandleShape::Square, space.view.to_screen(point), selected, sh.locked);
                    }
                }
            });
            continue;
        }
        let Some((_, control)) = selection_box(st, sh) else { continue };
        control.id(ui.scope_id().with(("selection", *id))).show_at(ui, space.view.rect);
        if !sh.locked {
            let geometry = deckcraft_render::shape_geometry(sh, x.w, x.h);
            let mut points: Vec<Point> = geometry.handles.iter().map(|h| a * h.pos).collect();
            points.extend(deckcraft_engine::tools::wordart_handles(&st.doc, &st.selection, sh, x.w, x.h).into_iter().map(|h| a * h.pos));
            AdjustHandles::new("Adjustment points", &points).id(ui.scope_id().with(("adjustment_points", *id))).show_at(ui, space.view.rect);
        }
    }
    space.paint_overlay(ui, |draw, _| {
        if let Some(ts) = editing
            && let (Some((row, column)), Some(sh)) = (ts.cell, st.shape(ts.shape))
            && let Some(frame) = deckcraft_engine::cmd::table::table_frame(st, sh)
            && let Some(cell) = frame.cell_rect(row, column)
        {
            let points = BoxState::from_rect(cell).quad.map(|p| space.view.to_screen(frame.affine * p));
            draw.stroke(&PaintShape::Polygon(points.to_vec()), StrokeWidth::Medium, draw.role(|c| c.accent.solid));
        }
        if let Some((id, ..)) = st.selection.cells
            && editing.is_none()
            && let Some(sh) = st.shape(id)
            && let deckcraft_model::ShapeKind::Table(table) = &sh.kind
            && let Some(frame) = deckcraft_engine::cmd::table::table_frame(st, sh)
        {
            use deckcraft_engine::cmd::table::{in_range, selected_range};
            let range = selected_range(st.selection.cells, id, table);
            for (_, _, cell) in frame.cells.iter().filter(|(r, c, _)| range.is_some() && in_range(range, *r, *c)) {
                let points = BoxState::from_rect(*cell).quad.map(|p| space.view.to_screen(frame.affine * p));
                draw.fill(&PaintShape::Polygon(points.to_vec()), draw.role(|c| c.state.text_selection));
            }
        }
    });
}

fn editing_shape(st: &deckcraft_engine::DocState, sh: &deckcraft_model::Shape) -> bool {
    st.selection.text.as_ref().is_some_and(|e| e.shape == sh.id && !e.notes)
}

/// Builds the displayed selection box and its state for canonical transform hit queries.
pub(super) fn selection_box(st: &deckcraft_engine::DocState, sh: &deckcraft_model::Shape) -> Option<(BoxState, TransformBox<'static>)> {
    let editing = editing_shape(st, sh);
    if sh.is_line() || (editing && st.selection.shapes.len() != 1) {
        return None;
    }
    let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
    let a = x.affine();
    let start = Rect::new(0.0, 0.0, x.w, x.h);
    let state = BoxState::new(BoxState::from_rect(start).quad.map(|q| a * q), a * start.center());
    let rules = BoxRules::default().with_allow(BoxAllow::new(!sh.locked && !editing, false, false));
    // Shown boxes declare no gesture parts: the engine is the sole owner of transforms.
    let control = TransformBox::new(tl!("Selection"), Bind::given(state), start, 0.0)
        .reach(TransformReach::Shown)
        .rotate_zone(if editing { RotateZone::Band } else { RotateZone::Handle })
        .look(if editing { BoxLook::DocumentEditing } else { BoxLook::Document })
        .reference_point(false)
        .rules(rules)
        .enabled(!sh.locked);
    Some((state, control))
}

/// Paints engine-owned points with the selection box's handle look and state.
pub(super) fn paint_handle(draw: &Draw<'_>, style: &StyleCx<'_>, shape: HandleShape, at: egui::Pos2, selected: bool, locked: bool) {
    let look = BoxLook::Document.handle_look(style);
    let mut state = StateSet::default();
    state.flags.set(Flags::SELECTED, selected);
    if locked {
        state.state = State::Disabled;
    }
    // PLAN: assumed Draw::handle(&self, look: &HandleLook, shape: HandleShape, center: egui::Pos2, state: &StateSet) (canvas-w4)
    draw.handle(&look, shape, at, &state);
}

/// Crop mode, as in PowerPoint: the part of the picture outside its box shows faded with round
/// handles at its edges (they scale it), and the box carries black crop marks.
fn crop_overlay(ui: &egui::Ui, doc: &deckcraft_model::Presentation, space: &CanvasSpace, x: &Xfrm, fill: &deckcraft_model::style::PictureFill) {
    use deckcraft_engine::cmd::crop;
    let ctx = ui.ctx();
    let painter = &ui.painter().with_clip_rect(space.view.rect);
    let xf = &space.view;
    let t = &ui.visuals().selection;
    let a = x.affine();
    let to = |q: Point| xf.to_screen(a * q);
    let frame = deckcraft_geom::Rect::new(0.0, 0.0, x.w, x.h);
    if let Some(img) = crop::stretch_inset(fill).and_then(|inset| crop::image_rect(x.w, x.h, inset, fill.crop)) {
        if let Some(tex) = crop_ghost(ctx, doc, fill.media) {
            // The image outside the box, in bands above, below, left and right of it.
            let (y0, y1) = (img.y0.max(frame.y0), img.y1.min(frame.y1));
            let bands = [
                (img.x0, img.y0, img.x1, img.y1.min(frame.y0)),
                (img.x0, img.y0.max(frame.y1), img.x1, img.y1),
                (img.x0, y0, img.x1.min(frame.x0), y1),
                (img.x0.max(frame.x1), y0, img.x1, y1),
            ];
            let mut mesh = egui::Mesh::with_texture(tex.id());
            let tint = Color32::from_white_alpha(120);
            for (bx0, by0, bx1, by1) in bands {
                if bx1 - bx0 <= 1e-6 || by1 - by0 <= 1e-6 {
                    continue;
                }
                let base = mesh.vertices.len() as u32;
                for (px, py) in [(bx0, by0), (bx1, by0), (bx1, by1), (bx0, by1)] {
                    let uv = pos2(((px - img.x0) / img.width()) as f32, ((py - img.y0) / img.height()) as f32);
                    mesh.vertices.push(egui::epaint::Vertex { pos: to(Point::new(px, py)), uv, color: tint });
                }
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base, base + 2, base + 3);
            }
            painter.add(mesh);
        }
        let ic = [Point::new(img.x0, img.y0), Point::new(img.x1, img.y0), Point::new(img.x1, img.y1), Point::new(img.x0, img.y1)].map(to);
        poly(painter, ic, Stroke::new(1.0, Color32::from_gray(150)));
        for q in crop::rect_handles(img) {
            painter.circle(to(q), 4.5, ui.visuals().panel_fill, Stroke::new(1.0, t.stroke.color));
        }
    }
    let fc = [Point::new(0.0, 0.0), Point::new(x.w, 0.0), Point::new(x.w, x.h), Point::new(0.0, x.h)].map(to);
    poly(painter, fc, Stroke::new(1.0, t.stroke.color));
    // Crop marks: an L at each corner and a bar mid-side, along the box's edges.
    let dir = |q: Point, d: deckcraft_geom::Vec2| {
        let v = to(q + d) - to(q);
        if v.length() > 1e-3 { v.normalized() } else { egui::Vec2::ZERO }
    };
    let (ux, uy) = (deckcraft_geom::Vec2::new(1.0, 0.0), deckcraft_geom::Vec2::new(0.0, 1.0));
    let len = 12.0;
    for (i, q) in crop::rect_handles(frame).into_iter().enumerate() {
        let c = to(q);
        let arms: Vec<(Pos2, Pos2)> = match i {
            0 => vec![(c, c + dir(q, ux) * len), (c, c + dir(q, uy) * len)],
            2 => vec![(c, c + dir(q, -ux) * len), (c, c + dir(q, uy) * len)],
            4 => vec![(c, c + dir(q, -ux) * len), (c, c + dir(q, -uy) * len)],
            6 => vec![(c, c + dir(q, ux) * len), (c, c + dir(q, -uy) * len)],
            1 | 5 => vec![(c - dir(q, ux) * len * 0.75, c + dir(q, ux) * len * 0.75)],
            _ => vec![(c - dir(q, uy) * len * 0.75, c + dir(q, uy) * len * 0.75)],
        };
        for (s, e) in &arms {
            painter.line_segment([*s, *e], Stroke::new(6.0, Color32::WHITE));
        }
        for (s, e) in arms {
            painter.line_segment([s, e], Stroke::new(4.0, Color32::BLACK));
        }
    }
}

/// The one cached crop ghost: the image bytes it was decoded from (pointer and length) and its
/// texture (`None` when they don't decode).
type Ghost = ((usize, usize), Option<egui::TextureHandle>);

/// Where the crop ghost is kept: a single slot, as only one picture is in crop mode at a time.
fn ghost_slot() -> egui::Id {
    egui::Id::unique("crop-ghost")
}

/// Drop the crop ghost's texture (crop mode has ended).
fn forget_crop_ghost(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Ghost>(ghost_slot()));
}

/// The picture drawn whole, for the faded part outside the box in crop mode. Decoded once and
/// kept at most 1024 px on a side; `None` when it doesn't decode. Only the picture in crop mode
/// is kept: another one replaces it, and leaving crop mode drops it ([`forget_crop_ghost`]).
fn crop_ghost(ctx: &egui::Context, doc: &deckcraft_model::Presentation, media: deckcraft_model::MediaId) -> Option<egui::TextureHandle> {
    const SIDE: u32 = 1024;
    let item = doc.media(media)?;
    let key = (std::sync::Arc::as_ptr(&item.data) as usize, item.data.len());
    if let Some((k, t)) = ctx.data(|d| d.get_temp::<Ghost>(ghost_slot()))
        && k == key
    {
        return t;
    }
    let tex = deckcraft_render::decode_image(&item.data).and_then(|im| {
        let (w, h) = (im.width(), im.height());
        if w == 0 || h == 0 {
            return None;
        }
        let k = (SIDE as f64 / w.max(h) as f64).min(1.0);
        let (nw, nh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
        let raw = im.as_raw();
        let mut px = Vec::with_capacity((nw as usize) * (nh as usize) * 4);
        for y in 0..nh {
            let sy = ((y as u64 * h as u64) / nh as u64).min(h as u64 - 1) as usize;
            for x in 0..nw {
                let sx = ((x as u64 * w as u64) / nw as u64).min(w as u64 - 1) as usize;
                let i = (sy * w as usize + sx) * 4;
                px.extend_from_slice(raw.get(i..i + 4).unwrap_or(&[0, 0, 0, 0]));
            }
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([nw as usize, nh as usize], &px);
        Some(ctx.load_texture("crop-ghost", image, egui::TextureOptions::LINEAR))
    });
    ctx.data_mut(|d| d.insert_temp::<Ghost>(ghost_slot(), (key, tex.clone())));
    tex
}

fn poly(p: &egui::Painter, pts: [Pos2; 4], stroke: Stroke) {
    for i in 0..4 {
        p.line_segment([pts[i], pts[(i + 1) % 4]], stroke);
    }
}
