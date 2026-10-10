/// Hands a prepared PDF to the browser's print dialog.
pub type BrowserPrint = Box<dyn FnMut(&[u8]) -> Result<(), String>>;

/// Browser-owned services.
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Absent on hosts that cannot open the browser print dialog.
    pub browser_print: Option<BrowserPrint>,
}
