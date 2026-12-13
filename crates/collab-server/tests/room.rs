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
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));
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
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));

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

// ---------------------------------------------------------------------------------------------
// The durable store: a restart replays the journal, a snapshot plus its tail equals the full
// replay, a torn tail does not stop the room, and no error quotes a record.
// ---------------------------------------------------------------------------------------------

use std::fs;
use std::path::PathBuf;

use deckcraft_collab_adapter::Snapshot;
use deckcraft_collab_server::{JOURNAL_FILE, JOURNAL_MAGIC, SNAPSHOT_FILE, Store};

fn store_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("deckcraft-store-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// Wait until an asynchronous effect on disk holds, so a test asserts an outcome, not a timing.
fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    check()
}

/// A listening room whose journal is a directory on disk; `server` is a clone that shares the
/// room and the store, so a test can read the journal without a second listener.
struct DurableRoom {
    room: Room,
    server: Server<JwtAuthenticator>,
}

impl DurableRoom {
    fn start(dir: PathBuf, snapshot_after: u64) -> Self {
        Self::start_with(dir, snapshot_after, 0)
    }

    fn start_with(dir: PathBuf, snapshot_after: u64, compact_after: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local address").to_string();
        let auth = JwtAuthenticator::new(SECRET, APP, DOC);
        let store = Store::open(&dir, snapshot_after).expect("the store opens").with_compaction(compact_after);
        let server = Server::open(store, auth.clone(), APP, DOC, Limits::default(), || Session::new(engine_with(&seed())).expect("a room opens"))
            .expect("the room opens");
        let probe = server.clone();
        thread::spawn(move || {
            let _ = server.serve(listener);
        });
        DurableRoom { room: Room { url: format!("ws://{addr}/ws"), addr, auth }, server: probe }
    }

    fn store(&self) -> &Store {
        self.server.store().expect("the room is journaled")
    }
}

/// Submit one whole-body text set and wait for the author's verdict, so the journal is durable
/// before the test reads it.
fn submit_text(peer: &mut Peer, actor: &str, document: &Presentation, id: &str, version: u64, text: &str) {
    let set = ChangeSet::new(id, version, actor, vec![Op::TextSet { shape: key(document), text: text.into() }]);
    let frame = peer.client.submit(set).expect("submit").expect("a frame while live");
    peer.write(frame);
    let expected = version + 1;
    let accepted = peer.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Applied { version, .. } if *version == expected)));
    assert!(accepted, "the room accepts version {expected}: {:?} status {:?}", event_kinds(&peer.events), peer.client.status());
}

/// Event names only: a `Welcome` carries the whole deck and must not flood a failure message.
fn event_kinds(events: &[ClientEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|event| match event {
            ClientEvent::Ready { .. } => "ready",
            ClientEvent::Welcome { .. } => "welcome",
            ClientEvent::Applied { .. } => "applied",
            ClientEvent::Apply { .. } => "apply",
            ClientEvent::Rejected { .. } => "rejected",
            ClientEvent::HistoryRefused { .. } => "historyRefused",
            ClientEvent::Presence { .. } => "presence",
            ClientEvent::Locked { .. } => "locked",
            ClientEvent::Unlocked { .. } => "unlocked",
            ClientEvent::Left { .. } => "left",
            ClientEvent::Error { .. } => "error",
            ClientEvent::Closed { .. } => "closed",
        })
        .collect()
}

#[test]
fn a_restarted_room_replays_its_journal() {
    let dir = store_dir("restart");
    let first = DurableRoom::start(dir.clone(), 0);
    let document = seed();
    let exp = now() + 600;

    let mut alice = Peer::connect(&first.room, "alice", first.room.ticket("alice", Role::Editor, DOC, exp));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));
    let set = ChangeSet::new("alice:restart", 0, "alice", vec![Op::TextSet { shape: key(&document), text: "Survives".into() }]);
    let frame = alice.client.submit(set.clone()).expect("submit").expect("a frame while live");
    alice.write(frame);
    assert!(
        alice.settle(|peer| peer.events.iter().any(|event| matches!(event, ClientEvent::Applied { version: 1, .. }))),
        "the set is accepted: {:?}",
        event_kinds(&alice.events)
    );
    assert_eq!(first.store().records(), 1, "the accepted set is one journal record");

    // The store's own view after the write is the room a restart must rebuild.
    let restored = first.store().load().expect("the journal replays").expect("the store holds a room");
    assert_eq!(restored.version(), 1);
    let mut expected = Session::new(engine_with(&document)).expect("replica");
    expected.apply_remote(set).expect("the accepted set applies");
    assert_eq!(
        serde_json::to_value(restored.document()).expect("json"),
        serde_json::to_value(expected.document()).expect("json"),
        "the resumed room holds the deck the journal described"
    );

    // A second process on the same directory starts at the recorded head, not at the file.
    let second = DurableRoom::start(dir, 0);
    let health = get(&second.room.addr, "/healthz");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["version"], 1, "{health}");
    assert_eq!(status["journalRecords"], 1, "{health}");

    // The author's next frame is written against the resumed head: version 2 proves the room came
    // back at version 1 and the wire sees it.
    let mut again = Peer::connect(&second.room, "alice", second.room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(again.settle(|peer| peer.client.status().is_live()), "alice rejoins the resumed room: {:?}", event_kinds(&again.events));
    submit_text(&mut again, "alice", &document, "alice:restart:2", 1, "Still here");
    assert_eq!(second.store().records(), 2, "the resumed room journals the next set");
}

#[test]
fn a_snapshot_plus_its_tail_equals_the_full_replay() {
    let dir = store_dir("snapshot");
    let room = DurableRoom::start(dir.clone(), 2);
    let document = seed();
    let exp = now() + 600;
    let mut alice = Peer::connect(&room.room, "alice", room.room.ticket("alice", Role::Editor, DOC, exp));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));

    for (index, text) in ["one", "two", "three"].iter().enumerate() {
        submit_text(&mut alice, "alice", &document, &format!("alice:snapshot:{}", index + 1), index as u64, text);
    }

    let image = fs::read(dir.join(SNAPSHOT_FILE)).expect("the threshold snapshot exists");
    let snapshot = Snapshot::decode(&image).expect("the image decodes");
    assert_eq!(snapshot.version, 2, "the snapshot was written after the second set");
    assert_eq!(room.store().records(), 3, "the journal kept the tail after the snapshot");

    let resumed = room.store().load().expect("snapshot and tail replay").expect("the store holds a room");
    let mut full = Session::new(engine_with(&document)).expect("replica");
    for (index, text) in ["one", "two", "three"].iter().enumerate() {
        let set = ChangeSet::new(
            format!("alice:snapshot:{}", index + 1),
            index as u64,
            "alice",
            vec![Op::TextSet { shape: key(&document), text: (*text).into() }],
        );
        full.apply_remote(set).expect("the set applies to a replica");
    }
    assert_eq!(resumed.version(), full.version(), "snapshot plus tail reaches the full-replay head");
    assert_eq!(
        serde_json::to_value(resumed.document()).expect("json"),
        serde_json::to_value(full.document()).expect("json"),
        "snapshot plus tail rebuilds the same deck as the full replay"
    );
}

#[test]
fn a_torn_tail_does_not_stop_the_restart() {
    let dir = store_dir("torn");
    let first = DurableRoom::start(dir.clone(), 0);
    let document = seed();
    let mut alice = Peer::connect(&first.room, "alice", first.room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));
    submit_text(&mut alice, "alice", &document, "alice:torn:1", 0, "Durable");

    // A write the process died in: a length header whose payload never landed. It was never
    // acknowledged, so the room must start at the record before it.
    {
        let mut journal = fs::OpenOptions::new().append(true).open(dir.join(JOURNAL_FILE)).expect("the journal appends");
        journal.write_all(&200u32.to_le_bytes()).expect("half a record header");
        journal.sync_all().expect("the torn bytes are on disk");
    }
    let reopened = Store::open(&dir, 0).expect("a torn tail is dropped, not refused");
    assert_eq!(reopened.records(), 1, "the complete record stays");
    let resumed = reopened.load().expect("the journal replays").expect("the store holds a room");
    assert_eq!(resumed.version(), 1, "the room starts at the last complete record");

    let second = DurableRoom::start(dir, 0);
    let mut bob = Peer::connect(&second.room, "bob", second.room.ticket("bob", Role::Editor, DOC, now() + 600));
    assert!(bob.settle(|peer| peer.client.status().is_live()), "bob joins the resumed room: {:?}", event_kinds(&bob.events));
    submit_text(&mut bob, "bob", &document, "bob:torn:2", 1, "After the tear");
    assert_eq!(second.store().records(), 2, "the journal continues after the repaired tail");
}

#[test]
fn a_store_error_never_quotes_a_record() {
    let dir = store_dir("quiet");
    fs::create_dir_all(&dir).expect("the directory exists");
    let marker = "slide-text-marker-6d1f";
    fs::write(dir.join("journal.bin"), marker.as_bytes()).expect("a foreign file");

    let error = Store::open(&dir, 0).err().expect("a foreign journal is refused");
    assert!(!error.to_string().contains(marker), "an error must not echo the file: {error}");
    assert!(!format!("{error:?}").contains(marker), "a debug form must not echo the file: {error:?}");

    // A zero length is corruption, not a torn tail: it is refused by position, not replayed.
    let dir = store_dir("corrupt");
    fs::create_dir_all(&dir).expect("the directory exists");
    let mut bytes = b"DECKJRN1".to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    fs::write(dir.join("journal.bin"), &bytes).expect("a corrupt journal");
    let error = Store::open(&dir, 0).err().expect("a corrupt record is refused");
    assert!(!error.to_string().contains(marker), "an error names a position, not bytes: {error}");
    assert!(error.to_string().contains("byte"), "the refusal names where: {error}");
}

// ---------------------------------------------------------------------------------------------
// Compaction and the idle TTL: a folded journal restores to the same head and accepts the next
// one, an empty room that nobody holds is dropped without touching a room that holds a set.
// ---------------------------------------------------------------------------------------------

#[test]
fn compaction_folds_the_journal_and_the_restart_matches_the_full_replay() {
    let dir = store_dir("compact");
    let room = DurableRoom::start(dir.clone(), 0);
    let document = seed();
    let mut alice = Peer::connect(&room.room, "alice", room.room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));
    let texts = ["one", "two", "three"];
    for (index, text) in texts.iter().enumerate() {
        submit_text(&mut alice, "alice", &document, &format!("alice:compact:{}", index + 1), index as u64, text);
    }
    assert_eq!(room.store().records(), 3, "the room journaled every accepted set");

    let folded = room.server.compact().expect("the journal folds").expect("the room has a journal");
    assert_eq!(folded, 3, "the fold reaches the room's head");
    assert!(eventually(|| room.store().records() == 0), "the folded journal is cut back to its header");
    assert_eq!(fs::metadata(dir.join(JOURNAL_FILE)).expect("the journal exists").len(), JOURNAL_MAGIC.len() as u64, "only the header is left");
    let image = Snapshot::decode(&fs::read(dir.join(SNAPSHOT_FILE)).expect("the image exists")).expect("the image decodes");
    assert_eq!(image.version, 3, "the image sits at the head the journal reached");
    assert!(image.journal.is_empty(), "the folded image carries no journal");

    // The compacted image position equals the full replay of the three sets.
    let compacted = room.store().load().expect("the image restores").expect("the store holds a room");
    assert_eq!(compacted.version(), 3);
    let mut full = Session::new(engine_with(&document)).expect("replica");
    for (index, text) in texts.iter().enumerate() {
        let set = ChangeSet::new(
            format!("alice:compact:{}", index + 1),
            index as u64,
            "alice",
            vec![Op::TextSet { shape: key(&document), text: (*text).into() }],
        );
        full.apply_remote(set).expect("the set applies to a replica");
    }
    assert_eq!(
        serde_json::to_value(compacted.document()).expect("json"),
        serde_json::to_value(full.document()).expect("json"),
        "the compacted position is the full replay's deck"
    );

    let health = get(&room.room.addr, "/healthz");
    let status: serde_json::Value = serde_json::from_str(body(&health).trim()).expect("a health body is JSON");
    assert_eq!(status["journalRecords"], 0, "{health}");
    assert_eq!(status["imageVersion"], 3, "{health}");

    // A process that restarts on the compacted directory reaches the same head and accepts the
    // next set: the truncated journal plus the image is the whole room.
    let second = DurableRoom::start(dir, 0);
    let resumed = get(&second.room.addr, "/healthz");
    let status: serde_json::Value = serde_json::from_str(body(&resumed).trim()).expect("a health body is JSON");
    assert_eq!(status["version"], 3, "{resumed}");
    let mut again = Peer::connect(&second.room, "alice", second.room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(again.settle(|peer| peer.client.status().is_live()), "alice rejoins the compacted room: {:?}", event_kinds(&again.events));
    submit_text(&mut again, "alice", &document, "alice:compact:4", 3, "After the fold");
    assert_eq!(second.store().records(), 1, "the resumed room journals the set at head + 1");
}

#[test]
fn the_compaction_threshold_keeps_the_journal_short() {
    let dir = store_dir("threshold");
    let room = DurableRoom::start_with(dir.clone(), 0, 2);
    let document = seed();
    let mut alice = Peer::connect(&room.room, "alice", room.room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins: {:?}", event_kinds(&alice.events));

    submit_text(&mut alice, "alice", &document, "alice:threshold:1", 0, "one");
    assert_eq!(room.store().records(), 1, "below the threshold the journal keeps the record");
    submit_text(&mut alice, "alice", &document, "alice:threshold:2", 1, "two");
    assert!(eventually(|| room.store().records() == 0), "the second set reaches the threshold and folds");
    let image = Snapshot::decode(&fs::read(dir.join(SNAPSHOT_FILE)).expect("the image exists")).expect("the image decodes");
    assert_eq!(image.version, 2, "the fold sits at the accepted head");

    let restored = room.store().load().expect("the image restores").expect("the store holds a room");
    assert_eq!(restored.version(), 2, "the fold does not move the version");

    submit_text(&mut alice, "alice", &document, "alice:threshold:3", 2, "three");
    assert_eq!(room.store().records(), 1, "the journal after the fold starts again from the header");

    let metrics = get(&room.room.addr, "/metrics");
    assert!(metrics.contains("deckcraft_compactions_total 1"), "the fold is counted once:\n{metrics}");
}

#[test]
fn an_idle_empty_room_is_dropped_and_a_room_with_data_is_not() {
    let dir = store_dir("idle");
    let room = DurableRoom::start(dir.clone(), 0);
    let ttl = 60;
    let start = now();

    // A room seen empty for the first time only starts its clock.
    assert!(!room.server.reap(start, ttl), "the first sweep starts the clock");
    assert!(!room.store().evicted(), "nothing was dropped yet");
    assert!(room.server.reap(start + ttl, ttl), "an idle room that never accepted a set is dropped");
    assert!(room.store().evicted(), "the store knows its files are gone");
    assert!(fs::metadata(dir.join(JOURNAL_FILE)).is_err(), "the journal is gone");
    assert!(fs::metadata(dir.join(SNAPSHOT_FILE)).is_err(), "the image is gone");
    assert_eq!(room.store().records(), 0);
    let metrics = get(&room.room.addr, "/metrics");
    assert!(metrics.contains("deckcraft_ttl_removals_total 1"), "the drop is counted:\n{metrics}");

    // The live room outlives its files: the first accepted set writes the anchor again, and a
    // restart from the same directory reaches it.
    let document = seed();
    let mut alice = Peer::connect(&room.room, "alice", room.room.ticket("alice", Role::Editor, DOC, now() + 600));
    assert!(alice.settle(|peer| peer.client.status().is_live()), "alice joins the swept room: {:?}", event_kinds(&alice.events));
    submit_text(&mut alice, "alice", &document, "alice:idle:1", 0, "After the sweep");
    assert!(eventually(|| room.store().records() == 1), "the revived store journals the set");
    let resumed = Store::open(&dir, 0).expect("the revived store reopens").load().expect("it replays").expect("the store holds a room");
    assert_eq!(resumed.version(), 1, "the set is durable after the sweep");

    // A room that accepted a set is never dropped, however idle.
    let kept_dir = store_dir("idle-kept");
    let kept = DurableRoom::start(kept_dir.clone(), 0);
    let mut bob = Peer::connect(&kept.room, "bob", kept.room.ticket("bob", Role::Editor, DOC, now() + 600));
    assert!(bob.settle(|peer| peer.client.status().is_live()), "bob joins: {:?}", event_kinds(&bob.events));
    submit_text(&mut bob, "bob", &document, "bob:idle:1", 0, "Kept");
    assert!(!kept.server.reap(now() + 100_000, ttl), "a held room is never dropped");
    drop(bob);
    assert!(!kept.server.reap(now() + 100_000, ttl), "a room that holds a set is never dropped");
    assert!(!kept.store().evicted(), "the room with data keeps its files");
    assert_eq!(kept.store().records(), 1);
    assert!(fs::metadata(kept_dir.join(JOURNAL_FILE)).is_ok(), "the journal is still there");
    let reloaded = kept.store().load().expect("the journal replays").expect("the store holds a room");
    assert_eq!(reloaded.version(), 1, "the kept room restores its set");
}
