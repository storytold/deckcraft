//! Open dialogs that don't freeze the window (#2040).
//!
//! The blocking `rfd::FileDialog` ran on the UI thread from inside the frame: on Linux the
//! xdg-desktop-portal call held the event loop until the dialog closed, so GNOME marked the window
//! as not responding, and with no parent window the dialog could open behind DeckCraft. Now the
//! app's request ([`Services::open_dialog`]) is queued; the frame, which has the window, builds an
//! `rfd::AsyncFileDialog` parented to it, and a background thread waits for the answer, hands it
//! to the app and wakes the UI. Same approach as WordCraft (storytold/wordcraft#94).
//!
//! [`Services::open_dialog`]: deckcraft_ui_egui::Services::open_dialog

use std::pin::Pin;
use std::sync::mpsc::{Receiver, Sender, channel};

use deckcraft_ui_egui::OpenDialogFn;

/// The purpose the app asked for, with the channel its answer goes back through.
type Request = (String, Sender<Option<String>>);

/// A picker's answer, waited for off the UI thread.
type Picking = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;

/// Shows the dialogs the app queued; lives in the eframe app, which has the window.
pub struct Launcher {
    queue: Receiver<Request>,
    ctx: egui::Context,
}

/// The [`Services::open_dialog`](deckcraft_ui_egui::Services::open_dialog) hook and the launcher
/// that shows what it queues.
pub fn hook(ctx: &egui::Context) -> (OpenDialogFn, Launcher) {
    let (queue_tx, queue) = channel::<Request>();
    let hook: OpenDialogFn = Box::new(move |purpose: &str| {
        let (answer, rx) = channel();
        // If the launcher is gone, the dropped answer reads as a cancel in the app.
        let _ = queue_tx.send((purpose.to_string(), answer));
        rx
    });
    (hook, Launcher { queue, ctx: ctx.clone() })
}

impl Launcher {
    /// Show the queued dialogs with the window as their parent, so the portal (or the system)
    /// keeps them on top of it. Call after every pass that may ask for one.
    pub fn show(&self, parent: &eframe::Frame) {
        while let Ok((purpose, answer)) = self.queue.try_recv() {
            // Built here, on the UI thread: macOS shows the panel as a sheet on the window now.
            let picking: Picking = Box::pin(dialog(&purpose).set_parent(parent).pick_file());
            let ctx = self.ctx.clone();
            let waiting = std::thread::Builder::new().name("file dialog".into()).spawn(move || finish_pick(picking, answer, &ctx));
            // The answer's sender went with the closure, so the app sees the dialog as cancelled.
            if let Err(e) = waiting {
                log::error!("couldn't wait for the file dialog: {e}");
            }
        }
    }
}

/// Wait off the UI thread and deliver exactly one answer, including a quick cancellation.
fn finish_pick(picking: Picking, answer: Sender<Option<String>>, ctx: &egui::Context) {
    // rfd reports both cancellation and backend failure as None. Without a distinct failure
    // signal, even an immediate answer must cancel rather than reopen.
    let picked = pollster::block_on(picking);
    let _ = answer.send(picked.map(|f| f.path().to_string_lossy().to_string()));
    ctx.request_repaint();
}

/// An open dialog for `purpose`, offering its file types.
fn dialog(purpose: &str) -> rfd::AsyncFileDialog {
    open_filters(purpose).iter().fold(rfd::AsyncFileDialog::new(), |d, (name, ext)| d.add_filter(*name, ext))
}

/// The file types an open dialog offers for `purpose`, first filter selected.
pub fn open_filters(purpose: &str) -> &'static [(&'static str, &'static [&'static str])] {
    match purpose {
        "picture" => &[("Pictures", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"])],
        "audio" => {
            &[("Audio", &["wav", "mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "aif", "aiff", "aifc", "caf", "wma", "weba", "mka"])]
        }
        "video" => &[("Video", &["mp4", "m4v", "mov", "webm", "mkv", "wmv"])],
        "theme" => &[("Themes and presentations", &["thmx", "pptx", "potx", "ppsx"]), ("Office Theme", &["thmx"])],
        _ => &[
            ("Presentations", &["deckcraft", "pptx", "potx", "ppsx", "ppt", "pot", "pps"]),
            ("DeckCraft", &["deckcraft"]),
            ("PowerPoint", &["pptx", "potx", "ppsx"]),
            ("PowerPoint 97-2003", &["ppt", "pot", "pps"]),
            ("Outline", &["txt", "md"]),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_immediate_cancel_is_delivered_without_reopening() {
        let (answer, rx) = channel();
        let picking: Picking = Box::pin(std::future::ready(None));
        finish_pick(picking, answer, &egui::Context::default());
        assert_eq!(rx.try_recv(), Ok(None));
        assert_eq!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected), "a cancel is the final answer");
    }
}
