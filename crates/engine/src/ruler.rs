//! Draw ▸ Stencils ▸ Ruler: the on-slide ruler.
//!
//! PowerPoint's ruler is a view aid, not part of the presentation: it is never saved in the deck.
//! It is a long translucent body with a tick scale and numbers on both edges and a degree dial at
//! its centre. Dragging the body moves it, the wheel over it turns it 1° around the pointer, and
//! Shift+F6 enters manipulation mode where the arrow keys move it and Alt+Left/Right turn it 15°
//! (with Ctrl or Cmd too, 1°); clicking the dial types an exact angle. Ink drawn near an edge is
//! straightened along that edge, and a dragged object snaps to a nearby edge with its own outline
//! (its bounding box for pictures, icons and text boxes).
//!
//! Everything in this module is pure geometry over [`RulerState`]; the commands that change the
//! state live in `cmd::draw`.

use deckcraft_geom::{Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

/// The ruler body's length in points (just over a 13-inch slide wide).
pub const LENGTH: f64 = 960.0;
/// Half the body's width: its two edge lines sit this far either side of the centre line.
pub const HALF_WIDTH: f64 = 26.0;
/// Radius of the degree dial at the centre, in points (the rotation grip).
pub const DIAL: f64 = 15.0;
/// How near an edge a stroke or a box must come to snap, in points.
pub const SNAP: f64 = 8.0;
/// The furthest the ruler's centre may be placed from the slide origin, in points. A command or a
/// control channel client can send any number; this keeps the geometry finite and drawable.
pub const MAX_OFFSET: f64 = 100_000.0;
/// The angle a new ruler starts at, as PowerPoint shows it when first switched on.
pub const DEFAULT_ANGLE: f64 = 45.0;

/// The session's view state: what is shown on the canvas rather than what is in the document.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ViewState {
    pub ruler: RulerState,
}

/// The ruler's state: view state of the session, never the document.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RulerState {
    pub visible: bool,
    /// Centre of the body, in slide points.
    pub x: f64,
    pub y: f64,
    /// Degrees, 0..360, measured from the +x axis towards +y (y points down the slide).
    pub angle: f64,
    /// Shift+F6: the arrow keys move the ruler instead of the selection.
    pub manipulate: bool,
    /// Whether the ruler has been placed on a page yet; the first show centres it.
    pub placed: bool,
    /// Whether the x and the y position were given explicitly: the first show with a page centres
    /// only the axis that was not.
    pub placed_x: bool,
    pub placed_y: bool,
}

impl Default for RulerState {
    fn default() -> Self {
        RulerState { visible: false, x: 0.0, y: 0.0, angle: DEFAULT_ANGLE, manipulate: false, placed: false, placed_x: false, placed_y: false }
    }
}

impl RulerState {
    /// The state with every value usable: non-finite numbers become defaults, the angle wraps to
    /// 0..360 and the centre is bounded.
    pub fn sanitized(mut self) -> RulerState {
        self.x = clamp_pos(self.x);
        self.y = clamp_pos(self.y);
        self.angle = normalize_angle(self.angle);
        if !self.visible {
            self.manipulate = false;
        }
        self
    }

    /// The body's centre.
    pub fn center(&self) -> Point {
        Point::new(self.x, self.y)
    }
}

fn clamp_pos(v: f64) -> f64 {
    if v.is_finite() { v.clamp(-MAX_OFFSET, MAX_OFFSET) } else { 0.0 }
}

/// Wrap an angle into `0..360`; a non-finite input is `0`.
pub fn normalize_angle(a: f64) -> f64 {
    if !a.is_finite() {
        return 0.0;
    }
    let m = a % 360.0;
    let m = if m < 0.0 { m + 360.0 } else { m };
    // A tiny negative angle rounds up to exactly 360 when 360 is added; that is the same
    // direction as 0 and must not be reported as a full turn.
    if m == 0.0 || m >= 360.0 { 0.0 } else { m }
}

/// The turn one arrow or wheel step asks for: Alt is 15°, Alt+Ctrl (or Alt+Cmd) is 1°, and a
/// plain wheel notch is 1°.
pub fn rotation_step(alt: bool, ctrl: bool) -> f64 {
    if alt && !ctrl { 15.0 } else { 1.0 }
}

/// One edge of the ruler body: a finite segment and its unit direction and normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeLine {
    pub from: Point,
    pub to: Point,
    /// Unit vector along the segment.
    pub dir: Vec2,
    /// Unit normal (`dir` turned 90° clockwise on screen).
    pub normal: Vec2,
}

impl EdgeLine {
    /// Perpendicular distance from `p` to the infinite line the segment lies on.
    pub fn distance(&self, p: Point) -> f64 {
        (p - self.from).cross(self.dir).abs()
    }

    /// Distance from `p` to the segment (past an end counts the along-axis gap too).
    pub fn segment_distance(&self, p: Point) -> f64 {
        let t = (p - self.from).dot(self.dir).clamp(0.0, (self.to - self.from).dot(self.dir));
        (self.from + self.dir * t - p).hypot()
    }

    /// The point of the infinite line nearest `p`.
    pub fn project(&self, p: Point) -> Point {
        self.from + self.dir * (p - self.from).dot(self.dir)
    }
}

/// The two edges of the body, from its centre, angle and length.
pub fn edges(r: &RulerState) -> [EdgeLine; 2] {
    let a = normalize_angle(r.angle).to_radians();
    let dir = Vec2::new(a.cos(), a.sin());
    let normal = Vec2::new(-a.sin(), a.cos());
    let c = r.center();
    let half = LENGTH / 2.0;
    [1.0, -1.0].map(|side| {
        let mid = c + normal * (side * HALF_WIDTH);
        EdgeLine { from: mid - dir * half, to: mid + dir * half, dir, normal }
    })
}

/// The edge nearest `points` and how far its farthest sample is from the finite edge, when every
/// sample is near the body. Measuring to the segment, and taking the farthest sample rather than
/// the nearest, is what keeps a stroke that merely crosses the ruler's extended line (a circle, a
/// word, a scribble) freehand: it only counts as along the edge when the whole stroke hugs it.
pub fn nearest_edge(r: &RulerState, points: &[Point]) -> Option<(usize, f64)> {
    if points.is_empty() || !points.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        return None;
    }
    let mut best: Option<(usize, f64)> = None;
    for (i, e) in edges(r).iter().enumerate() {
        let d = points.iter().map(|p| e.segment_distance(*p)).fold(0.0, f64::max);
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((i, d));
        }
    }
    best
}

/// How far a stroke's samples reach from the ruler's two edges, how far they project along each
/// edge, and whether every sample is finite, kept as the stroke grows. The whole-stroke tests then
/// cost one measurement per sample instead of scanning the stroke again on every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct EdgeDistances {
    /// The ruler the distances were measured against: they mean nothing for another one.
    measured: Option<RulerState>,
    /// How many samples were measured: a cache for a different stroke means nothing.
    samples: usize,
    /// Whether every measured sample had finite coordinates.
    valid: bool,
    /// The farthest sample's distance to each of the two edges.
    max: [f64; 2],
    /// The extent of the samples projected along each edge, with each end's pressure.
    extrema: [Option<Extrema>; 2],
}

#[derive(Clone, Copy, Debug)]
struct Extrema {
    lo: f64,
    hi: f64,
    start: (f64, f64, f32),
    end: (f64, f64, f32),
}

impl EdgeDistances {
    /// The distances of a stroke's samples, measured against `r`.
    pub fn measure(samples: &[(f64, f64, f32)], r: &RulerState) -> Self {
        let mut out = Self { measured: Some(*r), samples: samples.len(), valid: true, max: [0.0; 2], extrema: [None, None] };
        for sample in samples {
            out.add(*sample, r);
        }
        out
    }

    /// Add the newest sample of a stroke to the running distances. The stroke is measured again
    /// only when the ruler has moved since the last sample, so a growing stroke costs one
    /// measurement per event.
    pub fn push(&mut self, samples: &[(f64, f64, f32)], r: &RulerState) {
        if !self.matches(r) {
            *self = Self::measure(samples, r);
            return;
        }
        self.samples = samples.len();
        if let Some(sample) = samples.last() {
            self.add(*sample, r);
        }
    }

    /// Whether these distances describe exactly `samples` against `r`, so they can be used
    /// without measuring the stroke again.
    fn fits(&self, samples: &[(f64, f64, f32)], r: &RulerState) -> bool {
        self.measured == Some(*r) && self.samples == samples.len()
    }

    /// Whether the distances were measured against `r`.
    pub fn matches(&self, r: &RulerState) -> bool {
        self.measured == Some(*r)
    }

    /// The nearest edge and how far the farthest sample of the stroke is from it.
    pub fn nearest(&self) -> Option<(usize, f64)> {
        self.measured?;
        Some(if self.max[0] <= self.max[1] { (0, self.max[0]) } else { (1, self.max[1]) })
    }

    fn add(&mut self, sample: (f64, f64, f32), r: &RulerState) {
        let (x, y, _) = sample;
        if !(x.is_finite() && y.is_finite()) {
            self.valid = false;
            return;
        }
        let p = Point::new(x, y);
        for (i, e) in edges(r).iter().enumerate() {
            let d = e.segment_distance(p);
            if d > self.max[i] {
                self.max[i] = d;
            }
            let at = (e.project(p) - e.from).dot(e.dir);
            let entry = self.extrema[i].get_or_insert_with(|| Extrema { lo: at, hi: at, start: sample, end: sample });
            if at < entry.lo {
                entry.lo = at;
                entry.start = sample;
            }
            if at > entry.hi {
                entry.hi = at;
                entry.end = sample;
            }
        }
    }
}

/// Whether `p` is over the ruler body (the rotated rectangle), in slide points.
pub fn contains(r: &RulerState, p: Point) -> bool {
    if !r.visible || !(p.x.is_finite() && p.y.is_finite()) {
        return false;
    }
    let a = normalize_angle(r.angle).to_radians();
    let local = p - r.center();
    let x = local.x * a.cos() + local.y * a.sin();
    let y = -local.x * a.sin() + local.y * a.cos();
    x.abs() <= LENGTH / 2.0 && y.abs() <= HALF_WIDTH
}

/// Whether `p` is over the degree dial at the centre.
pub fn on_dial(r: &RulerState, p: Point) -> bool {
    r.visible && (p - r.center()).hypot() <= DIAL
}

/// Turn the ruler by `degrees` about `pivot`, keeping that point where it is.
pub fn rotate_about(r: &RulerState, pivot: Point, degrees: f64) -> RulerState {
    if !degrees.is_finite() {
        return *r;
    }
    let a = degrees.to_radians();
    let d = r.center() - pivot;
    let turned = Vec2::new(d.x * a.cos() - d.y * a.sin(), d.x * a.sin() + d.y * a.cos());
    let mut out = *r;
    out.x = clamp_pos(pivot.x + turned.x);
    out.y = clamp_pos(pivot.y + turned.y);
    out.angle = normalize_angle(r.angle + degrees);
    out
}

/// A stroke straightened along the nearest ruler edge, when the ruler is on and the whole stroke
/// runs within `tol` of one edge of the body (not of its extended line). The straight line keeps
/// the stroke's along-edge extent (from the sample that reached least along the edge to the one
/// that reached most) and each end's pressure; colour and width are the tool's and are not part of
/// this function.
pub fn straighten(points: &[(f64, f64, f32)], r: &RulerState, tol: f64) -> Option<Vec<(f64, f64, f32)>> {
    // A hidden ruler or a single sample straightens nothing: there is nothing to measure.
    if !r.visible || points.len() < 2 {
        return None;
    }
    straighten_with(points, r, tol, &EdgeDistances::measure(points, r))
}

/// [`straighten`] with the stroke's distances to the ruler's edges already measured, so a stroke
/// that grows is not measured again on every event.
pub fn straighten_with(points: &[(f64, f64, f32)], r: &RulerState, tol: f64, measured: &EdgeDistances) -> Option<Vec<(f64, f64, f32)>> {
    if !r.visible || points.len() < 2 {
        return None;
    }
    // A cache from another stroke, another ruler or another point count is remeasured in full;
    // otherwise the distances, finiteness and projected extents all came from the growing stroke.
    let measured = if measured.fits(points, r) { *measured } else { EdgeDistances::measure(points, r) };
    if !measured.valid {
        return None;
    }
    let tol = if tol.is_finite() { tol.max(0.0) } else { SNAP };
    let (i, d) = measured.nearest()?;
    if d > tol {
        return None;
    }
    let extrema = measured.extrema[i]?;
    let e = edges(r).get(i).copied()?;
    // The line keeps the stroke's whole extent along the edge: a stroke that runs out and back
    // ends where it reached, not where its last sample landed, and each end keeps the pressure of
    // the sample that reached it.
    let a = e.project(Point::new(extrema.start.0, extrema.start.1));
    let b = e.project(Point::new(extrema.end.0, extrema.end.1));
    // A stroke that lands on one spot has no line to draw.
    if (b - a).hypot() < 0.5 {
        return None;
    }
    Some(vec![(a.x, a.y, extrema.start.2), (b.x, b.y, extrema.end.2)])
}

/// The smallest along-axis movement among several outlines, as [`snap_outlines`] takes the
/// smallest gap: the shape nearest a ruler edge decides where the whole selection goes.
pub fn snap_outlines_along(outlines: &[Vec<Point>], r: &RulerState, tol: f64, axis: usize) -> Option<Vec2> {
    outlines.iter().filter_map(|p| snap_points_along(p, r, tol, axis)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, d)| d)
}

/// Whether the side of `points` that faces the ruler's edge reaches the body's extent along it
/// once the outline has been moved by `shift`: a vertex of that side inside the extent, or a
/// segment of that side running over it.
///
/// The vertices alone are not enough. A U-shaped outline whose two tips sit past both ends of the
/// body has a span that crosses the ruler although nothing of it lands on the edge after the move,
/// so a tip-by-tip span would accept a contact that does not exist. Only the outline's own
/// segments count, which is why `crate::tools::geometry` keeps them apart by subpath.
fn side_reaches(points: &[Point], e: &EdgeLine, contact: f64, lo: f64, hi: f64, shift: f64) -> bool {
    let mut previous: Option<(bool, f64)> = None;
    for p in points {
        let v = Vec2::new(p.x, p.y);
        let facing = (v.dot(e.normal) - contact).abs() <= 1e-6;
        let a = v.dot(e.dir) + shift;
        if facing && a >= lo - 1e-6 && a <= hi + 1e-6 {
            return true;
        }
        if let Some((was_facing, was)) = previous
            && was_facing
            && facing
            && was.min(a) <= hi + 1e-6
            && was.max(a) >= lo - 1e-6
        {
            return true;
        }
        previous = Some((facing, a));
    }
    false
}

/// Snap along a constrained drag axis (`axis` 0 is horizontal, 1 vertical): the translation
/// `t * axis` that brings the outline's nearest point onto the nearest ruler edge. A Shift drag
/// cannot take the edge's normal correction as it is — projected onto its axis, that would leave
/// part of the gap — so the contact is solved for the movement the axis allows. `None` when the
/// axis runs parallel to the edge (no movement along it closes the gap), when the outline is not
/// near an edge, when the contact would fall past the body's end, or when the movement would be
/// farther than `tol`.
fn snap_points_along(points: &[Point], r: &RulerState, tol: f64, axis: usize) -> Option<(f64, Vec2)> {
    if !r.visible || points.is_empty() || !points.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        return None;
    }
    let tol = if tol.is_finite() { tol.max(0.0) } else { SNAP };
    let along = if axis == 0 { Vec2::new(1.0, 0.0) } else { Vec2::new(0.0, 1.0) };
    let mut best: Option<(f64, Vec2)> = None;
    for edge in edges(r) {
        let (mut off_lo, mut off_hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in points {
            let o = Vec2::new(p.x, p.y).dot(edge.normal);
            off_lo = off_lo.min(o);
            off_hi = off_hi.max(o);
        }
        let (lo, hi) = (Vec2::new(edge.from.x, edge.from.y).dot(edge.dir), Vec2::new(edge.to.x, edge.to.y).dot(edge.dir));
        let line = Vec2::new(edge.from.x, edge.from.y).dot(edge.normal);
        // An outline the line runs through is already aligned.
        let (gap, side, above) = if off_hi <= line {
            (line - off_hi, off_hi, true)
        } else if off_lo >= line {
            (off_lo - line, off_lo, false)
        } else {
            continue;
        };
        if gap <= 1e-6 || gap > tol {
            continue;
        }
        // Moving by `t` along the axis changes the offset by `t * (axis · normal)`: a normal
        // square to the axis cannot be met by any movement along it.
        let reach = along.dot(edge.normal);
        if reach.abs() < 1e-9 {
            continue;
        }
        let t = if above { gap / reach } else { -gap / reach };
        if !t.is_finite() || t.abs() > tol {
            continue;
        }
        // The side that meets the line has to run over the body's own edge after the correction,
        // not only the point that was nearest it: a side whose ends lie past both ends of the body
        // still aligns what it runs over, while a side that only spans the ruler does not.
        if !side_reaches(points, &edge, side, lo, hi, t * along.dot(edge.dir)) {
            continue;
        }
        if best.is_none_or(|(b, _)| t.abs() < b) {
            best = Some((t.abs(), along * t));
        }
    }
    best
}

/// Snap an outline's nearest point to the nearest ruler edge when it is within `tol`, returning
/// the translation that does it. The translation is along the edge's normal, so a horizontal edge
/// brings the outline's parallel side onto the line, and a turned edge brings the outline's
/// nearest point (a corner of an axis-aligned box, the edge of a turned one) onto it. An outline
/// the edge already crosses, or runs through, is left alone, and so is one past either end of the
/// body: only the body's own edge aligns anything.
pub fn snap_outline(points: &[Point], r: &RulerState, tol: f64) -> Option<Vec2> {
    snap_points(points, r, tol).map(|(_, d)| d)
}

/// The smallest gap among several outlines: the shape nearest a ruler edge decides where the
/// whole selection goes.
pub fn snap_outlines(outlines: &[Vec<Point>], r: &RulerState, tol: f64) -> Option<Vec2> {
    outlines.iter().filter_map(|p| snap_points(p, r, tol)).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, d)| d)
}

/// The nearest edge's gap and the translation that closes it, for one outline.
fn snap_points(points: &[Point], r: &RulerState, tol: f64) -> Option<(f64, Vec2)> {
    if !r.visible || points.is_empty() || !points.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        return None;
    }
    let tol = if tol.is_finite() { tol.max(0.0) } else { SNAP };
    let mut best: Option<(f64, Vec2)> = None;
    for e in edges(r) {
        let (mut off_lo, mut off_hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in points {
            let o = Vec2::new(p.x, p.y).dot(e.normal);
            off_lo = off_lo.min(o);
            off_hi = off_hi.max(o);
        }
        let (lo, hi) = (Vec2::new(e.from.x, e.from.y).dot(e.dir), Vec2::new(e.to.x, e.to.y).dot(e.dir));
        let line = Vec2::new(e.from.x, e.from.y).dot(e.normal);
        // Whichever side the outline is on, the points nearest the line are the ones that land on
        // it. An outline the line runs through is already aligned.
        let (gap, delta, contact) = if off_hi <= line {
            let gap = line - off_hi;
            (gap, e.normal * gap, off_hi)
        } else if off_lo >= line {
            let gap = off_lo - line;
            (gap, -e.normal * gap, off_lo)
        } else {
            continue;
        };
        if gap <= 1e-6 || gap > tol {
            continue;
        }
        // The contact must land on the body's own edge, not on its extended line: a vertex of the
        // side that faces the edge inside the extent, or a segment of that side running over it.
        if !side_reaches(points, &e, contact, lo, hi, 0.0) {
            continue;
        }
        if best.is_none_or(|(bd, _)| gap < bd) {
            best = Some((gap, delta));
        }
    }
    best
}

/// Whether any outline already lies on a ruler edge (gap ~ 0) with contact on the body.
pub fn ruler_contact(outlines: &[Vec<Point>], r: &RulerState) -> bool {
    if !r.visible {
        return false;
    }
    for points in outlines {
        if points.is_empty() {
            continue;
        }
        for e in edges(r) {
            let (mut off_lo, mut off_hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in points {
                let o = Vec2::new(p.x, p.y).dot(e.normal);
                off_lo = off_lo.min(o);
                off_hi = off_hi.max(o);
            }
            let (lo, hi) = (Vec2::new(e.from.x, e.from.y).dot(e.dir), Vec2::new(e.to.x, e.to.y).dot(e.dir));
            let line = Vec2::new(e.from.x, e.from.y).dot(e.normal);
            let contact = if (off_hi - line).abs() <= 1e-6 {
                off_hi
            } else if (off_lo - line).abs() <= 1e-6 {
                off_lo
            } else {
                continue;
            };
            if (contact - line).abs() > 1e-6 {
                continue;
            }
            if side_reaches(points, &e, contact, lo, hi, 0.0) {
                return true;
            }
        }
    }
    false
}

/// Snap `rect`'s nearest side to the nearest ruler edge: its four corners are the outline.
pub fn snap_rect(rect: Rect, r: &RulerState, tol: f64) -> Option<Vec2> {
    if !(rect.x0.is_finite() && rect.y0.is_finite() && rect.x1.is_finite() && rect.y1.is_finite()) {
        return None;
    }
    let corners = [
        Point::new(rect.x0, rect.y0),
        Point::new(rect.x1, rect.y0),
        Point::new(rect.x1, rect.y1),
        Point::new(rect.x0, rect.y1),
        Point::new(rect.x0, rect.y0),
    ];
    snap_outline(&corners, r, tol)
}

/// Slide-space rect of a box's corners (rotation ignored: the drag works on bounding boxes).
pub fn bounds_of(points: &[Point]) -> Option<Rect> {
    let mut it = points.iter().filter(|p| p.x.is_finite() && p.y.is_finite());
    let first = *it.next()?;
    let mut r = Rect::new(first.x, first.y, first.x, first.y);
    for p in it {
        r = r.union(Rect::new(p.x, p.y, p.x, p.y));
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ruler(x: f64, y: f64, angle: f64) -> RulerState {
        RulerState { visible: true, x, y, angle, ..Default::default() }
    }

    #[test]
    fn angles_wrap_into_one_turn() {
        for (a, want) in [(0.0, 0.0), (45.0, 45.0), (360.0, 0.0), (-45.0, 315.0), (725.0, 5.0), (-720.0, 0.0)] {
            assert_eq!(normalize_angle(a), want, "{a}");
        }
        assert_eq!(normalize_angle(f64::NAN), 0.0);
        assert_eq!(normalize_angle(f64::INFINITY), 0.0);
        assert_eq!(normalize_angle(-0.0), 0.0);
        // A tiny negative angle rounds up to exactly 360 when 360 is added: that is a full turn,
        // not a hair past zero, and the normalized angle stays below 360.
        assert_eq!(normalize_angle(-1e-300), 0.0);
        assert_eq!(normalize_angle(-1e-15), 0.0);
        assert!((0.0..360.0).contains(&normalize_angle(-1e-9)), "{}", normalize_angle(-1e-9));
    }

    #[test]
    fn only_an_outline_that_reaches_the_edge_snaps_to_it() {
        let r = ruler(0.0, 0.0, 0.0);
        let top = -HALF_WIDTH;
        // A box whose bottom side lies 3 pt above the upper edge: the side reaches the edge.
        let box_ = [Point::new(240.0, top - 43.0), Point::new(340.0, top - 43.0), Point::new(340.0, top - 3.0), Point::new(240.0, top - 3.0)];
        assert!(snap_outline(&box_, &r, SNAP).is_some(), "the side reaches the edge");
        // The same side past the end of the body: the edge's line runs on, the edge does not.
        let past = [Point::new(500.0, top - 43.0), Point::new(520.0, top - 43.0), Point::new(520.0, top - 3.0), Point::new(500.0, top - 3.0)];
        assert!(snap_outline(&past, &r, SNAP).is_none(), "past the end of the body there is no edge");
        // A shape that reaches over the body but whose nearest side is past the edge's end does
        // not snap either: the part under the ruler is nowhere near the edge.
        let over = [Point::new(500.0, top - 3.0), Point::new(520.0, top - 3.0), Point::new(520.0, top - 100.0), Point::new(0.0, top - 100.0)];
        assert!(snap_outline(&over, &r, SNAP).is_none(), "the contact is past the end of the edge");
    }

    #[test]
    fn a_shift_snap_reaches_the_edge_past_the_outlines_own_start() {
        let r = ruler(0.0, 0.0, 45.0);
        let [edge, _] = edges(&r);
        let at = |p: Point| Vec2::new(p.x, p.y);
        let lo = at(edge.from).dot(edge.dir);
        let hi = at(edge.to).dot(edge.dir);
        let line = at(edge.from).dot(edge.normal);
        // A point 5 pt short of the edge's line and 4 pt past the end of the body: a horizontal
        // drag brings it back onto the edge's last stretch.
        let p = edge.dir * (hi + 4.0) + edge.normal * (line - 5.0);
        let point = Point::new(p.x, p.y);
        let (gap, move_by) = snap_points_along(&[point], &r, SNAP, 0).expect("the contact reaches the edge");
        assert!(gap < SNAP, "the movement is within the threshold: {gap}");
        assert!(move_by.y.abs() < 1e-9, "the movement stays on the axis: {move_by:?}");
        // The point now meets the edge's line, on the body itself.
        let moved = point + move_by;
        assert!((at(moved).dot(edge.normal) - line).abs() < 1e-6, "the point meets the edge");
        let along = at(moved).dot(edge.dir);
        assert!(along >= lo - 1e-6 && along <= hi + 1e-6, "and it is on the body: {along} not in {lo}..{hi}");
    }

    #[test]
    fn rotation_steps_follow_the_modifiers() {
        assert_eq!(rotation_step(false, false), 1.0);
        assert_eq!(rotation_step(true, false), 15.0);
        assert_eq!(rotation_step(true, true), 1.0, "Alt+Ctrl is the fine step");
    }

    #[test]
    fn edges_sit_either_side_of_the_centre_line() {
        let r = ruler(100.0, 100.0, 0.0);
        // Side +1 is the normal's side: below the centre line, since y points down the slide.
        let [a, b] = edges(&r);
        assert!((a.from.y - (100.0 + HALF_WIDTH)).abs() < 1e-9, "{a:?}");
        assert!((b.from.y - (100.0 - HALF_WIDTH)).abs() < 1e-9, "{b:?}");
        assert!((a.from.x - (100.0 - LENGTH / 2.0)).abs() < 1e-9);
        assert!((a.to.x - (100.0 + LENGTH / 2.0)).abs() < 1e-9);
        // A quarter turn puts the edges to the left and right.
        let r = ruler(100.0, 100.0, 90.0);
        let [a, b] = edges(&r);
        assert!((a.from.x - (100.0 - HALF_WIDTH)).abs() < 1e-9, "{a:?}");
        assert!((b.from.x - (100.0 + HALF_WIDTH)).abs() < 1e-9, "{b:?}");
    }

    #[test]
    fn projecting_a_point_lands_it_on_the_edge() {
        let r = ruler(100.0, 100.0, 0.0);
        let [a, b] = edges(&r);
        let _ = a;
        let q = b.project(Point::new(120.0, 40.0));
        assert!((q.x - 120.0).abs() < 1e-9 && (q.y - (100.0 - HALF_WIDTH)).abs() < 1e-9, "{q:?}");
        assert!(b.distance(Point::new(120.0, 40.0)) > 0.0);
        assert!((b.segment_distance(Point::new(120.0, 40.0)) - (100.0 - HALF_WIDTH - 40.0)).abs() < 1e-6);
    }

    #[test]
    fn a_stroke_near_an_edge_becomes_a_straight_line_along_it() {
        let r = ruler(300.0, 200.0, 0.0);
        let edge_y = 200.0 - HALF_WIDTH;
        // A wobbly stroke just above the top edge.
        let stroke: Vec<(f64, f64, f32)> = (0..20).map(|i| (220.0 + i as f64 * 8.0, edge_y - 3.0 + (i % 3) as f64, 0.6)).collect();
        let line = straighten(&stroke, &r, SNAP).expect("snapped");
        assert_eq!(line.len(), 2, "{line:?}");
        assert!((line[0].1 - edge_y).abs() < 1e-9 && (line[1].1 - edge_y).abs() < 1e-9, "{line:?}");
        assert!((line[0].0 - 220.0).abs() < 1e-9 && (line[1].0 - 372.0).abs() < 1e-9, "extent kept: {line:?}");
        assert_eq!((line[0].2, line[1].2), (0.6, 0.6), "pressure kept");
    }

    #[test]
    fn a_stroke_that_crosses_the_ruler_stays_freehand() {
        let r = ruler(300.0, 200.0, 0.0);
        // Drawn diagonally across the body and out below the lower edge: the last sample is 6 pt
        // from the edge, but the stroke crosses the line rather than following it.
        let stroke = [(240.0, 260.0, 1.0), (300.0, 245.0, 1.0), (360.0, 232.0, 1.0)];
        assert!(straighten(&stroke, &r, SNAP).is_none(), "a crossing stroke keeps its shape");
        // A circle around the edge: one sample sits on the line without the stroke following it.
        let ring: Vec<(f64, f64, f32)> = (0..16)
            .map(|i| {
                let a = f64::from(i) / 16.0 * std::f64::consts::TAU;
                (300.0 + 40.0 * a.cos(), 226.0 + 40.0 * a.sin(), 1.0)
            })
            .collect();
        assert!(straighten(&ring, &r, SNAP).is_none(), "a circle crossing the edge is not a line");
        // Past the end of the body is away from the edge, not on its extended line.
        let past_end = [(900.0, 222.0, 1.0), (940.0, 223.0, 1.0)];
        assert!(straighten(&past_end, &r, SNAP).is_none());
        // And a box there does not snap to the line either.
        let top = 200.0 - HALF_WIDTH;
        assert!(snap_rect(Rect::new(900.0, top - 43.0, 1000.0, top - 3.0), &r, SNAP).is_none());
    }

    #[test]
    fn a_stroke_away_from_the_ruler_stays_freehand() {
        let r = ruler(300.0, 200.0, 0.0);
        let stroke = [(100.0, 500.0, 1.0), (400.0, 520.0, 1.0)];
        assert!(straighten(&stroke, &r, SNAP).is_none());
        // Hidden: never snaps.
        let hidden = RulerState { visible: false, ..r };
        assert!(straighten(&stroke, &hidden, 10_000.0).is_none());
        // One sample is not a line.
        assert!(straighten(&stroke[..1], &r, SNAP).is_none());
        // Hostile values are refused, not drawn.
        assert!(straighten(&[(f64::NAN, 1.0, 1.0), (2.0, 3.0, 1.0)], &r, SNAP).is_none());
        // A hostile tolerance falls back to the normal threshold rather than refusing to snap.
        assert!(straighten(&[(300.0, 500.0, 1.0), (340.0, 500.0, 1.0)], &r, f64::NAN).is_none(), "far from the ruler");
        assert!(straighten(&[(300.0, 231.0, 1.0), (340.0, 232.0, 1.0)], &r, f64::NAN).is_some());
        // A degenerate stroke (both ends project to one spot) draws nothing.
        let dot = [(300.0, 260.0, 1.0), (300.0, 261.0, 1.0)];
        assert!(straighten(&dot, &r, SNAP).is_none());
    }

    #[test]
    fn a_box_snaps_its_nearest_side() {
        let r = ruler(300.0, 200.0, 0.0);
        let top = 200.0 - HALF_WIDTH;
        // A box whose top is 3 pt above the top edge.
        let rect = Rect::new(240.0, top - 43.0, 340.0, top - 3.0);
        let d = snap_rect(rect, &r, SNAP).expect("snapped");
        assert!((d.x).abs() < 1e-9 && (d.y - 3.0).abs() < 1e-9, "{d:?}");
        // Wider than the threshold: untouched.
        assert!(snap_rect(Rect::new(240.0, top - 60.0, 340.0, top - 20.0), &r, SNAP).is_none());
        // Straddling the edge: already aligned, no jump.
        assert!(snap_rect(Rect::new(240.0, top - 20.0, 340.0, top + 20.0), &r, SNAP).is_none());
        // A rotated ruler snaps perpendicular to its own edge.
        let r = ruler(0.0, 0.0, 90.0);
        let x = -HALF_WIDTH;
        let d = snap_rect(Rect::new(x + 2.0, -30.0, x + 42.0, 30.0), &r, SNAP).expect("snapped on x");
        assert!((d.x - -2.0).abs() < 1e-9 && d.y.abs() < 1e-9, "{d:?}");
    }

    #[test]
    fn a_box_snaps_to_a_turned_ruler_by_its_nearest_corner() {
        let r = ruler(300.0, 300.0, 45.0);
        let [e, _] = edges(&r);
        let n = e.normal;
        let line = Vec2::new(e.from.x, e.from.y).dot(n);
        // A 60x60 box whose nearest corner comes 4 pt inside the edge's side.
        let reach = 30.0 * n.x.abs() + 30.0 * n.y.abs();
        let at = line + reach + 4.0;
        let centre = Point::new(300.0, 300.0) + n * (at - Vec2::new(300.0, 300.0).dot(n));
        let rect = Rect::new(centre.x - 30.0, centre.y - 30.0, centre.x + 30.0, centre.y + 30.0);
        let d = snap_rect(rect, &r, SNAP).expect("snapped");
        // Along the normal only, and the box now touches the edge.
        assert!((d.x * n.y - d.y * n.x).abs() < 1e-6, "perpendicular: {d:?}");
        let moved = rect + d;
        let reach = 30.0 * n.x.abs() + 30.0 * n.y.abs();
        let mid = Vec2::new(moved.center().x, moved.center().y).dot(n);
        assert!((mid - line).abs() - reach <= 1e-6, "{:?} vs {line}", moved);
        assert!(snap_rect(moved, &r, SNAP).is_none(), "nothing left to snap");
    }

    #[test]
    fn rotating_about_a_point_keeps_it_fixed() {
        let r = ruler(100.0, 100.0, 0.0);
        let pivot = Point::new(100.0, 50.0);
        let out = rotate_about(&r, pivot, 90.0);
        assert!((out.angle - 90.0).abs() < 1e-9);
        // A quarter turn clockwise on screen takes the centre below the pivot to its left.
        assert!((out.x - 50.0).abs() < 1e-9 && (out.y - 50.0).abs() < 1e-9, "{out:?}");
        // Rotating back restores the state.
        let back = rotate_about(&out, pivot, -90.0);
        assert!((back.x - 100.0).abs() < 1e-9 && (back.y - 100.0).abs() < 1e-9);
        assert_eq!(back.angle, 0.0);
    }

    #[test]
    fn hit_tests_follow_the_rotation() {
        let r = ruler(0.0, 0.0, 90.0);
        assert!(contains(&r, Point::new(0.0, 400.0)), "along the turned body");
        assert!(!contains(&r, Point::new(400.0, 0.0)), "across it");
        assert!(on_dial(&r, Point::new(5.0, 0.0)));
        assert!(!on_dial(&r, Point::new(40.0, 0.0)));
    }

    #[test]
    fn an_outline_snaps_by_its_own_edge_not_its_box() {
        let r = ruler(300.0, 300.0, 45.0);
        let [e, _] = edges(&r);
        let n = e.normal;
        let line = Vec2::new(e.from.x, e.from.y).dot(n);
        // A diamond (a square turned 45°) whose nearest vertex comes 3 pt inside the edge. Its
        // axis-aligned box is more than twice as far out along the edge normal.
        let want = 50.0 * n.x.abs() + 3.0;
        let c = Point::new(300.0, 300.0) + n * (line + want - Vec2::new(300.0, 300.0).dot(n));
        let diamond = [Point::new(c.x + 50.0, c.y), Point::new(c.x, c.y + 50.0), Point::new(c.x - 50.0, c.y), Point::new(c.x, c.y - 50.0)];
        let d = snap_outline(&diamond, &r, SNAP).expect("the vertex snaps");
        assert!((d.hypot() - 3.0).abs() < 1e-6, "{d:?}");
        let moved: Vec<Point> = diamond.iter().map(|p| Point::new(p.x + d.x, p.y + d.y)).collect();
        let nearest = moved.iter().map(|p| Vec2::new(p.x, p.y).dot(n)).fold(f64::INFINITY, f64::min);
        assert!((nearest - line).abs() < 1e-6, "the nearest vertex is on the edge: {nearest} vs {line}");
        // The box around it straddles the line, so a box snap would find nothing at all.
        let box_ = Rect::new(c.x - 50.0, c.y - 50.0, c.x + 50.0, c.y + 50.0);
        assert!(snap_rect(box_, &r, SNAP).is_none());
    }

    #[test]
    fn the_shape_nearest_the_edge_decides_where_the_set_goes() {
        let r = ruler(300.0, 200.0, 0.0);
        let top = 200.0 - HALF_WIDTH;
        let far = vec![Point::new(240.0, top - 40.0), Point::new(340.0, top - 40.0)];
        let near = vec![Point::new(240.0, top - 6.0), Point::new(340.0, top - 6.0)];
        let d = snap_outlines(&[far, near], &r, SNAP).expect("the nearer one snaps");
        assert!(d.x.abs() < 1e-9 && (d.y - 6.0).abs() < 1e-9, "{d:?}");
    }

    /// The running distances of a growing stroke are the whole stroke's distances, and a ruler
    /// that moved is measured again.
    #[test]
    fn the_running_distances_match_a_whole_measurement() {
        let r = ruler(300.0, 200.0, 0.0);
        let samples: Vec<(f64, f64, f32)> = (0..12).map(|i| (240.0 + i as f64 * 8.0, 174.0 + f64::from(i % 3), 0.6)).collect();
        let mut running = EdgeDistances::measure(&samples[..1], &r);
        for n in 2..=samples.len() {
            running.push(&samples[..n], &r);
        }
        assert_eq!(running.nearest(), EdgeDistances::measure(&samples, &r).nearest());
        // A ruler that moved makes the old distances meaningless: the stroke is measured again.
        let moved = ruler(300.0, 210.0, 0.0);
        let mut running = EdgeDistances::measure(&samples, &r);
        running.push(&samples, &moved);
        assert_eq!(running.nearest(), EdgeDistances::measure(&samples, &moved).nearest());
    }

    /// A growing stroke's straight line is the whole stroke's line: the extent and both end
    /// pressures come from the running cache, not from a rescan of every sample.
    #[test]
    fn a_growing_stroke_keeps_the_whole_strokes_line() {
        let r = ruler(300.0, 200.0, 0.0);
        let edge_y = 200.0 - HALF_WIDTH;
        let samples: Vec<(f64, f64, f32)> =
            vec![(240.0, edge_y - 2.0, 0.1), (280.0, edge_y - 1.0, 0.2), (340.0, edge_y - 3.0, 0.9), (300.0, edge_y - 4.0, 0.6)];
        let mut running = EdgeDistances::measure(&samples[..1], &r);
        for n in 2..=samples.len() {
            running.push(&samples[..n], &r);
        }
        assert_eq!(straighten_with(&samples, &r, SNAP, &running), straighten(&samples, &r, SNAP));
        let line = straighten_with(&samples, &r, SNAP, &running).expect("the stroke snapped");
        assert!((line[0].0 - 240.0).abs() < 1e-6 && (line[1].0 - 340.0).abs() < 1e-6, "the whole extent: {line:?}");
        assert!((line[0].2 - 0.1).abs() < 1e-6 && (line[1].2 - 0.9).abs() < 1e-6, "the extreme samples' pressures: {line:?}");
    }

    /// Once a sample leaves the snap band, the cached distances must reject the stroke just as a
    /// whole measurement does, and a later near-edge sample must not hide the far one.
    #[test]
    fn a_sample_outside_the_snap_band_keeps_the_running_stroke_freehand() {
        let r = ruler(300.0, 200.0, 0.0);
        let edge_y = 200.0 - HALF_WIDTH;
        let samples: Vec<(f64, f64, f32)> = vec![(240.0, edge_y - 2.0, 0.1), (280.0, edge_y - 1.0, 0.2), (320.0, edge_y - 30.0, 0.9)];
        let mut running = EdgeDistances::measure(&samples[..1], &r);
        for n in 2..=samples.len() {
            running.push(&samples[..n], &r);
        }
        assert!(straighten(&samples, &r, SNAP).is_none());
        assert!(straighten_with(&samples, &r, SNAP, &running).is_none());
        let more = [(360.0, edge_y - 1.0, 0.4)];
        running.push(&more, &r);
        assert!(straighten_with(&more, &r, SNAP, &running).is_none(), "a stale near-edge sample cannot restore a snap");
    }

    /// A non-finite sample invalidates the running stroke even when the earlier samples were near
    /// the edge, so the preview falls back to freehand.
    #[test]
    fn a_non_finite_sample_stops_the_running_stroke_from_straightening() {
        let r = ruler(300.0, 200.0, 0.0);
        let edge_y = 200.0 - HALF_WIDTH;
        let samples = [(240.0, edge_y, 0.3), (f64::NAN, edge_y, 0.4)];
        let mut running = EdgeDistances::measure(&samples[..1], &r);
        running.push(&samples, &r);
        assert!(straighten(&samples, &r, SNAP).is_none());
        assert!(straighten_with(&samples, &r, SNAP, &running).is_none());
    }

    /// A stroke that runs out and back keeps the whole span it reached along the edge.
    #[test]
    fn a_stroke_that_runs_out_and_back_keeps_its_extent() {
        let r = ruler(300.0, 200.0, 0.0);
        let edge_y = 200.0 - HALF_WIDTH;
        // Out to x=340 and back to x=250, every sample within the snap band of the top edge.
        let stroke = [(220.0, edge_y - 2.0, 0.4), (340.0, edge_y - 3.0, 0.6), (250.0, edge_y - 1.0, 0.9)];
        let line = straighten(&stroke, &r, SNAP).expect("snapped");
        assert!((line[0].0 - 220.0).abs() < 1e-6 && (line[1].0 - 340.0).abs() < 1e-6, "the whole extent is kept: {line:?}");
        assert!(
            (line[0].2 - 0.4).abs() < 1e-6 && (line[1].2 - 0.6).abs() < 1e-6,
            "each end keeps the pressure of the sample that reached it: {line:?}"
        );
    }

    /// A U whose tips lie past both ends of the body never touches the edge, so it does not snap.
    #[test]
    fn a_u_shaped_outline_that_never_touches_the_edge_does_not_snap() {
        let r = ruler(0.0, 0.0, 0.0);
        let top = -HALF_WIDTH;
        // The two tips are 3 pt above the edge but past its ends (the body runs -480..480); the
        // bridge between them is far above, so nothing of the outline lands on the edge.
        let u = [Point::new(500.0, top - 3.0), Point::new(470.0, top - 60.0), Point::new(-470.0, top - 60.0), Point::new(-500.0, top - 3.0)];
        assert!(snap_outline(&u, &r, SNAP).is_none(), "nothing of it touches the edge");
        // The same outline with a tip inside the body does snap: that tip lands on the edge.
        let mut inside = u;
        inside[0] = Point::new(470.0, top - 3.0);
        assert!(snap_outline(&inside, &r, SNAP).is_some(), "a tip inside the extent touches it");
    }

    /// A Shift drag takes the side that runs over the edge even when both of its ends lie past the
    /// body's ends.
    #[test]
    fn a_shift_snap_takes_the_side_that_runs_over_the_edge() {
        let r = ruler(0.0, 0.0, 45.0);
        let [edge, _] = edges(&r);
        let at = |p: Point| Vec2::new(p.x, p.y);
        let lo = at(edge.from).dot(edge.dir);
        let hi = at(edge.to).dot(edge.dir);
        let line = at(edge.from).dot(edge.normal);
        let corner = |along: f64, off: f64| {
            let v = edge.dir * along + edge.normal * off;
            Point::new(v.x, v.y)
        };
        // A rectangle whose side runs past both ends of the body, 3 pt short of the edge: the side
        // aligns what it runs over, though neither of its corners lands on the body.
        let side = [corner(-500.0, line - 3.0), corner(500.0, line - 3.0), corner(500.0, line - 43.0), corner(-500.0, line - 43.0)];
        // Neither end of that side lands on the body: it runs from past one end to past the other.
        assert!(at(side[0]).dot(edge.dir) < lo && at(side[1]).dot(edge.dir) > hi, "both ends are past the body: {lo}..{hi}");
        let (gap, move_by) = snap_points_along(&side, &r, SNAP, 0).expect("the side runs over the edge");
        assert!(gap < SNAP, "{gap}");
        assert!(move_by.y.abs() < 1e-9, "the movement stays on the axis: {move_by:?}");
        // The same side entirely past the end of the body aligns nothing.
        let past = [corner(500.0, line - 3.0), corner(520.0, line - 3.0), corner(520.0, line - 43.0), corner(500.0, line - 43.0)];
        assert!(snap_points_along(&past, &r, SNAP, 0).is_none(), "past the end of the body there is no edge");
    }

    #[test]
    fn hostile_state_is_bounded() {
        let r =
            RulerState { visible: true, x: f64::INFINITY, y: -f64::INFINITY, angle: f64::NAN, manipulate: true, placed: true, ..Default::default() };
        let s = r.sanitized();
        assert_eq!((s.x, s.y, s.angle), (0.0, 0.0, 0.0));
        let s = RulerState { visible: true, x: 1e300, y: -1e300, angle: 1e300, ..Default::default() }.sanitized();
        assert_eq!((s.x, s.y), (MAX_OFFSET, -MAX_OFFSET));
        assert!(s.angle.is_finite() && (0.0..360.0).contains(&s.angle));
        let hidden = RulerState { visible: false, manipulate: true, ..Default::default() }.sanitized();
        assert!(!hidden.manipulate, "manipulation mode needs a visible ruler");
    }
}
