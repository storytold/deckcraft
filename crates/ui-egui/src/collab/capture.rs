//! Turn a captured engine command into a change set, and prove the change set reproduces it.
//!
//! The UI layer hands the host a [`LocalEdit`]: the engine command it ran, its parameters and
//! answer, and the copy-on-write document it started from. This module reads the difference between
//! that document and the one the command left behind and describes it in the adapter's operation
//! vocabulary (`Op`). It then *proves* the description: a replica of the room's document applies
//! the operations and must end up byte-for-byte equal to the edited one. A command the vocabulary
//! cannot reproduce is refused, and the caller puts the room's document back, so an edit is never
//! shared half-way or silently kept local.
//!
//! The vocabulary is what the adapter models today: slides (insert, delete, move), the slide canvas
//! size, top-level preset shapes (insert, delete, box, rotation and flips, fill — solid, gradient or
//! pattern — outline and effects), grouping and z-order (group, ungroup and stacking moves as the
//! adapter's `Arrange` step), speaker notes, slide playback settings (transition and whole
//! animation list), body text (insert, delete, replace) both of a shape and of a table cell, and
//! run formatting over a character span (`TextFormat`/`CellFormat`). The shape properties outside
//! those steps — a picture fill (its media is local to one document), a reflection, a fill
//! overlay, a 3-D camera or material, a custom dash or an arrowhead size — fail the proof and are
//! refused rather than dropped.

use std::collections::{BTreeMap, BTreeSet};

use crate::LocalEdit;
use deckcraft_collab_adapter::{
    AnimationEdit, AnimationOptionsValue, AnimationTimingValue, Arrange, CellAlignValue, CellBordersValue, CellFillValue, CellKey, CellMarginsValue,
    ChangeSet, ChartDataValue, ChartOptionsValue, ChartSeriesData, EffectChange, EffectsValue, FillValue, Op, Place, RunFormat,
    Session as CollabSession, ShapeKey, SlideKey, SlideTransition, SmartArtChange, TableOptionsValue, TableProperty, TableStructure, ZOrder,
};
use deckcraft_engine::{DocState, Session as Engine};
use deckcraft_model::style::Shadow;
use deckcraft_model::table::{Cell, Row, Table};
use deckcraft_model::text::{Align, Caps, Strike};
use deckcraft_model::{Animation, ColorBase, ColorRef, Diagram, Effects, Fill, Geom, Paragraph, Presentation, RunProps, ShapeKind, TextBody};

/// A body the adapter can address: one shape's own text, or one table cell's.
type Body = (u32, u32, Option<(u32, u32)>);

/// The operations that describe `edit`, authored against `before` and reaching `after`.
pub fn ops_for(edit: &LocalEdit, before: &Presentation, after: &Presentation) -> Result<Vec<Op>, String> {
    let mut ops = Vec::new();
    slide_ops(edit, before, after, &mut ops)?;
    slide_size_op(edit, before, after, &mut ops)?;
    let common = common_slides(before, after);
    let mut covered = arrange_ops(before, after, &common, &mut ops);
    smartart_ops(edit, before, after, &common, &mut covered, &mut ops)?;
    shape_ops(before, after, &common, &covered, &mut ops)?;
    let replaced = table_ops(edit, before, after, &common, &mut ops)?;
    chart_ops(edit, before, after, &common, &mut ops);
    geometry_ops(before, after, &common, &mut ops)?;
    transform_ops(before, after, &common, &mut ops)?;
    fill_ops(before, after, &common, &mut ops)?;
    outline_ops(before, after, &common, &mut ops)?;
    effects_ops(before, after, &common, &mut ops)?;
    text_ops(before, after, &common, &replaced, &mut ops)?;
    format_ops(before, after, &common, &replaced, &mut ops)?;
    notes_ops(before, after, &common, &mut ops)?;
    playback_ops(edit, before, after, &common, &mut ops);
    Ok(ops)
}

/// Whether a replica of `before` applying `ops` reaches exactly `after`. The room applies the same
/// operations through the same adapter, so this is the parity the edit path promises.
pub fn reproduces(before: &Presentation, ops: &[Op], after: &Presentation) -> bool {
    if ops.is_empty() {
        return same_document(before, after);
    }
    let mut engine = Engine::new();
    engine.add_document(DocState::new(before.clone(), None, "capture".into()));
    let Ok(mut replica) = CollabSession::new(engine) else { return false };
    let set = ChangeSet::new("capture:verify", 0, "capture", ops.to_vec());
    replica.apply_remote(set).is_ok() && replica.document().is_some_and(|document| same_document(document, after))
}

fn same_document(a: &Presentation, b: &Presentation) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

fn slide_ids(document: &Presentation) -> Vec<u32> {
    document.slides.iter().map(|slide| slide.id.0).collect()
}

/// The slides present before and after, by id: the ones a shape or text step can address in both.
fn common_slides(before: &Presentation, after: &Presentation) -> Vec<u32> {
    let after_ids = slide_ids(after);
    slide_ids(before).into_iter().filter(|id| after_ids.contains(id)).collect()
}

fn slide_at(document: &Presentation, id: u32) -> Option<&deckcraft_model::Slide> {
    document.slides.iter().find(|slide| slide.id.0 == id).map(|slide| slide.as_ref())
}

fn slide_ops(edit: &LocalEdit, before: &Presentation, after: &Presentation, ops: &mut Vec<Op>) -> Result<(), String> {
    let old = slide_ids(before);
    let new = slide_ids(after);
    for id in &old {
        if !new.contains(id) {
            ops.push(Op::SlideDelete { slide: SlideKey(*id) });
        }
    }
    for (index, id) in new.iter().enumerate() {
        if !old.contains(id) {
            let layout = layout_name(edit, after, *id)?;
            ops.push(Op::SlideInsert { layout, at: index });
        }
    }
    if old.len() == new.len() && old != new && old.iter().all(|id| new.contains(id)) {
        let (slide, to) = moved_slide(&old, &new).ok_or_else(|| "the slide order changed in a way one move cannot describe".to_string())?;
        ops.push(Op::SlideMove { slide: SlideKey(slide), to });
    }
    Ok(())
}

/// The one slide whose removal-and-reinsertion at its new index turns the old order into the new
/// one. The adapter counts `to` without the moved slide, which is its index in the new order.
fn moved_slide(old: &[u32], new: &[u32]) -> Option<(u32, usize)> {
    let candidates: Vec<(u32, usize)> = old
        .iter()
        .filter_map(|id| {
            let to = new.iter().position(|other| other == id)?;
            let mut order: Vec<u32> = old.iter().copied().filter(|other| other != id).collect();
            order.insert(to, *id);
            (order == new).then_some((*id, to))
        })
        .collect();
    match candidates.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// The layout of an inserted slide. The command's own `layout` parameter is what the engine resolved
/// on the author's side; without one, the slide's own layout names itself.
fn layout_name(edit: &LocalEdit, after: &Presentation, slide_id: u32) -> Result<String, String> {
    if let Some(name) = edit.params.get("layout").and_then(serde_json::Value::as_str) {
        return Ok(name.to_string());
    }
    let slide = after.slides.iter().find(|slide| slide.id.0 == slide_id).ok_or_else(|| format!("slide {slide_id} is missing"))?;
    let (_, layout) = after.layout(slide.layout).ok_or_else(|| "the inserted slide has no layout".to_string())?;
    Ok(layout.name.clone())
}

/// A change to the deck's canvas size. Only the `scale: none` form travels: the replica applies
/// the same `design.slideSize` command, which stretches masters and layouts by the same ratio on
/// both sides, while a resize that also rescales slide content is refused rather than sent wrong.
fn slide_size_op(edit: &LocalEdit, before: &Presentation, after: &Presentation, ops: &mut Vec<Op>) -> Result<(), String> {
    if before.slide_size == after.slide_size {
        return Ok(());
    }
    let scale = edit.params.get("scale").and_then(serde_json::Value::as_str).unwrap_or("ensureFit");
    if edit.command != "design.slideSize" || scale != "none" {
        return Err("a slide resize that rescales the content is not expressible yet".into());
    }
    ops.push(Op::SlideSize { width: after.slide_size.width, height: after.slide_size.height });
    Ok(())
}

/// The shapes one arrangement step already accounted for, so the plain shape diff does not delete
/// or reinsert them as unrelated shapes.
#[derive(Default)]
struct Cover {
    added: Vec<u32>,
    removed: Vec<u32>,
}

/// A grouping, an ungrouping or a stacking move, as the adapter's `Arrange` change. The step is
/// derived from the tree difference: a group is the one added top-level shape whose children are
/// exactly the siblings that left the top level; an ungroup is a removed top-level group whose
/// children appeared there; a reorder is a same-set order change and becomes the moves that reach
/// the new order, each anchored on an already-fixed sibling. A nested change is not visible at the
/// top level, so it emits nothing and the proof refuses the edit instead of sharing half of it.
fn arrange_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> BTreeMap<u32, Cover> {
    let mut covered = BTreeMap::new();
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        let old_ids: Vec<u32> = old.shapes.iter().map(|shape| shape.id.0).collect();
        let new_ids: Vec<u32> = new.shapes.iter().map(|shape| shape.id.0).collect();
        if old_ids == new_ids {
            continue;
        }
        let removed: Vec<u32> = old_ids.iter().copied().filter(|id| !new_ids.contains(id)).collect();
        let added: Vec<u32> = new_ids.iter().copied().filter(|id| !old_ids.contains(id)).collect();

        // A group replaces its members: one added top-level group whose children are exactly the
        // siblings that left the top level.
        if added.len() == 1
            && !removed.is_empty()
            && let Some(group) = new.shapes.iter().find(|shape| shape.id.0 == added[0])
            && let ShapeKind::Group { children, .. } = &group.kind
        {
            let child_ids: Vec<u32> = children.iter().map(|shape| shape.id.0).collect();
            if child_ids.len() == removed.len() && removed.iter().all(|id| child_ids.contains(id)) {
                ops.push(Op::Arrange {
                    change: Arrange::Group { members: removed.iter().map(|id| ShapeKey { slide: *slide_id, shape: *id }).collect() },
                });
                covered.insert(*slide_id, Cover { added, removed });
                continue;
            }
        }

        // An ungroup splices a group's children into its slot: one removed top-level group whose
        // children appeared at the top level.
        if removed.len() == 1
            && !added.is_empty()
            && let Some(group) = old.shapes.iter().find(|shape| shape.id.0 == removed[0])
            && let ShapeKind::Group { children, .. } = &group.kind
        {
            let child_ids: Vec<u32> = children.iter().map(|shape| shape.id.0).collect();
            if child_ids.len() == added.len() && added.iter().all(|id| child_ids.contains(id)) {
                ops.push(Op::Arrange { change: Arrange::Ungroup { group: ShapeKey { slide: *slide_id, shape: removed[0] } } });
                covered.insert(*slide_id, Cover { added, removed });
                continue;
            }
        }

        // A pure reorder keeps the same set: emit the moves that reach the new order, each anchored
        // on a sibling already in place.
        if removed.is_empty() && added.is_empty() {
            for (shape, to) in moves_between(*slide_id, &old_ids, &new_ids) {
                ops.push(Op::Arrange { change: Arrange::Move { shape: ShapeKey { slide: *slide_id, shape }, to } });
            }
        }
    }
    covered
}

/// The moves that turn `old` into `new`, in the order they are applied. Each fixed prefix position
/// anchors the next move on its left neighbour (`Back` at the bottom), so the step resolves against
/// the same sibling list on every replica.
fn moves_between(slide: u32, old: &[u32], new: &[u32]) -> Vec<(u32, Place)> {
    let mut live = old.to_vec();
    let mut moves = Vec::new();
    for (target, id) in new.iter().enumerate() {
        let Some(current) = live.iter().position(|held| held == id) else { continue };
        if current == target {
            continue;
        }
        let order = match target.checked_sub(1).and_then(|left| new.get(left)) {
            Some(left) => ZOrder::After { shape: ShapeKey { slide, shape: *left } },
            None => ZOrder::Back,
        };
        moves.push((*id, Place { parent: None, order }));
        live.remove(current);
        live.insert(target.min(live.len()), *id);
    }
    moves
}

/// SmartArt edits: outline, layout/style/colours/picture changes on one diagram group and the
/// conversions that replace a shape in its slot (`fromText`/`toText`) or drop the outline
/// (`toShapes`). A conversion changes the top-level shape id, so it is covered here and the plain
/// shape diff neither deletes the old shape nor tries to insert a group. Every step is one
/// structural `SmartArt` op on the diagram group's own `shape:` scope.
fn smartart_ops(
    edit: &LocalEdit,
    before: &Presentation,
    after: &Presentation,
    common: &[u32],
    covered: &mut BTreeMap<u32, Cover>,
    ops: &mut Vec<Op>,
) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for (at, old_shape) in old.shapes.iter().enumerate() {
            if new.shapes.iter().any(|shape| shape.id == old_shape.id) {
                continue;
            }
            let Some(replacement) = new.shapes.get(at) else { continue };
            if replacement.id == old_shape.id || new.shapes.iter().any(|shape| shape.id == old_shape.id) {
                continue;
            }
            let key = ShapeKey::new(slide_id_from(*slide_id), old_shape.id);
            if old_shape.diagram.is_some() && matches!(old_shape.kind, ShapeKind::Group { .. }) && replacement.diagram.is_none() {
                ops.push(Op::SmartArt { shape: key, change: SmartArtChange::ToText });
                cover_step(covered.entry(*slide_id).or_default(), replacement.id.0, old_shape.id.0);
            } else if old_shape.diagram.is_none()
                && old_shape.text.is_some()
                && let Some(diagram) = &replacement.diagram
                && matches!(replacement.kind, ShapeKind::Group { .. })
            {
                ops.push(Op::SmartArt { shape: key, change: SmartArtChange::FromText { kind: diagram.kind.clone() } });
                cover_step(covered.entry(*slide_id).or_default(), replacement.id.0, old_shape.id.0);
            }
        }
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id == old_shape.id) else { continue };
            let Some(old_diagram) = &old_shape.diagram else { continue };
            let key = ShapeKey::new(slide_id_from(*slide_id), old_shape.id);
            let Some(new_diagram) = &new_shape.diagram else {
                ops.push(Op::SmartArt { shape: key, change: SmartArtChange::ToShapes });
                continue;
            };
            if old_diagram == new_diagram && old_shape.children() == new_shape.children() {
                continue;
            }
            emit_smartart_change(edit, old_diagram, new_diagram, key, ops)?;
        }
    }
    Ok(())
}

fn cover_step(cover: &mut Cover, added: u32, removed: u32) {
    if !cover.added.contains(&added) {
        cover.added.push(added);
    }
    if !cover.removed.contains(&removed) {
        cover.removed.push(removed);
    }
}

/// The one SmartArt change a `smartArt.*` command made. The command names the variant; its final
/// values come from the edited diagram, so a step never echoes a lossy rebuild. An unrecognised
/// command falls back to the field difference (outline, layout, style, colours, pictures), and
/// anything outside the vocabulary fails the proof rather than being shared half-way.
fn emit_smartart_change(edit: &LocalEdit, old: &Diagram, new: &Diagram, key: ShapeKey, ops: &mut Vec<Op>) -> Result<(), String> {
    let param_u32 = |name: &str| edit.params.get(name).and_then(serde_json::Value::as_u64).and_then(|v| u32::try_from(v).ok());
    let push = |change, ops: &mut Vec<Op>| ops.push(Op::SmartArt { shape: key, change });
    match edit.command.as_str() {
        "smartArt.setNodes" => push(SmartArtChange::SetNodes { nodes: new.nodes.clone() }, ops),
        "smartArt.addNode" => push(
            SmartArtChange::AddNode {
                index: param_u32("index"),
                position: edit.params.get("position").and_then(serde_json::Value::as_str).unwrap_or("after").to_string(),
                text: edit.params.get("text").and_then(serde_json::Value::as_str).unwrap_or("").to_string(),
            },
            ops,
        ),
        "smartArt.removeNode" => {
            let index = param_u32("index").ok_or_else(|| "smartArt.removeNode has no node index".to_string())?;
            push(SmartArtChange::RemoveNode { index }, ops);
        }
        "smartArt.promote" => {
            let index = param_u32("index").ok_or_else(|| "smartArt.promote has no node index".to_string())?;
            push(SmartArtChange::Promote { index }, ops);
        }
        "smartArt.demote" => {
            let index = param_u32("index").ok_or_else(|| "smartArt.demote has no node index".to_string())?;
            push(SmartArtChange::Demote { index }, ops);
        }
        "smartArt.layout" => push(SmartArtChange::Layout { kind: new.kind.clone() }, ops),
        "smartArt.style" => push(SmartArtChange::Style { style: new.style.clone() }, ops),
        "smartArt.colors" => push(SmartArtChange::Colors { colors: new.colors.clone() }, ops),
        "smartArt.picture" => {
            let index = param_u32("index").ok_or_else(|| "smartArt.picture has no node index".to_string())?;
            let top = (0..=index.min(new.nodes.len().saturating_sub(1) as u32) as usize)
                .rev()
                .find(|k| new.nodes.get(*k).is_some_and(|n| n.level == 0))
                .unwrap_or(index as usize);
            let media = new.nodes.get(top).and_then(|node| node.picture);
            push(SmartArtChange::Picture { index, media }, ops);
        }
        _ => {
            if old.kind != new.kind {
                push(SmartArtChange::Layout { kind: new.kind.clone() }, ops);
            }
            if old.style != new.style {
                push(SmartArtChange::Style { style: new.style.clone() }, ops);
            }
            if old.colors != new.colors {
                push(SmartArtChange::Colors { colors: new.colors.clone() }, ops);
            }
            if old.nodes != new.nodes {
                push(SmartArtChange::SetNodes { nodes: new.nodes.clone() }, ops);
            }
            for (index, node) in new.nodes.iter().enumerate() {
                if node.level == 0 && old.nodes.get(index).and_then(|n| n.picture) != node.picture {
                    push(SmartArtChange::Picture { index: index as u32, media: node.picture }, ops);
                }
            }
        }
    }
    Ok(())
}

fn shape_ops(before: &Presentation, after: &Presentation, common: &[u32], covered: &BTreeMap<u32, Cover>, ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let Some(old) = before.slides.iter().find(|slide| slide.id.0 == *slide_id) else { continue };
        let Some(new) = after.slides.iter().find(|slide| slide.id.0 == *slide_id) else { continue };
        let cover = covered.get(slide_id);
        let new_ids: Vec<u32> = new.shapes.iter().map(|shape| shape.id.0).collect();
        for shape in &old.shapes {
            if cover.is_some_and(|cover| cover.removed.contains(&shape.id.0)) {
                continue;
            }
            if !new_ids.contains(&shape.id.0) {
                ops.push(Op::ShapeDelete { shape: ShapeKey::new(slide_id_from(*slide_id), shape.id) });
            }
        }
        let old_ids: Vec<u32> = old.shapes.iter().map(|shape| shape.id.0).collect();
        for shape in &new.shapes {
            if old_ids.contains(&shape.id.0) || cover.is_some_and(|cover| cover.added.contains(&shape.id.0)) {
                continue;
            }
            ops.push(insert_op(*slide_id, shape, after)?);
        }
    }
    Ok(())
}

fn slide_id_from(id: u32) -> deckcraft_model::SlideId {
    deckcraft_model::SlideId(id)
}

/// A shape the edit added, as the step that recreates it: a picture becomes `PictureInsert` with
/// its media id (the bytes stay in the room's store), a preset shape becomes `ShapeInsert` with
/// its bounds and text. Anything else — a group, a custom outline — cannot be described and fails.
fn insert_op(slide: u32, shape: &deckcraft_model::Shape, after: &Presentation) -> Result<Op, String> {
    let Some(xfrm) = shape.xfrm else {
        return Err(format!("the inserted shape {} inherits its box from a layout", shape.id.0));
    };
    let bounds = xfrm.bounds();
    let rect = [bounds.x0, bounds.y0, bounds.x1 - bounds.x0, bounds.y1 - bounds.y0];
    if let ShapeKind::Picture { fill } = &shape.kind {
        let item = after
            .media
            .iter()
            .find(|item| item.id == fill.media)
            .ok_or_else(|| format!("the inserted picture names media {} the document does not hold", fill.media.0))?;
        return Ok(Op::PictureInsert {
            slide: SlideKey(slide),
            media: fill.media,
            name: item.name.clone(),
            content_type: item.content_type.clone(),
            descr: shape.descr.clone(),
            rect,
            crop: fill.crop,
        });
    }
    let Geom::Preset { name, .. } = &shape.geom else {
        return Err(format!("the inserted shape {} has custom geometry the adapter cannot send", shape.id.0));
    };
    let text = shape.text.as_ref().map(TextBody::text).filter(|text| !text.is_empty());
    Ok(Op::ShapeInsert { slide: SlideKey(slide), preset: name.clone(), rect, text })
}

/// The payloads a captured step needs in the room's media store before its change set travels:
/// for every `PictureInsert` whose media the before document did not already hold with bytes, the
/// after document's payload by that id. The media id is what the change set carries; the bytes go
/// to `PUT /rooms/<room>/media/<id>` and never into the set or its proof.
pub fn uploads_for(ops: &[Op], before: &Presentation, after: &Presentation) -> Vec<(u32, String, Vec<u8>)> {
    let mut uploads: Vec<(u32, String, Vec<u8>)> = Vec::new();
    for op in ops {
        let Op::PictureInsert { media, .. } = op else { continue };
        let id = media.0;
        if uploads.iter().any(|(known, ..)| *known == id) {
            continue;
        }
        if before.media.iter().any(|item| item.id.0 == id && !item.data.is_empty()) {
            continue;
        }
        if let Some(item) = after.media.iter().find(|item| item.id.0 == id && !item.data.is_empty()) {
            uploads.push((id, item.content_type.clone(), item.data.as_ref().clone()));
        }
    }
    uploads
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
}

/// Table edits: structural steps under the `shape:` lock and exact property steps.
fn table_ops(
    edit: &LocalEdit,
    before: &Presentation,
    after: &Presentation,
    common: &[u32],
    ops: &mut Vec<Op>,
) -> Result<BTreeSet<(u32, u32)>, String> {
    let mut replaced = BTreeSet::new();
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            let (ShapeKind::Table(old_table), ShapeKind::Table(new_table)) = (&old_shape.kind, &new_shape.kind) else { continue };
            if old_table == new_table {
                continue;
            }
            let shape = ShapeKey::new(slide_id_from(*slide_id), old_shape.id);
            if let Some(change) = draw_erase_change(edit, old_shape)? {
                ops.push(Op::TableStructure { shape, change });
                replaced.insert((*slide_id, old_shape.id.0));
                continue;
            }
            if let Some(change) = table_structure_change(edit, old_table, new_table)? {
                ops.push(Op::TableStructure { shape, change });
                replaced.insert((*slide_id, old_shape.id.0));
                continue;
            }
            table_property_ops(old_table, new_table, shape, ops)?;
        }
    }
    Ok(replaced)
}

fn point_pair(value: Option<&serde_json::Value>) -> Option<[f64; 2]> {
    let [x, y] = value?.as_array()?.as_slice() else { return None };
    let (x, y) = (x.as_f64()?, y.as_f64()?);
    (x.is_finite() && y.is_finite()).then_some([x, y])
}

/// Pencil/eraser geometry comes from the command's own points (a model diff cannot recover it
/// uniquely); the wire carries it table-local, so both replicas apply the same gesture.
fn draw_erase_change(edit: &LocalEdit, old_shape: &deckcraft_model::Shape) -> Result<Option<TableStructure>, String> {
    match edit.command.as_str() {
        "table.drawLine" => {
            let from = point_pair(edit.params.get("from")).ok_or_else(|| "table.drawLine has no finite `from`".to_string())?;
            let to = point_pair(edit.params.get("to")).ok_or_else(|| "table.drawLine has no finite `to`".to_string())?;
            let xfrm = old_shape.xfrm.ok_or_else(|| "the drawn table has no box".to_string())?;
            Ok(Some(TableStructure::DrawLine { from: [from[0] - xfrm.x, from[1] - xfrm.y], to: [to[0] - xfrm.x, to[1] - xfrm.y] }))
        }
        "table.eraseLine" => {
            let at = point_pair(edit.params.get("at")).ok_or_else(|| "table.eraseLine has no finite `at`".to_string())?;
            let tol = edit.params.get("tol").and_then(serde_json::Value::as_f64).filter(|value| value.is_finite()).unwrap_or(6.0).clamp(0.5, 50.0);
            let xfrm = old_shape.xfrm.ok_or_else(|| "the erased table has no box".to_string())?;
            Ok(Some(TableStructure::EraseLine { at: [at[0] - xfrm.x, at[1] - xfrm.y], tol }))
        }
        _ => Ok(None),
    }
}

/// Two cells equal outside merge metadata (spans/flags may change around an insert/delete).
fn same_cell(a: &Cell, b: &Cell) -> bool {
    if a.is_covered() || b.is_covered() || a.grid_span > 1 || a.row_span > 1 || b.grid_span > 1 || b.row_span > 1 {
        return true;
    }
    a == b
}

fn same_row(a: &Row, b: &Row) -> bool {
    approx(a.height, b.height) && a.cells.len() == b.cells.len() && a.cells.iter().zip(&b.cells).all(|(x, y)| same_cell(x, y))
}

fn same_col_by(table_a: &Table, col_a: usize, table_b: &Table, col_b: usize, same: impl Fn(&Cell, &Cell) -> bool) -> bool {
    table_a.n_rows() == table_b.n_rows()
        && (0..table_a.n_rows()).all(|row| match (table_a.cell(row, col_a), table_b.cell(row, col_b)) {
            (Some(a), Some(b)) => same(a, b),
            _ => false,
        })
}

fn same_col(table_a: &Table, col_a: usize, table_b: &Table, col_b: usize) -> bool {
    same_col_by(table_a, col_a, table_b, col_b, same_cell)
}

fn same_cell_format(a: &Cell, b: &Cell) -> bool {
    a.fill == b.fill
        && a.borders == b.borders
        && a.diag_down == b.diag_down
        && a.diag_up == b.diag_up
        && a.margins == b.margins
        && a.anchor == b.anchor
        && a.vertical == b.vertical
        && a.anchor_ctr == b.anchor_ctr
        && a.horz_overflow == b.horz_overflow
}

fn same_col_format(table_a: &Table, col_a: usize, table_b: &Table, col_b: usize) -> bool {
    same_col_by(table_a, col_a, table_b, col_b, same_cell_format)
}

fn param_index(edit: &LocalEdit, key: &str) -> Option<usize> {
    edit.params.get(key).and_then(serde_json::Value::as_u64).and_then(|value| usize::try_from(value).ok())
}

fn row_hint(edit: &LocalEdit) -> Option<usize> {
    let row = param_index(edit, "row");
    match edit.command.as_str() {
        "table.insertRowAbove" | "table.deleteRow" => row,
        "table.insertRowBelow" => row.map(|row| row + 1),
        _ => None,
    }
}

fn column_delete_hint(edit: &LocalEdit) -> Option<usize> {
    (edit.command == "table.deleteColumn").then(|| param_index(edit, "col")).flatten()
}

fn column_side_hint(edit: &LocalEdit, at: usize) -> Option<bool> {
    let col = param_index(edit, "col");
    match edit.command.as_str() {
        "table.insertColumnLeft" => (col == Some(at)).then_some(true),
        "table.insertColumnRight" => (col.map(|col| col + 1) == Some(at)).then_some(false),
        _ => None,
    }
}

fn inserted_row_index(edit: &LocalEdit, old: &Table, new: &Table) -> Result<usize, String> {
    let mut candidates = Vec::new();
    for at in 0..=old.n_rows() {
        let matches = old.rows.iter().enumerate().all(|(index, row)| {
            let target = if index >= at { index + 1 } else { index };
            new.rows.get(target).is_some_and(|new_row| same_row(row, new_row))
        });
        if matches {
            candidates.push(at);
        }
    }
    if candidates.is_empty() {
        return Err("the inserted row could not be located in the table diff".into());
    }
    if let Some(hint) = row_hint(edit).filter(|hint| candidates.contains(hint)) {
        return Ok(hint);
    }
    Ok(candidates[0])
}

fn deleted_row_index(edit: &LocalEdit, old: &Table, new: &Table) -> Result<usize, String> {
    let mut candidates = Vec::new();
    for at in 0..old.n_rows() {
        let kept: Vec<&Row> = old.rows.iter().enumerate().filter(|(index, _)| *index != at).map(|(_, row)| row).collect();
        let matches = kept.len() == new.n_rows() && kept.iter().zip(&new.rows).all(|(row, new_row)| same_row(row, new_row));
        if matches {
            candidates.push(at);
        }
    }
    if candidates.is_empty() {
        return Err("the deleted row could not be located in the table diff".into());
    }
    if let Some(hint) = row_hint(edit).filter(|hint| candidates.contains(hint)) {
        return Ok(hint);
    }
    Ok(candidates[0])
}

fn inserted_column(edit: &LocalEdit, old: &Table, new: &Table) -> Result<(usize, bool, bool), String> {
    let old_total: f64 = old.cols.iter().sum();
    let new_total: f64 = new.cols.iter().sum();
    let keep_width = old_total > 1e-9 && approx(new_total, old_total);
    let mut candidates = Vec::new();
    for at in 0..=old.n_cols() {
        // The inserted column can scale every existing column (keepWidth) or leave them at their
        // widths; the first mapped old column fixes the scale for the rest.
        let scale = match (old.cols.first(), new.cols.get(usize::from(at == 0))) {
            (Some(old_width), Some(new_width)) if *old_width > 1e-9 => new_width / old_width,
            _ => 1.0,
        };
        let widths = old.cols.iter().enumerate().all(|(index, width)| {
            let target = if index >= at { index + 1 } else { index };
            new.cols.get(target).is_some_and(|candidate| if *width > 1e-9 { approx(*candidate, *width * scale) } else { candidate.abs() <= 1e-9 })
        });
        let cells = (0..old.n_cols()).all(|index| {
            let target = if index >= at { index + 1 } else { index };
            same_col(old, index, new, target)
        });
        if widths && cells {
            candidates.push(at);
        }
    }
    if candidates.is_empty() {
        return Err("the inserted column could not be located in the table diff".into());
    }
    let hint = param_index(edit, "col").and_then(|col| match edit.command.as_str() {
        "table.insertColumnLeft" => Some(col),
        "table.insertColumnRight" => Some(col + 1),
        _ => None,
    });
    let at = hint.filter(|hint| candidates.contains(hint)).unwrap_or(candidates[0]);
    let from_right = column_side_hint(edit, at).unwrap_or_else(|| {
        let right = at + 1 < new.n_cols() && approx(new.cols[at], new.cols[at + 1]) && same_col_format(new, at, new, at + 1);
        let left = at > 0 && approx(new.cols[at], new.cols[at - 1]) && same_col_format(new, at, new, at - 1);
        match (right, left) {
            (true, false) => true,
            (false, true) => false,
            _ => at + 1 < new.n_cols(),
        }
    });
    Ok((at, from_right, keep_width))
}

fn deleted_column(edit: &LocalEdit, old: &Table, new: &Table) -> Result<usize, String> {
    let mut candidates = Vec::new();
    for at in 0..old.n_cols() {
        let widths =
            old.cols.iter().enumerate().filter(|(index, _)| *index != at).zip(&new.cols).all(|((_, width), new_width)| approx(*width, *new_width));
        let cells = (0..old.n_cols() - 1).all(|target| {
            let source = if target >= at { target + 1 } else { target };
            same_col(old, source, new, target)
        });
        if widths && cells && new.n_cols() + 1 == old.n_cols() {
            candidates.push(at);
        }
    }
    if candidates.is_empty() {
        return Err("the deleted column could not be located in the table diff".into());
    }
    if let Some(hint) = column_delete_hint(edit).filter(|hint| candidates.contains(hint)) {
        return Ok(hint);
    }
    Ok(candidates[0])
}

fn merge_areas(table: &Table) -> Vec<(usize, usize, usize, usize)> {
    let (rows, cols) = (table.n_rows(), table.n_cols());
    let mut area = rows.saturating_mul(cols);
    let mut out = Vec::new();
    for (r, line) in table.rows.iter().enumerate() {
        for (c, cell) in line.cells.iter().enumerate().take(cols) {
            let rs = (cell.row_span.max(1) as usize).min(rows - r);
            let gs = (cell.grid_span.max(1) as usize).min(cols - c);
            if !cell.is_covered()
                && (rs > 1 || gs > 1)
                && let Some(left) = area.checked_sub(rs.saturating_mul(gs))
            {
                area = left;
                out.push((r, c, rs, gs));
            }
        }
    }
    out
}

fn table_structure_change(edit: &LocalEdit, old: &Table, new: &Table) -> Result<Option<TableStructure>, String> {
    let (old_rows, new_rows) = (old.n_rows(), new.n_rows());
    let (old_cols, new_cols) = (old.n_cols(), new.n_cols());
    if new_rows == old_rows + 1 {
        return Ok(Some(TableStructure::InsertRow { at: inserted_row_index(edit, old, new)? as u32 }));
    }
    if old_rows == new_rows + 1 {
        return Ok(Some(TableStructure::DeleteRow { at: deleted_row_index(edit, old, new)? as u32 }));
    }
    if new_rows != old_rows {
        return Err("the table row count changed by more than one row".into());
    }
    if new_cols == old_cols + 1 {
        let (at, from_right, keep_width) = inserted_column(edit, old, new)?;
        return Ok(Some(TableStructure::InsertColumn { at: at as u32, from_right, keep_width }));
    }
    if old_cols == new_cols + 1 {
        return Ok(Some(TableStructure::DeleteColumn { at: deleted_column(edit, old, new)? as u32 }));
    }
    if new_cols != old_cols {
        return Err("the table column count changed by more than one column".into());
    }
    let old_merges = merge_areas(old);
    let new_merges = merge_areas(new);
    if old_merges != new_merges {
        let added: Vec<_> = new_merges.iter().copied().filter(|area| !old_merges.contains(area)).collect();
        let removed: Vec<_> = old_merges.iter().copied().filter(|area| !new_merges.contains(area)).collect();
        if added.len() == 1 {
            let (r, c, rs, gs) = added[0];
            return Ok(Some(TableStructure::Merge {
                from: CellKey::new(r as u32, c as u32),
                to: CellKey::new((r + rs - 1) as u32, (c + gs - 1) as u32),
            }));
        }
        if added.is_empty() && removed.len() == 1 {
            let (r, c, ..) = removed[0];
            return Ok(Some(TableStructure::Split { cell: CellKey::new(r as u32, c as u32) }));
        }
        return Err("the merge or split change is not one structural table step".into());
    }
    Ok(None)
}

fn distributed(old: &[f64], new: &[f64]) -> bool {
    if old.len() != new.len() || new.is_empty() || !new.iter().all(|value| approx(*value, new[0])) {
        return false;
    }
    let old_total: f64 = old.iter().sum();
    let new_total: f64 = new.iter().sum();
    approx(old_total, new_total)
}

fn table_property_ops(old: &Table, new: &Table, shape: ShapeKey, ops: &mut Vec<Op>) -> Result<(), String> {
    if old.style != new.style {
        ops.push(Op::TableProperty { shape, change: TableProperty::Style { style: new.style.clone() } });
    }
    let old_options = TableOptionsValue::from(old);
    let new_options = TableOptionsValue::from(new);
    if old_options != new_options {
        ops.push(Op::TableProperty { shape, change: TableProperty::Options { options: new_options } });
    }
    if old.cols != new.cols {
        if distributed(&old.cols, &new.cols) {
            ops.push(Op::TableProperty { shape, change: TableProperty::DistributeColumns });
        } else {
            for (index, (before, after)) in old.cols.iter().zip(&new.cols).enumerate() {
                if before != after {
                    ops.push(Op::TableProperty { shape, change: TableProperty::ColumnWidth { col: index as u32, width: *after } });
                }
            }
        }
    }
    let old_heights: Vec<f64> = old.rows.iter().map(|row| row.height).collect();
    let new_heights: Vec<f64> = new.rows.iter().map(|row| row.height).collect();
    if old_heights != new_heights {
        if distributed(&old_heights, &new_heights) {
            ops.push(Op::TableProperty { shape, change: TableProperty::DistributeRows });
        } else {
            for (index, (before, after)) in old_heights.iter().zip(&new_heights).enumerate() {
                if before != after {
                    ops.push(Op::TableProperty { shape, change: TableProperty::RowHeight { row: index as u32, height: *after } });
                }
            }
        }
    }
    let mut fills = Vec::new();
    let mut borders = Vec::new();
    let mut margins = Vec::new();
    let mut aligns = Vec::new();
    for (r, old_line) in old.rows.iter().enumerate() {
        for (c, old_cell) in old_line.cells.iter().enumerate() {
            let Some(new_cell) = new.cell(r, c) else { continue };
            let cell = CellKey::new(r as u32, c as u32);
            if old_cell.fill != new_cell.fill {
                fills.push(CellFillValue { cell, fill: new_cell.fill.clone() });
            }
            if old_cell.borders != new_cell.borders || old_cell.diag_down != new_cell.diag_down || old_cell.diag_up != new_cell.diag_up {
                borders.push(CellBordersValue {
                    cell,
                    borders: new_cell.borders.clone(),
                    diag_down: new_cell.diag_down.clone(),
                    diag_up: new_cell.diag_up.clone(),
                });
            }
            if old_cell.margins != new_cell.margins {
                margins.push(CellMarginsValue { cell, margins: new_cell.margins });
            }
            let anchor = (old_cell.anchor != new_cell.anchor).then(|| change(new_cell.anchor));
            let old_align: Vec<Option<Align>> = old_cell.text.paragraphs.iter().map(|p| p.props.align).collect();
            let new_align: Vec<Option<Align>> = new_cell.text.paragraphs.iter().map(|p| p.props.align).collect();
            let align = if old_align != new_align {
                if new_align.is_empty() || !new_align.iter().all(|value| *value == new_align[0]) {
                    return Err("the cell's paragraphs do not share one final alignment".into());
                }
                Some(change(new_align[0]))
            } else {
                None
            };
            if anchor.is_some() || align.is_some() {
                aligns.push(CellAlignValue { cell, anchor, align });
            }
        }
    }
    let mut push = |change: TableProperty| ops.push(Op::TableProperty { shape, change });
    if !fills.is_empty() {
        push(TableProperty::CellFill { cells: fills });
    }
    if !borders.is_empty() {
        push(TableProperty::Borders { cells: borders });
    }
    if !margins.is_empty() {
        push(TableProperty::CellMargins { cells: margins });
    }
    if !aligns.is_empty() {
        push(TableProperty::CellAlign { cells: aligns });
    }
    Ok(())
}

fn change<T>(value: Option<T>) -> EffectChange<T> {
    match value {
        Some(value) => EffectChange::Set(value),
        None => EffectChange::Clear,
    }
}

/// The data fields of a chart's series, in order: names and values only. Series formatting stays
/// with the chart (and is preserved by position when a data step is applied), so it is never part
/// of a change set.
fn chart_series_data(chart: &deckcraft_model::Chart) -> Vec<ChartSeriesData> {
    chart.series.iter().map(|series| ChartSeriesData { name: series.name.clone(), values: series.values.clone() }).collect()
}

fn chart_series_data_labels(chart: &deckcraft_model::Chart) -> Vec<Option<bool>> {
    chart.series.iter().map(|series| series.data_labels).collect()
}

/// Chart type, data and options edits as exact whole-value steps. A type change is one structural
/// `ChartType` step on the chart's scope: the engine's exact setter deterministically resets the
/// options the new type cannot carry, applies the vary-colours/gridlines rule and clears `raw`, so
/// the data/options diff below is taken from what the type step leaves behind instead of
/// re-sending the derived resets. A data step carries categories, outer levels and each series'
/// name/values (formatting stays indexed by position); an options step carries the exposed option
/// fields and, when the command touched them, the final per-series data labels and legend entries
/// its side effects cleared. All clear `raw` like the ordinary commands. The kept package parts
/// are addressed by media id in the document, never in an op; a chart change outside these fields
/// (a fill or outline edit, a resized chart's internals) emits nothing and the proof refuses it.
fn chart_ops(edit: &LocalEdit, before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            let (ShapeKind::Chart(old_chart), ShapeKind::Chart(new_chart)) = (&old_shape.kind, &new_shape.kind) else { continue };
            let old_chart = old_chart.as_ref();
            let new_chart = new_chart.as_ref();
            if old_chart == new_chart {
                continue;
            }
            let shape = ShapeKey::new(slide_id_from(*slide_id), old_shape.id);

            // A type change is its own structural step. It resets incompatible options and clears
            // `raw`; the remaining diff starts from that derived chart, so the resets are never
            // echoed as a second options step.
            let base = if old_chart.kind != new_chart.kind {
                ops.push(Op::ChartType { shape, kind: new_chart.kind });
                let mut base = old_chart.clone();
                base.set_type(new_chart.kind);
                base
            } else {
                old_chart.clone()
            };
            if base == *new_chart {
                continue;
            }

            let old_data = chart_series_data(&base);
            let new_data = chart_series_data(new_chart);
            let data_changed = base.categories != new_chart.categories || base.category_levels != new_chart.category_levels || old_data != new_data;
            if data_changed || (edit.command == "chart.data" && base.raw != new_chart.raw) {
                ops.push(Op::ChartData {
                    shape,
                    data: ChartDataValue { categories: new_chart.categories.clone(), levels: new_chart.category_levels.clone(), series: new_data },
                });
            }

            let old_labels = chart_series_data_labels(&base);
            let new_labels = chart_series_data_labels(new_chart);
            // A data step that changes the series count changes the vector length too; that is
            // data, not the per-series label side effect of `chart.options`.
            let labels_changed = base.series.len() == new_chart.series.len() && old_labels != new_labels;
            let legend_changed = base.legend_entries != new_chart.legend_entries;
            let options_changed = base.title != new_chart.title
                || base.legend != new_chart.legend
                || base.data_labels != new_chart.data_labels
                || base.gridlines != new_chart.gridlines
                || base.palette != new_chart.palette
                || base.bin_count != new_chart.bin_count
                || base.bin_size != new_chart.bin_size
                || base.subtotals != new_chart.subtotals
                || base.inclusive_quartiles != new_chart.inclusive_quartiles
                || base.up_down_bars != new_chart.up_down_bars
                || base.text_color != new_chart.text_color
                || labels_changed
                || legend_changed;
            if options_changed || (edit.command == "chart.options" && base.raw != new_chart.raw) {
                ops.push(Op::ChartOptions {
                    shape,
                    options: ChartOptionsValue {
                        title: new_chart.title.clone(),
                        legend: new_chart.legend.clone(),
                        data_labels: new_chart.data_labels,
                        gridlines: new_chart.gridlines,
                        palette: new_chart.palette.clone(),
                        bin_count: new_chart.bin_count,
                        bin_size: new_chart.bin_size,
                        subtotals: new_chart.subtotals.clone(),
                        inclusive_quartiles: new_chart.inclusive_quartiles,
                        up_down_bars: new_chart.up_down_bars,
                        text_color: new_chart.text_color.clone(),
                        series_data_labels: labels_changed.then_some(new_labels),
                        legend_entries: legend_changed.then(|| new_chart.legend_entries.clone()),
                    },
                });
            }
        }
    }
}

/// A move or a resize of a top-level shape, as its final box in points. Rotation and flips are not
/// part of the box and are [`transform_ops`]' own step, so a command that changed only those leaves
/// the boxes equal and is described there.
fn geometry_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            let (Some(old_box), Some(new_box)) = (old_shape.xfrm, new_shape.xfrm) else { continue };
            // The raw box, not the rotated bounding box: `shape.setBounds` writes these four
            // numbers, and a rotation step is what changes the bounding box of an unchanged box.
            let old_box = [old_box.x, old_box.y, old_box.w, old_box.h];
            let new_box = [new_box.x, new_box.y, new_box.w, new_box.h];
            if old_box != new_box {
                // The table's derived box change travels with the table op, not as a move.
                let table_derived = match (&old_shape.kind, &new_shape.kind) {
                    (ShapeKind::Table(old_table), ShapeKind::Table(new_table)) if old_table != new_table => {
                        old_box[0] == new_box[0]
                            && old_box[1] == new_box[1]
                            && approx(new_box[2], new_table.width())
                            && approx(new_box[3], new_table.height())
                    }
                    _ => false,
                };
                if !table_derived {
                    ops.push(Op::ShapeGeometry { shape: ShapeKey::new(slide_id_from(*slide_id), old_shape.id), rect: new_box });
                }
            }
        }
    }
    Ok(())
}

/// A rotation or a flip of a top-level shape, as the final angle and both bits. A shape that
/// inherits its box has no rotation of its own, so a change there is left to the proof.
fn transform_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            let (Some(old_box), Some(new_box)) = (old_shape.xfrm, new_shape.xfrm) else { continue };
            if old_box.rot != new_box.rot || old_box.flip_h != new_box.flip_h || old_box.flip_v != new_box.flip_v {
                ops.push(Op::ShapeRotation {
                    shape: ShapeKey::new(slide_id_from(*slide_id), old_shape.id),
                    rot: new_box.rot,
                    flip_h: new_box.flip_h,
                    flip_v: new_box.flip_v,
                });
            }
        }
    }
    Ok(())
}

/// A fill of a top-level shape (a text box included), an explicit no-fill or a cleared fill. A
/// solid colour, a gradient and a pattern carry their model value; a picture fill has no step (its
/// media is local to one document) and fails the translation, so the edit is refused and the
/// room's document is restored instead of a fill silently dropped.
fn fill_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            if old_shape.fill == new_shape.fill {
                continue;
            }
            let fill = fill_value(&new_shape.fill)?;
            ops.push(Op::ShapeFill { shape: ShapeKey::new(slide_id_from(*slide_id), old_shape.id), fill });
        }
    }
    Ok(())
}

/// The final `Option<Fill>` as the adapter's fill value: an explicit solid colour, a gradient or a
/// pattern, an explicit no-fill (`a:noFill`) or a cleared (inherited) fill. Anything else is not
/// expressible.
fn fill_value(fill: &Option<Fill>) -> Result<FillValue, String> {
    match fill {
        None => Ok(FillValue::Clear),
        Some(Fill::None) => Ok(FillValue::None),
        Some(Fill::Solid { color }) => Ok(FillValue::Solid { color: color_string(color)? }),
        Some(Fill::Gradient(gradient)) => Ok(FillValue::Gradient(gradient.clone())),
        Some(Fill::Pattern(pattern)) => Ok(FillValue::Pattern(pattern.clone())),
        _ => Err("the shape fill is not a solid colour, a gradient or a pattern the adapter can send".into()),
    }
}

/// A change to a top-level shape's outline, as the final model `Line` (or none when it was
/// cleared). A custom dash, a non-solid outline fill or an arrowhead size the engine's command
/// cannot name is left to the proof, which refuses the edit instead of dropping the field.
fn outline_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            if old_shape.line == new_shape.line {
                continue;
            }
            let outline = new_shape.line.clone().map(Box::new);
            ops.push(Op::ShapeOutline { shape: ShapeKey::new(slide_id_from(*slide_id), old_shape.id), outline });
        }
    }
    Ok(())
}

/// A change to a top-level shape's effects, field by field. A field the adapter does not carry —
/// reflection, a fill overlay, a 3-D camera or material outside the bevel — is not emitted, so the
/// proof sees the difference and refuses the edit rather than sharing half of it.
fn effects_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        for old_shape in &old.shapes {
            let Some(new_shape) = new.shapes.iter().find(|shape| shape.id.0 == old_shape.id.0) else { continue };
            if old_shape.effects == new_shape.effects {
                continue;
            }
            let effects = effects_value(old_shape.effects.as_ref(), new_shape.effects.as_ref());
            if !effects.is_empty() {
                ops.push(Op::ShapeEffects { shape: ShapeKey::new(slide_id_from(*slide_id), old_shape.id), effects });
            }
        }
    }
    Ok(())
}

/// The changed fields of one shape's effects. A whole-set clear (the target is `None`) becomes
/// `reset`; otherwise each carried field holds its final value, `Clear` when it was removed. A
/// target that somehow holds two shadows at once is left out, and the proof refuses the step.
fn effects_value(old: Option<&Effects>, new: Option<&Effects>) -> EffectsValue {
    let mut effects = EffectsValue::default();
    if old.is_some() && new.is_none() {
        effects.reset = true;
        return effects;
    }
    let old_shadow = old.and_then(single_shadow);
    let new_shadow = new.and_then(single_shadow);
    let new_has_two = new.is_some_and(|e| e.outer_shadow.is_some() && e.inner_shadow.is_some());
    if !new_has_two && old_shadow != new_shadow {
        effects.shadow = Some(match new_shadow {
            Some(shadow) => EffectChange::Set(shadow.clone()),
            None => EffectChange::Clear,
        });
    }
    let old_glow = old.and_then(|e| e.glow.as_ref());
    let new_glow = new.and_then(|e| e.glow.as_ref());
    if old_glow != new_glow {
        effects.glow = Some(match new_glow {
            Some(glow) => EffectChange::Set(glow.clone()),
            None => EffectChange::Clear,
        });
    }
    let old_edge = old.and_then(|e| e.soft_edge);
    let new_edge = new.and_then(|e| e.soft_edge);
    if old_edge != new_edge {
        effects.soft_edge = Some(match new_edge {
            Some(edge) => EffectChange::Set(edge),
            None => EffectChange::Clear,
        });
    }
    let old_bevel = old.and_then(|e| e.bevel.as_ref());
    let new_bevel = new.and_then(|e| e.bevel.as_ref());
    if old_bevel != new_bevel {
        effects.bevel = Some(match new_bevel {
            Some(bevel) => EffectChange::Set(bevel.clone()),
            None => EffectChange::Clear,
        });
    }
    effects
}

/// The one shadow an effects set holds: the outer or the inner, never both (the engine keeps them
/// exclusive). Two shadows are not one value the command can write, so they map to `None` and the
/// proof refuses the step.
fn single_shadow(effects: &Effects) -> Option<&Shadow> {
    match (&effects.outer_shadow, &effects.inner_shadow) {
        (Some(shadow), None) | (None, Some(shadow)) => Some(shadow),
        _ => None,
    }
}

/// The text bodies of top-level shapes and table cells, by address, as plain text with `\n`
/// between paragraphs — the coordinates the adapter's offsets use.
fn bodies(document: &Presentation) -> BTreeMap<Body, String> {
    let mut map = BTreeMap::new();
    for slide in &document.slides {
        for shape in &slide.shapes {
            let key = (slide.id.0, shape.id.0, None);
            match (&shape.kind, &shape.text) {
                (ShapeKind::Shape | ShapeKind::Connector { .. }, Some(body)) => {
                    map.insert(key, body.text());
                }
                (ShapeKind::Table(table), _) => {
                    for (row, line) in table.rows.iter().enumerate() {
                        for (col, cell) in line.cells.iter().enumerate() {
                            map.insert((slide.id.0, shape.id.0, Some((row as u32, col as u32))), cell.text.text());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    map
}

fn text_ops(before: &Presentation, after: &Presentation, common: &[u32], replaced: &BTreeSet<(u32, u32)>, ops: &mut Vec<Op>) -> Result<(), String> {
    let old = bodies(before);
    let new = bodies(after);
    // Only a body that existed before and after is an offset edit; a body the edit created came
    // with its shape insertion (or it is a materialised placeholder, which the proof refuses).
    for (key, old_text) in &old {
        let Some(new_text) = new.get(key) else { continue };
        if !common.contains(&key.0) || old_text == new_text {
            continue;
        }
        if key.2.is_some() && replaced.contains(&(key.0, key.1)) {
            continue;
        }
        let shape = ShapeKey::new(slide_id_from(key.0), deckcraft_model::ShapeId(key.1));
        let cell = key.2.map(|(row, col)| CellKey::new(row, col));
        ops.extend(body_ops(shape, cell, old_text, new_text));
    }
    Ok(())
}

/// One body's change as insert, delete or whole-body replace: the smallest description of the edit
/// between the two strings. Runs and paragraph properties are not compared; a formatting-only edit
/// produces no operation and the proof refuses it.
fn body_ops(shape: ShapeKey, cell: Option<CellKey>, old: &str, new: &str) -> Vec<Op> {
    let old: Vec<char> = old.chars().collect();
    let new: Vec<char> = new.chars().collect();
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix && suffix < new.len() - prefix && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix] {
        suffix += 1;
    }
    let removed = old.len() - prefix - suffix;
    let added = new.len() - prefix - suffix;
    let at = u32::try_from(prefix).unwrap_or(u32::MAX);
    match (removed, added) {
        (0, 0) => Vec::new(),
        (0, _) => {
            let text: String = new[prefix..new.len() - suffix].iter().collect();
            vec![match cell {
                Some(cell) => Op::CellInsert { shape, cell, at, text },
                None => Op::TextInsert { shape, at, text },
            }]
        }
        (_, 0) => {
            let to = u32::try_from(prefix + removed).unwrap_or(u32::MAX);
            vec![match cell {
                Some(cell) => Op::CellDelete { shape, cell, from: at, to },
                None => Op::TextDelete { shape, from: at, to },
            }]
        }
        (_, _) => {
            let text: String = new.iter().collect();
            vec![match cell {
                Some(cell) => Op::CellSet { shape, cell, text },
                None => Op::TextSet { shape, text },
            }]
        }
    }
}

/// The `RunFormat`-expressible subset of a run's properties, the tuple a formatting step can name:
/// the same nine properties the adapter's `RunFormat` carries. The full `RunProps` has far more
/// (spacing, baseline, links, outlines…); a change to one of those is not expressible and fails the
/// proof, so it is never silently dropped.
#[derive(Clone, PartialEq)]
struct Express {
    font: Option<String>,
    size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<String>,
    strike: Option<Strike>,
    /// The run's solid fill colour, or the whole fill when it is not a plain solid (`None`,
    /// gradient, picture…), so a change to any of those is detected as an inexpressible one.
    fill: Option<Fill>,
    highlight: Option<ColorRef>,
    caps: Option<Caps>,
}

fn express(props: &RunProps) -> Express {
    Express {
        font: props.font.clone(),
        size: props.size,
        bold: props.bold,
        italic: props.italic,
        underline: props.underline.clone(),
        strike: props.strike,
        fill: props.fill.clone(),
        highlight: props.highlight.clone(),
        caps: props.caps,
    }
}

/// A paragraph as one express entry per visible character plus a final entry for the paragraph end
/// mark (`end_props`), which a step that reaches the paragraph end formats too. The entry count is
/// the paragraph's `char_len` plus one, matching how the adapter maps a whole-body offset back to
/// `(paragraph, char)`.
fn express_line(paragraph: &Paragraph) -> Vec<Express> {
    let mut line = Vec::with_capacity(paragraph.char_len() + 1);
    for run in &paragraph.runs {
        let e = express(&run.props);
        for _ in 0..run.char_len() {
            line.push(e.clone());
        }
    }
    line.push(express(&paragraph.end_props));
    line
}

/// A body's shape text or table cell text, by address, or `None` when the address holds no body.
fn body_at<'a>(document: &'a Presentation, key: &Body) -> Option<&'a TextBody> {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.0)?;
    let shape = slide.shapes.iter().find(|shape| shape.id.0 == key.1)?;
    match (&shape.kind, &shape.text) {
        (ShapeKind::Table(table), _) => {
            let (row, col) = key.2?;
            Some(&table.rows.get(row as usize)?.cells.get(col as usize)?.text)
        }
        (ShapeKind::Shape | ShapeKind::Connector { .. }, Some(body)) if key.2.is_none() => Some(body),
        _ => None,
    }
}

/// Turn run-formatting differences between `before` and `after` into `TextFormat`/`CellFormat` ops.
/// A body whose text changed is left to [`text_ops`] (two runs of the same body's formatting are a
/// different step, and the proof refuses the combination). Within a body of equal text every
/// paragraph is compared one character and its end mark at a time: a maximal span whose final
/// formatting is uniform becomes one step naming exactly the properties that changed over it, with
/// the final value, never a relative one. A span that includes the end mark ends at the paragraph
/// offset, so the replica's engine formats the end mark through `ed::format` the same way.
fn format_ops(before: &Presentation, after: &Presentation, common: &[u32], replaced: &BTreeSet<(u32, u32)>, ops: &mut Vec<Op>) -> Result<(), String> {
    let old = bodies(before);
    let new = bodies(after);
    for (key, old_text) in &old {
        if !common.contains(&key.0) {
            continue;
        }
        if key.2.is_some() && replaced.contains(&(key.0, key.1)) {
            continue;
        }
        let Some(new_text) = new.get(key) else { continue };
        if old_text != new_text {
            continue;
        }
        let (Some(old_body), Some(new_body)) = (body_at(before, key), body_at(after, key)) else { continue };
        let shape = ShapeKey::new(slide_id_from(key.0), deckcraft_model::ShapeId(key.1));
        let cell = key.2.map(|(row, col)| CellKey::new(row, col));
        // The paragraph's first character, in whole-body offset space: each paragraph adds its
        // characters and one separator (`\n`).
        let mut start = 0u32;
        for (pi, old_par) in old_body.paragraphs.iter().enumerate() {
            let Some(new_par) = new_body.paragraphs.get(pi) else { break };
            paragraph_format_ops(start, old_par, new_par, shape, cell, ops)?;
            start = start.saturating_add(u32::try_from(old_par.char_len() + 1).unwrap_or(u32::MAX));
        }
    }
    Ok(())
}

/// A speaker-notes text change. Formatting-only notes changes are not modelled: the text is equal,
/// nothing is emitted, and the proof refuses the edit instead of keeping it local.
fn notes_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        let (old_text, new_text) = (old.notes.text(), new.notes.text());
        if old_text != new_text {
            ops.push(Op::Notes { slide: SlideKey(*slide_id), text: new_text });
        }
    }
    Ok(())
}

/// A slide's playback settings. A whole transition is one `Op::Transition` and `transition.applyAll`
/// is one presentation-scoped `Op::TransitionApply` carrying the final transition of every slide it
/// named. An `animation.*` command is captured as its per-index `AnimationEdit` (the slide lock
/// serializes index shifts); the whole-list `Op::Animations` stays the exact wire for a
/// `slide.playback` write or an unrecognised list change. The values travel as they stand, so a
/// `raw` transition or a preset-id/trigger/text-build/sound animation round-trips.
fn playback_ops(edit: &LocalEdit, before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) {
    let apply_all = edit.command == "transition.applyAll";
    if apply_all {
        let changed =
            common.iter().any(|id| slide_at(before, *id).zip(slide_at(after, *id)).is_some_and(|(old, new)| old.transition != new.transition));
        if changed {
            let slides = common
                .iter()
                .filter_map(|id| {
                    let new = slide_at(after, *id)?;
                    Some(SlideTransition { slide: SlideKey(*id), transition: new.transition.clone() })
                })
                .collect();
            ops.push(Op::TransitionApply { slides });
        }
    }
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        let key = SlideKey(*slide_id);
        if old.transition != new.transition && !apply_all {
            ops.push(Op::Transition { slide: key, transition: new.transition.clone() });
        }
        if old.animations != new.animations {
            if let Some(edits) = animation_edits(edit, &old.animations, &new.animations) {
                for change in edits {
                    ops.push(Op::AnimationEdit { slide: key, edit: change });
                }
            } else {
                ops.push(Op::Animations { slide: key, animations: new.animations.clone() });
            }
        }
    }
}

/// Per-index edits for an `animation.*` command, or `None` for a command that writes the whole
/// list (`slide.playback`). Each named command checks its own parameter against the list diff and
/// falls back to a generic list transform when a multi-shape command does not match its hint; the
/// transform still uses the structured vocabulary, so every animation command converges through it.
fn animation_edits(edit: &LocalEdit, old: &[Animation], new: &[Animation]) -> Option<Vec<AnimationEdit>> {
    let command = edit.command.as_str();
    if !command.starts_with("animation.") || matches!(command, "animation.preview" | "animation.list" | "animation.get" | "animation.painter") {
        return None;
    }
    if command == "animation.clear" && new.is_empty() {
        return Some(vec![AnimationEdit::Clear]);
    }
    if command == "animation.add" && new.len() > old.len() && &new[..old.len()] == old {
        return Some(new[old.len()..].iter().cloned().map(|animation| AnimationEdit::Add { animation }).collect());
    }
    if command == "animation.remove" {
        if let Some(index) = param_index(edit, "index")
            && index < old.len()
        {
            let mut expected = old.to_vec();
            expected.remove(index);
            if expected == new {
                return Some(vec![AnimationEdit::Remove { index: index as u32 }]);
            }
        }
        if let Some(ids) = edit.params.get("ids").and_then(serde_json::Value::as_array) {
            let shapes: Vec<u32> = ids.iter().filter_map(serde_json::Value::as_u64).filter_map(|id| u32::try_from(id).ok()).collect();
            let mut expected = old.to_vec();
            expected.retain(|animation| !shapes.contains(&animation.shape.0));
            if expected == new && expected.len() < old.len() {
                let mut edits = Vec::new();
                for (index, animation) in old.iter().enumerate().rev() {
                    if shapes.contains(&animation.shape.0) {
                        edits.push(AnimationEdit::Remove { index: index as u32 });
                    }
                }
                return Some(edits);
            }
        }
    }
    if command == "animation.move"
        && let (Some(index), Some(to)) = (param_index(edit, "index"), param_index(edit, "to"))
        && index < old.len()
    {
        let mut expected = old.to_vec();
        let animation = expected.remove(index);
        let to = to.min(expected.len());
        expected.insert(to, animation);
        if expected == new {
            return Some(vec![AnimationEdit::Move { index: index as u32, to: to as u32 }]);
        }
    }
    if old.len() == new.len() && !old.is_empty() {
        let changed: Vec<usize> = (0..old.len()).filter(|index| old[*index] != new[*index]).collect();
        if !changed.is_empty() {
            if command == "animation.timing" && changed.iter().all(|index| only_timing_changed(&old[*index], &new[*index])) {
                return Some(
                    changed.into_iter().map(|index| AnimationEdit::Timing { index: index as u32, timing: timing_value(&new[index]) }).collect(),
                );
            }
            if command == "animation.options" && changed.iter().all(|index| only_options_changed(&old[*index], &new[*index])) {
                return Some(
                    changed.into_iter().map(|index| AnimationEdit::Options { index: index as u32, options: options_value(&new[index]) }).collect(),
                );
            }
        }
    }
    Some(list_edit(old, new))
}

fn only_timing_changed(old: &Animation, new: &Animation) -> bool {
    let mut probe = old.clone();
    probe.start = new.start;
    probe.duration_ms = new.duration_ms;
    probe.delay_ms = new.delay_ms;
    probe.repeat = new.repeat;
    probe.rewind = new.rewind;
    probe.trigger = new.trigger;
    probe.smooth_start = new.smooth_start;
    probe.smooth_end = new.smooth_end;
    probe.bounce_end = new.bounce_end;
    probe == *new
}

fn only_options_changed(old: &Animation, new: &Animation) -> bool {
    let mut probe = old.clone();
    probe.option.clone_from(&new.option);
    probe.text_build = new.text_build;
    probe.path.clone_from(&new.path);
    probe == *new
}

fn timing_value(animation: &Animation) -> AnimationTimingValue {
    AnimationTimingValue {
        start: animation.start,
        duration_ms: animation.duration_ms,
        delay_ms: animation.delay_ms,
        repeat: animation.repeat,
        rewind: animation.rewind,
        trigger: animation.trigger,
        smooth_start: animation.smooth_start,
        smooth_end: animation.smooth_end,
        bounce_end: animation.bounce_end,
    }
}

fn options_value(animation: &Animation) -> AnimationOptionsValue {
    AnimationOptionsValue { option: animation.option.clone(), text_build: animation.text_build, path: animation.path.clone() }
}

/// A generic exact transform of `old` into `new`: move an element that is already present, replace
/// one in place or append, then trim the tail. Every step is a valid index edit, so a command the
/// sharper branches did not recognise still converges through the structured vocabulary.
fn list_edit(old: &[Animation], new: &[Animation]) -> Vec<AnimationEdit> {
    let mut current = old.to_vec();
    let mut edits = Vec::new();
    for (index, target) in new.iter().enumerate() {
        if current.get(index) == Some(target) {
            continue;
        }
        if let Some(offset) = current[index.min(current.len())..].iter().position(|held| held == target) {
            let from = index + offset;
            let animation = current.remove(from);
            current.insert(index, animation);
            edits.push(AnimationEdit::Move { index: from as u32, to: index as u32 });
        } else if index < current.len() {
            current[index] = target.clone();
            edits.push(AnimationEdit::Set { index: index as u32, animation: target.clone() });
        } else {
            current.push(target.clone());
            edits.push(AnimationEdit::Add { animation: target.clone() });
        }
    }
    while current.len() > new.len() {
        let index = current.len() - 1;
        current.pop();
        edits.push(AnimationEdit::Remove { index: index as u32 });
    }
    edits
}

fn paragraph_format_ops(
    start: u32,
    old_par: &Paragraph,
    new_par: &Paragraph,
    shape: ShapeKey,
    cell: Option<CellKey>,
    ops: &mut Vec<Op>,
) -> Result<(), String> {
    let old = express_line(old_par);
    let new = express_line(new_par);
    // Equal text means equal character layout, so the lines line up; a mismatch is a body the
    // caller should have routed to the text path.
    if old.len() != new.len() {
        return Err("the paragraph changed its character layout, not only its formatting".into());
    }
    // The last express entry is the end mark: a span that includes it formats the paragraph end.
    let end_mark = old.len().saturating_sub(1);
    let mut i = 0;
    while i < new.len() {
        let mut j = i + 1;
        while j < new.len() && new[j] == new[i] {
            j += 1;
        }
        if let Some(format) = run_format(&old[i..j], &new[i])? {
            let run_end = j.min(end_mark);
            let from = start.saturating_add(u32::try_from(i).unwrap_or(u32::MAX));
            let to = start.saturating_add(u32::try_from(run_end).unwrap_or(u32::MAX));
            if to > from {
                ops.push(match cell {
                    Some(cell) => Op::CellFormat { shape, cell, from, to, format },
                    None => Op::TextFormat { shape, from, to, format },
                });
            }
        }
        i = j;
    }
    Ok(())
}

/// The step that turns every character in `old` into `target`: one `RunFormat` naming each property
/// that differs (with `target`'s value) and nothing else, so formatting already shared with a
/// neighbour stays untouched. `None` when nothing changed. A changed property whose final value the
/// adapter cannot carry — a cleared value, a colour with transforms or a non-solid fill — is an
/// error, and the edit is refused rather than sent wrong.
fn run_format(old: &[Express], target: &Express) -> Result<Option<RunFormat>, String> {
    let mut f = RunFormat::default();
    let mut changed = false;
    // Each named property is assigned only when it changed somewhere in the span, with the final
    // (absolute) value so a replica that applies the step twice still reaches it. The value is
    // computed lazily: a property that did not change never asks whether its value is expressible.
    let differs = |same: fn(&Express, &Express) -> bool| old.iter().any(|o| !same(o, target));
    set(&mut f.font, &mut changed, differs(|o, t| o.font == t.font), || {
        target.font.clone().ok_or_else(|| "font was cleared, which the adapter cannot send".to_string())
    })?;
    set(&mut f.size, &mut changed, differs(|o, t| o.size == t.size), || {
        target.size.ok_or_else(|| "font size was cleared, which the adapter cannot send".to_string())
    })?;
    set(&mut f.bold, &mut changed, differs(|o, t| o.bold == t.bold), || {
        target.bold.ok_or_else(|| "bold was cleared, which the adapter cannot send".to_string())
    })?;
    set(&mut f.italic, &mut changed, differs(|o, t| o.italic == t.italic), || {
        target.italic.ok_or_else(|| "italic was cleared, which the adapter cannot send".to_string())
    })?;
    set(&mut f.underline, &mut changed, differs(|o, t| o.underline == t.underline), || {
        target.underline.clone().ok_or_else(|| "underline was cleared, which the adapter cannot send".to_string())
    })?;
    set(&mut f.strike, &mut changed, differs(|o, t| o.strike == t.strike), || {
        Ok(match target.strike.ok_or_else(|| "strike was cleared, which the adapter cannot send".to_string())? {
            Strike::None => "none".to_string(),
            Strike::Single => "sng".to_string(),
            Strike::Double => "dbl".to_string(),
        })
    })?;
    set(&mut f.color, &mut changed, differs(|o, t| o.fill == t.fill), || fill_string(target.fill.as_ref()))?;
    set(&mut f.highlight, &mut changed, differs(|o, t| o.highlight == t.highlight), || {
        Ok(match &target.highlight {
            None => "none".to_string(),
            Some(color) => color_string(color)?,
        })
    })?;
    set(&mut f.caps, &mut changed, differs(|o, t| o.caps == t.caps), || {
        Ok(match target.caps.ok_or_else(|| "caps were cleared, which the adapter cannot send".to_string())? {
            Caps::None => "none".to_string(),
            Caps::Small => "small".to_string(),
            Caps::All => "all".to_string(),
        })
    })?;
    Ok(changed.then_some(f))
}

/// Assign `value` to `slot` (and mark the step as changed) only when the property differs across
/// the span. A `value` error propagates, so an inexpressible change refuses the whole edit.
fn set<T>(slot: &mut Option<T>, changed: &mut bool, differs: bool, value: impl FnOnce() -> Result<T, String>) -> Result<(), String> {
    if differs {
        *slot = Some(value()?);
        *changed = true;
    }
    Ok(())
}

/// The adapter's text colour is a string the engine's `color_param` round-trips: an RGB hex or a
/// theme slot name. A colour with transforms or a non-RGB/system base has no such form.
fn color_string(color: &ColorRef) -> Result<String, String> {
    if !color.mods.is_empty() {
        return Err("the colour has transforms the adapter cannot send".into());
    }
    match &color.base {
        ColorBase::Rgb { rgb } => Ok(format!("#{}", rgb.hex())),
        ColorBase::Scheme { slot } => Ok(slot.xml_name().to_string()),
        _ => Err("the colour is not an RGB or theme colour the adapter can send".into()),
    }
}

/// A run's text colour is its own solid fill; any other fill (none, gradient, picture…) has no
/// `RunFormat` form, so it only passes when it did not change.
fn fill_string(fill: Option<&Fill>) -> Result<String, String> {
    match fill {
        Some(Fill::Solid { color }) => color_string(color),
        _ => Err("the text fill is not a solid colour the adapter can send".into()),
    }
}
