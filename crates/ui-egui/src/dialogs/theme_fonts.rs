use std::sync::Arc;

use craft::font_manager::picker::{FontPicker, HostFontGroup, HostFontRow};
use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::DialogHost;
use craft::ui::display::Text;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::style::TypeRole;
use serde_json::{Value, json};

use crate::SlideApp;

fn font_row(key: &'static str, label: &'static str, rows: Arc<Vec<HostFontRow>>) -> Param {
    Param::custom(key, label, move |ui, fields, custom| {
        let mut family = fields.text(key).unwrap_or_default().to_owned();
        let groups = [HostFontGroup::new(None, rows.as_slice())];
        let output = FontPicker::new(label, Bind::bound(&mut family), crate::ribbon::fonts::catalog()).host(&groups).show(ui);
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
            "Create New Theme Fonts",
            vec![
                font_row("major", "Heading font", Arc::clone(&rows)),
                font_row("minor", "Body font", Arc::clone(&rows)),
                Param::new("schemeName", "Name", ParamKind::text("Custom")),
            ],
        )
        .layout(ParamLayout::Document)
        .caption_column(true)
        .ok_label("Save".into())
        .footer_note("Heading and body fonts for this presentation.")
        .below(|ui, fields| {
            Text::new(format!("Heading sample  {}", fields.text("major").unwrap_or_default())).role(TypeRole::Heading).show(ui);
            Text::new(format!("Body sample  {}", fields.text("minor").unwrap_or_default())).role(TypeRole::Body).show(ui);
        })
        .values(Bind::bound(fields))
    })
}

<<<<<<< HEAD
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
=======
/// Draw an accessible font combo box and update the selected family; the caller supplies the
/// visible label.
fn font_combo(ui: &mut Ui, label: &str, choices: &[String], selected: &mut String) {
    let resp = egui::ComboBox::from_id_salt(label).selected_text(selected.as_str()).width(240.0).show_ui(ui, |ui| {
        for face in choices {
            if ui.selectable_label(selected == face, face).clicked() {
                *selected = face.clone();
            }
        }
    });
    let shown = selected.clone();
    let access = label.to_string();
    resp.response.widget_info(move || {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, true, access.clone());
        info.current_text_value = Some(shown.clone());
        info
    });
}

fn theme_font_payload(d: &mut Dialog) -> Result<Value, String> {
    let name = d.get("schemeName", "").trim().to_string();
    if name.is_empty() {
        return Err("Enter a scheme name.".into());
    }
    let major = d.get("major", "").trim().to_string();
    if major.is_empty() {
        return Err("Choose a heading font.".into());
    }
    let minor = d.get("minor", "").trim().to_string();
    if minor.is_empty() {
        return Err("Choose a body font.".into());
    }
    Ok(json!({"name": name, "major": major, "minor": minor}))
}

/// Create New Theme Fonts. Returns true when the dialog should close.
pub(super) fn theme_fonts_dialog(app: &mut SlideApp, ui: &mut Ui, d: &mut Dialog) -> bool {
    seed_theme_fonts(d);
    let major = d.get("major", "Inter");
    let minor = d.get("minor", "Inter");
    let headings = theme_font_choices(app, &major);
    let bodies = theme_font_choices(app, &minor);
    let mut major = major;
    let mut minor = minor;
    ui.horizontal(|ui| {
        ui.add_sized(vec2(110.0, 18.0), egui::Label::new("Heading:"));
        font_combo(ui, "Heading font", &headings, &mut major);
    });
    ui.horizontal(|ui| {
        ui.add_sized(vec2(110.0, 18.0), egui::Label::new("Body:"));
        font_combo(ui, "Body font", &bodies, &mut minor);
    });
    d.fields.insert("major".into(), major.clone());
    d.fields.insert("minor".into(), minor.clone());
    ui.add_space(4.0);
    // Theme faces are not egui families; naming an unbound family panics. The lines show the
    // chosen names at heading and body sizes.
    ui.label(egui::RichText::new(format!("Heading sample  {major}")).size(20.0));
    ui.label(egui::RichText::new(format!("Body sample  {minor}")).size(14.0));
    ui.add_space(4.0);
    let mut name = d.get("schemeName", "");
    ui.horizontal(|ui| {
        ui.add_sized(vec2(110.0, 18.0), egui::Label::new("Name:"));
        let resp = ui.add(egui::TextEdit::singleline(&mut name).desired_width(240.0).id_salt("schemeName"));
        let shown = name.clone();
        resp.widget_info(move || {
            let mut info = egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Scheme name");
            info.current_text_value = Some(shown.clone());
            info
        });
    });
    d.fields.insert("schemeName".into(), name);
    ui.label(egui::RichText::new("Heading and body fonts for this presentation.").size(11.0).color(Tokens::get(ui.ctx()).text_dim));
    let (ok, cancel) = buttons(ui, "Save");
    if ok {
        match theme_font_payload(d) {
            Ok(payload) => return app.run("design.fonts", payload).is_ok(),
            Err(msg) => {
                app.set_status(msg);
                return false;
            }
        }
    }
    cancel
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
}
