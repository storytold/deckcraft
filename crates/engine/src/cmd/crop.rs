//! Crop (Picture Format ▸ Size ▸ Crop), the way PowerPoint does it.
//!
//! A picture's `crop` fractions say which part of the image fills its box, so the whole image sits
//! at a rectangle of its own in the box's local points ([`image_rect`]). Cropping keeps that image
//! rectangle where it is on the slide and moves the box's edges over it: the visible part never
//! stretches. In crop mode ([`picture.cropMode`]) the box's edges are dragged with the crop
//! handles, the image is moved under the box by dragging it and scaled from its own corners.
//!
//! Everything here works in the box's local frame (before rotation and flips), so it holds for
//! rotated and flipped pictures alike. The image is placed as the renderer places it: the crop
//! applies to the box inset by the picture's stretch `fillRect` ([`stretch_inset`]). A tiled
//! picture ignores its crop when drawn, so none of this applies to it ([`croppable`]).

use deckcraft_geom::{Point, Rect, Xfrm};
use deckcraft_model::style::{PictureFill, PictureMode, crop_shows_enough, sane_crop};
use deckcraft_model::{Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, has_selection, id_param, str_param, targets, xfrm_of};
use crate::{Result, Session};

/// Smallest box or image side a crop gesture leaves, in points.
pub const MIN_SIDE: f64 = 1.0;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "picture.cropMode",
            "Crop",
            ["Picture Format", "Size", "Crop"],
            None,
            "{on?: bool (default: toggle), id?} — show the crop handles on one selected picture: drag them to crop, drag the picture to move it inside, its round handles to scale it (Shift on a corner crop handle keeps the box's proportions, Alt/Option crops the opposite side the same way); Enter, Escape, a double-click or a click elsewhere ends",
            has_one_picture,
            crop_mode
        ),
        cmd!(
            "picture.cropAspect",
            "Aspect Ratio",
            ["Picture Format", "Size", "Crop", "Aspect Ratio"],
            None,
            "{ratio: \"w:h\" (1:1, 2:3, 3:4, 3:5, 4:5, 3:2, 4:3, 5:3, 5:4, 16:9, 16:10…), ids?} — crop to that shape, as large as the picture allows, centred",
            has_picture,
            crop_aspect
        ),
        cmd!(
            "picture.cropFill",
            "Fill / Fit",
            ["Picture Format", "Size", "Crop"],
            None,
            "{mode?: fill|fit (default fill), ids?} — keep the box; fill: the picture covers it, fit: the whole picture shows inside it",
            has_picture,
            crop_fill
        ),
    ]
}

/// The stretch `fillRect` of a picture (left, top, right, bottom insets, as fractions of its box):
/// the renderer applies the crop to the box inset by it. `None` for a tiled picture, which is
/// drawn without its crop.
pub fn stretch_inset(pf: &PictureFill) -> Option<[f64; 4]> {
    match &pf.mode {
        PictureMode::Stretch { fill_rect } => Some(*fill_rect),
        PictureMode::Tile { .. } => None,
    }
}

/// Whether crop mode, Aspect Ratio and Fill / Fit work on `sh`: a picture that is stretched into
/// its box, not tiled.
pub fn croppable(sh: &Shape) -> bool {
    matches!(&sh.kind, ShapeKind::Picture { fill } if stretch_inset(fill).is_some())
}

/// Whether crop mode works on `sh`: a [`croppable`] picture the renderer draws in its box's own
/// frame. A turned or flipped one saved with `rotWithShape="0"` keeps to the slide's axes instead,
/// so the crop handles would not sit on what is drawn.
pub fn crops_in_place(sh: &Shape) -> bool {
    let turned = sh.xfrm.is_some_and(|x| x.rot != 0.0 || x.flip_h || x.flip_v);
    croppable(sh) && !matches!(&sh.kind, ShapeKind::Picture { fill } if fill.upright && turned)
}

/// Why nothing in `shapes` can be cropped, or `Ok` when one can.
fn check_croppable(shapes: &[&Shape]) -> std::result::Result<(), String> {
    if shapes.iter().any(|sh| croppable(sh)) {
        Ok(())
    } else if shapes.iter().any(|sh| matches!(sh.kind, ShapeKind::Picture { .. })) {
        Err("a tiled picture can't be cropped".into())
    } else {
        Err("select a picture".into())
    }
}

pub fn has_picture(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    match s.active() {
        Some(d) => check_croppable(&d.selected_shapes()),
        None => Err("select a picture".into()),
    }
}

const NOT_IN_PLACE: &str = "a picture that doesn't rotate with its shape can't be cropped with handles while turned or flipped";

/// Why crop mode can't work on `sh`, or `Ok` when it can: the one rule behind both the command's
/// enabled state and its run, so the button never offers what the command refuses.
fn check_crop_mode(st: &crate::DocState, sh: &Shape) -> std::result::Result<(), String> {
    check_croppable(&[sh])?;
    if !crops_in_place(sh) {
        return Err(NOT_IN_PLACE.into());
    }
    if sh.locked {
        return Err("the object is locked".into());
    }
    if !st.shapes().iter().any(|t| t.id == sh.id) {
        return Err("a picture in a group can't be cropped; ungroup it first".into());
    }
    Ok(())
}

/// Crop mode works on one unlocked picture on the slide itself: with anything else selected too it
/// is off.
pub fn has_one_picture(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let Some(st) = s.active() else { return Err("select one picture".into()) };
    match st.selected_shapes().as_slice() {
        [sh] => check_crop_mode(st, sh),
        _ => Err("select one picture".into()),
    }
}

/// The rectangle of a `w`×`h` box the image is stretched into: the box inset by `inset`.
fn inner(w: f64, h: f64, inset: [f64; 4]) -> Rect {
    let [l, t, r, b] = inset;
    Rect::new(l * w, t * h, w - r * w, h - b * h)
}

/// The whole image in the box's local points (`w`×`h` box, stretch `inset` and `crop` = left,
/// top, right, bottom), where the renderer draws it ([`deckcraft_render::stretch_dest`]). A crop
/// that shows nothing of the image (from an older file) is taken as its [`sane_crop`], so such a
/// picture can still be cropped back.
pub fn image_rect(w: f64, h: f64, inset: [f64; 4], crop: [f64; 4]) -> Option<Rect> {
    let i = inner(w, h, inset);
    if !(i.width() > 1e-6 && i.height() > 1e-6) {
        return None;
    }
    let r = deckcraft_render::stretch_dest(Rect::new(0.0, 0.0, w, h), inset, sane_crop(crop));
    (r.x0.is_finite() && r.y0.is_finite() && r.x1.is_finite() && r.y1.is_finite()).then_some(r)
}

/// The crop fractions that put the image at `img` in a `w`×`h` box with stretch `inset` (inverse
/// of [`image_rect`]).
pub fn crop_of(w: f64, h: f64, inset: [f64; 4], img: Rect) -> Option<[f64; 4]> {
    let (iw, ih) = (img.width(), img.height());
    if !(iw > 1e-6 && ih > 1e-6) {
        return None;
    }
    let i = inner(w, h, inset);
    let c = [(i.x0 - img.x0) / iw, (i.y0 - img.y0) / ih, (img.x1 - i.x1) / iw, (img.y1 - i.y1) / ih];
    c.iter().all(|v| v.is_finite()).then_some(c)
}

/// The box (in the same local points) whose `inset` rectangle is `window`.
fn frame_around(inset: [f64; 4], window: Rect) -> Option<Rect> {
    let [l, t, r, b] = inset;
    let (sx, sy) = (1.0 - l - r, 1.0 - t - b);
    if !(sx > 1e-6 && sy > 1e-6) {
        return None;
    }
    let (w, h) = (window.width() / sx, window.height() / sy);
    let (x0, y0) = (window.x0 - l * w, window.y0 - t * h);
    Some(Rect::new(x0, y0, x0 + w, y0 + h))
}

/// The box that shows local rectangle `f` of box `orig` in place on the slide (rotation and flips
/// kept). Points of `orig`'s frame at `q` are at `q - f.origin()` in the new one.
pub fn frame_xfrm(orig: &Xfrm, f: Rect) -> Xfrm {
    let c = orig.affine() * f.center();
    let (w, h) = (f.width(), f.height());
    Xfrm { x: c.x - w / 2.0, y: c.y - h / 2.0, w, h, ..*orig }
}

/// Handle positions of a local rectangle, in the order of box handles: NW, N, NE, E, SE, S, SW, W.
pub fn rect_handles(r: Rect) -> [Point; 8] {
    let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
    [
        Point::new(r.x0, r.y0),
        Point::new(cx, r.y0),
        Point::new(r.x1, r.y0),
        Point::new(r.x1, cy),
        Point::new(r.x1, r.y1),
        Point::new(cx, r.y1),
        Point::new(r.x0, r.y1),
        Point::new(r.x0, cy),
    ]
}

/// Which sides a handle moves: (left, top, right, bottom).
fn sides(handle: u8) -> [bool; 4] {
    match handle {
        0 => [true, true, false, false],
        1 => [false, true, false, false],
        2 => [false, true, true, false],
        3 => [false, false, true, false],
        4 => [false, false, true, true],
        5 => [false, false, false, true],
        6 => [true, false, false, true],
        _ => [true, false, false, false],
    }
}

/// Crop handle `handle` of a `w`×`h` box dragged by local `d`: the new frame (orig's local points).
pub fn drag_frame(w: f64, h: f64, handle: u8, d: deckcraft_geom::Vec2) -> Rect {
    let [l, t, r, b] = sides(handle);
    let mut x0 = if l { d.x } else { 0.0 };
    let mut y0 = if t { d.y } else { 0.0 };
    let mut x1 = if r { w + d.x } else { w };
    let mut y1 = if b { h + d.y } else { h };
    if l {
        x0 = x0.min(x1 - MIN_SIDE);
    } else if r {
        x1 = x1.max(x0 + MIN_SIDE);
    }
    if t {
        y0 = y0.min(y1 - MIN_SIDE);
    } else if b {
        y1 = y1.max(y0 + MIN_SIDE);
    }
    Rect::new(x0, y0, x1, y1)
}

/// [`drag_frame`] with the modifier keys: `keep` holds the box's proportions on a corner, and
/// `centred` moves the opposite side the other way by as much.
pub fn drag_frame_with(w: f64, h: f64, handle: u8, d: deckcraft_geom::Vec2, keep: bool, centred: bool) -> Rect {
    let [l, t, r, b] = sides(handle);
    let keep = keep && (l || r) && (t || b);
    let f = if keep { drag_image(Rect::new(0.0, 0.0, w, h), handle, d, false) } else { drag_frame(w, h, handle, d) };
    if !centred {
        return f;
    }
    // Both sides move by what the dragged one did; the centre stays.
    let (mut nw, mut nh) = (2.0 * f.width() - w, 2.0 * f.height() - h);
    if keep {
        let k = (nw / w).max(MIN_SIDE / w.min(h).max(1e-9));
        (nw, nh) = (w * k, h * k);
    } else {
        nw = nw.max(MIN_SIDE);
        nh = nh.max(MIN_SIDE);
    }
    Rect::new((w - nw) / 2.0, (h - nh) / 2.0, (w + nw) / 2.0, (h + nh) / 2.0)
}

/// The image's own handle `handle` dragged by local `d`, the opposite side staying put. Corners
/// keep the picture's proportions (`free` lets them go); sides stretch one way.
pub fn drag_image(img: Rect, handle: u8, d: deckcraft_geom::Vec2, free: bool) -> Rect {
    let [l, t, r, b] = sides(handle);
    let corner = (l || r) && (t || b);
    if corner && !free {
        let anchor = Point::new(if l { img.x1 } else { img.x0 }, if t { img.y1 } else { img.y0 });
        let from = Point::new(if l { img.x0 } else { img.x1 }, if t { img.y0 } else { img.y1 });
        let diag = from - anchor;
        let len2 = diag.hypot2();
        if len2 <= 1e-9 {
            return img;
        }
        let min = MIN_SIDE / img.width().min(img.height()).max(1e-9);
        let s = ((from + d - anchor).dot(diag) / len2).max(min);
        let to = anchor + diag * s;
        return Rect::from_points(anchor, to);
    }
    let mut n = img;
    if l {
        n.x0 = (img.x0 + d.x).min(img.x1 - MIN_SIDE);
    }
    if r {
        n.x1 = (img.x1 + d.x).max(img.x0 + MIN_SIDE);
    }
    if t {
        n.y0 = (img.y0 + d.y).min(img.y1 - MIN_SIDE);
    }
    if b {
        n.y1 = (img.y1 + d.y).max(img.y0 + MIN_SIDE);
    }
    n
}

/// Keep a snapped image corner on its original aspect ratio, with the opposite corner fixed.
/// Prefer the smaller relative snap correction when both axes found guides.
pub fn proportional_corner(image: Rect, snapped: Rect, handle: u8) -> Rect {
    let dx = (snapped.width() - image.width()).abs();
    let dy = (snapped.height() - image.height()).abs();
    let scale = if dx > 1e-9 && (dy <= 1e-9 || dx / image.width() <= dy / image.height()) {
        snapped.width() / image.width()
    } else {
        snapped.height() / image.height()
    };
    let w = image.width() * scale;
    let h = image.height() * scale;
    let [left, top, ..] = sides(handle);
    let x0 = if left { image.x1 - w } else { image.x0 };
    let y0 = if top { image.y1 - h } else { image.y0 };
    Rect::new(x0, y0, x0 + w, y0 + h)
}

/// The one picture crop mode works on: given by `id` or the one selected, on the slide itself.
fn crop_target(s: &Session, p: &Value, cmd: &str) -> Result<ShapeId> {
    let st = s.doc()?;
    let id = match id_param(p, "id", cmd)? {
        Some(i) => i,
        None => match st.selection.shapes.as_slice() {
            [one] => *one,
            _ => return Err(bad(cmd, "select one picture")),
        },
    };
    let sh = st.shape(id).ok_or_else(|| bad(cmd, "no such shape"))?;
    check_crop_mode(st, sh).map_err(|why| bad(cmd, why))?;
    Ok(id)
}

fn crop_mode(s: &mut Session, p: &Value) -> Result<Value> {
    let on = p.get("on").and_then(Value::as_bool).unwrap_or_else(|| s.active().and_then(|st| s.tool.cropping(st)).is_none());
    if !on {
        s.exit_crop();
        return Ok(json!({"cropping": Value::Null}));
    }
    let id = crop_target(s, p, "picture.cropMode")?;
    enter_crop(s, id)?;
    Ok(json!({"cropping": id.0}))
}

fn enter_crop(s: &mut Session, id: ShapeId) -> Result<()> {
    s.select(|_, sel| {
        sel.shapes = vec![id];
        sel.text = None;
        sel.cells = None;
    })?;
    s.tool.edit_points = None;
    s.tool.edit_vertex = None;
    s.tool.crop = Some(id);
    Ok(())
}

/// Each target picture's box (slide points), stretch inset (`None` when tiled) and crop, before
/// the change.
type Target = (ShapeId, Xfrm, Option<[f64; 4]>, [f64; 4]);
fn pictures(s: &Session, p: &Value) -> Result<Vec<Target>> {
    let ids = targets(s, p)?;
    let st = s.doc()?;
    Ok(ids
        .iter()
        .filter_map(|id| {
            let sh = st.shape(*id)?;
            match &sh.kind {
                ShapeKind::Picture { fill } if !sh.locked => Some((*id, xfrm_of(&st.doc, &st.selection, sh), stretch_inset(fill), fill.crop)),
                _ => None,
            }
        })
        .collect())
}

/// Store a new box and crop on each picture (`None` leaves the box). Nothing is stored if any crop
/// would leave less than a sliver of its picture ([`crop_shows_enough`]).
pub(crate) fn store(s: &mut Session, cmd: &str, items: &[(ShapeId, Option<Xfrm>, [f64; 4])]) -> Result<Value> {
    if items.iter().any(|(_, _, c)| !crop_shows_enough(*c)) {
        return Err(bad(cmd, "the crop leaves too little of the picture showing"));
    }
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad(cmd, "no slide"))?;
        for (id, x, c) in items {
            if let Some(sh) = deckcraft_model::find_shape_mut(list, *id) {
                if let Some(x) = x {
                    sh.xfrm = Some(*x);
                }
                if let ShapeKind::Picture { fill } = &mut sh.kind {
                    fill.crop = *c;
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({"cropped": items.len()}))
}

/// `picture.crop` with the frame following the crop (PowerPoint): the image keeps its size and
/// place and the box shrinks or grows over it. A tiled picture, drawn without its crop, keeps its
/// box and only stores the values.
pub(crate) fn crop_keeping_scale(s: &mut Session, p: &Value, want: [Option<f64>; 4]) -> Result<Value> {
    let mut out = vec![];
    for (id, x, inset, old) in pictures(s, p)? {
        // A crop that showed nothing (from a file) is first made one that shows some, as the
        // image rectangle below takes it.
        let mut c = if inset.is_some() { sane_crop(old) } else { old };
        for (slot, v) in c.iter_mut().zip(want) {
            if let Some(v) = v.filter(|v| v.is_finite()) {
                *slot = v.clamp(-10.0, 0.95);
            }
        }
        // Keep at least a sliver showing either way (`store` checks again).
        if !crop_shows_enough(c) {
            return Err(bad("picture.crop", "the crop leaves nothing of the picture"));
        }
        let Some(inset) = inset else {
            out.push((id, None, c));
            continue;
        };
        let Some(img) = image_rect(x.w, x.h, inset, old) else { continue };
        let (iw, ih) = (img.width(), img.height());
        // The part of the image the new crop shows fills the box's inset rectangle.
        let window = Rect::new(img.x0 + c[0] * iw, img.y0 + c[1] * ih, img.x1 - c[2] * iw, img.y1 - c[3] * ih);
        let Some(f) = frame_around(inset, window) else { continue };
        out.push((id, Some(frame_xfrm(&x, f)), c));
    }
    store(s, "picture.crop", &out)
}

fn parse_ratio(v: &Value) -> Option<f64> {
    let r = match v {
        Value::String(t) => {
            let (a, b) = t.split_once([':', '/', 'x'])?;
            a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?
        }
        Value::Array(a) => a.first()?.as_f64()? / a.get(1)?.as_f64()?,
        _ => v.as_f64()?,
    };
    (r.is_finite() && (0.01..=100.0).contains(&r)).then_some(r)
}

fn crop_aspect(s: &mut Session, p: &Value) -> Result<Value> {
    let ratio = p.get("ratio").and_then(parse_ratio).ok_or_else(|| bad("picture.cropAspect", "ratio must be like \"16:9\""))?;
    let mut out = vec![];
    // Tiled pictures are left alone: they are drawn without their crop.
    for (id, x, inset, c) in pictures(s, p)? {
        let Some(inset) = inset else { continue };
        let Some(img) = image_rect(x.w, x.h, inset, c) else { continue };
        // The largest box of that shape whose inset rectangle (what shows the image) fits inside
        // the picture, centred on it.
        let [l, t, r, b] = inset;
        let (sx, sy) = (1.0 - l - r, 1.0 - t - b);
        if !(sx > 1e-6 && sy > 1e-6) {
            continue;
        }
        let (iw, ih) = (img.width(), img.height());
        let w = (iw / sx).min(ih / sy * ratio);
        let (ww, wh) = (w * sx, w / ratio * sy);
        let ctr = img.center();
        let window = Rect::new(ctr.x - ww / 2.0, ctr.y - wh / 2.0, ctr.x + ww / 2.0, ctr.y + wh / 2.0);
        let Some(f) = frame_around(inset, window) else { continue };
        let Some(nc) = crop_of(f.width(), f.height(), inset, img - f.origin().to_vec2()) else { continue };
        out.push((id, Some(frame_xfrm(&x, f)), nc));
    }
    let r = store(s, "picture.cropAspect", &out)?;
    // Then straight into crop mode to adjust it, as PowerPoint does.
    if let [(id, ..)] = out.as_slice()
        && s.doc()?.shapes().iter().any(|sh| sh.id == *id && crops_in_place(sh))
    {
        enter_crop(s, *id)?;
    }
    Ok(r)
}

fn crop_fill(s: &mut Session, p: &Value) -> Result<Value> {
    let fit = match str_param(p, "mode").unwrap_or("fill") {
        "fill" => false,
        "fit" => true,
        m => return Err(bad("picture.cropFill", format!("mode {m:?} is not fill or fit"))),
    };
    let mut out = vec![];
    for (id, x, inset, c) in pictures(s, p)? {
        let Some(inset) = inset else { continue };
        let Some(img) = image_rect(x.w, x.h, inset, c) else { continue };
        // Fill/Fit targets the whole frame; crop_of inverts fillRect so the renderer still
        // places the whole image there. Aspect Ratio instead fits the inset rectangle.
        let (kx, ky) = (x.w / img.width(), x.h / img.height());
        let k = if fit { kx.min(ky) } else { kx.max(ky) };
        let (w, h) = (img.width() * k, img.height() * k);
        let (x0, y0) = ((x.w - w) / 2.0, (x.h - h) / 2.0);
        let Some(nc) = crop_of(x.w, x.h, inset, Rect::new(x0, y0, x0 + w, y0 + h)) else { continue };
        out.push((id, None, nc));
    }
    store(s, "picture.cropFill", &out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_geom::Vec2;

    #[test]
    fn image_rect_and_crop_of_round_trip() {
        let c = [0.1, 0.2, 0.3, 0.05];
        let img = image_rect(60.0, 75.0, [0.0; 4], c).unwrap();
        assert!((img.width() - 100.0).abs() < 1e-9 && (img.height() - 100.0).abs() < 1e-9);
        let back = crop_of(60.0, 75.0, [0.0; 4], img).unwrap();
        for (a, b) in back.iter().zip(c) {
            assert!((a - b).abs() < 1e-9);
        }
        // A crop that shows nothing is read as one showing a sliver: 1% of the image fills the box.
        let img = image_rect(10.0, 10.0, [0.0; 4], [0.5, 0.0, 0.5, 0.0]).unwrap();
        assert!((img.width() - 1000.0).abs() < 1e-6 && (img.x0 + 495.0).abs() < 1e-6, "{img:?}");
        assert!(image_rect(f64::NAN, 10.0, [0.0; 4], [0.0; 4]).is_none());
    }

    #[test]
    fn image_rect_follows_the_stretch_fill_rect_as_drawn() {
        // A 100 × 80 box inset 10% left, 20% top, 30% right, 5% bottom: the crop applies to the
        // 60 × 60 rectangle at (10, 16), exactly where the renderer puts the image.
        let (w, h, inset, c) = (100.0, 80.0, [0.1, 0.2, 0.3, 0.05], [0.25, 0.0, 0.25, 0.5]);
        let img = image_rect(w, h, inset, c).unwrap();
        let drawn = deckcraft_render::stretch_dest(Rect::new(0.0, 0.0, w, h), inset, c);
        assert!((img.x0 - drawn.x0).abs() < 1e-9 && (img.y0 - drawn.y0).abs() < 1e-9, "{img:?} vs {drawn:?}");
        assert!((img.x1 - drawn.x1).abs() < 1e-9 && (img.y1 - drawn.y1).abs() < 1e-9, "{img:?} vs {drawn:?}");
        assert!((img.x0 + 20.0).abs() < 1e-9 && (img.width() - 120.0).abs() < 1e-9 && (img.height() - 120.0).abs() < 1e-9, "{img:?}");
        let back = crop_of(w, h, inset, img).unwrap();
        assert!(back.iter().zip(c).all(|(a, b)| (a - b).abs() < 1e-9), "{back:?}");
        // The box around a window keeps the window as its inset rectangle.
        let f = frame_around(inset, Rect::new(10.0, 16.0, 70.0, 76.0)).unwrap();
        assert!(f.x0.abs() < 1e-9 && f.y0.abs() < 1e-9 && (f.width() - w).abs() < 1e-9 && (f.height() - h).abs() < 1e-9, "{f:?}");
        // An inset that leaves no room has no image rectangle.
        assert!(image_rect(w, h, [0.6, 0.0, 0.4, 0.0], [0.0; 4]).is_none());
    }

    #[test]
    fn frame_handles_keep_a_minimum_size() {
        let f = drag_frame(100.0, 50.0, 3, Vec2::new(-500.0, 0.0));
        assert!((f.width() - MIN_SIDE).abs() < 1e-9);
        let f = drag_frame(100.0, 50.0, 0, Vec2::new(10.0, 5.0));
        assert_eq!((f.x0, f.y0, f.x1, f.y1), (10.0, 5.0, 100.0, 50.0));
    }

    #[test]
    fn frame_corners_keep_proportions_and_crop_about_the_centre() {
        let near = |f: Rect, want: [f64; 4]| [f.x0, f.y0, f.x1, f.y1].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9);
        let d = Vec2::new(-20.0, -10.0);
        assert!(near(drag_frame_with(100.0, 50.0, 4, d, true, false), [0.0, 0.0, 80.0, 40.0]));
        assert!(near(drag_frame_with(100.0, 50.0, 4, d, true, true), [20.0, 10.0, 80.0, 40.0]));
        assert!(near(drag_frame_with(100.0, 50.0, 3, Vec2::new(-20.0, 5.0), false, true), [20.0, 0.0, 80.0, 50.0]));
        // Shift does nothing on a side, and neither key takes the box below its minimum.
        assert!(near(drag_frame_with(100.0, 50.0, 3, Vec2::new(-20.0, 5.0), true, false), [0.0, 0.0, 80.0, 50.0]));
        let f = drag_frame_with(100.0, 50.0, 0, Vec2::new(500.0, 500.0), true, true);
        assert!(f.height() >= MIN_SIDE - 1e-9 && (f.width() / f.height() - 2.0).abs() < 1e-9, "{f:?}");
    }

    #[test]
    fn image_corners_keep_proportions() {
        let img = Rect::new(0.0, 0.0, 200.0, 100.0);
        let n = drag_image(img, 4, Vec2::new(200.0, 0.0), false);
        assert!((n.width() / n.height() - 2.0).abs() < 1e-9);
        assert_eq!((n.x0, n.y0), (0.0, 0.0));
        let n = drag_image(img, 3, Vec2::new(50.0, 0.0), false);
        assert_eq!((n.width(), n.height()), (250.0, 100.0));
    }

    #[test]
    fn ratios_parse() {
        assert!((parse_ratio(&json!("16:9")).unwrap() - 16.0 / 9.0).abs() < 1e-12);
        assert_eq!(parse_ratio(&json!([4, 3])), Some(4.0 / 3.0));
        assert!(parse_ratio(&json!("0:3")).is_none());
        assert!(parse_ratio(&json!("a:b")).is_none());
    }
}
