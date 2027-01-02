use std::collections::BTreeMap;

use crate::{Session, SlideApp};
use craft::keymap::{Binding, CommandDef, CommandRef, Scope};
use craft::ui::runtime::commands::{AppCatalog, CommandState, CommandStates};
use serde_json::Value;

/// A UI command and its parameter documentation.
pub struct UiCommand {
    /// Command id.
    pub id: &'static str,
    /// Visible command label.
    pub label: &'static str,
    /// Parameter documentation.
    pub params: &'static str,
}

/// The UI commands shared by the app.
pub static UI_COMMANDS: &[UiCommand] = &[
    UiCommand { id: "view.normal", label: "Normal", params: "{}" },
    UiCommand { id: "view.outline", label: "Outline View", params: "{}" },
    UiCommand { id: "view.sorter", label: "Slide Sorter", params: "{}" },
    UiCommand { id: "view.notesPage", label: "Notes Page", params: "{}" },
    UiCommand { id: "view.reading", label: "Reading View", params: "{}" },
    UiCommand { id: "view.notes", label: "Notes", params: "{on?: bool}" },
    UiCommand { id: "view.ruler", label: "Ruler", params: "{on?: bool}" },
    UiCommand { id: "view.gridlines", label: "Gridlines", params: "{on?: bool}" },
    UiCommand { id: "view.guides", label: "Guides", params: "{on?: bool}" },
    UiCommand {
        id: "view.gridOptions",
        label: "Grid Options…",
        params: "{spacing?: pt, snap?: bool, smartGuides?: bool, gridlines?: bool, guides?: bool}",
    },
    UiCommand { id: "view.zoomIn", label: "Zoom In", params: "{}" },
    UiCommand { id: "view.zoomOut", label: "Zoom Out", params: "{}" },
    UiCommand { id: "view.zoom", label: "Set Zoom", params: "{percent}" },
    UiCommand { id: "view.zoomDialog", label: "Zoom…", params: "{}" },
    UiCommand { id: "view.fit", label: "Fit to Window", params: "{}" },
    UiCommand { id: "view.pane", label: "Task Pane", params: "{pane: format|animation|selection|comments|designer|background|smartart|null}" },
    UiCommand { id: "review.thesaurusPane", label: "Thesaurus", params: "{word?}: open the Thesaurus pane on the selected word" },
    UiCommand { id: "view.tab", label: "Ribbon Tab", params: "{tab}" },
    UiCommand { id: "view.collapseRibbon", label: "Collapse the Ribbon", params: "{}" },
    UiCommand { id: "view.dark", label: "Dark Mode", params: "{on?: bool}" },
    UiCommand { id: "view.grayscale", label: "Grayscale", params: "{on?: bool}" },
    UiCommand { id: "view.fullscreen", label: "Full Screen", params: "{}" },
    UiCommand { id: "view.newWindow", label: "New Window", params: "{on?: bool, slide?: index, delta?: int}" },
    UiCommand { id: "show.start", label: "Slide Show", params: "{from?: index, custom?: name, rehearse?: bool}" },
    UiCommand {
        id: "show.presenter",
        label: "Presenter View",
        params: "{on?: bool} → {on, window} (presenter view appears in a separate window beside the show; the browser draws it inside the page only when no presenter popup link is installed)",
    },
    UiCommand { id: "show.keepCursor", label: "Keep Mouse Cursor Visible", params: "{on?: bool}" },
    UiCommand { id: "show.end", label: "End Show", params: "{}" },
    UiCommand { id: "animation.preview", label: "Preview Animations", params: "{on?: bool, from?: effect index}" },
    UiCommand { id: "app.home", label: "Home", params: "{on?}" },
    UiCommand { id: "app.backstage", label: "File", params: "{page?: home|new|open|info|saveAs|print|export|about, on?: bool, keyboard?: bool}" },
    UiCommand { id: "app.closePresentation", label: "Close", params: "{}" },
    UiCommand {
        id: "app.print",
        label: "Print",
        params: "{layout?, perPage?, slides?, includeHidden?, frame?, paper?: letter|a4|legal|a3, orientation?: portrait|landscape}",
    },
    UiCommand { id: "app.about", label: "About DeckCraft", params: "{}" },
    UiCommand { id: "app.checkUpdates", label: "Check for Updates…", params: "{}" },
    UiCommand { id: "app.palette", label: "Command Palette", params: "{}" },
    UiCommand { id: "app.preferences", label: "Preferences…", params: "{}" },
    UiCommand { id: "app.language", label: "Interface Language", params: "{language?: auto|en|de|fr|es} → {language, current, available}" },
    UiCommand { id: "app.openDialog", label: "Open…", params: "{purpose?}" },
    UiCommand { id: "app.forgetRecent", label: "Remove from Recent", params: "{path} → {recent: [paths]}" },
    UiCommand { id: "app.insertPictureDialog", label: "Picture from File…", params: "{}" },
    UiCommand { id: "app.smartArtPictureDialog", label: "Insert Picture in Diagram…", params: "{id?, index}" },
    UiCommand { id: "app.changePictureDialog", label: "Change Picture…", params: "{}" },
    UiCommand { id: "app.insertAudioDialog", label: "Audio from File…", params: "{}" },
    UiCommand { id: "app.reuseSlidesDialog", label: "Reuse Slides…", params: "{keepFormatting?: bool, path?: string}" },
    UiCommand { id: "app.insertVideoDialog", label: "Video from File…", params: "{}" },
    UiCommand { id: "app.saveAsDialog", label: "Save As…", params: "{}" },
    UiCommand { id: "app.exportDialog", label: "Export…", params: "{}" },
    UiCommand { id: "app.browseThemeDialog", label: "Browse for Themes…", params: "{}" },
    UiCommand { id: "app.compareDialog", label: "Compare…", params: "{}" },
    UiCommand { id: "app.dialog", label: "Open Dialog", params: "{id}" },
    UiCommand { id: "app.pasteSpecial", label: "Paste Special…", params: "{}" },
    UiCommand {
        id: "app.qat",
        label: "Quick Access Toolbar",
        params: "{add: command id, params?, label?, icon?} | {remove: id, params?} | {reset: true} → [buttons]",
    },
    UiCommand { id: "app.find", label: "Find…", params: "{}" },
    UiCommand { id: "app.replace", label: "Replace…", params: "{}" },
    UiCommand { id: "app.links", label: "Community Links", params: "{}" },
    UiCommand { id: "tool.set", label: "Tool", params: "{kind: select|shape|textBox|ink, preset?, mode?, color?, width?, toggle?: bool}" },
    UiCommand { id: "view.handoutPerPage", label: "Slides per Handout Page", params: "{n: 1|2|3|4|6|9}" },
];

/// A default app chord bound to a command and its parameters.
pub(crate) struct DefaultChord {
    /// Chords that run this reference.
    pub keys: &'static [&'static str],
    /// Command id.
    pub id: &'static str,
    /// JSON parameters, or empty for a bare command.
    pub params: &'static str,
    /// Visible command label.
    pub label: &'static str,
}

/// The app default chord bindings.
pub(crate) static DEFAULT_CHORDS: &[DefaultChord] = &[
    DefaultChord { keys: &["F5", "Cmd+Shift+Enter"], id: "show.start", params: "", label: "Slide Show" },
    DefaultChord { keys: &["Shift+F5", "Cmd+Enter"], id: "show.fromCurrent", params: "", label: "Play from Current Slide" },
    DefaultChord { keys: &["Cmd+S"], id: "file.save", params: "", label: "Save" },
    DefaultChord { keys: &["Cmd+Shift+S"], id: "app.saveAsDialog", params: "", label: "Save As…" },
    DefaultChord { keys: &["Alt+F"], id: "app.backstage", params: r#"{"page":"home","keyboard":true}"#, label: "File" },
    DefaultChord { keys: &["Cmd+P"], id: "app.backstage", params: r#"{"page":"print"}"#, label: "Print" },
    DefaultChord { keys: &["Cmd+W"], id: "app.closePresentation", params: "", label: "Close" },
    DefaultChord { keys: &["Cmd+O"], id: "app.openDialog", params: "", label: "Open…" },
    DefaultChord { keys: &["Cmd+Alt+V"], id: "app.pasteSpecial", params: "", label: "Paste Special…" },
    DefaultChord { keys: &["Cmd+Shift+P"], id: "app.palette", params: "", label: "Command Palette" },
    DefaultChord { keys: &["Cmd+,"], id: "app.preferences", params: "", label: "Preferences…" },
    DefaultChord { keys: &["Cmd+=", "Cmd+Plus"], id: "view.zoomIn", params: "", label: "Zoom In" },
    DefaultChord { keys: &["Cmd+-"], id: "view.zoomOut", params: "", label: "Zoom Out" },
    DefaultChord { keys: &["Cmd+0"], id: "view.fit", params: "", label: "Fit to Window" },
    DefaultChord { keys: &["Cmd+F1"], id: "view.collapseRibbon", params: "", label: "Collapse the Ribbon" },
    DefaultChord { keys: &["Shift+F9"], id: "view.gridlines", params: "", label: "Gridlines" },
    DefaultChord { keys: &["Alt+F9"], id: "view.guides", params: "", label: "Guides" },
    DefaultChord { keys: &["Cmd+K"], id: "app.dialog", params: r#"{"id":"hyperlink"}"#, label: "Hyperlink…" },
    DefaultChord { keys: &["Cmd+F"], id: "app.find", params: "", label: "Find…" },
    DefaultChord { keys: &["Cmd+H"], id: "app.replace", params: "", label: "Replace…" },
    DefaultChord { keys: &["Shift+F7"], id: "review.thesaurusPane", params: "", label: "Thesaurus" },
    // Only on macOS: off macOS Ctrl folds into Cmd and would collide with Cmd+F (Find…).
    #[cfg(target_os = "macos")]
    DefaultChord { keys: &["Ctrl+Cmd+F"], id: "view.fullscreen", params: "", label: "Full Screen" },
];

/// Chords that mean something else while slide text is edited, in the canvas editor's scope: Ctrl+] and Ctrl+[ grow
/// and shrink the font there, as Ctrl+Shift+> and < do, where they arrange the shape elsewhere.
const TEXT_EDITING_CHORDS: &[(&str, &str)] = &[("format.grow", "textEditor: Cmd+]"), ("format.shrink", "textEditor: Cmd+[")];

// The framework owns these ids; the engine keeps its command vocabulary.
const EDIT_IDS: &[(&str, &str)] = &[
    ("edit.cut", "edit.cut"),
    ("edit.copy", "edit.copy"),
    ("edit.paste", "edit.paste"),
    ("edit.select_all", "edit.selectAll"),
    ("edit.undo", "edit.undo"),
    ("edit.redo", "edit.redo"),
    ("edit.delete", "edit.delete"),
];

fn framework_id_of(id: &str) -> &str {
    EDIT_IDS.iter().find(|(_, engine)| *engine == id).map_or(id, |(framework, _)| *framework)
}

fn merge(defs: &mut BTreeMap<String, CommandDef>, def: CommandDef) {
    use std::collections::btree_map::Entry;
    match defs.entry(def.command.key()) {
        Entry::Vacant(entry) => {
            entry.insert(def);
        }
        Entry::Occupied(mut entry) => {
            let held = entry.get_mut();
            for binding in def.defaults {
                if !held.defaults.contains(&binding) {
                    held.defaults.push(binding);
                }
            }
            if held.paths.is_empty() {
                held.paths = def.paths;
            }
        }
    }
}

/// Builds the app command catalogue and its defaults.
pub(crate) fn build(session: &Session, generation: u64) -> Result<AppCatalog, String> {
    let mut defs = BTreeMap::new();
    for row in UI_COMMANDS {
        // `ShowCommands::End` already owns `show.end` in the `show` scope.
        if row.id == "show.end" {
            continue;
        }
        merge(&mut defs, CommandDef::new(CommandRef::new(row.id), row.label, Scope::app()));
    }
    let mut taken = Vec::new();
    for row in DEFAULT_CHORDS {
        let params =
            if row.params.is_empty() { Value::Null } else { serde_json::from_str(row.params).map_err(|e| format!("{} parameters: {e}", row.id))? };
        let mut def = CommandDef::new(CommandRef::with_params(row.id, params), row.label, Scope::app());
        for key in row.keys {
            let binding = Binding::parse(key).map_err(|e| format!("{} binding: {e}", row.id))?;
            taken.push(binding.clone());
            def = def.with_default(binding);
        }
        merge(&mut defs, def);
    }
    let mut replacements = Vec::new();
    for row in session.commands() {
        let id = framework_id_of(row.id);
        let mut def = CommandDef::new(CommandRef::new(row.id), row.label, Scope::app()).with_path(row.menu.iter().map(|s| s.to_string()).collect());
        if let Some(key) = row.shortcut {
            let binding = Binding::parse(key).map_err(|e| format!("{} binding: {e}", row.id))?;
            if !taken.contains(&binding) {
                def.defaults.push(binding);
            }
        }
        for (_, key) in TEXT_EDITING_CHORDS.iter().filter(|(id, _)| *id == row.id) {
            def.defaults.push(Binding::parse(key).map_err(|e| format!("{} binding: {e}", row.id))?);
        }
        if EDIT_IDS.iter().any(|(framework, _)| *framework == id) {
            replacements.push((id.to_string(), def.defaults.clone()));
            if id == row.id {
                continue;
            }
            def.defaults.clear();
        }
        merge(&mut defs, def);
    }
    let mut catalog = AppCatalog::new(defs.into_values().collect(), generation).map_err(|e| e.to_string())?;
    for (id, bindings) in replacements {
        catalog = catalog.replace_defaults(id, bindings);
    }
    use craft::ui::runtime::commands::CommandSet as _;
    // The document editor opens the app's Font dialog; there is no Character pane.
    catalog = catalog.replace_defaults("textEditor.character_panel", Vec::new());
    // Clear framework bindings DeckCraft doesn't handle (Shift+F3 belongs to format.case).
    for def in craft::ui::canvas::OpacityDigit::defs().map_err(|e| e.to_string())? {
        catalog = catalog.replace_defaults(def.command.id, Vec::new());
    }
    for def in craft::text::ui::find::FindStep::defs().map_err(|e| e.to_string())? {
        catalog = catalog.replace_defaults(def.command.id, Vec::new());
    }
    Ok(catalog)
}

/// Whether an id belongs to an app UI command.
pub fn is_ui_command(id: &str) -> bool {
    UI_COMMANDS.iter().any(|row| row.id == id)
}

/// The engine id corresponding to a framework edit command.
pub(crate) fn edit_command_of(id: &str) -> &str {
    EDIT_IDS.iter().find(|(framework, _)| *framework == id).map_or(id, |(_, engine)| *engine)
}

/// Publishes enabled states and the ribbon command states.
pub(crate) fn command_states(app: &mut SlideApp) -> CommandStates {
    let mut states = CommandStates::new();
    let has_document = app.session.active().is_some();
    for row in app.session.commands() {
        let state = CommandState::new().enabled(row.enabled);
        states.set(CommandRef::new(row.id), state.clone());
        if framework_id_of(row.id) != row.id {
            states.set(CommandRef::new(framework_id_of(row.id)), state);
        }
    }
    for row in UI_COMMANDS {
        // The ribbon publisher owns these rows, including their enabled state.
        if matches!(row.id, "app.find" | "show.start") {
            continue;
        }
        states.set(CommandRef::new(row.id), CommandState::new().enabled(has_document || START_SCREEN.contains(&row.id)));
    }
    for def in app.catalog.defs() {
        if def.command.key_text().as_ref() == def.command.id.as_str() {
            continue;
        }
        let enabled = if def.command.id == "app.backstage" {
            has_document
                || def
                    .command
                    .params
                    .get("page")
                    .and_then(Value::as_str)
                    .and_then(crate::backstage::Page::parse)
                    .is_some_and(|page| !page.needs_doc())
        } else {
            has_document || START_SCREEN.contains(&def.command.id.as_str())
        };
        states.set(def.command.clone(), CommandState::new().enabled(enabled));
    }
    crate::ribbon::states::publish(app, &mut states);
    translate_labels(app, &mut states);
    states
}

/// Gives every catalogue command its label in the interface language for this frame. The catalogue keeps the
/// English labels (its ids and the palette's search use them), so a language switch shows at once.
fn translate_labels(app: &SlideApp, states: &mut CommandStates) {
    if crate::i18n::current() == crate::i18n::Lang::EN {
        return;
    }
    for def in app.catalog.defs() {
        let shown = crate::i18n::t_flat(&def.label);
        if shown == def.label {
            continue;
        }
        let state = states.get(&def.command).cloned().unwrap_or_else(CommandState::new);
        states.set(def.command.clone(), state.title(shown));
    }
    let commands = app.session.commands();
    for &(framework, engine) in EDIT_IDS {
        if framework != engine {
            continue;
        }
        if let Some(row) = commands.iter().find(|r| r.id == engine) {
            let shown = crate::i18n::t_flat(row.label);
            if shown != row.label {
                let cmd = CommandRef::new(framework);
                let state = states.get(&cmd).cloned().unwrap_or_else(CommandState::new);
                states.set(cmd, state.title(shown));
            }
        }
    }
}

/// Commands admitted while no document is open.
pub(crate) const START_SCREEN: &[&str] = &["app.openDialog", "app.palette", "app.preferences", "app.backstage", "file.new", "view.fullscreen"];

#[cfg(test)]
mod tests {
    use super::*;
    use craft::ui::runtime::commands::CommandSet as _;

    #[test]
    fn no_shadowed_edit_or_show_end_defs() {
        let session = Session::with_new();
        let catalog = build(&session, 1).expect("catalogue builds");
        for id in ["edit.copy", "edit.cut", "edit.delete", "edit.paste", "edit.redo", "edit.undo", "show.end"] {
            assert!(!catalog.defs().iter().any(|def| def.command.id == id), "{id} should not shadow framework def");
        }
        assert!(is_ui_command("show.end"));
        let select_all = catalog.defs().iter().find(|def| def.command.id == "edit.selectAll").expect("edit.selectAll kept");
        assert!(select_all.defaults.is_empty());
    }

    #[test]
    fn clears_opacity_digit_and_find_step_via_framework_keymap() {
        let session = Session::with_new();
        let catalog = build(&session, 1).expect("catalogue builds");
        let opacity = craft::ui::canvas::OpacityDigit::defs().expect("OpacityDigit defs");
        let find_step = craft::text::ui::find::FindStep::defs().expect("FindStep defs");
        assert_eq!(opacity.len(), 20);
        assert_eq!(find_step.len(), 2);
        let mut h = crate::test_harness::harness(session, crate::Services::default());
        h.state_mut().catalog = catalog;
        h.run_steps(2);
        for def in opacity.into_iter().chain(find_step) {
            let id = def.command.id.clone();
            let resolved = craft::ui::runtime::commands::resolve(&h.ctx, def.command);
            assert!(resolved.chord.is_none(), "{id} still has chord {:?}", resolved.chord);
        }
    }
}
