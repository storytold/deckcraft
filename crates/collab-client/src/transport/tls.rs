//! The `wss://` half of the link: a `rustls` client that trusts the deployment's own root.
//!
//! The listener crate terminates TLS with a certificate chain from files; a client therefore
//! cannot use a relaxed verifier and must be handed the anchors its chain leads to. [`Tls`] reads
//! one PEM bundle of trust anchors and dials a `wss://` url through [`WsLink::dial`], so the RFC
//! 6455 codec and the frame types are the adapter's, not a second copy. The handshake completes
//! before the first HTTP byte is written and its failure is a closed link, exactly as a refused
//! plain socket is; a certificate, a key or a token never reaches a message.

use std::io::{self, Cursor, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use deckcraft_collab_adapter::{LinkError, MediaError, MediaFetch, MediaLink, MediaUrl, ReadWrite, Token, WsLink, media_fetch_over};

/// How long the TCP connect and the TLS handshake may take before the link reports a close.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long one media response may take before the tunnel is dropped. The fetch reads a single
/// bounded answer, so a room that stalls does not hold a thread forever.
const MEDIA_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the trust anchors could not be loaded. No variant carries PEM bytes or a key.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    /// The bundle a deployment names could not be read. The path is the caller's, never a secret.
    #[error("the trust file {path} cannot be read: {error}")]
    Read { path: String, error: String },
    /// The PEM bundle has no certificate at all.
    #[error("the trust file carries no certificate")]
    Empty,
    /// A PEM block could not be read.
    #[error("the trust file's certificates cannot be read: {0}")]
    Pem(String),
    /// A certificate is not a trust anchor rustls can use.
    #[error("the certificate is not a trust anchor: {0}")]
    Root(String),
    /// The selected crypto provider cannot build a client configuration.
    #[error("the TLS provider is not usable: {0}")]
    Config(String),
}

/// The trust anchors a `wss://` dial verifies the listener's chain against.
#[derive(Clone)]
pub struct Tls {
    config: Arc<ClientConfig>,
}

impl Tls {
    /// Read one PEM bundle of root certificates from a deployment's own file. The same bundle is
    /// what the listener's chain leads to; a public chain is the same shape.
    pub fn from_file(path: &std::path::Path) -> Result<Self, TlsError> {
        let pem = std::fs::read(path).map_err(|error| TlsError::Read { path: path.display().to_string(), error: error.to_string() })?;
        Self::from_pem(&pem)
    }

    /// Read one PEM bundle of root certificates. The deployment ships its own root next to the
    /// listener's certificate; a public chain is the same shape, only with different anchors.
    pub fn from_pem(pem: &[u8]) -> Result<Self, TlsError> {
        let mut roots = RootCertStore::empty();
        let mut seen = 0usize;
        for certificate in rustls_pemfile::certs(&mut Cursor::new(pem)) {
            let certificate = certificate.map_err(|error| TlsError::Pem(error.to_string()))?;
            roots.add(certificate).map_err(|error| TlsError::Root(error.to_string()))?;
            seen += 1;
        }
        if seen == 0 {
            return Err(TlsError::Empty);
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| TlsError::Config(error.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Tls { config: Arc::new(config) })
    }

    /// Dial a `wss://host[:port]/path`. The worker opens the socket and completes the handshake on
    /// its own thread; a refusal arrives as [`LinkError`] to the caller of the native link, which
    /// reports it as a closed link, and no auth frame is ever written over a failed tunnel.
    pub fn dial(&self, url: &str) -> Result<WsLink, LinkError> {
        let config = Arc::clone(&self.config);
        WsLink::dial(url, move |host, port| {
            let address = TcpStream::connect((host, port)).map_err(|error| io::Error::other(format!("connect failed: {error}")))?;
            let _ = address.set_nodelay(true);
            address.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
            address.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
            let name = ServerName::try_from(host.to_string())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the endpoint's host is not a TLS server name"))?;
            let connection = ClientConnection::new(config, name).map_err(|error| io::Error::other(error.to_string()))?;
            let mut stream = StreamOwned::new(connection, address);
            while stream.conn.is_handshaking() {
                stream.conn.complete_io(&mut stream.sock).map_err(|error| io::Error::other(format!("the TLS handshake failed: {error}")))?;
            }
            Ok(Box::new(TlsStream(stream)) as Box<dyn ReadWrite>)
        })
    }

    /// The room's pictures by id, fetched through the same trust anchors the socket dialed: a
    /// `wss://` session's media route is `https://`, so the desktop reads it inside a TLS tunnel
    /// instead of refusing a route it cannot speak. The adapter keeps the HTTP framing and the
    /// ticket; this crate only opens the stream and completes the handshake.
    pub fn media_fetch(&self, url: MediaUrl, token: Token) -> Box<dyn MediaFetch> {
        let config = Arc::clone(&self.config);
        media_fetch_over(url, token, Box::new(move |host, port| open_media(&config, host, port)))
    }
}

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tls").finish_non_exhaustive()
    }
}

/// Open one TLS stream for a media fetch: the connect, the timeouts and the handshake the socket
/// dial runs, with the fetch's own window. The adapter writes the `GET` and reads the answer on
/// this stream; a failure names the step, never a certificate, a key or the ticket.
fn open_media(config: &Arc<ClientConfig>, host: &str, port: u16) -> Result<Box<dyn MediaLink>, MediaError> {
    let address = TcpStream::connect((host, port))
        .map_err(|error| MediaError::Transport(format!("the room's host {host}:{port} cannot be reached: {error}")))?;
    let _ = address.set_nodelay(true);
    address.set_read_timeout(Some(MEDIA_TIMEOUT)).map_err(|error| MediaError::Transport(error.to_string()))?;
    address.set_write_timeout(Some(MEDIA_TIMEOUT)).map_err(|error| MediaError::Transport(error.to_string()))?;
    let name = ServerName::try_from(host.to_string()).map_err(|_| MediaError::Transport("the room's host is not a TLS server name".into()))?;
    let connection = ClientConnection::new(Arc::clone(config), name).map_err(|error| MediaError::Transport(error.to_string()))?;
    let mut stream = StreamOwned::new(connection, address);
    while stream.conn.is_handshaking() {
        stream
            .conn
            .complete_io(&mut stream.sock)
            .map_err(|error| MediaError::Transport(format!("the TLS handshake for the asset failed: {error}")))?;
    }
    Ok(Box::new(TlsStream(stream)))
}

/// The rustls stream as the RFC 6455 worker sees it: the read timeout is forwarded to the socket
/// underneath, so the worker's poll window is the same as on a plain link.
struct TlsStream(StreamOwned<ClientConnection, TcpStream>);

impl Read for TlsStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for TlsStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl ReadWrite for TlsStream {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.sock.set_read_timeout(timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_bundle_is_refused() {
        assert!(matches!(Tls::from_pem(b""), Err(TlsError::Empty)));
        assert!(matches!(Tls::from_pem(b"not a certificate"), Err(TlsError::Empty)));
    }

    #[test]
    fn a_missing_trust_file_is_named_and_carries_no_bytes() {
        let missing = std::env::temp_dir().join("deckcraft-no-such-trust-bundle.pem");
        match Tls::from_file(&missing) {
            Err(TlsError::Read { path, error }) => {
                assert!(path.ends_with("deckcraft-no-such-trust-bundle.pem"), "{path}");
                assert!(!error.contains("BEGIN CERTIFICATE"), "{error}");
            }
            other => panic!("a missing file is a read error, got {other:?}"),
        }
    }
}
