//! Two-column PowerPoint-style Options view inside Backstage.

use craft::behavior::ColumnWidth;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, BodyCx, Entry, FieldLayout, Gap, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldDecimals, SliderField, SliderFieldLayout};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::primitives::HAlign;
use craft::ui::style::{TypeRole, Variant};
use craft::ui::text::TextField;
use deckcraft_geom::Unit;
use egui::Ui;
use serde_json::json;

use super::{Outcome, Page, SlideApp};
use crate::dialogs::preferences::{PrefDraft, of as snapshot_prefs, write as apply_prefs};
use crate::icons::Icon;

/// Categories in the left navigation rail of the Options view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OptionsCategory {
    #[default]
    General,
    Appearance,
    Language,
    Editing,
    #[cfg(not(target_arch = "wasm32"))]
    Agents,
}

impl OptionsCategory {
    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Language => "Language",
            Self::Editing => "Editing & Proofing",
            #[cfg(not(target_arch = "wasm32"))]
            Self::Agents => "AI Integrations",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Palette,
            Self::Language => Icon::Language,
            Self::Editing => Icon::Spelling,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Agents => Icon::Sparkle,
        }
    }
}

/// State owned by Backstage while the Options page is active.
#[derive(Clone, Debug, Default)]
pub struct OptionsState {
    /// Currently selected category in the two-column Options layout.
    pub category: OptionsCategory,
    /// Snapshot taken when Options opened, restored on Cancel / Escape.
    pub(crate) opening: Option<PrefDraft>,
    /// Live slider value for Interface size (`0.75..=1.75`, default `1.00`).
    pub scale_shown: f64,
    /// Last `ui_scale` value synchronized with `app.ui.ui_scale` so external changes resync without breaking drag-release.
    last_scale_written: f32,
    /// Whether Options was opened via `app.preferences` command while a document is open.
    pub opened_from_command: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) agents_opening: Option<craft::automation::agents::AgentSettings>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) agents_draft: craft::ui::patterns::preferences::SettingsDraft,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) agents_saved: Option<craft::automation::agents::AgentSettings>,
    /// Whether the agents draft currently holds an unpersisted user edit.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) agents_dirty: bool,
    /// Whether the user edited AI Integrations during this Options session.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) agents_touched: bool,
}

impl OptionsState {
    /// Ensures the opening snapshot is captured when entering Options.
    pub(crate) fn ensure_entered(&mut self, app: &SlideApp) {
        if self.opening.is_none() {
            self.opening = Some(snapshot_prefs(app));
            self.scale_shown = f64::from(app.ui.ui_scale);
            self.last_scale_written = app.ui.ui_scale;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.agents_opening.is_none()
            && let Some((settings, _, _)) = crate::agents::page_state(app)
        {
            self.agents_opening = Some(settings.clone());
            self.agents_saved = Some(settings.clone());
            self.agents_draft.set(crate::agents::PAGE, &settings);
            self.agents_dirty = false;
            self.agents_touched = false;
        }
    }

    /// Cancels edits made in Options, restoring the opening snapshot.
    pub(crate) fn cancel(&mut self, app: &mut SlideApp) {
        if let Some(opening) = self.opening.take() {
            apply_prefs(app, &opening);
            self.scale_shown = opening.ui_scale;
            self.last_scale_written = opening.ui_scale as f32;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let touched = std::mem::take(&mut self.agents_touched);
            self.agents_dirty = false;
            if let Some(opening) = self.agents_opening.take()
                && touched
            {
                let _ = save_agents_if_changed(app, &opening);
            }
            self.agents_saved = None;
        }
    }

    /// Commits current edits and clears the pending transaction. Returns `false` if saving agents failed.
    pub(crate) fn save(&mut self, app: &mut SlideApp) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.agents_dirty
            && let Some((persisted, _, _)) = crate::agents::page_state(app)
            && let Some(edited) = self.agents_draft.get::<craft::automation::agents::AgentSettings>(crate::agents::PAGE)
            && edited != persisted
            && !save_agents_if_changed(app, &edited)
        {
            self.agents_saved = Some(persisted.clone());
            self.agents_draft.set(crate::agents::PAGE, &persisted);
            self.agents_dirty = false;
            return false;
        }
        self.opening = None;
        self.scale_shown = f64::from(app.ui.ui_scale);
        self.last_scale_written = app.ui.ui_scale;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.agents_opening = None;
            self.agents_dirty = false;
            self.agents_touched = false;
            self.agents_saved = crate::agents::page_state(app).map(|(settings, _, _)| settings);
            if let Some(persisted) = &self.agents_saved {
                self.agents_draft.set(crate::agents::PAGE, persisted);
            }
        }
        true
    }

    /// Resets all preferences to their factory defaults (still cancelable until Save).
    pub(crate) fn reset_defaults(&mut self, app: &mut SlideApp) {
        let defaults = PrefDraft::default();
        apply_prefs(app, &defaults);
        self.scale_shown = defaults.ui_scale;
        self.last_scale_written = defaults.ui_scale as f32;
    }
}

/// Renders the two-column PowerPoint-style Options view.
pub(super) fn show(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>, state: &mut OptionsState, out: &mut Outcome) {
    state.ensure_entered(app);
    // Resync slider readout only when `app.ui.ui_scale` changed externally (e.g. Reset or control channel),
    // never overwriting a pending drag-release value before `SliderField` commits it.
    if (app.ui.ui_scale - state.last_scale_written).abs() > 1e-4 {
        state.last_scale_written = app.ui.ui_scale;
        state.scale_shown = f64::from(app.ui.ui_scale);
    }

    let mut categories = vec![OptionsCategory::General, OptionsCategory::Appearance, OptionsCategory::Language, OptionsCategory::Editing];
    #[cfg(not(target_arch = "wasm32"))]
    if crate::agents::page_state(app).is_some() {
        categories.push(OptionsCategory::Agents);
    }
    if !categories.contains(&state.category) {
        state.category = OptionsCategory::General;
    }

    const COLUMNS: &[ColumnWidth] = &[ColumnWidth::Fixed(200.0), ColumnWidth::fill(1.0)];
    Grid::new(COLUMNS).cells(CellAlign::Top).gap(Gap::Section).show(ui, |ui, _| {
        // Left internal category sidebar
        Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
            for &cat in &categories {
                let selected = state.category == cat;
                if Button::new(tl!(cat.label()))
                    .icon(cat.icon().id())
                    .variant(Variant::GHOST)
                    .sizing(Sizing::FillWidth)
                    .align(HAlign::Start)
                    .selected(selected)
                    .show(ui)
                    .clicked()
                {
                    state.category = cat;
                }
            }
        });

        // Right wide content panel
        Stack::new().fill_width().gap(Gap::Section).show(ui, |ui, _| match state.category {
            OptionsCategory::General => show_general(app, ui),
            OptionsCategory::Appearance => show_appearance(app, ui, state),
            OptionsCategory::Language => show_language(app, ui),
            OptionsCategory::Editing => show_editing(app, ui),
            #[cfg(not(target_arch = "wasm32"))]
            OptionsCategory::Agents => show_agents(app, ui, state),
        });
    });

    Divider::horizontal().show(ui);

    // Bottom action bar: Reset to defaults, Cancel, Save
    Row::new().wrap(true).show(ui, |ui, _| {
        if Button::new(tl!("Reset to defaults")).variant(Variant::SECONDARY).show(ui).clicked() {
            state.reset_defaults(app);
        }
        if Button::new(tl!("Cancel")).variant(Variant::SECONDARY).show(ui).clicked() {
            state.cancel(app);
            finish_options(app, state, out);
        }
        if Button::new(tl!("Save")).variant(Variant::PRIMARY).show(ui).clicked() && state.save(app) {
            finish_options(app, state, out);
        }
    });
}

pub(super) fn finish_options(app: &SlideApp, state: &mut OptionsState, out: &mut Outcome) {
    let has_doc = app.session.active().is_some();
    if has_doc && state.opened_from_command {
        state.opened_from_command = false;
        out.close = true;
    } else {
        state.opened_from_command = false;
        out.page = Some(Page::Home);
    }
}

fn show_general(app: &mut SlideApp, ui: &mut Ui) {
    Text::new(tl!("User Information")).role(TypeRole::Heading).show(ui);
    let mut author = app.session.prefs.author.clone();
    Field::new(tl!("Your name (comments)")).show(ui, |ui, _| {
        let _ = TextField::new(tl!("Your name (comments)"), Bind::bound(&mut author)).show(ui);
    });
    if author != app.session.prefs.author {
        app.session.prefs.author = author;
    }
    Text::new(tl!("Used as the author name on new comments and document metadata.")).shade(Shade::Muted).show(ui);

    Divider::horizontal().show(ui);

    Text::new(tl!("Units & Grid")).role(TypeRole::Heading).show(ui);
    let unit_entries = [Entry::new(Unit::Inches, tl!("Inches")), Entry::new(Unit::Centimeters, tl!("Centimeters"))];
    Field::new(tl!("Measurement units")).show(ui, |ui, _| {
        if let Some(unit) = Select::new(tl!("Measurement units"), Bind::given(app.session.prefs.units), &unit_entries).show(ui).value() {
            app.session.prefs.units = *unit;
        }
    });
    Text::new(tl!("Controls the units shown in rulers, the Format pane, and size dialogs.")).shade(Shade::Muted).show(ui);
}

fn show_appearance(app: &mut SlideApp, ui: &mut Ui, state: &mut OptionsState) {
    Text::new(tl!("Theme")).role(TypeRole::Heading).show(ui);
    let was_dark = app.ui.brightness == crate::state::Brightness::Dark;
    let mut dark = was_dark;
    let _ = Checkbox::new(Bind::bound(&mut dark)).label(tl!("Dark appearance")).show(ui);
    if dark != was_dark {
        let _ = app.run("view.dark", json!({ "on": dark }));
    }
    Text::new(tl!("Synchronized with the appearance toggle in the title bar and About view.")).shade(Shade::Muted).show(ui);

    Divider::horizontal().show(ui);

    Text::new(tl!("Scaling")).role(TypeRole::Heading).show(ui);
    let response = SliderField::new(tl!("Interface size"), Bind::bound(&mut state.scale_shown), 0.75..=1.75)
        .layout(SliderFieldLayout::Inline)
        .field_decimals(FieldDecimals::Fixed(2))
        .show(ui);
    if let Some(value) = response.events.committed() {
        let scale = *value as f32;
        app.ui.ui_scale = scale;
        state.last_scale_written = scale;
    }
    Text::new(tl!("Adjusts the scale of toolbars, panels, and menus (default 1.00).")).shade(Shade::Muted).show(ui);
}

fn show_language(app: &mut SlideApp, ui: &mut Ui) {
    Text::new(tl!("Display Language")).role(TypeRole::Heading).show(ui);
    let selected = crate::i18n::Lang::from_code(&app.ui.language).map_or(crate::i18n::AUTO, crate::i18n::Lang::code);
    let languages: Vec<Entry<&str>> = std::iter::once(Entry::new(crate::i18n::AUTO, tl!("System language")))
        .chain(crate::i18n::Lang::all().map(|lang| Entry::new(lang.code(), lang.name())))
        .collect();
    Field::new(tl!("Interface language")).show(ui, |ui, _| {
        if let Some(code) = Select::new(tl!("Interface language"), Bind::given(selected), &languages).show(ui).value() {
            let _ = app.run("app.language", json!({ "language": code }));
        }
    });
    Text::new(tl!("Changes apply immediately across the interface without restarting.")).shade(Shade::Muted).show(ui);

    Divider::horizontal().show(ui);

    let active = crate::i18n::Lang::from_pref(&app.ui.language);
    let direction_label = if crate::i18n::is_rtl(active) { tl!("Right-to-left (RTL)") } else { tl!("Left-to-right (LTR)") };
    Field::new(tl!("Active language")).layout(FieldLayout::Beside).show(ui, |ui, _| {
        Text::new(format!("{} ({})", active.name(), active.code())).tone(Tone::Accent).show(ui);
    });
    Field::new(tl!("Text direction")).layout(FieldLayout::Beside).show(ui, |ui, _| {
        Text::new(direction_label).show(ui);
    });
    Text::new(tl!("Native OS menus and dialogs may still follow your operating system language.")).shade(Shade::Muted).show(ui);
}

fn show_editing(app: &mut SlideApp, ui: &mut Ui) {
    Text::new(tl!("Guides & Snapping")).role(TypeRole::Heading).show(ui);
    let mut smart_guides = app.session.prefs.smart_guides;
    let _ = Checkbox::new(Bind::bound(&mut smart_guides)).label(tl!("Show smart guides")).show(ui);
    if smart_guides != app.session.prefs.smart_guides {
        app.session.prefs.smart_guides = smart_guides;
    }
    Text::new(tl!("Display alignment guides automatically when moving or resizing objects.")).shade(Shade::Muted).show(ui);

    let mut snap_to_grid = app.session.prefs.snap_to_grid;
    let _ = Checkbox::new(Bind::bound(&mut snap_to_grid)).label(tl!("Snap objects to grid")).show(ui);
    if snap_to_grid != app.session.prefs.snap_to_grid {
        app.session.prefs.snap_to_grid = snap_to_grid;
    }
    Text::new(tl!("Align objects to the slide grid when dragging or resizing.")).shade(Shade::Muted).show(ui);

    Divider::horizontal().show(ui);

    Text::new(tl!("Typing & AutoCorrect")).role(TypeRole::Heading).show(ui);
    let mut smart_quotes = app.session.prefs.smart_quotes;
    let _ = Checkbox::new(Bind::bound(&mut smart_quotes)).label(tl!("Replace straight quotes with smart quotes")).show(ui);
    if smart_quotes != app.session.prefs.smart_quotes {
        app.session.prefs.smart_quotes = smart_quotes;
    }
    Text::new(tl!("Automatically convert straight quotation marks into typographic quotes while typing.")).shade(Shade::Muted).show(ui);

    let mut autocorrect = app.session.prefs.autocorrect;
    Row::new().wrap(true).show(ui, |ui, _| {
        let _ = Checkbox::new(Bind::bound(&mut autocorrect)).label(tl!("AutoCorrect as you type")).show(ui);
        if Button::new(tl!("AutoCorrect Options…")).show(ui).clicked() {
            app.open_dialog("autocorrect", json!({}));
        }
    });
    if autocorrect != app.session.prefs.autocorrect {
        app.session.prefs.autocorrect = autocorrect;
    }
    Text::new(tl!("Automatically fix common spelling mistakes and symbols as you type.")).shade(Shade::Muted).show(ui);
    Text::new(tl!("Configure automatic capitalization, fractions, lists, and custom replacements.")).shade(Shade::Muted).show(ui);
}

#[cfg(not(target_arch = "wasm32"))]
fn show_agents(app: &mut SlideApp, ui: &mut Ui, state: &mut OptionsState) {
    let Some((settings, status, mcp_flag)) = crate::agents::page_state(app) else {
        return;
    };
    if state.agents_saved.as_ref() != Some(&settings) {
        state.agents_saved = Some(settings.clone());
        if !state.agents_dirty {
            state.agents_draft.set(crate::agents::PAGE, &settings);
        }
    }
    if !mcp_flag {
        Text::new(tl!(
            "Agents use DeckCraft without a window. The ArtCraft Launcher's Settings › AI agents switch lets them into the open window once the suite's AI-MCP flag is on."
        ))
        .shade(Shade::Muted)
        .show(ui);
        return;
    }
    if craft::automation::ui::agents::AgentsPage::new(crate::agents::PAGE, &mut state.agents_draft, &status).mcp_flag(true).show(ui).changed
        && let Some(edited) = state.agents_draft.get::<craft::automation::agents::AgentSettings>(crate::agents::PAGE)
    {
        state.agents_dirty = true;
        state.agents_touched = true;
        if save_agents_if_changed(app, &edited) {
            state.agents_saved = Some(edited);
            state.agents_dirty = false;
        } else {
            state.agents_draft.set(crate::agents::PAGE, &settings);
            state.agents_dirty = false;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_agents_if_changed(app: &mut SlideApp, settings: &craft::automation::agents::AgentSettings) -> bool {
    if crate::agents::page_state(app).is_none_or(|(saved, ..)| saved == *settings) {
        return true;
    }
    let mut given = serde_json::to_value(settings).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    given.remove("allowAgentControl");
    if let Err(error) = crate::agents::command(app, &serde_json::Value::Object(given)) {
        app.set_status(error);
        return false;
    }
    true
}
