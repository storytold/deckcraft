use super::zoom::{GRID_CAP, grid_indices};
use crate::thumb_source::{self, ThumbKey};
use craft::behavior::{Flow, ItemLayout as _, Proposal, ScrollPos, Selection};
use craft::i18n::{Direction, Word};
use craft::theme::Mode;
use craft::ui::contract::{ActivateOn, Bind, CollectionEvent, Gap, Pad, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, ThemeScope};
use craft::ui::display::{Elide, Picture, Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::runtime::env::Env;
use craft::ui::style::{SurfaceKind, TypeRole};
use craft::ui::tile_grid::{ColumnRule, Tile, TileGrid};
use egui::{Rect, Ui};

/// The slide pictures for a show grid.
pub enum GridSource<'a> {
    /// Presentation slides rendered as thumbnails.
    Deck {
        /// Presentation.
        doc: &'a deckcraft_model::Presentation,
        /// Thumbnail store.
        thumbs: &'a craft::ui::primitives::Thumbnails<crate::thumb_source::ThumbKey>,
        /// Presentation thumbnail source.
        source: &'a crate::thumb_source::DeckThumbs,
    },
    /// Pictures received from the audience window; `None` marks a tile whose preview failed to decode.
    Pictures(&'a [Option<craft::ui::primitives::CachedTexture>]),
}

fn grid<'a>(aspect: f32) -> TileGrid<'a, usize> {
    TileGrid::new(Word::plain(tl!("All slides")))
        .column_rule(ColumnRule::fit_to_view(8))
        .aspect(aspect)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .arrows_select(false)
        .slow_click_rename(false)
}

fn heading(ui: &mut Ui, note: bool) {
    let centred = || Row::new().fill_width().align(RowAlign::Center);
    centred().show(ui, |ui, _| {
        Text::new(Word::plain(tl!("All slides"))).role(TypeRole::Heading).elide(Elide::End).show(ui);
    });
    if note {
        let env = Env::of(ui);
        let text = env.words.get(Word::plain("First {n} slides")).replace("{n}", &GRID_CAP.to_string());
        centred().show(ui, |ui, _| {
            Text::new(text.clone()).shade(Shade::Muted).elide(Elide::End).show(ui);
        });
    }
}

fn header() -> Stack<'static> {
    Stack::new().fill_width().gap(Gap::Tight)
}

fn rooms(ctx: &egui::Context, env: &Env, room: Rect, note: bool) -> (Rect, Rect) {
    // The sheet's `Pad::Roomy`.
    let room = room.shrink(env.tokens.space.pad.roomy);
    let height = header().measure_with_env(ctx, env, Proposal::Ideal, |ui, _| heading(ui, note)).y.min(room.height().max(0.0));
    let head = Rect::from_min_size(room.min, egui::vec2(room.width(), height));
    let body = Rect::from_min_max(head.left_bottom(), room.max);
    (head, body)
}

fn grid_cells(ctx: &egui::Context, env: &Env, room: Rect, indices: &[usize], aspect: f32) -> Vec<Rect> {
    if indices.is_empty() || room.width() <= 0.0 || room.height() <= 0.0 {
        return vec![];
    }
    let source = craft::behavior::keyed(indices, |key: &usize| *key);
    let layout = grid(aspect).layout_in(&source, room.size(), env, ctx);
    let flow = Flow::new(room, env.direction == Direction::Rtl);
    (0..indices.len())
        .map(|at| {
            let local = layout.rect(at, ScrollPos::default());
            let span = flow.span(local.left(), local.width());
            Rect::from_min_size(egui::pos2(span.left(), room.top() + local.top()), local.size())
        })
        .collect()
}

/// Shows the same slide grid in the audience page, presenter page and popup, and returns the slide
/// activated by this pass's input.
pub(crate) fn sheet(ui: &mut Ui, slides: GridSource<'_>, current: usize, total: usize, aspect: f32) -> Option<usize> {
    let (count, note) = match &slides {
        GridSource::Deck { doc, .. } => (doc.slides.len(), doc.slides.len() > GRID_CAP),
        GridSource::Pictures(pictures) => (pictures.len(), total.max(pictures.len()) > GRID_CAP),
    };
    let indices = grid_indices(count);
    let room = ui.available_rect_before_wrap();
    let mut picked = None;
    // The sheet stands on the show's dark surface in every theme, as the letterbox around the slide does.
    Stack::new()
        .fill()
        .theme(ThemeScope::new().mode(Mode::Dark))
        .surface(SurfaceKind::Canvas)
        .pad(Pad::Roomy)
        .gap(Gap::None)
        .header(|ui, _| {
            header().show(ui, |ui, _| heading(ui, note));
        })
        .show_at(ui, room, |ui, _| {
            let env = Env::of(ui);
            let source = craft::behavior::keyed(&indices, |key: &usize| *key);
            let mut selection = Selection::single(current);
            let thumb_aspect = ThumbAspect::from_ratio(aspect);
            let output = grid(aspect).selection(Bind::bound(&mut selection)).show_items(ui, &source, &mut |&index, _| {
                let hidden = matches!(&slides, GridSource::Deck { doc, .. } if doc.slides.get(index).is_some_and(|slide| slide.hidden));
                let template = if hidden { "{n}  Hidden" } else { "{n}" };
                let label = env.words.get(Word::plain(template)).replace("{n}", &(index + 1).to_string());
                // The tile carries the slide's name; its picture is decoration.
                let picture = match &slides {
                    GridSource::Deck { doc, thumbs, source } => thumb_source::picture("", ThumbKey::Slide(doc.slides[index].id), thumbs, source),
                    GridSource::Pictures(pictures) => {
                        let texture = pictures.get(index).copied().flatten();
                        Picture::painter("", thumb_aspect, move |cx, rect| {
                            if let Some(texture) = texture {
                                cx.painter.image(texture.id, rect, texture.uv(), egui::Color32::WHITE);
                            } else {
                                cx.surface(rect, SurfaceKind::Sunken, craft::ui::style::Corners::None);
                            }
                        })
                    }
                };
                Tile::new(label).picture(thumb_aspect, picture)
            });

            picked = output.response.events.iter().find_map(|event| match event {
                CollectionEvent::Activate(index) => Some(*index),
                _ => None,
            });
        });
    picked
}

/// Recomputes grid bounds with the heading, note and inherited style used by the sheet.
pub(crate) fn cells(ctx: &egui::Context, env: &Env, room: Rect, count: usize, aspect: f32) -> Vec<Rect> {
    let (_, room) = rooms(ctx, env, room, count > GRID_CAP);
    grid_cells(ctx, env, room, &grid_indices(count), aspect)
}
