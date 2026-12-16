//! The presenter body shared by a local window and the browser popup.

use crate::presenter::Command;
use crate::show::commands::ShowCommands;
use crate::show::{Blank, GridSource};
use craft::i18n::{DateStyle, DateTime, TimeZone, Word, WordTemplate};
use craft::theme::Mode;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::contract::{BodyCx, Gap, Pad, Props as _, Scroll, Show as _, ShowContainer as _, ThemeScope};
use craft::ui::display::{Picture, PictureSize, Shade, Text};
use craft::ui::layout::{CellAlign, RowAlign};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::primitives::{CachedTexture, PaintShape, StrokeWidth, TextRun};
use craft::ui::runtime::commands::{CommandScope, CommandSet as _, CommandState, Commands as _};
use craft::ui::runtime::keys::{Intent, with_window_intents};
use craft::ui::style::{DataColor, SurfaceKind, TypeRole};
use deckcraft_model::text::TextBody;

/// The command scope installed by each presenter window, including a browser popup.
pub const SHOW_SCOPE: CommandScope = ShowCommands::SCOPE;

/// The current slide picture state.
#[derive(Clone, Copy)]
pub enum PreviewPic<'a> {
    /// The current picture is ready.
    Shown(&'a CachedTexture),
    /// The picture is being prepared.
    Pending,
}

/// The next slide picture state.
#[derive(Clone, Copy)]
pub enum NextPic<'a> {
    /// The next picture is ready.
    Shown(&'a CachedTexture),
    /// The picture is being prepared.
    Pending,
    /// There is no next slide.
    End,
}

/// The audience state displayed by the presenter window.
pub struct PresenterModel<'a> {
    /// Document slide aspect, falling back to 16:9 for invalid values.
    pub aspect: f32,
    /// Zero-based document slide index.
    pub slide: usize,
    /// Number of slides in the document.
    pub total: usize,
    /// Whether the audience has reached the end screen.
    pub ended: bool,
    /// Presenter timer elapsed seconds.
    pub elapsed: f64,
    /// Whether the presenter timer is paused.
    pub paused: bool,
    /// Whether a paused timer restarts on the next click.
    pub timer_resume: bool,
    /// Current slide's formatted speaker notes.
    pub notes: &'a TextBody,
    /// Speaker notes size in points, relative to the editor's 12 point document base.
    pub notes_px: f32,
    /// Blank colour covering the audience picture.
    pub blank: Option<Blank>,
    /// Whether this presenter's All slides grid is open.
    pub grid: bool,
    /// Whether a click on the current picture requests a zoom.
    pub zoom_armed: bool,
    /// Whether the audience sees a zoomed part of the slide.
    pub zoomed: bool,
    /// Audience zoom bounds in unit coordinates over the current picture.
    pub zoom_frame: Option<craft::behavior::kurbo::Rect>,
    /// The frame shown to the audience.
    pub current: PreviewPic<'a>,
    /// The whole next slide, its pending state, or the end of the show.
    pub next: NextPic<'a>,
    /// Pictures for this presenter's All slides grid.
    pub slides: GridSource<'a>,
}

/// Shows presenter pictures, notes and controls.
pub fn presenter_body(ui: &mut egui::Ui, _cx: &mut BodyCx<'_>, model: &PresenterModel<'_>, out: &mut Vec<Command>) {
    Stack::new()
        .id_salt("presenter-body")
        .fill()
        .command_scope(ShowCommands::SCOPE)
        .theme(ThemeScope::new().mode(Mode::Dark))
        // The show's dark surface, as the audience letterbox and All slides sheet, so the pictures stand out.
        .surface(SurfaceKind::Canvas)
        .pad(Pad::Roomy)
        .gap(Gap::Stack)
        .show(ui, |ui, cx| {
            // Publish command states for accessibility.
            for (command, checked, title) in [
                (ShowCommands::Black, model.blank == Some(Blank::Black), "Black"),
                (ShowCommands::White, model.blank == Some(Blank::White), "White"),
                (ShowCommands::Grid, model.grid, "All slides"),
                (ShowCommands::Zoom, model.zoom_armed || model.zoomed, "Zoom"),
                (ShowCommands::Timer, model.paused, if model.paused { "Resume" } else { "Pause" }),
                (ShowCommands::TimerResume, model.timer_resume, "Resume on click"),
                (ShowCommands::FlipScreens, false, "Flip screens"),
            ] {
                let title = cx.env.resolve(&Word::plain(tl!(title)).into());
                cx.publish(command, CommandState::new().checked(checked).title(title.as_str()));
            }

            let aspect = slide_aspect(model.aspect);

            // Main content area: current slide with notes (left) and the timer above the next picture (right)
            if model.grid {
                let slides = match &model.slides {
                    GridSource::Deck { doc, thumbs, source } => GridSource::Deck { doc, thumbs, source },
                    GridSource::Pictures(pictures) => GridSource::Pictures(pictures),
                };
                if let Some(slide) = crate::show::grid::sheet(ui, slides, model.slide, aspect) {
                    out.push(Command::Goto { slide });
                }
            } else {
                pictures_and_notes(ui, model, aspect, out);
            }

            // Bottom control bar with all controls
            Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
                // Left side: wall clock and slide position; the timer sits above the next picture.
                Row::new().gap(Gap::Section).show(ui, |ui, cx| {
                    let clock = cx.env.dates().format(DateTime::from_system(std::time::SystemTime::now(), TimeZone::Local), DateStyle::TIME);
                    Text::new(clock).shade(Shade::Muted).show(ui);
                    let template = cx.env.resolve(&Word::plain("Slide {n} of {N}").into());
                    let position = WordTemplate::new(template.as_str())
                        .fill(&[("n", &model.slide.saturating_add(1).to_string()), ("N", &model.total.to_string())]);
                    Text::new(position).shade(Shade::Muted).show(ui);
                });

                // Right side: all controls
                Row::new().gap(Gap::Item).show(ui, |ui, _| {
                    // Navigation
                    Button::command(ShowCommands::Previous).label(Word::plain("◀ Previous")).show(ui);
                    Button::command(ShowCommands::Next).label(Word::plain("Next ▶")).show(ui);

                    // View controls
                    ToggleButton::command(ShowCommands::Black).show(ui);
                    ToggleButton::command(ShowCommands::White).show(ui);
                    ToggleButton::command(ShowCommands::Grid).show(ui);
                    ToggleButton::command(ShowCommands::Zoom).show(ui);
                    ToggleButton::command(ShowCommands::FlipScreens).show(ui);

                    // End
                    Button::command(ShowCommands::End).label(Word::plain(tl!("End Show"))).show(ui);
                });
            });

            while let Some((command, _)) = cx.take_command::<ShowCommands>() {
                out.push(Command::Run { command: command.id().to_owned() });
            }
            // Plain Escape is a scope escape, not a shortcut: the window's leftover one is this window's Cancel. A
            // presenter shown as a layer over the audience is the window in front, so it reads first.
            if !craft::ui::runtime::measure::active(ui.ctx()) && with_window_intents(ui.ctx(), false, |intents| intents.take(Intent::Cancel)) {
                out.push(Command::Run { command: ShowCommands::Cancel.id().to_owned() });
            }
        });
}

/// The document aspect used for pictures before and after their pixels arrive.
pub(crate) fn slide_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 { aspect } else { 16.0 / 9.0 }
}

fn pictures_and_notes(ui: &mut egui::Ui, model: &PresenterModel<'_>, aspect: f32, out: &mut Vec<Command>) {
    const COLUMNS: &[craft::behavior::ColumnWidth] = &[craft::behavior::ColumnWidth::fill(62.0), craft::behavior::ColumnWidth::fill(38.0)];
    Grid::new(COLUMNS).fill().gap(Gap::Section).cells(CellAlign::Top).show(ui, |ui, _| {
        // Left column: the current slide, then the speaker notes under it with their title bar.
        Stack::new().fill().show(ui, |ui, cx| {
            let room = ui.available_size();
            let zoom_label = cx.env.resolve(&Word::plain(tl!("Zoom")).into());
            // No weighted vertical split exists yet (lead ruling, show-w7 review 1): the notes took the next
            // column's room, so the slide keeps the larger share and the notes the rest.
            Stack::new().fill_width().room_height(room.y * 0.62).show(ui, |ui, _| {
                let image = match model.current {
                    PreviewPic::Shown(texture) => Some(texture),
                    PreviewPic::Pending => None,
                };
                let name = if model.zoom_armed { "Zoom" } else { "Current slide" };
                let response = Picture::painter(Word::plain(name), ThumbAspect::from_ratio(aspect), |cx, rect| {
                    if let Some(texture) = image {
                        cx.picture(texture.id, rect, texture.uv(), 0.0);
                    } else {
                        cx.surface(rect, SurfaceKind::Sunken, craft::ui::style::Corners::None);
                    }
                    cx.with_draw(|draw| {
                        if let Some(window) = model.zoom_frame {
                            let point = |x: f64, y: f64| egui::pos2(rect.min.x + x as f32 * rect.width(), rect.min.y + y as f32 * rect.height());
                            let mark = egui::Rect::from_min_max(point(window.x0, window.y0), point(window.x1, window.y1));
                            draw.stroke(&PaintShape::Rect(mark, egui::CornerRadius::ZERO), StrokeWidth::Medium, DataColor::new(egui::Color32::WHITE));
                        }
                        if let Some(blank) = model.blank {
                            let color = match blank {
                                Blank::Black => egui::Color32::BLACK,
                                Blank::White => egui::Color32::WHITE,
                            };
                            draw.data_fill(&PaintShape::Rect(rect, egui::CornerRadius::ZERO), DataColor::new(color));
                        }
                    });
                })
                .extent(PictureSize::Fit)
                .show(ui);
                if model.zoom_armed {
                    let hit = ui.interact(response.rect, response.id.with("zoom"), egui::Sense::click());
                    hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, zoom_label.as_str()));
                    if !craft::ui::runtime::measure::active(ui.ctx())
                        && hit.clicked()
                        && let Some(point) = hit.interact_pointer_pos()
                        && response.rect.width() > 0.0
                        && response.rect.height() > 0.0
                    {
                        out.push(Command::Zoom {
                            x: (point.x - response.rect.min.x) / response.rect.width(),
                            y: (point.y - response.rect.min.y) / response.rect.height(),
                        });
                    }
                }
            });
            // The notes title bar: "Notes:" at the start edge, the font-size setting at the end.
            Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
                Text::new(Word::plain(tl!("Notes:"))).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                Row::new().gap(Gap::Item).show(ui, |ui, _| {
                    Text::new(Word::plain(tl!("Font size:"))).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                    Button::command(ShowCommands::NotesSmaller).label(Word::plain(tl!("A-"))).show(ui);
                    Text::new(format!("{:.0}pt", model.notes_px)).shade(Shade::Muted).show(ui);
                    Button::command(ShowCommands::NotesLarger).label(Word::plain(tl!("A+"))).show(ui);
                });
            });
            let mut notes = crate::notes::to_notes(model.notes);
            Stack::new().fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
                // A display, not a field: disabled, the editor takes no focus stop and its widget only hovers, so a
                // press on the notes leaves focus where it was and every button keeps working.
                craft::text::ui::notes::NotesEditor::new(Word::plain(tl!("Notes")), &mut notes)
                    .read_only(true)
                    .enabled(false)
                    .zoom(model.notes_px / 12.0)
                    .show(ui);
            });
        });
        // Right column: the timer above the next picture, which fills the room below it.
        Stack::new().fill().gap(Gap::Stack).show(ui, |ui, cx| {
            Row::new().gap(Gap::Item).show(ui, |ui, _| {
                Text::new(crate::show::format_elapsed(model.elapsed))
                    .role(TypeRole::Heading)
                    .shade(if model.paused { Shade::Muted } else { Shade::Normal })
                    .show(ui);
                ToggleButton::command(ShowCommands::Timer).show(ui);
                Button::command(ShowCommands::TimerReset).label(Word::plain(tl!("Reset"))).show(ui);
                ToggleButton::command(ShowCommands::TimerResume).show(ui);
            });
            Text::new(Word::plain(tl!("Next"))).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
            let end = cx.env.resolve(&Word::plain(tl!("End of slide show")).into());
            Stack::new().fill().show(ui, |ui, _| {
                Picture::painter(Word::plain("Next slide"), ThumbAspect::from_ratio(aspect), |cx, rect| match model.next {
                    NextPic::Shown(texture) => cx.picture(texture.id, rect, texture.uv(), 0.0),
                    NextPic::Pending | NextPic::End => {
                        cx.surface(rect, SurfaceKind::Panel, craft::ui::style::Corners::None);
                        if matches!(model.next, NextPic::End) {
                            cx.with_draw(|draw| {
                                draw.text(rect, &TextRun::new(end.as_str()).role(TypeRole::Caption).align(craft::ui::primitives::HAlign::Center));
                            });
                        }
                    }
                })
                .extent(PictureSize::Fit)
                .show(ui);
            });
        });
    });
}
