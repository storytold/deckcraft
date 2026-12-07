/// The browser-owned connection to the presenter window.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Microphone for Record Slide Show and Record ▸ Audio (cpal on desktop). Without one,
    /// timings and ink are still kept and the audio control is disabled.
    pub mic: Option<Box<dyn deckcraft_media::MicIn>>,
    /// Camera capture for the Cameo live preview (the desktop app injects one); without one the
    /// preview reports that capture is unavailable, as on the web and in tests.
    pub camera_in: Option<Box<dyn deckcraft_media::camera::CameraIn>>,
}
