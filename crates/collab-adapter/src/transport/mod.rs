//! The WebSocket transport over the host bridge: the shared envelope, the client state machine,
//! the room dispatch and the native and browser byte links. The data half of every message is the
//! [`HostFrame`](crate::host::HostFrame) the host already dispatches; the same state machine and
//! the same conformance suite cover both sockets.

mod client;
mod jwt;
mod link;
mod relay;
mod relay_service;
mod server;
mod wire;

#[cfg(not(target_arch = "wasm32"))]
mod handshake;

#[cfg(all(feature = "ws", target_arch = "wasm32"))]
mod web;
#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
mod ws;

#[cfg(not(target_arch = "wasm32"))]
pub use handshake::accept_key;

pub use client::{Client, ClientEvent, Endpoint, RETRY_BASE_MS, RETRY_CAP_MS, Status, retry_delay};
pub use jwt::{JwtAuthenticator, JwtClaims, MAX_TOKEN_LEN};
pub use link::{Link, LinkError, LinkEvent};
pub use relay::{Dial, HostMsg, RelayEndpoint, RelayEvent, RelayHost, RelayMsg, RelayStatus, RelayUrl, Route};
pub use relay_service::RelayService;
pub use server::{Audience, Delivery, RoomServer};
pub use wire::{APP, AuthError, Authenticator, Claims, ClientMsg, ServerMsg, Token, WireError};

#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
pub use relay::NativeDial;
#[cfg(all(feature = "ws", target_arch = "wasm32"))]
pub use web::WsLink;
#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
pub use ws::{ReadWrite, WsLink};
