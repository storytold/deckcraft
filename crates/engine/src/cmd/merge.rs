//! Merge Shapes (Shape Format ▸ Insert Shapes): union, combine, fragment, intersect and subtract
//! the outlines of the selected shapes. The result takes the formatting of the first selected
//! shape, like PowerPoint.

use deckcraft_geom::{PathEl, Rect, Xfrm};
use deckcraft_model::{CustomPath, Geom, Shape, ShapeId, ShapeKind};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::FloatOverlay;
use i_overlay::float::single::SingleFloatOverlay;
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, cmd, has_two, str_param, targets, xfrm_of};
use crate::{Result, Session};

/// Closed polygons (slide points) describing a filled area (non-zero winding).
type Area = Vec<Vec<[f64; 2]>>;

pub const OPS: [(&str, &str); 5] =
    [("union", "Union"), ("combine", "Combine"), ("fragment", "Fragment"), ("intersect", "Intersect"), ("subtract", "Subtract")];

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "shape.merge",
        "Merge Shapes",
        ["Shape Format", "Insert Shapes", "Merge Shapes"],
        None,
        "{op: union|combine|fragment|intersect|subtract, ids?: shapes in selection order (the first one's formatting is kept)} → {ids} (a shape inside a group is refused; ungroup it first)",
        can_merge,
        merge
    )]
}

/// Why Merge Shapes is unavailable while a shape inside a group is selected.
pub(crate) const IN_GROUP: &str = "a shape in a group can't be merged; ungroup it first";

/// Two or more shapes selected, none of them inside a group: the result replaces its sources in
/// the slide's top-level list, so a member would be drawn outside its group's scale and offset.
fn can_merge(s: &Session) -> std::result::Result<(), String> {
    has_two(s)?;
    let in_group =
        s.active().is_some_and(|st| st.selection.shapes.iter().any(|id| st.shape(*id).is_some() && !st.shapes().iter().any(|t| t.id == *id)));
    if in_group { Err(IN_GROUP.into()) } else { Ok(()) }
}

/// The filled outline of `s` in slide points (curves flattened). A text box with no fill and no
/// outline is its letters, as in PowerPoint (merging text with a picture fills the letters).
fn area_of(doc: &deckcraft_model::Presentation, sel: &crate::Selection, s: &Shape) -> Area {
    if let Some((letters, _)) = letters_of(doc, sel, s) {
        return letters;
    }
    let x = xfrm_of(doc, sel, s);
    let geo = deckcraft_render::shape_geometry(s, x.w, x.h);
    let a = x.affine();
    let mut out: Area = vec![];
    let filled = geo.paths.iter().filter(|p| p.fill != deckcraft_geom::preset::FillMode::None);
    if filled.clone().any(|p| p.even_odd) {
        // Convert each independently filled path to consistent exterior/hole winding before
        // the operation combines the contours under its nonzero fill rule.
        for sp in filled {
            let mut contours = Area::new();
            flatten(&sp.path, a, &mut contours);
            if !contours.is_empty() {
                let rule = if sp.even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
                out.extend(FloatOverlay::with_subj(&contours).overlay(OverlayRule::Subject, rule).into_iter().flatten());
            }
        }
    } else {
        for sp in filled {
            flatten(&sp.path, a, &mut out);
        }
    }
    out
}

/// The letters of a text box with no fill and no outline, in slide points, and their colour.
fn letters_of(doc: &deckcraft_model::Presentation, sel: &crate::Selection, s: &Shape) -> Option<(Area, Option<deckcraft_color::Rgba>)> {
    use deckcraft_model::resolve;
    use deckcraft_model::style::Fill;
    if !matches!(s.kind, ShapeKind::Shape) || s.text.as_ref().is_none_or(|t| t.is_empty()) {
        return None;
    }
    let ctx = super::text::ctx_for(doc, sel)?;
    let none = |f: Option<&Fill>| f.is_none_or(Fill::is_none);
    if !none(resolve::fill(&ctx, s).0.as_ref()) || !none(resolve::line(&ctx, s).0.fill.as_ref()) {
        return None;
    }
    let (path, colour) = deckcraft_render::text_outline(&ctx, s, xfrm_of(doc, sel, s).affine());
    let mut out: Area = vec![];
    flatten(&path, deckcraft_geom::Affine::IDENTITY, &mut out);
    (!out.is_empty()).then_some((out, colour))
}

/// Append the closed polygons of `path` (mapped by `a`) to `out`.
fn flatten(path: &deckcraft_geom::BezPath, a: deckcraft_geom::Affine, out: &mut Area) {
    let mut cur: Vec<[f64; 2]> = vec![];
    let flush = |cur: &mut Vec<[f64; 2]>, out: &mut Area| {
        if cur.len() > 2 {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    deckcraft_geom::preset_flatten(path, &mut |el| match el {
        PathEl::MoveTo(p) => {
            flush(&mut cur, out);
            let q = a * p;
            cur.push([q.x, q.y]);
        }
        PathEl::LineTo(p) => {
            let q = a * p;
            cur.push([q.x, q.y]);
        }
        PathEl::ClosePath => flush(&mut cur, out),
        _ => {}
    });
    flush(&mut cur, out);
}

/// Keep a picture where it was on the slide when its box becomes `to`: crop it to the new box.
/// Only for upright, unflipped pictures stretched over their box.
fn recrop(fill: &mut deckcraft_model::style::PictureFill, from: &Xfrm, to: &Xfrm) {
    use deckcraft_model::style::PictureMode;
    if from.rot != 0.0 || from.flip_h || from.flip_v || !matches!(fill.mode, PictureMode::Stretch { fill_rect } if fill_rect == [0.0; 4]) {
        return;
    }
    let [l, t, r, b] = fill.crop;
    let (fw, fh) = (1.0 - l - r, 1.0 - t - b);
    if !(fw > 1e-9 && fh > 1e-9 && from.w > 0.0 && from.h > 0.0) {
        return;
    }
    // The whole image in slide points.
    let (iw, ih) = (from.w / fw, from.h / fh);
    let (ix, iy) = (from.x - l * iw, from.y - t * ih);
    let c = [(to.x - ix) / iw, (to.y - iy) / ih, (ix + iw - to.x - to.w) / iw, (iy + ih - to.y - to.h) / ih];
    if c.iter().all(|v| v.is_finite()) {
        fill.crop = c;
    }
}

/// Each result groups one exterior with its holes.
fn overlay_components(a: &Area, b: &Area, rule: OverlayRule) -> Vec<Area> {
    a.overlay(b, rule, FillRule::NonZero)
        .into_iter()
        .map(|mut component| {
            component.retain(|contour| contour.len() > 2);
            component
        })
        .collect()
}

fn overlay(a: &Area, b: &Area, rule: OverlayRule) -> Area {
    if a.is_empty() && matches!(rule, OverlayRule::Union | OverlayRule::Xor) {
        return b.clone();
    }
    if b.is_empty() {
        return if matches!(rule, OverlayRule::Intersect) { vec![] } else { a.clone() };
    }
    overlay_components(a, b, rule).into_iter().flatten().collect()
}

fn area_size(a: &Area) -> f64 {
    a.iter()
        .map(|c| {
            let n = c.len();
            (0..n).map(|i| c[i][0] * c[(i + 1) % n][1] - c[(i + 1) % n][0] * c[i][1]).sum::<f64>() / 2.0
        })
        .sum::<f64>()
        .abs()
}

/// The merged areas for `op` (one per resulting shape).
pub fn merge_areas(op: &str, areas: &[Area]) -> Vec<Area> {
    let Some((first, rest)) = areas.split_first() else { return vec![] };
    let fold = |rule| rest.iter().fold(first.clone(), |acc, b| overlay(&acc, b, rule));
    let out = match op {
        "union" => vec![fold(OverlayRule::Union)],
        "combine" => vec![fold(OverlayRule::Xor)],
        "intersect" => vec![fold(OverlayRule::Intersect)],
        "subtract" => {
            let others = rest.iter().fold(Area::new(), |acc, b| overlay(&acc, b, OverlayRule::Union));
            vec![overlay(first, &others, OverlayRule::Difference)]
        }
        _ if rest.iter().all(Vec::is_empty) => {
            // Open paths leave the subject uncut, but Fragment still separates its components.
            if first.is_empty() { vec![] } else { FloatOverlay::with_subj(first).overlay(OverlayRule::Subject, FillRule::NonZero) }
        }
        _ => {
            // Keep each region together for the next cut, then emit its connected components
            // as separate shapes with their holes intact.
            let mut pieces = vec![vec![first.clone()]];
            let mut covered = first.clone();
            for b in rest.iter().filter(|b| !b.is_empty()) {
                let mut next = vec![];
                for piece in pieces {
                    let area = piece.into_iter().flatten().collect();
                    next.push(overlay_components(&area, b, OverlayRule::Intersect));
                    next.push(overlay_components(&area, b, OverlayRule::Difference));
                }
                next.push(overlay_components(b, &covered, OverlayRule::Difference));
                covered = overlay(&covered, b, OverlayRule::Union);
                pieces = next;
            }
            pieces.into_iter().flatten().collect()
        }
    };
    out.into_iter().filter(|a| area_size(a) > 0.01).collect()
}

/// A custom-geometry box for `area`: its bounds and path data relative to them.
fn area_geom(area: &Area) -> Option<(Xfrm, Geom)> {
    let mut b: Option<Rect> = None;
    for p in area.iter().flatten() {
        let r = Rect::new(p[0], p[1], p[0], p[1]);
        b = Some(b.map_or(r, |x| x.union(r)));
    }
    let b = b?;
    let (w, h) = (b.width().max(0.01), b.height().max(0.01));
    let f = |v: f64| {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let mut d = String::new();
    for c in area {
        for (i, p) in c.iter().enumerate() {
            d += &format!("{}{} {} ", if i == 0 { "M " } else { "L " }, f(p[0] - b.x0), f(p[1] - b.y0));
        }
        d += "Z ";
    }
    let geom = Geom::Custom { paths: vec![CustomPath { w, h, d: d.trim_end().to_string(), ..Default::default() }] };
    Some((Xfrm::new(b.x0, b.y0, w, h), geom))
}

fn merge(s: &mut Session, p: &Value) -> Result<Value> {
    let op = str_param(p, "op").unwrap_or("union").to_ascii_lowercase();
    if !OPS.iter().any(|o| o.0 == op) {
        return Err(bad("shape.merge", format!("unknown op `{op}` (union, combine, fragment, intersect, subtract)")));
    }
    let ids = targets(s, p)?;
    let st = s.doc()?;
    let shapes: Vec<Shape> = ids.iter().filter_map(|id| st.shape(*id).cloned()).collect();
    if let Some(member) = shapes.iter().find(|x| !st.shapes().iter().any(|t| t.id == x.id)) {
        let name = if member.name.is_empty() { format!("shape {}", member.id.0) } else { format!("`{}`", member.name) };
        return Err(bad("shape.merge", format!("{name} is in a group; ungroup it first to merge it")));
    }
    let mergeable = |x: &Shape| matches!(x.kind, ShapeKind::Shape | ShapeKind::Picture { .. }) && !x.is_line();
    if shapes.len() < 2 || !shapes.iter().all(mergeable) {
        return Err(bad("shape.merge", "select two or more shapes (not lines, groups, tables or charts)"));
    }
    let areas: Vec<Area> = shapes.iter().map(|x| area_of(&st.doc, &st.selection, x)).collect();
    let results = merge_areas(&op, &areas);
    let mut template = shapes[0].clone();
    let template_box = xfrm_of(&st.doc, &st.selection, &template);
    // Letters merged become shapes filled with the text's colour.
    let letters = letters_of(&st.doc, &st.selection, &template);
    if let Some((_, colour)) = &letters {
        use deckcraft_model::style::{ColorRef, Fill, Line};
        template.fill = Some(Fill::solid(ColorRef::rgb(colour.unwrap_or(deckcraft_color::Rgba::BLACK))));
        template.line = Some(Line { fill: Some(Fill::None), ..Default::default() });
        template.text_box = false;
    }
    let drop_text = letters.is_some() || shapes.iter().skip(1).any(|x| letters_of(&st.doc, &st.selection, x).is_some());
    let mut new_ids = vec![];
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("shape.merge", "no slide"))?;
        let at = list.iter().position(|x| x.id == template.id).unwrap_or(list.len());
        let mut made = vec![];
        for (k, area) in results.iter().enumerate() {
            let Some((x, geom)) = area_geom(area) else { continue };
            let mut sh = template.clone();
            sh.id = ShapeId(0);
            sh.ph = None;
            sh.xfrm = Some(x);
            sh.geom = geom;
            sh.name = format!("Freeform {}", k + 1);
            if let ShapeKind::Picture { fill } = &mut sh.kind {
                recrop(fill, &template_box, &x);
            }
            // Text stays with the first piece only, and not at all once it became outlines.
            if k > 0 || drop_text {
                sh.text = None;
            }
            made.push(sh);
        }
        for sh in &mut made {
            sh.id = ShapeId(doc.alloc_id().ok_or_else(|| bad("shape.merge", NO_ID_SPACE))?);
            new_ids.push(sh.id);
        }
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("shape.merge", "no slide"))?;
        let at = at.min(list.len());
        for (k, sh) in made.into_iter().enumerate() {
            list.insert(at + k, sh);
        }
        list.retain(|x| !ids.contains(&x.id));
        let _ = list;
        if sel.target == crate::Target::Slides
            && let Some(sl) = doc.slides.get_mut(sel.slide)
        {
            let sl = std::sync::Arc::make_mut(sl);
            sl.animations.retain(|a| !ids.contains(&a.shape));
            for a in sl.animations.iter_mut().filter(|a| a.trigger.is_some_and(|t| ids.contains(&t))) {
                a.trigger = None;
            }
        }
        sel.shapes = new_ids.clone();
        Ok(())
    })?;
    Ok(json!({"ids": new_ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use deckcraft_geom::{KurboShape as _, PathEl, Point};
    use deckcraft_model::{ShapeId, ShapeKind};
    use serde_json::json;

    use super::{Area, area_of, area_size, letters_of, merge_areas};
    use crate::Session;
    use crate::cmd::base64_encode;
    use crate::tools::{Hit, PointerEvent, PointerKind};

    fn square(x: f64, y: f64, s: f64) -> Area {
        vec![vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]]
    }

    #[test]
    fn boolean_ops_have_the_expected_areas() {
        let a = square(0.0, 0.0, 10.0);
        let b = square(5.0, 5.0, 10.0);
        let areas = [a, b];
        let size = |op| merge_areas(op, &areas).iter().map(area_size).sum::<f64>();
        assert!((size("union") - 175.0).abs() < 1e-6);
        assert!((size("intersect") - 25.0).abs() < 1e-6);
        assert!((size("subtract") - 75.0).abs() < 1e-6);
        assert!((size("combine") - 150.0).abs() < 1e-6);
        let frags = merge_areas("fragment", &areas);
        assert_eq!(frags.len(), 3);
        assert!((frags.iter().map(area_size).sum::<f64>() - 175.0).abs() < 1e-6);
        // Disjoint intersect is empty.
        assert!(merge_areas("intersect", &[square(0.0, 0.0, 1.0), square(5.0, 5.0, 1.0)]).is_empty());
        // An open operand contributes no area, including when it is the first operand.
        assert!(merge_areas("fragment", &[vec![], vec![]]).is_empty());
        let frags = merge_areas("fragment", &[vec![], square(0.0, 0.0, 10.0)]);
        assert_eq!(frags.len(), 1);
        assert!((area_size(&frags[0]) - 100.0).abs() < 1e-6);
    }

    fn filled_shape(s: &mut Session, preset: &str, rect: [i32; 4]) -> ShapeId {
        let r = s.execute("shape.insert", &json!({"preset": preset, "rect": rect})).expect("insert shape");
        let id = ShapeId(r["id"].as_u64().expect("shape ID") as u32);
        s.execute("shape.fill", &json!({"ids": [id.0], "color": "#E9DE64"})).expect("fill");
        s.execute("shape.line", &json!({"ids": [id.0], "none": true})).expect("no outline");
        id
    }

    #[test]
    fn fragment_separates_a_disjoint_union_with_an_open_freeform() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).expect("blank slide");
        let left = filled_shape(&mut s, "rect", [100, 100, 40, 40]);
        let right = filled_shape(&mut s, "rect", [220, 100, 40, 40]);
        let union = s.execute("shape.merge", &json!({"op": "union", "ids": [left.0, right.0]})).expect("union");
        let [union_id] = union["ids"].as_array().expect("union IDs").as_slice() else { panic!("one union shape") };
        let open = s.execute("shape.freeform", &json!({"points": [[110, 85], [180, 165], [250, 85]], "closed": false})).expect("open freeform");
        let operands = json!([union_id, open["id"]]);
        s.execute("edit.select", &json!({"ids": operands})).expect("select operands");
        let doc = s.doc().expect("doc");
        let before = doc.shapes().to_vec();
        let before_selection = doc.selection.shapes.clone();

        let result = s.execute("shape.merge", &json!({"op": "fragment"})).expect("fragment");
        let selected = s.doc().expect("doc").selection.shapes.clone();
        assert_eq!(selected.len(), 2, "each component of the union becomes a fragment");
        assert_eq!(result["ids"], json!(selected.iter().map(|id| id.0).collect::<Vec<_>>()));
        s.execute("edit.select", &json!({"ids": []})).expect("clear selection");
        let mut clicked = HashSet::new();
        for x in [120.0, 240.0] {
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x, y: 120.0, tol: 1.0, ..Default::default() }).expect("click fragment");
            }
            let [id] = s.doc().expect("doc").selection.shapes.as_slice() else { panic!("one selected fragment") };
            assert!(selected.contains(id) && clicked.insert(*id), "the two clicks select distinct result IDs");
        }

        s.execute("edit.undo", &json!({})).expect("undo fragment");
        let doc = s.doc().expect("doc");
        assert_eq!(doc.shapes(), before.as_slice());
        assert_eq!(doc.selection.shapes, before_selection);
    }

    #[test]
    fn fragment_makes_ring_quadrants_independently_selectable() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).expect("blank slide");
        let ring = filled_shape(&mut s, "donut", [100, 100, 200, 200]);
        let horizontal = filled_shape(&mut s, "rect", [80, 190, 240, 20]);
        let vertical = filled_shape(&mut s, "rect", [190, 80, 20, 240]);
        let unrelated = filled_shape(&mut s, "rect", [400, 100, 40, 40]);
        let operands = [ring, horizontal, vertical];
        s.execute("edit.select", &json!({"ids": operands.map(|id| id.0)})).expect("select operands");
        let before = s.doc().expect("doc").shapes().to_vec();

        let result = s.execute("shape.merge", &json!({"op": "fragment"})).expect("fragment");
        let selected = s.doc().expect("doc").selection.shapes.clone();
        assert_eq!(result["ids"], json!(selected.iter().map(|id| id.0).collect::<Vec<_>>()));
        let doc = s.doc().expect("doc");
        assert!(operands.iter().all(|&id| doc.shape(id).is_none()));
        assert_eq!(doc.shape(unrelated), before.iter().find(|shape| shape.id == unrelated));

        s.execute("edit.select", &json!({"ids": []})).expect("clear selection");
        assert!(s.hit_test(Point::new(200.0, 200.0), 1.0).is_some(), "the cutters still cover the center");
        let mut quadrants = HashSet::new();
        for (x, y) in [(135.0, 135.0), (265.0, 135.0), (135.0, 265.0), (265.0, 265.0)] {
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(PointerEvent { kind, x, y, tol: 1.0, ..Default::default() }).expect("click quadrant");
            }
            let [id] = s.doc().expect("doc").selection.shapes.as_slice() else { panic!("each click selects one quadrant") };
            assert!(selected.contains(id) && quadrants.insert(*id), "each quadrant has its own result ID");
        }

        s.execute("edit.undo", &json!({})).expect("undo fragment");
        let doc = s.doc().expect("doc");
        assert_eq!(doc.shapes(), before.as_slice());
        assert_eq!(doc.selection.shapes.as_slice(), operands.as_slice());
    }

    #[test]
    fn fragment_keeps_an_enclosed_hole_inside_one_result() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).expect("blank slide");
        let ring = filled_shape(&mut s, "donut", [100, 100, 200, 200]);
        let rect = filled_shape(&mut s, "rect", [400, 100, 40, 40]);
        let center = Point::new(200.0, 200.0);
        s.execute("edit.select", &json!({"ids": []})).expect("clear selection before sampling");
        let source_hit = s.hit_test(center, 1.0);
        assert_ring_geometry_and_fill(&s, ring, 2);

        let result = s.execute("shape.merge", &json!({"op": "fragment", "ids": [ring.0, rect.0]})).expect("fragment");
        assert_eq!(result["ids"].as_array().expect("result IDs").len(), 2, "one ring and one rectangle");
        s.execute("edit.select", &json!({"ids": []})).expect("clear selection");
        let Some(Hit::Shape { id, .. }) = s.hit_test(Point::new(135.0, 135.0), 1.0) else { panic!("the filled ring stays selectable") };
        assert!(result["ids"].as_array().expect("result IDs").contains(&json!(id.0)));
        assert_ring_geometry_and_fill(&s, id, 0);
        assert!(s.hit_test(center, 1.0).is_none(), "the Fragment hole clicks through; source preset hit: {source_hit:?}");
    }

    #[test]
    fn every_operation_keeps_a_donut_hole_empty() {
        for (op, cutter) in [
            ("union", [400, 100, 40, 40]),
            ("combine", [400, 100, 40, 40]),
            ("subtract", [400, 100, 40, 40]),
            ("intersect", [50, 50, 300, 300]),
            ("fragment", [400, 100, 40, 40]),
        ] {
            let mut s = Session::with_new();
            s.execute("slide.new", &json!({"layout": "blank"})).expect("blank slide");
            let ring = filled_shape(&mut s, "donut", [100, 100, 200, 200]);
            let rect = filled_shape(&mut s, "rect", cutter);
            s.execute("shape.merge", &json!({"op": op, "ids": [ring.0, rect.0]})).expect("merge");
            s.execute("edit.select", &json!({"ids": []})).expect("clear selection");
            assert!(matches!(s.hit_test(Point::new(135.0, 135.0), 1.0), Some(Hit::Shape { .. })), "{op}: the outer ring stays solid");
            assert!(s.hit_test(Point::new(200.0, 200.0), 1.0).is_none(), "{op}: the hole clicks through");
            let st = s.doc().expect("doc");
            let image =
                deckcraft_render::render_slide(&st.doc, st.selection.slide, &deckcraft_render::RenderOpts { scale: 1.0, ..Default::default() });
            assert_eq!(image.pixel(200, 200), image.pixel(350, 350), "{op}: the renderer leaves the hole empty");
            assert_ne!(image.pixel(135, 135), image.pixel(350, 350), "{op}: the outer ring still paints");
        }
    }

    fn assert_ring_geometry_and_fill(s: &Session, id: ShapeId, center_winding: i32) {
        let st = s.doc().expect("doc");
        let ring = st.shape(id).expect("ring");
        let x = ring.xfrm.expect("ring bounds");
        let geometry = deckcraft_render::shape_geometry(ring, x.w, x.h);
        let [path] = geometry.paths.as_slice() else { panic!("the ring is one filled path") };
        assert!(path.even_odd);
        assert_eq!(path.path.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count(), 2);
        let center = x.affine().inverse() * Point::new(200.0, 200.0);
        assert_eq!(path.path.winding(center).abs(), center_winding, "raw winding at the center");

        let image = deckcraft_render::render_slide(&st.doc, st.selection.slide, &deckcraft_render::RenderOpts { scale: 1.0, ..Default::default() });
        let background = image.pixel(350, 200);
        assert_eq!(image.pixel(200, 200), background, "the renderer leaves the hole empty");
        assert_ne!(image.pixel(135, 135), background, "the outer ring still paints");
    }

    fn picture_and_text(s: &mut Session) -> (ShapeId, ShapeId) {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 128, 255, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let r = s
            .execute("insert.picture", &json!({"name": "a.png", "data": base64_encode(&png), "rect": [100.0, 100.0, 400.0, 200.0]}))
            .expect("picture");
        let pic = ShapeId(r["id"].as_u64().expect("id") as u32);
        let r = s.execute("insert.textBox", &json!({"rect": [150.0, 120.0, 300.0, 100.0], "text": "HI"})).expect("text box");
        let text = ShapeId(r["id"].as_u64().expect("id") as u32);
        (pic, text)
    }

    #[test]
    fn a_picture_intersected_with_text_fills_the_letters() {
        // #653: the letters didn't change and the picture vanished (the text box counted as its
        // whole box, and the merge took the text's outline but kept the box's formatting).
        let mut s = Session::with_new();
        let (pic, text) = picture_and_text(&mut s);
        let st = s.doc().expect("doc");
        let letters = letters_of(&st.doc, &st.selection, st.shape(text).expect("text")).expect("the text box is its letters").0;
        let box_area = 300.0 * 100.0;
        assert!(area_size(&letters) > 10.0 && area_size(&letters) < box_area * 0.5, "{}", area_size(&letters));
        let r = s.execute("shape.merge", &json!({"op": "intersect", "ids": [pic.0, text.0]})).expect("merge");
        let ids = r["ids"].as_array().expect("ids");
        assert_eq!(ids.len(), 1);
        let st = s.doc().expect("doc");
        let out = st.shape(ShapeId(ids[0].as_u64().expect("id") as u32)).expect("result").clone();
        let ShapeKind::Picture { fill } = &out.kind else { panic!("the picture fills the letters: {:?}", out.kind) };
        assert!(out.text.is_none(), "the letters are outlines now");
        // The result is the letters' outline, well inside the text box.
        let x = out.xfrm.expect("box");
        assert!(x.x >= 150.0 && x.y >= 120.0 && x.x + x.w <= 450.0 && x.y + x.h <= 220.0, "{x:?}");
        let merged = area_of(&st.doc, &st.selection, &out);
        assert!((area_size(&merged) - area_size(&letters)).abs() < area_size(&letters) * 0.05, "{} vs {}", area_size(&merged), area_size(&letters));
        // The picture stays where it was on the slide: cropped to the new box.
        let [l, t, rr, b] = fill.crop;
        let iw = x.w / (1.0 - l - rr);
        let ih = x.h / (1.0 - t - b);
        assert!((x.x - l * iw - 100.0).abs() < 1e-6 && (iw - 400.0).abs() < 1e-6, "{:?}", fill.crop);
        assert!((x.y - t * ih - 100.0).abs() < 1e-6 && (ih - 200.0).abs() < 1e-6, "{:?}", fill.crop);
    }

    #[test]
    fn text_merged_first_becomes_shapes_in_its_colour() {
        let mut s = Session::with_new();
        let (pic, text) = picture_and_text(&mut s);
        let r = s.execute("shape.merge", &json!({"op": "union", "ids": [text.0, pic.0]})).expect("merge");
        let st = s.doc().expect("doc");
        let out = st.shape(ShapeId(r["ids"][0].as_u64().expect("id") as u32)).expect("result");
        assert!(matches!(out.kind, ShapeKind::Shape) && out.text.is_none());
        assert!(matches!(out.fill, Some(deckcraft_model::style::Fill::Solid { .. })), "{:?}", out.fill);
    }

    #[test]
    fn merge_cleans_animation_targets_and_triggers_for_every_operation_and_undo_restores_them() {
        for op in ["union", "combine", "fragment", "intersect", "subtract"] {
            let mut s = Session::with_new();
            let first = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 100, 100]})).expect("first shape")["id"]
                .as_u64()
                .expect("id") as u32;
            let second = s.execute("shape.insert", &json!({"preset": "rect", "rect": [50, 0, 100, 100]})).expect("second shape")["id"]
                .as_u64()
                .expect("id") as u32;
            let unrelated = s.execute("shape.insert", &json!({"preset": "rect", "rect": [200, 0, 100, 100]})).expect("unrelated shape")["id"]
                .as_u64()
                .expect("id") as u32;
            s.execute("animation.add", &json!({"effect": "fade", "ids": [second]})).expect("operand animation");
            s.execute("animation.add", &json!({"effect": "spin", "ids": [unrelated]})).expect("unrelated animation");
            s.execute("animation.timing", &json!({"index": 1, "trigger": first})).expect("trigger animation");

            s.execute("shape.merge", &json!({"op": op, "ids": [first, second]})).expect("merge");
            let animations = &s.doc().expect("doc").doc.slides[0].animations;
            assert_eq!(animations.len(), 1, "{op} removed animations for merged operands");
            assert_eq!(animations[0].shape.0, unrelated, "{op} preserved the unrelated effect");
            assert_eq!(animations[0].trigger, None, "{op} cleared the removed shape trigger");

            s.execute("edit.undo", &json!({})).expect("undo merge");
            let animations = &s.doc().expect("doc").doc.slides[0].animations;
            assert_eq!(animations.len(), 2, "{op} undo restored removed effects");
            assert_eq!(animations[0].shape.0, second);
            assert_eq!(animations[1].shape.0, unrelated);
            assert_eq!(animations[1].trigger.map(|id| id.0), Some(first));
        }
    }

    /// Merge Shapes refuses a shape inside a group, naming it, and is unavailable while one is
    /// selected. Before, the result went to the slide's top level with the member's box from the
    /// group's own space, so the shapes of a moved or resized group were redrawn somewhere else.
    #[test]
    fn a_shape_in_a_group_is_refused() {
        fn rect(s: &mut Session, x: f64) -> u64 {
            s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 100, 100, 100]})).unwrap()["id"].as_u64().unwrap()
        }
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let (a, b, c) = (rect(&mut s, 100.0), rect(&mut s, 150.0), rect(&mut s, 500.0));
        let g = s.execute("arrange.group", &json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
        s.execute("shape.move", &json!({"ids": [g], "dx": 300})).unwrap();
        let before = s.doc().unwrap().current_slide().unwrap().shapes.clone();
        let name = s.doc().unwrap().shape(ShapeId(a as u32)).unwrap().name.clone();
        for ids in [json!([a, b]), json!([c, a])] {
            let err = s.execute("shape.merge", &json!({"op": "union", "ids": ids})).unwrap_err().to_string();
            assert!(err.contains(&format!("`{name}` is in a group; ungroup it first")), "{ids}: {err}");
        }
        assert_eq!(s.doc().unwrap().current_slide().unwrap().shapes, before, "a refused merge leaves the slide as it was");

        let spec = crate::cmd::find_command("shape.merge").unwrap();
        s.execute("edit.select", &json!({"ids": [a, c]})).unwrap();
        assert_eq!((spec.enabled)(&s), Err("a shape in a group can't be merged; ungroup it first".to_string()));
        assert!(s.execute("shape.merge", &json!({"op": "union"})).is_err());
        // Named top-level shapes don't depend on the selection.
        let d = rect(&mut s, 550.0);
        s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
        assert_eq!(s.execute("shape.merge", &json!({"op": "union", "ids": [c, d]})).unwrap()["ids"].as_array().map(Vec::len), Some(1));

        s.execute("arrange.ungroup", &json!({"ids": [g]})).unwrap();
        s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
        assert_eq!((spec.enabled)(&s), Ok(()));
        assert_eq!(s.execute("shape.merge", &json!({"op": "union"})).unwrap()["ids"].as_array().map(Vec::len), Some(1));
    }
}
