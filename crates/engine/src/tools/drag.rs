use std::collections::HashSet;

use super::hit::{constrain_45, line_xfrm, resize_box};
use super::{
    Affine, DRAW_TABLE, Drag, Mods, Point, Rect, Result, Session, Shape, ShapeId, ShapeKind, TextSel, ToolKind, Value, Vec2, Xfrm, cmd, json,
    set_warp_adj,
};

struct MoveDrag {
    ids: Vec<ShapeId>,
    start: Point,
    origs: Vec<(ShapeId, Xfrm)>,
    moved: bool,
    duplicate: bool,
}

/// Samples one ink or freeform gesture keeps; later pointer moves extend it no further.
pub(crate) const MAX_GESTURE_POINTS: usize = 100_000;

/// Collect a moved group's descendants in one pass, including overlapping selected trees.
fn collect_moved_ids(shapes: &[Shape], selected: &HashSet<ShapeId>, moving: bool, moved: &mut HashSet<ShapeId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for sh in shapes {
        let moving = moving || selected.contains(&sh.id);
        if moving {
            moved.insert(sh.id);
        }
        collect_moved_ids(sh.children(), selected, moving, moved, depth + 1);
    }
}

/// Visit each connector once; stationary connectors retain their own attachments. Keep the
/// model's nesting bound so hostile shape trees cannot cause unbounded recursion.
fn detach_stationary_targets(shapes: &mut [Shape], moved: &HashSet<ShapeId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for sh in shapes {
        if moved.contains(&sh.id)
            && let ShapeKind::Connector { start, end } = &mut sh.kind
        {
            for c in [start, end] {
                if c.is_some_and(|(to, _)| !moved.contains(&to)) {
                    *c = None;
                }
            }
        }
        if let ShapeKind::Group { children, .. } = &mut sh.kind {
            detach_stationary_targets(children, moved, depth + 1);
        }
    }
}

impl Session {
    /// Apply a slide-space pointer movement to the active gesture, mapping group members locally.
    pub(super) fn drag(&mut self, p: Point, mods: Mods, tol: f64) -> Result<Value> {
        if matches!(self.tool.drag, Some(Drag::Ink { .. })) {
            self.extend_ink(p);
            return Ok(Value::Null);
        }
        let Some(drag) = self.tool.drag.clone() else { return Ok(Value::Null) };
        match drag {
            Drag::Move { ids, start, origs, moved, duplicate, .. } => {
                return self.drag_move(MoveDrag { ids, start, origs, moved, duplicate }, p, mods, tol);
            }
            Drag::Resize { id, orig, ids, handle, origs, start } => {
                let st = self.doc()?;
                let parent = cmd::parent_transform(st, id);
                let determinant = parent.determinant();
                // Refitting can collapse a group during a resize; do not invert it on the next sample.
                if origs.iter().any(|(member, _)| !cmd::parent_has_area(&st.doc, &st.selection, *member))
                    || determinant == 0.0
                    || !determinant.is_finite()
                    || !parent.inverse().is_finite()
                {
                    return Ok(Value::Null);
                }
                let local = parent.inverse() * p;
                let keep_aspect = mods.shift || self.is_picture(id);
                let nx = resize_box(&orig, handle, local - start, keep_aspect, mods.alt);
                let nx = self.snap_resize(nx, parent, handle, &ids, tol);
                let sx = if orig.w > 1e-9 { (nx.w / orig.w) * if nx.flip_h != orig.flip_h { -1.0 } else { 1.0 } - 1.0 } else { 0.0 };
                let sy = if orig.h > 1e-9 { (nx.h / orig.h) * if nx.flip_v != orig.flip_v { -1.0 } else { 1.0 } - 1.0 } else { 0.0 };
                let div = if mods.alt { 2.0 } else { 1.0 };
                let hx = match handle {
                    0 | 6 | 7 => -1.0,
                    2..=4 => 1.0,
                    _ => 0.0,
                };
                let hy = match handle {
                    0..=2 => -1.0,
                    4..=6 => 1.0,
                    _ => 0.0,
                };
                for (tid, o) in &origs {
                    let target_nx = if *tid == id {
                        nx
                    } else {
                        let picture = self.is_picture(*tid);
                        let (sx, sy) = if picture && matches!(handle, 0 | 2 | 4 | 6) {
                            // Use the axis with the larger relative change so an unchanged
                            // dimension cannot cancel shrinking. Preserve each axis's flip.
                            let scale_x = 1.0 + sx;
                            let scale_y = 1.0 + sy;
                            let scale = if sx.abs() >= sy.abs() { scale_x.abs() } else { scale_y.abs() };
                            (scale.copysign(scale_x) - 1.0, scale.copysign(scale_y) - 1.0)
                        } else {
                            (sx, sy)
                        };

                        let lp = Affine::rotate(o.rot.to_radians())
                            * Point::new(
                                hx * sx * o.w / div * if o.flip_h { -1.0 } else { 1.0 },
                                hy * sy * o.h / div * if o.flip_v { -1.0 } else { 1.0 },
                            );
                        resize_box(o, handle, Vec2::new(lp.x, lp.y), picture, mods.alt)
                    };
                    self.set_xfrm(*tid, target_nx)?;
                }
            }
            Drag::LineEnd { id, end, orig } => {
                let st = self.doc()?;
                let parent = cmd::parent_transform(st, id);
                let determinant = parent.determinant();
                // The parent may collapse between pointer samples; preserve the line and glue.
                if !cmd::parent_has_area(&st.doc, &st.selection, id)
                    || determinant == 0.0
                    || !determinant.is_finite()
                    || !parent.inverse().is_finite()
                {
                    return Ok(Value::Null);
                }
                let a = orig.affine();
                let (p0, p1) = (a * Point::new(0.0, 0.0), a * Point::new(orig.w, orig.h));
                let mut q = p;
                let other = parent * if end == 0 { p1 } else { p0 };
                if mods.shift {
                    q = constrain_45(other, q);
                }
                let glue = self.update_sites(q, tol, Some(id));
                if let Some((_, _, at)) = glue {
                    q = at;
                }
                let q = parent.inverse() * q;
                let (s0, s1) = if end == 0 { (q, p1) } else { (p0, q) };
                let nx = line_xfrm(s0, s1, orig.rot);
                self.edit(|doc, sel| {
                    let list = crate::shapes_mut(doc, sel).ok_or_else(|| cmd::bad("tool", "no slide"))?;
                    // Reroute must see the new endpoint and attachment together; otherwise an
                    // old glue pulls the endpoint back before a detach sample is committed.
                    if let Some(sh) = deckcraft_model::find_shape_mut(list, id) {
                        sh.xfrm = Some(nx);
                    }
                    crate::connect::set_glue(list, id, end, glue.map(|g| (g.0, g.1)));
                    Ok(())
                })?;
            }
            Drag::Rotate { to_frame, center, start, origs } => {
                self.drag_rotate(to_frame, center, start, &origs, p, mods)?;
            }
            Drag::Adjust { id, index, orig } => return self.drag_adjust(id, index, orig, p),
            Drag::Vertex { id, path, index } => {
                self.tool.drag = Some(Drag::Vertex { id, path, index });
                self.edit_vertex(id, path, index, p)?;
                return Ok(Value::Null);
            }
            Drag::Handle { id, path, index, out } => {
                self.tool.drag = Some(Drag::Handle { id, path, index, out });
                let side = if out { "out" } else { "in" };
                // Shift, Ctrl or Alt held while dragging a handle makes the point smooth, straight or
                // corner, as in PowerPoint; Cmd and Option count as Ctrl and Alt.
                let held = if mods.shift {
                    Some("smooth")
                } else if mods.cmd {
                    Some("straight")
                } else if mods.alt {
                    Some("corner")
                } else {
                    None
                };
                if let Err(e) = self.execute_inner_move_handle(id, path, index, side, p, held) {
                    log::debug!("edit handle: {e}");
                }
                return Ok(Value::Null);
            }
            Drag::Warp { id, index, name, base, orig } => {
                let st = self.doc()?;
                let parent = cmd::parent_transform(st, id);
                let determinant = parent.determinant();
                // Preserve the adjustment if a later sample no longer has a unique mapping.
                if !cmd::parent_has_area(&st.doc, &st.selection, id)
                    || determinant == 0.0
                    || !determinant.is_finite()
                    || !parent.inverse().is_finite()
                {
                    return Ok(Value::Null);
                }
                let p = parent.inverse() * p;
                let v = {
                    let st = self.doc()?;
                    let Some(sh) = st.shape(id) else { return Ok(Value::Null) };
                    let tr = deckcraft_render::shape_geometry(sh, orig.w, orig.h).text_rect;
                    let hs = deckcraft_geom::warp::handles(&name, &base, tr);
                    let Some(h) = hs.iter().find(|h| h.index == index) else { return Ok(Value::Null) };
                    h.value_at(orig.affine().inverse() * p)
                };
                self.edit(|doc, sel| {
                    let list = crate::shapes_mut(doc, sel).ok_or_else(|| cmd::bad("adjust", "no slide"))?;
                    if let Some(sh) = deckcraft_model::find_shape_mut(list, id) {
                        set_warp_adj(sh, &name, &base, index, v);
                    }
                    Ok(())
                })?;
            }
            Drag::Marquee { start, .. } => {
                self.tool.marquee = Some(Rect::from_points(start, p));
            }
            Drag::Create { start } => self.drag_create(start, p, mods, tol),
            Drag::TextSelect { shape, press, .. } => return self.drag_text_select(shape, press, p),
            Drag::TableBorder { id, column, index, start, size, frame, moved } => {
                let st = self.doc()?;
                if !cmd::parent_has_area(&st.doc, &st.selection, id) || !frame.inverse().is_finite() {
                    return Ok(Value::Null);
                }
                let local = frame.inverse() * p;
                let d = if column { local.x - start.x } else { local.y - start.y };
                if !moved && d.abs() < tol.max(1.0) {
                    return Ok(Value::Null);
                }
                if !moved {
                    self.begin(if column { "Column Width" } else { "Row Height" });
                }
                // An inner column border moves between its two columns (the table keeps its
                // width); the right edge widens the last column and the table. A row's height is
                // a minimum: rows still grow to fit their text.
                if column {
                    let width = (size + d).max(cmd::table::MIN_COLUMN_WIDTH);
                    self.execute("table.columnWidth", &json!({"id": id, "col": index, "width": width, "keepTotal": true}))?;
                } else {
                    self.execute("table.rowHeight", &json!({"id": id, "row": index, "height": (size + d).max(1.0)}))?;
                }
                self.tool.drag = Some(Drag::TableBorder { id, column, index, start, size, frame, moved: true });
            }
            Drag::Freeform { mode, mut points, pressed } => {
                // Dragging scribbles (except for curves, which only take clicked points).
                if pressed && mode != "curve" && points.len() < MAX_GESTURE_POINTS && points.last().is_none_or(|l| (*l - p).hypot() >= 1.5) {
                    points.push(p);
                }
                let mut v = points.clone();
                if mode == "curve" {
                    v.push(p);
                }
                self.tool.path_preview = v;
                self.tool.drag = Some(Drag::Freeform { mode, points, pressed });
            }
            // Handled above.
            Drag::Ink { .. } => {}
        }
        Ok(Value::Null)
    }

    /// Rotate in the captured frame and map each box back to its own parent.
    fn drag_rotate(&mut self, to_frame: Affine, center: Point, start: f64, origs: &[(ShapeId, Xfrm, Affine)], p: Point, mods: Mods) -> Result<()> {
        let st = self.doc()?;
        // A parent may collapse after pointer-down. Skip the whole selection before any
        // member is changed, rather than applying a stale captured mapping to part of it.
        if origs.iter().any(|(id, _, _)| !cmd::parent_has_area(&st.doc, &st.selection, *id) || !cmd::parent_transform(st, *id).inverse().is_finite())
        {
            return Ok(());
        }
        let p = to_frame * p;
        let ang = (p.y - center.y).atan2(p.x - center.x);
        let mut delta = (ang - start).to_degrees();
        let mixed = origs.iter().any(|(_, _, parent)| *parent != Affine::IDENTITY);
        let axis = |parent: Affine, rot: f64| parent.with_translation(Vec2::ZERO) * Affine::rotate(rot.to_radians()) * Point::new(0.0, -1.0);
        if mixed
            && mods.shift
            && let Some((_, o, parent)) = origs.first()
        {
            let ray = axis(*parent, o.rot);
            let heading = ray.x.atan2(-ray.y).to_degrees();
            delta = ((heading + delta) / 15.0).round() * 15.0 - heading;
        }
        for (id, o, parent) in origs {
            // Same-parent members snap to their own absolute angles and orbit by their
            // own snapped turns. Never feed one member's snap into the next member.
            let delta = if !mixed && mods.shift { ((o.rot + delta) / 15.0).round() * 15.0 - o.rot } else { delta };
            let mut nx = *o;
            if delta != 0.0 {
                let spin = Affine::rotate(delta.to_radians());
                let inverse = parent.inverse();
                let r = if *parent == Affine::IDENTITY {
                    o.rot + delta
                } else {
                    // Map the turned handle axis back through the member's own parent,
                    // including reflections and unequal scale along the two axes.
                    let ray = inverse.with_translation(Vec2::ZERO) * spin * axis(*parent, o.rot);
                    ray.x.atan2(-ray.y).to_degrees()
                };
                nx.rot = r.rem_euclid(360.0);
                if origs.len() > 1 {
                    let orbit = Affine::translate(center.to_vec2()) * spin * Affine::translate(-center.to_vec2());
                    let rc = inverse * orbit * *parent * o.center();
                    nx.x = rc.x - o.w / 2.0;
                    nx.y = rc.y - o.h / 2.0;
                }
            }
            if self.doc()?.shape(*id).and_then(|sh| sh.xfrm) != Some(nx) {
                self.set_xfrm(*id, nx)?;
            }
        }
        Ok(())
    }

    /// Ink grows by one sample per move: extend it (and its preview) in place rather than
    /// copying the whole stroke twice per event, up to [`MAX_GESTURE_POINTS`].
    fn extend_ink(&mut self, p: Point) {
        let sample = self.ink_sample(p);
        if let Some(Drag::Ink { points }) = self.tool.drag.as_mut()
            && points.len() < MAX_GESTURE_POINTS
        {
            points.push(sample);
            self.tool.ink_preview.push(sample);
        }
    }

    /// Move each selected shape by the slide displacement expressed in its containing group.
    fn drag_move(&mut self, drag: MoveDrag, p: Point, mods: Mods, tol: f64) -> Result<Value> {
        let MoveDrag { mut ids, start, mut origs, moved, duplicate } = drag;
        let mut d = p - start;
        if !moved && (d.hypot() < tol.max(1.0) || origs.is_empty()) {
            return Ok(Value::Null);
        }
        let st = self.doc()?;
        // Keep the entire selection unchanged when any member lacks a unique parent inverse,
        // before Alt-drag can duplicate it or a partial move can alter the other members.
        if origs.iter().any(|(id, _)| {
            let parent = cmd::parent_transform(st, *id);
            let determinant = parent.determinant();
            !cmd::parent_has_area(&st.doc, &st.selection, *id) || determinant == 0.0 || !determinant.is_finite() || !parent.inverse().is_finite()
        }) {
            return Ok(Value::Null);
        }
        if !moved {
            self.begin(if duplicate { "Duplicate" } else { "Move" });
            if duplicate {
                // Alt-drag: drag a copy, leave the original.
                ids = self.execute_dup_in_place(&ids)?;
                // Keep the copies paired with their selected roots, in selection order.
                origs.retain(|(id, _)| ids.contains(id));
            }
        }
        let ids_now = if duplicate { self.doc()?.selection.shapes.clone() } else { ids.clone() };
        if mods.shift {
            if d.x.abs() > d.y.abs() {
                d.y = 0.0;
            } else {
                d.x = 0.0;
            }
        }
        // Smart guides on the moved group's bounds.
        let st = self.doc()?;
        let bounds = origs
            .iter()
            .map(|(id, x)| (cmd::parent_transform(st, *id) * x.affine()).transform_rect_bbox(Rect::new(0.0, 0.0, x.w, x.h)))
            .reduce(|a, b| a.union(b))
            .unwrap_or_default();
        let moved_b = bounds + d;
        let (snap, guides) = self.snap_rect(moved_b, &ids_now, tol * 1.5, !mods.cmd);
        d += snap;
        self.tool.guides = guides;
        let origs2: Vec<(ShapeId, Xfrm)> = if duplicate { ids_now.iter().copied().zip(origs.iter().map(|o| o.1)).collect() } else { origs.clone() };
        let st = self.doc()?;
        let deltas: Vec<_> = origs2
            .iter()
            .map(|(id, _)| {
                let inv = cmd::parent_transform(st, *id).inverse();
                inv * (Point::ZERO + d) - inv * Point::ZERO
            })
            .collect();
        self.edit(|doc, sel| {
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| cmd::bad("move", "no slide"))?;
            for ((id, o), delta) in origs2.iter().zip(&deltas) {
                if let Some(sh) = deckcraft_model::find_shape_mut(list, *id) {
                    sh.xfrm = Some(Xfrm { x: o.x + delta.x, y: o.y + delta.y, ..*o });
                }
            }
            // A connector dragged away from shapes that stay put comes unglued at those ends.
            let selected: HashSet<_> = origs2.iter().map(|(id, _)| *id).collect();
            let mut moved = HashSet::new();
            collect_moved_ids(list, &selected, false, &mut moved, 0);
            detach_stationary_targets(list, &moved, 0);
            Ok(())
        })?;
        self.tool.drag =
            Some(Drag::Move { ids: ids_now, start, origs: origs2, moved: true, duplicate: false, enter_text: None, deselect_on_click: None });
        Ok(Value::Null)
    }

    /// Map a slide-space drag into the adjusted member's group before changing its geometry.
    fn drag_adjust(&mut self, id: ShapeId, index: usize, orig: Xfrm, p: Point) -> Result<Value> {
        let st = self.doc()?;
        let parent = cmd::parent_transform(st, id);
        let determinant = parent.determinant();
        // A collapsed group has no unique slide-to-child mapping.
        if !cmd::parent_has_area(&st.doc, &st.selection, id) || determinant == 0.0 || !determinant.is_finite() || !parent.inverse().is_finite() {
            return Ok(Value::Null);
        }
        let p = parent.inverse() * p;
        let st = self.doc()?;
        let Some(sh) = st.shape(id).cloned() else { return Ok(Value::Null) };
        let local = orig.affine().inverse() * p;
        let geo = deckcraft_render::shape_geometry(&sh, orig.w, orig.h);
        let Some(h) = geo.handles.iter().find(|h| h.index == index) else { return Ok(Value::Null) };
        let free2d = matches!(sh.geom.preset_name(), Some(n) if n.contains("Callout") && !n.contains("Arrow"));
        let vals: Vec<(usize, f64)> = if free2d {
            let dx = (local.x - orig.w / 2.0) / orig.w.max(1e-6) * 1e5;
            let dy = (local.y - orig.h / 2.0) / orig.h.max(1e-6) * 1e5;
            vec![(0, dx.round()), (1, dy.round())]
        } else {
            vec![(index, h.value_at(local))]
        };
        self.edit(|doc, sel| {
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| cmd::bad("adjust", "no slide"))?;
            if let Some(sh) = deckcraft_model::find_shape_mut(list, id)
                && let deckcraft_model::Geom::Preset { name, adj } = &mut sh.geom
            {
                let defaults = deckcraft_geom::preset::adjust_defaults(name);
                for (i, v) in &vals {
                    while adj.len() <= *i {
                        let k = adj.len();
                        adj.push(defaults.get(k).copied().unwrap_or(0.0));
                    }
                    if let Some(slot) = adj.get_mut(*i) {
                        *slot = *v;
                    }
                }
            }
            Ok(())
        })?;
        Ok(Value::Null)
    }

    fn drag_create(&mut self, start: Point, p: Point, mods: Mods, tol: f64) {
        let line = matches!(&self.tool.kind, ToolKind::Shape { preset } if deckcraft_geom::preset::is_line_like(preset));
        let x = if line {
            let mut q = if mods.shift { constrain_45(start, p) } else { p };
            if let Some((_, _, at)) = self.update_sites(q, tol, None) {
                q = at;
            }
            let s0 = self.glue_at(start, tol).map(|g| g.2).unwrap_or(start);
            line_xfrm(s0, q, 0.0)
        } else if matches!(&self.tool.kind, ToolKind::Shape { preset } if preset == DRAW_TABLE)
            && crate::cmd::table::table_at(self, &Value::Null, (start.x, start.y)).is_some()
        {
            // The pencil inside a table draws a straight border, across or down.
            let q = if (p.x - start.x).abs() >= (p.y - start.y).abs() { Point::new(p.x, start.y) } else { Point::new(start.x, p.y) };
            let r = Rect::from_points(start, q);
            Xfrm::new(r.x0, r.y0, r.width(), r.height())
        } else {
            let mut r = Rect::from_points(start, p);
            if mods.shift {
                let s = r.width().max(r.height());
                let sx = if p.x < start.x { -s } else { s };
                let sy = if p.y < start.y { -s } else { s };
                r = Rect::from_points(start, start + Vec2::new(sx, sy));
            }
            if mods.alt {
                let d = p - start;
                r = Rect::new(start.x - d.x.abs(), start.y - d.y.abs(), start.x + d.x.abs(), start.y + d.y.abs());
            }
            Xfrm::new(r.x0, r.y0, r.width(), r.height())
        };
        self.tool.preview = Some(x);
    }

    fn drag_text_select(&mut self, shape: ShapeId, press: Option<TextSel>, p: Point) -> Result<Value> {
        // In a table, leaving the cell the drag started in selects whole cells, as in
        // PowerPoint; coming back to that cell selects text in it again.
        let st = self.doc()?;
        if let Some(start) = press.as_ref().and_then(|t| t.cell)
            && let Some(f) = st.shape(shape).and_then(|sh| cmd::table::table_frame(st, sh))
            && let Some(cell) = f.cell_at(f.local(p))
        {
            if cell != start {
                self.select(|_, sel| {
                    sel.text = None;
                    sel.shapes = vec![shape];
                    sel.cells = Some((shape, start, cell));
                })?;
                return Ok(Value::Null);
            }
            if st.selection.text.is_none() {
                self.select(|_, sel| {
                    sel.cells = None;
                    sel.text = press;
                })?;
            }
        }
        let st = self.doc()?;
        if let Some(t) = st.selection.text.as_ref().filter(|t| t.shape == shape) {
            let Some(pos) = cmd::text::text_pos_at(st, t, p) else { return Ok(Value::Null) };
            self.select(|_, sel| {
                if let Some(t) = sel.text.as_mut() {
                    t.caret = pos;
                }
            })?;
        }
        Ok(Value::Null)
    }

    /// Moves a vertex during a drag (one undo step for the whole drag).
    fn edit_vertex(&mut self, id: ShapeId, path: usize, index: usize, p: Point) -> Result<()> {
        let r = cmd::points::move_point_raw(self, id, path, index, p);
        if let Err(e) = r {
            log::debug!("edit point: {e}");
        }
        Ok(())
    }

    /// Moves a control handle during a drag. `held` is the point type set by the modifier held
    /// during the drag; the point keeps that type for later drags, as after `shape.pointType`.
    fn execute_inner_move_handle(&mut self, id: ShapeId, path: usize, index: usize, side: &str, p: Point, held: Option<&str>) -> Result<Value> {
        let kind = match held {
            Some(k) => Some(k.to_string()),
            None => self.tool.vertex_kind.clone().filter(|(s, pp, i, _)| (*s, *pp, *i) == (id, path, index)).map(|k| k.3),
        };
        let r =
            cmd::points::move_handle_raw(self, &json!({"id": id.0, "path": path, "index": index, "side": side, "x": p.x, "y": p.y, "type": kind}))?;
        if let Some(k) = held {
            self.tool.vertex_kind = Some((id, path, index, k.to_string()));
        }
        Ok(r)
    }
}
