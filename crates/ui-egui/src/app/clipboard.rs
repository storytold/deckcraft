use super::keys::{color_image_png, paste_image_pixels};
use super::{SlideApp, Value, json};
use craft::platform::clipboard::HTML;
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
    /// Whether the active selection is a collapsed text caret, where `edit.copy` and `edit.cut` are no-ops.
    pub(crate) fn is_caret_only(&self) -> bool {
        self.session.active().is_some_and(|d| d.selection.text.as_ref().is_some_and(|t| !t.is_range()))
    }

    /// Copies or cuts the selection and offers the engine's reply to the installed clipboard.
    pub(crate) fn publish_clipboard(&mut self, ctx: &egui::Context, cut: bool) {
        let caret_only = self.is_caret_only();
        let command = if cut { "edit.cut" } else { "edit.copy" };
        if let Ok(reply) = self.run(command, json!({}))
            && !caret_only
        {
            self.offer_clipboard(ctx, &reply);
        }
    }

    /// Offers an already executed copy reply without executing the command again.
    pub(crate) fn offer_clipboard(&mut self, ctx: &egui::Context, reply: &Value) {
        let text = reply.get("text").and_then(Value::as_str).unwrap_or("");
        let html = reply.get("html").and_then(Value::as_str).filter(|html| !html.is_empty());
        let items = if self.session.clipboard.slides.is_empty()
            && !text.is_empty()
            && let Some(html) = html
        {
            vec![ClipItem::Html(html.into()), ClipItem::Text(text.into())]
        } else if !text.is_empty() {
            vec![ClipItem::Text(text.into())]
        } else if !self.session.clipboard.shapes.is_empty() || !self.session.clipboard.slides.is_empty() {
            // Keep the system clipboard non-empty with DeckCraft's sentinel so egui-winit forwards Cmd+V on macOS
            // even for shapes with an empty TextBody (where engine returns html "<p></p>" and text ""),
            // and stale external text/images do not override the copied shape or slide.
            vec![ClipItem::Text("\u{2060}".into())]
        } else {
            return;
        };
        if let Err(error) = ClipboardHandle::of(ctx).offer(&items) {
            self.set_status(error.to_string());
        }
    }

    /// Pastes this event's content, or reads the installed clipboard for a bare paste chord.
    pub(crate) fn paste(&mut self, ctx: &egui::Context, pasted: Option<ClipContent>) {
        let result = (|| -> Result<(), String> {
            let clipboard = ClipboardHandle::of(ctx);
            let pasted = pasted.unwrap_or_default();
            if let Some(image) = pasted.image {
                return self.paste_picture(&image);
            }
            let has_empty_objects = self.session.clipboard.plain.is_empty()
                && (!self.session.clipboard.shapes.is_empty() || !self.session.clipboard.slides.is_empty());
            let is_own_sentinel = |t: Option<&str>| t == Some("\u{2060}") && has_empty_objects && clipboard.holds_ours();
            let event_text = pasted.text.filter(|text| !text.is_empty());
            if is_own_sentinel(event_text.as_deref()) {
                return self.run("edit.paste", json!({})).map(|_| ());
            }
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
            if is_own_sentinel(text.as_deref()) {
                return self.run("edit.paste", json!({})).map(|_| ());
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
