use super::galleries::{Fl, kurbo_flatten, layout_gallery, shapes_gallery};
use super::pictures::{Visual, picture};
use super::view::zoom_menu;
use super::{Icon, SlideApp, states};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::pages::ui::TableSizePicker;
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu};
use craft::ui::contract::{Bind, BodyCx, Entry, MemoKey, MemoProps, Props as _, Show as _, ShowContainer as _, TooltipSpec, Trigger};
use craft::ui::display::Divider;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::{IconPicker, IconPickerGroup, IconPickerGroups, IconPickerItem, IconPickerSearch};
use craft::ui::popover::Popover;
use craft::ui::primitives::{Glyph, IconSpec};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::commands;
use craft::ui::style::UiTokens;
use deckcraft_engine::ToolKind;
use egui::{Color32, Rect, Ui, pos2};
use serde_json::json;
use std::sync::OnceLock;

/// The states Insert ▸ Checkbox and Shape Format ▸ Checkbox offer, with their menu labels.
pub(super) const CHECK_STATES: [(&str, &str); 3] = [("checked", "Checked"), ("unchecked", "Unchecked"), ("crossed", "Crossed")];

/// "{name} options", the name of a split button's arrow.
fn options_label(name: &str) -> String {
    crate::i18n::fmt(tl!("{name} options"), &[("name", name)])
}

/// Insert ▸ Symbols ▸ Harvey Ball: the button inserts a quarter-filled ball; its menu offers 0/4 to 4/4.
fn harvey_ball_button(app: &mut SlideApp, ui: &mut Ui) {
    let entries: Vec<_> = (0..=4u16)
        .map(|value| {
            let entry = Entry::new(value, format!("{value}/4"));
            match picture(Visual::Ball { value, of: 4 }) {
                Some(icon) => entry.icon(icon),
                None => entry,
            }
        })
        .collect();
    let ball = SplitButton::command("insert.harveyBall", SplitMenu::Entries(&entries))
        .label(tl!("Harvey Ball"))
        .icon(Icon::HarveyBall.id())
        .tooltip(TooltipSpec::new(tl!("Insert a Harvey ball")))
        .arrow_label(options_label(tl!("Harvey Ball")))
        .show(ui);
    if let Some(value) = ball.chosen {
        let _ = app.run("insert.harveyBall", json!({"value": value, "of": 4}));
    }
}

/// Insert ▸ Symbols ▸ Checkbox: the button inserts a ticked box; its menu offers each state.
fn checkbox_button(app: &mut SlideApp, ui: &mut Ui) {
    let entries: Vec<_> = CHECK_STATES
        .iter()
        .map(|(state, label)| {
            let entry = Entry::new(*state, crate::i18n::t(label));
            match picture(Visual::Check(state)) {
                Some(icon) => entry.icon(icon),
                None => entry,
            }
        })
        .collect();
    let check = SplitButton::command("insert.checkbox", SplitMenu::Entries(&entries))
        .label(tl!("Checkbox"))
        .icon(Icon::Checkbox.id())
        .tooltip(TooltipSpec::new(tl!("Insert a checkbox")))
        .arrow_label(options_label(tl!("Checkbox")))
        .show(ui);
    if let Some(state) = check.chosen {
        let _ = app.run("insert.checkbox", json!({"state": state}));
    }
}

fn photo_album_button(app: &mut SlideApp, ui: &mut Ui) {
    let entries = [
        Entry::new("insert.photoAlbum", tl!("New Photo Album…")).enabled(commands::resolve(ui.ctx(), "insert.photoAlbum").enabled),
        Entry::new("insert.photoAlbumEdit", tl!("Edit Photo Album…")).enabled(commands::resolve(ui.ctx(), "insert.photoAlbumEdit").enabled),
    ];
    let picked = SplitButton::command("insert.photoAlbum", SplitMenu::Entries(&entries))
        .label(tl!("Photo Album"))
        .icon(Icon::Picture.id())
        .arrangement(Arrangement::Stacked)
        .arrow_label(tl!("Photo Album options"))
        .show(ui);
    if let Some(id) = picked.chosen {
        let _ = app.run(id, json!({}));
    }
}

/// Opens the groups for inserting slide content.
pub(crate) fn insert(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("slides", tl!("Slides"), Icon::NewSlide.id().into()), |ui| {
        SplitButton::<()>::command("slide.new", SplitMenu::Body(Box::new(|ui, cx| layout_gallery(app, ui, cx, "slide.new", 0.0))))
            .icon(Icon::NewSlide.id())
            .arrangement(Arrangement::Stacked)
            .arrow_label(crate::i18n::fmt(tl!("{name} options"), &[("name", crate::i18n::t_flat("New Slide").as_str())]))
            .show(ui);
    });
    row.group(RibbonGroup::new("tables", tl!("Tables"), Icon::Table.id().into()), |ui| {
        let button = Button::new(tl!("Table"))
            .icon(Icon::Table.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "insert.table").enabled)
            .show(ui);
        Menu::new(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!("Table"))])).opened_by(&button.response, Trigger::Click).show(
            ui,
            |ui, cx| {
                if let Some((rows, columns)) = TableSizePicker::new(tl!("Insert Table")).show(ui).picked {
                    let _ = app.run("insert.table", json!({"rows": rows, "cols": columns}));
                    cx.request_close();
                }
                Divider::horizontal().show(ui);
                if MenuItem::new(tl!("Insert Table…")).show(ui).ran {
                    app.open_dialog("table", json!({}));
                    cx.request_close();
                }
                MenuItem::command(states::tool_ref(&ToolKind::Shape { preset: deckcraft_engine::tools::DRAW_TABLE.into() }, false))
                    .label(tl!("Draw Table"))
                    .show(ui);
            },
        );
    });
    row.group(RibbonGroup::new("pictures", tl!("Images"), Icon::Picture.id().into()), |ui| {
        Button::command("app.insertPictureDialog").label(tl!("Pictures")).icon(Icon::Picture.id()).arrangement(Arrangement::Stacked).show(ui);
        photo_album_button(app, ui);
        Button::new(tl!("Screenshot"))
            .icon(Icon::Screenshot.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new(tl!("Screenshot")).disabled_text(tl!("Screenshot (not available yet)")))
            .show(ui);
    });
    row.group(RibbonGroup::new("illustrations", "Illustrations", Icon::Shapes.id().into()), |ui| {
        let shapes = Button::new(tl!("Shapes"))
            .icon(Icon::Shapes.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "shape.insert").enabled)
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Shapes")).opened_by(&shapes.response, Trigger::Click).show(ui, |ui, cx| {
            if let Some(preset) = shapes_gallery(ui, cx) {
                let tool = states::tool_ref(&ToolKind::Shape { preset: preset.into() }, false);
                let _ = app.run(&tool.id, tool.params);
                cx.request_close();
            }
        });
        let icons = Button::new(tl!("Icons"))
            .icon(Icon::Icons.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "insert.icon").enabled)
            .popup(PopupKind::Dialog)
            .show(ui);
        Popover::new(tl!("Icons"), Bind::kept()).overlay(|overlay| overlay.opened_by(&icons.response, Trigger::Click)).show(ui, |ui, cx| {
            icons_popup(app, ui, cx);
        });
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "smartart"})))
            .label(tl!("Diagram"))
            .icon(Icon::SmartArt.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
        let chart = Button::new(tl!("Chart"))
            .icon(Icon::Chart.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "insert.chart").enabled)
            .popup(PopupKind::Menu)
            .show(ui);
        let entries: Vec<_> = chart_menu_types()
            .into_iter()
            .map(|kind| match kind {
                Some(kind) => Entry::new(format!("{kind:?}"), kind.label()),
                None => Entry::separator(),
            })
            .collect();
        if let Some(kind) = Menu::new("Chart types").opened_by(&chart.response, Trigger::Click).pick(ui, &entries).picked {
            let _ = app.run("insert.chart", json!({"type": kind}));
        }
    });
    row.group(RibbonGroup::new("links", tl!("Links"), Icon::Link.id().into()), |ui| {
        let zoom = Button::new(tl!("Zoom"))
            .icon(Icon::Zoom.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "insert.zoom").enabled)
            .popup(PopupKind::Dialog)
            .show(ui);
        Popover::new("Zoom destinations", Bind::kept()).overlay(|overlay| overlay.opened_by(&zoom.response, Trigger::Click)).show(ui, |ui, cx| {
            zoom_menu(app, ui, cx);
        });
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "hyperlink"})))
            .label(tl!("Link"))
            .icon(Icon::Link.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
        let action = Button::new(tl!("Action"))
            .icon(Icon::Action.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "insert.actionButton").enabled)
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!("Action"))])).opened_by(&action.response, Trigger::Click).show(
            ui,
            |ui, cx| {
                // Named as the buttons' pictures read, not by their command ids.
                for (kind, name) in [
                    ("back", "Back or Previous"),
                    ("forward", "Forward or Next"),
                    ("beginning", "Beginning"),
                    ("end", "End"),
                    ("home", "Home"),
                    ("information", "Information"),
                    ("return", "Return"),
                    ("movie", "Video"),
                    ("document", "Document"),
                    ("sound", "Sound"),
                    ("help", "Help"),
                    ("custom", "Custom"),
                ] {
                    MenuItem::command(CommandRef::with_params("insert.actionButton", json!({"kind": kind})))
                        .label(crate::i18n::fmt(tl!("Action Button: {kind}"), &[("kind", tl!(name))]))
                        .show(ui);
                }
                Divider::horizontal().show(ui);
                let has_selection = app.session.active().is_some_and(|s| !s.selection.shapes.is_empty());
                if MenuItem::new(tl!("Action Settings…")).enabled(has_selection).show(ui).ran {
                    app.open_dialog("action", json!({}));
                    cx.request_close();
                }
            },
        );
    });
    row.group(RibbonGroup::new("comments", tl!("Comments"), Icon::Comment.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "comment"})))
            .label(tl!("Comment"))
            .icon(Icon::Comment.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("text", tl!("Text"), Icon::TextBox.id().into()), |ui| {
        Button::command("insert.textBox").icon(Icon::TextBox.id()).arrangement(Arrangement::Stacked).show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "headerFooter"})))
            .label(crate::i18n::t_flat("Header & Footer"))
            .icon(Icon::HeaderFooter.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
        let decorative = Button::new(tl!("Decorative Text"))
            .icon(Icon::WordArt.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "insert.wordArt").enabled)
            .show(ui);
        Menu::new("Decorative Text styles").opened_by(&decorative.response, Trigger::Click).show(ui, |ui, _| {
            for style in 0..6 {
                MenuItem::command(CommandRef::with_params("insert.wordArt", json!({"style": style})))
                    .label(crate::i18n::fmt(tl!("Decorative Text style {n}"), &[("n", (style + 1).to_string().as_str())]))
                    .show(ui);
            }
        });
        Button::command("insert.dateTime").icon(Icon::DateTime.id()).arrangement(Arrangement::Stacked).show(ui);
        Button::command("insert.slideNumber").icon(Icon::SlideNumber.id()).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("symbols", tl!("Symbols"), Icon::Symbol.id().into()), |ui| {
        for (id, icon, label) in [("equation", Icon::Equation, "Equation"), ("symbol", Icon::Symbol, "Symbol")] {
            Button::command(CommandRef::with_params("app.dialog", json!({"id": id})))
                .label(tl!(label))
                .icon(icon.id())
                .arrangement(Arrangement::Stacked)
                .show(ui);
        }
        Stack::new().show(ui, |ui, _| {
            harvey_ball_button(app, ui);
            checkbox_button(app, ui);
        });
    });
    row.group(RibbonGroup::new("media", tl!("Media"), Icon::Video.id().into()), |ui| {
        Button::command("app.insertVideoDialog").label(tl!("Video")).icon(Icon::Video.id()).arrangement(Arrangement::Stacked).show(ui);
        Button::command("app.insertAudioDialog").label(tl!("Audio")).icon(Icon::Audio.id()).arrangement(Arrangement::Stacked).show(ui);
    });
}

fn icons_popup(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    static GLYPHS: OnceLock<Vec<IconGlyph>> = OnceLock::new();
    let glyphs = GLYPHS.get_or_init(|| deckcraft_engine::icons::icons().iter().map(|icon| IconGlyph { name: icon.name }).collect());
    let mut groups: Vec<IconPickerGroup<&'static str>> = Vec::new();
    for (icon, glyph) in deckcraft_engine::icons::icons().iter().zip(glyphs) {
        let at = match groups.iter().position(|group| group.name == icon.category) {
            Some(at) => at,
            None => {
                groups.push(IconPickerGroup::new(icon.category, Vec::new()));
                groups.len() - 1
            }
        };
        groups[at].items.push(IconPickerItem::new(icon.name, icon.label).keywords(vec![icon.label.to_lowercase()]).icon(IconSpec::glyph(glyph)));
    }
    // The library scrolls its own rows under the search field, showing as many rows as production's 420-point list.
    if let Some(name) = IconPicker::new(tl!("Icons"), Bind::given(None), &groups)
        .group_display(IconPickerGroups::FlatWhileSearching)
        .search(IconPickerSearch::KeepsQuery)
        .empty(tl!("No icons match."))
        .max_rows(12)
        .columns(9)
        .show(ui)
        .picked
    {
        let _ = app.run("insert.icon", json!({"name": name}));
        cx.request_close();
    }
}

struct IconGlyph {
    name: &'static str,
}

impl MemoProps for IconGlyph {
    fn key(&self, key: &mut MemoKey) {
        key.feed_hash(&self.name);
    }
}

impl Glyph for IconGlyph {
    fn paint(&self, painter: &egui::Painter, _tokens: &UiTokens, rect: Rect, color: Color32, _mirrored: bool) {
        let Some(icon) = deckcraft_engine::icons::find(self.name) else { return };
        let Some(outline) = deckcraft_engine::icons::outline(self.name) else { return };
        let mut path = outline.clone();
        let view = deckcraft_engine::icons::VIEW;
        path.apply_affine(deckcraft_geom::Affine::scale_non_uniform(rect.width().max(1.0) as f64 / view, rect.height().max(1.0) as f64 / view));
        let width = (rect.width() * icon.stroke as f32 / view as f32).clamp(1.0, 3.5);
        let stroke_path = |points: Vec<egui::Pos2>, closed: bool| {
            if points.len() > 1 {
                if !closed {
                    painter.circle_filled(points[0], width / 2.0, color);
                    painter.circle_filled(points[points.len() - 1], width / 2.0, color);
                }
                painter.add(egui::Shape::Path(egui::epaint::PathShape {
                    points,
                    closed,
                    fill: Color32::TRANSPARENT,
                    stroke: egui::epaint::PathStroke::new(width, color),
                }));
            }
        };
        let mut points = Vec::new();
        kurbo_flatten(&path, |element| match element {
            Fl::Move(x, y) => {
                stroke_path(std::mem::take(&mut points), false);
                points.push(pos2(rect.min.x + x as f32, rect.min.y + y as f32));
            }
            Fl::Line(x, y) => points.push(pos2(rect.min.x + x as f32, rect.min.y + y as f32)),
            Fl::Close => stroke_path(std::mem::take(&mut points), true),
        });
        stroke_path(points, false);
    }
}

/// The chart types in the Insert Chart and Change Chart Type menus: the main ones, a separator
/// (`None`), then the Office 2016 types not already listed.
pub(super) fn chart_menu_types() -> Vec<Option<deckcraft_model::chart::ChartType>> {
    use deckcraft_model::chart::ChartType;
    let mut v: Vec<Option<ChartType>> = ChartType::MAIN.iter().copied().map(Some).collect();
    v.push(None);
    v.extend(ChartType::OFFICE_2016.iter().copied().filter(|k| !ChartType::MAIN.contains(k)).map(Some));
    v
}
