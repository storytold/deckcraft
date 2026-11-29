//! The presentation window, not a second automation session, owns the editing target.
use crate::SlideApp;
use craft_wingman::{Host, Tool, commands::Action};
use serde_json::{Value, json};

impl SlideApp {
    pub(crate) fn wingman_launcher(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let button = craft_wingman::commands::launcher(ui, self.wingman_open, "Wingman");
        if button.clicked() {
            self.wingman_open = !self.wingman_open;
            if !self.wingman_open {
                self.wingman.close();
            }
        }
        button
    }

    pub(crate) fn wingman_pane(&mut self, ui: &mut egui::Ui) {
        if !self.ui.show_wingman {
            if self.wingman_open {
                self.wingman.close();
                self.wingman_open = false;
            }
            return;
        }
        if !self.wingman_open || self.session.active().is_none() {
            return;
        }
        let mut wingman = std::mem::take(&mut self.wingman);
        egui::Panel::right("wingman-pane").resizable(true).default_size(350.0).size_range(230.0..=720.0).show(ui, |ui| {
            wingman.show(ui, self);
        });
        self.wingman = wingman;
    }
}

const COMMANDS: &[Action] = &[
    Action::new("document.inspect", "Presentation", false, ""),
    Action::new("slide.inspect", "Presentation", false, "index?:index"),
    Action::new("text.find", "Presentation", false, "text:text matchCase?:boolean wholeWords?:boolean"),
    Action::new("slide.new", "Slides", true, "layout?:string at?:index title?:text body?:text"),
    Action::new("slide.go", "Slides", true, "index:index"),
    Action::new("slide.move", "Slides", true, "from:index to:index"),
    Action::new("slide.duplicate", "Slides", true, "index?:index"),
    Action::new("slide.layout", "Slides", true, "layout:string index?:index"),
    Action::new("slide.notes", "Slides", true, "text:text index?:index"),
    Action::new("slide.hide", "Slides", true, "index?:index hidden:boolean"),
    Action::new("selection.select", "Arrange", true, "id:index add?:boolean"),
    Action::new("shape.move", "Arrange", true, "ids?:ids dx:number dy:number"),
    Action::new("shape.fill", "Arrange", true, "ids?:ids color:string"),
    Action::new("insert.textBox", "Insert", true, "text:text rect?:rect"),
    Action::new("insert.table", "Insert", true, "rows:index cols:index rect?:rect"),
    Action::new("insert.chart", "Insert", true, "type?:string rect?:rect categories?:strings series?:series"),
    Action::new("chart.data", "Charts", true, "id:index categories?:strings series?:series"),
    Action::new("chart.options", "Charts", true, "id:index title?:string legend?:string dataLabels?:boolean gridlines?:boolean"),
    Action::new("shape.insert", "Insert", true, "preset:string rect:rect text?:text"),
    Action::new("text.replace", "Text", true, "text:text with:text at?:object matchCase?:boolean wholeWords?:boolean"),
    Action::new("format.bold", "Text", true, ""),
    Action::new("format.alignCenter", "Text", true, ""),
    Action::new("comment.add", "Review", true, "text:text id?:index"),
    Action::new("transition.set", "Transitions", true, "kind:string duration?:index index?:index"),
];

impl Host for SlideApp {
    fn app_name(&self) -> &'static str {
        "DeckCraft"
    }

    fn supports_visual(&self) -> bool {
        self.session.active().is_some()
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
        self.session.active().map_or_else(String::new, |d| format!("{}:{}:{:?}", d.uid, d.revision, d.selection))
    }

    fn tools(&self) -> Vec<Tool> {
        COMMANDS
            .iter()
            .filter_map(|a| {
                let cmd = deckcraft_engine::find_command(a.id)?;
                Some(a.tool(&format!("{}. {}", cmd.label, cmd.params)))
            })
            .collect()
    }

    fn reference(&self, name: &str) -> Option<Value> {
        let d = self.session.active()?;
        let slide = d.doc.slides.get(d.selection.slide)?;
        match name {
            "presentation" | "document" => Some(json!({"title":d.title(),"slideCount":d.doc.slides.len(),"slideIndex":d.selection.slide})),
            "slide" => {
                Some(json!({"index":d.selection.slide,"title":slide.title(),"notes":slide.notes_text().chars().take(4096).collect::<String>(),
                "shapes":slide.shapes.iter().take(128).map(|s| json!({"id":s.id,"name":s.name})).collect::<Vec<_>>()}))
            }
            "selection" => Some(json!({"slide":d.selection.slide,"shapes":d.selection.shapes,"text":d.selection.text,"cells":d.selection.cells})),
            _ => None,
        }
    }

    fn references(&self) -> &'static [&'static str] {
        &["presentation", "slide", "selection"]
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        if self.session.active().is_none() || self.backstage.is_some() || self.show.is_some() || self.dialog.is_some() {
            return Err("Return to the active presentation first".into());
        }
        let a = Action::find(COMMANDS, name)?;
        a.validate(args)?;
        if a.id == "insert.table" && ["rows", "cols"].iter().any(|k| !matches!(args[*k].as_u64(), Some(1..=100))) {
            return Err("Rows and columns must be in 1–100".into());
        }
        self.run(a.id, args.clone())
    }
}
