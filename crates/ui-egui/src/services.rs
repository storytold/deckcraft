/// Starts a browser download without reporting it as a durable save.
pub type ProviderDownload = Box<dyn Fn(&str, &[u8]) -> Result<(), String>>;

/// Optional app-specific services supplied by the browser shell.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Optional web file capability; no provider is registered by default.
    pub file_providers: Option<crate::file_providers::Host>,
    /// A device copy, separate from provider persistence or acknowledgement.
    pub provider_download: Option<ProviderDownload>,
}
