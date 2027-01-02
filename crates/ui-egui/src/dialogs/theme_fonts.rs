use std::sync::Arc;

use craft::font_manager::picker::{FontPicker, HostFontGroup, HostFontRow};
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::dialog::DialogHost;
use craft::ui::display::Text;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::style::TypeRole;
use serde_json::{Value, json};

use crate::SlideApp;

fn font_row(key: &'static str, label: &'static str, rows: Arc<Vec<HostFontRow>>) -> Param {
    Param::custom(key, crate::i18n::t(label), move |ui, fields, custom| {
        // Named as its visible caption; `key` keeps the picker's identity across languages.
        let mut family = fields.text(key).unwrap_or_default().to_owned();
        let groups = [HostFontGroup::new(None, rows.as_slice())];
        let output =
            FontPicker::new(crate::i18n::t(label), Bind::bound(&mut family), crate::ribbon::fonts::catalog()).id_salt(key).host(&groups).show(ui);
        if let Some(picked) = output.host_picked {
            family = picked;
        }
        custom.gesture(&output.edit.events);
        custom.unparsed(output.edit.unparsed);
        if fields.text(key) != Some(family.as_str()) {
            fields.set(key, family);
        }
        output.edit.response
    })
}

/// Opens a theme font scheme with the built-in schemes' faces alongside the shared catalogue.
pub(crate) fn open(_app: &SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let major = params["major"].as_str().unwrap_or("Inter");
    let mut fields = DialogFields::new();
    fields.set("schemeName", params["name"].as_str().unwrap_or("Custom"));
    fields.set("major", major);
    fields.set("minor", params["minor"].as_str().unwrap_or(major));
    let mut seen = std::collections::HashSet::new();
    let rows = Arc::new(
        deckcraft_model::theme::builtin_font_schemes()
            .into_iter()
            .flat_map(|scheme| [scheme.major.latin, scheme.minor.latin])
            .filter(|face| !face.is_empty() && seen.insert(face.clone()))
            .map(|face| HostFontRow::face(face.clone(), face, None))
            .collect::<Vec<_>>(),
    );
    HostedParamDialog::new(ctx, "themeFonts", fields, move |fields| {
        ParamDialog::new(
            "themeFonts",
            tl!("Create New Theme Fonts"),
            vec![
                font_row("major", "Heading font", Arc::clone(&rows)),
                font_row("minor", "Body font", Arc::clone(&rows)),
                Param::new("schemeName", tl!("Name"), ParamKind::text("Custom")),
            ],
        )
        .layout(ParamLayout::Document)
        .caption_column(true)
        .ok_label(tl!("Save").into())
        .footer_note(tl!("Heading and body fonts for this presentation."))
        .below(|ui, fields| {
            let sample = |template: &str, key: &str| crate::i18n::fmt(template, &[("font", fields.text(key).unwrap_or_default())]);
            Text::new(sample(tl!("Heading sample  {font}"), "major")).role(TypeRole::Heading).show(ui);
            Text::new(sample(tl!("Body sample  {font}"), "minor")).role(TypeRole::Body).show(ui);
        })
        .values(Bind::bound(fields))
    })
}

/// Validates the three required names and applies the Latin theme faces in one command.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let required = |key, reason: &str| {
        let value = result.fields.text(key).unwrap_or_default().trim();
        if value.is_empty() { Err(reason.to_owned()) } else { Ok(value) }
    };
    let name = required("schemeName", "Enter a scheme name.")?;
    let major = required("major", "Choose a heading font.")?;
    let minor = required("minor", "Choose a body font.")?;
    app.run("design.fonts", json!({"name": name, "major": major, "minor": minor})).map(|_| ())
}
