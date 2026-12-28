/// Download a model's files into a directory, reporting `(done, total)` bytes and checking
/// `cancel` between work. The desktop app supplies an HTTPS implementation (ureq); the browser
/// has none and the dialog says so.
pub type ModelDownloadFn = std::sync::Arc<
    dyn Fn(&deckcraft_asr::ModelManifest, &std::path::Path, &mut dyn FnMut(u64, u64), &std::sync::atomic::AtomicBool) -> Result<(), String>
        + Send
        + Sync,
>;

/// The browser-owned connection to the presenter window.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Model download for live subtitles (native hosts only; see [`ModelDownloadFn`]).
    pub download_model: Option<ModelDownloadFn>,
}
