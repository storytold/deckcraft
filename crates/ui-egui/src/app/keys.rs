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
                }
            });
        }
        // ⌘`: craft-keymap reserves it for the system's window cycling, so the catalogue drops the binding (⇧⌘` it keeps);
        // with a window per presentation the app cycles its own windows. Once per pass: the other windows are drawn
        // inside the main window's pass and see the same press.
        let next = ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: egui::Key::Backtick, pressed: true, modifiers, .. }
                    if modifiers.command && !modifiers.shift && !modifiers.alt)
            })
        });
        let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
        let id = egui::Id::unique("deckcraft.window-cycle-pass");
        let first = ctx.data_mut(|d| {
            d.get_temp::<u64>(id) != Some(pass) && {
                d.insert_temp(id, pass);
                true
            }
        });
        if next
            && first
            && self.session.documents().len() > 1
            && let Err(error) = self.run("window.next", serde_json::json!({}))
        {
            self.set_status(error);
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
                // egui 0.37 carries a clipboard image as its own event; it inserts once.
                egui::Event::PasteImage(image) if !focus::has_any(ctx) => {
                    if let Err(error) = self.paste_picture(&image) {
                        self.set_status(error);
                    }
                }
                egui::Event::Text(text) if !focus::has_any(ctx) => {
                    if self.session.active().is_some_and(|d| d.selection.text.is_some() || d.selection.shapes.len() == 1)
                        && let Err(error) = self.session.type_text(&text)
                    {
                        self.set_status(error.to_string());
                    }
                }
                // The canvas composes for a selected shape (`text_host::show_selection_ime`): the first preedit starts
                // editing it, and the framework editor takes the composition from there. A commit or deletion with
                // nothing edited is a stale one and must not replace the shape's text.
                egui::Event::Ime(egui::ImeEvent::Preedit { text, active_range_chars }) if !focus::has_any(ctx) => {
                    if self.session.active().is_some_and(|d| d.selection.text.is_none() && d.selection.shapes.len() == 1)
                        && let Err(error) = self.session.compose_text(&text, active_range_chars.map(|range| (range.start, range.end)))
                    {
                        self.set_status(error.to_string());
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
