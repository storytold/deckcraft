//! Which open presentation a save belongs to, for an embedding page that keeps the file.
//!
//! The page's save callback (`BrowserFiles::page_saves` in craft-libs) receives
//! the file name and the bytes, not the document they were made from. The file service calls that
//! callback synchronously, inside `Files::save` and `Files::write`, so the app states the origin
//! just around those calls ([`posting`]) and the callback takes it ([`take`]).
//!
//! Only a presentation's own Save and Save As carry an origin. An export or a print copy is posted
//! with none, so no document can be confirmed through it. The origin is cleared when the call
//! returns, whether or not anything took it, so it cannot reach a later save.
//!
//! A thread-local is used because the callback's signature carries no identity and the callback
//! must be `Send + Sync`, which the page connection is not.

use std::cell::RefCell;
use std::sync::Arc;

use deckcraft_model::Presentation;

/// The presentation a save came from, as it was when the save was posted.
#[derive(Clone)]
pub struct SaveOrigin {
    /// The document's session identity ([`deckcraft_engine::DocState::uid`]).
    pub uid: u64,
    /// The document's snapshot being saved: the bytes posted serialise this.
    pub snapshot: Arc<Presentation>,
}

thread_local! {
    /// The origin of the save in progress on this thread, `None` outside [`posting`].
    static POSTING: RefCell<Option<SaveOrigin>> = const { RefCell::new(None) };
}

/// Runs one file-service call (`save` or `write`) with `origin` available to [`take`], and clears
/// it on return, including on unwind. `None` states that the call is not a presentation's save.
pub fn posting<R>(origin: Option<SaveOrigin>, call: impl FnOnce() -> R) -> R {
    struct Restore(Option<SaveOrigin>);
    impl Drop for Restore {
        fn drop(&mut self) {
            POSTING.with(|posting| *posting.borrow_mut() = self.0.take());
        }
    }
    let previous = POSTING.with(|posting| posting.replace(origin));
    let _restore = Restore(previous);
    call()
}

/// The origin of the save in progress, taken so a second call in the same save gets none. Used by
/// the page's save callback; `None` when no presentation's save is in progress.
pub fn take() -> Option<SaveOrigin> {
    POSTING.with(|posting| posting.borrow_mut().take())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(uid: u64) -> SaveOrigin {
        SaveOrigin { uid, snapshot: Arc::new(Presentation::default()) }
    }

    #[test]
    fn the_origin_is_there_only_during_the_call_and_is_taken_once() {
        posting(Some(origin(7)), || {
            assert_eq!(take().map(|o| o.uid), Some(7));
            assert!(take().is_none(), "a second take in the same save gets nothing");
        });
        assert!(take().is_none(), "nothing is left after the call returns");
    }

    #[test]
    fn a_copy_inside_a_save_has_no_origin_and_the_outer_origin_returns_after_it() {
        posting(Some(origin(7)), || {
            posting(None, || assert!(take().is_none(), "a copy is not the document's save"));
            assert_eq!(take().map(|o| o.uid), Some(7), "the outer origin is back after the copy");
        });
    }
}
