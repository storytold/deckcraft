//! The app's live preferences transaction and its nested AutoCorrect form.

use craft::behavior::{ColumnKey, ColumnWidth, keyed};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, CollectionEvent, ColumnSpec, Entry, Props as _, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::dialog::{DialogHost, DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id, serde_fields, set_serde_field};
use craft::ui::form::{FieldDecimals, SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::list::{ListRow, RowEvent, TrailingFace, TrailingPart};
use craft::ui::patterns::form_dialogs::{FormButtons, FormDialog};
use craft::ui::patterns::preferences::{
    Closed, GroupSpec, PageSpec, PrefValue, PreferencesDraft, PreferencesLayout, PreferencesMode, PreferencesModel, PreferencesState,
    PreferencesWindow, RowKind, RowSpec,
};
use craft::ui::table::Table;
use craft::ui::text::TextField;
use deckcraft_geom::Unit;
use egui::{Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::SlideApp;
use crate::state::Brightness;

/// The settings restored together when Preferences is cancelled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrefDraft {
    dark: bool,
    ui_scale: f64,
    auto_preview_transitions: bool,
    /// The unit shared with the automation preferences writer.
    pub(crate) units: Unit,
    smart_guides: bool,
    snap_to_grid: bool,
    smart_quotes: bool,
    autocorrect: bool,
    author: String,
    ac_two_initials: bool,
    ac_sentence_caps: bool,
    ac_days: bool,
    ac_caps_lock: bool,
    ac_fractions: bool,
    ac_ordinals: bool,
    ac_lists: bool,
    /// Interface language: [`crate::i18n::AUTO`] or a language code. Cancel writes back the saved
    /// value as it was, even a code this build doesn't offer (`UiState::sanitized` keeps it).
    language: String,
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

/// Copies the settings that Preferences owns, excluding immediate replacement-list edits.
pub(crate) fn of(app: &SlideApp) -> PrefDraft {
    let prefs = &app.session.prefs;
    PrefDraft {
        dark: app.ui.brightness == Brightness::Dark,
        ui_scale: f64::from(app.ui.ui_scale),
        auto_preview_transitions: app.ui.auto_preview_transitions,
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
    app.ui.auto_preview_transitions = draft.auto_preview_transitions;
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

struct AutoCorrectForm {
    /// Each opening of the form is its own: the dialog's session open state would keep the last close.
    open: bool,
    flags: [bool; 8],
    from: String,
    to: String,
    entries: Vec<(String, String)>,
}

impl AutoCorrectForm {
    fn new(draft: &PrefDraft, actions: &mut Vec<Value>) -> Self {
        actions.push(json!({}));
        Self { open: true, flags: draft.flags(), from: String::new(), to: String::new(), entries: Vec::new() }
    }

    fn show(&mut self, ui: &mut Ui, actions: &mut Vec<Value>) -> Option<Option<[bool; 8]>> {
        let Self { open, flags, from, to, entries } = self;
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
            // The replacement is the row's label, in the last column, so Delete ends the row after Replace and With.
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
        if let Some(flags) = shown.accepted { Some(Some(flags)) } else { shown.closed.map(|_| None) }
    }
}

/// Preferences › AI Integrations: the agent settings, saved apart from the preferences where
/// `deckcraft-cli mcp` reads them (`app.agents`), and the link's state the page shows.
#[cfg(not(target_arch = "wasm32"))]
struct AgentsPart {
    /// The settings as the page edits them, under [`crate::agents::PAGE`].
    draft: craft::ui::patterns::preferences::SettingsDraft,
    /// The settings last applied.
    saved: crate::agents::AgentPrefs,
    /// The settings when Preferences opened, which Cancel puts back.
    opening: crate::agents::AgentPrefs,
    /// Applied and not yet saved by [`pump`].
    applied: Option<crate::agents::AgentPrefs>,
    status: craft::automation::agents::AgentLinkStatus,
    mcp_flag: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl AgentsPart {
    fn new(settings: crate::agents::AgentPrefs, status: craft::automation::agents::AgentLinkStatus, mcp_flag: bool) -> Self {
        let mut part = Self { draft: Default::default(), saved: settings.clone(), opening: settings, applied: None, status, mcp_flag };
        part.reset();
        part
    }

    /// The draft's key of one agent setting.
    fn key(name: &str) -> String {
        format!("{}.{name}", crate::agents::PAGE)
    }

    /// The draft back to the settings last applied.
    fn reset(&mut self) {
        self.draft.set(crate::agents::PAGE, &self.saved);
    }

    /// The settings the draft holds.
    fn edited(&self) -> crate::agents::AgentPrefs {
        self.draft.get(crate::agents::PAGE).unwrap_or_else(|| self.saved.clone())
    }

    /// The page. Without the suite's `AI-MCP` flag: DeckCraft's own consent, *Let AI agents use
    /// this window* (`connectAgents`), above the framework's no-flag page (Allow Agent Control, the
    /// veto, and Control Port). With the flag the framework's page alone: the ArtCraft Launcher's
    /// switch decides. A pass driven by simulated input (an agent's or a `--control` client's clicks
    /// and keys) never changes either checkbox, so no client grants itself access. Returns whether
    /// the draft changed.
    fn show(&mut self, ui: &mut Ui) -> bool {
        let before = self.edited();
        let mut changed = false;
        if !self.mcp_flag {
            let on = before.connect_agents;
            let label = craft::i18n::Word::plain(tl!("Let AI agents use this window"));
            if let Some(next) = Checkbox::new(Bind::given(on)).label(label).show(ui).events.committed().copied()
                && next != on
            {
                self.draft.set(&Self::key(crate::agents::CONNECT_AGENTS), &next);
                changed = true;
            }
            craft::ui::display::Text::new(tl!(
                "AI apps on this computer then reach this window through deckcraft-cli mcp, which finds it by itself, while Allow Agent Control below is on too. They open and save files only in the agent folders."
            ))
            .shade(craft::ui::display::Shade::Muted)
            .show(ui);
        }
        changed |= craft::automation::ui::agents::AgentsPage::new(crate::agents::PAGE, &mut self.draft, &self.status)
            .mcp_flag(self.mcp_flag)
            .show(ui)
            .changed;
        if craft::ui::runtime::windows::WindowHost::of(ui.ctx()).injected_pass() {
            self.draft.set(&Self::key(crate::agents::CONNECT_AGENTS), &before.connect_agents);
            self.draft.set(&Self::key("allowAgentControl"), &before.settings.allow_agent_control);
            changed = self.edited() != before;
        }
        changed
    }
}

/// What OK hands to [`pump`]: the preferences and, as the dialog leaves the host before `pump`
/// sees it again, the agent settings the AI Integrations page holds at that moment.
struct PreferencesOk {
    draft: PrefDraft,
    #[cfg(not(target_arch = "wasm32"))]
    agents: Option<crate::agents::AgentPrefs>,
}

struct PreferencesDialog {
    state: PreferencesState,
    draft: PrefDraft,
    saved: PrefDraft,
    applied: Option<PrefDraft>,
    scale_shown: f64,
    autocorrect: Option<AutoCorrectForm>,
    actions: Vec<Value>,
    /// The AI Integrations page, where agents may use the window.
    #[cfg(not(target_arch = "wasm32"))]
    agents: Option<AgentsPart>,
}

impl PreferencesModel for PreferencesDialog {
    fn pages(&self) -> Vec<PageSpec<'_>> {
        let d = &self.draft;
        // The setting's code, or System language for `auto` and a code this build doesn't offer.
        let language = crate::i18n::Lang::from_code(&d.language).map_or(crate::i18n::AUTO, crate::i18n::Lang::code);
        let languages: Vec<Entry<&str>> = std::iter::once(Entry::new(crate::i18n::AUTO, tl!("System language")))
            .chain(crate::i18n::Lang::all().map(|lang| Entry::new(lang.code(), lang.name())))
            .collect();
        let general = GroupSpec::new(
            Some(tl!("General")),
            vec![
                RowSpec::new("dark", tl!("Dark appearance"), RowKind::Bool(d.dark)),
                RowSpec::new("uiScale", tl!("Interface size"), RowKind::Custom),
                RowSpec::new("language", tl!("Interface language"), RowKind::choice(language, languages)),
                RowSpec::new(
                    "units",
                    tl!("Measurement units"),
                    RowKind::choice(
                        match d.units {
                            Unit::Inches => "inches",
                            Unit::Centimeters => "centimeters",
                            Unit::Points => "points",
                            Unit::Pixels => "pixels",
                        },
                        vec![Entry::new("inches", tl!("Inches")), Entry::new("centimeters", tl!("Centimeters"))],
                    ),
                )
                .pills(true),
            ],
        );
        let editing = GroupSpec::new(
            Some(tl!("Editing")),
            vec![
                RowSpec::new("smartGuides", tl!("Show smart guides"), RowKind::Bool(d.smart_guides)),
                RowSpec::new("snapToGrid", tl!("Snap objects to grid"), RowKind::Bool(d.snap_to_grid)),
                RowSpec::new("smartQuotes", tl!("Replace straight quotes with smart quotes"), RowKind::Bool(d.smart_quotes)),
                RowSpec::new("autocorrect", tl!("AutoCorrect as you type"), RowKind::CustomRows).keywords("AutoCorrect Options"),
                RowSpec::new("author", tl!("Your name (comments)"), RowKind::Text(&d.author)),
            ],
        );
        let slide_show = GroupSpec::new(
            Some(tl!("Slide Show")),
            vec![RowSpec::new(
                "autoPreviewTransitions",
                tl!("Automatically preview transitions when selecting them"),
                RowKind::Bool(d.auto_preview_transitions),
            )],
        );
        let mut page = PageSpec::new("preferences", tl!("Preferences"), Vec::new()).resettable(false);
        page.groups = vec![general, slide_show, editing];
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut pages = vec![page];
        #[cfg(not(target_arch = "wasm32"))]
        if self.agents.is_some() {
            let keywords = "agents AI MCP ArtCraft Launcher control port folders";
            pages.push(PageSpec::custom(crate::agents::PAGE, crate::agents::PAGE_TITLE).keywords(keywords).resettable(false));
        }
        pages
    }

    fn set(&mut self, key: &str, value: PrefValue) {
        let json = match value {
            PrefValue::Bool(value) => json!(value),
            PrefValue::Text(value) | PrefValue::Choice(value) => json!(value),
            PrefValue::Float(value) => json!(value),
            _ => return,
        };
        if set_serde_field(&mut self.draft, key, json).is_ok() && key == "uiScale" {
            self.scale_shown = self.draft.ui_scale;
        }
    }

    fn custom_row(&mut self, ui: &mut Ui, key: &str) -> bool {
        match key {
            "uiScale" => {
                let response = SliderField::new(tl!("Interface size"), Bind::bound(&mut self.scale_shown), 0.75..=1.75)
                    .layout(SliderFieldLayout::Inline)
                    .field_decimals(FieldDecimals::Fixed(2))
                    .show(ui);
                // Applying Update would resize the track under the pointer.
                if let Some(value) = response.events.committed() {
                    let changed = self.draft.ui_scale != *value;
                    self.draft.ui_scale = *value;
                    changed
                } else {
                    false
                }
            }
            "autocorrect" => {
                let before = self.draft.autocorrect;
                Row::new().show(ui, |ui, _| {
                    Checkbox::new(Bind::bound(&mut self.draft.autocorrect)).label(tl!("AutoCorrect as you type")).show(ui);
                    if Button::new(tl!("AutoCorrect Options…")).show(ui).clicks > 0 {
                        self.autocorrect = Some(AutoCorrectForm::new(&self.draft, &mut self.actions));
                    }
                });
                before != self.draft.autocorrect
            }
            _ => false,
        }
    }

    fn custom_page(&mut self, ui: &mut Ui, page: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if page == crate::agents::PAGE
            && let Some(agents) = self.agents.as_mut()
        {
            return agents.show(ui);
        }
        let _ = (ui, page);
        false
    }

    fn reset_page(&mut self, _page: &str) {}

    fn nested(&mut self, ui: &mut Ui) {
        let answer = self.autocorrect.as_mut().and_then(|form| form.show(ui, &mut self.actions));
        if let Some(answer) = answer {
            if let Some(flags) = answer {
                self.draft.set_flags(flags);
            }
            self.autocorrect = None;
        }
    }

    fn nested_open(&self) -> bool {
        self.autocorrect.is_some()
    }
}

impl PreferencesDraft for PreferencesDialog {
    fn differs(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.agents.as_ref().is_some_and(|agents| agents.edited() != agents.saved) {
            return true;
        }
        self.draft != self.saved
    }

    fn apply(&mut self) -> Result<(), String> {
        self.applied = Some(self.draft.clone());
        self.saved = self.draft.clone();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(agents) = self.agents.as_mut() {
            let edited = agents.edited();
            if edited != agents.saved {
                agents.saved = edited.clone();
                agents.applied = Some(edited);
            }
        }
        Ok(())
    }

    fn cancel(&mut self) {
        self.draft = self.saved.clone();
        self.scale_shown = self.draft.ui_scale;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(agents) = self.agents.as_mut() {
            agents.reset();
        }
    }
}

impl PreferencesDialog {
    fn ok_result(&self) -> PreferencesOk {
        PreferencesOk {
            draft: self.draft.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            agents: self.agents.as_ref().map(AgentsPart::edited),
        }
    }
}

impl StackDialog for PreferencesDialog {
    type Result = PreferencesOk;

    fn id(&self) -> DialogId {
        dialog_id("preferences")
    }

    fn key(&self) -> Option<&str> {
        Some("preferences")
    }

    fn show(&mut self, ui: &mut Ui, _stack: &DialogStack) -> Option<DialogResult<Self::Result>> {
        let mut state = std::mem::take(&mut self.state);
        // On macOS Preferences is a window of its own, as in Keynote and PowerPoint; elsewhere it stays a layer over
        // the presentation.
        let mut window = PreferencesWindow::new(Bind::bound(&mut state)).layout(PreferencesLayout::Cards).mode(PreferencesMode::LiveCancel);
        if !cfg!(target_os = "macos") {
            window = window.embedded();
        }
        let output = window.show(ui, self);
        self.state = state;
        match output.closed {
            Some(Closed::Ok) => Some(DialogResult::Ok(self.ok_result())),
            Some(Closed::Cancel) => Some(DialogResult::Cancel),
            _ => None,
        }
    }

    fn confirm(&mut self, _ctx: &Context) -> Option<Self::Result> {
        (!self.nested_open()).then(|| self.ok_result())
    }

    fn take_actions(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.actions)
    }

    fn json_fields(&self) -> Option<Value> {
        let mut draft = self.draft.clone();
        if let Some(form) = &self.autocorrect {
            draft.set_flags(form.flags);
        }
        let mut fields = serde_fields(&draft)?;
        if let Some(form) = &self.autocorrect {
            fields["from"] = json!(form.from);
            fields["to"] = json!(form.to);
        }
        Some(fields)
    }

    fn set_json_field(&mut self, _ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        if let Some(form) = &mut self.autocorrect {
            if let Some(index) = FLAG_FIELDS.iter().position(|(key, _)| *key == field) {
                form.flags[index] = value.as_bool().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
                return Ok(());
            }
            let text = match field {
                "from" => Some(&mut form.from),
                "to" => Some(&mut form.to),
                _ => None,
            };
            if let Some(text) = text {
                *text = value.as_str().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?.to_owned();
                return Ok(());
            }
        }
        // Only `auto` and the languages this build offers, as `app.language` takes them.
        let value = if field == "language" {
            let code = value.as_str().and_then(crate::i18n::normalize_pref).ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
            json!(code)
        } else {
            value
        };
        set_serde_field(&mut self.draft, field, value)?;
        if field == "uiScale" {
            self.scale_shown = self.draft.ui_scale;
        }
        // A setting set through automation applies live, as one changed in the window does.
        self.apply()
    }
}

/// Opens Preferences, retaining an already-open transaction.
pub(crate) fn open(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, _params: &Value) -> Result<Option<DialogId>, String> {
    pump(app, ctx, host);
    if host.get_mut::<PreferencesDialog>().is_none() {
        let draft = of(app);
        app.dialogs.preferences_opening = Some(draft.clone());
        host.open(PreferencesDialog {
            state: PreferencesState::default(),
            saved: draft.clone(),
            applied: None,
            scale_shown: draft.ui_scale,
            draft,
            autocorrect: None,
            actions: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            agents: crate::agents::page_state(app).map(|(settings, status, mcp_flag)| AgentsPart::new(settings, status, mcp_flag)),
        });
    }
    Ok(Some(dialog_id("preferences")))
}

/// Opens AutoCorrect over the current Preferences draft, creating its parent when needed.
pub(crate) fn open_autocorrect(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, params: &Value) -> Result<Option<DialogId>, String> {
    let id = open(app, ctx, host, params)?;
    if let Some(dialog) = host.get_mut::<PreferencesDialog>()
        && dialog.autocorrect.is_none()
    {
        dialog.autocorrect = Some(AutoCorrectForm::new(&dialog.draft, &mut dialog.actions));
    }
    pump(app, ctx, host);
    Ok(id)
}

/// Applies live settings and restores opening values for every external or window Cancel path.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    for action in host.take_actions(dialog_id("preferences")) {
        match app.run("text.autocorrect", action) {
            Ok(reply) => {
                if let Some(form) = host.get_mut::<PreferencesDialog>().and_then(|dialog| dialog.autocorrect.as_mut()) {
                    form.entries = reply.get("entries").cloned().and_then(|entries| serde_json::from_value(entries).ok()).unwrap_or_default();
                }
            }
            Err(error) => app.set_status(error),
        }
    }
    let applied = host.get_mut::<PreferencesDialog>().and_then(|dialog| dialog.applied.take());
    if let Some(draft) = applied {
        write(app, &draft);
    }
    #[cfg(not(target_arch = "wasm32"))]
    pump_agents(app, host);
    if let Some(result) = host.take_by_id::<PreferencesDialog>(dialog_id("preferences")) {
        match result {
            DialogResult::Ok(ok) => {
                write(app, &ok.draft);
                app.dialogs.preferences_opening = None;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    // An edit applied in the closing pass never reached `pump_agents`.
                    if let Some(agents) = &ok.agents {
                        save_agents(app, agents);
                    }
                    app.dialogs.agents_opening = None;
                }
            }
            DialogResult::Cancel => {
                if let Some(opening) = app.dialogs.preferences_opening.take() {
                    write(app, &opening);
                }
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(opening) = app.dialogs.agents_opening.take() {
                    save_agents(app, &opening);
                }
            }
            _ => {}
        }
    }
}

/// Saves the agent settings the AI Integrations page applied, and shows the link's state as it is
/// now. A refused save (an agent's input clicked it) puts the page back to the saved settings.
#[cfg(not(target_arch = "wasm32"))]
fn pump_agents(app: &mut SlideApp, host: &mut DialogHost) {
    let Some(agents) = host.get_mut::<PreferencesDialog>().and_then(|dialog| dialog.agents.as_mut()) else { return };
    if app.dialogs.agents_opening.is_none() {
        app.dialogs.agents_opening = Some(agents.opening.clone());
    }
    if let Some(applied) = agents.applied.take() {
        save_agents(app, &applied);
    }
    if let Some((settings, status, mcp_flag)) = crate::agents::page_state(app) {
        if settings != agents.saved {
            agents.saved = settings;
            agents.reset();
        }
        agents.status = status;
        agents.mcp_flag = mcp_flag;
    }
}

/// Saves `settings` as the agent settings (`app.agents`), unless they are saved already; a refusal
/// shows in the status bar.
#[cfg(not(target_arch = "wasm32"))]
fn save_agents(app: &mut SlideApp, settings: &crate::agents::AgentPrefs) {
    if crate::agents::page_state(app).is_none_or(|(saved, ..)| saved == *settings) {
        return;
    }
    let given = serde_json::to_value(settings).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    if let Err(error) = crate::agents::command(app, &Value::Object(given)) {
        app.set_status(error);
    }
}

// OK takes the dialog off the host before `pump` sees it again, so an agent edit that was not
// applied in an earlier pass reaches the agent settings only through the OK result.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod agents_ok_tests {
    use std::sync::{Arc, Mutex};

    use craft::automation::agents::{AgentSettings, AgentSwitch, WhenAppClosed};
    use craft::ui::runtime::env::WindowKey;
    use craft::ui::shell::WindowDialogs;
    use serde_json::json;

    use super::PreferencesDialog;
    use crate::test_harness::harness;

    #[test]
    fn ok_saves_the_agent_settings_the_page_holds() {
        let base = std::env::temp_dir().join(format!("dc-ui-prefs-agents-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("settings")).unwrap();
        let mut h = harness(deckcraft_engine::Session::with_new(), crate::Services::default());
        let saved = Arc::new(Mutex::new(Vec::<AgentSettings>::new()));
        let into = saved.clone();
        let save: crate::agents::SaveFn = Box::new(move |prefs| {
            into.lock().unwrap().push(prefs.settings.clone());
            Ok(())
        });
        let agents = crate::agents::Agents::new(
            Some(base.join("settings")),
            "DeckCraft test".into(),
            AgentSwitch::fixed(true, false),
            AgentSettings::default(),
            save,
        )
        .with_default_folder(None);
        h.state_mut().with_agents(agents);
        h.run_steps(2);
        h.state_mut().open_dialog("preferences", json!({}));
        h.run_steps(3);

        let ctx = h.ctx.clone();
        let edited = WindowDialogs::of(&ctx, &WindowKey::main()).with(|host| {
            let part = host.get_mut::<PreferencesDialog>().and_then(|dialog| dialog.agents.as_mut()).expect("the AI Integrations page is there");
            let mut edited = part.edited();
            edited.settings.when_app_closed =
                if edited.settings.when_app_closed == WhenAppClosed::Headless { WhenAppClosed::Launch } else { WhenAppClosed::Headless };
            part.draft.set(crate::agents::PAGE, &edited);
            assert!(host.confirm::<PreferencesDialog>(&ctx), "OK closes the dialog");
            edited
        });
        h.run_steps(1);
        assert_eq!(saved.lock().unwrap().last().map(|s| s.when_app_closed), Some(edited.settings.when_app_closed), "the edit is saved");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Whether the AI Integrations page's draft has Let AI agents use this window ticked (false
    /// without the page; the test's ticked case shows the page is there).
    fn consent_ticked(h: &egui_kittest::Harness<'static, crate::SlideApp>) -> bool {
        WindowDialogs::of(&h.ctx, &WindowKey::main()).with(|host| {
            host.get_mut::<PreferencesDialog>().and_then(|dialog| dialog.agents.as_ref()).is_some_and(|part| part.edited().connect_agents)
        })
    }

    // A simulated click (here a `--control` client's `ui.click`; the agent link injects the same
    // input) never ticks Let AI agents use this window and saves nothing; the person's own click does.
    #[test]
    fn a_simulated_click_cannot_tick_the_consent() {
        let base = std::env::temp_dir().join(format!("dc-ui-prefs-agents-click-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("settings")).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(craft::automation::control::ControlChannel::new(receiver)),
        );
        let saved = Arc::new(Mutex::new(Vec::<bool>::new()));
        let into = saved.clone();
        let save: crate::agents::SaveFn = Box::new(move |prefs| {
            into.lock().unwrap().push(prefs.connect_agents);
            Ok(())
        });
        // Not started with `--control`: there the person's own change is refused too, so only this
        // window shows that the page itself tells the two clicks apart.
        let agents = crate::agents::Agents::new(
            Some(base.join("settings")),
            "DeckCraft test".into(),
            AgentSwitch::fixed(false, false),
            AgentSettings::default(),
            save,
        )
        .with_default_folder(None);
        h.state_mut().with_agents(agents);
        h.run_steps(2);
        h.state_mut().open_dialog("preferences", json!({}));
        h.run_steps(2);
        let ctx = h.ctx.clone();
        WindowDialogs::of(&ctx, &WindowKey::main()).with(|host| {
            if let Some(dialog) = host.get_mut::<PreferencesDialog>() {
                dialog.state.selected = crate::agents::PAGE.into();
            }
        });
        h.run_steps(3);
        // The pages share one scrolling column: bring the checkbox into view before clicking it.
        let checkbox = |h: &egui_kittest::Harness<'static, crate::SlideApp>| {
            let node = egui_kittest::kittest::Queryable::get_by_role_and_label(h, egui::accesskit::Role::CheckBox, "Let AI agents use this window");
            node.scroll_to_me();
        };
        checkbox(&h);
        h.run_steps(30);
        assert!(!consent_ticked(&h), "off by default");

        // The simulated click comes first: once the person lets agents in, the window's agent link
        // serves the control channel in place of this test's.
        let (click, reply) = craft::automation::control::ControlRequest::new("ui.click", json!({"label": "Let AI agents use this window"}));
        sender.send(click).unwrap();
        let mut answer = None;
        for _ in 0..30 {
            h.run_steps(1);
            if let Ok(a) = reply.try_recv() {
                answer = Some(a);
                break;
            }
        }
        h.run_steps(3);
        assert!(answer.is_some_and(|a| a["ok"] == true), "the click reached the window");
        assert!(!consent_ticked(&h), "a simulated click ticked the consent");
        assert!(!saved.lock().unwrap().contains(&true), "a simulated click saved the consent");

        // The person's own clicks tick and untick it.
        for want in [true, false] {
            checkbox(&h);
            h.run_steps(30);
            egui_kittest::kittest::Queryable::get_by_role_and_label(&h, egui::accesskit::Role::CheckBox, "Let AI agents use this window").click();
            h.run_steps(3);
            assert_eq!(consent_ticked(&h), want, "the person's own click");
        }
        assert!(saved.lock().unwrap().contains(&true), "the person's click saved the consent");
        let _ = std::fs::remove_dir_all(&base);
    }
}
