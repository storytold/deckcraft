use super::keys::{color_image_png, paste_image_pixels};
use super::{SlideApp, Value, json};
use craft::platform::clipboard::HTML;
use craft::ui::runtime::commands::{ClipContent, ClipItem, ClipboardHandle};

const OBJECTS_MARKER_PREFIX: &str = "\u{2060}\u{2063}";

#[derive(Clone)]
struct CanvasPaste {
    frame: u64,
    document: u64,
    editor: egui::Id,
    content: ClipContent,
}

fn canvas_paste_id() -> egui::Id {
    egui::Id::unique("deckcraft-canvas-paste")
}

fn is_objects_marker(text: &str) -> bool {
    text == "\u{2060}" || text.starts_with(OBJECTS_MARKER_PREFIX)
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
    /// Bind a textless clipboard offer to this copy, never to an older or foreign object.
    fn system_clipboard_text(&mut self, text: &str) -> String {
        self.objects_marker = None;
        if !text.is_empty() {
            return text.to_owned();
        }
        use std::hash::{BuildHasher, Hasher};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_COPY: AtomicU64 = AtomicU64::new(0);
        let mut hash = std::collections::hash_map::RandomState::new().build_hasher();
        hash.write_u64(deckcraft_engine::recovery::instance_id());
        hash.write_u64(NEXT_COPY.fetch_add(1, Ordering::Relaxed));
        let identity = hash.finish();
        let mut marker = String::with_capacity(OBJECTS_MARKER_PREFIX.len() + 16 * 3);
        marker.push_str(OBJECTS_MARKER_PREFIX);
        for shift in (0..64).step_by(4) {
            if let Some(ch) = char::from_u32(0xfe00 + ((identity >> shift) & 0xf) as u32) {
                marker.push(ch);
            }
        }
        self.objects_marker = Some(marker.clone());
        marker
    }

    /// Copies or cuts the selection and offers the engine's reply to the installed clipboard.
    pub(crate) fn publish_clipboard(&mut self, ctx: &egui::Context, cut: bool) {
        let command = if cut { "edit.cut" } else { "edit.copy" };
        if let Ok(reply) = self.run(command, json!({})) {
            self.offer_clipboard(ctx, &reply);
        }
    }

    /// Offers an already executed copy reply without executing the command again.
    pub(crate) fn offer_clipboard(&mut self, ctx: &egui::Context, reply: &Value) {
        if reply.get("copied").and_then(Value::as_bool) == Some(false) {
            return;
        }
        let text = reply.get("text").and_then(Value::as_str).unwrap_or("");
        let html = reply.get("html").and_then(Value::as_str).filter(|html| !html.is_empty());
        let system_text = self.system_clipboard_text(text);
        let items = if self.session.clipboard.slides.is_empty()
            && let Some(html) = html
        {
            vec![ClipItem::Html(html.into()), ClipItem::Text(system_text.into())]
        } else {
            vec![ClipItem::Text(system_text.into())]
        };
        if let Err(error) = ClipboardHandle::of(ctx).offer(&items) {
            self.set_status(error.to_string());
        }
    }

    /// Preserve only app-owned paste content before the framework consumes the native events.
    /// It remains bound to this frame, document and focused canvas editor.
    pub(super) fn capture_canvas_paste(&self, ctx: &egui::Context, raw: &egui::RawInput) -> Result<(), String> {
        ctx.data_mut(|data| data.remove::<CanvasPaste>(canvas_paste_id()));
        if crate::dialogs::modal_open(ctx) || self.palette_open || self.backstage_open() || self.opening.is_some() {
            return Ok(());
        }
        let Some(state) = self.session.active().filter(|state| state.selection.text.as_ref().is_some_and(|target| !target.notes)) else {
            return Ok(());
        };
        let Some(editor) = crate::canvas::text_host::focused_editor(ctx) else {
            return Ok(());
        };
        let structured = !self.session.clipboard.shapes.is_empty() || !self.session.clipboard.slides.is_empty();
        let route_text = |text: &str| {
            text.is_empty()
                || is_objects_marker(text)
                || (structured && text == self.session.clipboard.plain && ClipboardHandle::of(ctx).holds_ours())
        };
        let mut content = ClipContent::default();
        match raw.events.iter().rev().find(|event| matches!(event, egui::Event::Paste(_) | egui::Event::PasteImage(_))) {
            Some(egui::Event::Paste(text)) if route_text(text) => content.text = Some(text.as_str().into()),
            Some(egui::Event::PasteImage(image)) => content.image = Some(image.clone()),
            Some(_) => return Ok(()),
            None if raw.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: egui::Key::V, pressed: true, modifiers, .. } if modifiers.command && !modifiers.shift)
            }) => {
                let text = ClipboardHandle::of(ctx).read_text().map_err(|error| error.to_string())?.unwrap_or_default();
                if !route_text(&text) {
                    return Ok(());
                }
                content.text = Some(text.into());
            }
            None => return Ok(()),
        }
        let paste = CanvasPaste { frame: ctx.cumulative_frame_nr(), document: state.uid, editor, content };
        ctx.data_mut(|data| data.insert_temp(canvas_paste_id(), paste));
        Ok(())
    }

    /// Reads without taking the framework's Paste intent; the editor still consumes it normally.
    pub(crate) fn canvas_paste(&self, ctx: &egui::Context, editor: egui::Id) -> Option<ClipContent> {
        let paste = ctx.data_mut(|data| {
            let paste = data.get_temp::<CanvasPaste>(canvas_paste_id());
            data.remove::<CanvasPaste>(canvas_paste_id());
            paste
        })?;
        let current = paste.frame == ctx.cumulative_frame_nr()
            && paste.editor == editor
            && self.session.active().is_some_and(|state| state.uid == paste.document);
        let routed = craft::ui::runtime::keys::intents_of(ctx, Some(editor), false)
            .untaken(&craft::ui::runtime::keys::Intent::Edit(craft::behavior::EditCommand::Paste));
        (current && routed).then_some(paste.content)
    }

    /// Pastes this event's content, or reads the installed clipboard for a bare paste chord.
    pub(crate) fn paste(&mut self, ctx: &egui::Context, pasted: Option<ClipContent>) {
        let result = (|| -> Result<(), String> {
            let clipboard = ClipboardHandle::of(ctx);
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
            let local_objects = text.as_deref().is_some_and(|text| self.objects_marker.as_deref() == Some(text));
            if text.as_deref().is_some_and(is_objects_marker) && !local_objects {
                return Err("Pasting objects from another window or an older copy is not supported.".into());
            }
            if local_objects {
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
                Some(text) if is_objects_marker(&text) => {
                    if self.objects_marker.as_deref() != Some(text.as_str()) {
                        return Err("Pasting objects from another window or an older copy is not supported.".into());
                    }
                    self.session.clipboard.plain.clone()
                }
                Some(text) => text,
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
