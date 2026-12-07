/// The browser-owned connection to the presenter window.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Microphone for Record Slide Show and Record ▸ Audio (cpal on desktop). Without one,
    /// timings and ink are still kept and the audio control is disabled.
    pub mic: Option<Box<dyn deckcraft_media::MicIn>>,
    /// Live camera source for the Camera Format tab's preview. Without one the preview reports
    /// that capture is unsupported.
    pub camera: Option<Box<dyn deckcraft_media::camera::CameraSource>>,
    /// Screen capture device (scap on desktop); without one screen recording is unavailable.
    pub screen_in: Option<Box<dyn deckcraft_screen::ScreenIn>>,
}
