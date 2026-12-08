// PLAN: shell-w11 must enable craft's text-find feature in crates/ui-egui/Cargo.toml; both find imports below require it, and the reported inference errors follow from their absence.
use crate::SlideApp;
use craft::text::find::FindOptions;
use craft::text::ui::find::{FindReplaceDialog, FindRequest, FindTab};
use craft::ui::dialog::{DialogHost, DialogId, StackDialog as _};
use egui::Context;
use serde_json::{Value, json};

/// The next result to visit and the match available for replacement.
#[derive(Default)]
pub(crate) struct FindProgress {
    /// The next result's index before wrapping through the current matches.
    pub(crate) next: usize,
    /// The engine match that the dialog last revealed.
    pub(crate) current: Option<Value>,
}

/// Opens Find or Replace, keeping an already open dialog's query and options.
pub(crate) fn open(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, params: &Value) -> Result<Option<DialogId>, String> {
    let tab = if params.get("replace").and_then(Value::as_bool).unwrap_or(false) { FindTab::Replace } else { FindTab::Find };
    app.dialogs.find = FindProgress::default();
    let id = if let Some(dialog) = host.get_mut::<FindReplaceDialog>() {
        dialog.show_tab(tab, None);
        dialog.id()
    } else {
        host.open(FindReplaceDialog::new("", tab).word(false))
    };
    Ok(Some(id))
}

/// Applies the dialog's pending search or replacement once and reports its result.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    let _ = host.take::<FindReplaceDialog>();
    // FindReplaceDialog::show files input requests; taking clears them before another pass.
    let Some(request) = host.get_mut::<FindReplaceDialog>().and_then(FindReplaceDialog::take_request) else { return };
    let message = match request {
        FindRequest::FindNext { query, options, .. } => find_next(app, &query, options),
        FindRequest::Replace { query, with, options, find_next: true, .. } => {
            if let Some(at) = app.dialogs.find.current.clone() {
                let mut params = query_params(&query, options);
                params["with"] = json!(with);
                params["at"] = at;
                if app.session.execute("text.replace", &params).is_ok() {
                    app.dialogs.find.next = app.dialogs.find.next.saturating_sub(1);
                }
            }
            find_next(app, &query, options)
        }
        FindRequest::ReplaceAll { query, with, options, .. } => {
            let mut params = query_params(&query, options);
            params["with"] = json!(with);
            let message = match app.session.execute("text.replace", &params) {
                Ok(value) => crate::i18n::tn(
                    value.get("replaced").and_then(Value::as_u64).unwrap_or(0),
                    "Replaced {n} occurrence.",
                    "Replaced {n} occurrences.",
                ),
                Err(_) => not_found(&query),
            };
            app.dialogs.find.current = None;
            message
        }
        _ => return,
    };
    if let Some(dialog) = host.get_mut::<FindReplaceDialog>() {
        dialog.set_message(message);
    }
}

fn query_params(query: &str, options: FindOptions) -> Value {
    json!({"text": query, "matchCase": options.match_case, "wholeWords": options.whole_word})
}

fn not_found(query: &str) -> String {
    crate::i18n::fmt(tl!("DeckCraft can't find “{text}”."), &[("text", query)])
}

fn find_next(app: &mut SlideApp, query: &str, options: FindOptions) -> String {
    let matches =
        app.session.execute("text.find", &query_params(query, options)).ok().and_then(|value| value.as_array().cloned()).unwrap_or_default();
    if matches.is_empty() {
        app.dialogs.find.current = None;
        return not_found(query);
    }
    let n = app.dialogs.find.next % matches.len();
    let found = &matches[n];
    let _ = app.run("slide.go", json!({"index": found.get("slide").cloned().unwrap_or_default()}));
    if let Some(shape) = found.get("shape").filter(|shape| !shape.is_null()) {
        let _ = app.run("edit.select", json!({"ids": [shape]}));
    }
    app.dialogs.find.current = Some(found.clone());
    app.dialogs.find.next = n + 1;
    let template = if found.get("shape").is_some_and(Value::is_null) {
        tl!("Match {n} of {total} on slide {slide} (notes).")
    } else {
        tl!("Match {n} of {total} on slide {slide}.")
    };
    let slide = (found.get("slide").and_then(Value::as_u64).unwrap_or(0) + 1).to_string();
    crate::i18n::fmt(template, &[("n", &(n + 1).to_string()), ("total", &matches.len().to_string()), ("slide", &slide)])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use deckcraft_engine::Session;

    /// Find's messages carry the searched text or the match position: they are looked up first (#2014).
    #[test]
    fn find_reports_in_the_interface_language() {
        let de = crate::i18n::fixture_lang(
            "de",
            "@id\tlanguage.name\tDeutsch\n\tDeckCraft can't find “{text}”.\tDeckCraft findet „{text}“ nicht.\n\tMatch {n} of {total} on slide {slide}.\tTreffer {n} von {total} auf Folie {slide}.\n@plural\tReplaced {n} occurrence.|Replaced {n} occurrences.\t{n} Vorkommen ersetzt.|{n} Vorkommen ersetzt.\n",
        );
        let mut session = Session::with_new();
        session.execute("insert.textBox", &json!({"rect": [40, 40, 400, 80], "text": "Hello there"})).unwrap();
        session.execute("text.exit", &json!({})).unwrap();
        let h = crate::test_harness::harness(session, crate::Services::default());
        let mut app = h.into_state();
        crate::i18n::set_current(de);
        assert_eq!(find_next(&mut app, "zzz", FindOptions::default()), "DeckCraft findet „zzz“ nicht.");
        assert_eq!(find_next(&mut app, "there", FindOptions::default()), "Treffer 1 von 1 auf Folie 1.");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(find_next(&mut app, "zzz", FindOptions::default()), "DeckCraft can't find “zzz”.");
    }
}
