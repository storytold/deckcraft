use super::arrange::arrange_group;
use super::galleries::{LayoutPick, smartart_gallery};
use super::{Icon, SlideApp, Value, json};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{Entry, Gap, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::{self, CommandRef};
use craft::ui::runtime::env::Word;

/// Whether the engine allows `command`, for a button that only opens a menu and so fires nothing itself.
fn menu_enabled(ui: &egui::Ui, command: &str) -> bool {
    commands::resolve(ui.ctx(), CommandRef::new(command)).enabled
}

/// Opens the diagram's outline, layout, style and arrangement groups.
pub(crate) fn smartart_design(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let sel = app.session.active().and_then(deckcraft_engine::cmd::smartart::selected);
    let selected_row = app.ui.smartart_row;
    let (gid, n, kind, style, colors) = match &sel {
        Some((id, d)) => (Some(id.0), d.nodes.len(), d.kind.clone(), d.style.clone(), d.colors.clone()),
        None => (None, 0, String::new(), String::new(), String::new()),
    };
    let at = selected_row.min(n.saturating_sub(1));
    let add_index = if n == 0 { Value::Null } else { json!(at) };
    let outline = sel.map(|(_, d)| d.nodes);

    row.group(RibbonGroup::new("diagram.create", Word::plain("Create Graphic"), Icon::SmartArt.id().into()), |ui| {
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "smartart", "toggle": true})))
            .icon(Icon::SmartArt.id())
            .label(Word::plain("Text Pane"))
            .arrangement(Arrangement::Stacked)
            .tooltip(Word::plain("Type and organise the diagram's text"))
            .show(ui);
        Stack::new().gap(Gap::Tight).show(ui, |ui, _| {
            // Insert Picture stands on Add Shape's row, after it.
            let opener = Row::new().gap(Gap::Tight).show(ui, |ui, _| {
                let opener = Button::new(Word::plain("Add Shape"))
                    .icon(Icon::Plus.id())
                    .trailing_icon(DisclosureGlyph::menu_button())
                    .enabled(menu_enabled(ui, "smartArt.addNode"))
                    .show(ui);
                Button::command(CommandRef::with_params("app.smartArtPictureDialog", json!({"id": gid, "index": at})))
                    .icon(Icon::Picture.id())
                    .label(Word::plain("Insert Picture"))
                    .enabled(kind.starts_with("picture") && n > 0)
                    .tooltip(Word::plain("Put a picture in the selected node's picture placeholder"))
                    .show(ui);
                opener
            });
            let Some(opener) = opener.inner else { return };
            Menu::new(Word::plain("Add Shape")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
                for (label, position) in [
                    ("Add Shape After", "after"),
                    ("Add Shape Before", "before"),
                    ("Add Shape Above", "above"),
                    ("Add Shape Below", "below"),
                    ("Add Assistant", "assistant"),
                ] {
                    if MenuItem::command(CommandRef::with_params("smartArt.addNode", json!({"id": gid, "index": add_index, "position": position})))
                        .label(label)
                        .show(ui)
                        .ran
                    {
                        cx.request_close();
                    }
                }
            });
            for (label, command, icon) in [("Promote", "smartArt.promote", Icon::DecreaseIndent), ("Demote", "smartArt.demote", Icon::IncreaseIndent)]
            {
                Button::command(CommandRef::with_params(command, json!({"id": gid, "index": at}))).icon(icon.id()).label(label).show(ui);
            }
        });
    });
    row.group(RibbonGroup::new("diagram.layouts", Word::plain("Layouts"), Icon::Layout.id().into()), |ui| {
        let opener = Button::new(Word::plain("Layouts"))
            .icon(Icon::Layout.id())
            .trailing_icon(DisclosureGlyph::menu_button())
            .enabled(menu_enabled(ui, "smartArt.layout"))
            .show(ui);
        Menu::new(Word::plain("Layouts")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            let pick = LayoutPick {
                cmd: "smartArt.layout",
                extra: json!({"id": gid}),
                current: &kind,
                style: &style,
                colors: &colors,
                nodes: outline.as_deref(),
            };
            smartart_gallery(app, ui, cx, pick);
        });
        let opener = Button::new(Word::plain("Convert"))
            .icon(Icon::Layout.id())
            .trailing_icon(DisclosureGlyph::menu_button())
            .enabled(menu_enabled(ui, "smartArt.toText"))
            .show(ui);
        Menu::new(Word::plain("Convert")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for (command, label) in [("smartArt.toText", "Convert to Text"), ("smartArt.toShapes", "Convert to Shapes")] {
                if MenuItem::command(CommandRef::with_params(command, json!({"id": gid}))).label(label).show(ui).ran {
                    cx.request_close();
                }
            }
        });
    });
    row.group(RibbonGroup::new("diagram.styles", Word::plain("Diagram Styles"), Icon::SmartArt.id().into()), |ui| {
        let opener = Button::new(Word::plain("Change Colors"))
            .icon(Icon::ChangeChartType.id())
            .trailing_icon(DisclosureGlyph::menu_button())
            .enabled(menu_enabled(ui, "smartArt.colors"))
            .show(ui);
        let mut entries = Vec::new();
        for (key, label) in deckcraft_engine::cmd::smartart::COLORS {
            if matches!(key, "range23" | "accent1" | "accent1Grad") {
                entries.push(Entry::separator());
            }
            entries.push(Entry::new(key, label).checked(colors == key || (colors.is_empty() && key == "colorful")));
        }
        if let Some(colors) = Menu::new(Word::plain("Change Colors")).values().opened_by(&opener.response, Trigger::Click).pick(ui, &entries).picked {
            let _ = app.run("smartArt.colors", json!({"id": gid, "colors": colors}));
        }
        let opener = Button::new(Word::plain("Diagram Styles"))
            .icon(Icon::SmartArt.id())
            .trailing_icon(DisclosureGlyph::menu_button())
            .enabled(menu_enabled(ui, "smartArt.style"))
            .show(ui);
        let mut entries = Vec::new();
        for (key, label) in deckcraft_engine::cmd::smartart::STYLES {
            if key == "polished" {
                entries.push(Entry::separator());
                entries.push(Entry::heading("3-D"));
            }
            entries.push(Entry::new(key, label).checked(style == key || (style.is_empty() && key == "flat")));
        }
        if let Some(style) = Menu::new(Word::plain("Diagram Styles")).values().opened_by(&opener.response, Trigger::Click).pick(ui, &entries).picked {
            let _ = app.run("smartArt.style", json!({"id": gid, "style": style}));
        }
    });
    arrange_group(app, row);
}
