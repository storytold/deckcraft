//! `window.deckcraft`: the page command API (`craft::web_api`) over the
//! app's own control channel, the one the desktop control server drives (`docs/control-protocol.md`).
//!
//! The crate owns the JavaScript side (`request`, `execute`, `commands`, `docInspect`, `uiInspect`,
//! `screenshot`, as promises with a timeout). This module is DeckCraft's part: a page request that
//! queues a [`ControlRequest`](craft::automation::control::ControlRequest) for the app, which answers it on its next logic iteration, and waits for the
//! reply. A call the page gave up on is released ([`Pending`]), so the app skips it if it has not started it, instead of
//! applying a command the page was told had failed.

use std::sync::mpsc::{Receiver, TryRecvError};

use craft::automation::control::Dispatch;
use serde_json::{Value, json};

/// A queued control request whose reply has not arrived. Dropping it before the reply (the page's
/// timeout fired, or the call was abandoned) releases the request: the app skips it if it has not started it (one it has taken still finishes).
struct Pending {
    reply: Receiver<Value>,
    dispatch: Dispatch,
    answered: bool,
}

impl Pending {
    /// `Some` once the app has answered or gone away; `None` while the request is still waiting.
    fn poll(&mut self) -> Option<Value> {
        match self.reply.try_recv() {
            Ok(reply) => {
                self.answered = true;
                Some(reply)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.answered = true;
                Some(json!({"ok": false, "error": "the app dropped the request"}))
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.answered {
            self.dispatch.give_up();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{Replies, install};

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};
    use std::sync::mpsc::{Receiver, channel};
    use std::task::{Poll, Waker};

    use craft::automation::control::ControlRequest;
    use craft::web_api::methods::Methods;
    use craft::web_api::page::{PageApi, Request};
    use serde_json::json;

    use super::Pending;

    struct Waiting {
        pending: Pending,
        waker: Option<Waker>,
    }

    /// The shell wakes waiting page futures after processing actual application work.
    /// Weak entries do not retain calls that timed out or were abandoned.
    pub struct Replies(Rc<RefCell<Vec<Weak<RefCell<Waiting>>>>>);

    impl Replies {
        pub fn notify(&self) {
            self.0.borrow_mut().retain(|waiting| {
                let Some(waiting) = waiting.upgrade() else { return false };
                let waker = waiting.borrow_mut().waker.take();
                if let Some(waker) = waker {
                    waker.wake();
                }
                true
            });
        }
    }

    impl Drop for Replies {
        fn drop(&mut self) {
            // The shell's application is dropped first: its unanswered reply senders have
            // disconnected, so these calls can report teardown without waiting for a timer.
            self.notify();
        }
    }

    /// The app id in `window.<app>`.
    const APP: &str = "deckcraft";

    /// Return the app's control queue and put `window.deckcraft` on the page. An existing
    /// `window.deckcraft` keeps the functions it already has.
    pub fn install(ctx: egui::Context) -> (Receiver<ControlRequest>, Replies) {
        let (queue, requests) = channel::<ControlRequest>();
        let replies = Replies(Rc::default());
        let waiting = replies.0.clone();
        let request: Request = Rc::new(move |method, params| {
            let (control, reply) = ControlRequest::new(method, params);
            let mut pending = Pending { reply, dispatch: control.dispatch.clone(), answered: false };
            if queue.send(control).is_err() {
                pending.answered = true;
                return Box::pin(async { json!({"ok": false, "error": "the app is not running"}) });
            }
            let pending = Rc::new(RefCell::new(Waiting { pending, waker: None }));
            waiting.borrow_mut().push(Rc::downgrade(&pending));
            ctx.request_repaint();
            crate::web::request_logic();
            Box::pin(std::future::poll_fn(move |cx| {
                let mut waiting = pending.borrow_mut();
                if let Some(reply) = waiting.pending.poll() {
                    Poll::Ready(reply)
                } else {
                    waiting.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }))
        });
        if let Err(e) = Rc::new(PageApi::new(APP, Methods::default(), request)).install() {
            log::warn!("couldn't install window.{APP}: {e:?}");
        }
        (requests, replies)
    }
}

#[cfg(test)]
mod tests {
    use craft::automation::control::ControlRequest;

    use super::*;

    #[test]
    fn a_call_the_page_gave_up_on_is_released_so_the_app_skips_it() {
        let (control, reply) = ControlRequest::new("document.inspect", json!({}));
        let mut waiting = Pending { reply, dispatch: control.dispatch.clone(), answered: false };
        assert!(waiting.poll().is_none());
        drop(waiting);
        assert!(!control.dispatch.start(), "the app must not run a request the page was told had failed");
    }
}
