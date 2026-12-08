//! The shared transport envelope around the host bridge frames.
//!
//! The names follow the suite server (`auth`, `welcome`, `ping`, `error`, `close`): a client
//! authenticates with a token that is never in the URL, then both sides exchange the opaque
//! [`HostFrame`] bytes a relay passes through. Adding an application is an `app` claim, not a
//! second protocol. The token is opaque here; the host's [`Authenticator`] verifies it.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::contract::Role;
use crate::host::HostFrame;

/// The application a token and a room belong to; a room refuses another app's token.
pub const APP: &str = "deckcraft";

/// A bearer token. `Debug` and `Display` are redacted: a token never reaches a log or an error.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Token(String);

impl Token {
    pub fn new(value: impl Into<String>) -> Self {
        Token(value.into())
    }

    /// The bytes the host hands to its verifier. Never format this into a message.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// What the host resolved from a token. `sid` is the cabinet session id: the same `sub` and `sid`
/// keeps the actor's locks across a reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claims {
    pub sub: String,
    pub app: String,
    pub doc: String,
    pub role: Role,
    pub sid: String,
}

/// The host's token verifier. Signing and keys stay with the host; `identify` must not log or
/// return the token.
pub trait Authenticator {
    fn identify(&self, token: &Token) -> Result<Claims, AuthError>;
}

/// A refused identity, in the wire's own terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthError {
    pub code: &'static str,
    pub message: &'static str,
    pub retryable: bool,
}

impl AuthError {
    pub fn invalid(message: &'static str) -> Self {
        AuthError { code: "invalid", message, retryable: false }
    }
}

/// What a client sends on the socket. The first frame is always `Auth`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientMsg {
    Auth {
        token: Token,
        client_id: String,
        app: String,
        doc: String,
        last_version: Option<u64>,
    },
    Frame {
        frame: HostFrame,
    },
    Ping {
        ts: u64,
    },
    /// The explicit end of the session; a socket close alone is a disconnect.
    Leave,
}

impl ClientMsg {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }
}

/// What the room sends on the socket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerMsg {
    /// The identity the host resolved from the token, before any frame is exchanged. The name
    /// matches the suite server's `welcome`, so a relay keeps one vocabulary.
    Welcome {
        session_id: String,
        role: Role,
        app: String,
        version: u64,
    },
    Frame {
        frame: HostFrame,
    },
    Pong {
        ts: u64,
    },
    /// A peer's session ended; its presence must leave the panel.
    Left {
        client_id: String,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
    /// The room retires this connection; a reconnect is allowed when `retryable`.
    Close {
        reason: String,
        retryable: bool,
    },
}

impl ServerMsg {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }
}

/// Anything that can go wrong on the wire. It never carries the token.
#[derive(Clone, Debug, PartialEq)]
pub enum WireError {
    Protocol(String),
    Auth(AuthError),
    State(&'static str),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::Protocol(message) => write!(f, "protocol error: {message}"),
            WireError::Auth(error) => write!(f, "{}: {}", error.code, error.message),
            WireError::State(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for WireError {}

impl From<serde_json::Error> for WireError {
    fn from(error: serde_json::Error) -> Self {
        WireError::Protocol(format!("cannot decode the frame: {error}"))
    }
}

impl From<AuthError> for WireError {
    fn from(error: AuthError) -> Self {
        WireError::Auth(error)
    }
}
