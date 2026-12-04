/// The browser-owned connection to the presenter window.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// The displays, read when Set Up Slide Show opens and when a show starts (the desktop app installs it).
    /// `None` from it, or no reader, keeps the last list ([`crate::SlideApp::refresh_displays`]).
    pub displays: Option<Box<dyn Fn() -> Option<crate::displays::Displays>>>,
}
