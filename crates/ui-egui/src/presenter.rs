//! Bounded presenter-window messages. The audience owns the show; the remote window
//! receives previews and sends input, never a second independently advancing show.
use serde::{Deserialize, Serialize};

pub const MAX_PREVIEW_SIDE: usize = 640;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}
impl Preview {
    pub fn from_image(image: &egui::ColorImage) -> Option<Self> {
        let [w, h] = image.size;
        if w == 0 || h == 0 || w.checked_mul(h)? != image.pixels.len() {
            return None;
        }
        let scale = (MAX_PREVIEW_SIDE as f64 / w.max(h) as f64).min(1.0);
        let width = ((w as f64 * scale) as usize).max(1);
        let height = ((h as f64 * scale) as usize).max(1);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let pixel = image.pixels.get((y * h / height) * w + x * w / width)?;
                rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
            }
        }
        Some(Self { width, height, rgba })
    }
    pub fn image(&self) -> Option<egui::ColorImage> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_PREVIEW_SIDE
            || self.height > MAX_PREVIEW_SIDE
            || self.width.checked_mul(self.height)?.checked_mul(4)? != self.rgba.len()
        {
            return None;
        }
        Some(egui::ColorImage::from_rgba_unmultiplied([self.width, self.height], &self.rgba))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// Document slide aspect used by both shown and pending presenter pictures.
    pub aspect: f32,
    pub slide: usize,
    pub total: usize,
    pub ended: bool,
    pub notes: deckcraft_model::TextBody,
    pub elapsed: f64,
    pub paused: bool,
    pub notes_px: f32,
    pub blank: Option<String>,
    /// All slides is open in the presenter window (#1866); the audience keeps the current slide.
    pub grid: bool,
    pub zoom_armed: bool,
    pub current: Option<Preview>,
    pub next: Option<Preview>,
    /// The All slides thumbnails, in slide order, while `grid` is on. `None` in a sent delta
    /// means "unchanged since the last snapshot the window received".
    #[serde(default)]
    pub slides: Option<Vec<Preview>>,
}

/// Images acknowledged by a successful transport send, never merely attempted images.
#[derive(Default)]
pub struct DeltaCache {
    current: Option<Preview>,
    next: Option<Preview>,
    slides: Option<Vec<Preview>>,
    token: String,
}
impl DeltaCache {
    // P3(show-w8): ss.A11
    pub fn send_base<E>(
        &mut self,
        mut snapshot: Snapshot,
        token: &str,
        refresh: bool,
        send: impl FnOnce(Snapshot, bool, bool) -> Result<(), E>,
    ) -> Result<(), E> {
        let fresh = refresh || self.token != token;
        let current_changed = fresh || self.current != snapshot.current;
        let next_changed = fresh || self.next != snapshot.next;
        let current = snapshot.current.clone();
        let next = snapshot.next.clone();
        let slides = snapshot.slides.clone();
        if !fresh && self.slides == slides {
            snapshot.slides = None;
        } else if snapshot.slides.is_none() {
            snapshot.slides = Some(Vec::new());
        }
        if !current_changed {
            snapshot.current = None;
        }
        if !next_changed {
            snapshot.next = None;
        }
        send(snapshot, current_changed, next_changed)?;
        self.current = current;
        self.next = next;
        self.slides = slides;
        self.token = token.to_owned();
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Runs a show command, including the typed slide-number commands.
    Run {
        command: String,
    },
    Key {
        name: String,
        command: bool,
        shift: bool,
        alt: bool,
        ctrl: bool,
    },
    Zoom {
        x: f32,
        y: f32,
    },
    /// A slide chosen in the presenter window's All slides grid (#1866).
    Goto {
        slide: usize,
    },
    End,
}
/// Implemented by the browser host. Native hosts retain the existing egui viewport.
pub trait Host {
    fn open(&mut self) -> Result<(), String>;
    fn is_open(&self) -> bool;
    fn commands(&mut self) -> Vec<Command>;
    fn update(&mut self, snapshot: Snapshot);
    fn close(&mut self);
}

/// The popup's independent egui renderer. It never advances a local show clock.
#[derive(Default)]
pub struct View {
    fonts: crate::uifonts::UiFonts,
    styled: bool,
    current: Option<egui::TextureHandle>,
    next: Option<egui::TextureHandle>,
    previous_current: Option<Preview>,
    previous_next: Option<Preview>,
    grid_source: Option<Vec<Preview>>,
    grid: Vec<Option<egui::TextureHandle>>,
}
impl View {
    /// Install the same interface and dynamic fallback fonts as SlideApp before layout.
    /// Font definitions take effect on the next pass; never forward input on a discarded pass.
    pub fn prepare(&mut self, ctx: &egui::Context, notes: &str) -> bool {
        if !self.styled {
            crate::theme::install_fonts_with(ctx, &self.fonts.faces);
            crate::theme::apply(ctx, &crate::theme::Tokens::dark());
            self.styled = true;
            ctx.request_discard("install presenter interface fonts before layout");
            return false;
        }
        if ctx.will_discard() {
            return false;
        }
        self.fonts.note(ctx, notes);
        if self.fonts.apply(ctx) {
            ctx.request_discard("install presenter note fallback fonts before layout");
            return false;
        }
        true
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) -> Vec<Command> {
        // P3(show-w8): ss.A11
        if !self.prepare(ui.ctx(), &snapshot.notes.text()) {
            return Vec::new();
        }
        let mut commands = Vec::new();
        let keys = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|event| if let egui::Event::Key { key, pressed: true, modifiers, .. } = event { Some((*key, *modifiers)) } else { None })
                .collect::<Vec<_>>()
        });
        for (key, modifiers) in keys {
            if snapshot.grid && matches!(key, egui::Key::Space | egui::Key::Enter) {
                // A focused thumbnail takes these to choose its slide; the show ignores them while the grid is open.
                continue;
            }
            // Consume once before widgets see Space/Enter, avoiding a second button activation.
            ui.input_mut(|i| i.consume_key(modifiers, key));
            commands.push(Command::Key {
                name: key.name().into(),
                command: modifiers.command,
                shift: modifiers.shift,
                alt: modifiers.alt,
                ctrl: modifiers.ctrl,
            });
        }
        fn update(
            ctx: &egui::Context,
            name: &str,
            previous: &mut Option<Preview>,
            texture: &mut Option<egui::TextureHandle>,
            image: &Option<Preview>,
        ) {
            if previous == image {
                return;
            }
            *previous = image.clone();
            *texture = image.as_ref().and_then(Preview::image).map(|image| ctx.load_texture(name, image, egui::TextureOptions::LINEAR));
        }
        update(ui.ctx(), "remote-current", &mut self.previous_current, &mut self.current, &snapshot.current);
        update(ui.ctx(), "remote-next", &mut self.previous_next, &mut self.next, &snapshot.next);
        let key = |name: &str| Command::Key { name: name.into(), command: false, shift: false, alt: false, ctrl: false };
        ui.horizontal_wrapped(|ui| {
            // P3(show-w8): ss.A11
            ui.heading(crate::show::format_elapsed(snapshot.elapsed));
            ui.label(format!("Slide {} of {}", snapshot.slide.saturating_add(1), snapshot.total));
            for (label, name) in [("◀ Previous", "ArrowLeft"), ("Next ▶", "ArrowRight")] {
                if ui.button(label).clicked() {
                    commands.push(key(name));
                }
            }
            if ui.button("End Show").clicked() {
                commands.push(Command::End);
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, name) in [
                (if snapshot.paused { "Resume" } else { "Pause" }, "T"),
                ("Reset", "R"),
                ("Black", "B"),
                ("White", "W"),
                ("All slides", "G"),
                ("Zoom", "Z"),
            ] {
                if ui.button(label).clicked() {
                    commands.push(key(name));
                }
            }
        });
        ui.separator();
        if snapshot.grid {
            // All slides opens here, as in the desktop Presenter View; the audience keeps the current slide.
            self.grid_ui(ui, snapshot, &mut commands);
            return commands;
        }
        ui.columns(2, |columns| {
            let left = &mut columns[0];
            if snapshot.ended {
                left.heading("End of slide show");
            } else if let Some(texture) = &self.current {
                let response = left.add(
                    egui::Image::new(texture)
                        .fit_to_exact_size(fit_preview(texture.size_vec2(), left.available_width(), left.available_height() * 0.8))
                        .sense(egui::Sense::click()),
                );
                if let Some(blank) = &snapshot.blank {
                    let color = if blank == "white" { egui::Color32::WHITE } else { egui::Color32::BLACK };
                    left.painter().rect_filled(response.rect, 0.0, color);
                }
                if snapshot.zoom_armed
                    && response.clicked()
                    && let Some(point) = response.interact_pointer_pos()
                {
                    commands.push(Command::Zoom {
                        x: (point.x - response.rect.left()) / response.rect.width().max(1.0),
                        y: (point.y - response.rect.top()) / response.rect.height().max(1.0),
                    });
                }
            }
            if snapshot.zoom_armed {
                left.label("Click the preview to zoom.");
            }
            let right = &mut columns[1];
            right.label("Next");
            if let Some(texture) = &self.next {
                right.add(egui::Image::new(texture).fit_to_exact_size(fit_preview(
                    texture.size_vec2(),
                    right.available_width(),
                    right.available_height() * 0.45,
                )));
            } else {
                right.label("End of slide show");
            }
            right.horizontal(|ui| {
                ui.label("Notes");
                if ui.button("A−").clicked() {
                    commands.push(key(egui::Key::OpenBracket.name()));
                }
                if ui.button("A+").clicked() {
                    commands.push(key(egui::Key::CloseBracket.name()));
                }
            });
            egui::ScrollArea::vertical().show(right, |ui| {
                ui.label(
                    // P3(show-w8): ss.A11
                    egui::RichText::new(if snapshot.notes.is_empty() { "No notes.".to_owned() } else { snapshot.notes.text() })
                        .size(snapshot.notes_px.clamp(10.0, 72.0)),
                );
            });
        });
        commands
    }
}
impl View {
    fn grid_ui(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot, commands: &mut Vec<Command>) {
        let slides = snapshot.slides.as_deref().unwrap_or_default();
        if self.grid_source.as_deref() != Some(slides) {
            self.grid_source = Some(slides.to_vec());
            self.grid = slides
                .iter()
                .enumerate()
                .map(|(i, p)| p.image().map(|image| ui.ctx().load_texture(format!("remote-grid-{i}"), image, egui::TextureOptions::LINEAR)))
                .collect();
        }
        ui.heading("All slides");
        ui.label("Choose a slide to show it, or press G to return.");
        if snapshot.total > crate::show::GRID_CAP {
            ui.label(format!("First {} slides", crate::show::GRID_CAP));
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, texture) in self.grid.iter().enumerate() {
                    let size = egui::vec2(160.0, 90.0);
                    let label = format!("{}", i + 1);
                    let label = if i == snapshot.slide { egui::RichText::new(label).strong() } else { egui::RichText::new(label) };
                    let response = match texture {
                        Some(t) => ui.add(egui::Button::image_and_text(
                            egui::Image::new(t).fit_to_exact_size(fit_preview(t.size_vec2(), size.x, size.y)),
                            label,
                        )),
                        None => ui.add_sized(size, egui::Button::new(label)),
                    };
                    if response.clicked() {
                        commands.push(Command::Goto { slide: i });
                    }
                }
            });
        });
    }
}
fn fit_preview(size: egui::Vec2, width: f32, height: f32) -> egui::Vec2 {
    size * (width.max(1.0) / size.x.max(1.0)).min(height.max(1.0) / size.y.max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            // P3(show-w8): ss.A11
            aspect: Default::default(),
            slide: 0,
            total: 2,
            ended: false,
            // P3(show-w8): ss.A11
            notes: deckcraft_model::TextBody::default(),
            // P3(show-w8): ss.A11
            elapsed: 0.0,
            paused: false,
            notes_px: 18.0,
            blank: None,
            grid: false,
            zoom_armed: false,
            current: Some(Preview { width: 1, height: 1, rgba: vec![255; 4] }),
            next: Some(Preview { width: 1, height: 1, rgba: vec![0; 4] }),
            slides: None,
        }
    }

    #[test]
    fn failed_transport_retries_images_and_only_success_deduplicates() {
        let mut cache = DeltaCache::default();
        let first = snapshot();
        // P3(show-w8): ss.A11
        let failed = cache.send_base(first.clone(), "session", false, |delta, current, next| {
            assert!(current && next);
            assert_eq!(delta.current, first.current);
            assert_eq!(delta.next, first.next);
            Err("serialization or postMessage failed")
        });
        assert!(failed.is_err());
        // P3(show-w8): ss.A11
        let sent = cache.send_base(first.clone(), "session", false, |delta, current, next| {
            assert!(current && next, "a failed initial send must not suppress either image");
            assert_eq!(delta.current, first.current);
            assert_eq!(delta.next, first.next);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        // P3(show-w8): ss.A11
        let sent = cache.send_base(first.clone(), "session", false, |delta, current, next| {
            assert!(!current && !next);
            assert!(delta.current.is_none() && delta.next.is_none());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let mut changed = first.clone();
        changed.current.as_mut().unwrap().rgba = vec![42; 4];
        // P3(show-w8): ss.A11
        let failed = cache.send_base(changed.clone(), "session", false, |_, current, next| {
            assert!(current && !next);
            Err(())
        });
        assert!(failed.is_err());
        // P3(show-w8): ss.A11
        let sent = cache.send_base(changed.clone(), "session", false, |delta, current, next| {
            assert!(current && !next, "unchanged retry after a failed changed-image send");
            assert_eq!(delta.current, changed.current);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
    }

    #[test]
    fn transport_refreshes_new_sessions_reloads_and_clears_previews() {
        let mut cache = DeltaCache::default();
        for (token, refresh) in [("first", false), ("second", false), ("second", true)] {
            // P3(show-w8): ss.A11
            let sent = cache.send_base(snapshot(), token, refresh, |delta, current, next| {
                assert!(current && next);
                assert!(delta.current.is_some() && delta.next.is_some());
                Ok::<_, ()>(())
            });
            assert!(sent.is_ok());
        }
        // P3(show-w8): ss.A11
        let failed = cache.send_base(snapshot(), "second", true, |_, current, next| {
            assert!(current && next);
            Err(())
        });
        // BrowserHost retains refresh_images after failure, even when the token is unchanged.
        let refresh_images = failed.is_err();
        // P3(show-w8): ss.A11
        let sent = cache.send_base(snapshot(), "second", refresh_images, |_, current, next| {
            assert!(current && next, "reload refresh must survive a failed send");
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let mut cleared = snapshot();
        cleared.current = None;
        cleared.next = None;
        // P3(show-w8): ss.A11
        let failed = cache.send_base(cleared.clone(), "second", false, |_, current, next| {
            assert!(current && next);
            Err(())
        });
        assert!(failed.is_err());
        // P3(show-w8): ss.A11
        let sent = cache.send_base(cleared.clone(), "second", false, |delta, current, next| {
            assert!(current && next, "clearing images is retried too");
            assert!(delta.current.is_none() && delta.next.is_none());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        // P3(show-w8): ss.A11
        let sent = cache.send_base(cleared, "second", false, |_, current, next| {
            assert!(!current && !next);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
    }

    #[test]
    fn popup_installs_interface_fonts_before_non_latin_note_layout() {
        let ctx = egui::Context::default();
        let mut view = View::default();
        let mut data = snapshot();
        let arabic = "\u{645}\u{631}\u{62d}\u{628}\u{627}";
        let japanese = "\u{65e5}\u{672c}\u{8a9e}";
        let korean = "\u{d55c}\u{ae00}";
        // P3(show-w8): ss.A11
        data.notes = deckcraft_model::TextBody::from_text(&format!("{arabic} {japanese} {korean}"));
        let mut installing = 0;
        let mut layouts = 0;
        for _ in 0..4 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                // P3(show-w8): ss.A11
                if !view.prepare(ui.ctx(), &data.notes.text()) {
                    installing += 1;
                    assert!(view.ui(ui, &data).is_empty(), "no commands during a discarded font-install pass");
                    return;
                }
                assert!(!ui.ctx().will_discard());
                layouts += 1;
                for (family, text) in [("Noto Sans Arabic", arabic), ("BIZ UDPGothic", japanese), ("NanumGothic", korean)] {
                    if deckcraft_fonts::CRAFT_FONTS.iter().any(|face| face.family == family) {
                        ui.ctx().fonts_mut(|fonts| {
                            for c in text.chars() {
                                assert!(fonts.has_glyph(&egui::FontId::proportional(18.0), c), "missing bundled {family} glyph {c:?}");
                            }
                        });
                    }
                }
                let _ = view.ui(ui, &data);
            });
            output.textures_delta.clear();
        }
        assert!(installing > 0 && layouts > 0, "font installation must precede an actual notes layout");
    }
    #[test]
    fn popup_input_is_forwarded_once_without_advancing_its_own_state() {
        use egui_kittest::kittest::Queryable;
        let snapshot = Snapshot {
            // P3(show-w8): ss.A11
            aspect: Default::default(),
            slide: 0,
            total: 3,
            ended: false,
            // P3(show-w8): ss.A11
            notes: deckcraft_model::TextBody::from_text("Synthetic notes"),
            // P3(show-w8): ss.A11
            elapsed: 0.0,
            paused: false,
            notes_px: 18.0,
            blank: None,
            grid: false,
            zoom_armed: false,
            current: None,
            next: None,
            slides: None,
        };
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 700.0)).build_ui_state(
            |ui, (view, snapshot, sent): &mut (View, Snapshot, Vec<Command>)| {
                sent.extend(view.ui(ui, snapshot));
            },
            (View::default(), snapshot, Vec::new()),
        );
        h.run_steps(2);
        h.get_by_label("Next ▶").click();
        h.run_steps(2);
        assert_eq!(h.state().2.len(), 1);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert_eq!(h.state().2.len(), 2, "Space must not also activate the focused Next button");
        assert_eq!(h.state().0.previous_current, None);
        assert_eq!(h.state().1.slide, 0, "only an audience snapshot changes the displayed position");
        assert!(matches!(h.state().2.last(), Some(Command::Key { name, .. }) if name == egui::Key::Space.name()));
    }

    #[test]
    fn all_slides_opens_in_the_popup_and_picks_a_slide() {
        use egui_kittest::kittest::Queryable;
        let thumb = Preview { width: 16, height: 9, rgba: vec![200; 16 * 9 * 4] };
        let mut snapshot = snapshot();
        snapshot.total = 3;
        snapshot.grid = true;
        snapshot.slides = Some(vec![thumb.clone(), thumb.clone(), thumb]);
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 700.0)).build_ui_state(
            |ui, (view, snapshot, sent): &mut (View, Snapshot, Vec<Command>)| {
                sent.extend(view.ui(ui, snapshot));
            },
            (View::default(), snapshot, Vec::new()),
        );
        h.run_steps(2);
        assert!(h.query_by_label("Notes").is_none(), "the grid replaces the presenter panes, as on desktop (#1866)");
        h.get_by_label("3").click();
        h.run_steps(2);
        assert_eq!(h.state().2, vec![Command::Goto { slide: 2 }]);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(!h.state().2.iter().any(|c| matches!(c, Command::Key { .. })), "Enter is left to the focused thumbnail");
    }

    #[test]
    fn previews_are_bounded_and_bad_dimensions_are_rejected() {
        let image = egui::ColorImage::filled([1280, 720], egui::Color32::RED);
        let p = Preview::from_image(&image).unwrap();
        assert_eq!((p.width, p.height), (640, 360));
        assert_eq!(p.image().unwrap().pixels[0], egui::Color32::RED);
        for (width, height, rgba) in [(usize::MAX, 1, vec![]), (0, 1, vec![]), (1, 1, vec![0; 3]), (641, 1, vec![0; 2564])] {
            assert!(Preview { width, height, rgba }.image().is_none());
        }
    }
}

impl Command {
    /// Reads a presenter message from the link payload.
    pub fn from_payload(text: &str) -> Option<Command> {
        let _ = (text,);
        todo!("ss.A11")
    }
    /// Writes the presenter message inside the link envelope.
    pub fn to_payload(&self) -> String {
        todo!("ss.A11")
    }
}

impl Snapshot {
    /// Reads a presenter message from the link payload.
    pub fn from_payload(text: &str) -> Option<Snapshot> {
        let _ = (text,);
        todo!("ss.A11")
    }
    /// Writes the presenter message inside the link envelope.
    pub fn to_payload(&self) -> String {
        todo!("ss.A11")
    }
}

/// A presenter snapshot with the preview changes carried by its payload.
pub struct SnapshotDelta {
    /// The current presenter state.
    pub snapshot: Snapshot,
    /// Whether the current slide preview changed.
    pub current_changed: bool,
    /// Whether the next slide preview changed.
    pub next_changed: bool,
}

/// Merges a presenter delta with the previous snapshot.
#[allow(dead_code)] // P3(show-w8): ss.A11
pub fn merge(previous: Option<&Snapshot>, delta: SnapshotDelta) -> Snapshot {
    let _ = (previous, delta);
    todo!("ss.A11")
}

impl DeltaCache {
    /// Sends a delta inside the link envelope without owning transport identity.
    /// A failed post leaves the next send requiring a full snapshot.
    pub fn send<E>(&mut self, snapshot: Snapshot, refresh: bool, send: impl FnOnce(Snapshot, bool, bool) -> Result<(), E>) -> Result<(), E> {
        let _ = (snapshot, refresh, send);
        todo!("ss.A11")
    }
}
impl SnapshotDelta {
    /// Reads the delta envelope with real booleans distinguishing omitted and cleared pictures.
    pub fn from_payload(text: &str) -> Option<SnapshotDelta> {
        let _ = text;
        todo!("ss.A11")
    }
    /// Writes the presenter delta envelope inside the link payload.
    pub fn to_payload(&self) -> String {
        todo!("ss.A11")
    }
}
