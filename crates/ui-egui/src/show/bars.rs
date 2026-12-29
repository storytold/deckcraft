use super::Show;
use super::commands::ShowCommands;
use craft::behavior::IconId;
use craft::theme::Mode;
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind};
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Outcome as _, Props as _, Show as _, ShowContainer as _, ThemeScope};
use craft::ui::display::Text;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::{Env, Word};
use craft::ui::runtime::focus;
use craft::ui::runtime::pointer;
use craft::ui::style::SurfaceKind;
use deckcraft_model::Presentation;
use egui::{Rect, Ui, UiBuilder, pos2, vec2};

const STRIP_HEIGHT: f32 = 34.0;

fn navigation_button(icon: &'static str, label: &'static str, command: ShowCommands, fullscreen: bool) -> IconButton<'static> {
    let icon = IconId::new(icon);
    if fullscreen { IconButton::new(icon).label(Word::plain(label)) } else { IconButton::command(icon, command) }
}

/// The slide's room, reserving the Reading View strip along its bottom edge.
pub(super) fn slide_room(room: Rect, reading: bool) -> Rect {
    if reading { Rect::from_min_max(room.min, pos2(room.max.x, (room.max.y - STRIP_HEIGHT).max(room.min.y))) } else { room }
}

/// Shows the audience controls and Reading View slide count; `now` is the show's clock.
/// Returns a fullscreen Previous or Next activation independently of the slide navigation shortcuts.
pub(crate) fn show(
    ui: &mut Ui,
    show: &mut Show,
    doc: &Presentation,
    room: Rect,
    now: f64,
    fullscreen: bool,
    take_focus: bool,
) -> Option<ShowCommands> {
    let mut navigation = None;
    if !fullscreen || show.reading || show.grid {
        show.control_hovered = false;
        show.control_focused = false;
    }
    if show.reading {
        let rect = Rect::from_min_max(pos2(room.min.x, slide_room(room, true).max.y), room.max);
        let mut child = ui.new_child(UiBuilder::new().id_salt("show.reading.bar").max_rect(rect));
        let env = Env::of(&child);
        let template = env.view().resolve(&Word::plain("Slide {n} of {N}").into());
        let units = env.view().units();
        let count = template
            .as_str()
            .replace("{n}", &units.number_ungrouped((show.state.slide + 1) as f64, 0..=0))
            .replace("{N}", &units.number_ungrouped(doc.slides.len() as f64, 0..=0));
        // The strip stands on the show's dark surface in every theme, as the letterbox above it does.
        Stack::new().fill().theme(ThemeScope::new().mode(Mode::Dark)).show(&mut child, |ui, _| {
            Bar::new(Word::plain("Reading View"), BarKind::Status)
                .surface(SurfaceKind::Canvas)
                .background_press(BarBackgroundPress::Absorb)
                .trailing(|ui, _| {
                    IconButton::command(IconId::new("chevron_left"), ShowCommands::Previous).show(ui);
                    IconButton::command(IconId::new("chevron_right"), ShowCommands::Next).show(ui);
                    Button::command(ShowCommands::End).label(Word::plain(tl!("Close"))).show(ui);
                })
                .show(ui, |ui, _| {
                    Text::new(count.clone()).show(ui);
                });
        });
    } else if !show.grid {
        let rect = Rect::from_min_size(pos2(room.min.x + 16.0, room.max.y - 50.0), vec2((room.width() - 32.0).clamp(32.0, 520.0), STRIP_HEIGHT));
        if fullscreen {
            // Reveal at the lower-left corner, and keep the bar open while its controls are hovered.
            let corner = Rect::from_min_max(
                pos2(room.min.x, (room.max.y - 50.0).max(room.min.y)),
                pos2((rect.min.x + STRIP_HEIGHT).min(room.max.x), room.max.y),
            );
            let hovered =
                pointer::frame(ui.ctx()).pos.is_some_and(|p| corner.contains(p) || ((show.controls_awake(now) || show.zoom_arm) && rect.contains(p)));
            if hovered || show.control_hovered {
                show.last_control_hover = now;
            }
            show.control_hovered = hovered;
        }
        let awake = if fullscreen { show.controls_awake(now) } else { show.pointer_awake(now) };
        if !awake && !show.zoom_arm && !take_focus {
            return None;
        }
        let mut child = ui.new_child(UiBuilder::new().id_salt("show.floating.bar").max_rect(rect));
        let mut focused = false;
        let ctx = child.ctx().clone();
        // A toolbar command is a member of the show canvas's focus arena, so egui's own focus stays on the canvas.
        let held = |id| focus::is_focused(&ctx, id);
        Bar::new(Word::plain("Slide show controls"), BarKind::Tool).over_picture().background_press(BarBackgroundPress::Absorb).show(
            &mut child,
            |ui, _| {
                let previous = navigation_button("chevron_left", tl!("Previous"), ShowCommands::Previous, fullscreen);
                let previous = if take_focus { previous.request_focus(focus::FocusRequest::Take) } else { previous };
                let previous = previous.show(ui);
                let next = navigation_button("chevron_right", tl!("Next"), ShowCommands::Next, fullscreen).show(ui);
                focused |= held(previous.response().id) || held(next.response().id);
                if fullscreen {
                    navigation = if previous.clicks > 0 {
                        Some(ShowCommands::Previous)
                    } else if next.clicks > 0 {
                        Some(ShowCommands::Next)
                    } else {
                        None
                    };
                }
                focused |= held(ToggleButton::command(ShowCommands::Pen).icon(IconId::new("pencil")).icon_only().show(ui).response().id);
                focused |= held(ToggleButton::command(ShowCommands::Laser).icon(IconId::new("target")).icon_only().show(ui).response().id);
                focused |= held(ToggleButton::command(ShowCommands::Black).label(Word::plain("Black")).show(ui).response().id);
                focused |= held(ToggleButton::command(ShowCommands::White).label(Word::plain("White")).show(ui).response().id);
                focused |= held(ToggleButton::command(ShowCommands::Grid).label(Word::plain("All")).show(ui).response().id);
                focused |= held(ToggleButton::command(ShowCommands::Zoom).show(ui).response().id);
                focused |= held(Button::command(ShowCommands::End).label(Word::plain("End")).show(ui).response().id);
            },
        );
        if fullscreen && show.control_focused != focused {
            show.control_focused = focused;
            ui.ctx().request_repaint();
        }
    }
    navigation
}
