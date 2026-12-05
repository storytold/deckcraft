/// The browser-owned connection to the presenter window.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Show the system font panel on the selection's font (family, size, bold, italic), instead of
    /// the Font dialog. The host formats the selection with what the user picks there.
    pub show_fonts: Option<Box<dyn Fn(&str, f64, bool, bool)>>,
}
