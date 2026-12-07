//! Shared preferences snapshot/writer and the AutoCorrect Options dialog.

use craft::behavior::{ColumnKey, ColumnWidth, keyed};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, CollectionEvent, ColumnSpec, Props as _, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::dialog::{DialogHost, DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id};
use craft::ui::layout_components::Row;
use craft::ui::list::{ListRow, RowEvent, TrailingFace, TrailingPart};
use craft::ui::patterns::form_dialogs::{FormButtons, FormDialog};
use craft::ui::table::Table;
use craft::ui::text::TextField;
use deckcraft_engine::Prefs;
use deckcraft_geom::Unit;
use egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::SlideApp;
use crate::state::Brightness;

/// The settings restored together when Options is cancelled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrefDraft {
    pub(crate) dark: bool,
    pub(crate) ui_scale: f64,
    /// The unit shared with the automation preferences writer.
    pub(crate) units: Unit,
    pub(crate) smart_guides: bool,
    pub(crate) snap_to_grid: bool,
    pub(crate) smart_quotes: bool,
    pub(crate) autocorrect: bool,
    pub(crate) author: String,
    pub(crate) ac_two_initials: bool,
    pub(crate) ac_sentence_caps: bool,
    pub(crate) ac_days: bool,
    pub(crate) ac_caps_lock: bool,
    pub(crate) ac_fractions: bool,
    pub(crate) ac_ordinals: bool,
    pub(crate) ac_lists: bool,
    /// Interface language: [`crate::i18n::AUTO`] or a language code. Cancel writes back the saved
    /// value as it was, even a code this build doesn't offer (`UiState::sanitized` keeps it).
    pub(crate) language: String,
}

impl Default for PrefDraft {
    fn default() -> Self {
        let prefs = Prefs::default();
        Self {
            dark: false,
            ui_scale: 1.0,
            units: prefs.units,
            smart_guides: prefs.smart_guides,
            snap_to_grid: prefs.snap_to_grid,
            smart_quotes: prefs.smart_quotes,
            autocorrect: prefs.autocorrect,
            author: prefs.author,
            ac_two_initials: prefs.ac_two_initials,
            ac_sentence_caps: prefs.ac_sentence_caps,
            ac_days: prefs.ac_days,
            ac_caps_lock: prefs.ac_caps_lock,
            ac_fractions: prefs.ac_fractions,
            ac_ordinals: prefs.ac_ordinals,
            ac_lists: prefs.ac_lists,
            language: crate::i18n::AUTO.into(),
        }
    }
}

// One order serves the form, automation and both directions of the flags transaction.
macro_rules! autocorrect_flags {
    ($($field:ident => ($key:literal, $label:literal)),+ $(,)?) => {
        const FLAG_FIELDS: [(&str, &str); 8] = [$(($key, $label)),+];

        impl PrefDraft {
            fn flags(&self) -> [bool; 8] {
                [$(self.$field),+]
            }

            fn set_flags(&mut self, flags: [bool; 8]) {
                let [$($field),+] = flags;
                $(self.$field = $field;)+
            }
        }
    };
}

autocorrect_flags! {
    ac_two_initials => ("acTwoInitials", "Correct TWo INitial CApitals"),
    ac_sentence_caps => ("acSentenceCaps", "Capitalize first letter of sentences"),
    ac_days => ("acDays", "Capitalize names of days"),
    ac_caps_lock => ("acCapsLock", "Correct accidental use of cAPS LOCK key"),
    ac_fractions => ("acFractions", "Replace fractions (1/2) with fraction characters (½)"),
    ac_ordinals => ("acOrdinals", "Ordinals (1st) with superscript"),
    ac_lists => ("acLists", "Automatic bulleted and numbered lists"),
    autocorrect => ("autocorrect", "Replace text as you type"),
}

/// Copies the settings that Options owns, excluding immediate replacement-list edits.
pub(crate) fn of(app: &SlideApp) -> PrefDraft {
    let prefs = &app.session.prefs;
    PrefDraft {
        dark: app.ui.brightness == Brightness::Dark,
        ui_scale: f64::from(app.ui.ui_scale),
        units: prefs.units,
        smart_guides: prefs.smart_guides,
        snap_to_grid: prefs.snap_to_grid,
        smart_quotes: prefs.smart_quotes,
        autocorrect: prefs.autocorrect,
        author: prefs.author.clone(),
        ac_two_initials: prefs.ac_two_initials,
        ac_sentence_caps: prefs.ac_sentence_caps,
        ac_days: prefs.ac_days,
        ac_caps_lock: prefs.ac_caps_lock,
        ac_fractions: prefs.ac_fractions,
        ac_ordinals: prefs.ac_ordinals,
        ac_lists: prefs.ac_lists,
        language: app.ui.language.clone(),
    }
}

/// Applies the shared preferences value; persistence belongs to the shell's settings store.
pub(crate) fn write(app: &mut SlideApp, draft: &PrefDraft) {
    if draft.dark != (app.ui.brightness == Brightness::Dark)
        && let Err(error) = app.run("view.dark", json!({ "on": draft.dark }))
    {
        app.set_status(error);
    }
    let scale = draft.ui_scale as f32;
    if app.ui.ui_scale != scale {
        app.ui.ui_scale = scale;
    }
    // Written as it is, like `app.language` does: the row and automation only offer codes this
    // build has, and Cancel restores the saved one even when this build doesn't offer it.
    if app.ui.language != draft.language {
        app.ui.language.clone_from(&draft.language);
    }
    let prefs = &mut app.session.prefs;
    macro_rules! assign {
        ($($field:ident),+ $(,)?) => {
            $(if prefs.$field != draft.$field {
                prefs.$field = draft.$field;
            })+
        };
    }
    assign!(
        units,
        smart_guides,
        snap_to_grid,
        smart_quotes,
        autocorrect,
        ac_two_initials,
        ac_sentence_caps,
        ac_days,
        ac_caps_lock,
        ac_fractions,
        ac_ordinals,
        ac_lists,
    );
    if prefs.author != draft.author {
        prefs.author.clone_from(&draft.author);
    }
}

/// Modal dialog for AutoCorrect flags and custom replacement entries.
pub(crate) struct AutoCorrectDialog {
    open: bool,
    flags: [bool; 8],
    from: String,
    to: String,
    entries: Vec<(String, String)>,
    actions: Vec<Value>,
}

impl AutoCorrectDialog {
    fn new(draft: &PrefDraft) -> Self {
        Self { open: true, flags: draft.flags(), from: String::new(), to: String::new(), entries: Vec::new(), actions: vec![json!({})] }
    }
}

impl StackDialog for AutoCorrectDialog {
    type Result = [bool; 8];

    fn id(&self) -> DialogId {
        dialog_id("autocorrect")
    }

    fn key(&self) -> Option<&str> {
        Some("autocorrect")
    }

    fn show(&mut self, ui: &mut Ui, _stack: &DialogStack) -> Option<DialogResult<Self::Result>> {
        let Self { open, flags, from, to, entries, actions } = self;
        let form = FormDialog::new(tl!("AutoCorrect"), Bind::bound(flags)).opened(Bind::bound(open)).buttons(FormButtons::OkCancel);
        let shown = form.show(ui, |ui, _, flags| {
            for ((_, label), flag) in FLAG_FIELDS.iter().zip(flags.iter_mut()) {
                Checkbox::new(Bind::bound(flag)).label(crate::i18n::t(label)).show(ui);
            }
            Row::new().show(ui, |ui, _| {
                TextField::new(tl!("Replace"), Bind::bound(&mut *from)).show(ui);
                TextField::new(tl!("With"), Bind::bound(&mut *to)).show(ui);
                let add = Button::new(tl!("Add")).enabled(!from.trim().is_empty()).show(ui).clicks;
                if add > 0 {
                    actions.push(json!({ "add": [from.trim(), to] }));
                    from.clear();
                    to.clear();
                }
            });
            let query = from.trim().to_lowercase();
            let visible: Vec<_> = entries.iter().filter(|(key, _)| key.to_lowercase().starts_with(&query)).collect();
            let source = keyed(&visible, |entry| entry.0.clone());
            const FROM: ColumnKey = ColumnKey::new("from");
            const TO: ColumnKey = ColumnKey::new("to");
            let columns = vec![ColumnSpec::new(FROM, tl!("Replace"), ColumnWidth::Content), ColumnSpec::new(TO, tl!("With"), ColumnWidth::fill(1.0))];
            const DELETE: TrailingPart = TrailingPart::new(0);
            let shown = Table::new(tl!("Replacements"), columns).striped(true).max_rows(8).show_items(ui, &source, &mut |key, cx| {
                let replacement = entries.iter().find(|(from, _)| from == key).map(|(_, to)| to.clone()).unwrap_or_default();
                ListRow::new(replacement).cells(cx.cells()).striped(cx.row.striped).cell(FROM, key.clone()).trailing_part(
                    DELETE,
                    TrailingFace::Strong(tl!("Delete").into()),
                    tl!("Delete"),
                )
            });
            for event in shown.events {
                if let CollectionEvent::Item(key, RowEvent::Trailing { part: DELETE, .. }) = event {
                    actions.push(json!({ "remove": key }));
                }
            }
            true
        });
        if let Some(flags) = shown.accepted { Some(DialogResult::Ok(flags)) } else { shown.closed.map(|_| DialogResult::Cancel) }
    }

    fn confirm(&mut self, _ctx: &Context) -> Option<Self::Result> {
        Some(self.flags)
    }

    fn take_actions(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.actions)
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields = serde_json::Map::new();
        for ((key, _), &value) in FLAG_FIELDS.iter().zip(self.flags.iter()) {
            fields.insert((*key).to_string(), json!(value));
        }
        fields.insert("from".into(), json!(self.from));
        fields.insert("to".into(), json!(self.to));
        Some(Value::Object(fields))
    }

    fn set_json_field(&mut self, _ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        if let Some(index) = FLAG_FIELDS.iter().position(|(key, _)| *key == field) {
            self.flags[index] = value.as_bool().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
            return Ok(());
        }
        let text = match field {
            "from" => Some(&mut self.from),
            "to" => Some(&mut self.to),
            _ => None,
        };
        if let Some(text) = text {
            *text = value.as_str().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?.to_owned();
            return Ok(());
        }
        Err(format!("unknown field `{field}`"))
    }
}

/// Opens the AutoCorrect Options dialog.
pub(crate) fn open_autocorrect(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, _params: &Value) -> Result<Option<DialogId>, String> {
    pump(app, ctx, host);
    if host.get_mut::<AutoCorrectDialog>().is_none() {
        let draft = of(app);
        host.open(AutoCorrectDialog::new(&draft));
    }
    pump(app, ctx, host);
    Ok(Some(dialog_id("autocorrect")))
}

/// Applies AutoCorrect replacement-list actions and flag changes.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    for action in host.take_actions(dialog_id("autocorrect")) {
        match app.run("text.autocorrect", action) {
            Ok(reply) => {
                if let Some(dialog) = host.get_mut::<AutoCorrectDialog>() {
                    dialog.entries = reply.get("entries").cloned().and_then(|entries| serde_json::from_value(entries).ok()).unwrap_or_default();
                }
            }
            Err(error) => app.set_status(error),
        }
    }
    if let Some(DialogResult::Ok(flags)) = host.take_by_id::<AutoCorrectDialog>(dialog_id("autocorrect")) {
        let mut draft = of(app);
        draft.set_flags(flags);
        write(app, &draft);
    }
}
