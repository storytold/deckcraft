use std::sync::{Arc, Mutex, PoisonError};

use super::SlideApp;

/// The selection's proofing language and whether it's marked Do Not Check Spelling: the run at
/// the caret, else the first run of the first selected shape; US English when none says.
pub fn selected_language(app: &SlideApp) -> (String, bool) {
    let Some(st) = app.session.active() else { return ("en-US".into(), false) };
    let run = |sh: &deckcraft_model::Shape, at: Option<(usize, usize)>| -> Option<deckcraft_model::RunProps> {
        let t = sh.text.as_ref()?;
        if let Some((p, c)) = at {
            let para = t.paragraphs.get(p)?;
            let mut n = 0;
            for r in &para.runs {
                n += r.char_len();
                if c <= n {
                    return Some(r.props.clone());
                }
            }
            return para.runs.last().map(|r| r.props.clone());
        }
        t.paragraphs.iter().flat_map(|p| &p.runs).next().map(|r| r.props.clone())
    };
    let props = match &st.selection.text {
        Some(t) if !t.notes && t.cell.is_none() => st.shape(t.shape).and_then(|sh| run(sh, Some(t.caret))),
        _ => st.selection.shapes.first().and_then(|id| st.shape(*id)).and_then(|sh| run(sh, None)),
    };
    let props = props.unwrap_or_default();
    (props.lang.unwrap_or_else(|| "en-US".into()), props.no_proof == Some(true))
}

use craft::behavior::{Selection, keyed};
use craft::ui::contract::{Bind, SelectMode, Show as _, ShowCollection as _};
use craft::ui::dialog::DialogHost;
use craft::ui::display::Text;
use craft::ui::list::{List, ListRow};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use egui::Context;
use serde_json::{Value, json};

/// A language's list entry: the name, marked when a dictionary is installed. The catalog's
/// `{name}  (dictionary)` row words the whole entry.
pub(crate) fn row_label(name: &str, dictionary: bool) -> String {
    if dictionary { crate::i18n::fmt(tl!("{name}  (dictionary)"), &[("name", name)]) } else { name.to_owned() }
}

/// Opens proofing language and scope settings for the current selection.
pub(crate) fn open(app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    let (language, no_proof) = selected_language(app);
    let has_selection = deckcraft_engine::cmd::has_text_or_shapes(&app.session).is_ok();
    let own = (!crate::squiggles::LANGS.iter().any(|(_, tag)| tag.eq_ignore_ascii_case(&language))).then(|| language.clone());
    let rows: Vec<_> = own
        .into_iter()
        .chain(crate::squiggles::LANGS.iter().map(|(_, tag)| (*tag).to_owned()))
        .map(|tag| {
            let name = crate::squiggles::display_lang_name(ctx, &tag);
            let dictionary = deckcraft_engine::spell::dictionary(&tag).is_some();
            (name, tag, dictionary)
        })
        .collect();
    let fields = DialogFields::from_pairs([("lang", language), ("scope", if has_selection { "sel" } else { "all" }.to_owned())]);
    // The list scrolls to the current language when the dialog opens and when the selected language changes, so the
    // wheel can move the list away from it and later frames do not scroll it back. A new opening makes a new record.
    let revealed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    HostedParamDialog::new(ctx, "language", fields, move |fields| {
        let revealed = revealed.clone();
        let mut scope = Param::new(
            "scope",
            tl!("Apply to"),
            ParamKind::radio(
                vec![("sel".into(), tl!("Selected text").into()), ("all".into(), tl!("Whole presentation").into())],
                Some(if has_selection { "sel" } else { "all" }.into()),
            ),
        )
        .options_in_row();
        if !has_selection {
            scope = scope.disabled_option("sel", "Select text or a shape to apply a language to selected text.");
        }
        let rows = rows.clone();
        let params = vec![
            scope,
            Param::custom("lang", "Language", move |ui, fields, _| {
                let heading = Text::new(if fields.text("scope") == Some("all") {
                    tl!("Mark all text in the presentation as:")
                } else {
                    tl!("Mark selected text as:")
                })
                .show(ui);
                let current = fields.text("lang").and_then(|tag| rows.iter().find(|row| row.1.eq_ignore_ascii_case(tag))).map(|row| row.1.clone());
                let mut selection = current.clone().map_or_else(Selection::default, Selection::single);
                let source = keyed(&rows, |row| row.1.clone()).with_text(|row| std::borrow::Cow::Borrowed(row.0.as_str()));
                let mut list = List::new("Language").listbox().select(SelectMode::Single).max_rows(10).selection(Bind::bound(&mut selection));
                // A measuring pass rebuilds this body but its scroll is discarded, so it must not consume the one-shot reveal.
                let reveal = if craft::ui::runtime::measure::active(ui.ctx()) {
                    None
                } else {
                    let mut last = revealed.lock().unwrap_or_else(PoisonError::into_inner);
                    let changed = *last != current;
                    *last = current.clone();
                    current.as_ref().filter(|_| changed)
                };
                if let Some(tag) = reveal {
                    list = list.reveal(tag.clone());
                }
                let out = list.show_items(ui, &source, &mut |tag, cx| {
                    let row = rows.iter().find(|row| &row.1 == tag);
                    let name = row.map_or_else(|| tag.clone(), |row| row.0.clone());
                    ListRow::new(row_label(&name, row.is_some_and(|row| row.2))).state(cx.row.clone()).option().check(current.as_ref() == Some(tag))
                });
                if selection.items.first() != current.as_ref() {
                    if let Some(tag) = selection.items.first() {
                        fields.set("lang", tag.clone());
                    } else {
                        fields.remove("lang");
                    }
                }
                heading.union(out.response)
            })
            .full_width(),
            // PLAN: plan error: no secondary-text note row in ParamKind
            Param::read_only_text("dictionary_note", "", tl!("Spelling is checked for languages marked (dictionary).")).full_width(),
            Param::new("noProof", tl!("Do not check spelling or grammar"), ParamKind::bool(no_proof)),
        ];
        ParamDialog::new("language", tl!("Language"), params).layout(ParamLayout::Document).caption_column(true).values(Bind::bound(fields))
    })
}

/// Applies the accepted proofing language to the chosen scope.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let command = if fields.text("scope") == Some("all") { "format.languageAll" } else { "format.language" };
    app.run(command, json!({"lang": fields.text("lang").unwrap_or("en-US"), "noProof": fields.bool("noProof").unwrap_or(false)})).map(|_| ())
}
