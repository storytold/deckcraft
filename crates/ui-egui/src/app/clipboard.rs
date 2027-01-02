use super::keys::{color_image_png, paste_image_pixels};
use super::{SlideApp, Value, json};
use craft::platform::clipboard::{HTML, PNG};
use craft::ui::runtime::commands::{ClipContent, ClipItem, ClipboardHandle};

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
        if let Ok(reply) = self.run(command, json!({"picture": true})) {
            self.offer_clipboard(ctx, &reply);
        }
    }

    /// Offers an already executed copy reply without executing the command again.
    pub(crate) fn offer_clipboard(&mut self, ctx: &egui::Context, reply: &Value) {
        let text = reply.get("text").and_then(Value::as_str).unwrap_or("");
        let html = reply.get("html").and_then(Value::as_str).filter(|html| !html.is_empty());
        // Copied shapes go out as a picture first, so a chat or a web editor pastes what was copied; a
        // host that can't hold a picture beside text keeps the text and HTML alone.
        let picture = reply.get("png").and_then(Value::as_str).and_then(deckcraft_engine::cmd::base64_decode);
        let mut items: Vec<ClipItem> = picture.into_iter().map(|png| ClipItem::custom(PNG, png)).collect();
        if self.session.clipboard.slides.is_empty()
            && let Some(html) = html
        {
            items.extend([ClipItem::Html(html.into()), ClipItem::Text(text.into())]);
        } else if !text.is_empty() {
            items.push(ClipItem::Text(text.into()));
        }
        if items.is_empty() {
            return;
        }
        if let Err(error) = ClipboardHandle::of(ctx).offer(&items) {
            self.set_status(error.to_string());
        }
    }

    /// Whether the picture on the clipboard is the one DeckCraft offered with its own copy of shapes. It
    /// then stands for what DeckCraft copied last: those shapes, or slides copied since with nothing to
    /// offer in their place. Looks the PNG up among the offered formats: not every host answers a query for it.
    fn holds_own_picture(&self, clipboard: &ClipboardHandle) -> bool {
        let copied = &self.session.clipboard;
        (!copied.shapes.is_empty() || !copied.slides.is_empty()) && clipboard.formats().iter().any(|mime| mime == PNG) && clipboard.holds_ours()
    }

    /// Pastes this event's content, or reads the installed clipboard for a bare paste chord.
    pub(crate) fn paste(&mut self, ctx: &egui::Context, pasted: Option<ClipContent>) {
        let result = (|| -> Result<(), String> {
            let clipboard = ClipboardHandle::of(ctx);
            if self.holds_own_picture(&clipboard) {
                return self.run("edit.paste", json!({})).map(|_| ());
            }
            let pasted = pasted.unwrap_or_default();
            if let Some(image) = pasted.image {
                return self.paste_picture(&image);
            }
            let event_text = pasted.text.filter(|text| !text.is_empty());
            let read_image = || -> Result<Option<egui::ColorImage>, String> {
                let Some(image) = clipboard.read_image().map_err(|e| e.to_string())? else { return Ok(None) };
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
            // (the web app), for DeckCraft's own sentinel and for its own copy where the host kept only the picture,
            // never for a picture or HTML the user copied elsewhere.
            let clipboard = ClipboardHandle::of(ctx);
            let system = clipboard.read_text().map_err(|e| e.to_string())?.filter(|text| !text.is_empty());
            let text = match system {
                Some(text) if text != "\u{2060}" => text,
                Some(_) => self.session.clipboard.plain.clone(),
                None if self.holds_own_picture(&clipboard) || clipboard.formats().iter().all(|mime| mime.starts_with("text/plain")) => {
                    self.session.clipboard.plain.clone()
                }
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
