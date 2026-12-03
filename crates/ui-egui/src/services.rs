/// The browser-owned connection to the presenter window.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Microphone for Record Slide Show (cpal on desktop). Without one, timings and ink are still kept.
    pub mic: Option<Box<dyn deckcraft_media::MicIn>>,
    /// Screen capture device (scap on desktop); without one screen recording is unavailable.
    pub screen_in: Option<Box<dyn deckcraft_screen::ScreenIn>>,
}
