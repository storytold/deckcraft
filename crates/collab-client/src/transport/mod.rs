//! The transport half: a native `ws://`/`wss://` link and the endpoint that names a room.
//!
//! The RFC 6455 frames stay the adapter's [`WsLink`]; this module adds the endpoint the
//! application configures and the TLS dial that turns `wss://` into a byte stream the same frame
//! codec runs over. The browser host owns its own `WebSocket`, so nothing here is compiled for
//! wasm32.

mod endpoint;
mod tls;

pub use deckcraft_collab_adapter::WsLink;
pub use endpoint::Endpoint;
pub use tls::{Tls, TlsError};
