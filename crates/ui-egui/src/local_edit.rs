//! An engine command the collaboration host may turn into a change set.
//!
//! The UI never depends on the adapter: it runs every action through [`crate::SlideApp::run`],
//! which here also keeps the command, its parameters and its answer, together with the document
//! the command started from. The host drains the queue ([`crate::SlideApp::take_local_edits`]) and
//! decides what a change set means; a build without a host leaves the queue off and pays nothing
//! beyond one flag check.
//!
//! The `before` document is the engine's copy-on-write `Arc`, so keeping it costs a pointer, not a
//! clone. A command that only moved the selection or scrolled a view leaves the same `Arc` in
//! place and is therefore not captured: the queue holds document changes only.

use std::sync::Arc;

use deckcraft_model::Presentation;
use serde_json::Value;

/// One engine command that changed the open document, with the state it changed it from.
#[derive(Clone, Debug)]
pub struct LocalEdit {
    /// The engine command id (`shape.insert`, `text.insert`, `slide.new`, ...).
    pub command: String,
    /// The command's parameters, as the UI passed them.
    pub params: Value,
    /// The command's answer (`shape.insert` returns the new shape id, ...).
    pub result: Value,
    /// The document before the command; the engine shares it copy-on-write, so this is cheap.
    pub before: Arc<Presentation>,
}
