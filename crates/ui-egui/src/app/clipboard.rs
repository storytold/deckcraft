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

fn clipboard_text_matches_offer(event_text: Option<&str>, offered_text: Option<&str>) -> bool {
    event_text.is_none_or(|text| offered_text.is_some_and(|offered| text == offered))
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
        self.clipboard_owned_text = None;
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
            let Some(image) = deckcraft_render::decode_image(&media.data) else {
                return;
            };
            let width = image.width() as usize;
            let height = image.height() as usize;
            if width == 0 || height == 0 || width > 16_000 || height > 16_000 || width.saturating_mul(height) > 64_000_000 {
                return;
            }
            let premultiplied = premultiply_rgba(image.as_raw());
            let png = deckcraft_render::Image { width: width as u32, height: height as u32, pixels: premultiplied }.to_png();
            let color = egui::ColorImage::from_rgba_unmultiplied([width, height], image.as_raw());
            self.clipboard_owned_picture = Some(Arc::new(png));
            self.clipboard_owned_revision = self.session.clipboard_revision;
            self.clipboard_owned_text = (!text.is_empty()).then(|| text.to_string());
            items.push(ClipItem::Image(Arc::new(color)));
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
            let event_text = pasted.text.as_deref().filter(|text| !text.is_empty());
            let text_matches_offer = clipboard_text_matches_offer(event_text, self.clipboard_owned_text.as_deref());
            if let (Some(owned), revision) = (self.clipboard_owned_picture.as_ref(), self.clipboard_owned_revision)
                && revision == self.session.clipboard_revision
                && text_matches_offer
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
            if let Some(image) = pasted.image.as_ref()
                && pasted.text.as_deref().filter(|text| !text.is_empty()).is_none()
            {
                return self.paste_picture(image);
            }
            let html = clipboard
                .read(&[HTML])
                .map_err(|e| e.to_string())?
                .map(|flavor| String::from_utf8(flavor.data).map_err(|e| format!("invalid clipboard HTML: {e}")))
                .transpose()?
                .filter(|html| !html.is_empty());
            if let Some(image) = pasted.image {
                if event_text.as_deref().is_none_or(|text| names_a_picture(text, html.as_deref())) {
                    return self.paste_picture(&image);
                }
                let mut params = json!({});
                if let Some(text) = event_text.as_deref() {
                    params["text"] = json!(text);
                }
                if let Some(html) = html.as_deref() {
                    params["html"] = json!(html);
                }
                return self.run("edit.paste", params).map(|_| ());
            }
            let read_image = || -> Result<Option<egui::ColorImage>, String> {
                let Some(image) = clipboard.read_image().ok().flatten() else { return Ok(None) };
                let size = [image.width as usize, image.height as usize];
                paste_image_pixels(size)?;
                Ok(Some(egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba)))
            };
            if event_text.is_none()
                && let Some(image) = read_image()?
            {
                return self.paste_picture(&image);
            }
            let html = clipboard
                .read(&[HTML])
                .map_err(|e| e.to_string())?
                .map(|flavor| String::from_utf8(flavor.data).map_err(|e| format!("invalid clipboard HTML: {e}")))
                .transpose()?
                .filter(|html| !html.is_empty());
            if event_text.as_deref().is_some_and(|text| names_a_picture(text, html.as_deref()))
                && let Some(image) = read_image()?
            {
                return self.paste_picture(&image);
            }
            let text = match event_text {
                Some(text) => Some(text.to_string()),
                None => clipboard.read_text().map_err(|e| e.to_string())?.filter(|text| !text.is_empty()),
            };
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
    use super::{clipboard_text_matches_offer, premultiply_rgba};

    #[test]
    fn premultiplication_matches_semitransparent_native_pixels() {
        assert_eq!(premultiply_rgba(&[255, 0, 0, 128]), vec![128, 0, 0, 128]);
    }

    #[test]
    fn owned_image_requires_matching_external_text() {
        assert!(clipboard_text_matches_offer(None, None));
        assert!(clipboard_text_matches_offer(Some("Old"), Some("Old")));
        assert!(!clipboard_text_matches_offer(Some("See this photo"), Some("Old")));
    }
}
