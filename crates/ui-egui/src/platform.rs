//! Entry-point choices are handed to the window together so construction installs a single host and runtime.

/// Everything an entry point chooses for its platform, handed to the app in one value.
pub struct Platform {
    /// The runtime installation specification.
    pub install: craft::ui::runtime::InstallSpec,
    /// The app host services.
    pub host: craft::host::Host,
    /// The settings store location.
    pub settings: craft::settings::Location,
    /// The operating system file intake.
    pub intake: Option<craft::platform::open::FileIntake>,
    /// The platform audio output.
    pub audio_out: Option<Box<dyn deckcraft_media::AudioOut>>,
    /// The platform microphone (Record Slide Show's narration).
    pub mic: Option<Box<dyn deckcraft_media::MicIn>>,
    /// The platform screen-capture device (screen recording).
    pub screen_in: Option<Box<dyn deckcraft_screen::ScreenIn>>,
    /// The automation control channel.
    pub control: Option<craft::automation::control::ControlChannel>,
    /// The platform window frame policy.
    pub frame: craft::window::policy::Frame,
    /// The entry point exit work, run once.
    pub at_exit: Option<Box<dyn FnOnce()>>,
}
