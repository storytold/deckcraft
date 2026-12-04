//! The presentation window, not a second automation session, owns the editing target.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod parity;

use crate::SlideApp;
use craft_wingman::{Host, Tool, commands::Action};
use serde_json::{Value, json};

mod catalog;
mod picture;
pub(crate) use picture::Picture;

impl SlideApp {
    pub(crate) fn wingman_tile(&mut self, ui: &mut egui::Ui, band: egui::Rect, compact: bool) {
        let mut tile =
            ui.new_child(egui::UiBuilder::new().id_salt("wingman-ribbon").max_rect(band).layout(egui::Layout::top_down(egui::Align::Center)));
        let button = craft_wingman::commands::ribbon_tile(&mut tile, &mut self.wingman_open, "Wingman", compact);
        if button.clicked() && !self.wingman_open {
            self.wingman.close();
        }
        let key = egui::Id::unique(("wingman-launcher", ui.ctx().viewport_id()));
        ui.data_mut(|d| d.insert_temp(key, button.id));
    }

    pub(crate) fn wingman_pane(&mut self, ui: &mut egui::Ui) {
        if !self.ui.show_wingman || !self.wingman_open {
            return;
        }
        let mut wingman = std::mem::take(&mut self.wingman);
        let max = (ui.available_width() * 0.65).max(160.0);
        let closed = egui::Panel::right("wingman-pane")
            .resizable(true)
            .min_size(195.0f32.min(max))
            .default_size(330.0f32.min(max))
            .max_size(max)
            .frame(egui::Frame::NONE.fill(crate::theme::Tokens::get(ui.ctx()).card).inner_margin(8))
            .show(ui, |ui| {
                if crate::dialogs::modal_open(ui.ctx()) || self.palette_open || self.opening.is_some() {
                    ui.weak("Wingman will resume when you return to the presentation.");
                    return false;
                }
                self.picture_bar(ui);
                wingman.show(ui, self)
            })
            .inner;
        if closed {
            self.wingman_open = false;
            let key = egui::Id::unique(("wingman-launcher", ui.ctx().viewport_id()));
            if let Some(launcher) = ui.data(|d| d.get_temp::<egui::Id>(key)) {
                ui.memory_mut(|m| m.request_focus(launcher));
            }
        }
        self.wingman = wingman;
    }
}

impl Host for SlideApp {
    fn app_name(&self) -> &'static str {
        "DeckCraft"
    }

    fn supports_visual(&self) -> bool {
        self.session.active().is_some_and(|d| d.selection.slide < d.doc.slides.len())
    }

    fn visual_png(&self) -> Result<Vec<u8>, String> {
        let d = self.session.active().ok_or("No presentation is active")?;
        let page = d.selection.slide;
        if page >= d.doc.slides.len() {
            return Err("No slide is selected".into());
        }
        let size = &d.doc.slide_size;
        let longest = size.width.max(size.height);
        if !longest.is_finite() || !(0.0..=102400.0).contains(&longest) || longest == 0.0 {
            return Err("Slide dimensions cannot be previewed safely".into());
        }
        let (png, _, _) = deckcraft_engine::cmd::file::render_png(&d.doc, page, (1024.0 / longest).min(2.0), false);
        if png.is_empty() { Err("Could not render the slide".into()) } else { Ok(png) }
    }

    fn target(&self) -> String {
        self.session.active().map_or_else(String::new, |d| format!("{}:{}:{:?}:{}", d.uid, d.revision, d.selection, self.picture_revision))
    }

    fn tools(&self) -> Vec<Tool> {
        let mut tools = catalog::tools();
        tools.push(picture::PLACE.tool("Use the user-attached image: insert at rect in slide points, replace pictures or shapeFill by ids, or background on index / all slides. See @attachment."));
        tools
    }

    fn reference(&self, name: &str) -> Option<Value> {
        let d = self.session.active()?;
        let selected = d.doc.slides.get(d.selection.slide);
        match name {
            "attachment" => Some(self.attachment_info().unwrap_or(Value::Null)),
            "presentation" | "document" => {
                Some(json!({"title":d.title(),"slideCount":d.doc.slides.len(),"slideIndex":selected.map(|_|d.selection.slide)}))
            }
            "slide" => {
                let slide = selected?;
                Some(json!({"index":d.selection.slide,"title":slide.title(),"notes":slide.notes_text().chars().take(4096).collect::<String>(),
                "shapes":slide.shapes.iter().take(128).map(|s| json!({"id":s.id,"name":s.name})).collect::<Vec<_>>()}))
            }
            "selection" => {
                selected.map(|_| json!({"slide":d.selection.slide,"shapes":d.selection.shapes,"text":d.selection.text,"cells":d.selection.cells}))
            }
            _ => None,
        }
    }

    fn references(&self) -> &'static [&'static str] {
        &["presentation", "slide", "selection", "attachment"]
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        if self.session.active().is_none() || self.backstage.is_some() || self.show.is_some() || self.palette_open || self.opening.is_some() {
            return Err("Return to the active presentation first".into());
        }
        if name == "picture_useAttachment" {
            return self.place_picture(args);
        }
        let id = catalog::command(name, args)?;
        if id == "design.background" {
            self.check_background_index(args)?;
        }
        let mut result = self.run(id, args.clone())?;
        if id == "document.inspect"
            && let Some(fields) = result.as_object_mut()
        {
            fields.remove("path");
        }
        Ok(result)
    }
}
