use super::{Mods, SlideApp, qat};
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
        if self.session.active().is_none() || self.backstage_open() {
            return;
        }
        for event in ctx.input(|input| input.events.clone()) {
            if crate::dialogs::modal_open(ctx) || self.palette_open || self.backstage_open() {
                break;
            }
            diag(format_args!("keyboard event {event:?} focus={}", focus::has_any(ctx)));
            match event {
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    let mods =
                        Mods { shift: modifiers.shift, alt: modifiers.alt, cmd: modifiers.command || (!self.session.mac_keys && modifiers.ctrl) };
                    if !self.session.mac_keys
                        && !mods.cmd
                        && !mods.shift
                        && mods.alt
                        && self.session.active().is_some_and(|d| d.selection.text.is_none())
                        && let Some(index) = QAT_CLAIMS.iter().position(|chord| chord.to_egui_shortcut().logical_key == key)
                    {
                        qat::run_index(self, index);
                        continue;
                    }
                    if key == egui::Key::Tab && !focus::has_any(ctx) {
                        // The slide has the keyboard, so Tab is ours (indent, tab character, next
                        // shape). Left to egui it would also focus the first ribbon widget, and
                        // every key after it would go there instead of the slide (#78).
                        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    }
                    if focus::has_any(ctx) {
                        continue;
                    }
                    if let Err(error) = self.session.key(key_name(key), mods) {
                        self.set_status(error.to_string());
                    }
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
                _ => {}
            }
        }
        self.drain_requests();
    }
}

/// Temporary: prints `what` for the running test, in the form `diag-cut.py` reads.
pub(crate) fn diag(what: std::fmt::Arguments<'_>) {
    let thread = std::thread::current();
    if let Some(test) = thread.name().and_then(|name| name.strip_prefix("tests::")) {
        eprintln!("DIAG {test}: {what}");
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
