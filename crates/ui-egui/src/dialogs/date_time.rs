use craft::behavior::{Selection, keyed};
use craft::ui::contract::{Bind, SelectMode, ShowCollection as _};
use craft::ui::dialog::DialogHost;
use craft::ui::list::{List, ListRow};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use deckcraft_text::datetime::DATE_KINDS;
use egui::Context;
use serde_json::{Value, json};

use super::SlideApp;

const DATE_LANGS: &[(&str, &str)] = &[
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("fr-FR", "French (France)"),
    ("ja-JP", "Japanese"),
    ("sv-SE", "Swedish"),
];

/// Samples `field_text` can compute for `lang`. Named months and AM/PM exist for English only;
/// other languages keep the numeric date and the 24-hour times.
pub(super) fn date_rows(lang: &str) -> Vec<(&'static str, String)> {
    let now = deckcraft_text::datetime::DateTime::now_local();
    let mut rows = Vec::new();
    for kind in DATE_KINDS {
        if let Some(now) = now
            && let Some(sample) = deckcraft_text::datetime::field_text(kind, Some(lang), now)
        {
            rows.push((kind, sample));
        }
    }
    if rows.is_empty() {
        rows.push(("datetime1", "datetime1".into()));
    }
    rows
}

<<<<<<< HEAD
/// Opens date format, language and automatic updating settings.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    HostedParamDialog::new(ctx, "dateTime", DialogFields::new(), |fields| {
        let params = vec![
            Param::custom("format", "Available formats", |ui, fields, _| {
                let language = fields.text("language").unwrap_or("en-US");
                let rows = date_rows(language);
                if !rows.iter().any(|(kind, _)| Some(*kind) == fields.text("format"))
                    && let Some((kind, _)) = rows.first()
                {
                    fields.set("format", *kind);
=======
/// Render language and format controls; OK applies `insert.dateTime`, and the return value says
/// whether the dialog should close.
pub(super) fn date_time_dialog(app: &mut SlideApp, ui: &mut Ui, d: &mut Dialog) -> bool {
    ui.set_min_width(440.0);
    ui.label("Available formats:");
    let lang = d.get("language", "en-US");
    let rows = date_rows(&lang);
    if !rows.iter().any(|(k, _)| *k == d.get("format", "datetime1"))
        && let Some((k, _)) = rows.first()
    {
        d.fields.insert("format".into(), (*k).to_string());
    }
    let format = d.get("format", "datetime1");
    egui::ScrollArea::vertical().max_height(280.0).min_scrolled_height(220.0).auto_shrink([false, false]).show(ui, |ui| {
        for (kind, sample) in &rows {
            if ui.selectable_label(format == *kind, sample).clicked() {
                d.fields.insert("format".into(), (*kind).to_string());
            }
        }
    });
    let lang_label = DATE_LANGS.iter().find(|(k, _)| *k == lang).map(|(_, l)| *l).unwrap_or("English (United States)");
    ui.horizontal(|ui| {
        ui.label("Language:");
        let opened = egui::ComboBox::from_id_salt("date-lang").selected_text(lang_label).width(240.0).show_ui(ui, |ui| {
            for (k, l) in DATE_LANGS {
                if ui.selectable_label(lang == *k, *l).clicked() {
                    d.fields.insert("language".into(), (*k).to_string());
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                }
                let current = fields.text("format").map(str::to_owned);
                let mut selection = current.clone().map_or_else(Selection::default, Selection::single);
                let source = keyed(&rows, |row| row.0.to_owned()).with_text(|row| std::borrow::Cow::Borrowed(row.1.as_str()));
                let out = List::new("Available formats").select(SelectMode::Single).max_rows(10).selection(Bind::bound(&mut selection)).show_items(
                    ui,
                    &source,
                    &mut |kind, _| ListRow::new(rows.iter().find(|row| row.0 == kind.as_str()).map_or_else(|| kind.clone(), |row| row.1.clone())),
                );
                if selection.items.first() != current.as_ref() {
                    if let Some(kind) = selection.items.first() {
                        fields.set("format", kind.clone());
                    } else {
                        fields.remove("format");
                    }
                }
                out.response
            })
            .opens_with("datetime1")
            .full_width(),
            Param::new(
                "language",
                "Language",
                ParamKind::choice(DATE_LANGS.iter().map(|(tag, name)| ((*tag).into(), (*name).into())).collect(), Some("en-US".into())),
            ),
            // PLAN: plan error: no secondary-text note row in ParamKind
            Param::read_only_text(
                "language_note",
                "",
                "Month names and AM/PM are listed for English. Other languages list the numeric date and 24-hour time.",
            )
            .full_width(),
            Param::new("update", "Update automatically", ParamKind::bool(true)),
        ];
        ParamDialog::new("dateTime", "Date and Time", params).layout(ParamLayout::Document).caption_column(true).values(Bind::bound(fields))
    })
}

/// Inserts the accepted date format, falling back when the language cannot draw it.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let language = fields.text("language").unwrap_or("en-US");
    let mut format = fields.text("format").unwrap_or("datetime1");
    let probe = deckcraft_text::datetime::DateTime::new(2026, 10, 9, 20, 5, 7);
    if deckcraft_text::datetime::field_text(format, Some(language), probe).is_none() {
        format = "datetime1";
    }
    app.run("insert.dateTime", json!({"format": format, "update": fields.bool("update").unwrap_or(true), "language": language})).map(|_| ())
}
