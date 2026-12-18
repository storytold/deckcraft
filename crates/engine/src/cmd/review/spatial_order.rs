use deckcraft_geom::Rect;
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{TextBody, TextDir};
use deckcraft_model::{Shape, ShapeKind};

pub(super) const ISSUE: &str = "Check reading order: text boxes are out of visual order";

/// Infer a spatial sequence only for a slide with one clear strip of plain text boxes.
/// Compare it with the stored top-level shape order, which the review leaves intact.
pub(super) fn first_out_of_order<'a>(ctx: &Ctx, shapes: &'a [Shape]) -> Option<&'a Shape> {
    let mut cohort = Vec::new();
    let mut bounds = Vec::new();
    for shape in shapes {
        if shape.decorative || shape.ph_type().is_some_and(|kind| kind.is_title()) {
            continue;
        }
        // An empty placeholder is a prompt. Other unmodelled content, including a meaningful
        // group, may affect the intended reading order and makes this check abstain.
        let text = shape.text.as_ref().filter(|_| matches!(shape.kind, ShapeKind::Shape))?;
        if text.is_empty() && (shape.ph.is_some() || shape.text_box) {
            continue;
        }
        if !shape.text_box || shape.ph.is_some() || shape.hidden || shape.xfrm.is_none() || !plain_ltr(ctx, shape, text) {
            return None;
        }
        let transform = resolve::xfrm(ctx, shape);
        if transform.rot != 0.0 || transform.flip_h || transform.flip_v || transform.w <= 0.0 || transform.h <= 0.0 {
            return None;
        }
        let rect = transform.bounds();
        if ![rect.x0, rect.y0, rect.x1, rect.y1].into_iter().all(f64::is_finite) || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return None;
        }
        // A drawn camera turn can move the box outside these planar bounds.
        if deckcraft_render::camera_turn(ctx, shape, transform.w, transform.h).is_some() {
            return None;
        }
        cohort.push(shape);
        bounds.push(rect);
    }
    if bounds.len() < 2 {
        return None;
    }
    let order = strip_order(&bounds, true).or_else(|| strip_order(&bounds, false))?;
    order.into_iter().zip(cohort).enumerate().find_map(|(stored, (visual, shape))| (stored != visual).then_some(shape))
}

fn plain_ltr(ctx: &Ctx, shape: &Shape, text: &TextBody) -> bool {
    let body = resolve::body(ctx, shape);
    if body.vert != Some(TextDir::Horizontal)
        || body.rot.unwrap_or_default() != 0.0
        || body.columns != Some(1)
        || body.rtl_col == Some(true)
        || body.warp.is_some()
        || body.raw3d.is_some()
    {
        return false;
    }
    let mut has_text = false;
    for para in &text.paragraphs {
        let line = para.text();
        if line.trim().is_empty() {
            continue;
        }
        // For this narrow check, require ordinary ASCII text with a strong LTR character in
        // each nonblank paragraph. Abstain on non-ASCII, neutral-only and resolved RTL text.
        if !line.is_ascii() || !line.bytes().any(|byte| byte.is_ascii_alphabetic()) || resolve::para(ctx, shape, para).rtl == Some(true) {
            return false;
        }
        has_text = true;
    }
    has_text
}

fn strip_order(bounds: &[Rect], horizontal: bool) -> Option<Vec<usize>> {
    let mut across_start = f64::NEG_INFINITY;
    let mut across_end = f64::INFINITY;
    let mut shortest = f64::INFINITY;
    let mut along = Vec::with_capacity(bounds.len());
    for (index, rect) in bounds.iter().enumerate() {
        let (start, end, low, high) = if horizontal { (rect.x0, rect.x1, rect.y0, rect.y1) } else { (rect.y0, rect.y1, rect.x0, rect.x1) };
        across_start = across_start.max(low);
        across_end = across_end.min(high);
        shortest = shortest.min(high - low);
        along.push((index, start, end));
    }
    // A real row or column shares at least half the shortest cross-axis span. Consecutive
    // boxes also need a point of clearance along the reading axis, so touching boxes stay quiet.
    if across_end - across_start < shortest * 0.5 {
        return None;
    }
    along.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    if along.windows(2).any(|pair| pair[1].1 - pair[0].2 < 1.0) {
        return None;
    }
    Some(along.into_iter().map(|(index, _, _)| index).collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use deckcraft_geom::Rect;
    use deckcraft_model::resolve::{self, Ctx};
    use serde_json::{Value, json};

    use super::ISSUE;
    use crate::Session;

    fn titled_slide() -> Session {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "titleOnly", "title": "Topic"})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides[1].title(), "Topic");
        s
    }

    fn insert_box(s: &mut Session, name: &str, text: &str, x: f64, y: f64) -> u64 {
        let id = s.execute("insert.textBox", &json!({"text": text, "rect": [x, y, 90.0, 32.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("shape.rename", &json!({"ids": [id], "name": name})).unwrap();
        id
    }

    fn findings(s: &mut Session) -> Vec<Value> {
        let st = s.doc().unwrap();
        let (doc, revision, selection) = (Arc::clone(&st.doc), st.revision, st.selection.clone());
        let result = s.execute("review.accessibility", &json!({})).unwrap();
        let st = s.doc().unwrap();
        assert!(Arc::ptr_eq(&st.doc, &doc), "review must leave the presentation intact");
        assert_eq!((st.revision, &st.selection), (revision, &selection));
        result.as_array().unwrap().iter().filter(|issue| issue["issue"] == ISSUE).cloned().collect()
    }

    fn reopen_as_pptx(s: &mut Session) {
        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap();
        s.execute("file.openBytes", &json!({"name": "spatial-order.pptx", "data": saved["data"]})).unwrap();
        s.execute("slide.go", &json!({"index": 1})).unwrap();
    }

    #[test]
    fn spatial_order_still_reports_the_first_stored_mismatch_after_pptx_reopen() {
        for (positions, names) in [
            ([(340.0, 160.0), (60.0, 160.0), (200.0, 160.0)], ["Third", "First", "Second"]),
            ([(60.0, 340.0), (60.0, 160.0), (60.0, 250.0)], ["Bottom", "Top", "Middle"]),
        ] {
            let mut s = titled_slide();
            let ids: Vec<_> = positions.iter().zip(names).map(|(&(x, y), name)| insert_box(&mut s, name, name, x, y)).collect();
            let expected = [json!({"slide": 1, "shape": ids[0], "name": names[0], "issue": ISSUE})];
            assert_eq!(findings(&mut s), expected);

            reopen_as_pptx(&mut s);
            assert_eq!(findings(&mut s), expected);

            // The title is the first stored shape. Move the offending box after the other boxes.
            let last_index = s.doc().unwrap().doc.slides[1].shapes.len() - 1;
            s.execute("arrange.reorder", &json!({"id": ids[0], "index": last_index})).unwrap();
            assert!(findings(&mut s).is_empty());
        }
    }

    #[test]
    fn spatial_order_leaves_ambiguous_geometry_and_text_direction_quiet() {
        for positions in [
            &[(125.0, 160.0), (60.0, 160.0)][..],
            &[(200.0, 185.0), (60.0, 160.0)][..],
            &[(200.0, 160.0), (60.0, 250.0), (60.0, 160.0), (200.0, 250.0)][..],
        ] {
            let mut s = titled_slide();
            for &(x, y) in positions {
                insert_box(&mut s, "Content", "Content", x, y);
            }
            assert!(findings(&mut s).is_empty(), "ambiguous layout {positions:?}");
            reopen_as_pptx(&mut s);
            assert!(findings(&mut s).is_empty(), "reopened ambiguous layout {positions:?}");
        }

        for text in ["שלום", "Mixed שלום", "123"] {
            let mut s = titled_slide();
            insert_box(&mut s, "Right", "Right", 200.0, 160.0);
            insert_box(&mut s, "Left", text, 60.0, 160.0);
            assert!(findings(&mut s).is_empty(), "uncertain direction in {text}");
        }

        for (command, params) in [
            ("format.rtl", json!({"on": true})),
            ("format.direction", json!({"dir": "rotate90"})),
            ("shape.rotate", json!({"deg": 15})),
            ("shape.visible", json!({"visible": false})),
        ] {
            let mut s = titled_slide();
            insert_box(&mut s, "Right", "Right", 200.0, 160.0);
            insert_box(&mut s, "Left", "Left", 60.0, 160.0);
            assert_eq!(findings(&mut s).len(), 1);
            s.execute(command, &params).unwrap();
            assert!(findings(&mut s).is_empty(), "after {command}");
            if command == "format.rtl" {
                reopen_as_pptx(&mut s);
                assert!(findings(&mut s).is_empty(), "reopened authored RTL text");
            }
        }
    }

    #[test]
    fn spatial_order_abstains_when_camera_turns_make_boxes_overlap() {
        let mut s = titled_slide();
        let right = insert_box(&mut s, "Right", "Right", 180.0, 160.0);
        let left = insert_box(&mut s, "Left", "Left", 60.0, 160.0);
        let ids = [right, left];
        s.execute("shape.resize", &json!({"ids": ids, "w": 90, "h": 200})).unwrap();
        let expected = [json!({"slide": 1, "shape": right, "name": "Right", "issue": ISSUE})];
        assert_eq!(findings(&mut s), expected);

        // A nonzero z keeps the neutral camera in the shape's 3-D effects.
        s.execute("shape.effects", &json!({"ids": ids, "threeD": {"camera": "orthographicFront", "z": 1}})).unwrap();
        let slide = &s.doc().unwrap().doc.slides[1];
        for id in ids {
            let shape = slide.shapes.iter().find(|shape| u64::from(shape.id.0) == id).unwrap();
            let raw = shape.effects.as_ref().and_then(|effects| effects.raw3d.as_deref()).unwrap();
            assert!(raw.contains("orthographicFront"));
        }
        assert_eq!(findings(&mut s), expected);

        s.execute("shape.effects", &json!({"ids": ids, "threeD": {"rotZ": 90}})).unwrap();
        let assert_projected_overlap = |s: &mut Session| {
            let doc = &s.doc().unwrap().doc;
            let slide = &doc.slides[1];
            let ctx = Ctx::for_slide(doc, slide).unwrap();
            let [right, left] = ids.map(|id| {
                let shape = slide.shapes.iter().find(|shape| u64::from(shape.id.0) == id).unwrap();
                let x = resolve::xfrm(&ctx, shape);
                assert_eq!((x.w, x.h, x.rot), (90.0, 200.0, 0.0));
                let camera = deckcraft_render::camera_turn(&ctx, shape, x.w, x.h).unwrap();
                (x.affine() * camera).transform_rect_bbox(Rect::new(0.0, 0.0, x.w, x.h))
            });
            assert!(left.x0 < right.x1 && right.x0 < left.x1 && left.y0 < right.y1 && right.y0 < left.y1);
            assert!(findings(s).is_empty());
        };
        assert_projected_overlap(&mut s);
        reopen_as_pptx(&mut s);
        assert_projected_overlap(&mut s);
    }

    #[test]
    fn spatial_order_ignores_decorative_objects_and_abstains_for_content_groups() {
        let mut s = titled_slide();
        let right = insert_box(&mut s, "Right", "Right", 200.0, 160.0);
        insert_box(&mut s, "Left", "Left", 60.0, 160.0);
        let a = insert_box(&mut s, "Group A", "Group A", 60.0, 260.0);
        let b = insert_box(&mut s, "Group B", "Group B", 200.0, 260.0);
        let group = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
        assert!(findings(&mut s).is_empty());
        reopen_as_pptx(&mut s);
        assert!(findings(&mut s).is_empty());

        s.execute("shape.altText", &json!({"ids": [group], "decorative": true})).unwrap();
        let expected = [json!({"slide": 1, "shape": right, "name": "Right", "issue": ISSUE})];
        assert_eq!(findings(&mut s), expected);
        reopen_as_pptx(&mut s);
        assert_eq!(findings(&mut s), expected);
        s.execute("shape.altText", &json!({"ids": [right], "decorative": true})).unwrap();
        assert!(findings(&mut s).is_empty());
    }
}
