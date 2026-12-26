//! TLS termination for the listener: one certificate chain and one private key read from files.
//!
//! A deployment that fronts the room with `wss://` terminates TLS here: the handshake completes
//! before a single HTTP byte is parsed, so the routes, the upgrade and the framed exchange are the
//! same ones the plain listener serves. A handshake that fails never reaches the router: no route,
//! no answer, one connection count, so a client speaking plain HTTP to a TLS listener learns
//! nothing and is not silently downgraded.
//!
//! The key is read once at startup and never logged or echoed: an error names the file and the
//! step, never a byte of it. `/healthz` and `/metrics` are unchanged by TLS — they answer inside
//! the tunnel with the same body as on a plain socket.
//!
//! The provider is named explicitly ([`rustls::crypto::ring`]) instead of letting the listener lend
//! itself to whatever the workspace's feature unification picked: the crate asks for `ring`, and a
//! build that also unifies another provider into the graph must not turn the config builder into a
//! process-level choice.

use std::fs;
use std::io;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// How long one peer may take to complete the handshake. The socket loop's poll window is shorter,
/// so a handshake that trickles is cut here rather than holding a connection thread forever.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// One TLS server identity: the certificate chain and key a listener presents.
pub struct Tls {
    config: Arc<ServerConfig>,
}

impl Tls {
    /// Read a PEM certificate chain and a PEM private key from two files. The files are the
    /// deployment's own secret store; the key is read once, here, and never written again.
    pub fn from_files(cert: impl AsRef<Path>, key: impl AsRef<Path>) -> Result<Self, TlsError> {
        let cert_path = cert.as_ref().to_path_buf();
        let key_path = key.as_ref().to_path_buf();
        let cert_pem = fs::read(&cert_path).map_err(|source| TlsError::Read { what: "certificate", path: cert_path, source })?;
        let key_pem = fs::read(&key_path).map_err(|source| TlsError::Read { what: "key", path: key_path, source })?;
        Self::from_pem(&cert_pem, &key_pem)
    }

    /// Build the identity from PEM bytes a host already read. The same parse as
    /// [`from_files`](Self::from_files) without touching the disk, so an embedder that holds the
    /// pair in its own store never has to write it out.
    pub fn from_pem(cert_pem: &[u8], key_pem: &[u8]) -> Result<Self, TlsError> {
        let chain: Vec<CertificateDer<'static>> =
            rustls_pemfile::certs(&mut &*cert_pem).collect::<Result<_, _>>().map_err(|source| TlsError::Parse { what: "certificate", source })?;
        if chain.is_empty() {
            return Err(TlsError::NoCertificate);
        }
        let key: PrivateKeyDer<'static> =
            rustls_pemfile::private_key(&mut &*key_pem).map_err(|source| TlsError::Parse { what: "key", source })?.ok_or(TlsError::NoKey)?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| TlsError::Config { why: error.to_string() })?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|error| TlsError::Config { why: error.to_string() })?;
        Ok(Tls { config: Arc::new(config) })
    }

    /// Complete the handshake on an accepted socket. `Ok` is a stream the HTTP half reads and
    /// writes unchanged; every failure — a peer that is not speaking TLS, a retired protocol, a
    /// handshake that ran past [`HANDSHAKE_TIMEOUT`] — is an `Err` the listener refuses.
    pub(crate) fn accept(&self, stream: TcpStream) -> io::Result<StreamOwned<ServerConnection, TcpStream>> {
        let connection = ServerConnection::new(Arc::clone(&self.config)).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut stream = StreamOwned::new(connection, stream);
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        while stream.conn.is_handshaking() {
            match stream.conn.complete_io(&mut stream.sock) {
                Ok(_) => {}
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if Instant::now() >= deadline {
                        return Err(io::Error::from(io::ErrorKind::TimedOut));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(stream)
    }

    /// Say goodbye before the socket closes, so a peer that reads to the end sees the end of a TLS
    /// stream rather than a reset. A connection that already failed its handshake never gets here.
    pub(crate) fn close(&self, stream: &mut StreamOwned<ServerConnection, TcpStream>) {
        stream.conn.send_close_notify();
        let _ = stream.conn.complete_io(&mut stream.sock);
    }
}

/// Why a listener could not be given a TLS identity. A message names the file and the step; it
/// never carries the key or the certificate.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("the TLS {what} file {path} could not be read: {source}")]
    Read { what: &'static str, path: PathBuf, source: io::Error },
    #[error("the TLS certificate file holds no certificate")]
    NoCertificate,
    #[error("the TLS key file holds no private key")]
    NoKey,
    #[error("the TLS {what} file could not be parsed: {source}")]
    Parse { what: &'static str, source: io::Error },
    #[error("the certificate and key do not form a usable TLS server: {why}")]
    Config { why: String },
}

#[cfg(test)]
mod tests {
    use super::{Tls, TlsError};

    fn pair() -> (Vec<u8>, Vec<u8>) {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a test key is made");
        let params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).expect("a test certificate is described");
        let cert = params.self_signed(&key).expect("a test certificate is made");
        (cert.pem().into_bytes(), key.serialize_pem().into_bytes())
    }

    #[test]
    fn a_matching_pair_builds_the_identity() {
        let (cert, key) = pair();
        assert!(Tls::from_pem(&cert, &key).is_ok(), "a certificate and its key are a server identity");
    }

    #[test]
    fn a_missing_key_names_the_file_and_not_its_content() {
        let (cert, _) = pair();
        let key = PathBuf::from("/nonexistent/deckcraft-tls-key.pem");
        let error = Tls::from_files(temp_file("cert", &cert), &key).err().expect("a missing key file is refused");
        let message = error.to_string();
        assert!(message.contains("TLS key file"), "{message}");
        assert!(message.contains(key.to_string_lossy().as_ref()), "{message}");
    }

    #[test]
    fn a_certificate_where_a_key_belongs_is_not_a_key() {
        let (cert, _) = pair();
        let error = Tls::from_pem(&cert, &cert).err().expect("a certificate is not a private key");
        assert!(matches!(error, TlsError::NoKey), "{error}");
    }

    #[test]
    fn an_empty_file_is_refused_by_name() {
        let (_, key) = pair();
        assert!(matches!(Tls::from_pem(b"", &key).err(), Some(TlsError::NoCertificate)));
        assert!(matches!(Tls::from_pem(&pair().0, b"").err(), Some(TlsError::NoKey)));
    }

    /// A path under the temp dir holding `bytes`; each test names its own file.
    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("deckcraft-tls-{}-{name}.pem", std::process::id()));
        std::fs::write(&path, bytes).expect("the fixture writes");
        path
    }

    use std::path::PathBuf;
}
