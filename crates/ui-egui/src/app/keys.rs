<<<<<<< HEAD
use super::SlideApp;
use craft::keymap::{Chord, Key, Mods as KeyMods};
use craft::ui::runtime::focus;
use craft::ui::runtime::keys::{Intent, with_window_intents};

/// Alt+1 addresses slot zero; Alt+9 addresses slot eight. There is no Alt+0 slot.
pub(crate) const QAT_CLAIMS: &[Chord] = &[
    Chord::new(KeyMods::ALT, Key::Num1),
    Chord::new(KeyMods::ALT, Key::Num2),
    Chord::new(KeyMods::ALT, Key::Num3),
    Chord::new(KeyMods::ALT, Key::Num4),
    Chord::new(KeyMods::ALT, Key::Num5),
    Chord::new(KeyMods::ALT, Key::Num6),
    Chord::new(KeyMods::ALT, Key::Num7),
    Chord::new(KeyMods::ALT, Key::Num8),
    Chord::new(KeyMods::ALT, Key::Num9),
];

impl SlideApp {
    /// Applies only the raw input this pass receives after the framework has routed owned keys.
    /// A second pass has no earlier pass's events or queued key state to replay.
    pub(super) fn keyboard(&mut self, ctx: &egui::Context) {
        if crate::dialogs::modal_open(ctx) || self.palette_open {
            return;
        }
        if self.anim_preview.is_some() {
            with_window_intents(ctx, false, |intents| {
                if intents.take(Intent::Cancel) {
                    self.anim_preview = None;
                    true
                } else {
                    false
=======
use super::clipboard::OBJECTS_MARKER;
use super::{Mods, SlideApp, Value, backstage, json, menus};
use crate::framework::widget_has_keyboard;

impl SlideApp {
    /// The app shortcuts that still make sense on the empty File/start screen: create, open,
    /// the command palette, preferences and the File tab itself. Document commands (save, find,
    /// hyperlink, show, zoom) stay out; none of them can act on a presentation that is not open.
    fn start_screen_shortcut(key: egui::Key, m: Mods) -> bool {
        use egui::Key::*;
        matches!(
            (key, m.cmd, m.shift, m.alt),
            (O, true, false, false) | (P, true, true, false) | (Comma, true, false, false) | (F, false, false, true)
        )
    }

    /// File-tab navigation and document-free shortcuts, also used on the start screen.
    fn route_backstage_keys(&mut self, events: Vec<egui::Event>) {
        if self.backstage.is_none() {
            return;
        }
        // The File tab: its own keys (Esc goes back, arrows walk the side menu) and app
        // shortcuts (New, Open, Command Palette…); typing, pasting or deleting would edit the
        // hidden presentation.
        let start_screen = self.session.active().is_none();
        for e in events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
                let mods = Mods { shift: modifiers.shift, alt: modifiers.alt, cmd: modifiers.command || modifiers.ctrl };
                let handled = backstage::key(self, key, mods)
                    // With no presentation the File home only owns the shortcuts that create or
                    // open one. Borrowing the whole document shortcut table here would also arm
                    // Save/Save As, hyperlink, find/replace, show and zoom against the empty
                    // start screen, which is a scope expansion no editing route needs.
                    || (mods.cmd || mods.alt)
                        && (!start_screen || Self::start_screen_shortcut(key, mods))
                        && menus::ui_shortcut(self, key, mods);
                if handled {
                    continue;
                }
                // Engine shortcuts that don't touch the hidden slide (Ctrl+N).
                if mods.cmd
                    && matches!(key, egui::Key::N)
                    && let Err(e) = self.session.key(key_name(key), mods)
                {
                    self.set_status(e.to_string());
                }
            }
        }
    }

    /// Keyboard and clipboard for the slide (with nothing or the document window focused).
    pub(super) fn keyboard(&mut self, ctx: &egui::Context) {
        let mut events = ctx.input(|i| i.events.clone());
        if crate::framework::window_escape(ctx) {
            events.push(crate::framework::ESCAPE_PRESS);
        }
        // Ctrl+V with only an image on the clipboard: egui-winit sends no Paste event and swallows the
        // key press, so the release of a V press never seen is the paste. Tracked even while a text
        // field has focus, so that a V typed there is not taken for one.
        let mut image_paste = false;
        let mut pasted_image_event = false;
        for e in &events {
            match e {
                egui::Event::PasteImage(_) => {
                    pasted_image_event = true;
                    self.v_seen = true;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                }
            });
        }
        if self.session.active().is_none() || self.backstage_open() {
            return;
        }
        for event in ctx.input(|input| input.events.clone()) {
            if crate::dialogs::modal_open(ctx) || self.palette_open || self.backstage_open() {
                break;
            }
            match event {
                // Bound chords fire through the command catalogue and the canvas tool's key claims
                // run the slide's own keys, so a key event here only keeps Tab on the slide.
                egui::Event::Key { key: egui::Key::Tab, pressed: true, .. } if !focus::has_any(ctx) => {
                    // The slide has the keyboard, so Tab is ours (indent, tab character, next
                    // shape). Left to egui it would also focus the first ribbon widget, and
                    // every key after it would go there instead of the slide (#78).
                    ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                }
<<<<<<< HEAD
                // egui 0.37 carries a clipboard image as its own event; it inserts once.
                egui::Event::PasteImage(image) if !focus::has_any(ctx) => {
                    if let Err(error) = self.paste_picture(&image) {
                        self.set_status(error);
=======
                _ => {}
            }
        }
        let viewport = self.ime_viewport_or(ctx);
        if self.session.active().is_none() {
            // No document: keep slide-editing input suspended, while the start screen's
            // File-tab navigation and document-free shortcuts remain available.
            self.suspend_ime_reset(viewport);
            self.route_ime_controls_only(ctx, &events);
            if self.palette.is_none() && self.dialog.as_ref().is_none_or(|d| !d.modal()) && !widget_has_keyboard(ctx) {
                self.route_backstage_keys(events);
            }
            self.drain_requests();
            return;
        }
        let modal = self.dialog.as_ref().is_some_and(|d| d.modal()) || self.palette.is_some();
        self.edited_text_takes_focus(ctx);
        if widget_has_keyboard(ctx) || modal {
            // A stock field/modal/palette owns input now. Retire the custom fence, then visit
            // controls in raw order; stock text/key events are left for the stock widgets.
            self.suspend_ime_reset(viewport);
            self.route_ime_controls_only(ctx, &events);
            return;
        }
        if self.backstage.is_some() {
            self.suspend_ime_reset(viewport);
            self.route_ime_controls_only(ctx, &events);
            self.route_backstage_keys(events);
            self.drain_requests();
            return;
        }
        let img = if image_paste { self.services.clipboard_image.as_mut().and_then(|f| f()) } else { None };
        if let Some(png) = img {
            let data = deckcraft_engine::cmd::base64_encode(&png);
            if let Err(e) = self.session.execute("insert.picture", &json!({"name": "Pasted image.png", "data": data})) {
                self.set_status(e.to_string());
            }
        }
        for e in events {
            // An earlier command in this raw batch may have settled the composition. Request the
            // replacement at this ordered boundary, before the current event is considered.
            self.note_settled_composition(ctx);
            match e {
                egui::Event::ImeResetCompleted { request_id } => self.ime_reset_completed(request_id, ctx),
                egui::Event::PasteImage(image) => match color_image_png(&image) {
                    Ok(png) => {
                        let params = json!({"name": "Pasted image.png", "data": deckcraft_engine::cmd::base64_encode(&png)});
                        if let Err(e) = self.session.execute("insert.picture", &params) {
                            self.set_status(e.to_string());
                        }
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                    }
                }
                egui::Event::Text(text) if !focus::has_any(ctx) => {
                    if self.session.active().is_some_and(|d| d.selection.text.is_some() || d.selection.shapes.len() == 1)
                        && let Err(error) = self.session.type_text(&text)
                    {
                        self.set_status(error.to_string());
                    }
                }
<<<<<<< HEAD
                // The canvas composes for a selected shape (`text_host::show_selection_ime`): the first preedit starts
                // editing it, and the framework editor takes the composition from there. A commit or deletion with
                // nothing edited is a stale one and must not replace the shape's text.
                egui::Event::Ime(egui::ImeEvent::Preedit { text, active_range_chars }) if !focus::has_any(ctx) => {
                    if self.session.active().is_some_and(|d| d.selection.text.is_none() && d.selection.shapes.len() == 1)
                        && let Err(error) = self.session.compose_text(&text, active_range_chars.map(|range| (range.start, range.end)))
                    {
                        self.set_status(error.to_string());
=======
                egui::Event::Ime(ime) => self.ime_event(ctx, &ime),
                egui::Event::Copy => self.publish_clipboard(ctx, false),
                egui::Event::Cut => self.publish_clipboard(ctx, true),
                egui::Event::Paste(text) => {
                    // Our own marker for objects without text: paste what the session copied.
                    let text = if text == OBJECTS_MARKER { String::new() } else { text };
                    // A picture (TIFF from Keynote, a screenshot) lands when the paste has no text.
                    // Text keeps its HTML (bold, italic, underline) when the host can read it.
                    let html = self.services.clipboard_html.as_mut().and_then(|f| f()).filter(|h| !h.is_empty());
                    // egui 0.37 sends `PasteImage` directly; the services fallback stays for
                    // integrations that still send an empty `Paste`, and for a browser's Copy
                    // Image, whose text is only the picture's link. Never insert twice.
                    let wants_picture = text.is_empty() || super::clipboard::names_a_picture(&text, html.as_deref());
                    let img = if wants_picture && !pasted_image_event { self.services.clipboard_image.as_mut().and_then(|f| f()) } else { None };
                    let revision = self.session.active().map(|d| d.revision);
                    let r = match img {
                        Some(png) => self
                            .session
                            .execute("insert.picture", &json!({"name": "Pasted image.png", "data": deckcraft_engine::cmd::base64_encode(&png)})),
                        None => {
                            let mut params = json!({"text": text});
                            if let Some(h) = html {
                                params["html"] = Value::String(h);
                            }
                            self.session.execute("edit.paste", &params)
                        }
                    };
                    if let Err(e) = r {
                        self.set_status(e.to_string());
                    }
                    if self.session.active().map(|d| d.revision) != revision {
                        self.note_application_edit(ctx);
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    if key == egui::Key::Escape && self.anim_preview.is_some() && !modifiers.command && !modifiers.ctrl && !modifiers.alt {
                        self.anim_preview = None;
                        continue;
                    }
                    let mods = Mods { shift: modifiers.shift, alt: modifiers.alt, cmd: modifiers.command || modifiers.ctrl };
                    if !self.session.tool.drawing_freeform() && menus::ui_shortcut(self, key, mods) {
                        continue;
                    }
                    let name = key_name(key);
                    let revision = self.session.active().map(|d| d.revision);
                    match self.session.key(name, mods) {
                        Ok(_) => {}
                        Err(e) => self.set_status(e.to_string()),
                    }
                    if self.session.active().map(|d| d.revision) != revision {
                        self.note_application_edit(ctx);
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                    }
                }
                _ => {}
            }
        }
        self.drain_requests();
    }
}

/// Engine key name for an egui key.
pub fn key_name(key: egui::Key) -> &'static str {
    use egui::Key::*;
    match key {
        Enter => "Enter",
        Escape => "Escape",
        Backspace => "Backspace",
        Delete => "Delete",
        Tab => "Tab",
        ArrowLeft => "Left",
        ArrowRight => "Right",
        ArrowUp => "Up",
        ArrowDown => "Down",
        Home => "Home",
        End => "End",
        PageUp => "PageUp",
        PageDown => "PageDown",
        Space => "Space",
        F2 => "F2",
        F5 => "F5",
        F7 => "F7",
        other => other.name(),
    }
}

/// Largest clipboard image accepted before allocating PNG and base64 copies.
const MAX_PASTE_IMAGE_PIXELS: usize = 16_000_000;

/// Checks the paste size before making another pixel buffer.
pub(super) fn paste_image_pixels([w, h]: [usize; 2]) -> Result<usize, String> {
    let pixels = w.checked_mul(h).ok_or_else(|| "the pasted image is too large".to_string())?;
    if pixels == 0 {
        return Err("the pasted image is empty".into());
    }
    if pixels > MAX_PASTE_IMAGE_PIXELS {
        return Err(format!("the pasted image is {w}×{h} pixels; the limit is 16 megapixels"));
    }
    Ok(pixels)
}

/// Encodes a clipboard image as the PNG bytes `insert.picture` stores.
pub(super) fn color_image_png(image: &egui::ColorImage) -> Result<Vec<u8>, String> {
    let pixels = paste_image_pixels(image.size)?;
    if image.pixels.len() != pixels {
        return Err("the pasted image has incomplete pixel data".into());
    }
    let [w, h] = image.size;
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
    Ok(deckcraft_render::Image { width: w as u32, height: h as u32, pixels: rgba }.to_png())
}
