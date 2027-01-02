use craft::behavior::ColumnWidth;
use craft::theme::{Rgba, Srgba};
use craft::ui::choice::Swatch;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::DialogHost;
use craft::ui::display::Text;
use craft::ui::layout::GridFit;
use craft::ui::layout_components::{Grid, Row};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::Label;
use craft::ui::text::TextField;
use deckcraft_color::SchemeSlot;
use serde_json::{Value, json};

use crate::SlideApp;

const COLUMNS: [ColumnWidth; 2] = [ColumnWidth::Content, ColumnWidth::Content];
const SLOT_ROWS: [[SchemeSlot; 2]; 6] = [
    [SchemeSlot::Dk1, SchemeSlot::Accent1],
    [SchemeSlot::Lt1, SchemeSlot::Accent2],
    [SchemeSlot::Dk2, SchemeSlot::Accent3],
    [SchemeSlot::Lt2, SchemeSlot::Accent4],
    [SchemeSlot::Hlink, SchemeSlot::Accent5],
    [SchemeSlot::FolHlink, SchemeSlot::Accent6],
];

fn hex(rgb: deckcraft_color::Rgba) -> String {
    format!("#{}", rgb.hex())
}

/// Opens the presentation's twelve theme colours as a held form.
pub(crate) fn open(app: &SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let active = app.session.active().and_then(|state| state.design_master()).map(|master| &master.theme.colors);
    let mut fields = DialogFields::new();
    fields.set("schemeName", params.get("name").and_then(Value::as_str).unwrap_or("Custom"));
    for slot in SchemeSlot::THEME {
        let fallback = active.map_or(deckcraft_color::Rgba::BLACK, |scheme| scheme.get(slot));
        let rgb = params
            .get("colors")
            .and_then(|colors| colors.get(slot.xml_name()))
            .and_then(Value::as_str)
            .and_then(deckcraft_color::Rgba::from_hex)
            .unwrap_or(fallback);
        fields.set(slot.xml_name(), hex(rgb));
    }
    HostedParamDialog::new(ctx, "themeColors", fields, |fields| {
        let colors = Param::custom("colors", "Colors", |ui, fields, context| {
            Grid::new(&COLUMNS)
                .fit(GridFit::Fixed)
                .show(ui, |ui, _| {
                    for pair in SLOT_ROWS {
                        for slot in pair {
                            Row::new().id_salt(slot.xml_name()).show(ui, |ui, _| {
                                let label = slot.label();
                                let rgb = deckcraft_color::Rgba::from_hex(fields.text(slot.xml_name()).unwrap_or("000000"))
                                    .unwrap_or(deckcraft_color::Rgba::BLACK);
                                let mut rgba = Rgba([rgb.r, rgb.g, rgb.b, 255]);
                                let shown = tl!(label);
                                Text::new(shown).show(ui);
                                Swatch::new(shown, Srgba::from(rgba)).show(ui);
                                let edit = TextField::hex(crate::i18n::fmt(tl!("{name} hex"), &[("name", shown)]), Bind::bound(&mut rgba)).show(ui);
                                context.unparsed(edit.unparsed);
                                if edit.value().is_some() {
                                    let [r, g, b, _] = rgba.0;
                                    fields.set(slot.xml_name(), hex(deckcraft_color::Rgba::rgb(r, g, b)));
                                }
                            });
                        }
                    }
                })
                .output
        })
        .companions(SchemeSlot::THEME.map(|slot| slot.xml_name()))
        .full_width();
        ParamDialog::new(
            "themeColors",
            tl!("Create New Theme Colors"),
            vec![colors, Param::new("schemeName", tl!("Name"), ParamKind::text("Custom"))],
        )
        .values(Bind::bound(fields))
        .layout(ParamLayout::Document)
        .caption_column(true)
        .ok_label(Label::from(tl!("Save")))
        .footer_note(tl!("Applies to this presentation's theme colours."))
    })
    .held_ok()
}

/// Applies a named colour scheme in one engine command.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let name = result.fields.text("schemeName").unwrap_or_default().trim();
    if name.is_empty() {
        return Err("Enter a scheme name.".into());
    }
    let mut colors = serde_json::Map::new();
    for slot in SchemeSlot::THEME {
        let raw = result.fields.text(slot.xml_name()).unwrap_or_default();
        let rgb = deckcraft_color::Rgba::from_hex(raw).ok_or_else(|| "Not a hex color".to_string())?;
        colors.insert(slot.xml_name().into(), json!(hex(rgb)));
    }
    app.run("design.colors", json!({"name": name, "colors": colors})).map(|_| ())
}
