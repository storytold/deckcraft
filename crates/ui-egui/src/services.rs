use std::sync::{Arc, Mutex};

/// Thread-safe queue of asynchronous status messages pushed from background browser tasks.
#[derive(Clone, Default)]
pub struct StatusInbox(Arc<Mutex<Vec<String>>>);

impl StatusInbox {
    /// Enqueue a status message to be displayed on the next frame.
    pub fn push(&self, msg: impl Into<String>) {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(msg.into());
    }

    /// Drain all queued status messages in FIFO order.
    pub fn drain(&self) -> Vec<String> {
        let mut guard = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }
}

/// Platform and browser-owned hooks supplied to [`crate::SlideApp`].
#[derive(Default)]
pub struct Services {
    /// Presenter popup link; absent on native hosts.
    pub presenter: Option<Box<dyn craft::web_host::link::WindowLink>>,
    /// Persist newly installed runtime font bytes (for example into browser IndexedDB).
    pub store_font: Option<Box<dyn Fn(&str, Vec<u8>)>>,
    /// Explicitly request OS-installed local fonts (triggered by user click on the web).
    pub load_system_fonts: Option<Box<dyn Fn()>>,
    /// Status messages pushed asynchronously by background web tasks.
    pub status_inbox: StatusInbox,
    /// Browser preferred BCP-47 language tag detected by the web shell.
    pub browser_language: Option<String>,
}
