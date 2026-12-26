use std::collections::HashSet;

use super::nodes::{add, demote_node, nodes_from_lines, normalize, promote_node, remove, sync_text};
use super::paint::layout;
use super::{
    AutoFit, COLORS, Diagram, DiagramNode, EngineError, Geom, MAX_LEVEL, NO_ID_SPACE, Paragraph, Presentation, Result, STYLES, Session, Shape,
    ShapeId, ShapeKind, SmartArtChange, TextBody, Value, Xfrm, bad, bool_or, current_shapes, is_kind, json, shape_of, str_param, targets, xfrm_of,
};
use deckcraft_model::MAX_DIAGRAM_NODES;

/// The reserved id range deterministically minted diagram shapes use: below `i32::MAX` so the
/// `.pptx` writer keeps the id, and away from the document counter's low range.
const MINT_BASE: u32 = 0x4000_0000;
const MINT_MASK: u32 = 0x3FFF_FFFE;
/// Minting domains for shapes a conversion creates next to a diagram's regenerated children.
const GROUP_ORDINAL: u32 = 0x8000_0000;
const TEXT_ORDINAL: u32 = 0x8000_0001;

/// A deterministic shape id for a shape generated for diagram group `seed` at `ordinal`: the same
/// pair always names the same id on every replica, independent of the document's id counter (the
/// `GroupId::mint` pattern). The diagram's regenerated children use their layout position as the
/// ordinal, so a layout/style edit rewrites them with the same ids everywhere.
pub(crate) fn mint_shape_id(seed: ShapeId, ordinal: u32) -> ShapeId {
    let mut x = ((u64::from(seed.0) << 32) | u64::from(ordinal)) ^ 0x9E37_79B9_7F4A_7C15;
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    ShapeId(MINT_BASE | ((x as u32) & MINT_MASK))
}

fn note_id(ids: &mut HashSet<u32>, skip: &HashSet<u32>, id: u32) {
    if !skip.contains(&id) {
        ids.insert(id);
    }
}

/// Every object id the document already uses, minus `skip` (the shapes a step replaces).
fn used_ids(doc: &Presentation, skip: &HashSet<u32>) -> HashSet<u32> {
    let mut ids = HashSet::new();
    for slide in &doc.slides {
        note_id(&mut ids, skip, slide.id.0);
        deckcraft_model::walk(&slide.shapes, &mut |sh, _| note_id(&mut ids, skip, sh.id.0));
    }
    for master in &doc.masters {
        note_id(&mut ids, skip, master.id.0);
        deckcraft_model::walk(&master.shapes, &mut |sh, _| note_id(&mut ids, skip, sh.id.0));
        for layout in &master.layouts {
            note_id(&mut ids, skip, layout.id.0);
            deckcraft_model::walk(&layout.shapes, &mut |sh, _| note_id(&mut ids, skip, sh.id.0));
        }
    }
    for extra in [doc.notes_master.as_deref(), doc.handout_master.as_deref()].into_iter().flatten() {
        note_id(&mut ids, skip, extra.id.0);
        deckcraft_model::walk(&extra.shapes, &mut |sh, _| note_id(&mut ids, skip, sh.id.0));
    }
    for item in &doc.media {
        note_id(&mut ids, skip, item.id.0);
    }
    ids
}

fn ensure_free(cmd: &str, doc: &Presentation, id: ShapeId, skip: &HashSet<u32>) -> Result<()> {
    if skip.contains(&id.0) || !used_ids(doc, skip).contains(&id.0) {
        return Ok(());
    }
    Err(bad(cmd, format!("shape id {} is already in use; the diagram cannot be written here", id.0)))
}

fn collect_subtree(shapes: &[Shape], out: &mut HashSet<u32>) {
    deckcraft_model::walk(shapes, &mut |sh, _| {
        out.insert(sh.id.0);
    });
}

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

/// Children of diagram `d` for group `group` inside its child space `area`, with deterministic
/// minted ids. `skip` names the shapes this step replaces (the group's old children or a
/// converted shape), which may legitimately share an id with the new ones.
fn regenerate(cmd: &str, doc: &Presentation, group: ShapeId, d: &Diagram, area: Xfrm, skip: &HashSet<u32>) -> Result<Vec<Shape>> {
    let mut v = layout(d, area);
    let mut minted = HashSet::new();
    for (ordinal, sh) in v.iter_mut().enumerate() {
        let ordinal = u32::try_from(ordinal).map_err(|_| bad(cmd, "the diagram draws too many shapes"))?;
        sh.id = mint_shape_id(group, ordinal);
        if sh.id == group || !minted.insert(sh.id.0) {
            return Err(bad(cmd, format!("diagram shape id {} collides with another generated shape", sh.id.0)));
        }
    }
    let used = used_ids(doc, skip);
    if let Some(clash) = v.iter().find(|sh| used.contains(&sh.id.0)) {
        return Err(bad(cmd, format!("diagram shape id {} is already in use", clash.id.0)));
    }
    Ok(v)
}

/// Read the diagram (with typed text synced), let `f` change it, and regenerate the group.
fn edit_diagram<T>(s: &mut Session, p: &Value, cmd: &str, f: impl FnOnce(&mut Diagram) -> Result<T>) -> Result<T> {
    let gid = target_group(s, p, cmd)?;
    s.edit(|doc, sel| {
        let g = current_shapes(doc, sel).and_then(|v| deckcraft_model::find_shape(v, gid)).cloned().ok_or_else(|| bad(cmd, "no such shape"))?;
        let (ShapeKind::Group { children, child }, Some(mut d)) = (g.kind, g.diagram) else { return Err(bad(cmd, "not a Diagram graphic")) };
        let mut skip = HashSet::new();
        collect_subtree(&children, &mut skip);
        sync_text(&mut d, &children);
        let out = f(&mut d)?;
        normalize(&mut d.nodes);
        d.imported = false;
        let kids = regenerate(cmd, doc, gid, &d, child, &skip)?;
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
        let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("insert.smartArt", NO_ID_SPACE))?);
        let children = regenerate("insert.smartArt", doc, id, &d, area, &HashSet::new())?;
        let ids: Vec<u32> = children.iter().map(|c| c.id.0).collect();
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

/// The box and outline a text shape converts to: one node per non-empty paragraph with its level,
/// and a box grown enough for a diagram with its top left kept on the slide.
fn from_text_parts(doc: &Presentation, sel: &crate::Selection, id: ShapeId, cmd: &str) -> Result<(Xfrm, Vec<DiagramNode>)> {
    let shapes = current_shapes(doc, sel).ok_or_else(|| bad(cmd, "no slide"))?;
    let sh = shapes.iter().find(|x| x.id == id).ok_or_else(|| bad(cmd, "select a text box on the slide"))?;
    let body =
        sh.text.as_ref().filter(|b| b.paragraphs.iter().any(|p| !p.text().trim().is_empty())).ok_or_else(|| bad(cmd, "the shape has no text"))?;
    let mut nodes: Vec<DiagramNode> = body
        .paragraphs
        .iter()
        .filter(|p| !p.text().trim().is_empty())
        .map(|p| DiagramNode { text: p.text().trim().to_string(), level: p.level.min(MAX_LEVEL), ..Default::default() })
        .collect();
    normalize(&mut nodes);
    if nodes.len() > MAX_DIAGRAM_NODES {
        return Err(bad(cmd, format!("{} diagram nodes exceed the cap of {MAX_DIAGRAM_NODES}", nodes.len())));
    }
    // A small text box grows to a size a diagram can use, keeping its top left on the slide.
    let mut a = xfrm_of(doc, sel, sh);
    let size = doc.slide_size;
    a.w = a.w.max(size.width * 0.5).min(size.width);
    a.h = a.h.max(size.height * 0.35).min(size.height);
    a.x = a.x.min(size.width - a.w).max(0.0);
    a.y = a.y.min(size.height - a.h).max(0.0);
    a.rot = 0.0;
    Ok((a, nodes))
}

/// The bulleted text box a diagram converts to.
fn text_box_body(d: &Diagram, title_pt: f64, bullet_pt: f64) -> TextBody {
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
    body
}

/// Convert to SmartArt: the selected text shape's paragraphs become the nodes of a new graphic in
/// the shape's place.
pub(super) fn from_text(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.fromText";
    let kind = str_param(p, "kind").filter(|k| is_kind(k)).unwrap_or("list").to_string();
    let id = *targets(s, p)?.first().ok_or_else(|| bad(CMD, "select a text box"))?;
    let (area, nodes) = {
        let st = s.doc()?;
        from_text_parts(&st.doc, &st.selection, id, CMD)?
    };
    let d = Diagram { kind: kind.clone(), nodes, ..Default::default() };
    let gid = s.edit(|doc, sel| {
        let mut skip = HashSet::new();
        skip.insert(id.0);
        let gid = mint_shape_id(id, GROUP_ORDINAL);
        ensure_free(CMD, doc, gid, &skip)?;
        let children = regenerate(CMD, doc, gid, &d, area, &skip)?;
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
        let body = text_box_body(&d, title_pt, bullet_pt);
        let mut skip = HashSet::new();
        collect_subtree(&shapes[at..=at], &mut skip);
        let id = mint_shape_id(gid, TEXT_ORDINAL);
        ensure_free(CMD, doc, id, &skip)?;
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

/// The top-level node whose picture placeholder shows the picture of node `index` (a sub-point's
/// picture belongs to its group's top-level node).
fn picture_top(nodes: &[DiagramNode], index: usize) -> Option<usize> {
    if nodes.is_empty() {
        return None;
    }
    let top = (0..=index.min(nodes.len().saturating_sub(1))).rev().find(|k| nodes.get(*k).is_some_and(|n| n.level == 0)).unwrap_or(index);
    (top < nodes.len()).then_some(top)
}

/// One exact structural SmartArt change (`smartArt.exact`): validate the typed change, write it in
/// one edit and regenerate the group with deterministically minted child ids. A conversion
/// replaces the shape in its slot with an id derived from the converted shape, so every replica
/// reaches the same shape tree without depending on the document's id counter. Refusals leave the
/// document untouched.
pub(super) fn exact(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "smartArt.exact";
    let raw_id = p.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).ok_or_else(|| bad(CMD, "id is required"))?;
    let value = p.get("change").ok_or_else(|| bad(CMD, "missing `change`"))?;
    let change: SmartArtChange = serde_json::from_value(value.clone()).map_err(|e| bad(CMD, format!("invalid `change`: {e}")))?;
    let id = ShapeId(raw_id);
    {
        let st = s.doc()?;
        let shapes = current_shapes(&st.doc, &st.selection).ok_or_else(|| bad(CMD, "no slide"))?;
        match &change {
            SmartArtChange::FromText { kind } => {
                if !is_kind(kind) {
                    return Err(bad(CMD, "unknown layout"));
                }
                let sh = shapes.iter().find(|x| x.id == id).ok_or_else(|| bad(CMD, "select a text box on the slide"))?;
                if !sh.text.as_ref().is_some_and(|b| b.paragraphs.iter().any(|p| !p.text().trim().is_empty())) {
                    return Err(bad(CMD, "the shape has no text"));
                }
            }
            SmartArtChange::ToText | SmartArtChange::ToShapes => {
                let g = shapes.iter().find(|x| x.id == id).ok_or_else(|| bad(CMD, "select a Diagram graphic"))?;
                if g.diagram.is_none() || !matches!(g.kind, ShapeKind::Group { .. }) {
                    return Err(bad(CMD, "not a Diagram graphic"));
                }
            }
            other => {
                let g = shapes.iter().find(|x| x.id == id).ok_or_else(|| bad(CMD, "select a Diagram graphic"))?;
                let (ShapeKind::Group { .. }, Some(d)) = (&g.kind, g.diagram.as_ref()) else {
                    return Err(bad(CMD, "not a Diagram graphic"));
                };
                match other {
                    SmartArtChange::SetNodes { nodes } => {
                        if nodes.len() > MAX_DIAGRAM_NODES {
                            return Err(bad(CMD, format!("{} diagram nodes exceed the cap of {MAX_DIAGRAM_NODES}", nodes.len())));
                        }
                    }
                    SmartArtChange::AddNode { .. } => {
                        if d.nodes.len() >= MAX_DIAGRAM_NODES {
                            return Err(bad(CMD, format!("{} diagram nodes exceed the cap of {MAX_DIAGRAM_NODES}", d.nodes.len() + 1)));
                        }
                    }
                    SmartArtChange::RemoveNode { index } | SmartArtChange::Promote { index } | SmartArtChange::Demote { index } => {
                        if *index as usize >= d.nodes.len() {
                            return Err(bad(CMD, "no such node"));
                        }
                    }
                    SmartArtChange::Layout { kind } => {
                        if !is_kind(kind) {
                            return Err(bad(CMD, "unknown layout"));
                        }
                    }
                    SmartArtChange::Style { style } => {
                        if !STYLES.iter().any(|(id, _)| id == style) {
                            return Err(bad(CMD, "unknown style"));
                        }
                    }
                    SmartArtChange::Colors { colors } => {
                        if !COLORS.iter().any(|(id, _)| id == colors) {
                            return Err(bad(CMD, "unknown colours"));
                        }
                    }
                    SmartArtChange::Picture { index, media } => {
                        if *index as usize >= d.nodes.len() || picture_top(&d.nodes, *index as usize).is_none() {
                            return Err(bad(CMD, "no such node"));
                        }
                        if let Some(media) = media
                            && !st.doc.media.iter().any(|item| item.id == *media)
                        {
                            return Err(bad(CMD, format!("diagram picture {} is not in the document", media.0)));
                        }
                    }
                    SmartArtChange::FromText { .. } | SmartArtChange::ToText | SmartArtChange::ToShapes => {
                        return Err(bad(CMD, "unsupported change"));
                    }
                }
            }
        }
    }
    s.edit(|doc, sel| match &change {
        SmartArtChange::FromText { kind } => {
            let (area, nodes) = from_text_parts(doc, sel, id, CMD)?;
            let d = Diagram { kind: kind.clone(), nodes, ..Default::default() };
            let mut skip = HashSet::new();
            skip.insert(id.0);
            let gid = mint_shape_id(id, GROUP_ORDINAL);
            ensure_free(CMD, doc, gid, &skip)?;
            let children = regenerate(CMD, doc, gid, &d, area, &skip)?;
            let ids: Vec<u32> = children.iter().map(|c| c.id.0).collect();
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
            shapes[at] = g;
            sel.shapes = vec![gid];
            sel.text = None;
            Ok(json!({"id": gid.0, "ids": ids}))
        }
        SmartArtChange::ToText => {
            let (at, area, d, title_pt, bullet_pt, skip) = {
                let shapes = current_shapes(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
                let at = shapes.iter().position(|x| x.id == id).ok_or_else(|| bad(CMD, "the graphic isn't at the top of the slide"))?;
                let g = &shapes[at];
                let (ShapeKind::Group { children, .. }, Some(mut d)) = (&g.kind, g.diagram.clone()) else {
                    return Err(bad(CMD, "not a Diagram graphic"));
                };
                sync_text(&mut d, children);
                let (title_pt, bullet_pt) = text_sizes(children);
                let mut skip = HashSet::new();
                collect_subtree(&shapes[at..=at], &mut skip);
                (at, g.xfrm.unwrap_or_default(), d, title_pt, bullet_pt, skip)
            };
            let new_id = mint_shape_id(id, TEXT_ORDINAL);
            ensure_free(CMD, doc, new_id, &skip)?;
            let body = text_box_body(&d, title_pt, bullet_pt);
            let tb = Shape {
                id: new_id,
                name: "Text".into(),
                xfrm: Some(area),
                text_box: true,
                text: Some(body),
                geom: Geom::preset("rect"),
                ..Default::default()
            };
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
            shapes[at] = tb;
            sel.shapes = vec![new_id];
            sel.text = None;
            Ok(json!({"id": new_id.0}))
        }
        SmartArtChange::ToShapes => {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
            let g = shapes.iter_mut().find(|x| x.id == id).ok_or_else(|| bad(CMD, "no such shape"))?;
            if g.diagram.is_none() || !matches!(g.kind, ShapeKind::Group { .. }) {
                return Err(bad(CMD, "not a Diagram graphic"));
            }
            g.diagram = None;
            g.name = "Group".into();
            sel.shapes = vec![id];
            sel.text = None;
            Ok(json!({"id": id.0}))
        }
        other => {
            let g = current_shapes(doc, sel).and_then(|v| v.iter().find(|x| x.id == id)).cloned().ok_or_else(|| bad(CMD, "no such shape"))?;
            let (ShapeKind::Group { children, child }, Some(mut d)) = (g.kind, g.diagram) else {
                return Err(bad(CMD, "not a Diagram graphic"));
            };
            let mut skip = HashSet::new();
            collect_subtree(&children, &mut skip);
            sync_text(&mut d, &children);
            match other {
                SmartArtChange::SetNodes { nodes } => d.nodes = nodes.clone(),
                SmartArtChange::AddNode { index, position, text } => {
                    add(&mut d.nodes, index.map(|i| i as usize), position, text);
                }
                SmartArtChange::RemoveNode { index } => {
                    if !remove(&mut d.nodes, *index as usize) {
                        return Err(bad(CMD, "no such node"));
                    }
                }
                SmartArtChange::Promote { index } => {
                    if !promote_node(&mut d.nodes, *index as usize) {
                        return Err(bad(CMD, "already at the top level"));
                    }
                }
                SmartArtChange::Demote { index } => {
                    if !demote_node(&mut d.nodes, *index as usize) {
                        return Err(bad(CMD, "nothing above to demote under"));
                    }
                }
                SmartArtChange::Layout { kind } => {
                    if d.kind != *kind {
                        d.layout_id.clear();
                        d.layout_xml = None;
                    }
                    d.kind = kind.clone();
                }
                SmartArtChange::Style { style } => {
                    if d.style != *style {
                        d.style_xml = None;
                    }
                    d.style = style.clone();
                }
                SmartArtChange::Colors { colors } => {
                    if d.colors != *colors {
                        d.colors_xml = None;
                    }
                    d.colors = colors.clone();
                }
                SmartArtChange::Picture { index, media } => {
                    let top = picture_top(&d.nodes, *index as usize).ok_or_else(|| bad(CMD, "no such node"))?;
                    d.nodes[top].picture = *media;
                }
                SmartArtChange::FromText { .. } | SmartArtChange::ToText | SmartArtChange::ToShapes => {
                    return Err(bad(CMD, "unsupported change"));
                }
            }
            normalize(&mut d.nodes);
            d.imported = false;
            let kids = regenerate(CMD, doc, id, &d, child, &skip)?;
            let ids: Vec<u32> = kids.iter().map(|c| c.id.0).collect();
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad(CMD, "no slide"))?;
            let sh = shapes.iter_mut().find(|x| x.id == id).ok_or_else(|| bad(CMD, "no such shape"))?;
            sh.kind = ShapeKind::Group { children: kids, child };
            sh.diagram = Some(d);
            sel.shapes = vec![id];
            sel.text = None;
            Ok(json!({"id": id.0, "ids": ids}))
        }
    })
}
