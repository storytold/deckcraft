use super::nodes::{add, demote_node, nodes_from_lines, normalize, promote_node, remove, sync_text};
use super::paint::{clear_props, has_color, layout, restore_colors, set_color, set_props, set_size, unset_color};
use super::{
    AutoFit, COLORS, ColorRef, Diagram, DiagramNode, EngineError, Geom, MAX_LEVEL, NO_ID_SPACE, Paragraph, Presentation, Result, STYLES, Session,
    Shape, ShapeId, ShapeKind, TextBody, Value, Xfrm, bad, bool_or, current_shapes, is_kind, json, shape_of, str_param, targets, xfrm_of,
};
use deckcraft_geom::Affine;
use deckcraft_model::RunProps;

/// The SmartArt group that `id` is, or is inside.
fn diagram_group(shapes: &[Shape], id: ShapeId) -> Option<&Shape> {
    for sh in shapes {
        if sh.id == id && sh.diagram.is_some() {
            return Some(sh);
        }
        if let ShapeKind::Group { children, .. } = &sh.kind {
            if sh.diagram.is_some() && deckcraft_model::find_shape(children, id).is_some() {
                return Some(sh);
            }
            if let Some(g) = diagram_group(children, id) {
                return Some(g);
            }
        }
    }
    None
}

/// Whether shape `id` is a SmartArt graphic of `shapes` or inside one: its text is fitted with the
/// graphic's, at one scale for every node.
pub(crate) fn in_graphic(shapes: &[Shape], id: ShapeId) -> bool {
    diagram_group(shapes, id).is_some()
}

/// Every SmartArt graphic under `shapes`, those inside ordinary groups too.
fn each_graphic<'a>(shapes: &'a [Shape], depth: usize, f: &mut impl FnMut(&'a Shape)) {
    for sh in shapes {
        if let ShapeKind::Group { children, .. } = &sh.kind {
            if sh.diagram.is_some() {
                f(sh);
            } else if depth < 64 {
                each_graphic(children, depth + 1, f);
            }
        }
    }
}

/// Whether text `a` and text `b` fit their box alike: the same but for what only paints the
/// glyphs (colour, outline, highlight, effects) or names them (links, language). A change of
/// those alone moves no line, so it leaves a graphic's scale as it is, one the file saved too.
fn fits_alike(a: &TextBody, b: &TextBody) -> bool {
    fn plain(t: &TextBody) -> TextBody {
        fn unpainted(p: &mut deckcraft_model::RunProps) {
            (p.fill, p.outline, p.highlight, p.underline_color) = (None, None, None, None);
            (p.shadow, p.inner_shadow, p.glow, p.reflection, p.soft_edge) = (None, None, None, None, None);
            (p.link, p.hover, p.lang, p.alt_lang, p.no_proof) = (None, None, None, None, None);
        }
        let mut t = t.clone();
        for p in &mut t.paragraphs {
            p.runs.iter_mut().for_each(|r| unpainted(&mut r.props));
            unpainted(&mut p.end_props);
        }
        t
    }
    a == b || plain(a) == plain(b)
}

/// Whether graphic `now` is graphic `was` with some of its text changed: the same shapes (a
/// regenerated graphic has new ones, already fitted by generation), and a text that no longer fits
/// as it did ([`fits_alike`]).
fn text_changed(was: &Shape, now: &Shape) -> bool {
    fn texts<'a>(shapes: &'a [Shape], depth: usize, out: &mut Vec<(ShapeId, Option<&'a TextBody>)>) {
        for sh in shapes {
            out.push((sh.id, sh.text.as_ref()));
            if depth < 64 {
                texts(sh.children(), depth + 1, out);
            }
        }
    }
    let (mut a, mut b) = (vec![], vec![]);
    texts(was.children(), 0, &mut a);
    texts(now.children(), 0, &mut b);
    let alike = |x: Option<&TextBody>, y: Option<&TextBody>| match (x, y) {
        (Some(x), Some(y)) => fits_alike(x, y),
        (None, None) => true,
        _ => false,
    };
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x.0 == y.0) && a.iter().zip(&b).any(|(x, y)| !alike(x.1, y.1))
}

/// The entries of `new` that are not the entry `old` has for the same id, each with its index in
/// `new` and that earlier entry. An entry is first looked for where it was: an edit leaves nearly
/// every slide in place and untouched, which one pointer comparison tells. Only when an entry
/// moved (one was inserted, deleted or reordered before it) are the old ones looked up by id, in a
/// map made once, so the cost of an edit does not grow with the square of the deck.
fn changed<'a, T, K: Eq + std::hash::Hash>(
    old: &'a [std::sync::Arc<T>],
    new: &[std::sync::Arc<T>],
    id: impl Fn(&T) -> K,
) -> Vec<(usize, &'a std::sync::Arc<T>)> {
    let mut by_id: Option<std::collections::HashMap<K, &'a std::sync::Arc<T>>> = None;
    let mut out = vec![];
    for (i, now) in new.iter().enumerate() {
        let at = old.get(i);
        if at.is_some_and(|was| std::sync::Arc::ptr_eq(was, now)) {
            continue;
        }
        let before = match at.filter(|was| id(was) == id(now)) {
            Some(was) => Some(was),
            None => by_id.get_or_insert_with(|| old.iter().map(|was| (id(was), was)).collect()).get(&id(now)).copied(),
        };
        if let Some(was) = before.filter(|was| !std::sync::Arc::ptr_eq(was, now)) {
            out.push((i, was));
        }
    }
    out
}

/// After any edit of a presentation: every SmartArt graphic whose text the edit changed is fitted
/// again ([`refit_graphic`]), on whichever slide, master or layout it is. `old` is the presentation
/// before the edit; a graphic is compared with its own earlier state. Every way text changes comes
/// through here (typing, deleting, pasting, AutoCorrect, replacing, `text.set`), so none leaves a
/// graphic at the scale of its old text.
///
/// This runs on every edit, of any deck: slides the edit left alone cost a pointer comparison each,
/// and a changed slide without a graphic one pass over its shapes.
pub(crate) fn refit_edited(old: &Presentation, new: &mut Presentation) {
    use crate::{Selection, Target};
    let mut work: Vec<(Selection, ShapeId)> = vec![];
    let mut tree = |sel: Selection, was: &[Shape], now: &[Shape]| {
        let mut graphics = vec![];
        each_graphic(now, 0, &mut |g| graphics.push(g));
        if graphics.is_empty() {
            return;
        }
        let mut before = std::collections::HashMap::new();
        each_graphic(was, 0, &mut |b| {
            before.insert(b.id, b);
        });
        for g in graphics {
            if before.get(&g.id).is_some_and(|b| text_changed(b, g)) {
                work.push((sel.clone(), g.id));
            }
        }
    };
    // Each slide, master and layout against its own earlier state, found by id: indices shift when
    // one is moved, inserted or deleted, and shape ids repeat across slides.
    for (i, before) in changed(&old.slides, &new.slides, |s| s.id) {
        if let Some(slide) = new.slides.get(i) {
            tree(Selection { slide: i, ..Default::default() }, &before.shapes, &slide.shapes);
        }
    }
    for (m, before) in changed(&old.masters, &new.masters, |x| x.id) {
        let Some(master) = new.masters.get(m) else { continue };
        tree(Selection { target: Target::Master { master: m }, ..Default::default() }, &before.shapes, &master.shapes);
        for (l, layout) in master.layouts.iter().enumerate() {
            // Where it was, or wherever a layout added or removed before it left it.
            let was = before.layouts.get(l).filter(|x| x.id == layout.id).or_else(|| before.layouts.iter().find(|x| x.id == layout.id));
            if let Some(was) = was {
                tree(Selection { target: Target::Layout { master: m, layout: l }, ..Default::default() }, &was.shapes, &layout.shapes);
            }
        }
    }
    for target in [Target::NotesMaster, Target::Handout] {
        if let (Some(before), Some(after)) = (crate::page_master(old, target), crate::page_master(new, target))
            && !std::sync::Arc::ptr_eq(before, after)
        {
            tree(Selection { target, ..Default::default() }, &before.shapes, &after.shapes);
        }
    }
    for (sel, gid) in work {
        refit_graphic(new, &sel, gid);
    }
}

/// Fit the graphic shape `id` is (or is inside) again where no text changed: its box did, or its
/// text shrinks again.
#[cfg(test)]
pub(crate) fn share_after_edit(s: &mut Session, id: ShapeId) -> Result<()> {
    let sel = s.doc()?.selection.clone();
    share_after_edit_in(s, id, &sel)
}

/// [`share_after_edit`] on the shape tree `sel` names, which need not be the one shown.
pub(crate) fn share_after_edit_in(s: &mut Session, id: ShapeId, sel: &crate::Selection) -> Result<()> {
    // Look before cloning: most shapes are not in a graphic.
    let st = s.doc_mut()?;
    let Some(gid) = diagram_group(crate::shapes_of(&st.doc, sel), id).map(|g| g.id) else { return Ok(()) };
    let mut d = (*st.doc).clone();
    if refit_graphic(&mut d, sel, gid) {
        st.doc = std::sync::Arc::new(d);
        st.revision += 1;
    }
    Ok(())
}

/// Fit the text of graphic `gid`, in the shape tree `sel` names, afresh at one shared scale, so the
/// nodes that were not edited do not keep a scale from the old text (PowerPoint sizes them alike).
/// Whether the graphic was found.
fn refit_graphic(d: &mut Presentation, sel: &crate::Selection, gid: ShapeId) -> bool {
    let list = crate::shapes_of(d, sel);
    let space = super::paint::child_space(list, gid);
    let Some(ShapeKind::Group { children, .. }) = deckcraft_model::find_shape(list, gid).filter(|g| g.xfrm.is_some()).map(|g| g.kind.clone()) else {
        return false;
    };
    let mut kids = children;
    // Nested groups too: an imported drawing may keep a node's shapes in a group of their own.
    super::paint::each_shape_mut(&mut kids, 0, &mut |sh| {
        if let Some(t) = sh.text.as_mut()
            && let Some(AutoFit::Shrink { font_scale, line_reduction }) = &mut t.body.autofit
        {
            (*font_scale, *line_reduction) = (Some(1.0), 0.0);
        }
    });
    if let Some(ctx) = crate::cmd::text::ctx_for(d, sel) {
        super::paint::share_shrink(&ctx, &mut kids, space);
    }
    if let Some(list) = crate::shapes_mut(d, sel)
        && let Some(g) = deckcraft_model::find_shape_mut(list, gid)
        && let ShapeKind::Group { children, .. } = &mut g.kind
    {
        *children = kids;
        return true;
    }
    false
}

/// The size a graphic's text shows: for a generated graphic the one set for every node (regeneration
/// applies it), else the smallest size of any line the text layout puts down, which already has the scale
/// shrink-on-overflow lays the nodes out at (PowerPoint steps from what you see). An imported graphic keeps its drawing,
/// so what that drawing shows wins over the size read from the data model.
pub(crate) fn shown_size(s: &Session, gid: ShapeId) -> Option<f64> {
    shown_sizes(s, gid).map(|(smallest, _)| smallest)
}

/// The smallest and the largest size a graphic's text shows (see [`shown_size`]): they differ where
/// the nodes' text does, a title over its bullets. Decrease Font Size steps from the smallest and
/// Increase from the largest, so one size for every node never moves any text the other way.
pub(crate) fn shown_sizes(s: &Session, gid: ShapeId) -> Option<(f64, f64)> {
    let st = s.doc().ok()?;
    let g = st.shape(gid)?;
    // The set size as layout draws it (it clamps the same way): what shows where no text can be
    // measured. The drawing is measured even at a set size, since a size set since then on some
    // text of a node is what that node shows.
    let set = g.diagram.as_ref().and_then(|d| d.font_size).filter(|z| z.is_finite() && *z > 0.0).map(|z| z.clamp(1.0, 4000.0));
    let ctx = crate::cmd::text::ctx_for(&st.doc, &st.selection)?;
    // The sizes of the lines the text layout puts down, so what the renderer draws. Each shape is
    // measured in the box it has on the slide: stretched by every group above it, a group the
    // graphic is in and a nested group of an imported drawing as much as the graphic's own.
    let above = current_shapes(&st.doc, &st.selection).map_or(Affine::IDENTITY, |l| super::paint::transform_above(l, gid));
    let mut shown: Option<(f64, f64)> = None;
    super::paint::each_shape(std::slice::from_ref(g), above, 0, &mut |sh, stretch| {
        if let Some(l) = super::paint::laid_out(&ctx, sh, stretch) {
            for line in l.lines.iter().filter(|ln| ln.size > 0.0) {
                let (least, most) = (line.size, line.size_max.max(line.size));
                shown = Some(shown.map_or((least, most), |(lo, hi)| (lo.min(least), hi.max(most))));
            }
        }
    });
    shown.or(set.map(|z| (z, z)))
}

/// The SmartArt graphic the selection is (or is inside), with its outline as the Text Pane shows it.
pub fn selected(st: &crate::DocState) -> Option<(ShapeId, Diagram)> {
    let shapes = current_shapes(&st.doc, &st.selection)?;
    let g = st.selection.shapes.iter().find_map(|id| diagram_group(shapes, *id))?;
    let mut d = g.diagram.clone()?;
    if let ShapeKind::Group { children, .. } = &g.kind {
        sync_text(&mut d, children);
    }
    Some((g.id, d))
}

fn target_group(s: &Session, p: &Value, cmd: &str) -> Result<ShapeId> {
    let st = s.doc()?;
    let shapes = current_shapes(&st.doc, &st.selection).ok_or_else(|| bad(cmd, "no slide"))?;
    let ids = targets(s, p)?;
    ids.iter().find_map(|id| diagram_group(shapes, *id)).map(|g| g.id).ok_or_else(|| bad(cmd, "select a Diagram graphic"))
}

/// Children with fresh ids for diagram `d` inside a group whose child space is `area`, their text
/// fitted at one shared size on the slide `sel` edits, where the group draws them under `space`.
fn regenerate(cmd: &str, doc: &mut Presentation, sel: &crate::Selection, d: &Diagram, area: Xfrm, space: Affine) -> Result<Vec<Shape>> {
    let mut v = layout(d, area);
    if let Some(ctx) = crate::cmd::text::ctx_for(doc, sel) {
        super::paint::share_shrink(&ctx, &mut v, space);
    }
    for sh in &mut v {
        sh.id = ShapeId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
    }
    Ok(v)
}

/// Read the diagram (with typed text synced), let `f` change it, and regenerate the group.
fn edit_diagram<T>(s: &mut Session, p: &Value, cmd: &str, f: impl FnOnce(&mut Diagram) -> Result<T>) -> Result<T> {
    let gid = target_group(s, p, cmd)?;
    s.edit(|doc, sel| {
        let g = current_shapes(doc, sel).and_then(|v| deckcraft_model::find_shape(v, gid)).cloned().ok_or_else(|| bad(cmd, "no such shape"))?;
        let (ShapeKind::Group { children, child }, Some(mut d)) = (g.kind, g.diagram) else { return Err(bad(cmd, "not a Diagram graphic")) };
        sync_text(&mut d, &children);
        let out = f(&mut d)?;
        normalize(&mut d.nodes);
        d.imported = false;
        // The group keeps its box and child space, so its children's transform is the one it has now.
        let space = current_shapes(doc, sel).map_or(Affine::IDENTITY, |l| super::paint::child_space(l, gid));
        let kids = regenerate(cmd, doc, sel, &d, child, space)?;
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(cmd, "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| bad(cmd, "no such shape"))?;
        sh.kind = ShapeKind::Group { children: kids, child };
        sh.diagram = Some(d);
        sel.shapes = vec![gid];
        sel.text = None;
        Ok(out)
    })
}

fn index(p: &Value, cmd: &str) -> Result<usize> {
    p.get("index").and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok()).ok_or_else(|| bad(cmd, "index is required"))
}

/// Insert a new SmartArt graphic (`insert.smartArt`).
pub fn insert(s: &mut Session, kind: &str, mut nodes: Vec<DiagramNode>) -> Result<Value> {
    let kind = if is_kind(kind) { kind } else { "process" };
    if nodes.is_empty() {
        nodes = (0..3).map(|_| DiagramNode { text: "Text".into(), level: 0, picture: None, assistant: false, title: String::new() }).collect();
    }
    normalize(&mut nodes);
    let d = Diagram { kind: kind.into(), nodes, ..Default::default() };
    let size = s.doc()?.doc.slide_size;
    let area = Xfrm::new(size.width * 0.1, size.height * 0.28, size.width * 0.8, size.height * 0.6);
    let (id, ids) = s.edit(|doc, sel| {
        let children = regenerate("insert.smartArt", doc, sel, &d, area, Affine::IDENTITY)?;
        let ids: Vec<u32> = children.iter().map(|c| c.id.0).collect();
        let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("insert.smartArt", NO_ID_SPACE))?);
        let g = Shape {
            id,
            name: format!("Diagram ({kind})"),
            xfrm: Some(area),
            kind: ShapeKind::Group { children, child: area },
            diagram: Some(d),
            ..Default::default()
        };
        crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?.push(g);
        sel.shapes = vec![id];
        sel.text = None;
        Ok((id, ids))
    })?;
    Ok(json!({"id": id.0, "ids": ids}))
}

pub(super) fn nodes(s: &mut Session, p: &Value) -> Result<Value> {
    let gid = target_group(s, p, "smartArt.nodes")?;
    let g = shape_of(s, gid)?;
    let mut d = g.diagram.unwrap_or_default();
    if let ShapeKind::Group { children, .. } = &g.kind {
        sync_text(&mut d, children);
    }
    Ok(json!({"id": gid.0, "kind": d.kind, "nodes": d.nodes}))
}

pub(super) fn set_nodes(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.setNodes";
    let given: Option<Vec<DiagramNode>> = match (p.get("nodes"), p.get("lines").and_then(Value::as_array)) {
        (Some(v), _) => Some(serde_json::from_value(v.clone()).map_err(|e| bad(CMD, e.to_string()))?),
        (None, Some(a)) => Some(nodes_from_lines(a.iter().filter_map(Value::as_str))),
        _ => None,
    };
    let one = p.get("index").map(|_| index(p, CMD)).transpose()?;
    let text = str_param(p, "text").map(String::from);
    let title = str_param(p, "title").map(String::from);
    edit_diagram(s, p, CMD, |d| {
        if let Some(n) = given {
            d.nodes = n;
        }
        if let (Some(i), Some(t)) = (one, text) {
            d.nodes.get_mut(i).ok_or_else(|| bad(CMD, "no such node"))?.text = t;
        }
        if let (Some(i), Some(t)) = (one, title) {
            d.nodes.get_mut(i).ok_or_else(|| bad(CMD, "no such node"))?.title = t;
        }
        Ok(Value::Null)
    })
}

pub(super) fn add_node(s: &mut Session, p: &Value) -> Result<Value> {
    let i = p.get("index").and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok());
    let pos = str_param(p, "position").unwrap_or("after").to_string();
    let text = str_param(p, "text").unwrap_or("").to_string();
    edit_diagram(s, p, "smartArt.addNode", |d| {
        let at = add(&mut d.nodes, i, &pos, &text);
        Ok(json!({"index": at}))
    })
}

pub(super) fn remove_node(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.removeNode";
    let i = index(p, CMD)?;
    edit_diagram(s, p, CMD, |d| if remove(&mut d.nodes, i) { Ok(Value::Null) } else { Err(bad(CMD, "no such node")) })
}

pub(super) fn promote(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.promote";
    let i = index(p, CMD)?;
    edit_diagram(s, p, CMD, |d| if promote_node(&mut d.nodes, i) { Ok(Value::Null) } else { Err(bad(CMD, "already at the top level")) })
}

pub(super) fn demote(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.demote";
    let i = index(p, CMD)?;
    edit_diagram(s, p, CMD, |d| if demote_node(&mut d.nodes, i) { Ok(Value::Null) } else { Err(bad(CMD, "nothing above to demote under")) })
}

/// Convert to SmartArt: the selected text shape's paragraphs become the nodes of a new graphic in
/// the shape's place.
pub(super) fn from_text(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.fromText";
    let kind = str_param(p, "kind").filter(|k| is_kind(k)).unwrap_or("list").to_string();
    let id = *targets(s, p)?.first().ok_or_else(|| bad(CMD, "select a text box"))?;
    let (area, nodes) = {
        let st = s.doc()?;
        let shapes = current_shapes(&st.doc, &st.selection).ok_or_else(|| bad(CMD, "no slide"))?;
        let sh = shapes.iter().find(|x| x.id == id).ok_or_else(|| bad(CMD, "select a text box on the slide"))?;
        let body =
            sh.text.as_ref().filter(|b| b.paragraphs.iter().any(|p| !p.text().trim().is_empty())).ok_or_else(|| bad(CMD, "the shape has no text"))?;
        let mut nodes: Vec<DiagramNode> = body
            .paragraphs
            .iter()
            .filter(|p| !p.text().trim().is_empty())
            .map(|p| DiagramNode { text: p.text().trim().to_string(), level: p.level.min(MAX_LEVEL), ..Default::default() })
            .collect();
        normalize(&mut nodes);
        // A small text box grows to a size a diagram can use, keeping its top left on the slide.
        let mut a = xfrm_of(&st.doc, &st.selection, sh);
        let size = st.doc.slide_size;
        a.w = a.w.max(size.width * 0.5).min(size.width);
        a.h = a.h.max(size.height * 0.35).min(size.height);
        a.x = a.x.min(size.width - a.w).max(0.0);
        a.y = a.y.min(size.height - a.h).max(0.0);
        a.rot = 0.0;
        (a, nodes)
    };
    let d = Diagram { kind: kind.clone(), nodes, ..Default::default() };
    let gid = s.edit(|doc, sel| {
        let children = regenerate(CMD, doc, sel, &d, area, Affine::IDENTITY)?;
        let gid = ShapeId(doc.alloc_id().ok_or_else(|| bad(CMD, NO_ID_SPACE))?);
        let g = Shape {
            id: gid,
            name: format!("Diagram ({kind})"),
            xfrm: Some(area),
            kind: ShapeKind::Group { children, child: area },
            diagram: Some(d),
            ..Default::default()
        };
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
        let at = shapes.iter().position(|x| x.id == id).ok_or_else(|| bad(CMD, "no such shape"))?;
        // In the text shape's place in the z-order.
        shapes[at] = g;
        sel.shapes = vec![gid];
        sel.text = None;
        Ok(gid)
    })?;
    Ok(json!({"id": gid.0}))
}

/// Convert to Text: a text box with the outline, one bulleted paragraph per node.
pub(super) fn to_text(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.toText";
    let gid = target_group(s, p, CMD)?;
    let (_, d) = selected_for(s, gid).ok_or_else(|| bad(CMD, "select a Diagram graphic"))?;
    // The sizes the graphic's text shows at: its titles' and its bullets' (shrunk to fit included).
    let (title_pt, bullet_pt) = {
        let st = s.doc()?;
        let shapes = current_shapes(&st.doc, &st.selection).ok_or_else(|| bad(CMD, "no slide"))?;
        let g = diagram_group(shapes, gid).ok_or_else(|| bad(CMD, "select a Diagram graphic"))?;
        text_sizes(g.children())
    };
    let new = s.edit(|doc, sel| {
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
        let at = shapes.iter().position(|x| x.id == gid).ok_or_else(|| bad(CMD, "the graphic isn't at the top of the slide"))?;
        let area = shapes[at].xfrm.unwrap_or_default();
        let mut body = TextBody::default();
        for n in &d.nodes {
            let mut para = Paragraph::new(&n.text);
            para.level = n.level.min(MAX_LEVEL);
            let size = if n.level == 0 { title_pt } else { bullet_pt };
            for r in &mut para.runs {
                r.props.size = Some(size);
            }
            para.end_props.size = Some(size);
            para.props.bullet = Some(deckcraft_model::text::Bullet::Char { char: "•".into() });
            para.props.margin_left = Some(18.0 * (para.level as f64 + 1.0));
            para.props.indent = Some(-14.0);
            body.paragraphs.push(para);
        }
        if body.paragraphs.is_empty() {
            body.paragraphs.push(Paragraph::new(""));
        }
        body.body.wrap = Some(true);
        body.body.autofit = Some(AutoFit::Shrink { font_scale: Some(1.0), line_reduction: 0.0 });
        let id = ShapeId(doc.alloc_id().ok_or_else(|| bad(CMD, NO_ID_SPACE))?);
        let tb =
            Shape { id, name: "Text".into(), xfrm: Some(area), text_box: true, text: Some(body), geom: Geom::preset("rect"), ..Default::default() };
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
        shapes[at] = tb;
        sel.shapes = vec![id];
        sel.text = None;
        Ok(id)
    })?;
    Ok(json!({"id": new.0}))
}

/// Convert to Shapes: keep the drawing as an ordinary group.
pub(super) fn to_shapes(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.toShapes";
    let gid = target_group(s, p, CMD)?;
    s.edit(|doc, sel| {
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
        let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| bad(CMD, "no such shape"))?;
        g.diagram = None;
        g.name = "Group".into();
        sel.shapes = vec![gid];
        Ok(())
    })?;
    Ok(Value::Null)
}

/// The most common title and bullet font sizes in a diagram's shapes (20 and 14 pt when none).
fn text_sizes(children: &[Shape]) -> (f64, f64) {
    let mut titles: Vec<f64> = vec![];
    let mut bullets: Vec<f64> = vec![];
    for c in children {
        let Some(b) = &c.text else { continue };
        for p in &b.paragraphs {
            let Some(sz) = p.runs.iter().find_map(|r| r.props.size) else { continue };
            if p.props.bullet.is_some() { bullets.push(sz) } else { titles.push(sz) }
        }
    }
    let mode = |v: &mut Vec<f64>, d: f64| {
        v.sort_by(|a, b| a.total_cmp(b));
        let mut best = (d, 0usize);
        let mut k = 0;
        while k < v.len() {
            let j = v[k..].iter().take_while(|x| (**x - v[k]).abs() < 1e-9).count();
            if j > best.1 {
                best = (v[k], j);
            }
            k += j;
        }
        best.0
    };
    (mode(&mut titles, 20.0), mode(&mut bullets, 14.0))
}

/// The graphic `gid` with its outline (typed text synced).
fn selected_for(s: &Session, gid: ShapeId) -> Option<(ShapeId, Diagram)> {
    let st = s.doc().ok()?;
    let shapes = current_shapes(&st.doc, &st.selection)?;
    let g = diagram_group(shapes, gid)?;
    let mut d = g.diagram.clone()?;
    if let ShapeKind::Group { children, .. } = &g.kind {
        sync_text(&mut d, children);
    }
    Some((g.id, d))
}

pub(super) fn set_picture(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.picture";
    let i = index(p, CMD)?;
    let media = if bool_or(p, "reset", false) {
        None
    } else {
        let (name, bytes) = crate::cmd::insert::media_bytes(p, CMD)?;
        let ct = crate::cmd::insert::content_type(&name, &bytes);
        target_group(s, p, CMD)?;
        Some(s.edit(|doc, _| doc.add_media(&name, ct, bytes).ok_or_else(|| bad(CMD, NO_ID_SPACE)))?)
    };
    edit_diagram(s, p, CMD, |d| {
        // A sub-point's picture is its top-level node's: that's the node the placeholder shows.
        let top = (0..=i.min(d.nodes.len().saturating_sub(1))).rev().find(|k| d.nodes.get(*k).is_some_and(|n| n.level == 0)).unwrap_or(i);
        let n = d.nodes.get_mut(top).ok_or_else(|| bad(CMD, "no such node"))?;
        n.picture = media;
        Ok(Value::Null)
    })
}

/// The SmartArt graphics among the selected shapes (top level), for Home › Font on a graphic.
pub(crate) fn selected_graphics(s: &Session) -> Vec<ShapeId> {
    let Ok(st) = s.doc() else { return vec![] };
    st.selection.shapes.iter().copied().filter(|id| st.shape(*id).is_some_and(|sh| sh.diagram.is_some())).collect()
}

/// For an imported graphic, apply `f` to the text of every shape of its retained drawing and record the change on
/// the diagram with `note`, without regenerating (PowerPoint keeps the file's own drawing and only restyles its
/// text). Returns false, touching nothing, for a generated graphic.
fn restyle_imported(s: &mut Session, gid: ShapeId, cmd: &str, share: bool, note: impl FnOnce(&mut Diagram), f: impl Fn(&mut Shape)) -> Result<bool> {
    if !s.doc()?.shape(gid).and_then(|g| g.diagram.as_ref()).is_some_and(|d| d.imported) {
        return Ok(false);
    }
    restyle(s, gid, cmd, share, note, f)?;
    Ok(true)
}

/// Apply `f` to the text of every shape of graphic `gid` where it is and record the change on the diagram with
/// `note`, as one edit. For an imported graphic, and for a change that does not move a generated one's layout.
fn restyle(s: &mut Session, gid: ShapeId, cmd: &str, share: bool, note: impl FnOnce(&mut Diagram), f: impl Fn(&mut Shape)) -> Result<()> {
    fn walk(v: &mut [Shape], f: &impl Fn(&mut Shape)) {
        for sh in v {
            f(sh);
            if let ShapeKind::Group { children, .. } = &mut sh.kind {
                walk(children, f);
            }
        }
    }
    s.edit(|doc, sel| {
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(cmd, "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| bad(cmd, "no such shape"))?;
        if let ShapeKind::Group { children, .. } = &mut sh.kind {
            walk(children, &f);
        }
        if let Some(d) = &mut sh.diagram {
            note(d);
        }
        // The nodes share one scale again, in the same edit.
        if share {
            refit_graphic(doc, sel, gid);
        }
        Ok(())
    })
}

/// Shrink-on-overflow back on the text of a shape whose size a set size had fixed (`AutoFit::None`).
fn restore_shrink(sh: &mut Shape) {
    if let Some(t) = sh.text.as_mut()
        && matches!(t.body.autofit, Some(AutoFit::None))
    {
        t.body.autofit = Some(AutoFit::Shrink { font_scale: Some(1.0), line_reduction: 0.0 });
    }
}

/// Whether graphic `gid` has a size set for its nodes (what turned shrink-on-overflow off on its text).
fn has_set_size(s: &Session, gid: ShapeId) -> bool {
    s.doc().ok().and_then(|st| st.shape(gid)).and_then(|g| g.diagram.as_ref()).is_some_and(|d| d.font_size.is_some())
}

/// Set the size of every node's text of graphic `gid` (`None`: automatic).
pub(crate) fn set_font_size(s: &mut Session, gid: ShapeId, size: Option<f64>, cmd: &str) -> Result<()> {
    if let Some(z) = size
        && restyle_imported(s, gid, cmd, false, |d| d.font_size = Some(z), |sh| set_size(sh, z))?
    {
        return Ok(());
    }
    // Automatic again on an imported graphic that has no set size: the file's drawing stays. Once a
    // size was set, the drawing's own run sizes are gone and shrinking cannot enlarge the text, so the
    // graphic is laid out afresh below (as PowerPoint's Reset Graphic re-lays one out), which sizes
    // its text automatically.
    if size.is_none() && !has_set_size(s, gid) && restyle_imported(s, gid, cmd, true, |d| d.font_size = None, |_| {})? {
        return Ok(());
    }
    edit_diagram(s, &json!({"id": gid.0}), cmd, |d| {
        d.font_size = size;
        Ok(())
    })
}

/// Colour every node's text of graphic `gid`. The colour does not move the layout, so a generated graphic is
/// coloured where it is, like an imported one: its nodes keep their ids and the formatting typed into them. The
/// colour is kept on the diagram for the next layout.
pub(crate) fn set_text_color(s: &mut Session, gid: ShapeId, color: ColorRef, cmd: &str) -> Result<()> {
    let c = color.clone();
    restyle(s, gid, cmd, false, |d| d.text_color = Some(c), |sh| set_color(sh, &color))
}

/// Back to the style's automatic text colour for every node of graphic `gid`. An imported graphic keeps its
/// drawing and loses the colours its text has of its own (the colours the file set are not recoverable). A
/// generated graphic takes back the colours its style paints, where it is: colour does not move the layout, so
/// its nodes keep their ids and the formatting typed into them. Nothing to clear is no edit.
pub(crate) fn clear_text_color(s: &mut Session, gid: ShapeId, cmd: &str) -> Result<()> {
    let g = s.doc()?.shape(gid).cloned().ok_or_else(|| bad(cmd, "no such shape"))?;
    let (ShapeKind::Group { children, child }, Some(d)) = (g.kind, g.diagram) else { return Err(bad(cmd, "not a Diagram graphic")) };
    if d.imported {
        let mut colored = d.text_color.is_some();
        deckcraft_model::walk(&children, &mut |sh, _| colored |= has_color(sh));
        if !colored {
            return Ok(());
        }
        return restyle(s, gid, cmd, false, |d| d.text_color = None, unset_color);
    }
    let mut plain = d.clone();
    sync_text(&mut plain, &children);
    plain.text_color = None;
    let mut kids = children;
    match restore_colors(&plain, child, &mut kids) {
        Some(false) if d.text_color.is_none() => Ok(()),
        Some(_) => s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(cmd, "no slide"))?;
            let sh = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| bad(cmd, "no such shape"))?;
            sh.kind = ShapeKind::Group { children: kids, child };
            if let Some(d) = &mut sh.diagram {
                d.text_color = None;
            }
            Ok(())
        }),
        // Text typed into the nodes no longer matches the outline paragraph for paragraph: lay it out afresh.
        None => edit_diagram(s, &json!({"id": gid.0}), cmd, |d| {
            d.text_color = None;
            Ok(())
        }),
    }
}

/// The Font dialog's other settings (family, bold, italic, underline, strikethrough, baseline, caps, spacing) on
/// every node's text of graphic `gid`: kept in the diagram so a regenerate applies them, in place on an imported one.
pub(crate) fn set_text_props(s: &mut Session, gid: ShapeId, props: RunProps, cmd: &str) -> Result<()> {
    fn merge(d: &mut Diagram, o: &RunProps) {
        let t = d.text_style.get_or_insert_with(RunProps::default);
        if o.font.is_some() {
            t.font = o.font.clone();
        }
        if o.underline.is_some() {
            t.underline = o.underline.clone();
        }
        t.bold = o.bold.or(t.bold);
        t.italic = o.italic.or(t.italic);
        t.strike = o.strike.or(t.strike);
        t.baseline = o.baseline.or(t.baseline);
        t.caps = o.caps.or(t.caps);
        t.spacing = o.spacing.or(t.spacing);
    }
    // Bold, a wider family or letter spacing changes what fits: the nodes take one fresh scale in the same edit.
    if restyle_imported(s, gid, cmd, true, |d| merge(d, &props), |sh| set_props(sh, &props))? {
        return Ok(());
    }
    edit_diagram(s, &json!({"id": gid.0}), cmd, |d| {
        merge(d, &props);
        Ok(())
    })
}

/// Clear All Formatting on graphic `gid`: every run property of its nodes' text goes (but the language and the link),
/// the stored text look with it. On an imported graphic that happens in place, in one edit; shrink-on-overflow comes
/// back where a set size had fixed the text.
pub(crate) fn clear_text_look(s: &mut Session, gid: ShapeId, cmd: &str) -> Result<()> {
    let fixed = has_set_size(s, gid);
    if restyle_imported(
        s,
        gid,
        cmd,
        true,
        |d| (d.text_color, d.font_size, d.text_style) = (None, None, None),
        move |sh| {
            clear_props(sh);
            if fixed {
                restore_shrink(sh);
            }
        },
    )? {
        return Ok(());
    }
    edit_diagram(s, &json!({"id": gid.0}), cmd, |d| {
        (d.text_color, d.font_size, d.text_style) = (None, None, None);
        Ok(())
    })
}

pub(super) fn font_size(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.fontSize";
    let size = match p.get("size") {
        Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .filter(|z| z.is_finite() && *z > 0.0)
                .ok_or_else(|| bad(CMD, "`size` is a font size in points (or null for automatic)"))?
                .clamp(1.0, 4000.0),
        ),
        None => return Err(bad(CMD, "missing `size` (points, or null for automatic)")),
    };
    let gid = target_group(s, p, CMD)?;
    set_font_size(s, gid, size, CMD)?;
    Ok(json!({"id": gid.0, "fontSize": size}))
}

/// The answer of a command that regenerated a graphic's shapes: the group's id and its new children's ids.
fn regenerated(s: &Session, gid: ShapeId) -> Value {
    let kids: Vec<u32> = match s.doc().ok().and_then(|st| st.shape(gid).map(|g| g.kind.clone())) {
        Some(ShapeKind::Group { children, .. }) => children.iter().map(|c| c.id.0).collect(),
        _ => vec![],
    };
    json!({"id": gid.0, "ids": kids})
}

pub(super) fn change_style(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.style";
    let v = str_param(p, "style").filter(|k| STYLES.iter().any(|(id, _)| id == k)).ok_or_else(|| bad(CMD, "unknown style"))?.to_string();
    let gid = target_group(s, p, CMD)?;
    edit_diagram(s, p, CMD, |d| {
        if d.style != v {
            d.style_xml = None;
        }
        d.style = v;
        Ok(Value::Null)
    })?;
    Ok(regenerated(s, gid))
}

pub(super) fn change_colors(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.colors";
    let v = str_param(p, "colors").filter(|k| COLORS.iter().any(|(id, _)| id == k)).ok_or_else(|| bad(CMD, "unknown colours"))?.to_string();
    let gid = target_group(s, p, CMD)?;
    edit_diagram(s, p, CMD, |d| {
        if d.colors != v {
            d.colors_xml = None;
        }
        d.colors = v;
        Ok(Value::Null)
    })?;
    Ok(regenerated(s, gid))
}

pub(super) fn change_layout(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.layout";
    let kind = str_param(p, "kind").filter(|k| is_kind(k)).ok_or_else(|| bad(CMD, "unknown layout"))?.to_string();
    let gid = target_group(s, p, CMD)?;
    edit_diagram(s, p, CMD, |d| {
        if d.kind != kind {
            // PowerPoint's own layout no longer applies.
            d.layout_id.clear();
            d.layout_xml = None;
        }
        d.kind = kind;
        Ok(Value::Null)
    })?;
    Ok(regenerated(s, gid))
}

#[cfg(test)]
mod changed_tests {
    use super::changed;
    use std::sync::Arc;

    /// An edit is found by comparing each slide with its own earlier state, wherever the slide is
    /// now: untouched slides are left out though one was inserted or removed before them, and the
    /// changed one comes with its earlier state, not the one that was at its index.
    #[test]
    fn a_changed_entry_is_paired_with_its_own_earlier_state_wherever_it_moved() {
        let old: Vec<Arc<(u32, &str)>> = (0..6).map(|i| Arc::new((i, "as it was"))).collect();
        let pairs = |new: &[Arc<(u32, &str)>]| -> Vec<(usize, u32)> { changed(&old, new, |x| x.0).into_iter().map(|(i, was)| (i, was.0)).collect() };
        assert_eq!(pairs(&old.clone()), [], "nothing changed");
        let mut edited = old.clone();
        edited[4] = Arc::new((4, "edited"));
        assert_eq!(pairs(&edited), [(4, 4)], "one edited in place");
        let mut inserted = edited.clone();
        inserted.insert(1, Arc::new((99, "new")));
        assert_eq!(pairs(&inserted), [(5, 4)], "a new one before it: no earlier state for that, and the edited one is found by id");
        let mut removed = edited.clone();
        removed.remove(0);
        assert_eq!(pairs(&removed), [(3, 4)], "one removed before it");
        let mut reversed = edited.clone();
        reversed.reverse();
        assert_eq!(pairs(&reversed), [(1, 4)], "reordered: the untouched ones are still their own earlier state");
    }
}
