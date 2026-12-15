use std::collections::HashMap;

use super::{
    NO_ID_SPACE, Result, Session, Value, bad, bool_or, bool_param, edit_geometry, edit_shapes, f64_param, json, require_any, targets, xfrm_of,
};

pub(super) fn crop(s: &mut Session, p: &Value) -> Result<Value> {
    let c = [f64_param(p, "left"), f64_param(p, "top"), f64_param(p, "right"), f64_param(p, "bottom")];
    edit_geometry(s, p, "picture.crop", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            for (i, v) in c.iter().enumerate() {
                if let (Some(v), Some(slot)) = (v, fill.crop.get_mut(i)) {
                    *slot = v.clamp(-10.0, 0.95);
                }
            }
        }
        Ok(())
    })
}

pub(super) fn picture_adjust(s: &mut Session, p: &Value) -> Result<Value> {
    require_any(p, "picture.adjust", &["brightness", "contrast", "saturation", "grayscale", "transparency", "reset"])?;
    edit_shapes(s, p, "picture.adjust", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            let a = &mut fill.adjust;
            if bool_or(p, "reset", false) {
                *a = Default::default();
            }
            if let Some(v) = f64_param(p, "brightness") {
                a.brightness = v.clamp(-1.0, 1.0);
            }
            if let Some(v) = f64_param(p, "contrast") {
                a.contrast = v.clamp(-1.0, 1.0);
            }
            if let Some(v) = f64_param(p, "saturation") {
                a.saturation = Some(v.clamp(0.0, 4.0));
            }
            if let Some(v) = bool_param(p, "grayscale") {
                a.grayscale = v;
            }
            if let Some(v) = f64_param(p, "transparency") {
                fill.alpha = Some((1.0 - v).clamp(0.0, 1.0));
            }
        }
        Ok(())
    })
}

pub(super) fn picture_reset(s: &mut Session, p: &Value) -> Result<Value> {
    edit_shapes(s, p, "picture.reset", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            fill.adjust = Default::default();
            fill.crop = [0.0; 4];
            fill.alpha = None;
            if let Some(a) = fill.artistic.take() {
                fill.media = a.original;
            }
        }
        sh.effects = None;
        sh.line = None;
        Ok(())
    })
}

fn find_shape(shapes: &[deckcraft_model::Shape], id: deckcraft_model::ShapeId) -> Option<deckcraft_model::Shape> {
    fn rec(shapes: &[deckcraft_model::Shape], id: deckcraft_model::ShapeId) -> Option<deckcraft_model::Shape> {
        for shape in shapes {
            if shape.id == id {
                return Some(shape.clone());
            }
            if let deckcraft_model::ShapeKind::Group { children, .. } = &shape.kind
                && let Some(found) = rec(children, id)
            {
                return Some(found);
            }
        }
        None
    }
    rec(shapes, id)
}

fn slide_picture_axes(doc: &deckcraft_model::Presentation, sel: &crate::Selection, shape: &deckcraft_model::Shape) -> Option<(f64, f64)> {
    let local = shape.xfrm.unwrap_or_else(|| xfrm_of(doc, sel, shape));
    let mut affine = local.affine();
    let shapes = crate::cmd::current_shapes(doc, sel)?;
    let mut id = shape.id;
    let mut parent_count = 0usize;
    loop {
        let Some(Some(parent_id)) = deckcraft_model::parent_of(shapes, id) else { break };
        let parent = find_shape(shapes, parent_id)?;
        let deckcraft_model::ShapeKind::Group { child, .. } = &parent.kind else { break };
        let parent_xfrm = parent.xfrm.unwrap_or_else(|| xfrm_of(doc, sel, &parent));
        let group_affine =
            deckcraft_geom::group_child_affine(&parent_xfrm, deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h));
        affine = group_affine * affine;
        id = parent_id;
        parent_count += 1;
    }
    let origin = affine * deckcraft_geom::Point::new(0.0, 0.0);
    let width_end = affine * deckcraft_geom::Point::new(local.w, 0.0);
    let height_end = affine * deckcraft_geom::Point::new(0.0, local.h);
    let width_axis = (width_end.x - origin.x).hypot(width_end.y - origin.y);
    let height_axis = (height_end.x - origin.x).hypot(height_end.y - origin.y);
    let y_scale = if local.h.abs() > 1e-9 {
        height_axis / local.h.abs()
    } else if parent_count == 0 {
        1.0
    } else {
        0.0
    };
    (width_axis.is_finite() && width_axis > 0.0 && y_scale.is_finite()).then_some((width_axis, y_scale))
}

pub(super) fn picture_change(s: &mut Session, p: &Value) -> Result<Value> {
    let (name, bytes) = crate::cmd::insert::media_bytes(p, "picture.change")?;
    let replacement = if craft_metafile::is_metafile(&bytes)
        && let Ok(pic) = craft_metafile::parse(&bytes)
        && pic.has_size()
        && pic.width > 0.0
        && pic.height > 0.0
    {
        Some((f64::from(pic.width), f64::from(pic.height)))
    } else {
        image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .filter(|(w, h)| *w > 0 && *h > 0)
            .map(|(w, h)| (w as f64, h as f64))
    };
    let effective: HashMap<deckcraft_model::ShapeId, (f64, f64)> = {
        let ids = targets(s, p)?;
        let st = s.doc()?;
        ids.into_iter()
            .filter_map(|id| {
                st.shape(id).and_then(|shape| match &shape.kind {
                    deckcraft_model::ShapeKind::Picture { .. } if !shape.locked => {
                        slide_picture_axes(&st.doc, &st.selection, shape).map(|(width_axis, y_scale)| (id, (width_axis, y_scale)))
                    }
                    _ => None,
                })
            })
            .collect()
    };
    if let Some((pw, ph)) = replacement {
        for (width_axis, y_scale) in effective.values() {
            if pw.is_finite() && ph.is_finite() && pw > 0.0 && ph > 0.0 {
                if !y_scale.is_finite() || *y_scale <= 0.0 {
                    return Err(bad("picture.change", "replacement height is not representable"));
                }
                let slide_height = width_axis * ph / pw;
                let stored_height = slide_height / *y_scale;
                if !stored_height.is_finite() || stored_height <= 0.0 {
                    return Err(bad("picture.change", "replacement height is not representable"));
                }
                if stored_height > 15_840.0 {
                    return Err(bad("picture.change", "replacement height exceeds the maximum shape size"));
                }
            }
        }
    }
    let ct = crate::cmd::insert::content_type(&name, &bytes);
    let media = s.edit(|doc, _| doc.add_media(&name, ct, bytes).ok_or_else(|| bad("picture.change", NO_ID_SPACE)))?;
    edit_shapes(s, p, "picture.change", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            fill.media = media;
            fill.crop = [0.0; 4];
            fill.artistic = None;
            if !sh.locked
                && let Some((pw, ph)) = replacement
            {
                if pw.is_finite()
                    && ph.is_finite()
                    && pw > 0.0
                    && ph > 0.0
                    && let Some((width_axis, y_scale)) = effective.get(&sh.id)
                {
                    if !y_scale.is_finite() || *y_scale <= 0.0 {
                        return Err(bad("picture.change", "replacement height is not representable"));
                    }
                    let slide_height = width_axis * ph / pw;
                    let effective_height = slide_height / *y_scale;
                    if !effective_height.is_finite() || effective_height <= 0.0 {
                        return Err(bad("picture.change", "replacement height is not representable"));
                    }
                    if effective_height > 15_840.0 {
                        return Err(bad("picture.change", "replacement height exceeds the maximum shape size"));
                    }
                    if effective_height.is_finite()
                        && effective_height > 0.0
                        && let Some(xfrm) = sh.xfrm.as_mut()
                    {
                        if effective_height.is_finite() && effective_height > 0.0 && effective_height <= 15_840.0 {
                            xfrm.h = effective_height.copysign(xfrm.h);
                        }
                    }
                }
            }
        }
        Ok(())
    })
}

pub(super) fn media_options(s: &mut Session, p: &Value) -> Result<Value> {
    edit_shapes(s, p, "media.options", |sh| {
        if let deckcraft_model::ShapeKind::Media(m) = &mut sh.kind {
            if let Some(v) = bool_param(p, "autoplay") {
                m.autoplay = v;
            }
            if let Some(v) = bool_param(p, "loop") {
                m.loop_play = v;
            }
            if let Some(v) = bool_param(p, "rewind") {
                m.rewind = v;
            }
            if let Some(v) = bool_param(p, "acrossSlides") {
                m.play_across_slides = v;
            }
            if let Some(v) = bool_param(p, "hide") {
                m.hide_while_not_playing = v;
            }
            if let Some(v) = bool_param(p, "fullScreen") {
                m.full_screen = v;
            }
            if let Some(v) = f64_param(p, "volume") {
                m.volume = v.clamp(0.0, 1.0);
            }
            let ms = |k: &str| p.get(k).and_then(Value::as_u64).map(|v| v.min(u32::MAX as u64) as u32);
            if let Some(v) = ms("trimStart") {
                m.trim_start_ms = v;
            }
            if let Some(v) = ms("trimEnd") {
                m.trim_end_ms = v;
            }
            if let Some(v) = ms("fadeIn") {
                m.fade_in_ms = v;
            }
            if let Some(v) = ms("fadeOut") {
                m.fade_out_ms = v;
            }
        }
        Ok(())
    })?;
    Ok(json!({}))
}
