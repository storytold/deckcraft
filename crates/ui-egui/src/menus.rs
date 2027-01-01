//! The app's list policy for the framework command palette.

use crate::app::catalog::UI_COMMANDS;
use craft::keymap::CommandRef;
use craft::ui::menu::HelpEntry;
use deckcraft_engine::cmd::needs_arguments;

/// UI commands the palette leaves out: run with `{}` they only report a setting. Interface
/// Language is picked in Preferences…, which the palette lists.
const PALETTE_HIDDEN: &[&str] = &["app.language"];

/// Engine commands the palette leaves out: automation and inspection queries that return raw JSON
/// or bytes instead of acting in the UI. They stay registered for the CLI and MCP server.
const PALETTE_HIDDEN_ENGINE: &[&str] = &[
    "commands.list",
    "document.inspect",
    "file.list",
    "file.recovery.list",
    "file.render",
    "file.saveBytes",
    "file.templates",
    "slide.actions",
    "slide.inspect",
];

/// A palette entry shown in the interface language and found by that label or the English one.
fn entry(id: &'static str, label: &'static str) -> HelpEntry {
    let shown = crate::i18n::t(label);
    let entry = HelpEntry::new(CommandRef::new(id), shown);
    if shown == label { entry } else { entry.with_english(label) }
}

/// Lists enabled engine commands and UI commands that can run without arguments.
/// A UI command hides an engine row with the same label so file actions open their pickers.
/// Built each frame the palette is open, so labels follow the interface language.
pub(crate) fn palette_entries(session: &crate::Session) -> Vec<HelpEntry> {
    session
        .commands()
        .into_iter()
        .filter(|row| {
            row.enabled
                && !needs_arguments(row.params)
                && !PALETTE_HIDDEN_ENGINE.contains(&row.id)
                && !UI_COMMANDS.iter().any(|ui| ui.label == row.label)
        })
        .map(|row| entry(row.id, row.label).with_path(row.menu.iter().map(|segment| crate::i18n::t(segment))))
        .chain(UI_COMMANDS.iter().filter(|row| !needs_arguments(row.params) && !PALETTE_HIDDEN.contains(&row.id)).map(|row| entry(row.id, row.label)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_has_one_export_entry_that_opens_the_dialog() {
        let session = deckcraft_engine::Session::with_new();
        let entries = palette_entries(&session);
        let export = UI_COMMANDS.iter().find(|row| row.id == "app.exportDialog").unwrap();
        let exports: Vec<_> = entries.iter().filter(|entry| entry.label().as_str() == export.label).collect();
        assert_eq!(exports.len(), 1);
        assert_eq!(exports[0].command().id, export.id);
        for row in UI_COMMANDS {
            if needs_arguments(row.params) || PALETTE_HIDDEN.contains(&row.id) {
                assert!(!entries.iter().any(|entry| entry.command().id == row.id));
                continue;
            }
            let same: Vec<_> = entries.iter().filter(|entry| entry.label().as_str() == row.label).collect();
            assert_eq!(same.len(), 1, "{}", row.label);
            assert_eq!(same[0].command().id, row.id);
        }
        for row in session.commands() {
            let listed = entries.iter().any(|entry| entry.command().id == row.id);
            if needs_arguments(row.params)
                || !row.enabled
                || PALETTE_HIDDEN_ENGINE.contains(&row.id)
                || UI_COMMANDS.iter().any(|ui| ui.label == row.label)
            {
                assert!(!listed, "{}", row.id);
            }
        }
    }

    /// Interface Language only reported the setting when the palette ran it, so choosing it did
    /// nothing; the language is picked in Preferences….
    #[test]
    fn palette_offers_preferences_rather_than_the_language_query() {
        let session = deckcraft_engine::Session::with_new();
        let entries = palette_entries(&session);
        assert!(entries.iter().all(|entry| entry.command().id != "app.language"));
        assert!(entries.iter().any(|entry| entry.command().id == "app.preferences"));
    }

    /// Internal inspection and render queries stay registered for CLI/MCP callers, but do not
    /// clutter the user-facing Command Palette.
    #[test]
    fn palette_hides_internal_debug_commands_but_engine_keeps_them() {
        let mut session = deckcraft_engine::Session::with_new();
        let entries = palette_entries(&session);
        for id in ["file.render", "slide.inspect", "slide.actions", "document.inspect", "commands.list"] {
            assert!(entries.iter().all(|entry| entry.command().id != id), "{id} should be hidden from the palette");
            assert!(session.commands().iter().any(|row| row.id == id), "{id} must stay registered in the engine");
        }
        assert!(session.execute("file.render", &serde_json::json!({})).is_ok());
        assert!(session.execute("slide.inspect", &serde_json::json!({})).is_ok());
        assert!(session.execute("slide.actions", &serde_json::json!({})).is_ok());
    }
}
