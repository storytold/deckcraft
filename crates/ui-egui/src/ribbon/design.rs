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
use deckcraft_color::ColorScheme;
use deckcraft_engine::DocState;
use egui::{Color32, CornerRadius, Rect, Ui, pos2, vec2};
use serde_json::json;

/// Opens the document design controls in the ribbon.
pub(crate) fn design(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    theme_gallery(app, row);
    design_options(app, row);
}

fn theme_gallery(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let themes = deckcraft_model::theme::builtin_themes();
    let active = app.session.active();
    let current = active.and_then(deckcraft_engine::DocState::design_master).map(|m| m.theme.name.as_str());
    let opened = active.and_then(deckcraft_engine::DocState::opened_design_theme);
    // Leave the built-in keys stable when the opened tile is present.
    let opened_key = themes.len();
    let names: Vec<_> = themes.iter().map(|t| t.name.clone()).collect();
    let paints: Vec<Box<dyn Fn(&ContentPainterCx, Rect) + '_>> = themes
        .iter()
        .map(|th| Box::new(move |cx: &ContentPainterCx, r| paint_theme_tile(cx, r, th)) as Box<dyn Fn(&ContentPainterCx, Rect)>)
        .collect();
    let mut items: Vec<_> = names
        .iter()
        .zip(&paints)
        .enumerate()
        .map(|(i, (name, paint))| GalleryItem { key: i, label: tl!(name).to_string().into(), face: GalleryFace::Paint(&**paint) })
        .collect();
    let opened_paint = opened.map(|(theme, _)| move |cx: &ContentPainterCx, r: Rect| paint_theme_tile(cx, r, theme));
    if let (Some((theme, _)), Some(paint)) = (opened, opened_paint.as_ref()) {
        items.insert(0, GalleryItem { key: opened_key, label: opened_scheme_label(&theme.name).into(), face: GalleryFace::Paint(paint) });
    }
    let selected = if opened.is_some_and(|(_, current)| current) { Some(opened_key) } else { names.iter().position(|n| Some(n.as_str()) == current) };
    let selected_in_grid = selected.and_then(|key| items.iter().position(|item| item.key == key));
    let mut picked = None;
    row.group(RibbonGroup::new("themes", tl!("Themes"), Icon::Themes.id().into()), |ui| {
        let mut more_pick = None;
        let mut more = |ui: &mut Ui, cx: &mut BodyCx<'_>| {
            if let Some(i) = grid_pick(ui, TileGrid::new(tl!("Themes")).card_columns(4), items.len(), selected_in_grid, |i| {
                let i = items[i].key;
                if let Some((theme, _)) = opened
                    && i == opened_key
                {
                    return Tile::new(opened_scheme_label(&theme.name)).thumb(ThumbAspect::new(3, 2), move |cx, r| paint_theme_tile(cx, r, theme));
                }
                let th = &themes[i];
                Tile::new(tl!(&names[i]).to_string()).thumb(ThumbAspect::new(3, 2), move |cx, r| paint_theme_tile(cx, r, th))
            }) {
                more_pick = Some(items[i].key);
                cx.request_close();
            }
        };
        let output = Gallery::new(tl!("Themes"), &items, selected.as_ref())
            .tiles(5, 2)
            // Wide enough for built-in theme names (DeckCraft, Coral Reef, Nocturne) without truncating to "Dec...".
            .aspect(ThumbAspect::new(5, 2))
            .caption(CaptionPlace::Below)
            .more(GalleryMore::Body(&mut more))
            .show(ui);
        picked = output.picked.or(more_pick);
        // PLAN: plan error: design.browseTheme requires import data; the picker command is app.browseThemeDialog.
        Button::command("app.browseThemeDialog").label(tl!("Browse for Themes…")).icon(Icon::Themes.id()).show(ui);
    });
    if let Some(i) = picked {
        let params = if i == opened_key { json!({"opened": true}) } else { json!({"name": names[i]}) };
        let _ = app.run("design.theme", params);
    }
}

fn design_options(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    if let Some(th) = app.session.active().and_then(DocState::design_master).map(|m| m.theme.clone()) {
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
            .map(|(i, (th, paint))| GalleryItem { key: i, label: tl!(&th.colors.name).to_string().into(), face: GalleryFace::Paint(&**paint) })
            .collect();
        row.group(RibbonGroup::new("variants", tl!("Variants"), Icon::Themes.id().into()), |ui| {
            if let Some(index) = Gallery::new(tl!("Variants"), &items, current.as_ref())
                .tiles(4, 2)
                // Wide enough for variant names such as "DeckCraft 2" so all four remain distinguishable.
                .aspect(ThumbAspect::new(8, 3))
                .caption(CaptionPlace::Below)
                .show(ui)
                .picked
            {
                let _ = app.run("design.variant", json!({"index": index}));
            }
        });
    }
    row.group(RibbonGroup::new("theme-options", tl!("Customize"), Icon::Colors.id().into()), |ui| {
        ui.horizontal(|ui| {
            let button = Button::new(tl!("Colors")).icon(Icon::Colors.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
            Menu::new(tl!("Colors")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                let active = app.session.active();
                let current = active.and_then(DocState::design_master);
                let opened = active.and_then(DocState::opened_design_schemes).map(|(colors, _)| colors);
                let opened_current = opened.is_some_and(|colors| current.is_some_and(|master| &master.theme.colors == colors));
                if let Some(colors) = opened
                    && MenuItem::new(opened_scheme_label(&colors.name))
                        .check(opened_current)
                        .sample(ThumbAspect::new(48, 10), color_scheme_sample(opened_color_key(colors), colors))
                        .show(ui)
                        .ran
                {
                    let _ = app.run("design.colors", json!({"opened": true}));
                }
                for (i, cs) in deckcraft_model::theme::builtin_color_schemes().into_iter().enumerate() {
                    let sample = color_scheme_sample(i as u64, &cs);
                    // PLAN: plan error: the widget MenuItem::new takes a label; the two-argument signature belongs to cloud-ui.
                    if MenuItem::new(tl!(&cs.name).to_string()).sample(ThumbAspect::new(48, 10), sample).show(ui).ran {
                        let _ = app.run("design.colors", json!({"name": cs.name}));
                    }
                }
                if MenuItem::new(tl!("Customize Colors…")).show(ui).ran {
                    let _ = app.run("design.colors", json!({}));
                }
            });
            let button = Button::new(tl!("Fonts")).icon(Icon::Fonts.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
            Menu::new(tl!("Fonts")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                let active = app.session.active();
                let current = active.and_then(DocState::design_master);
                let opened = active.and_then(DocState::opened_design_schemes).map(|(_, fonts)| fonts);
                let opened_current = opened.is_some_and(|fonts| current.is_some_and(|master| &master.theme.fonts == fonts));
                if let Some(fonts) = opened
                    && MenuItem::new(opened_scheme_label(&fonts.name))
                        .check(opened_current)
                        .detail(format!("{} / {}", fonts.major.latin, fonts.minor.latin))
                        .show(ui)
                        .ran
                {
                    let _ = app.run("design.fonts", json!({"opened": true}));
                }
                for fs in deckcraft_model::theme::builtin_font_schemes() {
                    if MenuItem::new(fs.name.clone()).detail(format!("{} / {}", fs.major.latin, fs.minor.latin)).show(ui).ran {
                        let _ = app.run("design.fonts", json!({"name": fs.name}));
                    }
                }
                if MenuItem::new(tl!("Customize Fonts…")).show(ui).ran {
                    let _ = app.run("design.fonts", json!({}));
                }
            });
            let button = Button::new(tl!("Effects")).icon(Icon::ShapeEffects.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
            Menu::new(tl!("Effects")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for fs in deckcraft_model::theme::builtin_format_schemes() {
                    if MenuItem::new(fs.name.clone()).show(ui).ran {
                        let _ = app.run("design.effects", json!({"name": fs.name}));
                    }
                }
            });
            let button = Button::new(tl!("Background\nStyles"))
                .icon(Icon::BackgroundStyles.id())
                .arrangement(Arrangement::Stacked)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(crate::i18n::t_flat("Background Styles")).opened_by(&button.response, Trigger::Click).show(ui, |ui, cx| {
                let scheme = app.color_scheme();
                let slots = [
                    deckcraft_color::SchemeSlot::Lt1,
                    deckcraft_color::SchemeSlot::Lt2,
                    deckcraft_color::SchemeSlot::Dk2,
                    deckcraft_color::SchemeSlot::Dk1,
                ];
                let grid = TileGrid::new(crate::i18n::t_flat("Background Styles"))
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
                    let style = crate::i18n::fmt(tl!("Style {n}"), &[("n", (i + 1).to_string().as_str())]);
                    Tile::new(style.clone()).tooltip(style).thumb(ThumbAspect::new(12, 7), move |cx, r| {
                        cx.with_draw(|draw| draw.data_fill(&PaintShape::Rect(r, CornerRadius::same(2)), DataColor::new(shade)));
                    })
                }) {
                    let _ = app.run("design.background", json!({"style": index + 1, "all": true}));
                    cx.request_close();
                }
                if MenuItem::new(tl!("Reset Slide Background")).show(ui).ran {
                    let _ = app.run("design.background", json!({"reset": true}));
                }
            });
        });
    });
    row.group(RibbonGroup::new("slide-size", tl!("Slide Size"), Icon::SlideSize.id().into()), |ui| {
        ui.horizontal(|ui| {
            let button = Button::new(tl!("Slide\nSize")).icon(Icon::SlideSize.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
            Menu::new(tl!("Slide Size")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for (label, preset) in [("Standard (4:3)", "standard"), ("Widescreen (16:9)", "widescreen")] {
                    if MenuItem::new(tl!(label)).show(ui).ran {
                        let _ = app.run("design.slideSize", json!({"preset": preset}));
                    }
                }
                if MenuItem::new(tl!("Page Setup…")).show(ui).ran {
                    app.open_dialog("slideSize", json!({}));
                }
            });
            Button::command(CommandRef::with_params("view.pane", json!({"pane": "background"})))
                .label(tl!("Format\nBackground"))
                .icon(Icon::FormatBackground.id())
                .arrangement(Arrangement::Stacked)
                .show(ui);
        });
    });
    row.group(RibbonGroup::new("designer", tl!("Design Ideas"), Icon::DesignIdeas.id().into()), |ui| {
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "designer"})))
            .label(tl!("Design\nIdeas"))
            .icon(Icon::DesignIdeas.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

fn opened_scheme_label(name: &str) -> String {
    if name.trim().is_empty() {
        tl!("Opened presentation").to_string()
    } else {
        crate::i18n::fmt(tl!("{name} (opened presentation)"), &[("name", name)])
    }
}

/// The paint key of an opened palette: it names the displayed colours, so a different
/// document's palette is a different face. The top bit keeps it apart from built-in indexes.
fn opened_color_key(scheme: &ColorScheme) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    scheme.colors.iter().take(10).skip(2).for_each(|color| color.hash(&mut hasher));
    hasher.finish() | (1 << 63)
}

fn color_scheme_sample(key: u64, scheme: &ColorScheme) -> FacePaint {
    let colors = scheme.colors;
    FacePaint::new(key, move |cx, r| {
        cx.with_draw(|draw| {
            for (k, color) in colors.iter().take(10).skip(2).enumerate() {
                let rect = Rect::from_min_size(r.min + vec2(k as f32 * 12.0, 3.0), vec2(11.0, 14.0));
                draw.data_fill(&PaintShape::Rect(rect, CornerRadius::ZERO), DataColor::new(theme::to_color32(*color)));
            }
        })
    })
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

#[cfg(test)]
mod tests {
    use deckcraft_engine::Session;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn design_gallery_tiles_are_wide_enough_for_captions() {
        let mut h = crate::test_harness::harness_with(
            Session::with_new(),
            crate::Services::default(),
            Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            |_| {},
        );
        h.state_mut().ui.tab = "Design".into();
        h.run_steps(4);
        let themes = h.get_by_role_and_label(Role::Group, "Themes");
        for label in ["DeckCraft", "Harbor", "Ember", "Meadow", "Nocturne"] {
            let rect = themes.get_by_role_and_label(Role::RadioButton, label).rect();
            assert!(rect.width() >= 60.0, "theme tile {label:?} is only {} px wide", rect.width());
        }
        let variants = h.get_by_role_and_label(Role::Group, "Variants");
        for label in ["DeckCraft", "DeckCraft 2", "DeckCraft 3", "DeckCraft 4"] {
            let rect = variants.get_by_role_and_label(Role::RadioButton, label).rect();
            assert!(rect.width() >= 64.0, "variant tile {label:?} is only {} px wide", rect.width());
        }
        assert!(h.query_by_label("Scroll ribbon right").is_none(), "Design ribbon fits within 1440 px without scrolling");
    }
}
