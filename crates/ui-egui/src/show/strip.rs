//! Presenter view's slide strip (#975): the previous slide, the current one and the ones coming up, in a row along the
//! bottom of the window. A click on a slide goes there; the scroll control under the row moves it through the whole
//! deck, and the row lines up with the show again when the show moves on.

use super::GridSource;
use crate::presenter::Command;
use crate::presenter_view::PresenterModel;
use crate::thumb_source::{self, ThumbKey};
use craft::behavior::{Proposal, Selection};
use craft::i18n::Word;
use craft::ui::contract::{
    ActivateOn, Bind, CollectionEvent, Gap, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing,
};
use craft::ui::display::Picture;
use craft::ui::layout_components::Stack;
use craft::ui::list::ThumbAspect;
use craft::ui::runtime::env::Env;
use craft::ui::tile_grid::{ColumnRule, Tile, TileGrid};
use craft::ui::value_drag::Slider;
use egui::{Rect, Ui, UiBuilder, pos2, vec2};

/// The strip always has room for the previous slide, the current one and at least this many coming up: its
/// thumbnails shrink before one of them drops out.
pub(crate) const AHEAD: usize = 5;

/// Most slides the strip shows side by side, on a very wide window.
pub(crate) const MAX_CELLS: usize = 24;

/// How many slides the strip shows side by side in `width` points, with `gap` between them, for slides of `aspect`:
/// the previous slide, the current one and [`AHEAD`] more, and more while a thumbnail's longer side would grow past
/// `card` (the theme's tile picture side), up to [`MAX_CELLS`] and the deck's `total`.
pub(crate) fn cells(width: f32, gap: f32, card: f32, aspect: f32, total: usize) -> usize {
    let cell = card * aspect.min(1.0);
    let fit = ((width + gap) / (cell + gap)).floor();
    let fit = if fit.is_finite() && fit > 0.0 { fit as usize } else { 0 };
    fit.clamp(AHEAD + 2, MAX_CELLS).min(total)
}

/// The strip's first slide while slide `current` is shown: the one before it, unless that would leave the strip short
/// at the end of the deck.
pub(crate) fn first_for(current: usize, total: usize, cells: usize) -> usize {
    current.saturating_sub(1).min(total.saturating_sub(cells))
}

fn stack() -> Stack<'static> {
    Stack::new().id_salt("presenter-strip").fill_width().gap(Gap::Tight)
}

/// The slides the strip shows in `width`: its first slide, how many, and how far its scroll control can move it.
pub(crate) struct Window {
    pub(crate) first: usize,
    pub(crate) cells: usize,
    pub(crate) span: usize,
    total: usize,
}

fn window(model: &PresenterModel<'_>, first: Option<usize>, width: f32, env: &Env) -> Option<Window> {
    let total = match &model.slides {
        GridSource::Deck { doc, .. } => doc.slides.len(),
        GridSource::Pictures(pictures) => pictures.len(),
    };
    let aspect = crate::presenter_view::slide_aspect(model.aspect);
    let cells = cells(width, env.tokens.space.gap.item, env.tokens.size.thumb.card, aspect, total);
    if cells == 0 {
        return None;
    }
    let span = total - cells;
    let first = first.unwrap_or_else(|| first_for(model.slide, total, cells)).min(span);
    Some(Window { first, cells, span, total })
}

fn grid<'a>(cells: usize, aspect: f32) -> TileGrid<'a, usize> {
    TileGrid::new(Word::plain("Strip slides"))
        .column_rule(ColumnRule::Exactly(cells))
        .aspect(aspect)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .arrows_select(false)
        .slow_click_rename(false)
        // A click on a slide leaves focus where it was, so the show's keys keep moving through the show, as in the rest
        // of presenter view. Reached with Tab, the strip is a list: the arrows move along it and Enter goes to the slide.
        .focus_on_press(false)
}

/// The scroll control under the slides: as wide as the strip, one step a slide.
fn scroll_control<'a>(window: &Window, env: &Env) -> Slider<'a> {
    Slider::new(Bind::given(window.first as f64), 0.0..=window.span as f64)
        .step(1.0)
        .fill(false)
        .sizing(Sizing::FillWidth)
        .label(Word::plain("Scroll the slide strip"))
        .value_text(
            env.words
                .get(Word::plain("Slides {from} to {to} of {total}"))
                .replace("{from}", &(window.first + 1).to_string())
                .replace("{to}", &(window.first + window.cells).to_string())
                .replace("{total}", &window.total.to_string()),
        )
}

/// The strip's height laid out `width` wide: its row of slides, and its scroll control when the deck does not fit.
fn height_at(ui: &Ui, model: &PresenterModel<'_>, aspect: f32, width: f32) -> f32 {
    let height = stack()
        .measure_in(ui, Proposal::Width(width), |ui, _| {
            contents(ui, model, None, aspect, &mut Vec::new());
        })
        .y;
    if height.is_finite() { height.max(0.0) } else { 0.0 }
}

/// The width and height the strip takes in `ui`: the full width, or narrower and centred where that would make it
/// taller than `max_height`, since its slides shrink with its width (tall slides on a short window).
pub(crate) fn fit(ui: &Ui, model: &PresenterModel<'_>, aspect: f32, max_height: f32) -> (f32, f32) {
    let mut width = ui.available_width();
    let mut height = height_at(ui, model, aspect, width);
    // The slides' height follows the width and the scroll control's does not, so a few rounds close in on the limit.
    for _ in 0..4 {
        if !(height > max_height && max_height > 0.0 && width > 1.0) {
            break;
        }
        width = (width * max_height / height).max(1.0);
        height = height_at(ui, model, aspect, width);
    }
    (width, height)
}

/// Shows the strip `width` wide and centred (see [`fit`]), from `first` once its scroll control or the wheel moved it,
/// else lined up with the show. Returns the slides it shows.
pub(crate) fn strip(
    ui: &mut Ui,
    model: &PresenterModel<'_>,
    first: Option<usize>,
    aspect: f32,
    width: f32,
    out: &mut Vec<Command>,
) -> Option<Window> {
    let room = ui.available_rect_before_wrap();
    let mut shown = None;
    if width.is_nan() || width >= room.width() - 0.5 {
        stack().show(ui, |ui, _| shown = contents(ui, model, first, aspect, out));
        return shown;
    }
    let at = Rect::from_min_size(pos2(room.center().x - width / 2.0, room.top()), vec2(width, room.height()));
    ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
        stack().show(ui, |ui, _| shown = contents(ui, model, first, aspect, out));
    });
    shown
}

fn contents(ui: &mut Ui, model: &PresenterModel<'_>, first: Option<usize>, aspect: f32, out: &mut Vec<Command>) -> Option<Window> {
    let env = Env::of(ui);
    let window = window(model, first, ui.available_width(), &env)?;
    let indices: Vec<usize> = (window.first..window.first + window.cells).collect();
    let source = craft::behavior::keyed(&indices, |key: &usize| *key);
    // The current slide is the selected tile, so the strip marks it as the grid does.
    let mut selection = Selection::single(model.slide);
    let thumb_aspect = ThumbAspect::from_ratio(aspect);
    let output = grid(window.cells, aspect).selection(Bind::bound(&mut selection)).show_items(ui, &source, &mut |&index, _| {
        let hidden = matches!(&model.slides, GridSource::Deck { doc, .. } if doc.slides.get(index).is_some_and(|slide| slide.hidden));
        let template = if hidden { "{n}  Hidden" } else { "{n}" };
        let label = env.words.get(Word::plain(template)).replace("{n}", &(index + 1).to_string());
        // The tile carries the slide's name; its picture is decoration.
        let picture = match &model.slides {
            GridSource::Deck { doc, thumbs, source } => match doc.slides.get(index) {
                Some(slide) => thumb_source::picture("", ThumbKey::Slide(slide.id), thumbs, source),
                None => Picture::painter("", thumb_aspect, |_, _| {}),
            },
            GridSource::Pictures(pictures) => {
                let texture = pictures.get(index).copied();
                Picture::painter("", thumb_aspect, move |cx, rect| {
                    if let Some(texture) = texture {
                        cx.painter.image(texture.id, rect, texture.uv(), egui::Color32::WHITE);
                    }
                })
            }
        };
        Tile::new(label).picture(thumb_aspect, picture)
    });
    if let Some(slide) = output.response.events.iter().find_map(|event| match event {
        CollectionEvent::Activate(index) => Some(*index),
        _ => None,
    }) {
        out.push(Command::StripGoto { slide });
    }
    if window.span > 0 {
        let scroll = scroll_control(&window, &env).show(ui);
        // After a drag with the pointer the scroll control gives focus back, so the show's keys move through the show
        // again; reached from the keyboard it keeps focus and its arrows scroll the strip.
        if scroll.response.has_focus() && ui.input(|input| input.pointer.any_released()) {
            scroll.response.surrender_focus();
        }
        if let Some(value) = scroll.events.landed() {
            let value = value.round();
            if value.is_finite() {
                out.push(Command::StripScroll { first: (value.max(0.0) as usize).min(window.span) });
            }
        }
    }
    Some(window)
}
