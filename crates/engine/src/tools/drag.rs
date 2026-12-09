use super::hit::{constrain_45, line_xfrm, resize_box};
use super::{
    Affine, DRAW_TABLE, Drag, Mods, Point, Rect, Result, Session, ShapeId, ShapeKind, TextSel, ToolKind, Value, Vec2, Xfrm, cmd, json, set_warp_adj,
};

/// The part of a snap offset that a Shift-constrained drag may take: all of it when no axis is
/// constrained, otherwise only its component along that axis (0 is horizontal, 1 vertical).
fn along_axis(snap: Vec2, axis: Option<u8>) -> Vec2 {
    match axis {
        Some(0) => Vec2::new(snap.x, 0.0),
        Some(_) => Vec2::new(0.0, snap.y),
        None => snap,
    }
}

struct MoveDrag {
    ids: Vec<ShapeId>,
    start: Point,
    origs: Vec<(ShapeId, Xfrm)>,
    moved: bool,
    duplicate: bool,
    enter_text: Option<(ShapeId, Point)>,
}

/// Samples one ink or freeform gesture keeps; later pointer moves extend it no further.
pub(crate) const MAX_GESTURE_POINTS: usize = 100_000;

impl Session {
    /// Update the active drag interaction using the pointer position and modifiers.
    pub(super) fn drag(&mut self, p: Point, mods: Mods, tol: f64) -> Result<Value> {
        if matches!(self.tool.drag, Some(Drag::Ink { .. })) {
            self.extend_ink(p);
            return Ok(Value::Null);
        }
        let Some(drag) = self.tool.drag.clone() else { return Ok(Value::Null) };
        match drag {
            Drag::Move { ids, start, origs, moved, duplicate, enter_text } => {
                return self.drag_move(MoveDrag { ids, start, origs, moved, duplicate, enter_text }, p, mods, tol);
            }
            Drag::Resize { id, orig, ids, handle, origs, start } => {
                let keep_aspect = mods.shift || self.is_picture(id);
                let nx = resize_box(&orig, handle, p - start, keep_aspect, mods.alt);
                let nx = self.snap_resize(nx, handle, &ids, tol);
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
                let a = orig.affine();
                let (p0, p1) = (a * Point::new(0.0, 0.0), a * Point::new(orig.w, orig.h));
                let mut q = p;
                let other = if end == 0 { p1 } else { p0 };
                if mods.shift {
                    q = constrain_45(other, q);
                }
                let glue = self.update_sites(q, tol, Some(id));
                if let Some((_, _, at)) = glue {
                    q = at;
                }
                let (s0, s1) = if end == 0 { (q, p1) } else { (p0, q) };
                self.set_xfrm(id, line_xfrm(s0, s1, orig.rot))?;
                self.edit(|doc, sel| {
                    if let Some(list) = crate::shapes_mut(doc, sel) {
                        crate::connect::set_glue(list, id, end, glue.map(|g| (g.0, g.1)));
                    }
                    Ok(())
                })?;
            }
            Drag::Rotate { ids, center, start, origs } => {
                let ang = (p.y - center.y).atan2(p.x - center.x);
                let mut delta = (ang - start).to_degrees();
                for (id, o) in &origs {
                    let mut r = o.rot + delta;
                    if mods.shift {
                        r = (r / 15.0).round() * 15.0;
                        delta = r - o.rot;
                    }
                    let mut nx = *o;
                    nx.rot = ((r % 360.0) + 360.0) % 360.0;
                    if ids.len() > 1 {
                        // Rotate positions around the common centre too.
                        let c = o.center();
                        let rc = Affine::translate(center.to_vec2()) * Affine::rotate(delta.to_radians()) * Affine::translate(-center.to_vec2()) * c;
                        nx.x = rc.x - o.w / 2.0;
                        nx.y = rc.y - o.h / 2.0;
                    }
                    self.set_xfrm(*id, nx)?;
                }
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

    /// Ink grows by one sample per move: extend it (and its preview) in place rather than
    /// copying the whole stroke twice per event, up to [`MAX_GESTURE_POINTS`].
    fn extend_ink(&mut self, p: Point) {
        let sample = self.ink_sample(p);
        let mut grown = false;
        if let Some(Drag::Ink { points, ruler, edges, .. }) = self.tool.drag.as_mut()
            && points.len() < MAX_GESTURE_POINTS
        {
            points.push(sample);
            // The distances to the ruler's edges are kept as the stroke grows, so the whole-stroke
            // test does not measure the stroke again on every event.
            edges.push(points, ruler);
            grown = true;
        }
        if grown {
            self.tool.ink_preview.push(sample);
        }
        // The live preview follows the stroke: while it can be straightened it shows the line that
        // will be committed; when a sample leaves the edge it goes back to the raw samples once,
        // and a freehand stroke then only grows with the samples instead of being copied again.
        let (was_straightened, line) = match self.tool.drag.as_ref() {
            Some(Drag::Ink { points, ruler, edges, straightened }) => {
                (*straightened, crate::ruler::straighten_with(points, ruler, crate::ruler::SNAP, edges))
            }
            _ => (false, None),
        };
        let straightened_now = line.is_some();
        if let Some(line) = line {
            self.tool.ink_preview = line;
        } else if was_straightened && let Some(Drag::Ink { points, .. }) = self.tool.drag.as_ref() {
            self.tool.ink_preview = points.clone();
        }
        if let Some(Drag::Ink { straightened, .. }) = self.tool.drag.as_mut() {
            *straightened = straightened_now;
        }
    }

    fn drag_move(&mut self, drag: MoveDrag, p: Point, mods: Mods, tol: f64) -> Result<Value> {
        let MoveDrag { ids, start, origs, moved, duplicate, enter_text } = drag;
        let mut d = p - start;
        if !moved && (d.hypot() < tol.max(1.0) || origs.is_empty()) {
            return Ok(Value::Null);
        }
        if !moved {
            self.begin(if duplicate { "Duplicate" } else { "Move" });
            if duplicate {
                // Alt-drag: drag a copy, leave the original.
                self.execute_dup_in_place(&ids)?;
            }
        }
        let ids_now = if duplicate { self.doc()?.selection.shapes.clone() } else { ids.clone() };
        // Shift keeps the drag on one axis. Which axis is settled before any snap, so a ruler that
        // is turned cannot carry the drag off it afterwards.
        let axis = if mods.shift { Some(if d.x.abs() > d.y.abs() { 0 } else { 1 }) } else { None };
        if let Some(a) = axis {
            if a == 0 {
                d.y = 0.0;
            } else {
                d.x = 0.0;
            }
        }
        // A ruler edge wins over the smart guides and the grid: it is explicitly placed by the
        // user, so an object that comes near it aligns to it. Each object meets the edge with its
        // own outline, and the object nearest the edge decides where the whole drag goes.
        let bounds = origs.iter().map(|(_, x)| x.bounds()).reduce(|a, b| a.union(b)).unwrap_or_default();
        let moved_b = bounds + d;
        // Each moving shape's frame where the drag started. A duplicate's copies were just made, so
        // their document frames are the start frames: read them by id, never pairing an id with a
        // frame by position (the copies come back in document order).
        let start_frames: Vec<(ShapeId, Xfrm)> = if duplicate && !moved {
            let st = self.doc()?;
            ids_now.iter().filter_map(|id| st.shape(*id).map(|sh| (*id, super::xfrm_of(&st.doc, &st.selection, sh)))).collect()
        } else {
            origs.clone()
        };
        let outlines = if mods.cmd || !self.view.ruler.visible { Vec::new() } else { self.ruler_outlines(&start_frames, d) };
        let ruler_contact = !outlines.is_empty() && crate::ruler::ruler_contact(&outlines, &self.view.ruler);
        let ruler_snap = if mods.cmd || !self.view.ruler.visible {
            None
        } else {
            match axis {
                // A Shift drag meets a turned edge along its own axis: only a correction that
                // reaches the finite edge along that axis is a snap. A projected normal correction
                // can stop short of the edge and still clear the guides as if contact succeeded.
                Some(a) => crate::ruler::snap_outlines_along(&outlines, &self.view.ruler, tol * 1.5, usize::from(a)),
                None => crate::ruler::snap_outlines(&outlines, &self.view.ruler, tol * 1.5),
            }
        };
        // An outline that already touches the ruler keeps its contact: `snap_outlines` ignores a
        // zero gap, so a nearby second outline could otherwise pull the first one off the edge.
        let ruler_snap = if ruler_contact { ruler_snap.filter(|snap| snap.x.abs() <= 1e-6 && snap.y.abs() <= 1e-6) } else { ruler_snap };
        if let Some(snap) = ruler_snap {
            // A Shift drag takes the snap along its axis; an axis-aware snap already is.
            d += along_axis(snap, axis);
            self.tool.guides.clear();
        } else if ruler_contact {
            // Already on the ruler: keep that contact instead of letting smart guides move away.
            self.tool.guides.clear();
        } else {
            let (snap, mut guides) = self.snap_rect(moved_b, &ids_now, tol * 1.5, !mods.cmd);
            // The smart guides and the grid stay on the axis as well: a Shift drag takes only the
            // along-axis part of their pull and shows only the guides that draw it.
            d += along_axis(snap, axis);
            if let Some(a) = axis {
                guides.retain(|g| g.vertical == (a == 0));
            }
            self.tool.guides = guides;
        }
        let origs2: Vec<(ShapeId, Xfrm)> = if duplicate { start_frames } else { origs.clone() };
        self.edit(|doc, sel| {
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| cmd::bad("move", "no slide"))?;
            for (id, o) in &origs2 {
                if let Some(sh) = deckcraft_model::find_shape_mut(list, *id) {
                    sh.xfrm = Some(Xfrm { x: o.x + d.x, y: o.y + d.y, ..*o });
                }
            }
            // A connector dragged away from shapes that stay put comes unglued at those ends.
            let mut moved: Vec<ShapeId> = vec![];
            for (id, _) in &origs2 {
                if let Some(sh) = deckcraft_model::find_shape(list, *id) {
                    deckcraft_model::walk(std::slice::from_ref(sh), &mut |s, _| moved.push(s.id));
                }
            }
            for sh in list.iter_mut().filter(|s| moved.contains(&s.id)) {
                if let ShapeKind::Connector { start, end } = &mut sh.kind {
                    for c in [start, end] {
                        if c.is_some_and(|(to, _)| !moved.contains(&to)) {
                            *c = None;
                        }
                    }
                }
            }
            Ok(())
        })?;
        self.tool.drag =
            Some(Drag::Move { ids: ids_now, start, origs: origs2, moved: true, duplicate: false, enter_text: enter_text.filter(|_| false) });
        Ok(Value::Null)
    }

    fn drag_adjust(&mut self, id: ShapeId, index: usize, orig: Xfrm, p: Point) -> Result<Value> {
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
            let pos = cmd::text::text_pos_at(st, t, p);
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
