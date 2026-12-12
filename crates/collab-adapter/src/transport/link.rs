//! The byte link a [`super::Client`] is driven by: RFC 6455 over `std::net` on native,
//! `WebSocket` on wasm32, and an in-memory pipe in the conformance tests.

/// What a socket tells its owner. `Open` is the moment the first auth frame may be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    Open,
    Bytes(Vec<u8>),
    Closed { reason: String },
}

/// Why a link call failed. The token and the url's query string never appear here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// The url is not a `ws://` endpoint this link can dial (`wss://` is TLS termination, which
    /// the host's link owns).
    Url(String),
    /// The connection could not be established or the socket is gone.
    Io(String),
    /// The caller asked to send on a closed link.
    Closed,
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::Url(message) => write!(f, "unsupported url: {message}"),
            LinkError::Io(message) => write!(f, "socket error: {message}"),
            LinkError::Closed => f.write_str("the link is closed"),
        }
    }
}

impl std::error::Error for LinkError {}

/// A duplex byte link. `send` queues or writes one complete websocket message; `poll` returns the
/// next event without blocking; `close` ends the socket.
pub trait Link {
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), LinkError>;
    fn poll(&mut self) -> Option<LinkEvent>;
    fn close(&mut self);
}
