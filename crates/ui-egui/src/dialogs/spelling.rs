//! Document spelling review and exact-location edits through engine commands.

use std::sync::Arc;

use craft::text::ui::spelling::{CheckSpellingDialog, SpellingAction, SpellingItem, SpellingScope};
use craft::ui::dialog::{DialogHost, DialogId};
use craft::ui::runtime::env::{Label, Word, WordTemplate, Words};
use deckcraft_model::Presentation;
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens a modeless spelling walk and reveals its first occurrence.
pub(crate) fn open(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, _params: &Value) -> Result<Option<DialogId>, String> {
    let (items, locations) = items(app, &[]);
    let info = app.run("review.dictionary", json!({}))?;
    let dialog = CheckSpellingDialog::new(items).scope(SpellingScope::Document).note(dictionary_line(&info, &app.host.words())).modeless();
    let checked = checked(app, &[]);
    app.dialogs.spelling = Some(SpellingRun { locations: Arc::new(locations), checked });
    reveal(app, dialog.current());
    Ok(Some(host.open(dialog)))
}

/// Applies spelling actions and settles completed checks, reporting whether an action was consumed.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) -> bool {
    if host.take::<CheckSpellingDialog>().is_some() {
        app.dialogs.spelling = None;
    }
    let Some(dialog) = host.get_mut::<CheckSpellingDialog>() else { return false };
    let Some(action) = dialog.take_action() else { return false };
    apply_action(app, action);
    true
}

/// Refreshes the modeless check and reveals the current item after an action consumed in this pass.
pub(crate) fn refresh(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, acted: bool) {
    let Some(dialog) = host.get_mut::<CheckSpellingDialog>() else { return };
    let ignored = dialog.ignored().to_vec();
    // This runs every frame and the check reads the whole deck, so it runs again only after an
    // action or when what it depends on changed; a change of selection (Go to) does not count.
    let now = checked(app, &ignored);
    if !acted && app.dialogs.spelling.as_ref().is_some_and(|run| run.checked == now) {
        return;
    }
    let (items, locations) = items(app, &ignored);
    app.dialogs.spelling = Some(SpellingRun { locations: Arc::new(locations), checked: now });
    if dialog.items() != items.as_slice() {
        dialog.set_items(items);
    }
    if acted {
        reveal(app, dialog.current());
    }
}

/// Engine locations parallel to the dialog's items, indexed by `SpellingItem::object`.
#[derive(Default)]
pub(crate) struct SpellingRun {
    /// The engine's paragraph, character offset, slide and optional shape/cell for each item.
    pub(crate) locations: Arc<Vec<Value>>,
    /// What those findings were computed from.
    pub(crate) checked: Option<Checked>,
}

/// What a check reads. It holds the document itself, so an edit (which always makes a new one) is
/// told from a change of selection, and a freed document's address can never be mistaken for a new
/// one.
pub(crate) struct Checked {
    uid: u64,
    doc: Arc<Presentation>,
    ignored: Vec<String>,
    user: u64,
}

impl PartialEq for Checked {
    fn eq(&self, other: &Self) -> bool {
        self.uid == other.uid && Arc::ptr_eq(&self.doc, &other.doc) && self.ignored == other.ignored && self.user == other.user
    }
}

fn checked(app: &SlideApp, ignored: &[String]) -> Option<Checked> {
    let st = app.session.active()?;
    Some(Checked { uid: st.uid, doc: st.doc.clone(), ignored: ignored.to_vec(), user: deckcraft_engine::spell::user_generation() })
}

fn items(app: &mut SlideApp, ignored: &[String]) -> (Vec<SpellingItem>, Vec<Value>) {
    let locations = app.run("review.spelling", json!({"ignore": ignored})).unwrap_or_default().as_array().cloned().unwrap_or_default();
    let items = locations
        .iter()
        .enumerate()
        .map(|(at, location)| {
            // Keep the engine order: object remains the location index even after Ignore skips it.
            let suggestions =
                location["suggestions"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
            let item = SpellingItem::new(
                at as u64,
                index(location, "start")..index(location, "end"),
                location["word"].as_str().unwrap_or_default(),
                suggestions,
            );
            if location["repeated"].as_bool().unwrap_or(false) && !location["notes"].as_bool().unwrap_or(false) {
                item.repeated(index(location, "deleteFrom")..index(location, "end"))
            } else {
                item
            }
        })
        .collect();
    (items, locations)
}

fn apply_action(app: &mut SlideApp, action: SpellingAction) {
    match action {
        SpellingAction::Change { item, to, .. } => {
            if let Some(location) = location(app, &item) {
                if location["notes"].as_bool().unwrap_or(false) {
                    change_in_notes(app, &location, &to);
                } else {
                    change_at(app, &location, &item.word, &to, item.range.start);
                }
            }
        }
        SpellingAction::ChangeAll { item, to, .. } => {
            let _ = app.run("review.spellingChange", json!({"word": item.word, "to": to, "all": true}));
        }
        SpellingAction::Delete { item, .. } => {
            if let Some(location) = location(app, &item)
                && let Some(range) = item.delete
                && let Some(paragraph) = paragraph(app, &location)
            {
                let gap: String = paragraph.chars().skip(range.start).take(range.end.saturating_sub(range.start)).collect();
                change_at(app, &location, &gap, "", range.start);
            }
        }
        SpellingAction::Add(word) => {
            let _ = app.run("review.addToDictionary", json!({"word": word}));
        }
        SpellingAction::Ignore(_) | SpellingAction::Relist => {}
        _ => {}
    }
}

fn location(app: &SlideApp, item: &SpellingItem) -> Option<Value> {
    app.dialogs.spelling.as_ref()?.locations.get(usize::try_from(item.object).ok()?).cloned()
}

fn index(location: &Value, key: &str) -> usize {
    location[key].as_u64().and_then(|v| usize::try_from(v).ok()).unwrap_or_default()
}

fn paragraph(app: &SlideApp, location: &Value) -> Option<String> {
    let st = app.session.active()?;
    let slide = st.doc.slides.get(index(location, "slide"))?;
    let shape = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(u32::try_from(location["shape"].as_u64()?).ok()?))?;
    let body = match (location.get("row"), location.get("col"), &shape.kind) {
        (Some(_), Some(_), deckcraft_model::ShapeKind::Table(table)) => &table.cell(index(location, "row"), index(location, "col"))?.text,
        _ => shape.text.as_ref()?,
    };
    Some(body.paragraphs.get(index(location, "para"))?.text())
}

fn change_at(app: &mut SlideApp, location: &Value, word: &str, to: &str, start: usize) {
    let mut params = json!({"shape": location["shape"], "para": location["para"], "start": start, "word": word, "to": to});
    if let (Some(row), Some(col)) = (location.get("row"), location.get("col")) {
        params["row"] = row.clone();
        params["col"] = col.clone();
    }
    let _ = app.run("review.spellingChange", params);
}

fn change_in_notes(app: &mut SlideApp, location: &Value, to: &str) {
    let slide = index(location, "slide");
    let notes = app.session.active().and_then(|st| st.doc.slides.get(slide)).map(|s| s.notes_text()).unwrap_or_default();
    let word = location["word"].as_str().unwrap_or_default();
    let start = index(location, "start");
    let end = start.saturating_add(word.chars().count());
    let lines: Vec<String> = notes
        .split('\n')
        .enumerate()
        .map(|(at, line)| {
            let mut chars: Vec<char> = line.chars().collect();
            if at == index(location, "para") && chars.get(start..end).is_some_and(|c| c.iter().collect::<String>() == word) {
                chars.splice(start..end, to.chars());
                chars.into_iter().collect()
            } else {
                line.to_owned()
            }
        })
        .collect();
    let _ = app.run("slide.notes", json!({"text": lines.join("\n"), "index": slide}));
}

fn reveal(app: &mut SlideApp, item: Option<&SpellingItem>) {
    if let Some(location) = item.and_then(|item| location(app, item)) {
        let _ = app.run("slide.go", json!({"index": location["slide"]}));
        if let Some(shape) = location.get("shape") {
            let _ = app.run("edit.select", json!({"ids": [shape]}));
        }
    }
}

fn dictionary_line(info: &Value, words: &Words) -> Label {
    if info["available"].as_bool().unwrap_or(false) {
        let dictionary =
            info["found"].as_str().map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f)).unwrap_or_else(|| info["lang"].as_str().unwrap_or_default());
        WordTemplate::new(words.get(Word::plain("Dictionary: {dictionary}"))).fill(&[("dictionary", dictionary)]).into()
    } else {
        let lang = info["lang"].as_str().filter(|s| !s.is_empty()).unwrap_or("en-US");
        Label::from(crate::i18n::fmt(tl!("No dictionary installed for {lang}. Only common misspellings are checked."), &[("lang", lang)]))
    }
}
