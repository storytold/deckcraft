use crate::{Session, SlideApp};
use craft::ui::runtime::commands::{AppCatalog, CommandStates};

/// A UI command and its parameter documentation.
#[allow(dead_code)] // P3(shell-w4): sh.A14
pub struct UiCommand {
    /// Command id.
    pub id: &'static str,
    /// Visible command label.
    pub label: &'static str,
    /// Parameter documentation.
    pub params: &'static str,
}

/// The UI commands shared by the app.
#[allow(dead_code)] // P3(shell-w4): sh.A14
pub static UI_COMMANDS: &[UiCommand] = &[];

/// A default app chord bound to a command and its parameters.
#[allow(dead_code)] // P3(shell-w4): sh.A14
pub(crate) struct DefaultChord {
    pub keys: &'static [&'static str],
    pub id: &'static str,
    pub params: &'static str,
    pub label: &'static str,
}

/// The app default chord bindings.
#[allow(dead_code)] // P3(shell-w4): sh.A14
pub(crate) static DEFAULT_CHORDS: &[DefaultChord] = &[];

/// Builds the app command catalogue and its defaults.
#[allow(dead_code)] // P3(shell-w4): sh.A15
pub(crate) fn build(session: &Session, generation: u64) -> Result<AppCatalog, String> {
    let _ = (session, generation);
    todo!("sh.A15")
}

/// Whether an id belongs to an app UI command.
#[allow(dead_code)] // P3(shell-w4): sh.A15
pub fn is_ui_command(id: &str) -> bool {
    let _ = id;
    todo!("sh.A15")
}

/// The edit command corresponding to an app command.
#[allow(dead_code)] // P3(shell-w4): sh.A15
pub(crate) fn edit_command_of(id: &str) -> &str {
    let _ = id;
    todo!("sh.A15")
}

/// Publishes enabled states and the ribbon command states.
#[allow(dead_code)] // P3(shell-w4): sh.A15
pub(crate) fn command_states(app: &mut SlideApp) -> CommandStates {
    let _ = app;
    todo!("sh.A15")
}

/// Commands admitted while no document is open.
#[allow(dead_code)] // P3(shell-w4): sh.A15
pub(crate) const START_SCREEN: &[&str] = &["app.openDialog", "app.palette", "app.preferences", "app.backstage", "file.new"];
