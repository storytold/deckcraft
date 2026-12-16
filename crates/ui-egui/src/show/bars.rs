use super::Show;
use super::commands::ShowCommands;
use craft::behavior::IconId;
use craft::theme::Mode;
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind};
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, ThemeScope};
use craft::ui::display::Text;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::{Env, Word};
use craft::ui::style::SurfaceKind;
use deckcraft_model::Presentation;
use egui::{Rect, Ui, UiBuilder, pos2, vec2};

const STRIP_HEIGHT: f32 = 34.0;

/// The slide's room, reserving the Reading View strip along its bottom edge.
pub(super) fn slide_room(room: Rect, reading: bool) -> Rect {
    if reading { Rect::from_min_max(room.min, pos2(room.max.x, (room.max.y - STRIP_HEIGHT).max(room.min.y))) } else { room }
}

/// Shows command-bound audience controls and the document's Reading View slide count; `now` is the show's clock.
/// Hides controls while the presenter window is open (controls move to that window).
pub(crate) fn show(ui: &mut Ui, show: &Show, doc: &Presentation, room: Rect, now: f64) {
    // Hide the audience controls while the presenter window is open - they're in that window instead.
    // A show whose presenter window never opened (a blocked popup, a host without viewports) keeps its controls.
    if show.presenter && show.presenter_viewport.is_some() {
        return;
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
    } else if !show.grid && (show.pointer_awake(now) || show.zoom_arm) {
        let rect = Rect::from_min_size(pos2(room.min.x + 16.0, room.max.y - 50.0), vec2((room.width() - 32.0).clamp(32.0, 520.0), STRIP_HEIGHT));
        let mut child = ui.new_child(UiBuilder::new().id_salt("show.floating.bar").max_rect(rect));
        Bar::new(Word::plain("Slide show controls"), BarKind::Tool).over_picture().background_press(BarBackgroundPress::Absorb).show(
            &mut child,
            |ui, _| {
                IconButton::command(IconId::new("chevron_left"), ShowCommands::Previous).show(ui);
                IconButton::command(IconId::new("chevron_right"), ShowCommands::Next).show(ui);
                ToggleButton::command(ShowCommands::Pen).icon(IconId::new("pencil")).icon_only().show(ui);
                ToggleButton::command(ShowCommands::Laser).icon(IconId::new("target")).icon_only().show(ui);
                ToggleButton::command(ShowCommands::Black).label(Word::plain("Black")).show(ui);
                ToggleButton::command(ShowCommands::White).label(Word::plain("White")).show(ui);
                ToggleButton::command(ShowCommands::Grid).label(Word::plain("All")).show(ui);
                ToggleButton::command(ShowCommands::Zoom).show(ui);
                ToggleButton::command(ShowCommands::Presenter).label(Word::plain(tl!("Presenter"))).show(ui);
                Button::command(ShowCommands::End).label(Word::plain("End")).show(ui);
            },
        );
    }
}
