//! The app's list policy for the framework command palette.

use crate::app::catalog::UI_COMMANDS;
use craft::i18n::Word;
use craft::keymap::CommandRef;
use craft::ui::menu::HelpEntry;
use deckcraft_engine::cmd::needs_arguments;
use serde_json::json;

/// Lists enabled engine commands and UI commands that can run without arguments.
/// A UI command hides an engine row with the same label so file actions open their pickers.
pub(crate) fn palette_entries(session: &crate::Session) -> Vec<HelpEntry> {
    session
        .commands()
        .into_iter()
        .filter(|row| row.enabled && !needs_arguments(row.params) && !UI_COMMANDS.iter().any(|ui| ui.label == row.label))
        .map(|row| HelpEntry::new(CommandRef::new(row.id), Word::plain(row.label)).with_path(row.menu))
        .chain(
            UI_COMMANDS.iter().filter(|row| !needs_arguments(row.params)).map(|row| HelpEntry::new(CommandRef::new(row.id), Word::plain(row.label))),
        )
        .chain([
            HelpEntry::new(CommandRef::with_params("app.language", json!({ "code": "system" })), Word::plain("Interface Language: System")),
            HelpEntry::new(
                CommandRef::with_params("app.language", json!({ "code": "pt-br" })),
                Word::plain("Interface Language: Português (Brasil)"),
            ),
            HelpEntry::new(CommandRef::with_params("app.language", json!({ "code": "en" })), Word::plain("Interface Language: English")),
        ])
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
            if needs_arguments(row.params) {
                if row.id != "app.language" {
                    assert!(!entries.iter().any(|entry| entry.command().id == row.id));
                }
                continue;
            }
            let same: Vec<_> = entries.iter().filter(|entry| entry.label().as_str() == row.label).collect();
            assert_eq!(same.len(), 1, "{}", row.label);
            assert_eq!(same[0].command().id, row.id);
        }
        for row in session.commands() {
            let listed = entries.iter().any(|entry| entry.command().id == row.id);
            if needs_arguments(row.params) || !row.enabled || UI_COMMANDS.iter().any(|ui| ui.label == row.label) {
                assert!(!listed, "{}", row.id);
            }
        }
    }
}
