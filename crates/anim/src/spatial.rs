//! The spatial canvas camera (#2352): where each slide lands in the viewport when the camera looks at one slide.
//!
//! A [`Placement`] puts a slide on the canvas. The camera is a placement too: it is the pose from
//! which the slide of that placement fills the viewport exactly, so looking "at" a slide means
//! using its own placement. Moving between slides is [`lerp_camera`] between two placements, and
//! [`project_slide`] says where any other slide falls in the viewport at that moment.
//!
//! Conventions (ours): lengths in points, angles in degrees, y down. A turn is `Rz · Rx · Ry`
//! applied to a column vector (yaw about the vertical axis first, then pitch, then roll), and a
//! positive depth `z` is nearer the viewer. Perspective is the camera's distance in slide widths;
//! 0 is flat. Every function accepts hostile numbers and never panics.

use deckcraft_model::spatial::Placement;

/// The camera's pose; the same numbers as a [`Placement`].
pub type Camera = Placement;

/// Where one slide falls in the viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projected {
    /// Corners (top left, top right, bottom right, bottom left) in viewport units: 0..1 across
    /// and down when the slide fills the viewport.
    pub quad: [[f64; 2]; 4],
    /// Mean depth in the camera's view; larger is nearer. Draw in increasing order.
    pub depth: f64,
}

type V3 = [f64; 3];

fn turn(p: V3, rot_x: f64, rot_y: f64, rot_z: f64) -> V3 {
    let (sx, cx) = rot_x.to_radians().sin_cos();
    let (sy, cy) = rot_y.to_radians().sin_cos();
    let (sz, cz) = rot_z.to_radians().sin_cos();
    // Ry, then Rx, then Rz.
    let a = [p[0] * cy + p[2] * sy, p[1], -p[0] * sy + p[2] * cy];
    let b = [a[0], a[1] * cx - a[2] * sx, a[1] * sx + a[2] * cx];
    [b[0] * cz - b[1] * sz, b[0] * sz + b[1] * cz, b[2]]
}

/// The inverse of [`turn`]: Rz⁻¹, then Rx⁻¹, then Ry⁻¹.
fn unturn(p: V3, rot_x: f64, rot_y: f64, rot_z: f64) -> V3 {
    let (sx, cx) = (-rot_x).to_radians().sin_cos();
    let (sy, cy) = (-rot_y).to_radians().sin_cos();
    let (sz, cz) = (-rot_z).to_radians().sin_cos();
    let a = [p[0] * cz - p[1] * sz, p[0] * sz + p[1] * cz, p[2]];
    let b = [a[0], a[1] * cx - a[2] * sx, a[1] * sx + a[2] * cx];
    [b[0] * cy + b[2] * sy, b[1], -b[0] * sy + b[2] * cy]
}

/// The camera `t` of the way from `a` to `b` (`t` clamped to 0..1, NaN is 0): position and depth
/// linearly, scale in log space so a zoom feels even, angles along the shorter arc.
pub fn lerp_camera(a: Camera, b: Camera, t: f64) -> Camera {
    let (a, b) = (a.sanitized(), b.sanitized());
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let lin = |p: f64, q: f64| p + (q - p) * t;
    let arc = |p: f64, q: f64| p + ((q - p + 180.0).rem_euclid(360.0) - 180.0) * t;
    Camera {
        x: lin(a.x, b.x),
        y: lin(a.y, b.y),
        z: lin(a.z, b.z),
        scale: (a.scale.ln() + (b.scale.ln() - a.scale.ln()) * t).exp(),
        rot_x: arc(a.rot_x, b.rot_x),
        rot_y: arc(a.rot_y, b.rot_y),
        rot_z: arc(a.rot_z, b.rot_z),
    }
    .sanitized()
}

/// Where a slide of `slide` (width, height) points placed at `placement` falls in the viewport seen
/// by `camera`, with `perspective` the camera's distance in slide widths (0 or less: flat). `None`
/// when the slide is behind the camera or the numbers cannot be projected.
pub fn project_slide(camera: &Camera, placement: &Placement, slide: (f64, f64), perspective: f64) -> Option<Projected> {
    let (cam, pl) = (camera.sanitized(), placement.sanitized());
    let (w, h) = slide;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let dist = if perspective.is_finite() && perspective > 0.0 { perspective.min(1.0e4) * w } else { 0.0 };
    let corners = [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
    let mut quad = [[0.0; 2]; 4];
    let mut depth = 0.0;
    for (i, c) in corners.iter().enumerate() {
        let local = [c[0] * w * pl.scale, c[1] * h * pl.scale, 0.0];
        let t = turn(local, pl.rot_x, pl.rot_y, pl.rot_z);
        let world = [t[0] + pl.x, t[1] + pl.y, t[2] + pl.z];
        let rel = [(world[0] - cam.x) / cam.scale, (world[1] - cam.y) / cam.scale, (world[2] - cam.z) / cam.scale];
        let v = unturn(rel, cam.rot_x, cam.rot_y, cam.rot_z);
        let k = if dist > 0.0 {
            let away = dist - v[2];
            if away <= dist * 1.0e-3 {
                return None;
            }
            dist / away
        } else {
            1.0
        };
        let (u, d) = (v[0] * k / w + 0.5, v[1] * k / h + 0.5);
        if !(u.is_finite() && d.is_finite()) {
            return None;
        }
        quad[i] = [u, d];
        depth += v[2] / 4.0;
    }
    Some(Projected { quad, depth })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLIDE: (f64, f64) = (960.0, 540.0);

    fn placements() -> Vec<Placement> {
        vec![
            Placement::default(),
            Placement { x: 900.0, y: -200.0, scale: 0.4, ..Placement::default() },
            Placement { x: 1800.0, y: 300.0, rot_y: 35.0, ..Placement::default() },
            Placement { x: 2500.0, y: -100.0, z: 200.0, scale: 1.2, rot_x: 20.0, rot_y: 0.0, rot_z: -10.0 },
            Placement { x: -300.0, y: 900.0, z: 0.0, scale: 3.0, rot_x: -40.0, rot_y: 70.0, rot_z: 130.0 },
        ]
    }

    #[test]
    fn looking_at_a_slide_makes_it_fill_the_viewport() {
        for p in placements() {
            for perspective in [0.0, 2.0] {
                let q = project_slide(&p, &p, SLIDE, perspective).expect("visible").quad;
                for (got, want) in q.iter().zip([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]) {
                    assert!((got[0] - want[0]).abs() < 1e-9 && (got[1] - want[1]).abs() < 1e-9, "{p:?} {q:?}");
                }
            }
        }
    }

    #[test]
    fn a_neighbour_sits_to_the_side_and_a_zoomed_out_view_shrinks_it() {
        let ps = placements();
        let beside = project_slide(&ps[0], &ps[1], SLIDE, 0.0).expect("visible").quad;
        assert!(beside[0][0] > 1.0, "the slide to the right starts beyond the right edge: {beside:?}");
        let far = Camera { scale: 4.0, ..ps[0] };
        let small = project_slide(&far, &ps[0], SLIDE, 0.0).expect("visible").quad;
        assert!((small[1][0] - small[0][0] - 0.25).abs() < 1e-9, "four times the scale shows the slide a quarter as wide: {small:?}");
    }

    #[test]
    fn perspective_makes_a_nearer_edge_larger() {
        let cam = Placement::default();
        let turned = Placement { rot_y: 40.0, ..Placement::default() };
        let q = project_slide(&cam, &turned, SLIDE, 1.5).expect("visible").quad;
        let (left, right) = (q[3][1] - q[0][1], q[2][1] - q[1][1]);
        assert!((left - right).abs() > 1e-3, "the two vertical edges differ in length: {left} {right}");
        let flat = project_slide(&cam, &turned, SLIDE, 0.0).expect("visible").quad;
        assert!(((flat[3][1] - flat[0][1]) - (flat[2][1] - flat[1][1])).abs() < 1e-9, "flat has no foreshortening");
    }

    #[test]
    fn a_slide_behind_the_camera_is_not_drawn() {
        let behind = Placement { z: 5000.0, ..Placement::default() };
        assert!(project_slide(&Placement::default(), &behind, SLIDE, 1.0).is_none());
    }

    #[test]
    fn the_move_runs_from_one_pose_to_the_other_by_the_short_way() {
        let (a, b) =
            (Placement { rot_z: 350.0, scale: 1.0, ..Placement::default() }, Placement { x: 100.0, rot_z: 10.0, scale: 4.0, ..Placement::default() });
        assert_eq!(lerp_camera(a, b, 0.0), a.sanitized());
        let end = lerp_camera(a, b, 1.0);
        assert!((end.x - 100.0).abs() < 1e-9 && (end.scale - 4.0).abs() < 1e-9 && (end.rot_z.rem_euclid(360.0) - 10.0).abs() < 1e-9);
        let mid = lerp_camera(a, b, 0.5);
        assert!((mid.scale - 2.0).abs() < 1e-9, "scale halves in log space: {mid:?}");
        assert!(mid.rot_z.rem_euclid(360.0) < 1e-9 || (mid.rot_z.rem_euclid(360.0) - 360.0).abs() < 1e-9, "350 to 10 passes 0, not 180: {mid:?}");
    }

    #[test]
    fn hostile_numbers_never_panic_or_escape() {
        let bad = Placement { x: f64::NAN, y: f64::INFINITY, z: 1.0e300, scale: 0.0, rot_x: f64::NAN, rot_y: 1.0e300, rot_z: f64::NEG_INFINITY };
        let c = lerp_camera(bad, Placement::default(), f64::NAN);
        assert!(c.x.is_finite() && c.scale > 0.0);
        let _ = project_slide(&bad, &bad, SLIDE, f64::NAN);
        let _ = project_slide(&c, &bad, (0.0, f64::NAN), -1.0);
        let _ = project_slide(&Placement::default(), &bad, SLIDE, 1.0e300);
    }
}
