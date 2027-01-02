//! Candidates for layout review, using shape frames rather than painted pixels.

use deckcraft_geom::Rect;
use deckcraft_model::resolve::{self, Ctx};
use serde_json::{Value, json};

use crate::cmd::{bad, opt_usize_param};
use crate::{Result, Session};

pub(super) fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "review.overlaps";
    const MAX_PAIRS: usize = 200;
    const MAX_CHECKS: usize = 100_000;
    const EPS: f64 = 0.5 / deckcraft_geom::EMU_PER_PT;

    let st = s.doc()?;
    let index = opt_usize_param(p, "index", CMD)?.unwrap_or(st.selection.slide);
    let slide = st.doc.slides.get(index).ok_or_else(|| bad(CMD, format!("no slide {index}")))?;
    let ctx = Ctx::for_slide(&st.doc, slide).ok_or_else(|| bad(CMD, "cannot resolve shapes without a slide master"))?;
    let size = st.doc.slide_size;
    let page = Rect::new(0.0, 0.0, size.width, size.height);
    let mut frames = Vec::new();
    for (z, shape) in slide.shapes.iter().enumerate() {
        if shape.hidden || shape.is_line() {
            continue;
        }
        let x = resolve::xfrm(&ctx, shape);
        if !x.is_finite() || x.w <= 0.0 || x.h <= 0.0 {
            continue;
        }
        let r = x.bounds().intersect(page);
        if r.width() > EPS && r.height() > EPS {
            frames.push((z, r));
        }
    }

    // Stop at the first disjoint x interval. Also bound work on dense slides where
    // every frame spans the full width but containment leaves no pairs to return.
    frames.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
    let mut pairs = Vec::new();
    let mut checks = 0;
    let mut truncated = false;
    'scan: for (i, &(za, a)) in frames.iter().enumerate() {
        for &(zb, b) in &frames[i + 1..] {
            if b.x0 >= a.x1 {
                break;
            }
            if checks == MAX_CHECKS {
                truncated = true;
                break 'scan;
            }
            checks += 1;
            let r = a.intersect(b);
            if r.width() <= EPS || r.height() <= EPS || r == a || r == b {
                continue;
            }
            if pairs.len() == MAX_PAIRS {
                truncated = true;
                break 'scan;
            }
            pairs.push(json!({
                "back": slide.shapes[za.min(zb)].id, "front": slide.shapes[za.max(zb)].id,
                "box": [r.x0, r.y0, r.width(), r.height()],
            }));
        }
    }
    Ok(json!({"index":index, "slideId":slide.id, "pairs":pairs, "truncated":truncated}))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use deckcraft_geom::Xfrm;
    use deckcraft_model::{Shape, ShapeId};
    use serde_json::json;

    use crate::Session;

    fn shape(id: u32, x: f64, y: f64, w: f64, h: f64) -> Shape {
        Shape { id: ShapeId(id), xfrm: Some(Xfrm::new(x, y, w, h)), ..Default::default() }
    }

    fn session(shapes: Vec<Shape>) -> Session {
        let mut s = Session::with_new();
        let p = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        Arc::make_mut(&mut p.slides[0]).shapes = shapes;
        s
    }

    #[test]
    fn review_overlaps_reports_partial_intersections_in_drawing_order() {
        let mut s = session(vec![
            shape(4, 80.0, 20.0, 100.0, 60.0),
            shape(2, 10.0, 10.0, 100.0, 60.0),
            shape(3, 10.0, 10.0, 10.0, 10.0),
            shape(5, 180.0, 20.0, 10.0, 60.0),
            Shape { hidden: true, ..shape(6, 90.0, 50.0, 50.0, 60.0) },
            Shape { kind: deckcraft_model::ShapeKind::Connector { start: None, end: None }, ..shape(9, 90.0, 50.0, 50.0, 60.0) },
            shape(7, -50.0, 10.0, 40.0, 80.0),
            shape(8, -20.0, 20.0, 20.0, 90.0),
        ]);
        s.execute("slide.new", &json!({"layout":"blank"})).unwrap();
        let before = s.execute("document.inspect", &json!({})).unwrap();
        assert_eq!(s.execute("review.overlaps", &json!({})).unwrap()["pairs"], json!([]));
        let result = s.execute("review.overlaps", &json!({"index":0})).unwrap();
        assert_eq!(result["pairs"], json!([{"back":4,"front":2,"box":[80.0,20.0,30.0,50.0]}]));
        assert_eq!(result["truncated"], false);
        assert!(s.execute("review.overlaps", &json!({"index":2})).is_err());
        assert_eq!(s.execute("document.inspect", &json!({})).unwrap(), before);
    }

    #[test]
    fn review_overlaps_resolves_rotation_and_limits_dense_results() {
        let mut rotated = shape(1, 50.0, 0.0, 20.0, 100.0);
        rotated.xfrm.as_mut().unwrap().rot = 90.0;
        let mut s = session(vec![rotated, shape(2, 0.0, 20.0, 20.0, 50.0)]);
        let result = s.execute("review.overlaps", &json!({})).unwrap();
        assert_eq!(result["pairs"].as_array().unwrap().len(), 1);
        let mut s = session((1..=30).map(|i| shape(i, f64::from(i), 0.0, 100.0, 60.0)).collect());
        let result = s.execute("review.overlaps", &json!({})).unwrap();
        assert_eq!(result["pairs"].as_array().unwrap().len(), 200);
        assert_eq!(result["truncated"], true);
        let mut s = session((1..=450).map(|i| shape(i, 0.0, 0.0, 100.0, 60.0)).collect());
        let result = s.execute("review.overlaps", &json!({})).unwrap();
        assert_eq!(result["pairs"], json!([]));
        assert_eq!(result["truncated"], true);
    }
}
