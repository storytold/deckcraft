use super::{SlideApp, Value, json};

/// Invisible prefix for textless-object clipboard identities. A nonempty text payload keeps
/// egui-winit delivering Ctrl+V (#182); the identity binds it to one copy in one window.
const OBJECTS_MARKER_PREFIX: &str = "\u{2060}\u{2063}";

/// Also recognize the old, unscoped marker, which cannot safely identify a local copy.
pub(super) fn is_objects_marker(text: &str) -> bool {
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
    /// Publish words unchanged, or a fresh invisible identity for this textless copy.
    /// Rotating on every copy/cut prevents an older marker from selecting newer local objects.
    pub(super) fn system_clipboard_text(&mut self, text: &str) -> String {
        self.objects_marker = None;
        if !text.is_empty() {
            return text.to_string();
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
        // Variation selectors encode the identity without adding visible words in other apps.
        for shift in (0..64).step_by(4) {
            if let Some(ch) = char::from_u32(0xfe00 + ((identity >> shift) & 0xf) as u32) {
                marker.push(ch);
            }
        }
        self.objects_marker = Some(marker.clone());
        marker
    }

    /// Offer the copy or cut on the system clipboard.
    ///
    /// Slides go out as plain text. Text goes out as HTML plus the same plain words, so a paste
    /// back into DeckCraft still uses the internal clipboard. A textless shape leaves the
    /// invisible object identity rather than a picture: with only an image on the clipboard
    /// egui-winit drops Ctrl+V, and the shortcut could no longer paste the shape here (#182).
    pub(super) fn publish_clipboard(&mut self, ctx: &egui::Context, cut: bool) {
        let cmd = if cut { "edit.cut" } else { "edit.copy" };
        let Ok(v) = self.session.execute(cmd, &json!({})) else { return };
        let text = v.get("text").and_then(Value::as_str).unwrap_or("").to_string();
        let html = v.get("html").and_then(Value::as_str).unwrap_or("").to_string();
        let system_text = self.system_clipboard_text(&text);
        if self.session.clipboard.slides.is_empty() && !html.is_empty() && self.services.clipboard_set_html.as_mut().is_some_and(|f| f(&html, &text))
        {
            return;
        }
        ctx.copy_text(system_text);
    }
}
