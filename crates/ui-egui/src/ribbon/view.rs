use super::{Icon, SlideApp};
use crate::state;
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu, ToggleButton};
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, BodyCx, Entry, Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::display::{Divider, Text};
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::{Env, Word};
use egui::Ui;
use serde_json::json;

/// The unsaved choices in the Insert Zoom popup.
#[derive(Default)]
pub(crate) struct ZoomPick {
    kind: u8,
    picked: Vec<usize>,
}

/// Opens the presentation view and display groups.
pub(crate) fn view(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("views", Word::plain("Presentation Views"), Icon::ViewNormal.id().into()), |ui| {
        for (icon, id) in [
            (Icon::ViewNormal, "view.normal"),
            (Icon::ViewOutline, "view.outline"),
            (Icon::ViewSorter, "view.sorter"),
            (Icon::ViewNotesPage, "view.notesPage"),
        ] {
            ToggleButton::command(id).icon(icon.id()).arrangement(Arrangement::Stacked).show(ui);
        }
        Button::command("view.reading").icon(Icon::ViewReading.id()).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("masters", Word::plain("Master Views"), Icon::SlideMaster.id().into()), |ui| {
        for (icon, id) in
            [(Icon::SlideMaster, "view.slideMaster"), (Icon::HandoutMaster, "view.handoutMaster"), (Icon::NotesMaster, "view.notesMaster")]
        {
            ToggleButton::command(CommandRef::with_params(id, json!({"toggle": true}))).icon(icon.id()).arrangement(Arrangement::Stacked).show(ui);
        }
    });
    row.group(RibbonGroup::new("show", Word::plain("Show"), Icon::Gridlines.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            Checkbox::new(Bind::given(app.ui.ruler)).command("view.ruler").label(Word::plain("Ruler")).show(ui);
            Checkbox::new(Bind::given(app.ui.gridlines)).command("view.gridlines").label(Word::plain("Gridlines")).show(ui);
            Checkbox::new(Bind::given(app.ui.guides)).command("view.guides").label(Word::plain("Guides")).show(ui);
        });
        Button::command("view.gridOptions").label(Word::plain("Grid Options")).icon(Icon::Gridlines.id()).arrangement(Arrangement::Stacked).show(ui);
        ToggleButton::command("view.notes").icon(Icon::Notes.id()).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("zoom", Word::plain("Zoom"), Icon::ZoomGlass.id().into()), |ui| {
        let mut entries: Vec<Entry<Option<u16>>> =
            [400, 200, 150, 100, 75, 66, 50, 33].into_iter().map(|pct| Entry::new(Some(pct), format!("{pct}%"))).collect();
        entries.push(Entry::new(None, Word::plain("Fit")));
        let picked = SplitButton::command("view.zoomDialog", SplitMenu::Entries(&entries))
            .label(Word::plain("Zoom"))
            .arrow_label(Word::plain("Zoom options"))
            .icon(Icon::ZoomGlass.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
        if let Some(percent) = picked.chosen {
            match percent {
                Some(percent) => {
                    let _ = app.run("view.zoom", json!({"percent": percent}));
                }
                None => {
                    let _ = app.run("view.fit", json!({}));
                }
            }
        }
        Button::command("view.fit").label(Word::plain("Fit to Window")).icon(Icon::FitToWindow.id()).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("window", Word::plain("Window"), Icon::NewWindow.id().into()), |ui| {
        let tip = Env::of(ui).view().resolve(&Word::plain("Open another window on this presentation").into());
        ToggleButton::command("view.newWindow")
            .icon(Icon::NewWindow.id())
            .arrangement(Arrangement::Stacked)
            .enabled(app.session.active().is_some())
            .tooltip(TooltipSpec::new(tip))
            .show(ui);
    });
    row.group(RibbonGroup::new("appearance", Word::plain("Appearance"), Icon::Palette.id().into()), |ui| {
        ToggleButton::command("view.grayscale").icon(Icon::Grayscale.id()).arrangement(Arrangement::Stacked).show(ui);
        let dark = app.ui.brightness == state::Brightness::Dark;
        ToggleButton::new(Word::plain("Dark Mode"), Bind::given(dark)).command("view.dark").icon(Icon::Palette.id()).arrangement(Arrangement::Stacked).show(ui);
        if app.services.load_system_fonts.is_some() {
            Button::command("font.loadSystem").label(Word::plain("Load System Installed Fonts")).icon(Icon::Fonts.id()).arrangement(Arrangement::Stacked).show(ui);
        }
    });
}

/// Chooses slide or section destinations for an inserted zoom.
pub(super) fn zoom_menu(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let Some(doc) = app.session.active().map(|d| d.doc.clone()) else { return };
    let entries = [Entry::new(0u8, "Slide Zoom"), Entry::new(1, "Section Zoom"), Entry::new(2, "Summary Zoom")];
    let previous = app.insert_zoom.kind;
    Segmented::new("Zoom kind", Bind::bound(&mut app.insert_zoom.kind), &entries).show(ui);
    if previous != app.insert_zoom.kind {
        app.insert_zoom.picked.clear();
    }
    Divider::horizontal().show(ui);
    let items: Vec<String> = if app.insert_zoom.kind == 1 {
        doc.sections.iter().map(|s| s.name.clone()).collect()
    } else {
        doc.slides.iter().enumerate().map(|(i, s)| format!("{}. {}", i + 1, s.title().lines().next().unwrap_or("").trim())).collect()
    };
    if items.is_empty() {
        Text::new(if app.insert_zoom.kind == 1 { "The presentation has no sections. Add one with Home › Section." } else { "No slides." }).show(ui);
    }
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        Stack::new().show(ui, |ui, _| {
            for (i, label) in items.iter().enumerate() {
                let was = app.insert_zoom.picked.contains(&i);
                let mut on = was;
                Checkbox::new(Bind::bound(&mut on)).label(label.clone()).show(ui);
                if on != was {
                    if on {
                        app.insert_zoom.picked.push(i);
                    } else {
                        app.insert_zoom.picked.retain(|picked| *picked != i);
                    }
                }
            }
        });
    });
    Divider::horizontal().show(ui);

    if Button::new("Insert").enabled(!app.insert_zoom.picked.is_empty()).show(ui).clicked() {
        let mut picked = app.insert_zoom.picked.clone();
        picked.sort_unstable();
        let params = match app.insert_zoom.kind {
            1 => json!({"kind": "section", "sections": picked}),
            2 => json!({"kind": "summary", "slides": picked}),
            _ => json!({"kind": "slide", "slides": picked}),
        };
        let _ = app.run("insert.zoom", params);
        app.insert_zoom = ZoomPick::default();
        cx.request_close();
    }
}
