//! Loopback conformance for the listener: two real sockets converge on one room, a ticket the
//! cabinet will not back is refused, and the operating routes answer a plain GET before any
//! upgrade.
//!
//! The room is a real `Host` over a seeded deck and the client is the adapter's own state machine
//! behind the native link, so the bytes on the wire are the bytes a deployment carries.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{
    APP, ChangeSet, Client, ClientEvent, Endpoint, Host, JwtAuthenticator, JwtClaims, Link, LinkEvent, LockTable, Op, Role, RoomServer, Session,
    ShapeKey, Token, WsLink,
};
use deckcraft_collab_server::{Limits, Server};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
use serde_json::json;

const DOC: &str = "deck-1";
/// The test's signing key. It is not a deployment secret and never leaves this binary.
const SECRET: &[u8] = b"deckcraft-collab-server-loopback";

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

/// A listening room: the address the client dials and the cabinet's half of the ticket.
struct Room {
    url: String,
    addr: String,
    auth: JwtAuthenticator,
}

impl Room {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local address").to_string();
        let auth = JwtAuthenticator::new(SECRET, APP, DOC);
        let session = Session::new(engine_with(&seed())).expect("session");
        let room = RoomServer::new(Host::new(session, LockTable::new(30)), auth.clone(), APP, DOC);
        let server = Server::new(room, Limits::default());
        thread::spawn(move || {
            let _ = server.serve(listener);
        });
        Room { url: format!("ws://{addr}/ws"), addr, auth }
    }

    fn ticket(&self, sub: &str, role: Role, doc: &str, exp: u64) -> Token {
        self.auth
            .issue(&JwtClaims { sub: sub.into(), app: APP.into(), doc: doc.into(), role, sid: format!("sid-{sub}"), iat: 0, exp })
            .expect("a test ticket signs")
    }
}

/// The adapter's client behind the native link, with the events a test waits on.
struct Peer {
    link: WsLink,
    client: Client,
    events: Vec<ClientEvent>,
}

impl Peer {
    fn connect(room: &Room, id: &str, token: Token) -> Self {
        let link = WsLink::connect(&room.url).expect("dial");
        let mut client = Client::new(Endpoint::new(&room.url, token, id, DOC));
        let auth = client.begin().expect("begin").expect("the auth frame");
        let mut peer = Peer { link, client, events: Vec::new() };
        peer.write(auth);
        peer
    }

    fn write(&mut self, bytes: Vec<u8>) {
        self.link.send(bytes).expect("the link writes");
    }

    fn pump(&mut self) {
        let now = now();
        while let Some(event) = self.link.poll() {
            match event {
                LinkEvent::Open => {}
                LinkEvent::Bytes(bytes) => {
                    let replies = self.client.receive(&bytes, now).expect("the room's frame decodes");
                    for reply in replies {
                        let _ = self.link.send(reply);
                    }
                    self.events.extend(self.client.take_events());
                }
                LinkEvent::Closed { .. } => {}
            }
        }
    }

    /// Poll until `ready` holds or the deadline passes, so a test asserts an outcome, not a timing.
    fn settle(&mut self, ready: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            self.pump();
            if ready(self) {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }
}

fn get(addr: &str, target: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
    write!(stream, "GET {target} HTTP/1.1\r\nHost: deckcraft\r\n\r\n").expect("the probe writes");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("the answer reads");
    response
}

fn body(response: &str) -> String {
    response.split_once("\r\n\r\n").map(|(_, body)| body.to_string()).unwrap_or_default()
}

fn error_code(peer: &Peer) -> Option<String> {
    peer.events.iter().find_map(|event| match event {
        ClientEvent::Error { code, .. } => Some(code.clone()),
        _ => None,
    })
}

#[test]
fn two_clients_over_loopback_converge() {
    let room = Room::start();
    let exp = now() + 600;
    let mut alice = Peer::connect(&room, "alice", room.ticket("alice", Role::Editor, DOC, exp));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", alice.events);
    let mut bob = Peer::connect(&room, "bob", room.ticket("bob", Role::Editor, DOC, exp));
    assert!(bob.settle(|peer| peer.client.status().is_live()), "bob joins: {:?}", bob.events);

    let document = seed();
    let set = ChangeSet::new("alice:1", 0, "alice", vec![Op::TextSet { shape: key(&document), text: "Shared".into() }]);
    let frame = alice.client.submit(set).expect("submit").expect("a frame while live");
    alice.write(frame);

    let applied = bob.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Apply { .. })));
    assert!(applied, "bob adopts the accepted set: {:?}", bob.events);
    let Some((version, received)) = bob.events.iter().find_map(|event| match event {
        ClientEvent::Apply { version, set } => Some((*version, set.clone())),
        _ => None,
    }) else {
        return;
    };
    assert_eq!(version, 1);
    assert_eq!(received.actor, "alice");

    // Both replicas rebuild the same deck from the set the room accepted.
    let mut replica = Session::new(engine_with(&document)).expect("replica");
    replica.apply_remote(received.clone()).expect("the accepted set applies");
    let alice_own = alice.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Applied { version: 1, .. })));
    assert!(alice_own, "the author gets its verdict: {:?}", alice.events);

    let mut authored = Session::new(engine_with(&document)).expect("author replica");
    authored.apply_remote(received).expect("the accepted set applies");
    assert_eq!(
        serde_json::to_value(authored.document()).expect("json"),
        serde_json::to_value(replica.document()).expect("json"),
        "both clients hold one deck"
    );
}

#[test]
fn an_expired_or_foreign_ticket_is_refused() {
    let room = Room::start();
    let exp = now() + 600;

    let mut expired = Peer::connect(&room, "alice", room.ticket("alice", Role::Editor, DOC, now().saturating_sub(5)));
    assert!(expired.settle(|peer| error_code(peer).is_some()), "an expired ticket is answered: {:?}", expired.events);
    assert_eq!(error_code(&expired).as_deref(), Some("expired"));
    assert!(!expired.client.status().is_live());

    let mut foreign_doc = Peer::connect(&room, "bob", room.ticket("bob", Role::Editor, "deck-2", exp));
    assert!(foreign_doc.settle(|peer| error_code(peer).is_some()), "another document is refused: {:?}", foreign_doc.events);
    assert_eq!(error_code(&foreign_doc).as_deref(), Some("wrong_doc"));

    let forged = JwtAuthenticator::new(b"not-the-cabinet-key", APP, DOC)
        .issue(&JwtClaims { sub: "carol".into(), app: APP.into(), doc: DOC.into(), role: Role::Editor, sid: "sid-carol".into(), iat: 0, exp })
        .expect("a forged ticket signs with the wrong key");
    let mut forged = Peer::connect(&room, "carol", forged);
    assert!(forged.settle(|peer| error_code(peer).is_some()), "a foreign signature is refused: {:?}", forged.events);
    assert_eq!(error_code(&forged).as_deref(), Some("signature"));

    // None of the refused sockets joined the room.
    let health = get(&room.addr, "/healthz");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["peers"], 0, "{health}");
}

#[test]
fn health_and_metrics_answer_before_the_upgrade() {
    let room = Room::start();

    let health = get(&room.addr, "/healthz");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["status"], "ok");
    assert_eq!(status["version"], 0);
    assert_eq!(status["peers"], 0);

    let mut alice = Peer::connect(&room, "alice", room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", alice.events);

    let health = get(&room.addr, "/healthz");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["peers"], 1, "{health}");

    let metrics = get(&room.addr, "/metrics");
    assert!(metrics.starts_with("HTTP/1.1 200"), "{metrics}");
    // The probe's own socket is the second connection the listener serves; the first is Alice's.
    for line in ["deckcraft_room_version 0", "deckcraft_room_peers 1", "deckcraft_connections_active 2", "deckcraft_upgrades_total 1"] {
        assert!(metrics.contains(line), "`{line}` is missing:\n{metrics}");
    }
    assert!(metrics.contains("deckcraft_frames_in_total"), "{metrics}");

    let missing = get(&room.addr, "/nope");
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
}
