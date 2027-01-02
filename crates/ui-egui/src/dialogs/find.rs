// PLAN: shell-w11 must enable craft's text-find feature in crates/ui-egui/Cargo.toml; both find imports below require it, and the reported inference errors follow from their absence.
use crate::SlideApp;
use craft::text::find::FindOptions;
use craft::text::ui::find::{FindReplaceDialog, FindRequest, FindTab};
use craft::ui::dialog::{DialogHost, DialogId, StackDialog as _};
use deckcraft_engine::{Session, Target, TextSel};
use deckcraft_model::ShapeId;
use egui::Context;
use serde_json::{Value, json};

/// The next result to visit and the match available for replacement.
#[derive(Default)]
pub(crate) struct FindProgress {
    /// The next result's index before wrapping through the current matches.
    pub(crate) next: usize,
    /// The engine match that the dialog last revealed.
    pub(crate) current: Option<Value>,
    /// A canvas decoration, independent of the replacement cursor and edit selection.
    highlight: Option<Highlight>,
}

struct Highlight {
    target: TextSel,
    slide: usize,
    generation: u64,
    revision: u64,
    query: String,
    options: FindOptions,
}

impl Highlight {
    fn new(session: &Session, found: &Value, query: &str, options: FindOptions) -> Option<Self> {
        let number = |key: &str| usize::try_from(found[key].as_u64()?).ok();
        let slide = number("slide")?;
        let state = session.active()?;
        if state.selection.target != Target::Slides || state.selection.slide != slide {
            return None;
        }
        let para = number("para")?;
        let cell = serde_json::from_value::<Option<(usize, usize)>>(found["cell"].clone()).ok()?;
        let target = TextSel {
            shape: ShapeId(u32::try_from(found["shape"].as_u64()?).ok()?),
            anchor: (para, number("start")?),
            caret: (para, number("end")?),
            cell,
            notes: false,
            line_end: None,
        };
        Some(Self { target, slide, generation: session.active_generation(), revision: state.revision, query: query.into(), options })
    }

    fn same_query(&self, dialog: &FindReplaceDialog) -> bool {
        dialog.json_fields().is_some_and(|fields| {
            fields["find"].as_str() == Some(self.query.as_str())
                && fields["matchCase"].as_bool().unwrap_or(false) == self.options.match_case
                && fields["wholeWord"].as_bool().unwrap_or(false) == self.options.whole_word
        })
    }
}

impl FindProgress {
    pub(crate) fn highlighted_target(&self, session: &Session) -> Option<&TextSel> {
        let highlight = self.highlight.as_ref()?;
        let state = session.active()?;
        (session.active_generation() == highlight.generation
            && state.revision == highlight.revision
            && state.selection.target == Target::Slides
            && state.selection.slide == highlight.slide)
            .then_some(&highlight.target)
    }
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
pub(crate) fn pump(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost) {
    let _ = host.take::<FindReplaceDialog>();
    if let Some(highlight) = &app.dialogs.find.highlight
        && (app.dialogs.find.highlighted_target(&app.session).is_none()
            || !host.get::<FindReplaceDialog>().is_some_and(|dialog| highlight.same_query(dialog)))
    {
        app.dialogs.find.highlight = None;
        ctx.request_repaint();
    }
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
            app.dialogs.find.highlight = None;
            message
        }
        _ => return,
    };
    if let Some(dialog) = host.get_mut::<FindReplaceDialog>() {
        dialog.set_message(message);
    }
    ctx.request_repaint();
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
        app.dialogs.find.highlight = None;
        return not_found(query);
    }
    let n = app.dialogs.find.next % matches.len();
    let found = &matches[n];
    if app.run("slide.go", json!({"index": found.get("slide").cloned().unwrap_or_default()})).is_ok()
        && let Some(doc) = app.session.active()
        && let Some(slide) = doc.current_slide()
    {
        // The pane can only reveal thumbnails in open sections. It folds by position: a slide goes with the last
        // section start at or before it, even when no section lists it.
        let start = doc
            .doc
            .slides
            .iter()
            .take(doc.selection.slide + 1)
            .rev()
            .find(|slide| doc.doc.sections.iter().any(|section| section.slides.first() == Some(&slide.id)));
        if let Some(start) = start {
            app.sorter.collapsed.remove(&(doc.uid, start.id.0));
        }
        app.slide_reveal = Some(slide.id);
    }
    if let Some(shape) = found.get("shape").filter(|shape| !shape.is_null()) {
        let _ = app.run("edit.select", json!({"ids": [shape]}));
    }
    app.dialogs.find.current = Some(found.clone());
    app.dialogs.find.highlight = Highlight::new(&app.session, found, query, options);
    app.dialogs.find.next = n + 1;
    let template = if found.get("shape").is_some_and(Value::is_null) {
        tl!("Match {n} of {total} on slide {slide} (notes).")
    } else {
        tl!("Match {n} of {total} on slide {slide}.")
    };
    let number = |n: usize| crate::i18n::integer(n as u64);
    let slide = crate::i18n::integer(found.get("slide").and_then(Value::as_u64).unwrap_or(0) + 1);
    crate::i18n::fmt(template, &[("n", &number(n + 1)), ("total", &number(matches.len())), ("slide", &slide)])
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
