use super::{ColorRef, Fill, Geom, Line, NO_ID_SPACE, Result, Session, Value, bad, bool_or, id_param, json, str_param, usize_param, xfrm_of};

pub(super) fn sites(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id_param(p, "id", "shape.sites")?.ok_or_else(|| bad("shape.sites", "missing `id`"))?;
    let st = s.doc()?;
    // In slide space, as shape.connect uses them, for a shape inside a group too.
    let v = crate::connect::sites_of(&st.doc, &st.selection, st.shapes(), id).ok_or_else(|| bad("shape.sites", "no such shape"))?;
    Ok(json!(v.iter().map(|q| [q.x, q.y]).collect::<Vec<_>>()))
}

pub(super) fn connect(s: &mut Session, p: &Value) -> Result<Value> {
    let (Some(from), Some(to)) = (id_param(p, "from", "shape.connect")?, id_param(p, "to", "shape.connect")?) else {
        return Err(bad("shape.connect", "missing `from` / `to`"));
    };
    let st = s.doc()?;
    // Anywhere in the slide's tree: a shape inside a group takes a connector too (PowerPoint
    // glues to grouped shapes), its sites where the group draws them.
    let site_list = |id| {
        crate::connect::sites_of(&st.doc, &st.selection, st.shapes(), id)
            .ok_or_else(|| bad("shape.connect", format!("no shape {} on the current slide", id.0)))
    };
    let (a, b) = (site_list(from)?, site_list(to)?);
    if a.is_empty() || b.is_empty() {
        return Err(bad("shape.connect", "both shapes need connection sites (lines and groups have none)"));
    }
    let pick = |v: &[deckcraft_geom::Point], key: &str| usize_param(p, key).filter(|i| *i < v.len());
    // A site left unsaid is the one facing the other shape along the dominant direction between
    // the two (a box mostly below is left from the bottom), which is where a person glues an
    // arrow; "the closest pair" chose a side site for a diagonal neighbour and crossed boxes.
    // The direction runs between the shapes' box centres: the mean of the sites is off-centre
    // for a shape whose sites are not symmetric (a triangle's lie mostly along its base).
    // In slide space, as the sites are: a shape inside a group is placed where the group draws it.
    let centre = |id| {
        crate::connect::locate(&st.doc, &st.selection, st.shapes(), id)
            .map(|(sh, to_abs)| to_abs * xfrm_of(&st.doc, &st.selection, sh).center())
            .unwrap_or_default()
    };
    let (ca, cb) = (centre(from), centre(to));
    // A tie goes to the lowest site index: an exact diagonal leaves a box from its bottom (site 2,
    // before the right side, 3) and enters the other at its top (0, before the left side, 1), and
    // shapes with one centre, where every direction is as good, both take site 0.
    let site_cos = |v: &[deckcraft_geom::Point], c: deckcraft_geom::Point, dx: f64, dy: f64| {
        let len = dx.hypot(dy).max(1e-9);
        v.iter()
            .map(|q| {
                let (sx, sy) = (q.x - c.x, q.y - c.y);
                (sx * dx + sy * dy) / (sx.hypot(sy).max(1e-9) * len)
            })
            .collect::<Vec<f64>>()
    };
    let facing = |cos: &[f64]| {
        let best = cos.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        cos.iter().position(|x| *x >= best - 1e-9).unwrap_or(0)
    };
    // Whether the segment p0–p1 passes through the interior of a shape drawn by `path` (slide
    // space). Its crossings with the flattened outline split the segment into pieces, and a piece
    // whose middle is inside the shape means it ran through. Grazing an edge or a corner has no
    // such piece. The outline, not the box: sites sit on it, and a preset's can be well inside its
    // box (a triangle's slanted edge, an ellipse's diagonal point).
    fn crosses_path(p0: deckcraft_geom::Point, p1: deckcraft_geom::Point, path: &deckcraft_geom::BezPath) -> bool {
        use deckcraft_geom::KurboShape;
        let d = p1 - p0;
        let mut ts = vec![0.0f64, 1.0];
        let (mut start, mut last) = (deckcraft_geom::Point::ZERO, deckcraft_geom::Point::ZERO);
        let mut edge = |q0: deckcraft_geom::Point, q1: deckcraft_geom::Point| {
            let e = q1 - q0;
            let den = d.x * e.y - d.y * e.x;
            if den.abs() <= 1e-12 {
                return;
            }
            let r = q0 - p0;
            let t = (r.x * e.y - r.y * e.x) / den;
            let u = (r.x * d.y - r.y * d.x) / den;
            if t > 1e-9 && t < 1.0 - 1e-9 && (-1e-9..=1.0 + 1e-9).contains(&u) {
                ts.push(t);
            }
        };
        deckcraft_geom::preset_flatten(path, &mut |el| match el {
            deckcraft_geom::PathEl::MoveTo(q) => {
                start = q;
                last = q;
            }
            deckcraft_geom::PathEl::LineTo(q) => {
                edge(last, q);
                last = q;
            }
            deckcraft_geom::PathEl::ClosePath => {
                edge(last, start);
                last = start;
            }
            _ => {}
        });
        ts.sort_by(f64::total_cmp);
        ts.windows(2).any(|w| w[1] - w[0] > 1e-6 && path.winding(p0 + d * ((w[0] + w[1]) / 2.0)) != 0)
    }
    // Each shape's outline in slide space, where its sites are.
    let slide_outline = |id| {
        crate::connect::locate(&st.doc, &st.selection, st.shapes(), id).map(|(sh, to_abs)| {
            let x = xfrm_of(&st.doc, &st.selection, sh);
            let mut path = deckcraft_render::shape_geometry(sh, x.w, x.h).outline();
            path.apply_affine(to_abs * x.affine());
            path
        })
    };
    // With one site given, the other end is the site of the other shape closest to it, as before;
    // the facing rule is for the case where neither is given.
    let closest = |v: &[deckcraft_geom::Point], to: deckcraft_geom::Point| {
        let mut best = (f64::MAX, 0);
        for (i, q) in v.iter().enumerate() {
            let d = (*q - to).hypot();
            if d < best.0 {
                best = (d, i);
            }
        }
        best.1
    };
    let (ia, ib) = match (pick(&a, "fromSite"), pick(&b, "toSite")) {
        (Some(i), Some(j)) => (i, j),
        (Some(i), None) => (i, closest(&b, a[i])),
        (None, Some(j)) => (closest(&a, b[j]), j),
        (None, None) => {
            let (dx, dy) = (cb.x - ca.x, cb.y - ca.y);
            let (cos_a, cos_b) = (site_cos(&a, ca, dx, dy), site_cos(&b, cb, -dx, -dy));
            let pair = (facing(&cos_a), facing(&cos_b));
            // The facing pair can still run through a shape when one shape is much wider than
            // the other (a header over a child near its right end): the header's right site
            // faces the child's centre, but the segment enters the child through its top edge.
            // When it crosses either outline, take the best-aligned pair that crosses neither;
            // when every pair crosses (concentric shapes), keep the facing pair.
            match (slide_outline(from), slide_outline(to)) {
                (Some(pa), Some(pb)) if crosses_path(a[pair.0], b[pair.1], &pa) || crosses_path(a[pair.0], b[pair.1], &pb) => {
                    let mut best: Option<(usize, usize, f64, f64)> = None;
                    for (i, qa) in a.iter().enumerate() {
                        for (j, qb) in b.iter().enumerate() {
                            if crosses_path(*qa, *qb, &pa) || crosses_path(*qa, *qb, &pb) {
                                continue;
                            }
                            let score = cos_a[i] + cos_b[j];
                            let len = (*qb - *qa).hypot();
                            if best.is_none_or(|(_, _, s, l)| score > s + 1e-9 || ((score - s).abs() <= 1e-9 && len < l - 1e-9)) {
                                best = Some((i, j, score, len));
                            }
                        }
                    }
                    best.map_or(pair, |(i, j, _, _)| (i, j))
                }
                _ => pair,
            }
        }
    };
    let (p0, p1) = (a[ia], b[ib]);
    let id = match id_param(p, "id", "shape.connect")? {
        // The ends are in slide space and rerouting follows the slide's own connectors, so a line
        // inside a group would be drawn in the group's space and never follow its shapes.
        Some(id) if !st.shapes().iter().any(|sh| sh.id == id) && st.shape(id).is_some_and(|sh| sh.is_line()) => {
            return Err(bad("shape.connect", "`id` names a line inside a group; ungroup it first, or leave `id` out for a new connector"));
        }
        Some(id) => id,
        None => {
            let preset = str_param(p, "preset").unwrap_or("straightConnector1");
            let r = s.execute("shape.insert", &json!({"preset": preset, "rect": [p0.x, p0.y, 1.0, 1.0]}))?;
            deckcraft_model::ShapeId(r.get("id").and_then(Value::as_u64).ok_or_else(|| bad("shape.connect", "insert failed"))? as u32)
        }
    };
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("shape.connect", "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(list, id).ok_or_else(|| bad("shape.connect", "no such line"))?;
        if !sh.is_line() {
            return Err(bad("shape.connect", "`id` is not a line or connector"));
        }
        sh.xfrm = Some(crate::tools::line_xfrm(p0, p1, 0.0));
        sh.kind = deckcraft_model::ShapeKind::Connector { start: Some((from, ia as u32)), end: Some((to, ib as u32)) };
        Ok(())
    })?;
    Ok(json!({"id": id.0, "fromSite": ia, "toSite": ib}))
}

/// Path data through `pts` (shape-local): straight segments, or a Catmull-Rom curve as cubics.
pub fn freeform_path(pts: &[deckcraft_geom::Point], closed: bool, smooth: bool) -> String {
    let f = |v: f64| {
        let s = format!("{:.2}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let mut d = format!("M {} {}", f(pts[0].x), f(pts[0].y));
    let n = pts.len();
    if smooth && n > 2 {
        let at = |i: isize| -> deckcraft_geom::Point {
            if closed { pts[i.rem_euclid(n as isize) as usize] } else { pts[i.clamp(0, n as isize - 1) as usize] }
        };
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs as isize {
            let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            let c1 = p1 + (p2 - p0) / 6.0;
            let c2 = p2 - (p3 - p1) / 6.0;
            d += &format!(" C {} {} {} {} {} {}", f(c1.x), f(c1.y), f(c2.x), f(c2.y), f(p2.x), f(p2.y));
        }
    } else {
        for q in &pts[1..] {
            d += &format!(" L {} {}", f(q.x), f(q.y));
        }
    }
    if closed {
        d += " Z";
    }
    d
}

pub(super) fn freeform(s: &mut Session, p: &Value) -> Result<Value> {
    let pts: Vec<deckcraft_geom::Point> = p
        .get("points")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| Some(deckcraft_geom::Point::new(v.get(0)?.as_f64()?, v.get(1)?.as_f64()?)))
                .filter(|q| q.x.is_finite() && q.y.is_finite())
                .take(crate::tools::MAX_GESTURE_POINTS)
                .collect()
        })
        .unwrap_or_default();
    if pts.len() < 2 {
        return Err(bad("shape.freeform", "need at least two points"));
    }
    let closed = bool_or(p, "closed", false) && pts.len() > 2;
    let smooth = bool_or(p, "smooth", false);
    let mut bb = deckcraft_geom::Rect::from_points(pts[0], pts[0]);
    for q in &pts {
        bb = bb.union_pt(*q);
    }
    let (w, h) = (bb.width().max(1.0), bb.height().max(1.0));
    let local: Vec<deckcraft_geom::Point> = pts.iter().map(|q| deckcraft_geom::Point::new(q.x - bb.x0, q.y - bb.y0)).collect();
    let d = freeform_path(&local, closed, smooth);
    // Closed shapes take the default shape style, open paths the line style.
    let r = s.execute("shape.insert", &json!({"preset": if closed { "rect" } else { "line" }, "rect": [bb.x0, bb.y0, w, h]}))?;
    let id = deckcraft_model::ShapeId(r.get("id").and_then(Value::as_u64).ok_or_else(|| bad("shape.freeform", "insert failed"))? as u32);
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("shape.freeform", "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(list, id).ok_or_else(|| bad("shape.freeform", "insert failed"))?;
        sh.geom = Geom::Custom {
            paths: vec![deckcraft_model::CustomPath {
                w,
                h,
                d: d.clone(),
                fill: if closed { deckcraft_geom::preset::FillMode::Norm } else { deckcraft_geom::preset::FillMode::None },
                stroke: true,
            }],
        };
        sh.xfrm = Some(deckcraft_geom::Xfrm::new(bb.x0, bb.y0, w, h));
        sh.kind = deckcraft_model::ShapeKind::Shape;
        sh.name = format!("Freeform {}", id.0);
        Ok(())
    })?;
    Ok(json!({"id": id.0}))
}

/// Draw › Ink to Shape: each recognisable stroke of the slide's ink becomes a preset shape
/// outlined in the stroke's colour and width; the rest stays ink. One undo step.
pub(super) fn ink_to_shape(s: &mut Session, _p: &Value) -> Result<Value> {
    use crate::inkshape::{Recognized, recognize};
    use deckcraft_model::{Shape, ShapeId, ShapeKind};
    let shapes = s.doc()?.shapes();
    let Some(ink) = shapes.iter().find(|sh| matches!(sh.kind, ShapeKind::Ink { .. })) else {
        return Ok(json!({"shapes": [], "kept": 0}));
    };
    let (ink_id, off) = (ink.id, ink.xfrm.map(|x| (x.x, x.y)).unwrap_or((0.0, 0.0)));
    let ShapeKind::Ink { strokes } = &ink.kind else { return Ok(json!({"shapes": [], "kept": 0})) };
    let found: Vec<Option<Recognized>> = strokes
        .iter()
        .map(|st| if st.highlighter { None } else { recognize(&st.points.iter().map(|(x, y, _)| (x + off.0, y + off.1)).collect::<Vec<_>>()) })
        .collect();
    if found.iter().all(Option::is_none) {
        return Ok(json!({"shapes": [], "kept": strokes.len()}));
    }
    s.edit(|doc, sel| {
        let mut new = vec![];
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("draw.inkToShape", "no slide"))?;
        let Some(pos) = list.iter().position(|sh| sh.id == ink_id) else { return Err(bad("draw.inkToShape", "ink gone")) };
        let ShapeKind::Ink { strokes } = &mut list[pos].kind else { return Err(bad("draw.inkToShape", "not ink")) };
        let all = std::mem::take(strokes);
        let mut kept = vec![];
        let mut made = vec![];
        for (st, r) in all.into_iter().zip(found.iter()) {
            let Some(r) = r else {
                kept.push(st);
                continue;
            };
            let (preset, xfrm) = match *r {
                Recognized::Line { x0, y0, x1, y1 } => {
                    ("line", crate::tools::line_xfrm(deckcraft_geom::Point::new(x0, y0), deckcraft_geom::Point::new(x1, y1), 0.0))
                }
                Recognized::Rect { x, y, w, h } => ("rect", deckcraft_geom::Xfrm::new(x, y, w, h)),
                Recognized::Ellipse { x, y, w, h } => ("ellipse", deckcraft_geom::Xfrm::new(x, y, w, h)),
                Recognized::Triangle { x, y, w, h, flip_v } => ("triangle", deckcraft_geom::Xfrm { flip_v, ..deckcraft_geom::Xfrm::new(x, y, w, h) }),
            };
            made.push((preset, xfrm, st.color, st.width));
        }
        let remaining = kept.len();
        *strokes = kept;
        if remaining == 0 {
            list.remove(pos);
        }
        for (preset, xfrm, color, width) in made {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("draw.inkToShape", NO_ID_SPACE))?);
            let name = format!(
                "{} {}",
                match preset {
                    "line" => "Straight Connector",
                    "rect" => "Rectangle",
                    "ellipse" => "Oval",
                    _ => "Isosceles Triangle",
                },
                id.0
            );
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("draw.inkToShape", "no slide"))?;
            list.push(Shape {
                id,
                name,
                xfrm: Some(xfrm),
                geom: Geom::preset(preset),
                fill: Some(Fill::None),
                line: Some(Line::solid(ColorRef::rgb(color), width.clamp(0.25, 100.0))),
                kind: ShapeKind::Shape,
                ..Default::default()
            });
            new.push(id);
        }
        sel.shapes = new.clone();
        Ok(json!({"shapes": new.iter().map(|i| i.0).collect::<Vec<_>>(), "kept": remaining}))
    })
}
