use super::files::in_places;
use super::info::{SAVE_TYPES, task_row};
use super::{Backstage, ExportTask, Icon, PrintScope, SlideApp, Ui, Value, json};
use crate::thumb_source::{DeckThumbs, ThumbKey, paint, thumbnails};
use craft::behavior::{ColumnWidth, Selection, SelectionChange, keyed};
use craft::ui::buttons::{Arrangement, Button, Link};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, Entry, Gap, LeastWidth, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing,
    WrapWidth,
};
use craft::ui::display::{Divider, Picture, PictureSize, Shade, Text};
use craft::ui::fonts::FontRef;
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::{List, ListRow, ThumbAspect};
use craft::ui::patterns::form_dialogs::{PagerStep, PagerUnit, PanePager};
use craft::ui::pickers::Select;
use craft::ui::primitives::{ContentPainterCx, DocRun, DocText, PaintShape};
use craft::ui::style::{Corners, DataColor, SurfaceKind, TypeRole};
use craft::ui::text::TextField;
use egui::{Color32, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use std::sync::Arc;

/// The slides the Print page prints, in order (0-based).
pub fn print_slides(doc: &deckcraft_model::Presentation, bs: &Backstage, current: usize) -> Result<Vec<usize>, String> {
    let n = doc.slides.len();
    let mut v: Vec<usize> = match bs.print_scope {
        PrintScope::All => (0..n).collect(),
        PrintScope::Current => vec![current.min(n.saturating_sub(1))],
        PrintScope::Custom => deckcraft_engine::cmd::file::parse_slide_range(&bs.print_range, n).map_err(|e| e.to_string())?,
    };
    if !bs.print_hidden && bs.print_scope != PrintScope::Current {
        v.retain(|i| doc.slides.get(*i).is_some_and(|s| !s.hidden));
    }
    Ok(v)
}

/// Handout slides per page for a `print_layout` id (`h3` → 3).
fn per_page(layout: &str) -> usize {
    layout.strip_prefix('h').and_then(|n| n.parse::<usize>().ok()).filter(|n| matches!(n, 1 | 2 | 3 | 4 | 6 | 9)).unwrap_or(1)
}

/// The `file.export` / `app.print` params for the Print page's settings.
pub fn print_params(bs: &Backstage, slides: &[usize]) -> Value {
    let (layout, per) = match bs.print_layout {
        "notes" => ("notes", 0),
        l if l.starts_with('h') => ("handouts", per_page(l)),
        _ => ("slides", 0),
    };
    // The list is already filtered for hidden slides, so the PDF takes it as it is.
    json!({
        "layout": layout,
        "perPage": per,
        "slides": slides,
        "includeHidden": true,
        "frame": bs.print_frame,
        "paper": bs.print_paper,
        "orientation": if bs.print_landscape { "landscape" } else { "portrait" },
    })
}

/// The printed page size in points: the slide size for full-page slides, else the chosen paper.
pub fn print_page_size(bs: &Backstage, doc: &deckcraft_model::Presentation) -> (f32, f32) {
    if bs.print_layout == "slides" {
        return (doc.slide_size.width as f32, doc.slide_size.height as f32);
    }
    let (w, h) = deckcraft_engine::cmd::file::paper_size(bs.print_paper, bs.print_landscape).unwrap_or((612.0, 792.0));
    (w as f32, h as f32)
}

/// Print layouts shared with the control channel.
pub(crate) const LAYOUTS: [(&str, &str); 8] = [
    ("slides", "Full Page Slides"),
    ("notes", "Notes Pages"),
    ("h1", "Handouts (1 slide per page)"),
    ("h2", "Handouts (2 slides per page)"),
    ("h3", "Handouts (3 slides per page)"),
    ("h4", "Handouts (4 slides per page)"),
    ("h6", "Handouts (6 slides per page)"),
    ("h9", "Handouts (9 slides per page)"),
];

/// Print settings and a preview of the filtered pages, in their print order.
pub(super) fn print(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>, bs: &mut Backstage) {
    let Some((doc, current)) = app.session.active().map(|state| (state.doc.clone(), state.selection.slide)) else {
        Text::new("No presentation is open.").shade(Shade::Muted).show(ui);
        return;
    };
    const COLUMNS: [ColumnWidth; 2] = [ColumnWidth::Content, ColumnWidth::fill(1.0)];
    Grid::new(&COLUMNS).cells(CellAlign::Top).sizing(Sizing::FillWidth).show(ui, |ui, _| {
        let mut slides = print_slides(&doc, bs, current);
        let mut range_changed = false;
        Stack::new().wrap_width(WrapWidth::Column).show(ui, |ui, _| {
            let good_range = slides.as_ref().is_ok_and(|slides| !slides.is_empty());
            let detail = if app.host.files().can_pick() {
                "DeckCraft prints through a PDF: it opens in your PDF viewer, where you choose the printer."
            } else {
                "DeckCraft prints through a PDF: it downloads, ready to print from your browser or PDF viewer."
            };
<<<<<<< HEAD
            if task_row(ui, Icon::Print, "Print", "Print", detail, good_range)
                && let Ok(slides) = &slides
            {
                app.print_pdf(print_params(bs, slides));
=======
            let combo = egui::ComboBox::from_id_salt("backstage_print_scope").width(240.0).selected_text(scope).show_ui(ui, |ui| {
                for (s, label) in
                    [(PrintScope::All, "Print All Slides"), (PrintScope::Current, "Print Current Slide"), (PrintScope::Custom, "Custom Range")]
                {
                    if ui.selectable_label(bs.print_scope == s, label).clicked() {
                        bs.print_scope = s;
                        bs.preview_page = 0;
                    }
                }
            });
            combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Print range"));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let l = ui.label("Slides:");
                let r = ui.add(egui::TextEdit::singleline(&mut bs.print_range).hint_text("e.g. 1-3, 5").desired_width(176.0)).labelled_by(l.id);
                if r.changed() {
                    // Typing a range picks Custom Range, as in PowerPoint.
                    bs.print_scope = if bs.print_range.trim().is_empty() { PrintScope::All } else { PrintScope::Custom };
                    bs.preview_page = 0;
                }
            });
            ui.add_space(4.0);
            let layout = LAYOUTS.iter().find(|l| l.0 == bs.print_layout).map_or("Full Page Slides", |l| l.1);
            let combo = egui::ComboBox::from_id_salt("backstage_print_layout").width(240.0).selected_text(layout).show_ui(ui, |ui| {
                for (id, label) in LAYOUTS {
                    if ui.selectable_label(bs.print_layout == id, label).clicked() {
                        bs.print_layout = id;
                        bs.preview_page = 0;
                    }
                }
            });
            combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Print layout"));
            ui.add_space(4.0);
            // PowerPoint prints full-page slides on slide-shaped pages; paper and orientation are
            // for notes pages and handouts.
            ui.add_enabled_ui(bs.print_layout != "slides", |ui| {
                let paper = deckcraft_engine::cmd::file::PAPERS.iter().find(|p| p.0 == bs.print_paper).map_or("Letter", |p| p.1);
                egui::ComboBox::from_id_salt("backstage_print_paper")
                    .width(240.0)
                    .selected_text(paper)
                    .show_ui(ui, |ui| {
                        for (id, label, _) in deckcraft_engine::cmd::file::PAPERS {
                            if ui.selectable_label(bs.print_paper == id, label).clicked() {
                                bs.print_paper = id;
                            }
                        }
                    })
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Paper size"));
                ui.add_space(4.0);
                let orient = if bs.print_landscape { "Landscape Orientation" } else { "Portrait Orientation" };
                egui::ComboBox::from_id_salt("backstage_print_orientation")
                    .width(240.0)
                    .selected_text(orient)
                    .show_ui(ui, |ui| {
                        for (land, label) in [(false, "Portrait Orientation"), (true, "Landscape Orientation")] {
                            if ui.selectable_label(bs.print_landscape == land, label).clicked() {
                                bs.print_landscape = land;
                            }
                        }
                    })
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Orientation"));
            });
            ui.add_space(4.0);
            if ui.checkbox(&mut bs.print_hidden, "Print Hidden Slides").changed() {
                bs.preview_page = 0;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
            }
            Text::new("Settings").role(TypeRole::Heading).show(ui);
            FieldGroup::new("Settings").show(ui, |ui, _| {
                let scopes = [
                    Entry::new(PrintScope::All, "Print All Slides"),
                    Entry::new(PrintScope::Current, "Print Current Slide"),
                    Entry::new(PrintScope::Custom, "Custom Range"),
                ];
                Field::new("Print range").show(ui, |ui, _| {
                    range_changed |= Select::new("Print range", Bind::bound(&mut bs.print_scope), &scopes).show(ui).value().is_some();
                });
                Field::new("Slides").show(ui, |ui, _| {
                    let edit = TextField::new("Slides", Bind::bound(&mut bs.print_range)).placeholder("e.g. 1-3, 5").show(ui);
                    if edit.value().is_some() {
                        bs.print_scope = if bs.print_range.trim().is_empty() { PrintScope::All } else { PrintScope::Custom };
                        range_changed = true;
                    }
                });
                let layouts: Vec<_> = LAYOUTS.iter().map(|(id, label)| Entry::new(*id, *label)).collect();
                Field::new("Print layout").show(ui, |ui, _| {
                    Select::new("Print layout", Bind::bound(&mut bs.print_layout), &layouts).show(ui);
                });
                let paper: Vec<_> = deckcraft_engine::cmd::file::PAPERS.iter().map(|(id, label, _)| Entry::new(*id, *label)).collect();
                Field::new("Paper size").show(ui, |ui, _| {
                    Select::new("Paper size", Bind::bound(&mut bs.print_paper), &paper).enabled(bs.print_layout != "slides").show(ui);
                });
                let orientations = [Entry::new(false, "Portrait Orientation"), Entry::new(true, "Landscape Orientation")];
                Field::new("Orientation").show(ui, |ui, _| {
                    Select::new("Orientation", Bind::bound(&mut bs.print_landscape), &orientations).enabled(bs.print_layout != "slides").show(ui);
                });
            });
            range_changed |= Checkbox::new(Bind::bound(&mut bs.print_hidden)).label("Print Hidden Slides").show(ui).value().is_some();
            Checkbox::new(Bind::bound(&mut bs.print_frame)).label("Frame Slides").show(ui);
            if Link::new("Edit Header & Footer").show(ui).clicked() {
                let _ = app.run("app.dialog", json!({"id": "headerFooter"}));
            }
        });
        if range_changed {
            slides = print_slides(&doc, bs, current);
        }
        Stack::new().sizing(Sizing::FillWidth).show(ui, |ui, _| match &slides {
            Err(reason) => {
                Text::new(reason.clone()).shade(Shade::Muted).show(ui);
                preview(ui, bs, doc.clone(), &[]);
            }
            Ok(slides) => {
                if slides.is_empty() {
                    Text::new("Nothing to print: every slide in the range is hidden.").shade(Shade::Muted).show(ui);
                }
                preview(ui, bs, doc.clone(), slides);
            }
        });
    });
}

/// A page index addresses chunks of the filtered order, never slide identities.
fn preview(ui: &mut Ui, bs: &mut Backstage, doc: Arc<deckcraft_model::Presentation>, slides: &[usize]) {
    let layout = bs.print_layout;
    let per = if matches!(layout, "slides" | "notes") { 1 } else { per_page(layout) };
    let mut pages = slides.chunks(per);
    let count = pages.len();
    let last = count.saturating_sub(1);
    bs.preview_page = bs.preview_page.min(last);
    let index = bs.preview_page;
    // [4, 0, 2, 3] at two per page gives [4, 0], [2, 3]; index 1 paints 2 then 3.
    let on_page = pages.nth(index).unwrap_or_default();
    let frame = bs.print_frame || layout != "slides";
    let (pw, ph) = print_page_size(bs, &doc);
    let thumbs = thumbnails(ui.ctx());
    let source = DeckThumbs::new(doc.clone(), false);
    let paint_page = |cx: &ContentPainterCx<'_>, area: Rect| {
        cx.surface(area, SurfaceKind::Canvas, Corners::All);
        if on_page.is_empty() {
            return;
        }
        let shadow_offset = vec2(2.0, 3.0);
        let room = (area.size() - shadow_offset).max(vec2(0.0, 0.0));
        let scale = (room.x / pw.max(1.0)).min(room.y / ph.max(1.0));
        let page = Rect::from_center_size(area.min + room / 2.0, vec2(pw * scale, ph * scale));
        cx.with_draw(|draw| {
            draw.fill(&PaintShape::Rect(page.translate(shadow_offset), egui::CornerRadius::ZERO), draw.role(|color| color.surface.shadow));
        });
        cx.data_shapes([Shape::rect_filled(page, 0.0, Color32::WHITE)]);
        let aspect = (doc.slide_size.height / doc.slide_size.width.max(1.0)) as f32;
        let draw_slide = |i: usize, rect: Rect| {
            if let Some(slide) = doc.slides.get(i) {
                paint(cx, rect, ThumbKey::Slide(slide.id), &thumbs, &source);
                if frame {
                    cx.data_shapes([Shape::rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::from_gray(120)), StrokeKind::Outside)]);
                }
            }
        };
        match layout {
            "slides" => {
                if let Some(i) = on_page.first() {
                    draw_slide(*i, page);
                }
            }
            "notes" => {
                if let Some(i) = on_page.first() {
                    let width = page.width() * 0.75;
                    let rect =
                        Rect::from_min_size(pos2(page.center().x - width / 2.0, page.top() + page.height() * 0.08), vec2(width, width * aspect));
                    draw_slide(*i, rect);
                    let notes = doc.slides.get(*i).map(|slide| slide.notes_text()).unwrap_or_default();
                    let text_rect = Rect::from_min_max(
                        pos2(page.left() + page.width() * 0.12, rect.bottom() + 20.0 * scale),
                        page.max - vec2(page.width() * 0.12, 30.0 * scale),
                    );
                    let runs = [DocRun::new(notes, FontRef::proportional(), (11.0 * scale).clamp(5.0, 13.0), DataColor::new(Color32::from_gray(30)))];
                    let mut text = DocText::new(&runs);
                    text.wrap = Some(text_rect.width());
                    let galley = cx.layout(&text);
                    cx.clipped(text_rect, |cx| cx.with_draw(|draw| draw.galley(text_rect.min, &galley)));
                }
            }
            _ => {
                let (cols, rows) = match per {
                    1 => (1, 1),
                    2 => (1, 2),
                    3 => (1, 3),
                    4 => (2, 2),
                    6 => (2, 3),
                    _ => (3, 3),
                };
                let inner = page.shrink2(vec2(page.width() * 0.08, page.height() * 0.07));
                let slide_area = if per == 3 { Rect::from_min_size(inner.min, vec2(inner.width() * 0.5, inner.height())) } else { inner };
                let cell = vec2(slide_area.width() / cols as f32, slide_area.height() / rows as f32);
                for (k, i) in on_page.iter().enumerate() {
                    let (column, row) = ((k % cols) as f32, (k / cols) as f32);
                    let rect = Rect::from_min_size(slide_area.min + vec2(column * cell.x, row * cell.y), cell).shrink(cell.x.min(cell.y) * 0.08);
                    let width = rect.width().min(rect.height() / aspect.max(0.01));
                    let slide_rect = Rect::from_center_size(rect.center(), vec2(width, width * aspect));
                    draw_slide(*i, slide_rect);
                    if per == 3 {
                        for line in 1..=5 {
                            let y = slide_rect.top() + slide_rect.height() * line as f32 / 6.0;
                            cx.data_shapes([Shape::line_segment(
                                [pos2(inner.center().x + 10.0, y), pos2(inner.right(), y)],
                                Stroke::new(0.8, Color32::from_gray(150)),
                            )]);
                        }
                    }
                }
            }
        }
    };
    Stack::new().sizing(Sizing::FillWidth).gap(Gap::Row).show(ui, |ui, _| {
        Picture::painter("Print preview", ThumbAspect::from_ratio(pw / ph.max(1.0)), paint_page).extent(PictureSize::Fit).show(ui);
        // PanePager reports only the input delivered to this pass; a second pass cannot repeat its step.
        match (PanePager {
            shown: if count == 0 { 0 } else { index + 1 },
            count,
            shown_label: None,
            back: index > 0,
            next: index < last,
            unit: PagerUnit::Page,
        })
        .show(ui)
        {
            Some(PagerStep::Back) => bs.preview_page = index.saturating_sub(1),
            Some(PagerStep::Next) => bs.preview_page = (index + 1).min(last),
            None => {}
        }
    });
}

/// A required choice keeps its value when the list clears, while all selection changes use one mapping.
fn choose(
    ui: &mut Ui,
    label: &'static str,
    rows: &[(&'static str, &'static str, &'static str, Option<Icon>)],
    current: &'static str,
) -> &'static str {
    let source = keyed(rows, |row| row.0).with_text(|row| std::borrow::Cow::Borrowed(row.1));
    let output = List::new(label)
        .select(SelectMode::Single)
        .sizing(Sizing::Content)
        .natural_height(true)
        .selection(Bind::given(Selection::single(current)))
        .show_items(ui, &source, &mut |key, _| {
            let (_, label, detail, icon) = rows.iter().find(|row| row.0 == *key).copied().unwrap_or(("", "", "", None));
            let mut row = ListRow::new(label);
            if !detail.is_empty() {
                row = row.lines(detail);
            }
            if let Some(icon) = icon {
                row = row.icon(icon.id().into());
            }
            row
        });
    let mut selected = Some(current);
    for event in output.events {
        if let CollectionEvent::Selection { change, .. } = event {
            match change {
                SelectionChange::Set(keys) => selected = keys.last().copied(),
                SelectionChange::Toggle(key) => selected = if selected == Some(key) { None } else { Some(key) },
                SelectionChange::Clear => selected = None,
                _ => {}
            }
        }
    }
    selected.unwrap_or(current)
}

/// Export a copy as a PDF, handouts or a selected document or picture type.
pub(super) fn export(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>, bs: &mut Backstage) {
    // The tasks stand as Open's places do: a side-menu-wide list, a rule, then the chosen task.
    Row::new().fill_width().show(ui, |ui, _| {
        let tasks = [
            ("pdf", "Create PDF Document", "", Some(Icon::File)),
            ("handouts", "Create Handouts", "", Some(Icon::Notes)),
            ("type", "Change File Type", "", Some(Icon::Export)),
        ];
        let current = match bs.export {
            ExportTask::Pdf => "pdf",
            ExportTask::Handouts => "handouts",
            ExportTask::FileType => "type",
        };
        Stack::new().least_width(LeastWidth::SideMenu).show(ui, |ui, _| {
            bs.export = match in_places(ui, |ui| choose(ui, "Export", &tasks, current)) {
                "handouts" => ExportTask::Handouts,
                "type" => ExportTask::FileType,
                _ => ExportTask::Pdf,
            };
        });
        let _ = Divider::vertical().show(ui);
        Stack::new().wrap_width(WrapWidth::Column).show(ui, |ui, _| match bs.export {
            ExportTask::Pdf => {
                Text::new("Create a PDF Document").role(TypeRole::Heading).show(ui);
                Text::new("• Keeps the layout, fonts and pictures").show(ui);
                Text::new("• Opens on any device with a PDF viewer").show(ui);
                Text::new("• The presentation keeps its own file").show(ui);
                Checkbox::new(Bind::bound(&mut bs.pdf_hidden)).label("Include hidden slides").show(ui);
                if Button::new("Create PDF").icon(Icon::File.id()).arrangement(Arrangement::Stacked).show(ui).clicked() {
                    app.export_as("pdf", json!({"includeHidden": bs.pdf_hidden}));
                }
            }
            ExportTask::Handouts => {
                Text::new("Create Handouts").role(TypeRole::Heading).show(ui);
                Text::new("• Several slides on each page of a PDF").show(ui);
                Text::new("• Three a page leaves lines for notes").show(ui);
                Text::new("• Print them for your audience").show(ui);
                let entries: Vec<_> = LAYOUTS
                    .iter()
                    .filter(|(id, _)| id.starts_with('h'))
                    .map(|(id, _)| {
                        let per = per_page(id);
                        let label = if per == 1 { "1 slide per page".to_string() } else { format!("{per} slides per page") };
                        Entry::new(per as u8, label)
                    })
                    .collect();
                Field::new("Slides per page").show(ui, |ui, _| {
                    Select::new("Slides per page", Bind::bound(&mut bs.handouts_per_page), &entries).show(ui);
                });
                if Button::new("Create Handouts").icon(Icon::Notes.id()).arrangement(Arrangement::Stacked).show(ui).clicked() {
                    app.export_as("pdf", json!({"layout": "handouts", "perPage": bs.handouts_per_page}));
                }
<<<<<<< HEAD
            }
            ExportTask::FileType => {
                Text::new("Change File Type").role(TypeRole::Heading).show(ui);
                let types: Vec<_> =
                    SAVE_TYPES.iter().copied().filter(|entry| entry.0 != "pdf").map(|(id, label, detail)| (id, label, detail, None)).collect();
                bs.file_type = choose(ui, "File type", &types, bs.file_type);
                let png = matches!(bs.file_type, "png" | "pngAll");
                if png {
                    Checkbox::new(Bind::bound(&mut bs.png_transparent))
                        .label("Transparent background")
                        .tooltip("Leave the slide background out: only what is on the slide is drawn")
                        .show(ui);
=======
                ExportTask::Handouts => {
                    ui.label(RichText::new("Create Handouts").font(theme::font(16.0)).color(t.text));
                    bullets(ui, &["Several slides on each page of a PDF", "Three a page leaves lines for notes", "Print them for your audience"]);
                    let combo = egui::ComboBox::from_id_salt("backstage_handouts")
                        .width(240.0)
                        .selected_text(format!("{} slides per page", bs.handouts_per_page))
                        .show_ui(ui, |ui| {
                            for n in [1u8, 2, 3, 4, 6, 9] {
                                if ui.selectable_label(bs.handouts_per_page == n, format!("{n} slides per page")).clicked() {
                                    bs.handouts_per_page = n;
                                }
                            }
                        });
                    combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Slides per page"));
                    ui.add_space(10.0);
                    if square_button(ui, Icon::Notes, "Create Handouts", true).clicked() {
                        app.export_as("pdf", json!({"layout": "handouts", "perPage": bs.handouts_per_page}));
                    }
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                }
                if Button::new("Save As")
                    .icon(Icon::SaveAs.id())
                    .arrangement(Arrangement::Stacked)
                    .enabled(types.iter().any(|entry| entry.0 == bs.file_type))
                    .show(ui)
                    .clicked()
                {
                    let extra = if png && bs.png_transparent { json!({"transparentBackground": true}) } else { json!({}) };
                    app.export_as(bs.file_type, extra);
                }
            }
        });
    });
}
