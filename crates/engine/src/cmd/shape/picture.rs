use super::{NO_ID_SPACE, Result, Session, Value, bad, bool_or, bool_param, edit_geometry, edit_shapes, f64_param, json, require_any};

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
            if let Some(a) = fill.artistic.take()
                && fill.media != a.original
            {
                fill.media = a.original;
                fill.svg = None;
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
            if fill.media != media {
                fill.svg = None;
            }
            fill.media = media;
            fill.crop = [0.0; 4];
            fill.artistic = None;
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

#[cfg(test)]
mod tests {
    use deckcraft_model::style::{Artistic, PictureFill};
    use deckcraft_model::{MediaId, ShapeId, ShapeKind};

    use super::*;
    use crate::cmd::base64_encode;

    fn tiny_png(rgba: [u8; 4]) -> Vec<u8> {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn fill_of(s: &Session, id: ShapeId) -> PictureFill {
        match &s.doc().unwrap().shape(id).unwrap().kind {
            ShapeKind::Picture { fill } => fill.clone(),
            _ => panic!("not a picture"),
        }
    }

    fn attach_svg(s: &mut Session, id: ShapeId) -> MediaId {
        s.edit(|doc, sel| {
            let svg = doc.add_media("icon.svg", "image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()).unwrap();
            let shapes = crate::shapes_mut(doc, sel).unwrap();
            if let Some(sh) = deckcraft_model::find_shape_mut(shapes, id)
                && let ShapeKind::Picture { fill } = &mut sh.kind
            {
                fill.svg = Some(svg);
            }
            Ok(svg)
        })
        .unwrap()
    }

    #[test]
    fn picture_change_clears_svg_reference() {
        let mut s = Session::with_new();
        let data = base64_encode(&tiny_png([20, 120, 220, 255]));
        let other = base64_encode(&tiny_png([220, 40, 20, 255]));
        let r = s.execute("insert.picture", &json!({"name": "a.png", "data": data})).unwrap();
        let id = ShapeId(r["id"].as_u64().unwrap() as u32);
        let before = fill_of(&s, id).media;
        let svg = attach_svg(&mut s, id);
        assert_eq!(fill_of(&s, id).svg, Some(svg));
        // Deduplicated identical bytes keep the same MediaId and preserve the SVG reference.
        s.execute("picture.change", &json!({"ids": [id.0], "name": "same.png", "data": data})).unwrap();
        let same = fill_of(&s, id);
        assert_eq!((same.media, same.svg), (before, Some(svg)));
        // Distinct image bytes replace the MediaId and clear the SVG reference.
        s.execute("picture.change", &json!({"ids": [id.0], "name": "b.png", "data": other})).unwrap();
        let after = fill_of(&s, id);
        assert_ne!(after.media, before);
        assert_eq!(after.svg, None);
    }

    #[test]
    fn picture_reset_preserves_svg_unless_restoring_artistic_original() {
        let mut s = Session::with_new();
        let data = base64_encode(&tiny_png([20, 120, 220, 255]));
        let r = s.execute("insert.picture", &json!({"name": "a.png", "data": data})).unwrap();
        let id = ShapeId(r["id"].as_u64().unwrap() as u32);
        let media = fill_of(&s, id).media;
        let svg = attach_svg(&mut s, id);
        s.execute("picture.crop", &json!({"ids": [id.0], "left": 0.25})).unwrap();
        s.execute("picture.reset", &json!({"ids": [id.0]})).unwrap();
        let after = fill_of(&s, id);
        assert_eq!((after.media, after.svg, after.crop), (media, Some(svg), [0.0; 4]));

        let original = s
            .edit(|doc, sel| {
                let original = doc.add_media("orig.png", "image/png", tiny_png([220, 40, 20, 255])).unwrap();
                let shapes = crate::shapes_mut(doc, sel).unwrap();
                if let Some(sh) = deckcraft_model::find_shape_mut(shapes, id)
                    && let ShapeKind::Picture { fill } = &mut sh.kind
                {
                    fill.artistic = Some(Artistic { effect: "artisticBlur".into(), original });
                }
                Ok(original)
            })
            .unwrap();
        assert_ne!(original, media);
        s.execute("picture.reset", &json!({"ids": [id.0]})).unwrap();
        let reset = fill_of(&s, id);
        assert_eq!((reset.media, reset.artistic, reset.svg), (original, None, None));
    }
}
