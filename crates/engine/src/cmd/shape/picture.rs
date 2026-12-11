use std::path::Path;

use super::{NO_ID_SPACE, Result, Session, Value, bad, bool_or, bool_param, edit_geometry, edit_shapes, f64_param, json, require_any, targets};

pub(super) fn crop(s: &mut Session, p: &Value) -> Result<Value> {
    let c = [f64_param(p, "left"), f64_param(p, "top"), f64_param(p, "right"), f64_param(p, "bottom")];
    edit_geometry(s, p, "picture.crop", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            for (i, v) in c.iter().enumerate() {
                if let (Some(v), Some(slot)) = (v, fill.crop.get_mut(i)) {
                    *slot = *v;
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

pub(super) fn picture_change(s: &mut Session, p: &Value) -> Result<Value> {
    let (name, bytes) = crate::cmd::insert::media_bytes(p, "picture.change")?;
    let ct = crate::cmd::insert::content_type(&name, &bytes);
    let media = s.edit(|doc, _| doc.add_media(&name, ct, bytes).ok_or_else(|| bad("picture.change", NO_ID_SPACE)))?;
    edit_shapes(s, p, "picture.change", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            fill.media = media;
            fill.crop = [0.0; 4];
            fill.artistic = None;
        }
        Ok(())
    })
}

/// Export the selected picture itself, not the slide or any comment/text drawn with it.
/// Crop, picture adjustments and horizontal/vertical flips are baked into the PNG; shape
/// rotation and slide comments remain outside the exported image.
pub(super) fn picture_save_as(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    if ids.len() != 1 {
        return Err(bad("picture.saveAs", "select exactly one picture"));
    }
    let st = s.doc()?;
    let shape = st.shape(ids[0]).ok_or_else(|| bad("picture.saveAs", "no such picture"))?;
    let deckcraft_model::ShapeKind::Picture { fill } = &shape.kind else {
        return Err(bad("picture.saveAs", "select a picture"));
    };
    let media = st.doc.media(fill.media).ok_or_else(|| bad("picture.saveAs", "the picture media is missing"))?;
    let want = 8192.0_f64;
    let pm = deckcraft_render::decode_for(&media.data, want, &fill.adjust).ok_or_else(|| bad("picture.saveAs", "the picture can't be read"))?;
    let sw = pm.width() as usize;
    let sh = pm.height() as usize;
    if sw == 0 || sh == 0 {
        return Err(bad("picture.saveAs", "the picture is empty"));
    }

    let [left, top, right, bottom] = fill.crop.map(|v| if v.is_finite() { v } else { 0.0 });
    if 1.0 - left - right <= 1e-9 || 1.0 - top - bottom <= 1e-9 {
        return Err(bad("picture.saveAs", "the visible crop is empty"));
    }
    let pad = |crop: f64, source: usize| -> Result<usize> {
        if crop >= 0.0 {
            return Ok(0);
        }
        let amount = (-crop * source as f64).round();
        if !amount.is_finite() || amount > deckcraft_render::MAX_SIDE as f64 {
            return Err(bad("picture.saveAs", "the exported picture is too large"));
        }
        Ok(amount.max(0.0) as usize)
    };
    let left_pad = pad(left, sw)?;
    let right_pad = pad(right, sw)?;
    let top_pad = pad(top, sh)?;
    let bottom_pad = pad(bottom, sh)?;
    let left_px = if left > 0.0 { (left * sw as f64).floor().clamp(0.0, sw as f64) as usize } else { 0 };
    let right_px = if right > 0.0 { ((1.0 - right) * sw as f64).ceil().clamp(left_px as f64, sw as f64) as usize } else { sw };
    let top_px = if top > 0.0 { (top * sh as f64).floor().clamp(0.0, sh as f64) as usize } else { 0 };
    let bottom_px = if bottom > 0.0 { ((1.0 - bottom) * sh as f64).ceil().clamp(top_px as f64, sh as f64) as usize } else { sh };
    let source_w = right_px.saturating_sub(left_px);
    let source_h = bottom_px.saturating_sub(top_px);
    if source_w == 0 || source_h == 0 {
        return Err(bad("picture.saveAs", "the visible crop is empty"));
    }
    let ow = left_pad.saturating_add(source_w).saturating_add(right_pad);
    let oh = top_pad.saturating_add(source_h).saturating_add(bottom_pad);
    if ow == 0 || oh == 0 {
        return Err(bad("picture.saveAs", "the exported picture is empty"));
    }
    if ow > deckcraft_render::MAX_SIDE as usize || oh > deckcraft_render::MAX_SIDE as usize {
        return Err(bad("picture.saveAs", format!("the exported picture is too large ({ow}×{oh}); the limit is 16000 per side")));
    }
    let total = ow.checked_mul(oh).ok_or_else(|| bad("picture.saveAs", "the exported picture is too large"))?;
    if total > 64_000_000 {
        return Err(bad("picture.saveAs", "the exported picture exceeds the 64 megapixel limit"));
    }

    let mut pixels = vec![0u8; ow * oh * 4];
    let alpha_scale = fill.alpha.unwrap_or(1.0).clamp(0.0, 1.0);
    for sy in top_px..bottom_px {
        for sx in left_px..right_px {
            let dx = left_pad + sx - left_px;
            let dy = top_pad + sy - top_px;
            let px = pm.data()[sy * sw + sx];
            let a = (px.a as f64 * alpha_scale).round().clamp(0.0, 255.0) as u16;
            let at = (dy * ow + dx) * 4;
            let source_a = px.a as f64;
            let premul = |v: u8| {
                if source_a <= 0.0 {
                    0
                } else {
                    let straight = (v as f64 * 255.0 / source_a).clamp(0.0, 255.0);
                    (straight * a as f64 / 255.0).round().clamp(0.0, 255.0) as u8
                }
            };
            pixels[at] = premul(px.r);
            pixels[at + 1] = premul(px.g);
            pixels[at + 2] = premul(px.b);
            pixels[at + 3] = a as u8;
        }
    }

    let flip_h = shape.xfrm.is_some_and(|x| x.flip_h);
    let flip_v = shape.xfrm.is_some_and(|x| x.flip_v);
    if flip_h {
        for y in 0..oh {
            let row = y * ow * 4;
            for x in 0..ow / 2 {
                let a = row + x * 4;
                let b = row + (ow - 1 - x) * 4;
                for channel in 0..4 {
                    pixels.swap(a + channel, b + channel);
                }
            }
        }
    }
    if flip_v {
        for y in 0..oh / 2 {
            for x in 0..ow {
                let a = y * ow * 4 + x * 4;
                let b = (oh - 1 - y) * ow * 4 + x * 4;
                for channel in 0..4 {
                    pixels.swap(a + channel, b + channel);
                }
            }
        }
    }

    let png = deckcraft_render::Image { width: ow as u32, height: oh as u32, pixels }.to_png();
    let stem = Path::new(&shape.name).file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("Picture");
    let name = format!("{stem}.png");
    Ok(json!({
        "name": name,
        "data": crate::cmd::base64_encode(&png),
        "width": ow,
        "height": oh,
    }))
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
