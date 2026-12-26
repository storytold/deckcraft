//! The cabinet's half of a join, end to end: a throwaway root signs the listener's certificate,
//! two windows dial `wss://` with an HS256 ticket the cabinet itself would mint, the second takes
//! the room's snapshot, a dropped socket reconnects under the same id, and a ticket the room will
//! not back is refused before any frame is exchanged.
//!
//! The listener is the crate the deployment runs; the clients are the new `collab-client` endpoint
//! and the adapter's state machine over its native `wss` link. No certificate here is a secret and
//! every file stays in the test's temp directory.

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{
    APP, ChangeSet, Client, ClientEvent, Host, JwtAuthenticator, JwtClaims, LockTable, Op, Role, RoomServer, Session, ShapeKey, Snapshot, Token,
};
use deckcraft_collab_client::{Endpoint, Link, LinkEvent, RETRY_BASE_MS, Tls, WsLink};
use deckcraft_collab_server::{Limits, Server, Tls as ServerTls};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
use serde_json::json;

const DOC: &str = "deck-1";
/// The cabinet's signing key for this binary. It is not a deployment secret.
const SECRET: &[u8] = b"deckcraft-collab-client-cabinet";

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

fn key(document: &Presentation) -> ShapeKey {
    ShapeKey::new(document.slides[0].id, document.slides[0].shapes[0].id)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// The chain a deployment ships: a throwaway root signs a certificate for `localhost`, the client
/// trusts exactly that root, and the listener presents the two files. A self-signed leaf used as
/// its own anchor is not a valid path for rustls, so the test builds both links.
fn certificate() -> (String, PathBuf, PathBuf) {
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
    // another's files between the writes and the listener's read.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("deckcraft-client-{}-{}-{}", std::process::id(), now(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).expect("the fixture directory exists");
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    std::fs::write(&cert, certified.pem()).expect("the certificate writes");
    std::fs::write(&key, signing.serialize_pem()).expect("the key writes");
    (root.pem(), cert, key)
}

/// One listening room behind the deployment's own TLS termination.
struct Room {
    url: String,
    auth: JwtAuthenticator,
}

impl Room {
    fn start(cert: PathBuf, key: PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("local address").port();
        let auth = JwtAuthenticator::new(SECRET, APP, DOC);
        let session = Session::new(engine_with(&seed())).expect("session");
        let room = RoomServer::new(Host::new(session, LockTable::new(30)), auth.clone(), APP, DOC);
        let server = Server::new(room, Limits::default()).with_tls(ServerTls::from_files(cert, key).expect("the identity loads"));
        thread::spawn(move || {
            let _ = server.serve(listener);
        });
        // The client dials `localhost`, which the certificate names; the listener itself is bound
        // to the loopback address the dial resolves to.
        Room { url: format!("wss://localhost:{port}/ws"), auth }
    }

    fn ticket(&self, sub: &str, role: Role, doc: &str, exp: u64) -> Token {
        self.auth
            .issue(&JwtClaims { sub: sub.into(), app: APP.into(), doc: doc.into(), role, sid: format!("sid-{sub}"), iat: 0, exp })
            .expect("a test ticket signs")
    }
}

/// One window: the endpoint's client state machine behind the `wss` link, with the events a test
/// waits on collected as they arrive.
struct Peer {
    endpoint: Endpoint,
    link: WsLink,
    client: Client,
    events: Vec<ClientEvent>,
}

impl Peer {
    fn join(room: &Room, tls: &Tls, id: &str, token: Token) -> Self {
        let endpoint = Endpoint::new(room.url.clone(), token, id, DOC);
        let link = endpoint.connect(Some(tls)).expect("the tunnel dials");
        let client = endpoint.client();
        let mut peer = Peer { endpoint, link, client, events: Vec::new() };
        let auth = peer.client.begin().expect("begin").expect("the auth frame");
        peer.write(auth);
        peer
    }

    fn write(&mut self, bytes: Vec<u8>) {
        self.link.send(bytes).expect("the link writes");
    }

    fn pump(&mut self, now: u64) {
        while let Some(event) = self.link.poll() {
            match event {
                LinkEvent::Open => {}
                LinkEvent::Bytes(bytes) => {
                    let replies = self.client.receive(&bytes, now).expect("the room's frame decodes");
                    for reply in replies {
                        let _ = self.link.send(reply);
                    }
                }
                LinkEvent::Closed { .. } => {}
            }
        }
        self.events.extend(self.client.take_events());
    }

    fn settle(&mut self, ready: impl Fn(&Self) -> bool, now: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            self.pump(now);
            if ready(self) {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn welcome(&self) -> Option<(u64, Snapshot)> {
        self.events.iter().find_map(|event| match event {
            ClientEvent::Welcome { version, snapshot } => Some((*version, snapshot.clone())),
            _ => None,
        })
    }

    fn error_code(&self) -> Option<&str> {
        self.events.iter().find_map(|event| match event {
            ClientEvent::Error { code, .. } => Some(code.as_str()),
            _ => None,
        })
    }

    /// Drop the socket the way a lost connection does: the link ends, and the client records the
    /// break so its own backoff decides when the next auth frame is due.
    fn cut(&mut self, now: u64) {
        self.link.close();
        self.client.disconnect("the test cut the socket", now);
    }

    /// Dial the same endpoint again under the same window id, then resume from the version the
    /// replica already shows.
    fn redial(&mut self, tls: &Tls, now: u64) {
        let auth = self.client.tick(now).expect("tick").expect("the backoff elapsed");
        self.link = self.endpoint.connect(Some(tls)).expect("the tunnel dials again");
        self.write(auth);
    }
}

#[test]
fn two_clients_join_over_wss_and_converge() {
    let (root, cert_path, key_path) = certificate();
    let tls = Tls::from_pem(root.as_bytes()).expect("the root loads");
    let room = Room::start(cert_path, key_path);
    let exp = now() + 600;

    let mut alice = Peer::join(&room, &tls, "alice", room.ticket("alice", Role::Editor, DOC, exp));
    assert!(alice.settle(|peer| peer.client.status().is_live() && peer.welcome().is_some(), now()), "alice joins: {:?}", alice.events);
    let (version, snapshot) = alice.welcome().expect("alice's welcome");
    assert_eq!(version, 0);
    assert_eq!(snapshot.base.slides.len(), seed().slides.len(), "the join snapshot is the opened deck");

    let mut bob = Peer::join(&room, &tls, "bob", room.ticket("bob", Role::Editor, DOC, exp));
    assert!(bob.settle(|peer| peer.client.status().is_live() && peer.welcome().is_some(), now()), "bob joins: {:?}", bob.events);
    let (version, snapshot) = bob.welcome().expect("bob's welcome");
    assert_eq!(version, 0, "bob joins the same room, not a second one");
    assert_eq!(snapshot.base.slides.len(), seed().slides.len());

    let document = seed();
    let set = ChangeSet::new("alice:1", 0, "alice", vec![Op::TextSet { shape: key(&document), text: "Shared".into() }]);
    let frame = alice.client.submit(set).expect("submit").expect("a frame while live");
    alice.write(frame);

    assert!(
        bob.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Apply { version: 1, .. })), now()),
        "bob adopts the accepted set: {:?}",
        bob.events
    );
    let received = bob
        .events
        .iter()
        .find_map(|event| match event {
            ClientEvent::Apply { set, .. } => Some(set.clone()),
            _ => None,
        })
        .expect("the apply set");
    assert_eq!(received.actor, "alice");
    assert!(alice.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Applied { version: 1, .. })), now()));

    // Both replicas rebuild the same deck from the set the room accepted.
    let mut alice_replica = Session::new(engine_with(&document)).expect("alice's replica");
    let mut bob_replica = Session::new(engine_with(&document)).expect("bob's replica");
    alice_replica.apply_remote(received.clone()).expect("the accepted set applies");
    bob_replica.apply_remote(received).expect("the accepted set applies");
    assert_eq!(
        serde_json::to_value(alice_replica.document()).expect("json"),
        serde_json::to_value(bob_replica.document()).expect("json"),
        "both clients hold one deck"
    );
}

#[test]
fn a_dropped_client_reconnects_over_wss_and_resumes() {
    let (root, cert_path, key_path) = certificate();
    let tls = Tls::from_pem(root.as_bytes()).expect("the root loads");
    let room = Room::start(cert_path, key_path);
    let exp = now() + 600;
    let document = seed();

    let mut alice = Peer::join(&room, &tls, "alice", room.ticket("alice", Role::Editor, DOC, exp));
    assert!(alice.settle(|peer| peer.client.status().is_live() && peer.welcome().is_some(), now()));

    let first = ChangeSet::new("alice:1", 0, "alice", vec![Op::TextSet { shape: key(&document), text: "One".into() }]);
    let frame = alice.client.submit(first.clone()).expect("submit").expect("a frame");
    alice.write(frame);
    assert!(alice.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Applied { version: 1, .. })), now()));

    // The socket is gone; the same window id dials again after its own backoff and resumes from
    // version 1. The room answers a joiner with a snapshot of the room's current version.
    alice.events.clear();
    alice.cut(now());
    alice.redial(&tls, now() + RETRY_BASE_MS);
    assert!(
        alice.settle(|peer| peer.client.status().is_live() && peer.welcome().is_some_and(|(version, _)| version == 1), now() + RETRY_BASE_MS),
        "alice resumes at version 1: {:?}",
        alice.events
    );

    // An edit authored after the reconnect is accepted at the version the replica shows.
    let second = ChangeSet::new("alice:2", 1, "alice", vec![Op::TextSet { shape: key(&document), text: "Two".into() }]);
    let frame = alice.client.submit(second).expect("submit").expect("a frame while live");
    alice.write(frame);
    assert!(
        alice.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Applied { version: 2, .. })), now() + RETRY_BASE_MS),
        "alice's next set lands at version 2: {:?}",
        alice.events
    );
}

#[test]
fn a_ticket_the_room_cannot_back_is_refused_over_wss() {
    let (root, cert_path, key_path) = certificate();
    let tls = Tls::from_pem(root.as_bytes()).expect("the root loads");
    let room = Room::start(cert_path, key_path);

    let mut expired = Peer::join(&room, &tls, "alice", room.ticket("alice", Role::Editor, DOC, now().saturating_sub(5)));
    assert!(expired.settle(|peer| peer.error_code().is_some(), now()), "an expired ticket is answered: {:?}", expired.events);
    assert_eq!(expired.error_code(), Some("expired"));
    assert!(!expired.client.status().is_live());

    let mut foreign = Peer::join(&room, &tls, "bob", room.ticket("bob", Role::Editor, "deck-2", now() + 600));
    assert!(foreign.settle(|peer| peer.error_code().is_some(), now()), "another document is refused: {:?}", foreign.events);
    assert_eq!(foreign.error_code(), Some("wrong_doc"));

    let forged = JwtAuthenticator::new(b"not-the-cabinet-key", APP, DOC)
        .issue(&JwtClaims {
            sub: "carol".into(),
            app: APP.into(),
            doc: DOC.into(),
            role: Role::Editor,
            sid: "sid-carol".into(),
            iat: 0,
            exp: now() + 600,
        })
        .expect("a forged ticket signs with the wrong key");
    let mut forged = Peer::join(&room, &tls, "carol", forged);
    assert!(forged.settle(|peer| peer.error_code().is_some(), now()), "a foreign signature is refused: {:?}", forged.events);
    assert_eq!(forged.error_code(), Some("signature"));
}
