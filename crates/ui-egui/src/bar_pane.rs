//! macOS: the title bar and the status bar are each drawn by a pane with its own context (`craft::window::panes`) at
//! the platform's scale, so the interface size (the window's zoom) leaves them the size they are on screen, as the
//! traffic lights are. The shell keeps the bar's room at that scale (`Slot::unzoomed`).

use craft::window::panes::{Pane, Place};
use egui::{Context, Pos2, Rect, Ui};

use crate::SlideApp;
use crate::state::Brightness;
use crate::theme::{self, Tokens};

/// A bar's pane, with what was last given to its context.
pub struct BarPane {
    pane: Pane,
    language: Option<String>,
    brightness: Option<Brightness>,
    shown: bool,
}

/// Which bar: its index in [`SlideApp::bar_panes`], its name and its place in the window's Tab order.
#[derive(Clone, Copy)]
pub enum Bar {
    Title = 0,
    Status = 1,
}

/// Draws `contents` as `bar` in the slot's room `ui` covers. On macOS a pane draws the bar at the platform's scale,
/// in the room the slot keeps for it; elsewhere the bar is drawn in the slot itself and zooms with the interface.
pub fn show(app: &mut SlideApp, ui: &mut Ui, bar: Bar, mut contents: impl FnMut(&mut SlideApp, &mut Ui)) {
    if !app.integrated_titlebar {
        contents(app, ui);
        return;
    }
    let chrome = Tokens::get(ui.ctx()).chrome;
    let window = ui.ctx().clone();
    let zoom = window.zoom_factor();
    // The slot keeps the bar's room at the platform's scale: the pane draws in it one point to one point.
    let rect = ui.max_rect();
    let (name, place) = match bar {
        Bar::Title => ("Title bar", Place::Before),
        Bar::Status => ("Status bar", Place::After),
    };
    let mut pane = app.bar_panes[bar as usize].take().unwrap_or_else(|| BarPane::new(app, &window, name, place));
    pane.pane.set_label(name);
    let ctx = pane.pane.context();
    let language = app.host.language_code();
    if pane.language.as_deref() != Some(language) {
        crate::app::ui_fonts().ui_language(language).install(ctx);
        pane.language = Some(language.to_owned());
    }
    if pane.brightness != Some(app.ui.brightness) {
        theme::apply(ctx, &tokens(app.ui.brightness));
        pane.brightness = Some(app.ui.brightness);
    }
    // The pane's points to the window's: the interface size over the strip the slot keeps.
    let strip = Rect::from_min_size(Pos2::ZERO, rect.size() * zoom);
    pane.pane.show(&window, 1.0, rect.min, strip, |ui| {
        ui.painter().rect_filled(strip, 0.0, chrome);
        ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| contents(app, ui));
    });
    pane.shown = true;
    app.bar_panes[bar as usize] = Some(pane);
}

/// A bar not drawn this pass (in the slide show, Backstage) has its pane run empty, so it takes no pointer.
pub fn hide_unshown(app: &mut SlideApp, window: &Context) {
    for pane in app.bar_panes.iter_mut().flatten() {
        if !std::mem::take(&mut pane.shown) {
            pane.pane.show(window, 1.0, window.viewport_rect().min, Rect::NOTHING, |_| {});
        }
    }
}

/// The chrome's tokens in `brightness` (the preferences' own brightness, not the theme's).
fn tokens(brightness: Brightness) -> Tokens {
    match brightness {
        Brightness::Light => Tokens::light(),
        Brightness::Dark => Tokens::dark(),
    }
}

impl BarPane {
    fn new(app: &SlideApp, window: &Context, name: &str, place: Place) -> Self {
        let pane = Pane::new(window, name, place);
        crate::app::ui_fonts().ui_language(app.host.language_code()).install(pane.context());
        theme::apply(pane.context(), &tokens(app.ui.brightness));
        Self { pane, language: Some(app.host.language_code().to_owned()), brightness: Some(app.ui.brightness), shown: false }
    }
}
