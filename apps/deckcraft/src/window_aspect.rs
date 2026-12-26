//! Holds a browsed show's window in the slide's shape (#2215), as a video player such as IINA does.
//!
//! While a "Browsed by an individual (window)" show runs, its window first takes the slide's shape
//! and then keeps it during a resize: dragging an edge or a corner moves the other side with it,
//! so the slide always fills the window and no bars appear. When the show ends the window goes
//! back to the size, place and minimum size it had in the editor.
//!
//! macOS does this itself with `NSWindow.contentAspectRatio`, which the window server applies on
//! every step of a live resize; winit clears it when a resize starts, so it is put back on that
//! resize's first frame. winit exposes no such setting, so the window is found among the
//! app's windows by its frame, the one egui reports for the show's viewport. The calls are safe in
//! objc2-app-kit (the workspace forbids `unsafe`). Other systems have no live constraint: there the
//! window keeps its size and the show fits the slide inside it.

use deckcraft_ui_egui::show::WindowLock;

/// The windows currently held, by viewport.
#[derive(Default)]
pub struct WindowAspect {
    #[cfg(target_os = "macos")]
    held: Vec<mac::Held>,
}

impl WindowAspect {
    /// Hold every window in `locks` (this frame's browsed shows) in its slide's shape and let go of
    /// the others. Cheap when nothing changes, so it runs every frame. `true` asks for another frame:
    /// a window let go of is put back on the next one, so a pass that skipped the show (a measuring
    /// run) doesn't resize it.
    pub fn sync(&mut self, locks: &[WindowLock]) -> bool {
        #[cfg(target_os = "macos")]
        {
            mac::sync(&mut self.held, locks)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = locks;
            false
        }
    }

    /// Let go of every window, putting each back as it was (the app is quitting).
    pub fn release(&mut self) {
        #[cfg(target_os = "macos")]
        mac::release_all(&mut self.held);
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::WindowLock;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSApplication, NSScreen, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    /// The smallest slide a browsed show's window shrinks to, in points (its longer side).
    const SMALLEST_SIDE: f64 = 320.0;
    /// How far a window's frame may be from the one egui reports and still be its window, in points.
    const MATCH_SLACK: f64 = 3.0;

    pub(super) struct Held {
        viewport: egui::ViewportId,
        window: Retained<NSWindow>,
        aspect: f64,
        /// The editor's frame and minimum content size, put back when the show ends.
        editor_frame: NSRect,
        editor_min: NSSize,
        /// Frames in a row without the show; let go of at two.
        missing: u8,
    }

    pub(super) fn sync(held: &mut Vec<Held>, locks: &[WindowLock]) -> bool {
        let Some(mtm) = MainThreadMarker::new() else { return false };
        let mut again = false;
        held.retain_mut(|h| {
            if let Some(lock) = locks.iter().find(|l| l.viewport == h.viewport) {
                h.missing = 0;
                // winit sets the window's resize increments when a live resize starts and ends, and an increment
                // clears the aspect ratio (Apple: setting either clears the other). Put it back on the resize's first
                // frame, before the pointer has gone far.
                let ratio = h.window.contentAspectRatio();
                if (ratio.width / ratio.height.max(1e-9) - h.aspect).abs() > 1e-3 {
                    h.window.setContentAspectRatio(NSSize::new(h.aspect, 1.0));
                }
                if (lock.aspect - h.aspect).abs() > 1e-6 {
                    // Another browsed show replaced this one: its slide may have another shape.
                    h.aspect = lock.aspect;
                    hold(&h.window, h.aspect, mtm);
                }
                return true;
            }
            h.missing += 1;
            if h.missing < 2 {
                again = true;
                return true;
            }
            put_back(h);
            false
        });
        for lock in locks {
            if held.iter().any(|h| h.viewport == lock.viewport) {
                continue;
            }
            // The frame egui reports can lag the window's by a frame; the next frame tries again.
            let Some(window) = lock.outer.and_then(|outer| window_at(outer, mtm)) else { continue };
            let held_one = Held {
                viewport: lock.viewport,
                editor_frame: window.frame(),
                editor_min: window.contentMinSize(),
                window,
                aspect: lock.aspect,
                missing: 0,
            };
            hold(&held_one.window, held_one.aspect, mtm);
            held.push(held_one);
        }
        again
    }

    pub(super) fn release_all(held: &mut Vec<Held>) {
        for h in held.drain(..) {
            put_back(&h);
        }
    }

    /// The app's window whose frame is `outer` (egui's top-left origin), if exactly one is.
    fn window_at(outer: egui::Rect, mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
        // AppKit puts the origin at the bottom left of the primary screen; egui and winit at its top left.
        let primary = NSScreen::screens(mtm).firstObject()?.frame();
        let wanted = NSRect::new(
            NSPoint::new(f64::from(outer.min.x), primary.size.height - f64::from(outer.max.y)),
            NSSize::new(f64::from(outer.width()), f64::from(outer.height())),
        );
        let near = |a: f64, b: f64| (a - b).abs() <= MATCH_SLACK;
        let windows = NSApplication::sharedApplication(mtm).windows();
        let mut found = windows.iter().filter(|w| {
            let f = w.frame();
            w.isVisible()
                && near(f.origin.x, wanted.origin.x)
                && near(f.origin.y, wanted.origin.y)
                && near(f.size.width, wanted.size.width)
                && near(f.size.height, wanted.size.height)
        });
        let window = found.next()?;
        found.next().is_none().then_some(window)
    }

    /// Give `window` the slide's shape and keep it there while it is resized.
    fn hold(window: &NSWindow, aspect: f64, _mtm: MainThreadMarker) {
        let (min_w, min_h) = if aspect >= 1.0 { (SMALLEST_SIDE, SMALLEST_SIDE / aspect) } else { (SMALLEST_SIDE * aspect, SMALLEST_SIDE) };
        window.setContentMinSize(NSSize::new(min_w, min_h));
        window.setContentAspectRatio(NSSize::new(aspect, 1.0));
        if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            // Full screen keeps the screen's shape; the ratio applies once the window comes back.
            return;
        }
        let frame = window.frame();
        let content = window.contentRectForFrameRect(frame);
        // Inside the window it had: the same width, or the same height when that is too tall.
        let (mut w, mut h) = (content.size.width, content.size.width / aspect);
        if h > content.size.height {
            (w, h) = (content.size.height * aspect, content.size.height);
        }
        let (w, h) = (w.max(min_w).round(), h.max(min_h).round());
        // The top left corner stays where it was (AppKit's y grows upward).
        let top = content.origin.y + content.size.height;
        let shaped = NSRect::new(NSPoint::new(content.origin.x, top - h), NSSize::new(w, h));
        window.setFrame_display(window.frameRectForContentRect(shaped), true);
    }

    /// Let `window` resize freely again and put back the editor's frame and minimum size.
    fn put_back(h: &Held) {
        // A resize increment cancels the aspect ratio (Apple: setting either clears the other).
        h.window.setContentResizeIncrements(NSSize::new(1.0, 1.0));
        h.window.setContentMinSize(h.editor_min);
        if !h.window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            h.window.setFrame_display(h.editor_frame, true);
        }
    }
}
