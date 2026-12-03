use crate::{SlideApp, icons::Icon, theme};
use craft::behavior::{Selection, SelectionChange, keyed};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, GalleryMore, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, PopupKind, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, Trigger,
};
use craft::ui::fonts::FontRef;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::{ContentPainterCx, DocRun, DocText, FacePaint, PaintShape};
use craft::ui::style::DataColor;
use craft::ui::tile_grid::{CaptionPlace, PictureEdge, Tile, TileGrid, TileGroup};
use egui::{Color32, CornerRadius, Rect, Ui, pos2, vec2};
use serde_json::json;

/// Opens the document design controls in the ribbon.
pub(crate) fn design(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let themes = deckcraft_model::theme::builtin_themes();
    let current = app.session.active().and_then(|d| d.doc.masters.first().map(|m| m.theme.name.clone())).unwrap_or_default();
    let names: Vec<_> = themes.iter().map(|t| t.name.clone()).collect();
    let paints: Vec<Box<dyn Fn(&ContentPainterCx, Rect) + '_>> = themes
        .iter()
        .map(|th| Box::new(move |cx: &ContentPainterCx, r| paint_theme_tile(cx, r, th)) as Box<dyn Fn(&ContentPainterCx, Rect)>)
        .collect();
    let items: Vec<_> = names
        .iter()
        .zip(&paints)
        .enumerate()
        .map(|(i, (name, paint))| GalleryItem { key: i, label: name.clone().into(), face: GalleryFace::Paint(&**paint) })
        .collect();
    let selected = names.iter().position(|n| *n == current);
    row.group(RibbonGroup::new("themes", craft::i18n::Word::plain("Themes"), Icon::Themes.id().into()), |ui| {
        let mut more_pick = None;
        let mut more = |ui: &mut Ui, cx: &mut BodyCx<'_>| {
            if let Some(i) = grid_pick(ui, TileGrid::new("Themes").card_columns(4), themes.len(), selected, |i| {
                let th = &themes[i];
                Tile::new(names[i].clone()).thumb(ThumbAspect::new(3, 2), move |cx, r| paint_theme_tile(cx, r, th))
            }) {
                more_pick = Some(names[i].clone());
                cx.request_close();
            }
        };
        let output = Gallery::new("Themes", &items, selected.as_ref())
            .tiles(5, 2)
            .aspect(ThumbAspect::new(3, 2))
            .caption(CaptionPlace::Below)
            .more(GalleryMore::Body(&mut more))
            .show(ui);
        if let Some(name) = output.picked.and_then(|i| names.get(i).cloned()).or(more_pick) {
            let _ = app.run("design.theme", json!({"name": name}));
        }
        // PLAN: plan error: design.browseTheme requires import data; the picker command is app.browseThemeDialog.
        Button::command("app.browseThemeDialog").label("Browse for Themes…").icon(Icon::Themes.id()).show(ui);
    });
    if let Some(th) = app.session.active().and_then(|d| d.doc.masters.first().map(|m| m.theme.clone())) {
        let variants = deckcraft_model::theme::theme_variants(&th);
        let tiles: Vec<_> = variants.iter().map(|c| deckcraft_model::Theme { colors: c.clone(), ..th.clone() }).collect();
        let current = variants.iter().position(|c| c.colors == th.colors.colors);
        let paints: Vec<Box<dyn Fn(&ContentPainterCx, Rect) + '_>> = tiles
            .iter()
            .map(|th| Box::new(move |cx: &ContentPainterCx, r| paint_theme_tile(cx, r, th)) as Box<dyn Fn(&ContentPainterCx, Rect)>)
            .collect();
        let items: Vec<_> = tiles
            .iter()
            .zip(&paints)
            .enumerate()
            .map(|(i, (th, paint))| GalleryItem { key: i, label: th.colors.name.clone().into(), face: GalleryFace::Paint(&**paint) })
            .collect();
        row.group(RibbonGroup::new("variants", craft::i18n::Word::plain("Variants"), Icon::Themes.id().into()), |ui| {
            if let Some(index) = Gallery::new("Variants", &items, current.as_ref())
                .tiles(4, 2)
                .aspect(ThumbAspect::new(3, 2))
                .caption(CaptionPlace::Below)
                .show(ui)
                .picked
            {
                let _ = app.run("design.variant", json!({"index": index}));
            }
        });
    }
    row.group(RibbonGroup::new("theme-options", craft::i18n::Word::plain("Customize"), Icon::Colors.id().into()), |ui| {
        ui.horizontal(|ui| {
            let button = Button::new(craft::i18n::Word::plain("Colors"))
                .icon(Icon::Colors.id())
                .arrangement(Arrangement::Stacked)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Colors").opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for (i, cs) in deckcraft_model::theme::builtin_color_schemes().into_iter().enumerate() {
                    let colors = cs.colors;
                    let sample = FacePaint::new(i as u64, move |cx, r| {
                        cx.with_draw(|draw| {
                            for (k, color) in colors.iter().take(10).skip(2).enumerate() {
                                let rect = Rect::from_min_size(r.min + vec2(k as f32 * 12.0, 3.0), vec2(11.0, 14.0));
                                draw.data_fill(&PaintShape::Rect(rect, CornerRadius::ZERO), DataColor::new(theme::to_color32(*color)));
                            }
                        })
                    });
                    // PLAN: plan error: the widget MenuItem::new takes a label; the two-argument signature belongs to cloud-ui.
                    if MenuItem::new(cs.name.clone()).sample(ThumbAspect::new(48, 10), sample).show(ui).ran {
                        let _ = app.run("design.colors", json!({"name": cs.name}));
                    }
                }
                if MenuItem::new(craft::i18n::Word::plain("Customize Colors…")).show(ui).ran {
                    let _ = app.run("design.colors", json!({}));
                }
            });
            let button = Button::new(craft::i18n::Word::plain("Fonts"))
                .icon(Icon::Fonts.id())
                .arrangement(Arrangement::Stacked)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Fonts").opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for fs in deckcraft_model::theme::builtin_font_schemes() {
                    if MenuItem::new(fs.name.clone()).detail(format!("{} / {}", fs.major.latin, fs.minor.latin)).show(ui).ran {
                        let _ = app.run("design.fonts", json!({"name": fs.name}));
                    }
                }
                if MenuItem::new(craft::i18n::Word::plain("Customize Fonts…")).show(ui).ran {
                    let _ = app.run("design.fonts", json!({}));
                }
            });
            let button = Button::new(craft::i18n::Word::plain("Effects"))
                .icon(Icon::ShapeEffects.id())
                .arrangement(Arrangement::Stacked)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Effects").opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for fs in deckcraft_model::theme::builtin_format_schemes() {
                    if MenuItem::new(fs.name.clone()).show(ui).ran {
                        let _ = app.run("design.effects", json!({"name": fs.name}));
                    }
                }
            });
            let button = Button::new(craft::i18n::Word::plain("Background\nStyles"))
                .icon(Icon::BackgroundStyles.id())
                .arrangement(Arrangement::Stacked)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Background Styles").opened_by(&button.response, Trigger::Click).show(ui, |ui, cx| {
                let scheme = app.color_scheme();
                let slots = [
                    deckcraft_color::SchemeSlot::Lt1,
                    deckcraft_color::SchemeSlot::Lt2,
                    deckcraft_color::SchemeSlot::Dk2,
                    deckcraft_color::SchemeSlot::Dk1,
                ];
                let grid = TileGrid::new("Background Styles")
                    .natural_height(true)
                    .card_columns(4)
                    .thumb_size(ThumbSize::Large)
                    .aspect(12.0 / 7.0)
                    .picture_edge(PictureEdge::Framed)
                    .caption(CaptionPlace::None);
                if let Some(index) = grid_pick(ui, grid, 12, None, |i| {
                    let base = theme::to_color32(scheme.get(slots[i % 4]));
                    let shade = match i / 4 {
                        0 => base,
                        1 => base.lerp_to_gamma(Color32::GRAY, 0.15),
                        _ => base.lerp_to_gamma(Color32::BLACK, 0.12),
                    };
                    Tile::new(format!("Style {}", i + 1)).tooltip(format!("Style {}", i + 1)).thumb(ThumbAspect::new(12, 7), move |cx, r| {
                        cx.with_draw(|draw| draw.data_fill(&PaintShape::Rect(r, CornerRadius::same(2)), DataColor::new(shade)));
                    })
                }) {
                    let _ = app.run("design.background", json!({"style": index + 1, "all": true}));
                    cx.request_close();
                }
                if MenuItem::new(craft::i18n::Word::plain("Reset Slide Background")).show(ui).ran {
                    let _ = app.run("design.background", json!({"reset": true}));
                }
            });
        });
    });
    row.group(RibbonGroup::new("slide-size", craft::i18n::Word::plain("Slide Size"), Icon::SlideSize.id().into()), |ui| {
        ui.horizontal(|ui| {
            let button = Button::new(craft::i18n::Word::plain("Slide\nSize"))
                .icon(Icon::SlideSize.id())
                .arrangement(Arrangement::Stacked)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Slide Size").opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for (label, preset) in [("Standard (4:3)", "standard"), ("Widescreen (16:9)", "widescreen")] {
                    if MenuItem::new(label).show(ui).ran {
                        let _ = app.run("design.slideSize", json!({"preset": preset}));
                    }
                }
                if MenuItem::new(craft::i18n::Word::plain("Page Setup…")).show(ui).ran {
                    app.open_dialog("slideSize", json!({}));
                }
            });
            Button::command(CommandRef::with_params("view.pane", json!({"pane": "background"})))
                .label("Format\nBackground")
                .icon(Icon::FormatBackground.id())
                .arrangement(Arrangement::Stacked)
                .show(ui);
        });
    });
    row.group(RibbonGroup::new("designer", craft::i18n::Word::plain("Design Ideas"), Icon::DesignIdeas.id().into()), |ui| {
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "designer"})))
            .label("Design\nIdeas")
            .icon(Icon::DesignIdeas.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

/// Paints the document colours of a theme, with the interface's border role.
pub fn paint_theme_tile(cx: &ContentPainterCx<'_>, r: Rect, th: &deckcraft_model::Theme) {
    let bg = DataColor::new(theme::to_color32(th.colors.get(deckcraft_color::SchemeSlot::Lt1)));
    let fg = DataColor::new(theme::to_color32(th.colors.get(deckcraft_color::SchemeSlot::Dk1)));
    cx.with_draw(|draw| {
        let outline = PaintShape::Rect(r, CornerRadius::same(2));
        draw.data_fill(&outline, bg);
        let runs = [DocRun::new("Aa", FontRef::proportional(), r.height() * 0.38, fg)];
        draw.doc(Rect::from_min_max(r.min + vec2(8.0, r.height() * 0.23), r.max), &DocText::new(&runs));
        let width = (r.width() - 16.0) / 6.0;
        for (k, color) in th.colors.colors.iter().skip(4).take(6).enumerate() {
            let bar = Rect::from_min_size(pos2(r.min.x + 8.0 + k as f32 * width, r.max.y - 11.0), vec2(width - 1.5, 5.0));
            draw.data_fill(&PaintShape::Rect(bar, CornerRadius::ZERO), DataColor::new(theme::to_color32(*color)));
        }
        draw.stroke(&outline, craft::ui::primitives::StrokeWidth::Thin, draw.role(|c| c.line.border));
    });
}

/// Shows a single-choice grid and returns only the choice made by this pass's input.
pub(super) fn grid_pick<'a>(
    ui: &mut Ui,
    grid: TileGrid<'a, usize>,
    count: usize,
    current: Option<usize>,
    mut tile: impl FnMut(usize) -> Tile<'a>,
) -> Option<usize> {
    let keys: Vec<_> = (0..count).collect();
    let source = keyed(&keys, |i| *i);
    let selection = Selection::new(current.into_iter().collect(), current, current);
    let output = grid
        .select(SelectMode::Single)
        .allow_empty(false)
        .slow_click_rename(false)
        .selection(Bind::given(selection))
        .sizing(Sizing::Content)
        .show_items(ui, &source, &mut |key, _| tile(*key));
    let mut picked = None;
    for event in output.response.events {
        match event {
            CollectionEvent::Activate(key) => picked = Some(key),
            CollectionEvent::Selection { change, .. } => match change {
                SelectionChange::Set(keys) => picked = keys.last().copied(),
                SelectionChange::Toggle(key) => picked = (current != Some(key)).then_some(key),
                SelectionChange::Clear => picked = None,
                _ => {}
            },
            _ => {}
        }
    }
    picked
}

/// Builds consecutive tile groups with header keys outside the tiles' index range.
pub(super) fn tile_groups(sections: &[(&str, usize)]) -> Vec<TileGroup<usize>> {
    let tile_count: usize = sections.iter().map(|(_, count)| count).sum();
    let mut start = 0;
    sections
        .iter()
        .enumerate()
        .map(|(i, (label, count))| {
            let group = TileGroup::new(tile_count + i, start, *count, *label);
            start += count;
            group
        })
        .collect()
}
