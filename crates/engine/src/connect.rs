//! Connectors glued to shapes: connection sites, snapping line ends to them, and rerouting attached
//! connectors whenever the shapes they connect move, resize or rotate.

use deckcraft_geom::{Affine, Point, Rect, Xfrm};
use deckcraft_model::{Geom, Presentation, Shape, ShapeId, ShapeKind};

use crate::Selection;
use crate::cmd::xfrm_of;

/// Connection sites of a top-level shape `s` in slide coordinates (index = site index stored on
/// connectors). For a shape inside a group use [`sites_of`] or [`sites_in`].
pub fn sites(doc: &Presentation, sel: &Selection, s: &Shape) -> Vec<Point> {
    sites_in(doc, sel, s, Affine::IDENTITY)
}

/// Connection sites of `s` in slide coordinates, `to_abs` mapping the space its box lives in (the
/// slide, or the child space of the groups around it) onto the slide.
pub fn sites_in(doc: &Presentation, sel: &Selection, s: &Shape, to_abs: Affine) -> Vec<Point> {
    if s.is_line() || matches!(s.kind, ShapeKind::Group { .. } | ShapeKind::Ink { .. }) {
        return vec![];
    }
    let x = xfrm_of(doc, sel, s);
    let mut local = deckcraft_render::shape_geometry(s, x.w, x.h).sites;
    if local.is_empty() {
        local = vec![Point::new(x.w / 2.0, 0.0), Point::new(0.0, x.h / 2.0), Point::new(x.w / 2.0, x.h), Point::new(x.w, x.h / 2.0)];
    }
    let a = to_abs * x.affine();
    local.into_iter().map(|p| a * p).collect()
}

/// The shape `id` anywhere in `shapes` (a group's member included) with the affine that maps the
/// space its box lives in onto the slide: a connector glues to a grouped shape, as in PowerPoint,
/// and its sites are where the group draws them.
pub fn locate<'a>(doc: &Presentation, sel: &Selection, shapes: &'a [Shape], id: ShapeId) -> Option<(&'a Shape, Affine)> {
    fn rec<'a>(doc: &Presentation, sel: &Selection, shapes: &'a [Shape], id: ShapeId, to_abs: Affine, depth: usize) -> Option<(&'a Shape, Affine)> {
        if depth > 64 {
            return None;
        }
        for s in shapes {
            if s.id == id {
                return Some((s, to_abs));
            }
            if let ShapeKind::Group { children, child } = &s.kind {
                let x = xfrm_of(doc, sel, s);
                let ch = Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                let nested = to_abs * deckcraft_geom::group_child_affine(&x, ch);
                if let Some(f) = rec(doc, sel, children, id, nested, depth + 1) {
                    return Some(f);
                }
            }
        }
        None
    }
    rec(doc, sel, shapes, id, Affine::IDENTITY, 0)
}

/// Connection sites of shape `id` anywhere in `shapes`, in slide coordinates; `None` when there is
/// no such shape.
pub fn sites_of(doc: &Presentation, sel: &Selection, shapes: &[Shape], id: ShapeId) -> Option<Vec<Point>> {
    locate(doc, sel, shapes, id).map(|(s, a)| sites_in(doc, sel, s, a))
}

/// The nearest connection site within `radius` of `p` on any visible shape except `exclude`.
pub fn nearest_site(
    doc: &Presentation,
    sel: &Selection,
    shapes: &[Shape],
    p: Point,
    radius: f64,
    exclude: Option<ShapeId>,
) -> Option<(ShapeId, u32, Point)> {
    let mut best: Option<(f64, ShapeId, u32, Point)> = None;
    for s in shapes.iter().filter(|s| Some(s.id) != exclude && !s.hidden) {
        for (i, q) in sites(doc, sel, s).into_iter().enumerate() {
            let d = (q - p).hypot();
            if d <= radius && best.is_none_or(|b| d < b.0) {
                best = Some((d, s.id, i as u32, q));
            }
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

/// The shape whose sites should show while drawing or dragging a connector end near `p`.
pub fn site_shape_at(doc: &Presentation, sel: &Selection, shapes: &[Shape], p: Point, margin: f64, exclude: Option<ShapeId>) -> Option<ShapeId> {
    shapes
        .iter()
        .rev()
        .filter(|s| Some(s.id) != exclude && !s.hidden && !s.is_line() && !matches!(s.kind, ShapeKind::Ink { .. }))
        .find(|s| xfrm_of(doc, sel, s).bounds().inflate(margin, margin).contains(p))
        .map(|s| s.id)
}

/// Line endpoints (start, end) of a line-like shape's box.
pub fn endpoints(x: &Xfrm) -> (Point, Point) {
    let a = x.affine();
    (a * Point::new(0.0, 0.0), a * Point::new(x.w, x.h))
}

/// The outward direction of a vertical-facing rectangle site in the connector’s parent space. Preset
/// geometry exposes site positions, so use the known edge directions of rectangles.
fn rect_site_vertical(s: &Shape, x: &Xfrm, to_parent: Affine, index: u32) -> Option<f64> {
    if s.geom.preset_name() != Some("rect") || x.w <= 0.0 || x.h <= 0.0 {
        return None;
    }
    let [xx, xy, yx, yy, _, _] = (to_parent * x.affine()).as_coeffs();
    let (dx, dy, edge_x, edge_y) = match index {
        0 => (-yx, -yy, xx, xy),
        1 => (-xx, -xy, yx, yy),
        2 => (yx, yy, xx, xy),
        3 => (xx, xy, yx, yy),
        _ => return None,
    };
    // The outward direction must be vertical and the edge itself horizontal.
    (dy.is_finite() && edge_x.is_finite() && dy != 0.0 && edge_x != 0.0 && dx.abs() <= dy.abs() * 1e-9 && edge_y.abs() <= edge_x.abs() * 1e-9)
        .then_some(dy)
}

const VERTICAL_BEND_ROTATION: f64 = 90.0;

/// How far (pt) a glued end may sit from its site before the connector counts as moved: four EMUs.
const MOVED_TOLERANCE: f64 = 4.0 / 12_700.0;

/// A bentConnector3 runs along its local x axis at both ends. Rotate its
/// ordinary DrawingML frame, swapping extents and reflecting axes to keep its endpoints.
fn vertical_bend(p0: Point, p1: Point) -> Xfrm {
    let delta = p1 - p0;
    let centre = p0 + delta * 0.5;
    let (w, h) = (delta.y.abs(), delta.x.abs());
    Xfrm { x: centre.x - w / 2.0, y: centre.y - h / 2.0, w, h, rot: VERTICAL_BEND_ROTATION, flip_h: delta.y < 0.0, flip_v: delta.x > 0.0 }
}

/// Move the ends of connectors glued to shapes on the edited slide to the current site positions.
/// Connections to shapes that no longer exist are dropped.
pub fn reroute(doc: &mut Presentation, sel: &Selection) {
    fn connectors(shapes: &[Shape], ids: &mut Vec<ShapeId>, depth: usize) {
        if depth > 64 {
            return;
        }
        for s in shapes {
            if matches!(s.kind, ShapeKind::Connector { start: Some(_), .. } | ShapeKind::Connector { end: Some(_), .. }) {
                ids.push(s.id);
            }
            connectors(s.children(), ids, depth + 1);
        }
    }
    let mut ids = vec![];
    // Read first so a slide without glued connectors stays shared. Include grouped descendants.
    connectors(crate::shapes_of(doc, sel), &mut ids, 0);
    if ids.is_empty() {
        return;
    }
    let Some(list) = crate::shapes_mut(doc, sel) else { return };
    let snapshot: Vec<Shape> = list.clone();
    let view = doc.clone();
    let site = |id: ShapeId, idx: u32, bent: bool, inverse: Affine| {
        // Anywhere in the tree: a connector glued to a shape that is then grouped keeps following it.
        let (shape, to_abs) = locate(&view, sel, &snapshot, id)?;
        let sites = sites_in(&view, sel, shape, to_abs);
        let exact = sites.get(idx as usize);
        let point = *exact.or(sites.first())?;
        let vertical = if bent && exact.is_some() { rect_site_vertical(shape, &xfrm_of(&view, sel, shape), inverse * to_abs, idx) } else { None };
        Some((inverse * point, vertical))
    };
    let mut updates: Vec<(ShapeId, Option<Xfrm>, bool, bool)> = vec![];
    for id in ids {
        let Some((s, parent)) = locate(&view, sel, &snapshot, id) else { continue };
        let inverse = parent.inverse();
        // A collapsed group cannot express a slide site in child coordinates. Preserve its
        // connector and attachments until the parent has a finite inverse again.
        if !crate::cmd::parent_has_area(&view, sel, id) || !inverse.is_finite() {
            continue;
        }
        let ShapeKind::Connector { start, end } = &s.kind else { continue };
        if start.is_none() && end.is_none() {
            continue;
        }
        let x = xfrm_of(&view, sel, s);
        let (old_start, old_end) = endpoints(&x);
        // The adjustment does not matter here: dragging an end first writes an unrotated frame,
        // and the middle leg can be dragged past an end, so facing vertical sites always get
        // the vertical frame.
        let bent = matches!(&s.geom, Geom::Preset { name, .. } if name == "bentConnector3");
        let a = start.and_then(|(id, k)| site(id, k, bent, inverse));
        let b = end.and_then(|(id, k)| site(id, k, bent, inverse));
        let p0 = a.map_or(old_start, |(point, _)| point);
        let p1 = b.map_or(old_end, |(point, _)| point);
        if !p0.is_finite() || !p1.is_finite() {
            continue;
        }
        // A three-leg elbow can respect both directions when the sites face
        // each other vertically. Leave aligned endpoints on the existing route.
        let vertical = matches!((a, b), (Some((_, Some(from))), Some((_, Some(to))))
            if (p1.x - p0.x).abs() > 1e-6 && (p1.y - p0.y) * from > 0.0 && (p1.y - p0.y) * to < 0.0);
        let nx = if vertical { vertical_bend(p0, p1) } else { crate::tools::line_xfrm(p0, p1, x.rot) };
        let vertical_frame = bent && (x.rot - VERTICAL_BEND_ROTATION).abs() <= 1e-6;
        // PPTX stores whole EMUs, so a reopened connector and its target differ by a few EMUs.
        let to_slide = parent.with_translation(deckcraft_geom::Vec2::ZERO);
        let moved = (to_slide * (p0 - old_start).to_point()).to_vec2().hypot() > MOVED_TOLERANCE
            || (to_slide * (p1 - old_end).to_point()).to_vec2().hypot() > MOVED_TOLERANCE;
        let both_glued = a.is_some() && b.is_some();
        // A stationary elbow keeps its bends when one or both targets disappear.
        let keep_frame = vertical_frame && !both_glued && !moved;
        // The ordinary frame can have the same box and flips as the vertical frame.
        let restore_horizontal = vertical_frame && both_glued && moved;
        let changed = (nx.x - x.x).abs() > 1e-6
            || (nx.y - x.y).abs() > 1e-6
            || (nx.w - x.w).abs() > 1e-6
            || (nx.h - x.h).abs() > 1e-6
            || nx.flip_h != x.flip_h
            || nx.flip_v != x.flip_v
            || ((vertical || restore_horizontal) && (nx.rot - x.rot).abs() > 1e-6);
        let drop_a = start.is_some() && a.is_none();
        let drop_b = end.is_some() && b.is_none();
        if (changed && !keep_frame) || drop_a || drop_b {
            updates.push((id, (!keep_frame).then_some(nx), drop_a, drop_b));
        }
    }
    let Some(list) = crate::shapes_mut(doc, sel) else { return };
    for (id, nx, drop_a, drop_b) in updates {
        if let Some(s) = deckcraft_model::find_shape_mut(list, id) {
            if let Some(nx) = nx {
                s.xfrm = Some(nx);
            }
            if let ShapeKind::Connector { start, end } = &mut s.kind {
                if drop_a {
                    *start = None;
                }
                if drop_b {
                    *end = None;
                }
            }
        }
    }
}

/// Glue end `end` (0 = start, 1 = end) of line `id` to `to` (or unglue with `None`). Plain lines
/// become connectors when glued.
pub fn set_glue(list: &mut [Shape], id: ShapeId, end: u8, to: Option<(ShapeId, u32)>) {
    let Some(s) = deckcraft_model::find_shape_mut(list, id) else { return };
    if !matches!(s.kind, ShapeKind::Connector { .. }) {
        if to.is_none() || !matches!(s.kind, ShapeKind::Shape) {
            return;
        }
        s.kind = ShapeKind::Connector { start: None, end: None };
    }
    if let ShapeKind::Connector { start, end: e } = &mut s.kind {
        if end == 0 {
            *start = to;
        } else {
            *e = to;
        }
    }
}
