//! Keeps the display awake while a slide show runs.
//!
//! During a show nobody touches the keyboard or the mouse for minutes at a time, so without this
//! the system dims the display, starts the screen saver or sleeps in the middle of a talk. While a
//! show is active we hold a "display required" request (macOS: an IOKit power assertion, visible in
//! `pmset -g assertions`; Windows: `SetThreadExecutionState`; Linux: `org.freedesktop.ScreenSaver`
//! inhibit) and drop it when the show ends, its window closes or the app quits. The `keepawake`
//! crate does the system calls (its `unsafe` stays there; the workspace forbids ours). It has no
//! backend for other systems (FreeBSD), where this does nothing.
//!
//! The request is made and dropped on a thread of its own: on Linux it is a D-Bus call, and a
//! screen-saver service that doesn't answer must not hold up the show's frames.

use std::sync::mpsc::{Receiver, Sender, channel};

/// What the worker is told: hold the request for this show, or (`None`) release it.
type Wanted = Option<u64>;

/// The request, held while [`KeepAwake::sync`] is told a show is running.
pub struct KeepAwake {
    /// The show last sent to the worker. Only a change is sent, so a request that failed is not
    /// tried again every frame, but a new show (even one replacing this one) tries again.
    wanted: Wanted,
    worker: Option<Sender<Wanted>>,
    start: fn() -> Option<Sender<Wanted>>,
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self { wanted: None, worker: None, start: || start_worker(acquire) }
    }
}

impl KeepAwake {
    /// Hold the request while `show` (the running show's identity) is set, release it otherwise.
    /// Cheap when nothing changes, so it runs every frame and catches every way a show starts or
    /// ends.
    pub fn sync(&mut self, show: Option<u64>) {
        if show == self.wanted {
            return;
        }
        self.wanted = show;
        if self.worker.is_none() {
            if show.is_none() {
                return;
            }
            self.worker = (self.start)();
        }
        if let Some(worker) = &self.worker
            && worker.send(show).is_err()
        {
            self.worker = None;
        }
    }

    /// Release the request, if held.
    pub fn release(&mut self) {
        self.sync(None);
    }
}

/// Start the thread that makes and drops the request, or log why it can't start.
fn start_worker<H: 'static>(acquire: fn() -> Result<H, String>) -> Option<Sender<Wanted>> {
    let (tx, rx) = channel();
    match std::thread::Builder::new().name("keep-awake".into()).spawn(move || serve(&rx, acquire)) {
        Ok(_) => Some(tx),
        Err(e) => {
            log::warn!("slide show: can't keep the display awake: {e}");
            None
        }
    }
}

/// The worker: hold a request while the last message names a show, drop it on `None`. Runs until
/// the [`KeepAwake`] goes, and drops the request then too.
fn serve<H>(rx: &Receiver<Wanted>, mut acquire: impl FnMut() -> Result<H, String>) {
    let mut held: Option<H> = None;
    while let Ok(wanted) = rx.recv() {
        match wanted {
            Some(_) if held.is_none() => match acquire() {
                Ok(h) => held = Some(h),
                Err(e) => log::warn!("slide show: can't keep the display awake: {e}"),
            },
            Some(_) => {}
            None => release(held.take()),
        }
    }
    release(held);
}

fn release<H>(held: Option<H>) {
    let Some(held) = held else { return };
    // keepawake 0.6's Linux backend unwraps the D-Bus un-inhibit in its Drop, so a screen-saver
    // service that went away during the show would panic here. Contain that: the inhibit goes with
    // the D-Bus connection anyway.
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(held))).is_err() {
        log::warn!("slide show: releasing the keep-awake request failed");
    }
}

/// Make the system's request.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn acquire() -> Result<keepawake::KeepAwake, String> {
    // keepawake 0.6's Linux backend can panic while it builds the request: when a later step
    // fails, it drops the half-built request, whose Drop unwraps the D-Bus un-inhibit.
    std::panic::catch_unwind(|| {
        keepawake::Builder::default()
            .display(true)
            .idle(true)
            .reason("DeckCraft slide show")
            .app_name("DeckCraft")
            .app_reverse_domain("ai.storyteller.deckcraft")
            .create()
            .map_err(|e| e.to_string())
    })
    .unwrap_or_else(|_| Err("the system's request failed".into()))
}

/// No backend here: nothing to hold.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn acquire() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// What the fake system saw, in order.
    static EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static ASKED: Mutex<u32> = Mutex::new(0);

    struct Held;
    impl Drop for Held {
        fn drop(&mut self) {
            EVENTS.lock().unwrap().push("released");
        }
    }

    /// Fails the first request, grants the rest.
    fn fake() -> Result<Held, String> {
        let mut asked = ASKED.lock().unwrap();
        *asked += 1;
        if *asked == 1 {
            EVENTS.lock().unwrap().push("failed");
            Err("no service".into())
        } else {
            EVENTS.lock().unwrap().push("held");
            Ok(Held)
        }
    }

    fn settle(want: usize) -> Vec<&'static str> {
        for _ in 0..200 {
            let events = EVENTS.lock().unwrap().clone();
            if events.len() >= want {
                return events;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        EVENTS.lock().unwrap().clone()
    }

    #[test]
    fn a_failed_request_is_tried_again_only_for_a_new_show() {
        let mut k = KeepAwake { wanted: None, worker: None, start: || start_worker(fake) };
        k.sync(None);
        assert!(k.worker.is_none(), "no thread until a show runs");
        for _ in 0..5 {
            k.sync(Some(1));
        }
        assert_eq!(settle(1), ["failed"], "one try per show, not one per frame");
        // show.start replaces the show without ending it first: the new show tries again.
        k.sync(Some(2));
        assert_eq!(settle(2), ["failed", "held"]);
        k.sync(Some(3));
        k.sync(None);
        assert_eq!(settle(3), ["failed", "held", "released"], "one request across shows, dropped at the end");
        k.sync(Some(4));
        drop(k);
        assert_eq!(settle(5), ["failed", "held", "released", "held", "released"], "dropped when the app goes too");
    }
}
