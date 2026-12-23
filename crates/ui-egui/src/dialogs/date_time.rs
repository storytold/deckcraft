use craft::behavior::{Selection, keyed};
use craft::ui::contract::{Bind, SelectMode, ShowCollection as _};
use craft::ui::dialog::DialogHost;
use craft::ui::list::{List, ListRow};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::Word;
use deckcraft_text::datetime::DATE_KINDS;
use egui::Context;
use serde_json::{Value, json};

use super::SlideApp;

const DATE_LANGS: &[(&str, &str)] = &[
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("fr-FR", "French (France)"),
    ("de-DE", "German (Germany)"),
    ("de-AT", "German (Austria)"),
    ("de-CH", "German (Switzerland)"),
    ("ja-JP", "Japanese"),
    ("sv-SE", "Swedish"),
];

/// Samples `field_text` can compute for `lang`. Named months exist for English and German only;
/// other languages keep the numeric date and the 24-hour times. A format that reads the same as an
/// earlier one in that language is left out.
pub(super) fn date_rows(lang: &str) -> Vec<(&'static str, String)> {
    let now = deckcraft_text::datetime::DateTime::now_local();
    let mut rows = Vec::new();
    for kind in DATE_KINDS {
        if let Some(now) = now
            && let Some(sample) = deckcraft_text::datetime::field_text(kind, Some(lang), now)
            && !rows.iter().any(|(_, text)| *text == sample)
        {
            rows.push((kind, sample));
        }
    }
    if rows.is_empty() {
        rows.push(("datetime1", "datetime1".into()));
    }
    rows
}

/// Opens date format, language and automatic updating settings.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    HostedParamDialog::new(ctx, "dateTime", DialogFields::new(), |fields| {
        let params = vec![
            // A Word keeps its colon: the list's heading reads "Available formats:", as production's does.
            Param::custom("format", Word::plain(tl!("Available formats:")), |ui, fields, _| {
                let language = fields.text("language").unwrap_or("en-US");
                let rows = date_rows(language);
                if !rows.iter().any(|(kind, _)| Some(*kind) == fields.text("format"))
                    && let Some((kind, _)) = rows.first()
                {
                    fields.set("format", *kind);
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
            .opens_with("datetime1"),
            Param::new(
                "language",
                tl!("Language"),
                ParamKind::choice(DATE_LANGS.iter().map(|(tag, name)| ((*tag).into(), (*name).into())).collect(), Some("en-US".into())),
            ),
            // PLAN: plan error: no secondary-text note row in ParamKind
            Param::read_only_text(
                "language_note",
                "",
                tl!("Month names are listed for English and German. Other languages list the numeric date and 24-hour time."),
            )
            .full_width(),
            Param::new("update", tl!("Update automatically"), ParamKind::bool(true)),
        ];
        ParamDialog::new("dateTime", tl!("Date and Time"), params).layout(ParamLayout::Document).values(Bind::bound(fields))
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
