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

/// Presenter view's slide strip (#975).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripView {
    /// This window cannot show the strip (the browser's presenter popup), so it offers no toggle either.
    Unavailable,
    /// Turned off.
    Off,
    /// Shown, from the slide its scroll control moved it to, or lined up with the show when `None`.
    On {
        /// The strip's first slide after its scroll control moved it.
        first: Option<usize>,
    },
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
    /// Pictures for this presenter's All slides grid, and for its slide strip.
    pub slides: GridSource<'a>,
    /// The slide strip along the bottom.
    pub strip: StripView,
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
            for (command, checked, title) in [
                (ShowCommands::Black, model.blank == Some(Blank::Black), "Black"),
                (ShowCommands::White, model.blank == Some(Blank::White), "White"),
                (ShowCommands::Grid, model.grid, "All slides"),
                (ShowCommands::Zoom, model.zoom_armed || model.zoomed, "Zoom"),
                (ShowCommands::Timer, model.paused, if model.paused { "Resume" } else { "Pause" }),
                (ShowCommands::Strip, matches!(model.strip, StripView::On { .. }), "Slide strip"),
            ] {
                let title = cx.env.resolve(&Word::plain(tl!(title)).into());
                cx.publish(command, CommandState::new().checked(checked).title(title.as_str()));
            }
            Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
                Row::new().gap(Gap::Section).show(ui, |ui, cx| {
                    Text::new(crate::show::format_elapsed(model.elapsed))
                        .role(TypeRole::Heading)
                        .shade(if model.paused { Shade::Muted } else { Shade::Normal })
                        .show(ui);
                    let clock = cx.env.dates().format(DateTime::from_system(std::time::SystemTime::now(), TimeZone::Local), DateStyle::TIME);
                    Text::new(clock).shade(Shade::Muted).show(ui);
                    let template = cx.env.resolve(&Word::plain("Slide {n} of {N}").into());
                    let position = WordTemplate::new(template.as_str())
                        .fill(&[("n", &model.slide.saturating_add(1).to_string()), ("N", &model.total.to_string())]);
                    Text::new(position).shade(Shade::Muted).show(ui);
                });
                Row::new().gap(Gap::Item).show(ui, |ui, _| {
                    Button::command(ShowCommands::Previous).label(Word::plain("◀ Previous")).show(ui);
                    Button::command(ShowCommands::Next).label(Word::plain("Next ▶")).show(ui);
                    Button::command(ShowCommands::End).label(Word::plain(tl!("End Show"))).show(ui);
                });
            });
            Row::new().fill_width().wrap(true).gap(Gap::Item).show(ui, |ui, _| {
                ToggleButton::command(ShowCommands::Timer).show(ui);
                Button::command(ShowCommands::TimerReset).label(Word::plain("Reset")).show(ui);
                for command in [ShowCommands::Black, ShowCommands::White, ShowCommands::Grid, ShowCommands::Zoom] {
                    ToggleButton::command(command).show(ui);
                }
                if model.strip != StripView::Unavailable {
                    ToggleButton::command(ShowCommands::Strip).show(ui);
                }
            });
            let aspect = slide_aspect(model.aspect);
            let wheel_area = ui.max_rect();
            if model.grid {
                let slides = match &model.slides {
                    GridSource::Deck { doc, thumbs, source } => GridSource::Deck { doc, thumbs, source },
                    GridSource::Pictures(pictures) => GridSource::Pictures(pictures),
                };
                if let Some(slide) = crate::show::grid::sheet(ui, slides, model.slide, model.total, aspect) {
                    out.push(Command::Goto { slide });
                }
            } else if let StripView::On { first } = model.strip {
                // The grid covers the strip too: it is the bigger way to pick a slide. The strip stands on the bottom
                // edge, whatever the notes take above it.
                let room = ui.available_rect_before_wrap();
                // At most half the room, so tall slides on a short window leave room for the pictures and stay inside it.
                let (width, band) = crate::show::strip::fit(ui, model, aspect, room.height() / 2.0);
                let band = band.min(room.height());
                let gap = craft::ui::runtime::env::Env::of(ui).tokens.space.gap.section;
                let strip_top = (room.max.y - band).max(room.min.y);
                Stack::new().fill_width().room_height((strip_top - gap - room.min.y).max(0.0)).show(ui, |ui, _| {
                    pictures_and_notes(ui, model, aspect, band + gap, out);
                });
                // Whatever height the notes took, the strip starts the same distance from the bottom.
                let short = strip_top - ui.cursor().top();
                if short.is_finite() && short > 0.0 {
                    ui.add_space(short);
                }
                let shown = crate::show::strip::strip(ui, model, first, aspect, width, out);
                if let Some(shown) = shown.filter(|_| !craft::ui::runtime::measure::active(ui.ctx())) {
                    let band = egui::Rect::from_min_max(egui::pos2(room.min.x, strip_top), room.max);
                    crate::show::page_wheel::scroll_strip(ui, band, &shown, out);
                }
            } else {
                pictures_and_notes(ui, model, aspect, 0.0, out);
            }
            // After the notes, so the wheel reads where this slide's notes scroll, not the previous slide's.
            if !model.grid && !craft::ui::runtime::measure::active(ui.ctx()) {
                crate::show::page_wheel::turn_pages(ui, wheel_area, out);
            }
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

/// The pictures and notes. `below` is the room the slide strip took under them: the current slide keeps the size it has
/// without the strip while that fits, so turning the strip on and off does not resize it.
fn pictures_and_notes(ui: &mut egui::Ui, model: &PresenterModel<'_>, aspect: f32, below: f32, out: &mut Vec<Command>) {
    const COLUMNS: &[craft::behavior::ColumnWidth] = &[craft::behavior::ColumnWidth::fill(62.0), craft::behavior::ColumnWidth::fill(38.0)];
    Grid::new(COLUMNS).fill().gap(Gap::Section).cells(CellAlign::Top).show(ui, |ui, _| {
        Stack::new().fill().show(ui, |ui, cx| {
            let room = ui.available_size();
            let zoom_label = cx.env.resolve(&Word::plain(tl!("Zoom")).into());
            // Production's split (current slide: top 80% of the column); no weighted vertical split exists yet (lead ruling, show-w7 review 1).
            Stack::new().fill_width().room_height(((room.y + below) * 0.8).min(room.y)).show(ui, |ui, _| {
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
        });
        Stack::new().fill().gap(Gap::Stack).show(ui, |ui, cx| {
            Text::new(Word::plain(tl!("Next"))).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
            let room = ui.available_size();
            let end = cx.env.resolve(&Word::plain(tl!("End of slide show")).into());
            // Production's cap (next preview: at most 60% of the column); see the ruling above.
            Stack::new().fill_width().room_height(room.y * 0.6).show(ui, |ui, _| {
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
            Row::new().gap(Gap::Item).show(ui, |ui, _| {
                Text::new(Word::plain(tl!("Notes"))).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                Button::command(ShowCommands::NotesSmaller).label(Word::plain(tl!("A-"))).show(ui);
                Text::new(format!("{:.0}", model.notes_px)).shade(Shade::Muted).show(ui);
                Button::command(ShowCommands::NotesLarger).label(Word::plain(tl!("A+"))).show(ui);
            });
            let mut notes = crate::notes::to_notes(model.notes);
            Stack::new().fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
                let shown = craft::text::ui::notes::NotesEditor::new(Word::plain(tl!("Notes")), &mut notes)
                    .read_only(true)
                    .zoom(model.notes_px / 12.0)
                    .show(ui);
                // Notes taller than their room keep the wheel to scroll them; shorter ones let it turn the page.
                if !craft::ui::runtime::measure::active(ui.ctx()) {
                    let view = ui.clip_rect().intersect(ui.max_rect());
                    crate::show::page_wheel::notes_scroll(ui, (shown.response.rect.height() > view.height() + 1.0).then_some(view));
                }
            });
        });
    });
}
