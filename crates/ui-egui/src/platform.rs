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
    /// Microphone and camera devices supplied by the host for Record and Camera Format.
    pub services: crate::Services,
    /// Camera-background segmentation: model state, install/download and the cached-matte
    /// processor. The desktop app supplies the RTen service; the web build leaves it `None`.
    pub matte: Option<Box<dyn deckcraft_matte::MatteService>>,
    /// The automation control channel.
    pub control: Option<craft::automation::control::ControlChannel>,
    /// The platform window frame policy.
    pub frame: craft::window::policy::Frame,
    /// The entry point exit work, run once.
    pub at_exit: Option<Box<dyn FnOnce()>>,
}
