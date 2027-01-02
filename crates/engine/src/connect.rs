//! Connectors glued to shapes: connection sites, snapping line ends to them, and rerouting attached
//! connectors whenever the shapes they connect move, resize or rotate.

use deckcraft_geom::{Affine, Point, Rect, Xfrm};
use deckcraft_model::{Geom, Presentation, Shape, ShapeId, ShapeKind};

use crate::cmd::xfrm_of;
use crate::{Selection, Target};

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

/// A line's selection geometry, including its ancestor groups.
pub struct LineFrame {
    pub xfrm: Xfrm,
    pub parent: Affine,
    pub grouped: bool,
    pub ends_editable: bool,
}

impl LineFrame {
    pub fn affine(&self) -> Affine {
        self.parent * self.xfrm.affine()
    }
}

pub fn line_frame(doc: &Presentation, sel: &Selection, id: ShapeId) -> Option<LineFrame> {
    let shapes = crate::shapes_of(doc, sel);
    let (sh, parent, grouped) = if let Some(sh) = shapes.iter().find(|sh| sh.id == id) {
        (sh, Affine::IDENTITY, false)
    } else {
        let (sh, parent) = locate(doc, sel, shapes, id)?;
        (sh, parent, true)
    };
    let inverse = parent.inverse();
    if !sh.is_line() || !inverse.as_coeffs().iter().all(|v| v.is_finite()) {
        return None;
    }
    // Grouped lines can move in child space. The glue graph only edits top-level lines.
    let has_glue = matches!(sh.kind, ShapeKind::Connector { start: Some(_), .. } | ShapeKind::Connector { end: Some(_), .. });
    Some(LineFrame { xfrm: xfrm_of(doc, sel, sh), parent, grouped, ends_editable: !sh.locked && (!grouped || !has_glue) })
}

/// Movable bends shared by the canvas, pointer hit test and Format Shape. A collapsed
/// axis cannot encode a drag: projecting onto a zero vector returns the guide minimum.
pub fn bend_handles(s: &Shape, x: &Xfrm) -> Vec<deckcraft_geom::preset::Handle> {
    if s.locked || !matches!(s.geom.preset_name(), Some("bentConnector3" | "bentConnector4" | "bentConnector5")) {
        return vec![];
    }
    let mut handles = deckcraft_render::shape_geometry(s, x.w, x.h).handles;
    handles.retain(|h| h.dir.hypot2() >= 1e-18);
    handles
}

#[derive(Clone, Copy)]
enum Facing {
    Horizontal(f64),
    Vertical(f64),
}

/// Site indices differ between presets. Only the four edge midpoints of
/// an axis-aligned frame give us a known horizontal or vertical direction.
fn site_direction(point: Point, x: &Xfrm, to_abs: Affine) -> Option<Facing> {
    if x.w <= 0.0 || x.h <= 0.0 {
        return None;
    }
    let frame = to_abs * x.affine();
    let local = frame.inverse() * point;
    let (u, v) = (2.0 * local.x / x.w - 1.0, 2.0 * local.y / x.h - 1.0);
    let [xx, xy, yx, yy, _, _] = frame.as_coeffs();
    let (dx, dy, edge_x, edge_y) = if u.abs() < 1e-9 && (v.abs() - 1.0).abs() < 1e-9 {
        (v * yx, v * yy, xx, xy)
    } else if v.abs() < 1e-9 && (u.abs() - 1.0).abs() < 1e-9 {
        (u * xx, u * xy, yx, yy)
    } else {
        return None;
    };
    // Both the normal and its edge must stay axis-aligned in slide space.
    let aligned = |a: f64, b: f64| a.is_finite() && a != 0.0 && b.abs() <= a.abs() * 1e-9;
    if aligned(dy, dx) && aligned(edge_x, edge_y) {
        Some(Facing::Vertical(dy))
    } else if aligned(dx, dy) && aligned(edge_y, edge_x) {
        Some(Facing::Horizontal(dx))
    } else {
        None
    }
}

type Site = (Point, Option<Facing>);

/// Collapse one terminal leg, keeping the ordinary editable bentConnector3 guide.
/// Both nonzero legs must leave their respective shapes outwards.
fn corner_guide(a: Option<Site>, b: Option<Site>) -> Option<f64> {
    use Facing::{Horizontal, Vertical};
    let ((p, from), (q, to)) = (a?, b?);
    let d = q - p;
    if d.x.abs() <= MOVED_TOLERANCE || d.y.abs() <= MOVED_TOLERANCE {
        return None;
    }
    match (from?, to?) {
        (Horizontal(x), Vertical(y)) if d.x * x > 0.0 && d.y * y < 0.0 => Some(100_000.0),
        (Vertical(y), Horizontal(x)) if d.y * y > 0.0 && d.x * x < 0.0 => Some(0.0),
        _ => None,
    }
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

fn site(doc: &Presentation, sel: &Selection, (id, idx): (ShapeId, u32), bent: bool) -> Option<Site> {
    let (shape, to_abs) = locate(doc, sel, crate::shapes_of(doc, sel), id)?;
    let sites = sites_in(doc, sel, shape, to_abs);
    let exact = sites.get(idx as usize);
    let point = *exact.or(sites.first())?;
    let direction = if bent && exact.is_some() { site_direction(point, &xfrm_of(doc, sel, shape), to_abs) } else { None };
    Some((point, direction))
}

/// Only at creation: DrawingML stores automatic corners and manual bends identically.
pub(crate) fn init_elbow(doc: &mut Presentation, sel: &Selection, id: ShapeId) {
    let shapes = crate::shapes_of(doc, sel);
    let Some(i) = shapes.iter().position(|s| s.id == id) else { return };
    let sh = &shapes[i];
    let ShapeKind::Connector { start: Some(a), end: Some(b) } = sh.kind else { return };
    if sh.locked || !matches!(&sh.geom, Geom::Preset { name, adj } if name == "bentConnector3" && adj.is_empty()) {
        return;
    }
    let Some(value) = corner_guide(site(doc, sel, a, true), site(doc, sel, b, true)) else { return };
    if let Some(sh) = crate::shapes_mut(doc, sel).and_then(|list| list.get_mut(i))
        && let Geom::Preset { adj, .. } = &mut sh.geom
    {
        adj.push(value);
    }
}

/// Move the ends of connectors glued to shapes on the edited slide to the current site positions.
/// Connections to shapes that no longer exist are dropped.
pub fn reroute(doc: &mut Presentation, sel: &Selection) {
    reroute_with_previous(doc, sel, None);
}

pub(crate) fn reroute_after_edit(doc: &mut Presentation, sel: &Selection, before: &Presentation) {
    let mut prior = Selection::default();
    // Page indices may change on an unrelated insertion or reorder. Shape ids are page-local.
    match sel.target {
        Target::Slides => {
            let slide = doc.slides.get(sel.slide).map(|s| s.id);
            let Some(index) = before.slides.iter().position(|s| Some(s.id) == slide) else {
                reroute(doc, sel);
                return;
            };
            prior.slide = index;
        }
        Target::Master { master } | Target::Layout { master, .. } => {
            let Some(current) = doc.masters.get(master) else { return };
            let Some(index) = before.masters.iter().position(|m| m.id == current.id) else {
                reroute(doc, sel);
                return;
            };
            prior.target = if let Target::Layout { layout, .. } = sel.target {
                let layout_id = current.layouts.get(layout).map(|l| l.id);
                let Some(layout) = before.masters[index].layouts.iter().position(|l| Some(l.id) == layout_id) else {
                    reroute(doc, sel);
                    return;
                };
                Target::Layout { master: index, layout }
            } else {
                Target::Master { master: index }
            };
        }
        target @ (Target::Handout | Target::NotesMaster) => {
            if crate::page_master(doc, target).map(|m| m.id) != crate::page_master(before, target).map(|m| m.id) {
                reroute(doc, sel);
                return;
            }
            prior.target = target;
        }
    }
    reroute_with_previous(doc, sel, Some((before, &prior)));
}

fn vertical_route(a: Option<Site>, b: Option<Site>) -> bool {
    matches!((a, b), (Some((p, Some(Facing::Vertical(from)))), Some((q, Some(Facing::Vertical(to)))))
        if (q.x - p.x).abs() > 1e-6 && (q.y - p.y) * from > 0.0 && (q.y - p.y) * to < 0.0)
}

fn reroute_with_previous(doc: &mut Presentation, sel: &Selection, before: Option<(&Presentation, &Selection)>) {
    let mut updates = vec![];
    for (i, s) in crate::shapes_of(doc, sel).iter().enumerate() {
        let ShapeKind::Connector { start, end } = &s.kind else { continue };
        if start.is_none() && end.is_none() {
            continue;
        }
        let x = xfrm_of(doc, sel, s);
        let (old_start, old_end) = endpoints(&x);
        let bent = matches!(&s.geom, Geom::Preset { name, .. } if name == "bentConnector3");
        let a = start.and_then(|target| site(doc, sel, target, bent));
        let b = end.and_then(|target| site(doc, sel, target, bent));
        let p0 = a.map_or(old_start, |(point, _)| point);
        let p1 = b.map_or(old_end, |(point, _)| point);
        // A three-leg elbow can respect both directions when the sites face
        // each other vertically. Leave aligned endpoints on the existing route.
        let vertical = vertical_route(a, b);
        let vertical_frame = bent && (x.rot - VERTICAL_BEND_ROTATION).abs() <= 1e-6;
        // PPTX stores whole EMUs, so a reopened connector and its target differ by a few EMUs.
        let moved = (p0 - old_start).hypot() > MOVED_TOLERANCE || (p1 - old_end).hypot() > MOVED_TOLERANCE;
        let both_glued = a.is_some() && b.is_some();
        // A stored percentage has meaning in the existing frame. With the same glued sites,
        // keep that frame unless the sites moved or their directions require a different route.
        let stationary = before.filter(|_| bent && both_glued && !moved).and_then(|(doc, sel)| {
            let old =
                crate::shapes_of(doc, sel).iter().find(|sh| sh.id == s.id && sh.kind == s.kind && sh.geom.preset_name() == Some("bentConnector3"))?;
            let a = site(doc, sel, (*start)?, true)?;
            let b = site(doc, sel, (*end)?, true)?;
            let old_x = xfrm_of(doc, sel, old);
            let (q0, q1) = endpoints(&old_x);
            ((a.0 - p0).hypot() <= MOVED_TOLERANCE
                && (b.0 - p1).hypot() <= MOVED_TOLERANCE
                && (q0 - p0).hypot() <= MOVED_TOLERANCE
                && (q1 - p1).hypot() <= MOVED_TOLERANCE
                && vertical_route(Some(a), Some(b)) == vertical)
                .then_some(old_x)
        });
        let nx = stationary.unwrap_or_else(|| if vertical { vertical_bend(p0, p1) } else { crate::tools::line_xfrm(p0, p1, x.rot) });
        let drop_a = start.is_some() && a.is_none();
        let drop_b = end.is_some() && b.is_none();
        // A stationary elbow keeps its bends when one or both targets disappear.
        let keep_frame = vertical_frame && !both_glued && !moved;
        // The ordinary frame can have the same box and flips as the vertical frame.
        let restore_horizontal = vertical_frame && both_glued && (moved || (before.is_some() && stationary.is_none()));
        let changed = (nx.x - x.x).abs() > 1e-6
            || (nx.y - x.y).abs() > 1e-6
            || (nx.w - x.w).abs() > 1e-6
            || (nx.h - x.h).abs() > 1e-6
            || nx.flip_h != x.flip_h
            || nx.flip_v != x.flip_v
            || ((vertical || restore_horizontal || stationary.is_some()) && (nx.rot - x.rot).abs() > 1e-6);
        if (changed && !keep_frame) || drop_a || drop_b {
            updates.push((i, (!keep_frame).then_some(nx), drop_a, drop_b));
        }
    }
    if updates.is_empty() {
        return;
    }
    let Some(list) = crate::shapes_mut(doc, sel) else { return };
    for (i, nx, drop_a, drop_b) in updates {
        if let Some(s) = list.get_mut(i) {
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
