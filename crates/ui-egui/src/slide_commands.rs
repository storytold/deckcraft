//! Commands of the slide list: the thumbnail pane and the Slide Sorter put their views in the
//! `slides` scope, so these bindings hold while the list has the keyboard and nowhere else.
//! Delete is the framework's [`EditCommands::Delete`]; a duplicate of the slides is not in the
//! library, since the canvas duplicates shapes.

use craft::ui::runtime::commands::CommandScope;

/// The scope of a slide list view.
pub(crate) const SLIDES_SCOPE: CommandScope = CommandScope::new("slides");

/// Commands the slide lists resolve themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, craft::ui::contract::CommandSet)]
#[command(prefix = "slides", scope = "slides")]
pub(crate) enum SlideCommands {
    /// Duplicate the selected slides, as PowerPoint does in the thumbnail pane.
    #[command(label = "Duplicate Slides", default = "Cmd+D")]
    Duplicate,
}
