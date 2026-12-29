//! A geometry check for automation. An intentional bleed can cross an edge too.

use serde_json::{Value, json};

use super::{Result, Session, bad, opt_usize_param};

pub(super) fn inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "slide.offCanvas";
    let st = s.doc()?;
    let index = opt_usize_param(p, "index", CMD)?.unwrap_or(st.selection.slide);
    let slide = st.doc.slides.get(index).ok_or_else(|| bad(CMD, format!("no slide {index}")))?;
    if st.doc.masters.is_empty() {
        return Err(bad(CMD, "cannot resolve shape placements without a slide master"));
    }
    let size = st.doc.slide_size;
    let placed = deckcraft_render::place_slide(&st.doc, index);
    let mut shapes = Vec::new();
    // Ignore rotation noise smaller than half a DrawingML coordinate unit.
    let over = |d: f64| if d > 0.5 / deckcraft_geom::EMU_PER_PT { d } else { 0.0 };
    for shape in placed.shapes.iter().filter(|sh| !sh.is_group) {
        let r = shape.rect;
        let (left, top) = (over(-r.x0), over(-r.y0));
        let (right, bottom) = (over(r.x1 - size.width), over(r.y1 - size.height));
        if left + top + right + bottom > 0.0 {
            shapes.push(json!({
                "id": shape.id, "box": [r.x0, r.y0, r.width(), r.height()],
                "left": left, "top": top, "right": right, "bottom": bottom,
            }));
        }
    }
    Ok(json!({"index": index, "slideId": slide.id, "shapes": shapes}))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use deckcraft_geom::Xfrm;
    use deckcraft_model::{Shape, ShapeId, ShapeKind};
    use serde_json::json;

    use crate::Session;

    fn shape(id: u32, xfrm: Xfrm) -> Shape {
        Shape { id: ShapeId(id), xfrm: Some(xfrm), ..Default::default() }
    }

    #[test]
    fn off_canvas_uses_slide_space_and_skips_hidden_shapes_and_group_frames() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let p = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let width = p.slide_size.width;
        let mut rotated = Xfrm::new(10.0, 100.0, 20.0, 100.0);
        rotated.rot = 90.0;
        let group = Shape {
            kind: ShapeKind::Group { child: Xfrm::new(0.0, 0.0, 50.0, 50.0), children: vec![shape(13, Xfrm::new(15.0, 0.0, 15.0, 10.0))] },
            ..shape(12, Xfrm::new(width - 50.0, 0.0, 100.0, 100.0))
        };
        Arc::make_mut(&mut p.slides[0]).shapes = vec![
            shape(11, rotated),
            group,
            Shape { hidden: true, ..shape(14, Xfrm::new(-100.0, 0.0, 10.0, 10.0)) },
            shape(15, Xfrm::new(0.0, 0.0, width, p.slide_size.height)),
        ];
        let before = s.execute("document.inspect", &json!({})).unwrap();
        assert_eq!(s.execute("slide.offCanvas", &json!({})).unwrap()["shapes"], json!([]));
        let result = s.execute("slide.offCanvas", &json!({"index": 0})).unwrap();
        let shapes = result["shapes"].as_array().unwrap();
        assert_eq!(shapes.len(), 2);
        assert_eq!(shapes[0]["id"], 11);
        assert_eq!(shapes[0]["left"], 30.0);
        assert_eq!(shapes[1]["id"], 13);
        assert_eq!(shapes[1]["right"], 10.0);
        assert_eq!(s.execute("document.inspect", &json!({})).unwrap(), before);
        for bad in [json!(-1), json!(2), json!("0")] {
            assert!(s.execute("slide.offCanvas", &json!({"index":bad})).is_err());
        }
    }
}
