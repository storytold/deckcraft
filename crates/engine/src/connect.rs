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

/// The outward direction of a vertical-facing rectangle site in slide space. Preset
/// geometry exposes site positions, so use the known edge directions of rectangles.
fn rect_site_vertical(s: &Shape, x: &Xfrm, to_abs: Affine, index: u32) -> Option<f64> {
    if s.geom.preset_name() != Some("rect") || x.w <= 0.0 || x.h <= 0.0 {
        return None;
    }
    let [xx, xy, yx, yy, _, _] = (to_abs * x.affine()).as_coeffs();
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

fn local_vertical_direction(inverse: Affine, slide_direction: f64) -> Option<f64> {
    let [_, _, c, d, _, _] = inverse.as_coeffs();
    let direction = deckcraft_geom::Vec2::new(c * slide_direction, d * slide_direction);
    (direction.x.abs() <= direction.y.abs() * 1e-9 && direction.y.abs() > 1e-9).then_some(direction.y)
}

/// Move the ends of connectors glued to shapes on the edited slide to the current site positions.
/// Connections to shapes that no longer exist are dropped.
pub fn reroute(doc: &mut Presentation, sel: &Selection) {
    fn glued(s: &Shape) -> bool {
        matches!(s.kind, ShapeKind::Connector { start: Some(_), .. } | ShapeKind::Connector { end: Some(_), .. })
    }
    fn any_glued(shapes: &[Shape]) -> bool {
        shapes.iter().any(|shape| {
            glued(shape)
                || match &shape.kind {
                    ShapeKind::Group { children, .. } => any_glued(children),
                    _ => false,
                }
        })
    }
    // Read first: taking the list mutably would unshare the edited slide even when no connector is glued.
    if !any_glued(crate::shapes_of(doc, sel)) {
        return;
    }
    let Some(list) = crate::shapes_mut(doc, sel) else { return };
    let snapshot: Vec<Shape> = list.clone();
    let view = doc.clone();
    let site = |id: ShapeId, idx: u32, bent: bool| {
        // Anywhere in the tree: a connector glued to a shape that is then grouped keeps following it.
        let (shape, to_abs) = locate(&view, sel, &snapshot, id)?;
        let sites = sites_in(&view, sel, shape, to_abs);
        let exact = sites.get(idx as usize);
        let point = *exact.or(sites.first())?;
        let vertical = if bent && exact.is_some() { rect_site_vertical(shape, &xfrm_of(&view, sel, shape), to_abs, idx) } else { None };
        Some((point, vertical))
    };
    let mut updates: Vec<(ShapeId, Option<Xfrm>, bool, bool)> = vec![];
    fn visit(
        snapshot: &[Shape],
        doc: &Presentation,
        sel: &Selection,
        to_abs: Affine,
        updates: &mut Vec<(ShapeId, Option<Xfrm>, bool, bool)>,
        site: &impl Fn(ShapeId, u32, bool) -> Option<(Point, Option<f64>)>,
    ) {
        for s in snapshot {
            if let ShapeKind::Group { children, child } = &s.kind {
                let x = xfrm_of(doc, sel, s);
                let ch = Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                visit(children, doc, sel, to_abs * deckcraft_geom::group_child_affine(&x, ch), updates, site);
            }
            let ShapeKind::Connector { start, end } = &s.kind else { continue };
            if start.is_none() && end.is_none() {
                continue;
            }
            let x = xfrm_of(doc, sel, s);
            let (local_start, local_end) = endpoints(&x);
            let (old_start, old_end) = (to_abs * local_start, to_abs * local_end);
            // The adjustment does not matter here: dragging an end first writes an unrotated frame,
            // and the middle leg can be dragged past an end, so facing vertical sites always get
            // the vertical frame.
            let bent = matches!(&s.geom, Geom::Preset { name, .. } if name == "bentConnector3");
            let a = start.and_then(|(id, k)| site(id, k, bent));
            let b = end.and_then(|(id, k)| site(id, k, bent));
            let p0 = a.map_or(old_start, |(point, _)| point);
            let p1 = b.map_or(old_end, |(point, _)| point);
            let inverse = to_abs.inverse();
            if !inverse.as_coeffs().iter().all(|value| value.is_finite()) {
                let drop_a = start.is_some() && a.is_none();
                let drop_b = end.is_some() && b.is_none();
                if drop_a || drop_b {
                    updates.push((s.id, None, drop_a, drop_b));
                }
                continue;
            }
            let (local_p0, local_p1) = (inverse * p0, inverse * p1);
            // A three-leg elbow can respect both directions when the sites face
            // each other vertically in the connector's parent space.
            let vertical = match (a, b) {
                (Some((_, Some(from))), Some((_, Some(to)))) => {
                    if let (Some(from), Some(to)) = (local_vertical_direction(inverse, from), local_vertical_direction(inverse, to)) {
                        (local_p1.x - local_p0.x).abs() > 1e-6 && (local_p1.y - local_p0.y) * from > 0.0 && (local_p1.y - local_p0.y) * to < 0.0
                    } else {
                        false
                    }
                }
                _ => false,
            };
            let nx = if vertical { vertical_bend(local_p0, local_p1) } else { crate::tools::line_xfrm(local_p0, local_p1, x.rot) };
            let vertical_frame = bent && (x.rot - VERTICAL_BEND_ROTATION).abs() <= 1e-6;
            // PPTX stores whole EMUs, so a reopened connector and its target differ by a few EMUs.
            let moved = (p0 - old_start).hypot() > MOVED_TOLERANCE || (p1 - old_end).hypot() > MOVED_TOLERANCE;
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
                updates.push((s.id, (!keep_frame).then_some(nx), drop_a, drop_b));
            }
        }
    }
    visit(&snapshot, &view, sel, Affine::IDENTITY, &mut updates, &site);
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
    let Some(s) = list.iter_mut().find(|s| s.id == id) else { return };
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
