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

use std::collections::BTreeMap;

use crate::LocalEdit;
use deckcraft_collab_adapter::{
    Arrange, CellKey, ChangeSet, EffectChange, EffectsValue, FillValue, Op, Place, RunFormat, Session as CollabSession, ShapeKey, SlideKey, ZOrder,
};
use deckcraft_engine::{DocState, Session as Engine};
use deckcraft_model::style::Shadow;
use deckcraft_model::text::{Caps, Strike};
use deckcraft_model::{ColorBase, ColorRef, Effects, Fill, Geom, Paragraph, Presentation, RunProps, ShapeKind, TextBody};

/// A body the adapter can address: one shape's own text, or one table cell's.
type Body = (u32, u32, Option<(u32, u32)>);

/// The operations that describe `edit`, authored against `before` and reaching `after`.
pub fn ops_for(edit: &LocalEdit, before: &Presentation, after: &Presentation) -> Result<Vec<Op>, String> {
    let mut ops = Vec::new();
    slide_ops(edit, before, after, &mut ops)?;
    slide_size_op(edit, before, after, &mut ops)?;
    let common = common_slides(before, after);
    let covered = arrange_ops(before, after, &common, &mut ops);
    shape_ops(before, after, &common, &covered, &mut ops)?;
    geometry_ops(before, after, &common, &mut ops)?;
    transform_ops(before, after, &common, &mut ops)?;
    fill_ops(before, after, &common, &mut ops)?;
    outline_ops(before, after, &common, &mut ops)?;
    effects_ops(before, after, &common, &mut ops)?;
    text_ops(before, after, &common, &mut ops)?;
    format_ops(before, after, &common, &mut ops)?;
    notes_ops(before, after, &common, &mut ops)?;
    playback_ops(before, after, &common, &mut ops);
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
            ops.push(insert_op(*slide_id, shape)?);
        }
    }
    Ok(())
}

fn slide_id_from(id: u32) -> deckcraft_model::SlideId {
    deckcraft_model::SlideId(id)
}

/// A shape the edit added, as the `ShapeInsert` that recreates it: a preset, its bounds and its
/// text. Anything else — a group, a picture, a custom outline — cannot be described and fails.
fn insert_op(slide: u32, shape: &deckcraft_model::Shape) -> Result<Op, String> {
    let Geom::Preset { name, .. } = &shape.geom else {
        return Err(format!("the inserted shape {} has custom geometry the adapter cannot send", shape.id.0));
    };
    let Some(xfrm) = shape.xfrm else {
        return Err(format!("the inserted shape {} inherits its box from a layout", shape.id.0));
    };
    let bounds = xfrm.bounds();
    let text = shape.text.as_ref().map(TextBody::text).filter(|text| !text.is_empty());
    Ok(Op::ShapeInsert {
        slide: SlideKey(slide),
        preset: name.clone(),
        rect: [bounds.x0, bounds.y0, bounds.x1 - bounds.x0, bounds.y1 - bounds.y0],
        text,
    })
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
                ops.push(Op::ShapeGeometry { shape: ShapeKey::new(slide_id_from(*slide_id), old_shape.id), rect: new_box });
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

fn text_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    let old = bodies(before);
    let new = bodies(after);
    // Only a body that existed before and after is an offset edit; a body the edit created came
    // with its shape insertion (or it is a materialised placeholder, which the proof refuses).
    for (key, old_text) in &old {
        let Some(new_text) = new.get(key) else { continue };
        if !common.contains(&key.0) || old_text == new_text {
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
fn format_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) -> Result<(), String> {
    let old = bodies(before);
    let new = bodies(after);
    for (key, old_text) in &old {
        if !common.contains(&key.0) {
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

/// A slide's playback settings: the whole transition and the whole animation list. The model
/// values are carried as they stand, so a `raw` transition or a preset-id/trigger/text-build/sound
/// animation round-trips instead of being rebuilt by the lossy `transition.*`/`animation.*`
/// commands. A value the proof cannot reproduce (a sound absent from the document, an animation on
/// a shape not on the slide) still refuses the whole edit rather than dropping a field.
fn playback_ops(before: &Presentation, after: &Presentation, common: &[u32], ops: &mut Vec<Op>) {
    for slide_id in common {
        let (Some(old), Some(new)) = (slide_at(before, *slide_id), slide_at(after, *slide_id)) else { continue };
        let key = SlideKey(*slide_id);
        if old.transition != new.transition {
            ops.push(Op::Transition { slide: key, transition: new.transition.clone() });
        }
        if old.animations != new.animations {
            ops.push(Op::Animations { slide: key, animations: new.animations.clone() });
        }
    }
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
