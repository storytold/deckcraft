use super::keys::{color_image_png, paste_image_pixels};
use super::{SlideApp, Value, json};
use craft::platform::clipboard::HTML;
use craft::ui::runtime::commands::{ClipContent, ClipItem, ClipboardHandle};
use std::sync::Arc;

fn premultiply_rgba(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .flat_map(|pixel| {
            let alpha = pixel[3] as u16;
            [
                ((pixel[0] as u16 * alpha + 127) / 255) as u8,
                ((pixel[1] as u16 * alpha + 127) / 255) as u8,
                ((pixel[2] as u16 * alpha + 127) / 255) as u8,
                pixel[3],
            ]
        })
        .collect()
}

fn media_dimensions(data: &[u8]) -> Option<(usize, usize)> {
    deckcraft_render::raster_dimensions(data).map(|(w, h)| (w as usize, h as usize))
}

fn visible_picture_image(
    media: &deckcraft_model::MediaItem,
    fill: &deckcraft_model::style::PictureFill,
    shape: &deckcraft_model::Shape,
) -> Option<(egui::ColorImage, Vec<u8>)> {
    let pm = deckcraft_render::decode_for(&media.data, 8192.0, &fill.adjust)?;
    let sw = pm.width() as usize;
    let sh = pm.height() as usize;
    let [left, top, right, bottom] = fill.crop.map(|v| if v.is_finite() { v } else { 0.0 });
    if 1.0 - left - right <= 1e-9 || 1.0 - top - bottom <= 1e-9 {
        return None;
    }
    let pad = |crop: f64, source: usize| -> Option<usize> {
        if crop < 0.0 { Some((-crop * source as f64).round().clamp(0.0, 16_000.0) as usize) } else { Some(0) }
    };
    let left_pad = pad(left, sw)?;
    let right_pad = pad(right, sw)?;
    let top_pad = pad(top, sh)?;
    let bottom_pad = pad(bottom, sh)?;
    let left_px = if left > 0.0 { (left * sw as f64).floor().clamp(0.0, sw as f64) as usize } else { 0 };
    let right_px = if right > 0.0 { (((1.0_f64 - right) * sw as f64).ceil()).clamp(left_px as f64, sw as f64) as usize } else { sw };
    let top_px = if top > 0.0 { (top * sh as f64).floor().clamp(0.0, sh as f64) as usize } else { 0 };
    let bottom_px = if bottom > 0.0 { (((1.0_f64 - bottom) * sh as f64).ceil()).clamp(top_px as f64, sh as f64) as usize } else { sh };
    let ow = left_pad + right_px - left_px + right_pad;
    let oh = top_pad + bottom_px - top_px + bottom_pad;
    if ow == 0 || oh == 0 || ow > 16_000 || oh > 16_000 || ow.saturating_mul(oh) > 64_000_000 {
        return None;
    }
    let mut rgba = vec![0u8; ow * oh * 4];
    let alpha_scale = fill.alpha.unwrap_or(1.0).clamp(0.0, 1.0);
    for sy in top_px..bottom_px {
        for sx in left_px..right_px {
            let dx = left_pad + sx - left_px;
            let dy = top_pad + sy - top_px;
            let px = pm.data()[sy * sw + sx];
            let source_a = px.a as f64;
            let a = (source_a * alpha_scale).round().clamp(0.0, 255.0) as u8;
            let straight = |v: u8| if source_a <= 0.0 { 0 } else { (v as f64 * 255.0 / source_a).round().clamp(0.0, 255.0) as u8 };
            let at = (dy * ow + dx) * 4;
            rgba[at] = straight(px.r);
            rgba[at + 1] = straight(px.g);
            rgba[at + 2] = straight(px.b);
            rgba[at + 3] = a;
        }
    }
    if shape.xfrm.is_some_and(|x| x.flip_h) {
        for y in 0..oh {
            let row = y * ow * 4;
            for x in 0..ow / 2 {
                let a = row + x * 4;
                let b = row + (ow - 1 - x) * 4;
                for channel in 0..4 {
                    rgba.swap(a + channel, b + channel);
                }
            }
        }
    }
    if shape.xfrm.is_some_and(|x| x.flip_v) {
        for y in 0..oh / 2 {
            for x in 0..ow {
                let a = y * ow * 4 + x * 4;
                let b = (oh - 1 - y) * ow * 4 + x * 4;
                for channel in 0..4 {
                    rgba.swap(a + channel, b + channel);
                }
            }
        }
    }
    let color = egui::ColorImage::from_rgba_unmultiplied([ow, oh], &rgba);
    Some((color, rgba))
}
/// Whether pasted `text` (and the clipboard's `html`) only name a picture that is on the clipboard
/// too, as a browser's Copy Image leaves them: the picture's address, perhaps followed by its alt
/// text, or HTML that is a lone `<img>`. Then Ctrl+V pastes the picture, as PowerPoint does.
/// Text with NULs is UTF-16 read as UTF-8 (Firefox's `text/x-moz-url`), never words to keep.
pub(crate) fn names_a_picture(text: &str, html: Option<&str>) -> bool {
    if text.contains('\0') {
        return true;
    }
    if let Some(h) = html
        && h.to_ascii_lowercase().contains("<img")
        && visible_text(h).trim().is_empty()
    {
        return true;
    }
    let mut lines = text.trim().lines();
    let first = lines.next().unwrap_or("").trim();
    let link = ["http://", "https://", "file://", "data:image/"].iter().any(|p| first.to_ascii_lowercase().starts_with(p));
    link && !first.contains(char::is_whitespace) && lines.count() <= 1
}

/// The text of an HTML fragment outside its tags (and outside comments and `<style>`/`<script>`
/// bodies, which browsers sometimes put around a copied picture).
fn visible_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while i < html.len() {
        let rest = &lower[i..];
        let skip_to = |end: &str| rest.find(end).map(|e| i + e + end.len()).unwrap_or(html.len());
        if rest.starts_with("<!--") {
            i = skip_to("-->");
        } else if rest.starts_with("<style") {
            i = skip_to("</style>");
        } else if rest.starts_with("<script") {
            i = skip_to("</script>");
        } else if rest.starts_with('<') {
            i = skip_to(">");
        } else {
            let end = rest.find('<').map_or(html.len(), |e| i + e);
            out.push_str(&html[i..end]);
            i = end;
        }
    }
    out.replace("&nbsp;", " ")
}

impl SlideApp {
    /// Copies or cuts the selection and offers the engine's reply to the installed clipboard.
    pub(crate) fn publish_clipboard(&mut self, ctx: &egui::Context, cut: bool) {
        let command = if cut { "edit.cut" } else { "edit.copy" };
        if let Ok(reply) = self.run(command, json!({})) {
            self.offer_clipboard(ctx, &reply);
        }
    }

    /// Offers an already executed copy reply without executing the command again.
    pub(crate) fn offer_clipboard(&mut self, ctx: &egui::Context, reply: &Value) {
        self.clipboard_owned_picture = None;
        self.clipboard_owned_revision = 0;
        let text = reply.get("text").and_then(Value::as_str).unwrap_or("");
        let html = reply.get("html").and_then(Value::as_str).filter(|html| !html.is_empty());
        let mut items = if self.session.clipboard.slides.is_empty()
            && let Some(html) = html
        {
            vec![ClipItem::Html(html.into()), ClipItem::Text(text.into())]
        } else if !text.is_empty() {
            vec![ClipItem::Text(text.into())]
        } else {
            vec![]
        };
        let mut image_added = false;
        deckcraft_model::walk(&self.session.clipboard.shapes, &mut |shape, _| {
            if image_added {
                return;
            }
            let deckcraft_model::ShapeKind::Picture { fill } = &shape.kind else {
                return;
            };
            let Some(media) = self.session.clipboard.media.iter().find(|media| media.id == fill.media) else {
                return;
            };
            if let Some((width, height)) = media_dimensions(&media.data)
                && (width == 0 || height == 0 || width > 16_000 || height > 16_000 || width.saturating_mul(height) > 64_000_000)
            {
                return;
            }
            let Some((image, straight)) = visible_picture_image(media, fill, shape) else {
                return;
            };
            let [width, height] = image.size;
            let width = width as usize;
            let height = height as usize;
            if width == 0 || height == 0 || width > 16_000 || height > 16_000 || width.saturating_mul(height) > 64_000_000 {
                return;
            }
            let pixels = premultiply_rgba(&straight);
            let png = deckcraft_render::Image { width: width as u32, height: height as u32, pixels }.to_png();
            self.clipboard_owned_picture = Some(Arc::new(png));
            self.clipboard_owned_revision = self.session.clipboard_revision;
            items.push(ClipItem::Image(Arc::new(image)));
            image_added = true;
        });
        if items.is_empty() {
            return;
        }
        if let Err(error) = ClipboardHandle::of(ctx).offer(&items) {
            self.set_status(error.to_string());
        }
    }

    /// Pastes this event's content, or reads the installed clipboard for a bare paste chord.
    pub(crate) fn paste(&mut self, ctx: &egui::Context, pasted: Option<ClipContent>) {
        let result = (|| -> Result<(), String> {
            let clipboard = ClipboardHandle::of(ctx);
            let pasted = pasted.unwrap_or_default();
            if let (Some(owned), revision) = (self.clipboard_owned_picture.as_ref(), self.clipboard_owned_revision)
                && revision == self.session.clipboard_revision
            {
                let native_png = if let Some(image) = pasted.image.as_ref() {
                    let size = image.size;
                    let pixels = size[0].checked_mul(size[1]).unwrap_or(usize::MAX);
                    (size[0] > 0 && size[1] > 0 && size[0] <= 16_000 && size[1] <= 16_000 && pixels <= 64_000_000).then(|| {
                        deckcraft_render::Image {
                            width: size[0] as u32,
                            height: size[1] as u32,
                            pixels: image.pixels.iter().flat_map(|color| color.to_array()).collect(),
                        }
                        .to_png()
                    })
                } else {
                    match clipboard.read_image() {
                        Ok(Some(image)) => {
                            let width = image.width as usize;
                            let height = image.height as usize;
                            let pixels = width.saturating_mul(height);
                            if width > 0 && height > 0 && width <= 16_000 && height <= 16_000 && pixels <= 64_000_000 {
                                let premultiplied = premultiply_rgba(&image.rgba);
                                Some(deckcraft_render::Image { width: width as u32, height: height as u32, pixels: premultiplied }.to_png())
                            } else {
                                None
                            }
                        }
                        Ok(None) | Err(_) => None,
                    }
                };
                if native_png.as_deref() == Some(owned.as_slice()) {
                    return self.run("edit.paste", json!({})).map(|_| ());
                }
            }
            if let Some(image) = pasted.image {
                return self.paste_picture(&image);
            }
            let event_text = pasted.text.filter(|text| !text.is_empty());
            let mut image_error = None;
            let read_image = || -> Result<Option<egui::ColorImage>, String> {
                let Some(image) = clipboard.read_image().map_err(|error| error.to_string())? else { return Ok(None) };
                let size = [image.width as usize, image.height as usize];
                paste_image_pixels(size)?;
                Ok(Some(egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba)))
            };
            if event_text.is_none() {
                match read_image() {
                    Ok(Some(image)) => return self.paste_picture(&image),
                    Ok(None) => {}
                    Err(error) => image_error = Some(error),
                }
            }
            let html = clipboard
                .read(&[HTML])
                .map_err(|e| e.to_string())?
                .map(|flavor| String::from_utf8(flavor.data).map_err(|e| format!("invalid clipboard HTML: {e}")))
                .transpose()?
                .filter(|html| !html.is_empty());
            if event_text.as_deref().is_some_and(|text| names_a_picture(text, html.as_deref())) {
                match read_image() {
                    Ok(Some(image)) => return self.paste_picture(&image),
                    Ok(None) => {}
                    Err(_) => {}
                }
            }
            let text = match event_text {
                Some(text) => Some(text.to_string()),
                None => clipboard.read_text().map_err(|e| e.to_string())?.filter(|text| !text.is_empty()),
            };
            if text.is_none() && html.is_none() {
                if let Some(error) = image_error {
                    return Err(error);
                }
            }
            let mut params = json!({});
            if let Some(text) = text {
                params["text"] = json!(text);
            }
            if let Some(html) = html {
                params["html"] = json!(html);
            }
            self.run("edit.paste", params).map(|_| ())
        })();
        if let Err(error) = result {
            self.set_status(error);
        }
    }

    /// Read the clipboard for this command only: no pending request can change a later Ctrl+V.
    pub(crate) fn paste_text(&mut self, ctx: &egui::Context) {
        let result = (|| -> Result<(), String> {
            // The text last copied inside DeckCraft stands in for a host that has no readable system clipboard
            // (the web app) and for DeckCraft's own sentinel, never for a picture or HTML the user copied elsewhere.
            let clipboard = ClipboardHandle::of(ctx);
            let system = clipboard.read_text().map_err(|e| e.to_string())?.filter(|text| !text.is_empty());
            let text = match system {
                Some(text) if text != "\u{2060}" => text,
                Some(_) => self.session.clipboard.plain.clone(),
                None if clipboard.formats().iter().all(|mime| mime.starts_with("text/plain")) => self.session.clipboard.plain.clone(),
                None => String::new(),
            };
            if text.is_empty() {
                return Ok(());
            }
            self.run("edit.pasteText", json!({"text": text})).map(|_| ())
        })();
        if let Err(error) = result {
            self.set_status(error);
        }
    }

    pub(super) fn paste_picture(&mut self, image: &egui::ColorImage) -> Result<(), String> {
        let png = color_image_png(image)?;
        self.run("insert.picture", json!({"name": "Pasted image.png", "data": deckcraft_engine::cmd::base64_encode(&png)})).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::{media_dimensions, premultiply_rgba};

    #[test]
    fn media_dimensions_reads_raster_header_before_decode() {
        let png = deckcraft_render::Image { width: 40, height: 20, pixels: vec![255, 0, 0, 255].repeat(40 * 20) }.to_png();
        assert_eq!(media_dimensions(&png), Some((40, 20)));
    }

    #[test]
    fn translucent_rgba_is_premultiplied_once() {
        assert_eq!(premultiply_rgba(&[255, 0, 0, 128]), vec![128, 0, 0, 128]);
    }
}
