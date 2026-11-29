use super::{Backstage, Icon, Outcome, Page, SlideApp, Ui, Value, json};
use crate::app::files::SaveOutcome;
use craft::behavior::ColumnWidth;
use craft::ui::buttons::{Arrangement, Button, Link};
use craft::ui::contract::{Bind, BodyCx, Entry, FieldLayout, LabelScheme, Props as _, Show as _, ShowContainer as _, Sizing, WrapWidth};
use craft::ui::display::{Picture, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::primitives::Span;
use craft::ui::runtime::commands::{ClipItem, ClipboardHandle};
use craft::ui::runtime::focus;
use craft::ui::style::{TypeRole, Variant};
use craft::ui::text::TextField;

/// Save As and Change File Type: (id for [`SlideApp::export_as`], label, detail).
pub const SAVE_TYPES: [(&str, &str, &str); 9] = [
    ("pptx", "PowerPoint Presentation (*.pptx)", "Opens in PowerPoint and other presentation apps"),
    ("deckcraft", "DeckCraft Presentation (*.deckcraft)", "DeckCraft's own format: everything is kept"),
    ("pdf", "PDF (*.pdf)", "A fixed copy that keeps its layout on any device"),
    ("outline", "Outline (*.txt)", "The slide titles and bullet text as plain text"),
    ("rtf", "Outline/RTF (*.rtf)", "The slide titles and bullet text for word processors"),
    ("png", "PNG Picture (*.png)", "The current slide as a picture"),
    ("jpeg", "JPEG Picture (*.jpg)", "The current slide as a compressed picture"),
    ("pngAll", "PNG Pictures, all slides (*.png)", "Every slide as its own picture"),
    ("jpegAll", "JPEG Pictures, all slides (*.jpg)", "Every slide as its own compressed picture"),
];

/// Info page properties: (`file.properties` key, label, hint).
pub(super) const PROPERTIES: [(&str, &str, &str); 7] = [
    ("title", "Title", "Add a title"),
    ("subject", "Subject", "Specify the subject"),
    ("keywords", "Tags", "Add a tag"),
    ("category", "Categories", "Add a category"),
    ("company", "Company", "Specify the company"),
    ("comments", "Comments", "Add comments"),
    ("author", "Author", "Add an author"),
];

/// A task's action beside its heading and explanation, sized by the controls and content.
pub(super) fn task_row(ui: &mut Ui, icon: Icon, label: &'static str, title: &'static str, detail: &'static str, enabled: bool) -> bool {
    Row::new()
        .show(ui, |ui, _| {
            let pressed = Button::new(label).icon(icon.id()).arrangement(Arrangement::Stacked).enabled(enabled).show(ui).clicked();
            Stack::new().wrap_width(WrapWidth::Column).show(ui, |ui, _| {
                Text::new(title).role(TypeRole::Heading).show(ui);
                Text::new(detail).shade(Shade::Muted).show(ui);
            });
            pressed
        })
        .inner
        .unwrap_or(false)
}

/// The presentation's location, inspection actions and editable document properties.
pub(super) fn info(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>, bs: &mut Backstage) {
    let Ok(v) = app.session.execute("file.info", &json!({})) else {
        Text::new("No presentation is open.").shade(Shade::Muted).show(ui);
        return;
    };
    let path = v.get("path").and_then(Value::as_str).map(str::to_string);
    let title = v.get("title").and_then(Value::as_str).unwrap_or("");
    let dirty = v.get("dirty").and_then(Value::as_bool).unwrap_or(false);
    Text::new(title.to_string()).role(TypeRole::Heading).show(ui);
    Text::new(path.as_deref().unwrap_or("Not saved yet").to_string()).shade(Shade::Muted).show(ui);
    if let Some(path) = &path {
        Row::new().wrap(true).show(ui, |ui, _| {
            if Button::new("Copy path").show(ui).clicked() {
                match ClipboardHandle::of(ui.ctx()).offer(&[ClipItem::Text(path.as_str().into())]) {
                    Ok(_) => app.set_status("Copied the path"),
                    Err(reason) => app.set_status(reason.to_string()),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if Button::new("Open file location").show(ui).clicked() {
                app.reveal_file(std::path::PathBuf::from(path));
            }
        });
    }
    Grid::new(&[ColumnWidth::Content, ColumnWidth::Content]).cells(CellAlign::Top).show(ui, |ui, _| {
        Stack::new().wrap_width(WrapWidth::Column).show(ui, |ui, _| {
            if task_row(
                ui,
                Icon::Accessibility,
                "Check for Issues",
                "Inspect Presentation",
                "Before you share it, check the presentation for things people with disabilities might find hard to read.",
                true,
            ) {
                let _ = app.run("app.dialog", json!({"id": "accessibility"}));
            }
            let (detail, enabled) = match (dirty, path.is_some()) {
                (false, _) => ("There are no unsaved changes.", false),
                (true, true) => ("This presentation has unsaved changes. Revert goes back to the saved file.", true),
                (true, false) => ("This presentation has never been saved.", false),
            };
            if task_row(ui, Icon::ResetSlide, "Revert", "Manage Presentation", detail, enabled) {
                let _ = app.run("file.revert", json!({}));
            }
        });
        Stack::new().show(ui, |ui, _| {
            Text::new("Properties").role(TypeRole::Heading).show(ui);
            let props = v.get("properties").cloned().unwrap_or_default();
            FieldGroup::new("Properties").labels(LabelScheme::Inspector).show(ui, |ui, _| {
                let readout = |ui: &mut Ui, label: &'static str, value: String| {
                    Field::new(label).layout(FieldLayout::Beside).value(value.clone()).show(ui, |ui, _| {
                        Text::new(value.clone()).show(ui);
                    });
                };
                if let Some(size) = v.get("bytes").and_then(Value::as_u64).map(format_bytes) {
                    readout(ui, "Size", size);
                }
                readout(ui, "Slides", v.get("slides").and_then(Value::as_u64).unwrap_or(0).to_string());
                readout(ui, "Hidden slides", v.get("hiddenSlides").and_then(Value::as_u64).unwrap_or(0).to_string());
                for (i, (key, label, hint)) in PROPERTIES.iter().enumerate() {
                    let saved = props.get(*key).and_then(Value::as_str).unwrap_or("").to_string();
                    let Some(draft) = bs.props.get_mut(i) else { continue };
                    Field::new(*label).id_salt(*key).layout(FieldLayout::Beside).show(ui, |ui, _| {
                        let response = TextField::new(*label, Bind::bound(draft)).placeholder(*hint).show(ui);
                        if (response.text_lost_focus || response.submitted) && *draft != saved {
                            // Losing focus can precede this field's body, so its draft must commit before it is refreshed.
                            let mut params = serde_json::Map::new();
                            params.insert((*key).to_string(), json!(draft.clone()));
                            let _ = app.run("file.properties", Value::Object(params));
                        } else if !focus::is_focused(ui.ctx(), response.response.id) && *draft != saved {
                            draft.clone_from(&saved);
                            ui.ctx().request_repaint();
                        }
                    });
                }
                readout(ui, "Location", path.clone().unwrap_or_else(|| "Not saved yet".into()));
            });
        });
    });
}

/// Commits what the Info page's property fields hold and the presentation does not: a side-menu
/// action such as Save runs before the field that is being left is drawn again (#422).
pub(super) fn commit_props(app: &mut SlideApp, bs: &Backstage) {
    if bs.page != Page::Info {
        return;
    }
    let Ok(v) = app.session.execute("file.info", &json!({})) else { return };
    let mut p = serde_json::Map::new();
    for ((key, _, _), draft) in PROPERTIES.iter().zip(&bs.props) {
        if v["properties"].get(*key).and_then(Value::as_str).unwrap_or("") != *draft {
            p.insert((*key).to_string(), json!(draft));
        }
    }
    if !p.is_empty() {
        let _ = app.run("file.properties", Value::Object(p));
    }
}

/// `1234567` → `1.2 MB`.
pub fn format_bytes(b: u64) -> String {
    match b {
        0..1024 => format!("{b} bytes"),
        1024..1_048_576 => format!("{:.1} KB", b as f64 / 1024.0),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}

<<<<<<< HEAD
/// The chosen file type enters the file coordinator with this File view's completion intent.
pub(super) fn save_as(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>, bs: &mut Backstage, out: &mut Outcome) {
    let (title, path) = app.session.active().map(|doc| (doc.title(), doc.path.clone())).unwrap_or_default();
    Text::new(title).role(TypeRole::Heading).show(ui);
    Text::new(path.as_deref().unwrap_or("Not saved yet").to_string()).shade(Shade::Muted).show(ui);
    let entries: Vec<_> = SAVE_TYPES.iter().map(|(id, label, _)| Entry::new(*id, *label)).collect();
    Field::new("Save as type").show(ui, |ui, _| {
        Select::new("Save as type", Bind::bound(&mut bs.file_type), &entries).show(ui);
=======
/// Save As: the file type, then the system Save dialog (desktop) or a download (web). A
/// presentation saved as .pptx or .deckcraft takes the new file; the other types are copies.
pub(super) fn save_as(app: &mut SlideApp, ui: &mut Ui, bs: &mut Backstage, out: &mut Outcome) {
    let t = Tokens::get(ui.ctx());
    let (title, path) = app.session.active().map(|d| (d.title(), d.path.clone())).unwrap_or_default();
    ui.label(RichText::new(&title).font(theme::font(15.0)).color(t.text));
    dim(ui, path.as_deref().unwrap_or("Not saved yet"));
    ui.add_space(14.0);
    let current = SAVE_TYPES.iter().find(|s| s.0 == bs.file_type).map_or(SAVE_TYPES[0].1, |s| s.1);
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("backstage_save_type")
            .width(340.0)
            // Every type in view: at the default height the last ones were behind a scroll.
            .height(f32::INFINITY)
            .selected_text(current)
            .show_ui(ui, |ui| {
                for (id, label, _) in SAVE_TYPES {
                    if ui.selectable_label(bs.file_type == id, label).clicked() {
                        bs.file_type = id;
                    }
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Save as type"));
        // A page that keeps the files (`host_save`) saves; plain web downloads.
        let web = app.services.pick_save.is_none() && app.services.host_save.is_none();
        let label = if web { "Download" } else { "Save" };
        let save = ui.add(egui::Button::new(RichText::new(label).color(t.accent_text)).fill(t.accent).min_size(vec2(84.0, 26.0)));
        if save
            .on_hover_text(if web {
                "Download the file"
            } else if app.services.host_save.is_some() {
                "Save to the page"
            } else {
                "Choose where to save"
            })
            .clicked()
        {
            let fmt = bs.file_type;
            let done = if matches!(fmt, "pptx" | "deckcraft") {
                // A save bumps the revision, also one under the same name that leaves the path
                // and the dirty flag as they were; a cancelled dialog or a failed save doesn't.
                let snapshot = |app: &SlideApp| app.session.active().map(|d| (d.path.clone(), d.is_dirty(), d.revision));
                let before = snapshot(app);
                app.save_as_dialog(fmt);
                web || snapshot(app) != before
            } else {
                app.export_as(fmt, json!({}))
            };
            if done {
                out.close = true;
            }
        }
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    });
    let files = app.host.files();
    let download = files.browser_saves() && !files.saves_to_page();
    let hint = if files.saves_to_page() {
        "Save to the page"
    } else if download {
        "Download the file"
    } else {
        "Choose where to save"
    };
    if Button::new(if download { "Download" } else { "Save" }).variant(Variant::PRIMARY).tooltip(hint).show(ui).clicked() {
        let format = bs.file_type;
        let result = if matches!(format, "pptx" | "deckcraft") {
            app.backstage_save_as(format, bs.instance.clone())
        } else {
            app.backstage_export_as(format, json!({}), bs.instance.clone())
        };
        match result {
            SaveOutcome::Saved | SaveOutcome::Downloaded => out.close = true,
            SaveOutcome::Failed(reason) => app.set_status(reason),
            SaveOutcome::Cancelled | SaveOutcome::Pending => {}
        }
    }
    if let Some((_, _, detail)) = SAVE_TYPES.iter().find(|entry| entry.0 == bs.file_type) {
        Text::new(*detail).shade(Shade::Muted).show(ui);
    }
}

/// Product information, project links, credits and appearance preferences.
pub(super) fn about(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>) {
    Row::new().wrap(true).show(ui, |ui, _| {
        Stack::new().wrap_width(WrapWidth::Column).show(ui, |ui, _| {
            Text::new("Product Information").role(TypeRole::Heading).show(ui);
            Row::new().show(ui, |ui, _| {
                Picture::svg("DeckCraft", include_bytes!("../../../../assets/app-icon/deckcraft-mark.svg")).show(ui);
                Text::styled(vec![Span::new("DeckCraft").strong()]).role(TypeRole::Display).show(ui);
            });
            Text::new(crate::dialogs::version_line()).shade(Shade::Muted).show(ui);
            Text::new("Open source under MIT OR Apache-2.0. Not affiliated with Microsoft.").shade(Shade::Muted).show(ui);
            if task_row(ui, Icon::Help, "Credits", "Credits", "The people and models who built DeckCraft.", true) {
                let _ = app.run("app.about", json!({}));
            }
            for (label, url) in
                [("Join our community on Discord", deckcraft_engine::links::DISCORD), ("Source on GitHub", deckcraft_engine::links::GITHUB)]
            {
                Link::new(label).url(url).show(ui);
            }
        });
<<<<<<< HEAD
        Stack::new().sizing(Sizing::Content).show(ui, |ui, _| {
            Text::new("Appearance").role(TypeRole::Heading).show(ui);
            let dark = app.ui.brightness == crate::state::Brightness::Dark;
            let entries = [Entry::new(false, "Light"), Entry::new(true, "Dark")];
            if let Some(on) = Select::new("Appearance", Bind::given(dark), &entries).show(ui).value() {
                let _ = app.run("view.dark", json!({"on": on}));
            }
=======
        ui.add_space(40.0);
        ui.vertical(|ui| {
            ui.set_width(340.0);
            heading(ui, "Appearance");
            let dark = app.ui.brightness == theme::Brightness::Dark;
            egui::ComboBox::from_id_salt("backstage_appearance")
                .width(260.0)
                .selected_text(if dark { "Dark" } else { "Light" })
                .show_ui(ui, |ui| {
                    for (on, label) in [(false, "Light"), (true, "Dark")] {
                        if ui.selectable_label(dark == on, label).clicked() {
                            let _ = app.run("view.dark", json!({"on": on}));
                        }
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Appearance"));
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
        });
    });
}
