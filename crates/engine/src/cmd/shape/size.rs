use super::{Result, Session, Value, bad, edit_geometry, f64_param, json, str_param, targets, xfrm_of};

/// Keeps a side length in `0..=MAX_PT` so a huge value cannot exhaust memory when rendering.
/// An overflow to infinity lands on the limit; NaN becomes 0.
pub(super) fn clamp_side(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, MAX_PT) }
}

/// Keeps a coordinate within `±POS_LIMIT`.
pub(super) fn clamp_pos(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(-POS_LIMIT, POS_LIMIT) }
}

const SIZE_POS: &str = "shape.sizePosition";

/// Smallest and largest side the dialog will write, in points (220 in).
const MIN_PT: f64 = 0.01;

const MAX_PT: f64 = 15_840.0;

const POS_LIMIT: f64 = 100_000.0;

/// Largest percentage a resize can need to carry a side from the smallest allowed size to the
/// largest: reconciles the dialog's absolute-size-to-percentage conversion with the range check.
const MAX_SCALE: f64 = MAX_PT / MIN_PT * 100.0;

#[derive(Clone, Copy)]
struct SizeSpec {
    pub(crate) x: Option<f64>,
    pub(crate) y: Option<f64>,
    pub(crate) w: Option<f64>,
    pub(crate) h: Option<f64>,
    pub(crate) rot: Option<f64>,
    scale_w: Option<f64>,
    scale_h: Option<f64>,
    lock: bool,
}

impl SizeSpec {
    fn width_set(self) -> bool {
        self.w.is_some() || self.scale_w.is_some()
    }
    fn height_set(self) -> bool {
        self.h.is_some() || self.scale_h.is_some()
    }
    fn any(self) -> bool {
        self.x.is_some() || self.y.is_some() || self.width_set() || self.height_set() || self.rot.is_some()
    }
}

fn finite_key(p: &Value, key: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() => Ok(Some(n)),
            _ => Err(bad(SIZE_POS, format!("`{key}` must be a finite number"))),
        },
    }
}

fn in_range(v: Option<f64>, key: &str, lo: f64, hi: f64) -> Result<Option<f64>> {
    if let Some(n) = v
        && !(lo..=hi).contains(&n)
    {
        return Err(bad(SIZE_POS, format!("`{key}` is out of range")));
    }
    Ok(v)
}

fn size_spec(p: &Value) -> Result<SizeSpec> {
    let lock = match p.get("lockAspect") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(SIZE_POS, "`lockAspect` must be true or false")),
    };
    Ok(SizeSpec {
        x: in_range(finite_key(p, "x")?, "x", -POS_LIMIT, POS_LIMIT)?,
        y: in_range(finite_key(p, "y")?, "y", -POS_LIMIT, POS_LIMIT)?,
        w: in_range(finite_key(p, "w")?, "w", MIN_PT, MAX_PT)?,
        h: in_range(finite_key(p, "h")?, "h", MIN_PT, MAX_PT)?,
        rot: finite_key(p, "rot")?,
        scale_w: in_range(finite_key(p, "scaleW")?, "scaleW", f64::MIN_POSITIVE, MAX_SCALE)?,
        scale_h: in_range(finite_key(p, "scaleH")?, "scaleH", f64::MIN_POSITIVE, MAX_SCALE)?,
        lock,
    })
}

fn norm_deg(r: f64) -> f64 {
    let r = r % 360.0;
    if r < 0.0 { r + 360.0 } else { r }
}

/// Width wins when both sides are set with the aspect locked, matching `shape.resize`.
fn apply_size(x: &mut deckcraft_geom::Xfrm, spec: SizeSpec) {
    let ar = if x.h > 0.0 { x.w / x.h } else { 1.0 };
    let mut nw = x.w;
    let mut nh = x.h;
    if let Some(p) = spec.scale_w {
        nw = x.w * p / 100.0;
    }
    if let Some(p) = spec.scale_h {
        nh = x.h * p / 100.0;
    }
    if let Some(w) = spec.w {
        nw = w;
    }
    if let Some(h) = spec.h {
        nh = h;
    }
    if spec.lock && (spec.width_set() || spec.height_set()) {
        if spec.width_set() {
            // A zero-width frame has no ratio to divide by: the dialog showed the new width as the
            // height, so that is what the command must apply unless a height came with it.
            nh = if ar > 0.0 {
                nw / ar
            } else if spec.height_set() {
                nh
            } else {
                nw
            };
        } else {
            nw = nh * ar;
        }
    }
    // A percentage resize (and a locked aspect) keeps the pair's proportion: when a side reaches
    // the allowed range, one factor brings both sides in instead of clamping each side on its own,
    // which would change the ratio of a target that opens near a limit.
    if (spec.scale_w.is_some() || spec.scale_h.is_some() || spec.lock) && nw > 0.0 && nh > 0.0 {
        let mut f = 1.0_f64;
        for v in [nw, nh] {
            if v > MAX_PT {
                f = f.min(MAX_PT / v);
            }
        }
        for v in [nw, nh] {
            if v < MIN_PT {
                f = f.max(MIN_PT / v);
            }
        }
        if f.is_finite() && f != 1.0 {
            nw *= f;
            nh *= f;
        }
    }
    x.w = nw.clamp(MIN_PT, MAX_PT);
    x.h = nh.clamp(MIN_PT, MAX_PT);
    if let Some(px) = spec.x {
        x.x = px;
    }
    if let Some(py) = spec.y {
        x.y = py;
    }
    if let Some(r) = spec.rot {
        x.rot = norm_deg(r);
    }
}

pub(super) fn size_position(s: &mut Session, p: &Value) -> Result<Value> {
    let spec = size_spec(p)?;
    if !spec.any() {
        // The dialog edits the same objects this call would: a launcher that names its own ids
        // (Camera Format ▸ Size on a mixed selection) must not fall back to every selected shape.
        let ids = targets(s, p)?;
        let (x, y, w, h, rot) = {
            let st = s.doc()?;
            let id = ids.first().copied().ok_or_else(|| bad(SIZE_POS, "nothing selected"))?;
            let sh = st.shape(id).ok_or_else(|| bad(SIZE_POS, "no such shape"))?;
            let x = xfrm_of(&st.doc, &st.selection, sh);
            (x.x, x.y, x.w, x.h, x.rot)
        };
        s.ui_requests.push(crate::UiRequest::Dialog {
            id: "sizePosition".into(),
            // A caller such as the Camera Format launcher may open the dialog with the aspect
            // already locked (a Cameo is written with `noChangeAspect`), so pass its choice on.
            params: json!({"x": x, "y": y, "w": w, "h": h, "rot": rot, "scaleW": 100.0, "scaleH": 100.0, "lockAspect": spec.lock, "ids": ids}),
        });
        return Ok(Value::Null);
    }
    let changed = {
        let ids = targets(s, p)?;
        let st = s.doc()?;
        let free: Vec<_> = ids.iter().copied().filter(|id| !st.shape(*id).is_some_and(|sh| sh.locked)).collect::<Vec<_>>();
        if !ids.is_empty() && free.is_empty() {
            return Err(bad(SIZE_POS, "the object is locked"));
        }
        free.iter().any(|id| {
            st.shape(*id).is_some_and(|sh| {
                let mut x = xfrm_of(&st.doc, &st.selection, sh);
                let before = x;
                apply_size(&mut x, spec);
                x != before
            })
        })
    };
    if !changed {
        return Ok(Value::Null);
    }
    edit_geometry(s, p, SIZE_POS, |sh| {
        let framed = holds_table_or_chart(sh);
        if let Some(x) = sh.xfrm.as_mut() {
            let mut next = *x;
            apply_size(&mut next, spec);
            // The dialog sends the rotation back unchanged, so only a new angle is refused.
            if framed && next.rot != norm_deg(x.rot) && next.rot != 0.0 {
                return Err(bad(SIZE_POS, NO_TURN));
            }
            *x = next;
        }
        Ok(())
    })
}

pub(crate) const NO_TURN: &str = "a table or chart cannot be rotated or flipped";

/// A .pptx file keeps no rotation or flip for a table or chart. A group counts too: ungrouping
/// would hand its rotation or flip to them.
pub(crate) fn holds_table_or_chart(sh: &deckcraft_model::Shape) -> bool {
    let mut found = false;
    deckcraft_model::walk(std::slice::from_ref(sh), &mut |x, _| {
        found |= matches!(x.kind, deckcraft_model::ShapeKind::Table(_) | deckcraft_model::ShapeKind::Chart(_));
    });
    found
}

pub(super) fn rotate(s: &mut Session, p: &Value) -> Result<Value> {
    // A trackpad twist sends many small steps. `gesture: move` keeps them as one undo;
    // `gesture: end` commits that step and does not rotate again.
    if p.get("gesture").and_then(Value::as_str) == Some("end") {
        s.commit_named("Rotation");
        return Ok(json!({}));
    }
    let mut started = false;
    if p.get("gesture").and_then(Value::as_str) == Some("move") {
        let open = s.active().is_some_and(|st| st.interaction.is_some());
        s.begin("Rotation");
        started = !open && s.active().is_some_and(|st| st.interaction.is_some());
    }
    let (abs, by) = (f64_param(p, "deg"), f64_param(p, "by"));
    let out = edit_geometry(s, p, "shape.rotate", |sh| {
        let framed = holds_table_or_chart(sh);
        if let Some(x) = sh.xfrm.as_mut() {
            let r = abs.unwrap_or(x.rot) + by.unwrap_or(0.0);
            let r = norm_turn(r);
            // The stored angle may be unnormalized (or lose bits in the sum above), so compare normalized.
            if framed && r != norm_turn(x.rot) && r != 0.0 {
                return Err(bad("shape.rotate", NO_TURN));
            }
            x.rot = r;
        }
        Ok(())
    });
    // A refused gesture step leaves no interaction behind to own a later, unrelated edit's undo.
    if out.is_err()
        && started
        && let Some(st) = s.active_mut()
    {
        st.interaction = None;
    }
    out
}

fn norm_turn(r: f64) -> f64 {
    ((r % 360.0) + 360.0) % 360.0
}

pub(super) fn flip(s: &mut Session, p: &Value) -> Result<Value> {
    let v = str_param(p, "axis").unwrap_or("horizontal").starts_with('v');
    edit_geometry(s, p, "shape.flip", |sh| {
        // PowerPoint greys Flip out for a SmartArt graphic (SmartArt Design > Right to Left mirrors it),
        // also inside a group: ungrouping would hand the flip to the graphic.
        let mut graphic = false;
        deckcraft_model::walk(std::slice::from_ref(&*sh), &mut |x, _| graphic |= x.diagram.is_some());
        if graphic {
            return Err(bad("shape.flip", "Flip is not available for a Diagram graphic; use `smartArt.layout` to change how it is laid out"));
        }
        if holds_table_or_chart(sh) {
            return Err(bad("shape.flip", NO_TURN));
        }
        if let Some(x) = sh.xfrm.as_mut() {
            if v {
                x.flip_v = !x.flip_v;
            } else {
                x.flip_h = !x.flip_h;
            }
            // `Xfrm::affine` flips first and rotates second; a true mirror also negates the rotation.
            x.rot = (360.0 - x.rot_norm()) % 360.0;
        }
        Ok(())
    })
}

#[cfg(test)]
mod size_position_tests {
    use serde_json::json;

    use crate::Session;
    use crate::tools::{Mods, PointerEvent, PointerKind, box_handles};

    fn deck() -> (Session, u32) {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 50.0, 200.0, 100.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        (s, id)
    }

    fn geom(s: &mut Session, id: u32) -> (f64, f64, f64, f64, f64) {
        let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
        let b = &v["box"];
        (b["x"].as_f64().unwrap(), b["y"].as_f64().unwrap(), b["w"].as_f64().unwrap(), b["h"].as_f64().unwrap(), b["rot"].as_f64().unwrap_or(0.0))
    }

    fn undos(s: &Session) -> usize {
        s.doc().unwrap().history.undo.len()
    }

    #[test]
    fn tables_and_charts_refuse_rotation_and_flip() {
        for (cmd, params) in [("insert.table", json!({"rows": 2, "cols": 2})), ("insert.chart", json!({"type": "column"}))] {
            let (mut s, rect) = deck();
            let id = s.execute(cmd, &params).unwrap()["id"].as_u64().unwrap() as u32;
            let refused = |s: &mut Session, target: u32| {
                let before = geom(s, target);
                let n = undos(s);
                for (edit, p) in [
                    ("shape.rotate", json!({"ids": [target], "deg": 30})),
                    ("shape.rotate", json!({"ids": [target], "by": 90})),
                    ("shape.flip", json!({"ids": [target]})),
                    ("shape.sizePosition", json!({"ids": [target], "rot": 30})),
                ] {
                    let err = s.execute(edit, &p).unwrap_err().to_string();
                    assert!(err.contains("cannot be rotated or flipped"), "{edit}: {err}");
                    assert_eq!(geom(s, target), before);
                    assert_eq!(undos(s), n);
                }
            };
            refused(&mut s, id);
            // The dialog sends the current rotation along with a new position.
            s.execute("shape.sizePosition", &json!({"ids": [id], "x": 12.0, "rot": 0.0})).unwrap();
            assert_eq!(geom(&mut s, id).0, 12.0);
            let group = s.execute("arrange.group", &json!({"ids": [rect, id]})).unwrap()["id"].as_u64().unwrap() as u32;
            refused(&mut s, group);
        }
    }

    #[test]
    fn refused_rotation_leaves_no_interaction_and_keeps_the_stored_angle_allowed() {
        for (cmd, params) in [("insert.table", json!({"rows": 2, "cols": 2})), ("insert.chart", json!({"type": "column"}))] {
            let (mut s, rect) = deck();
            let id = s.execute(cmd, &params).unwrap()["id"].as_u64().unwrap() as u32;
            let err = s.execute("shape.rotate", &json!({"ids": [id], "by": 30, "gesture": "move"})).unwrap_err().to_string();
            assert!(err.contains("cannot be rotated or flipped"), "{cmd}: {err}");
            assert!(s.doc().unwrap().interaction.is_none(), "{cmd}");
            // An interaction that was already open stays open.
            s.begin("Move");
            s.execute("shape.rotate", &json!({"ids": [id], "by": 30, "gesture": "move"})).unwrap_err();
            assert_eq!(s.doc().unwrap().interaction.as_ref().unwrap().label, "Move");
            s.cancel_drag();
            // A stored angle that a file may hold stays allowed when it is sent back.
            s.edit(|doc, sel| {
                let slide = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]);
                deckcraft_model::find_shape_mut(&mut slide.shapes, deckcraft_model::ShapeId(id)).unwrap().xfrm.as_mut().unwrap().rot = 0.1;
                Ok(())
            })
            .unwrap();
            s.execute("shape.sizePosition", &json!({"ids": [id], "x": 13.0, "rot": 0.1})).unwrap();
            s.execute("shape.rotate", &json!({"ids": [id], "deg": 0.1})).unwrap();
            let _ = rect;
        }
    }

    #[test]
    fn dragging_handles_neither_rotates_nor_flips_tables_and_charts() {
        for (cmd, params) in [("insert.table", json!({"rows": 2, "cols": 2})), ("insert.chart", json!({"type": "column"}))] {
            let (mut s, _) = deck();
            s.prefs.snap_to_grid = false;
            s.prefs.smart_guides = false;
            let id = s.execute(cmd, &params).unwrap()["id"].as_u64().unwrap() as u32;
            s.execute("edit.select", &json!({"ids": [id]})).unwrap();
            let xfrm = |s: &Session| s.doc().unwrap().shape(deckcraft_model::ShapeId(id)).unwrap().xfrm.unwrap();
            let ev = |kind, x: f64, y: f64| PointerEvent { kind, x, y, mods: Mods::default(), tol: 3.0, pressure: None };
            let before = xfrm(&s);
            let (sides, turn) = box_handles(&before);
            let err = s.pointer(ev(PointerKind::Down, turn.x, turn.y)).unwrap_err().to_string();
            assert!(err.contains("cannot be rotated or flipped"), "{cmd}: {err}");
            assert!(s.doc().unwrap().interaction.is_none());
            // The right edge dragged past the left one: the box moves across without a flip.
            let right = sides[3];
            s.pointer(ev(PointerKind::Down, right.x, right.y)).unwrap();
            s.pointer(ev(PointerKind::Drag, before.x - 50.0, right.y)).unwrap();
            s.pointer(ev(PointerKind::Up, before.x - 50.0, right.y)).unwrap();
            let after = xfrm(&s);
            assert!((after.w - 50.0).abs() < 1e-6, "{cmd}: {after:?}");
            assert!(!after.flip_h && !after.flip_v, "{cmd}: {after:?}");
        }
    }

    #[test]
    fn sets_position_size_and_rotation_in_one_undo() {
        let (mut s, id) = deck();
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({"x": 80.0, "y": 90.0, "w": 240.0, "h": 60.0, "rot": 370.0})).unwrap();
        assert_eq!(geom(&mut s, id), (80.0, 90.0, 240.0, 60.0, 10.0));
        assert_eq!(undos(&s), n + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Size and Position…");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 200.0, 100.0, 0.0));
    }

    /// A launcher that names its own targets (Camera Format ▸ Size on a mixed selection) opens the
    /// dialog for those, not for whatever else happens to be selected.
    #[test]
    fn the_dialog_opens_for_the_targets_the_caller_named() {
        let (mut s, id) = deck();
        let other =
            s.execute("shape.insert", &json!({"preset": "rect", "rect": [400.0, 50.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        s.execute("edit.select", &json!({"ids": [other, id]})).unwrap();
        s.execute("shape.sizePosition", &json!({"ids": [id], "lockAspect": true})).unwrap();
        match s.ui_requests.last() {
            Some(crate::UiRequest::Dialog { id: name, params }) => {
                assert_eq!(name, "sizePosition");
                assert_eq!(params["ids"], json!([id]), "the launcher's targets travel with the dialog");
                assert_eq!(params["x"].as_f64(), Some(40.0), "and the dialog shows the same shape");
                assert_eq!(params["lockAspect"], json!(true));
            }
            other => panic!("expected a dialog, got {other:?}"),
        }
        // Without `ids` the dialog still follows the selection.
        s.execute("shape.sizePosition", &json!({})).unwrap();
        match s.ui_requests.last() {
            Some(crate::UiRequest::Dialog { params, .. }) => assert_eq!(params["ids"], json!([other, id])),
            other => panic!("expected a dialog, got {other:?}"),
        }
    }

    #[test]
    fn lock_aspect_and_scale_share_one_step() {
        let (mut s, id) = deck();
        s.execute("shape.sizePosition", &json!({"w": 300.0, "lockAspect": true})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 300.0, 150.0, 0.0));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("shape.sizePosition", &json!({"h": 50.0, "lockAspect": true})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 100.0, 50.0, 0.0));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("shape.sizePosition", &json!({"scaleW": 25.0, "scaleH": 150.0})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 50.0, 150.0, 0.0));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("shape.sizePosition", &json!({"scaleH": 50.0, "lockAspect": true})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 100.0, 50.0, 0.0));
        // An explicit width wins over a scale on the same axis.
        s.execute("shape.sizePosition", &json!({"w": 80.0, "scaleW": 50.0})).unwrap();
        assert_eq!(geom(&mut s, id).2, 80.0);
    }

    #[test]
    fn partial_fields_leave_the_rest_and_a_repeat_does_not_undo() {
        let (mut s, id) = deck();
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({"y": 12.0, "rot": -90.0})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 12.0, 200.0, 100.0, 270.0));
        assert_eq!(undos(&s), n + 1);
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({"x": 40.0, "y": 12.0, "w": 200.0, "h": 100.0, "rot": 270.0})).unwrap();
        assert_eq!(undos(&s), n, "identical geometry is not an undo step");
    }

    #[test]
    fn no_fields_opens_the_dialog_without_editing() {
        let (mut s, id) = deck();
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 200.0, 100.0, 0.0));
        assert_eq!(undos(&s), n);
        let req = s.ui_requests.last().unwrap();
        match req {
            crate::UiRequest::Dialog { id, params } => {
                assert_eq!(id, "sizePosition");
                assert_eq!(params["w"], 200.0);
                assert_eq!(params["h"], 100.0);
                assert_eq!(params["x"], 40.0);
                assert_eq!(params["rot"], 0.0);
                assert_eq!(params["scaleW"], 100.0);
                assert_eq!(params["lockAspect"], false);
            }
            other => panic!("expected a dialog, got {other:?}"),
        }
    }

    #[test]
    fn bad_fields_do_not_edit() {
        let (mut s, id) = deck();
        let n = undos(&s);
        for p in [
            json!({"w": "wide"}),
            json!({"h": -5.0}),
            json!({"scaleW": 0.0}),
            json!({"x": 1e9}),
            json!({"rot": "spin"}),
            json!({"lockAspect": "yes"}),
        ] {
            let err = s.execute("shape.sizePosition", &p).unwrap_err();
            assert!(err.to_string().contains("sizePosition"), "{err}");
            assert_eq!(geom(&mut s, id), (40.0, 50.0, 200.0, 100.0, 0.0));
            assert_eq!(undos(&s), n);
        }
    }

    /// A percentage resize that reaches the size limit scales both sides by one factor: the
    /// target keeps the ratio the resize asked for instead of clamping each side on its own.
    #[test]
    fn a_percentage_resize_clamps_both_sides_by_one_factor() {
        let (mut s, _) = deck();
        let big = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 15000.0, 7500.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        s.execute("shape.sizePosition", &json!({"ids": [big], "scaleW": 200.0, "scaleH": 200.0})).unwrap();
        assert_eq!(geom(&mut s, big), (0.0, 0.0, 15840.0, 7920.0, 0.0), "the 2:1 ratio survives the upper limit");
    }

    /// Setting Width to 200 pt on opening widths of 1 and 2 pt becomes scaleW 20000%: the
    /// percentage limit accepts it and each target keeps its own opening width.
    #[test]
    fn a_large_valid_absolute_width_converts_to_a_percentage() {
        let (mut s, _) = deck();
        let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 1.0, 1.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        let b = s.execute("shape.insert", &json!({"preset": "rect", "rect": [50.0, 0.0, 2.0, 1.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        s.execute("shape.sizePosition", &json!({"ids": [a, b], "scaleW": 20000.0})).unwrap();
        assert_eq!(geom(&mut s, a).2, 200.0);
        assert_eq!(geom(&mut s, b).2, 400.0);
    }

    #[test]
    fn scale_is_per_shape_and_nothing_selected_is_disabled() {
        let (mut s, a) = deck();
        let b = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10.0, 10.0, 40.0, 80.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        s.execute("shape.sizePosition", &json!({"ids": [a, b], "scaleW": 200.0})).unwrap();
        assert_eq!(geom(&mut s, a).2, 400.0);
        assert_eq!(geom(&mut s, a).3, 100.0);
        assert_eq!(geom(&mut s, b).2, 80.0);
        assert_eq!(geom(&mut s, b).3, 80.0);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Size and Position…");
        s.execute("edit.select", &json!({"ids": []})).unwrap();
        let err = s.execute("shape.sizePosition", &json!({})).unwrap_err();
        assert!(err.to_string().contains("nothing selected"), "{err}");
    }

    /// A Cameo on a blank slide, selected: a square frame at (40, 50), 162 pt.
    fn cameo(s: &mut Session) -> u32 {
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("insert.cameo", &json!({"rect": [40.0, 50.0, 162.0, 162.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        id
    }

    #[test]
    fn a_cameo_sizes_with_its_aspect_locked_and_crops_without_moving() {
        let mut s = Session::with_new();
        let id = cameo(&mut s);
        s.execute("shape.resize", &json!({"h": 324.0, "lockAspect": true})).unwrap();
        let sized = geom(&mut s, id);
        assert_eq!(sized, (40.0, 50.0, 324.0, 324.0, 0.0));
        // Cropping writes the picture's `srcRect` and leaves the frame (the live bubble's
        // transform) exactly where it was.
        s.execute("picture.crop", &json!({"left": 0.1, "top": 0.05, "right": 0.2, "bottom": 0.0})).unwrap();
        assert_eq!(geom(&mut s, id), sized);
        let (crop, wanted) = {
            let st = s.doc().unwrap();
            let sh = st.shape(deckcraft_model::ShapeId(id)).unwrap();
            let deckcraft_model::ShapeKind::Picture { fill } = &sh.kind else { panic!("not a picture") };
            (fill.crop, [0.1, 0.05, 0.2, 0.0])
        };
        for (got, want) in crop.iter().zip(wanted) {
            assert!((got - want).abs() < 1e-6, "crop {crop:?}");
        }
        // Both round-trip through PPTX: the Crop Format tab's Size controls edit a Cameo.
        let back = deckcraft_pptx::import(&deckcraft_pptx::export(s.doc().unwrap().doc.as_ref()).unwrap()).unwrap();
        let mut found = None;
        for slide in &back.slides {
            deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
                if sh.is_cameo() {
                    found = Some(sh.clone());
                }
            });
        }
        let sh = found.expect("the Cameo survives the round trip");
        let deckcraft_model::ShapeKind::Picture { fill } = &sh.kind else { panic!("not a picture") };
        for (got, want) in fill.crop.iter().zip(wanted) {
            assert!((got - want).abs() < 1e-4, "round-tripped crop {:?}", fill.crop);
        }
        let x = sh.xfrm.expect("xfrm");
        assert!((x.x - 40.0).abs() < 1e-4 && (x.y - 50.0).abs() < 1e-4, "{x:?}");
        assert!((x.w - 324.0).abs() < 1e-4 && (x.h - 324.0).abs() < 1e-4, "{x:?}");
    }

    #[test]
    fn the_size_dialog_opens_locked_when_the_caller_asks() {
        let mut s = Session::with_new();
        cameo(&mut s);
        s.execute("shape.sizePosition", &json!({"lockAspect": true})).unwrap();
        match s.ui_requests.last().unwrap() {
            crate::UiRequest::Dialog { id, params } => {
                assert_eq!(id, "sizePosition");
                assert_eq!(params["lockAspect"], true);
            }
            other => panic!("expected a dialog, got {other:?}"),
        }
    }
}
