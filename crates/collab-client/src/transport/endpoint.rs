//! Where a window joins: the room's url, its ticket and the ids the wire carries.
//!
//! [`Endpoint`] is the client's own configuration, not a second protocol: it builds the adapter's
//! [`Client`] from the same values the cabinet hands the application (`wsUrl`, `token`,
//! `sessionId`). The token is opaque and redacted by [`Token`]'s `Debug`, so a config dump never
//! prints it, and the url's scheme decides whether [`Endpoint::connect`] needs a [`Tls`].

use std::fmt;

use deckcraft_collab_adapter::Client;

use super::tls::Tls;
use deckcraft_collab_adapter::{LinkError, Token, WsLink};

/// One window's place in a room.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    url: String,
    token: Token,
    client_id: String,
    doc: String,
}

impl Endpoint {
    /// A window's place: the listener's url (`ws://` or `wss://`), the cabinet's ticket, the
    /// window id and the document (this deployment's room id) the ticket was issued for.
    pub fn new(url: impl Into<String>, token: Token, client_id: impl Into<String>, doc: impl Into<String>) -> Self {
        Endpoint { url: url.into(), token, client_id: client_id.into(), doc: doc.into() }
    }

    /// The listener this window dials.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The cabinet's ticket, opaque to this crate.
    pub fn token(&self) -> &Token {
        &self.token
    }

    /// The window id: a reconnect under the same id keeps the participant's place.
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// The document (room) the ticket was issued for.
    pub fn doc(&self) -> &str {
        &self.doc
    }

    /// Whether the endpoint asks for TLS. A `wss://` endpoint needs a [`Tls`] to dial; a plain
    /// `ws://` endpoint never carries one across the wire.
    pub fn is_secure(&self) -> bool {
        self.url.starts_with("wss://")
    }

    /// Dial the room. A `wss://` endpoint needs the trust anchors the deployment's chain verifies
    /// against; a `ws://` endpoint dials plainly and ignores `tls`. The returned link is the
    /// adapter's native [`WsLink`], so the caller drives the adapter's [`Client`] over it exactly
    /// as the in-memory conformance suite does.
    pub fn connect(&self, tls: Option<&Tls>) -> Result<WsLink, LinkError> {
        if self.is_secure() {
            let tls = tls.ok_or_else(|| LinkError::Url("a wss:// endpoint needs its trust anchors".into()))?;
            tls.dial(&self.url)
        } else {
            WsLink::connect(&self.url)
        }
    }

    /// The client state machine for this place: fresh, closed and waiting for [`Client::begin`].
    pub fn client(&self) -> Client {
        Client::new(deckcraft_collab_adapter::Endpoint::new(self.url.clone(), self.token.clone(), self.client_id.clone(), self.doc.clone()))
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("url", &self.url)
            .field("token", &self.token)
            .field("client_id", &self.client_id)
            .field("doc", &self.doc)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(url: &str) -> Endpoint {
        Endpoint::new(url, Token::new("ticket-secret"), "window-1", "deck-1")
    }

    #[test]
    fn the_token_never_prints() {
        let printed = format!("{:?}", endpoint("ws://127.0.0.1:9/ws"));
        assert!(!printed.contains("ticket-secret"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    #[test]
    fn a_secure_endpoint_needs_its_trust_anchors() {
        assert!(matches!(endpoint("wss://127.0.0.1:9/ws").connect(None), Err(LinkError::Url(_))));
    }

    #[test]
    fn only_a_websocket_scheme_is_dialed() {
        assert!(matches!(endpoint("https://127.0.0.1:9/ws").connect(None), Err(LinkError::Url(_))));
    }

    #[test]
    fn the_client_is_built_from_the_same_values() {
        let endpoint = endpoint("ws://127.0.0.1:9/ws");
        let client = endpoint.client();
        assert_eq!(client.status(), &deckcraft_collab_adapter::Status::Closed);
    }
}
