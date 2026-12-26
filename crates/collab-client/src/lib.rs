//! The client half of DeckCraft's live room: dial a listener and drive the adapter's [`Client`].
//!
//! The wire, the client state machine and the document seam live in `deckcraft-collab-adapter`;
//! this crate owns the socket. [`Endpoint`] names the room and the window's identity, [`Tls`]
//! holds the trust anchors a `wss://` dial verifies against, and [`WsLink`] is the native RFC 6455
//! link: `ws://` needs nothing more, `wss://` runs through `rustls` inside the same frame codec.
//! A joining replica takes the room's snapshot, every accepted set reaches it as an `Apply`, and a
//! dropped socket keeps the requests the room did not answer for the next `Welcome`.
//!
//! The browser's `WebSocket` stays with the web host, which owns `wss://` itself; this crate is
//! the native client half the desktop app and a headless test use. A build without a session is
//! the single-user editor and never reaches this crate.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
mod transport;

#[cfg(not(target_arch = "wasm32"))]
pub use transport::{Endpoint, Tls, TlsError, WsLink};

// The client surface, re-exported so an application has one import for the client half. The
// adapter keeps the authoritative room and the host frames; the client never needs them.
pub use deckcraft_collab_adapter::{
    APP, Client, ClientEvent, ClientMsg, Link, LinkError, LinkEvent, RETRY_BASE_MS, RETRY_CAP_MS, ServerMsg, Status, Token, WireError, retry_delay,
};
