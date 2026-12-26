//! `wss://` over a throwaway certificate chain: the listener terminates TLS itself, its operating
//! routes and its upgrade answer inside the tunnel, and a plain client is refused instead of being
//! served downgraded.
//!
//! The chain is made in the test's temp directory and the server key never leaves it: a throwaway
//! root signs the listener's certificate, and the client trusts exactly that root — the ordinary
//! deployment shape — so a valid tunnel is proven rather than a relaxed verifier.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{
    APP, ClientMsg, Host, HostFrame, JwtAuthenticator, JwtClaims, LockTable, Role, RoomServer, ServerMsg, Session, Token,
};
use deckcraft_collab_server::{Limits, Server, Tls};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::json;

const DOC: &str = "deck-1";
/// The test's signing key. It is not a deployment secret and never leaves this binary.
const SECRET: &[u8] = b"deckcraft-collab-server-tls";

fn seed() -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Hello"})).expect("text box");
    engine.doc().expect("doc").doc.as_ref().clone()
}

fn engine_with(document: &Presentation) -> Engine {
    let mut engine = Engine::with_new();
    {
        let state = engine.doc_mut().expect("doc");
        state.doc = std::sync::Arc::new(document.clone());
        state.history = Default::default();
        state.selection.slide = 0;
        state.selection.shapes.clear();
        state.selection.text = None;
    }
    engine
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// The root the client trusts and the two files the listener presents: a throwaway root signs a
/// certificate for `localhost`, which is what a deployment's chain looks like. A self-signed
/// certificate used as both the leaf and the trust anchor is not a valid path for rustls' verifier
/// (`CaUsedAsEndEntity` or a failed signature), so the test builds the two links.
fn certificate() -> (CertificateDer<'static>, PathBuf, PathBuf) {
    let root_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a test root key is made");
    let mut root_params = rcgen::CertificateParams::default();
    root_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    root_params.distinguished_name.push(rcgen::DnType::CommonName, "DeckCraft test root");
    root_params.key_usages.push(rcgen::KeyUsagePurpose::KeyCertSign);
    root_params.key_usages.push(rcgen::KeyUsagePurpose::CrlSign);
    let root = root_params.self_signed(&root_key).expect("a test root is made");
    let issuer = rcgen::Issuer::new(root_params, root_key);

    let signing = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a test key is made");
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).expect("a test certificate is described");
    params.distinguished_name.push(rcgen::DnType::CommonName, "localhost");
    params.use_authority_key_identifier_extension = true;
    params.key_usages.push(rcgen::KeyUsagePurpose::DigitalSignature);
    params.extended_key_usages.push(rcgen::ExtendedKeyUsagePurpose::ServerAuth);
    let certified = params.signed_by(&signing, &issuer).expect("a test certificate is signed");

    // Each test writes its own pair: a shared directory would let parallel tests overwrite one
    // another's files between the writes and the listener's read, and a certificate paired with a
    // foreign key fails the handshake signature.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("deckcraft-tls-{}-{}-{}", std::process::id(), now(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).expect("the fixture directory exists");
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    std::fs::write(&cert, certified.pem()).expect("the certificate writes");
    std::fs::write(&key, signing.serialize_pem()).expect("the key writes");
    (root.der().clone(), cert, key)
}

/// A listening room that terminates TLS with the files it was given.
struct Room {
    addr: String,
    auth: JwtAuthenticator,
}

impl Room {
    fn start(cert: PathBuf, key: PathBuf) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local address").to_string();
        let auth = JwtAuthenticator::new(SECRET, APP, DOC);
        let session = Session::new(engine_with(&seed())).expect("session");
        let room = RoomServer::new(Host::new(session, LockTable::new(30)), auth.clone(), APP, DOC);
        let server = Server::new(room, Limits::default()).with_tls(Tls::from_files(cert, key).expect("the identity loads"));
        thread::spawn(move || {
            let _ = server.serve(listener);
        });
        Room { addr, auth }
    }

    fn ticket(&self, sub: &str) -> Token {
        self.auth
            .issue(&JwtClaims {
                sub: sub.into(),
                app: APP.into(),
                doc: DOC.into(),
                role: Role::Editor,
                sid: format!("sid-{sub}"),
                iat: 0,
                exp: now() + 600,
            })
            .expect("a test ticket signs")
    }
}

/// One TLS connection that trusts `root` and no one else.
fn dial(addr: &str, root: CertificateDer<'static>) -> StreamOwned<ClientConnection, TcpStream> {
    let mut roots = RootCertStore::empty();
    roots.add(root).expect("the test certificate is a root");
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("the protocol versions are usable")
        .with_root_certificates(roots)
        .with_no_client_auth();
    let socket = TcpStream::connect(addr).expect("connect");
    socket.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
    socket.set_write_timeout(Some(Duration::from_secs(5))).expect("write timeout");
    let name = ServerName::try_from("localhost").expect("a server name");
    let mut stream = StreamOwned::new(ClientConnection::new(Arc::new(config), name).expect("a client connection"), socket);
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut stream.sock).expect("the handshake completes");
    }
    stream
}

/// A whole request head and the body after it, read to the end of the connection.
fn exchange(stream: &mut (impl Read + Write), head: &str) -> String {
    stream.write_all(head.as_bytes()).expect("the request writes");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("the answer reads");
    String::from_utf8_lossy(&answer).into_owned()
}

fn body(response: &str) -> String {
    response.split_once("\r\n\r\n").map(|(_, body)| body.to_string()).unwrap_or_default()
}

const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

fn upgrade_head() -> String {
    format!(
        "GET /ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {KEY}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
}

/// Read the `101` head from the socket, leaving the framed bytes that follow unstirred.
fn read_upgrade(stream: &mut impl Read) -> String {
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while !answer.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).expect("the upgrade answer reads");
        answer.push(byte[0]);
    }
    String::from_utf8_lossy(&answer).into_owned()
}

/// One masked client frame, as the protocol requires.
fn write_masked(stream: &mut impl Write, opcode: u8, payload: &[u8]) {
    let mut frame = vec![0x80 | opcode];
    let length = payload.len();
    if length < 126 {
        frame.push(0x80 | length as u8);
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(length as u16).to_be_bytes());
    }
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(index, byte)| byte ^ mask[index % 4]));
    stream.write_all(&frame).expect("the frame writes");
}

/// One unmasked server frame's opcode and payload.
fn read_frame(stream: &mut impl Read) -> (u8, Vec<u8>) {
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).expect("the frame head reads");
    let opcode = head[0] & 0x0f;
    let length = match head[1] & 0x7f {
        126 => {
            let mut extended = [0u8; 2];
            stream.read_exact(&mut extended).expect("the frame length reads");
            usize::from(u16::from_be_bytes(extended))
        }
        127 => {
            let mut extended = [0u8; 8];
            stream.read_exact(&mut extended).expect("the frame length reads");
            usize::try_from(u64::from_be_bytes(extended)).expect("a frame fits memory")
        }
        short => usize::from(short),
    };
    let mut payload = vec![0u8; length];
    stream.read_exact(&mut payload).expect("the frame payload reads");
    (opcode, payload)
}

#[test]
fn health_and_metrics_answer_inside_the_tunnel() {
    let (root, cert, key) = certificate();
    let room = Room::start(cert, key);

    let mut stream = dial(&room.addr, root.clone());
    let health = exchange(&mut stream, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["status"], "ok");
    assert_eq!(status["version"], 0);
    assert_eq!(status["peers"], 0);

    let mut stream = dial(&room.addr, root);
    let metrics = exchange(&mut stream, "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(metrics.starts_with("HTTP/1.1 200"), "{metrics}");
    assert!(metrics.contains("deckcraft_room_version 0"), "{metrics}");
    assert!(metrics.contains("deckcraft_connections_total"), "{metrics}");
}

#[test]
fn the_upgrade_and_the_first_frame_travel_over_tls() {
    let (root, cert, key) = certificate();
    let room = Room::start(cert, key);

    let mut stream = dial(&room.addr, root.clone());
    stream.write_all(upgrade_head().as_bytes()).expect("the upgrade writes");
    let answer = read_upgrade(&mut stream);
    assert!(answer.starts_with("HTTP/1.1 101 "), "{answer}");
    assert!(answer.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "{answer}");

    let auth = ClientMsg::Auth { token: room.ticket("alice"), client_id: "alice".into(), app: APP.into(), doc: DOC.into(), last_version: None };
    write_masked(&mut stream, 0x1, &auth.encode().expect("the auth frame encodes"));
    let (opcode, payload) = read_frame(&mut stream);
    assert_eq!(opcode, 0x2, "the room answers in a binary frame");
    match ServerMsg::decode(&payload).expect("the room's answer decodes") {
        ServerMsg::Welcome { actor, role, .. } => {
            assert_eq!(actor, "alice");
            assert_eq!(role, Role::Editor);
        }
        other => panic!("the first answer is the identity, not {other:?}"),
    }
    let (opcode, payload) = read_frame(&mut stream);
    assert_eq!(opcode, 0x2, "the room answers in a binary frame");
    match ServerMsg::decode(&payload).expect("the room's answer decodes") {
        ServerMsg::Frame { frame: HostFrame::Welcome { version, .. } } => {
            assert_eq!(version, 0, "a fresh room welcomes at version zero");
        }
        other => panic!("the second answer is the join snapshot, not {other:?}"),
    }

    // The peer is in the room: a second tunnel sees it in the health summary, so the joined socket
    // is the same one the plain listener would have registered.
    let mut probe = dial(&room.addr, root);
    let health = exchange(&mut probe, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["peers"], 1, "{health}");
}

#[test]
fn a_plain_socket_on_a_tls_listener_is_refused() {
    let (root, cert, key) = certificate();
    let room = Room::start(cert, key);

    let mut plain = TcpStream::connect(&room.addr).expect("connect");
    plain.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
    plain.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").expect("the probe writes");
    let mut answer = Vec::new();
    // The listener does not downgrade: the handshake never starts, the socket closes without one
    // byte of HTTP, and no route was reached.
    let _ = plain.read_to_end(&mut answer);
    // What comes back is a TLS alert (`0x15 0x03 0x03 ...`) or nothing; never an HTTP status or a
    // body, because no route was reached.
    let text = String::from_utf8_lossy(&answer);
    assert!(!text.contains("HTTP/1.1"), "a plain client gets no HTTP answer: {answer:02x?}");
    assert!(!text.contains("\"status\""), "a plain client gets no health body: {text}");

    let mut stream = dial(&room.addr, root);
    let health = exchange(&mut stream, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["peers"], 0, "the refused socket never joined: {health}");
}
