use super::arrange::{arrange_group, size_group};
use super::galleries::{apply_fill, apply_line_answer, cref_param, effects_menu, outline_menu, quick_styles, shapes_gallery};
use super::{Icon, SlideApp, Ui, json};
use crate::panels::color_row::{color_menu, take_color_answer};
use craft::behavior::{Selection, SelectionChange};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu};
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, PopupKind, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, TooltipSpec,
    Trigger,
};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::display::Divider;
use craft::ui::form::SliderField;
use craft::ui::layout_components::Stack;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::{commands, env::UnitKind};
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid};
use egui::{Color32, Rect, Stroke, pos2};

fn selected_warp(app: &SlideApp) -> Option<String> {
    let doc = app.session.active()?;
    let id = doc.selection.text.as_ref().map(|t| t.shape).or_else(|| doc.selection.shapes.first().copied())?;
    doc.shape(id)?.text.as_ref()?.body.warp.clone()
}

/// The preset's guides, or two straight lines for No Transform.
fn paint_warp_icon(p: &egui::Painter, r: Rect, name: Option<&str>, color: Color32) {
    let Some(name) = name else {
        let y0 = r.min.y + r.height() * 0.32;
        let y1 = r.min.y + r.height() * 0.68;
        p.line_segment([pos2(r.min.x, y0), pos2(r.max.x, y0)], Stroke::new(1.0, color));
        p.line_segment([pos2(r.min.x, y1), pos2(r.max.x, y1)], Stroke::new(1.0, color));
        return;
    };
    let rect = deckcraft_geom::Rect::new((r.min.x + 1.0) as f64, (r.min.y + 1.0) as f64, (r.max.x - 1.0) as f64, (r.max.y - 1.0) as f64);
    let Some(w) = deckcraft_geom::warp::warp(name, &[], rect) else { return };
    for band in &w.bands {
        match band {
            deckcraft_geom::warp::Band::Fill { top, bottom } => {
                stroke_guide(p, top, color);
                stroke_guide(p, bottom, color);
            }
            deckcraft_geom::warp::Band::Follow { path, .. } => stroke_guide(p, path, color),
        }
    }
}

fn stroke_guide(p: &egui::Painter, g: &deckcraft_geom::warp::Guide, color: Color32) {
    let len = g.length();
    if !(len.is_finite() && len > 1.0) {
        return;
    }
    let n = 20i32;
    let mut pts = Vec::with_capacity((n + 1) as usize);
    for i in 0..=n {
        let (q, _) = g.at(len * f64::from(i) / f64::from(n));
        if q.x.is_finite() && q.y.is_finite() {
            pts.push(pos2(q.x as f32, q.y as f32));
        }
    }
    if pts.len() >= 2 {
        p.add(egui::Shape::Path(egui::epaint::PathShape {
            points: pts,
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke: Stroke::new(1.0, color).into(),
        }));
    }
}

/// Opens shape, text, accessibility, arrangement and size controls.
pub(crate) fn shape_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    // Answers outlive their popup bodies. Taking each keyed answer outside group measurement
    // removes it once, so a second pass cannot reapply it.
    if let Some(pick) = take_color_answer(app, "ribbon.shapeFormat.shapeFill") {
        apply_fill(app, pick);
    }
    apply_line_answer(app, "ribbon.shapeFormat.shapeOutline");
    for (key, command) in [("ribbon.shapeFormat.textFill", "format.color"), ("ribbon.shapeFormat.textOutline", "format.textOutline")] {
        if let Some(pick) = take_color_answer(app, key) {
            apply_text_color(app, command, pick);
        }
    }
    row.group(RibbonGroup::new("shapeFormat.insert", "Insert Shapes", Icon::Shapes.id().into()), |ui| {
        let response = Button::new(tl!("Shapes"))
            .icon(Icon::Shapes.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Shapes")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| {
            if let Some(preset) = shapes_gallery(ui, cx) {
                let _ = app.run("tool.set", json!({"kind": "shape", "preset": preset}));
            }
        });
        Button::command("insert.textBox").icon(Icon::TextBox.id()).label(tl!("Text Box")).arrangement(Arrangement::Stacked).show(ui);
        let response = Button::new(crate::i18n::t_flat("Edit Shape"))
            .icon(Icon::EditShape.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "shape.fill").enabled)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(crate::i18n::t_flat("Edit Shape")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| {
            MenuItem::heading(tl!("Change Shape")).show(ui);
            if let Some(preset) = shapes_gallery(ui, cx) {
                let _ = app.run("shape.change", json!({"preset": preset}));
            }
            Divider::horizontal().show(ui);
            MenuItem::command(CommandRef::with_params("shape.editPoints", json!({"on": true}))).label(tl!("Edit Points")).show(ui);
            Divider::horizontal().show(ui);
            smooth_corners_row(app, ui);
        });
        let response = Button::new(tl!("Merge Shapes"))
            .icon(Icon::MergeShapes.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "shape.merge").enabled)
            .tooltip(TooltipSpec::new(tl!("Merge Shapes")))
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Merge Shapes")).opened_by(&response.response, Trigger::Click).show(ui, |ui, _| {
            for (op, label) in deckcraft_engine::cmd::merge::OPS {
                MenuItem::command(CommandRef::with_params("shape.merge", json!({"op": op}))).label(label).show(ui);
            }
        });
    });
    row.group(RibbonGroup::new("shapeFormat.styles", "Shape Styles", Icon::QuickStyles.id().into()), |ui| {
        let response = Button::new(crate::i18n::t_flat("Shape Styles"))
            .icon(Icon::QuickStyles.id())
            .arrangement(Arrangement::Stacked)
            .enabled(commands::resolve(ui.ctx(), "shape.fill").enabled)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(crate::i18n::t_flat("Shape Styles")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| quick_styles(app, ui, cx));
        Stack::new().show(ui, |ui, _| {
            let command = CommandRef::with_params("shape.fill", json!({"color": app.last_fill.clone()}));
            SplitButton::<String>::command(
                command,
                SplitMenu::Body(Box::new(|ui, cx| {
                    if let Some(pick) = color_menu(app, ui, cx, "ribbon.shapeFormat.shapeFill", Some("No Fill")) {
                        apply_fill(app, pick);
                    }
                    MenuItem::command(CommandRef::with_params("view.pane", json!({"pane": "format", "tab": "fill"})))
                        .label(tl!("Gradient…"))
                        .show(ui);
                })),
            )
            .icon(Icon::ShapeFill.id())
            .label(tl!("Shape Fill"))
            .arrow_label(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!("Shape Fill"))]))
            .show(ui);
            let command = CommandRef::with_params("shape.line", json!({"color": app.last_outline.clone()}));
            SplitButton::<String>::command(
                command,
                SplitMenu::Body(Box::new(|ui, cx| {
                    outline_menu(app, ui, cx, "ribbon.shapeFormat.shapeOutline");
                })),
            )
            .icon(Icon::ShapeOutline.id())
            .label(tl!("Shape Outline"))
            .arrow_label(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!("Shape Outline"))]))
            .show(ui);
            let response = Button::new(tl!("Shape Effects"))
                .icon(Icon::ShapeEffects.id())
                .enabled(commands::resolve(ui.ctx(), "shape.fill").enabled)
                .trailing_icon(DisclosureGlyph::menu_button())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Shape Effects")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| effects_menu(app, ui, cx));
        });
    });
    row.group(RibbonGroup::new("shapeFormat.wordArt", "Decorative Text Styles", Icon::TextEffects.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            let response = Button::new(tl!("Text Fill"))
                .icon(Icon::TextFill.id())
                .enabled(commands::resolve(ui.ctx(), "format.color").enabled)
                .trailing_icon(DisclosureGlyph::menu_button())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Text Fill")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| {
                if let Some(pick) = color_menu(app, ui, cx, "ribbon.shapeFormat.textFill", None) {
                    apply_text_color(app, "format.color", pick);
                }
                if let Some(sh) = app.session.active().and_then(|d| d.selected_shapes().first().map(|s| (*s).clone())) {
                    Divider::horizontal().show(ui);
                    crate::panes::text_transparency_slider(app, ui, &sh);
                }
            });
            let response = Button::new(tl!("Text Outline"))
                .icon(Icon::TextOutline.id())
                .enabled(commands::resolve(ui.ctx(), "format.textOutline").enabled)
                .trailing_icon(DisclosureGlyph::menu_button())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Text Outline")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| {
                if let Some(pick) = color_menu(app, ui, cx, "ribbon.shapeFormat.textOutline", Some("No Outline")) {
                    apply_text_color(app, "format.textOutline", pick);
                }
                crate::panes::text_outline_width_slider(app, ui);
            });
            let response = Button::new(tl!("Text Effects"))
                .icon(Icon::TextEffects.id())
                .enabled(commands::resolve(ui.ctx(), "shape.fill").enabled)
                .trailing_icon(DisclosureGlyph::menu_button())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Text Effects")).opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| {
                MenuItem::command("format.textShadow").label(tl!("Shadow")).show(ui);
                crate::panes::text_shadow_transparency_slider(app, ui);
                Divider::horizontal().show(ui);
                MenuItem::heading(tl!("Transform")).show(ui);
                let follow: Vec<_> =
                    deckcraft_geom::warp::CATALOG.iter().filter(|p| deckcraft_geom::warp::is_follow(p.id)).map(|p| (p.id, p.label)).collect();
                let warp: Vec<_> = std::iter::once(("none", "No Transform"))
                    .chain(deckcraft_geom::warp::CATALOG.iter().filter(|p| !deckcraft_geom::warp::is_follow(p.id)).map(|p| (p.id, p.label)))
                    .collect();
                MenuItem::heading(tl!("Follow Path")).show(ui);
                warp_grid(app, ui, cx, "Follow Path transforms", &follow, false);
                MenuItem::heading(tl!("Warp")).show(ui);
                warp_grid(app, ui, cx, "Warp transforms", &warp, true);
            });
        });
    });
    row.group(RibbonGroup::new("shapeFormat.accessibility", "Accessibility", Icon::AltText.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "altText"})))
            .icon(Icon::AltText.id())
            .label(tl!("Alt Text"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    arrange_group(app, row);
    size_group(app, row);
    row.group(RibbonGroup::new("shapeFormat.format", "Format", Icon::FormatBackground.id().into()), |ui| {
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "format"})))
            .icon(Icon::FormatBackground.id())
            .label(crate::i18n::t_flat("Format Pane"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

fn apply_text_color(app: &mut SlideApp, command: &str, pick: Option<deckcraft_model::ColorRef>) {
    let _ = app.run(command, json!({"color": pick.as_ref().map(cref_param)}));
}

fn warp_grid(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>, label: &str, presets: &[(&'static str, &'static str)], scroll: bool) {
    let current = selected_warp(app);
    let selection =
        presets.iter().find(|(id, _)| *id == current.as_deref().unwrap_or("none")).map(|(id, _)| Selection::single(*id)).unwrap_or_default();
    let source = craft::behavior::keyed(presets, |(id, _)| *id);
    let grid = TileGrid::new(label.to_owned())
        .select(SelectMode::Single)
        .selection(Bind::given(selection))
        .allow_empty(false)
        .slow_click_rename(false)
        .natural_height(!scroll)
        .caption(CaptionPlace::None)
        .thumb_size(ThumbSize::Small)
        .aspect(34.0 / 28.0)
        .card_columns(8)
        .sizing(Sizing::FillWidth);
    let grid = if scroll { grid.max_rows(7) } else { grid };
    let output = grid.show_items(ui, &source, &mut |id, _| {
        let name = presets.iter().find(|(key, _)| key == id).map_or(*id, |(_, name)| *name);
        let preset = (*id != "none").then_some(*id);
        Tile::new(name).thumb(ThumbAspect::new(34, 28), move |cx, rect| {
            paint_warp_icon(&cx.painter, rect.shrink(4.0), preset, cx.ink());
        })
    });
    // contract/items/lead.rs::click_pick reports Picked when a click leaves selection unchanged.
    let picked = output.response.events.iter().find_map(|event| match event {
        CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } => keys.last().copied(),
        CollectionEvent::Picked { key, .. } | CollectionEvent::Activate(key) => Some(*key),
        _ => None,
    });
    if let Some(preset) = picked {
        let _ = app.run("format.textWarp", json!({"preset": preset}));
        cx.request_close();
    }
}

/// Retain a rectangle's radius so smoothing can be adjusted after it becomes a custom path.
fn smooth_corners_row(app: &mut SlideApp, ui: &mut Ui) {
    let Some((id, radius)) = app.session.active().and_then(|d| {
        let id = *d.selection.shapes.first()?;
        let sh = d.shape(id)?;
        let x = sh.xfrm?;
        let ss = x.w.min(x.h).max(0.0);
        let own = match &sh.geom {
            deckcraft_model::Geom::Preset { name, adj } if name == "roundRect" => {
                Some(ss * adj.first().copied().unwrap_or(16667.0).clamp(0.0, 50000.0) / 100000.0)
            }
            deckcraft_model::Geom::Preset { name, .. } if name == "rect" => Some(ss * 16667.0 / 100000.0),
            _ => None,
        };
        Some((id, own))
    }) else {
        return;
    };
    let mut state = app.smooth_corners.get(&id).copied().unwrap_or((radius.unwrap_or(0.0), 0.0));
    if let Some(radius) = radius {
        state.0 = radius;
    }
    let usable = radius.is_some() || app.smooth_corners.contains_key(&id);
    let output = SliderField::new(tl!("Smooth Corners"), Bind::given(state.1), 0.0..=100.0)
        .unit_kind(UnitKind::Percent)
        .step(1.0)
        .enabled(usable)
        .tooltip(TooltipSpec::new(tl!("Smooth Corners")).disabled_text(tl!("For rectangles and rounded rectangles")))
        .show(ui);
    if let Some(value) = output.edit.events.landed() {
        state.1 = *value;
        app.smooth_corners.insert(id, state);
    }
    // PLAN: plan error: Commit-only handling misses same-pass Set edits folded by behavior::EditEvents::push.
    if let Some(smoothing) = output.edit.events.committed() {
        let _ = app.run("shape.smoothCorners", json!({"smoothing": smoothing, "radius": state.0}));
    }
}
