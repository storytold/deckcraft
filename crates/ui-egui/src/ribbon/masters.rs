use super::{Icon, SlideApp, Target, json};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::display::Divider;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::CommandRef;

/// Preserve, and whether the open master or layout has a title or any footer placeholder.
fn master_checks(app: &SlideApp) -> (bool, bool, bool) {
    let Some(st) = app.session.active() else { return (false, false, false) };
    let preserve = match st.selection.target {
        Target::Master { master } => st.doc.masters.get(master).is_some_and(|m| m.preserve),
        Target::Layout { master, layout } => st.doc.masters.get(master).and_then(|m| m.layouts.get(layout)).is_some_and(|l| l.preserve),
        Target::Slides | Target::Handout | Target::NotesMaster => false,
    };
    let title = st.shapes().iter().any(|sh| sh.ph_type().is_some_and(|k| k.is_title()));
    let footers = st.shapes().iter().any(|sh| sh.ph_type().is_some_and(|k| k.is_footer_kind()));
    (preserve, title, footers)
}

/// Opens the slide master's layout, placeholder and theme groups.
pub(crate) fn slide_master(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let (preserve, title, footers) = master_checks(app);
    row.group(RibbonGroup::new("master.layouts", "Edit Master", Icon::NewSlide.id().into()), |ui| {
        Button::command("master.duplicate").icon(Icon::Copy.id()).label(tl!("Duplicate Slide Master")).arrangement(Arrangement::Stacked).show(ui);
        Button::command("master.insertLayout").icon(Icon::NewSlide.id()).label(tl!("Insert Layout")).arrangement(Arrangement::Stacked).show(ui);
        Button::command("master.deleteLayout").icon(Icon::DeleteSlide.id()).label(tl!("Delete")).arrangement(Arrangement::Stacked).show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "renameLayout"})))
            .icon(Icon::Layout.id())
            .label(tl!("Rename"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("master.options", "Master Layout", Icon::Layout.id().into()), |ui| {
        Stack::new().gap(Gap::Tight).show(ui, |ui, _| {
            for (label, command, key, on) in [
                ("Preserve", "master.preserve", "preserve", preserve),
                ("Title", "master.placeholders", "title", title),
                ("Footers", "master.placeholders", "footers", footers),
            ] {
                if let Some(value) = Checkbox::new(Bind::given(on)).label(tl!(label)).show(ui).value() {
                    let _ = app.run(command, json!({key: *value}));
                }
            }
        });
    });
    row.group(RibbonGroup::new("master.placeholders", tl!("Insert Placeholder"), Icon::Table.id().into()), |ui| {
        let opener = Button::new(tl!("Insert Placeholder"))
            .icon(Icon::Table.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .show(ui);
        Menu::new(tl!("Insert Placeholder")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for (label, kind) in
                [("Content", "content"), ("Text", "text"), ("Picture", "picture"), ("Chart", "chart"), ("Table", "table"), ("Media", "media")]
            {
                if MenuItem::command(CommandRef::with_params("master.insertPlaceholder", json!({"kind": kind}))).label(tl!(label)).show(ui).ran {
                    cx.request_close();
                }
            }
        });
    });
    row.group(RibbonGroup::new("master.themes", tl!("Themes"), Icon::Themes.id().into()), |ui| {
        let opener = Button::new(tl!("Themes"))
            .icon(Icon::Themes.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .show(ui);
        Menu::new(tl!("Themes")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for theme in deckcraft_model::theme::builtin_themes() {
                if MenuItem::command(CommandRef::with_params("design.theme", json!({"name": theme.name}))).label(theme.name).show(ui).ran {
                    cx.request_close();
                }
            }
            Divider::horizontal().show(ui);
            if MenuItem::command("app.browseThemeDialog").label(tl!("Browse for Themes…")).show(ui).ran {
                cx.request_close();
            }
        });
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "background"})))
            .icon(Icon::FormatBackground.id())
            .label(crate::i18n::t_flat("Background Styles"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("master.close", tl!("Close"), Icon::Close.id().into()), |ui| {
        Button::command("view.closeMaster")
            .icon(Icon::Close.id())
            .label(crate::i18n::t_flat("Close Master View"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

/// Opens the notes master's placeholder and background groups.
pub(crate) fn notes_master(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("notes.placeholders", "Placeholders", Icon::Table.id().into()), |ui| {
        use deckcraft_model::PhType;
        let shown = |app: &SlideApp, k: PhType| {
            app.session.active().and_then(|d| d.doc.notes_master.as_ref()).is_some_and(|m| m.shapes.iter().any(|s| s.ph_type() == Some(k)))
        };
        let columns = [
            [("Header", "header", PhType::Header), ("Slide Image", "slideImage", PhType::SlideImage), ("Footer", "footer", PhType::Footer)],
            [("Date", "date", PhType::Date), ("Body", "body", PhType::Body), ("Page Number", "pageNumber", PhType::SlideNum)],
        ]
        .map(|column| column.map(|(label, key, kind)| (label, key, shown(app, kind))));
        for column in columns {
            Stack::new().gap(Gap::Tight).show(ui, |ui, _| {
                for (label, key, on) in column {
                    if let Some(value) = Checkbox::new(Bind::given(on)).label(tl!(label)).show(ui).value() {
                        let _ = app.run("notes.placeholders", json!({key: *value}));
                    }
                }
            });
        }
    });
    row.group(RibbonGroup::new("notes.background", tl!("Background"), Icon::FormatBackground.id().into()), |ui| {
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "background"})))
            .icon(Icon::FormatBackground.id())
            .label(crate::i18n::t_flat("Background Styles"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("notes.close", tl!("Close"), Icon::Close.id().into()), |ui| {
        Button::command("view.closeMaster")
            .icon(Icon::Close.id())
            .label(crate::i18n::t_flat("Close Master View"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

/// Opens the handout master's page layout, placeholder and background groups.
pub(crate) fn handout_master(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("handout.layout", "Page Layout", Icon::Layout.id().into()), |ui| {
        let opener = Button::new(crate::i18n::fmt(&crate::i18n::t_flat("Slides Per Page: {n}"), &[("n", &app.ui.handout_per_page.to_string())]))
            .icon(Icon::Layout.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .show(ui);
        Menu::new("Slides Per Page").opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for n in [1u8, 2, 3, 4, 6, 9] {
                if MenuItem::command(CommandRef::with_params("view.handoutPerPage", json!({"n": n})))
                    .label(crate::i18n::tn(n.into(), "{n} Slide", "{n} Slides"))
                    .show(ui)
                    .ran
                {
                    cx.request_close();
                }
            }
        });
    });
    row.group(RibbonGroup::new("handout.placeholders", "Placeholders", Icon::Table.id().into()), |ui| {
        let shown = |app: &SlideApp, k: deckcraft_model::PhType| {
            app.session.active().and_then(|d| d.doc.handout_master.as_ref()).is_some_and(|m| m.shapes.iter().any(|s| s.ph_type() == Some(k)))
        };
        use deckcraft_model::PhType;
        // Columns of three, as the notes master's, so the four boxes keep the ribbon's three-row body.
        let columns = [
            &[("Header", "header", PhType::Header), ("Date", "date", PhType::Date), ("Footer", "footer", PhType::Footer)][..],
            &[("Page Number", "pageNumber", PhType::SlideNum)][..],
        ]
        .map(|column| column.iter().map(|&(label, key, kind)| (label, key, shown(app, kind))).collect::<Vec<_>>());
        for column in columns {
            Stack::new().gap(Gap::Tight).show(ui, |ui, _| {
                for &(label, key, on) in &column {
                    if let Some(value) = Checkbox::new(Bind::given(on)).label(tl!(label)).show(ui).value() {
                        let _ = app.run("handout.placeholders", json!({key: *value}));
                    }
                }
            });
        }
    });
    row.group(RibbonGroup::new("handout.background", tl!("Background"), Icon::FormatBackground.id().into()), |ui| {
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "background"})))
            .icon(Icon::FormatBackground.id())
            .label(crate::i18n::t_flat("Background Styles"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("handout.close", tl!("Close"), Icon::Close.id().into()), |ui| {
        Button::command("view.closeMaster")
            .icon(Icon::Close.id())
            .label(crate::i18n::t_flat("Close Master View"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}
