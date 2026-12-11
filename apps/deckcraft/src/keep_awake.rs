//! Keeps the display awake while a slide show runs.
//!
//! During a show nobody touches the keyboard or the mouse for minutes at a time, so without this
//! the system dims the display, starts the screen saver or sleeps in the middle of a talk. While a
//! show is active we hold a "display required" request (macOS: an IOKit power assertion, visible in
//! `pmset -g assertions`; Windows: `SetThreadExecutionState`; Linux: `org.freedesktop.ScreenSaver`
//! inhibit) and drop it when the show ends, its window closes or the app quits. The `keepawake`
//! crate does the system calls (its `unsafe` stays there; the workspace forbids ours). It has no
//! backend for other systems (FreeBSD), where this does nothing.

/// The request, held while [`KeepAwake::sync`] is told a show is running.
#[derive(Default)]
pub struct KeepAwake {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    held: Option<keepawake::KeepAwake>,
    /// The request failed for this show: don't ask again every frame until the show ends.
    failed: bool,
}

impl KeepAwake {
    /// Hold the request while `showing`, release it otherwise. Cheap when nothing changes, so it
    /// runs every frame and catches every way a show starts or ends.
    pub fn sync(&mut self, showing: bool) {
        if !showing {
            self.release();
            return;
        }
        if self.failed {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if self.held.is_none() {
            // keepawake 0.6's Linux backend can panic while it builds the request: when a later step
            // fails, it drops the half-built request, whose Drop unwraps the D-Bus un-inhibit.
            let made = std::panic::catch_unwind(|| {
                keepawake::Builder::default()
                    .display(true)
                    .idle(true)
                    .reason("DeckCraft slide show")
                    .app_name("DeckCraft")
                    .app_reverse_domain("ai.storyteller.deckcraft")
                    .create()
                    .map_err(|e| e.to_string())
            })
            .unwrap_or_else(|_| Err("the system's request failed".into()));
            match made {
                Ok(held) => self.held = Some(held),
                Err(e) => {
                    log::warn!("slide show: can't keep the display awake: {e}");
                    self.failed = true;
                }
            }
        }
    }

    /// Release the request, if held (dropping it ends the assertion or inhibit).
    pub fn release(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(held) = self.held.take() {
            // keepawake 0.6's Linux backend unwraps the D-Bus un-inhibit in its Drop, so a
            // screen-saver service that went away during the show would panic here, at show end or
            // on exit. Contain that: the inhibit goes with the D-Bus connection anyway.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(held))).is_err() {
                log::warn!("slide show: releasing the keep-awake request failed");
            }
        }
        self.failed = false;
    }
}
