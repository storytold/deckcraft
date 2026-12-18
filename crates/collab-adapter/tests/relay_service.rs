//! Conformance for the relay's half of the envelope, on the shared `craft-live-relay` backend.
//!
//! The room is the real `RelayHost` and the relay is the real `RelayService`, joined by a pair of
//! byte queues: the relay journals every accepted change set through the shared backend before it
//! acknowledges, and the clients are the adapter's own `Client` state machine, so a set the wire
//! carries is the set the room applies to the shared deck.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use craft_live_relay::Journal;
use deckcraft_collab_adapter::{
    APP, AuthError, Authenticator, Claims, Client, ClientEvent, Dial, Host, HostMsg, Link, LinkError, LinkEvent, LockTable, Op, PresenceEntry,
    PresenceFrame, PresenceKind, RelayEndpoint, RelayEvent, RelayHost, RelayMsg, RelayService, RelayStatus, Role, RoomServer, Route, ServerMsg,
    Session, ShapeKey, Status, Token,
};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
use serde_json::json;

const DOC: &str = "deck-1";
const URL: &str = "wss://relay.test/room";
const HOST_TOKEN: &str = "host-token";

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
        state.doc = Arc::new(document.clone());
        state.history = Default::default();
        state.selection.slide = 0;
        state.selection.shapes.clear();
        state.selection.text = None;
    }
    engine
}

fn key(document: &Presentation) -> ShapeKey {
    let slide = &document.slides[0];
    ShapeKey::new(slide.id, slide.shapes[0].id)
}

fn claims(sub: &str, role: Role) -> Claims {
    Claims { sub: sub.into(), app: APP.into(), doc: DOC.into(), role, sid: format!("sid-{sub}"), exp: u64::MAX }
}

/// The relay's verifier: the same cabinet ticket table the room uses, plus the cases the relay
/// itself refuses — another document, a viewer's host ticket and an expired one.
struct Tokens(BTreeMap<&'static str, Claims>);

impl Tokens {
    fn new() -> Self {
        let mut table = BTreeMap::new();
        table.insert("alice-token", claims("alice", Role::Editor));
        table.insert("bob-token", claims("bob", Role::Editor));
        table.insert(HOST_TOKEN, claims("host", Role::Owner));
        table.insert("viewer-host", claims("host", Role::Viewer));
        let mut other = claims("host", Role::Owner);
        other.doc = "deck-2".into();
        table.insert("other-doc", other);
        let mut stale = claims("host", Role::Owner);
        stale.exp = 0;
        table.insert("stale-host", stale);
        Tokens(table)
    }
}

impl Authenticator for Tokens {
    fn identify(&self, token: &Token, now: u64) -> Result<Claims, AuthError> {
        let claims = self.0.get(token.expose()).cloned().ok_or_else(|| AuthError::invalid("the token is unknown"))?;
        if now >= claims.exp {
            return Err(AuthError::expired());
        }
        Ok(claims)
    }
}

/// One relay link's two ends: what the room wrote and what the relay will tell it next.
#[derive(Clone, Default)]
struct Hub {
    up: Arc<Mutex<Vec<Vec<u8>>>>,
    down: Arc<Mutex<VecDeque<LinkEvent>>>,
    dials: Arc<Mutex<u32>>,
}

impl Hub {
    fn sent(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.up.lock().expect("up"))
    }

    fn push(&self, event: LinkEvent) {
        self.down.lock().expect("down").push_back(event);
    }

    fn dials(&self) -> u32 {
        *self.dials.lock().expect("dials")
    }
}

struct HubLink {
    hub: Hub,
    closed: bool,
}

impl Link for HubLink {
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), LinkError> {
        if self.closed {
            return Err(LinkError::Closed);
        }
        self.hub.up.lock().expect("up").push(bytes);
        Ok(())
    }

    fn poll(&mut self) -> Option<LinkEvent> {
        self.hub.down.lock().expect("down").pop_front()
    }

    fn close(&mut self) {
        self.closed = true;
    }
}

impl Dial for Hub {
    fn dial(&self, _url: &deckcraft_collab_adapter::RelayUrl) -> Result<Box<dyn Link>, LinkError> {
        *self.dials.lock().expect("dials") += 1;
        self.push(LinkEvent::Open);
        Ok(Box::new(HubLink { hub: self.clone(), closed: false }))
    }
}

/// The room, the shared-backed relay and the sockets between them.
struct Mesh {
    host: RelayHost<Tokens>,
    relay: RelayService<Tokens>,
    hub: Hub,
    clients: BTreeMap<String, Client>,
    inboxes: BTreeMap<String, VecDeque<Vec<u8>>>,
    now: u64,
}

impl Mesh {
    fn over(relay: RelayService<Tokens>) -> Self {
        let document = seed();
        let room = RoomServer::new(Host::new(Session::new(engine_with(&document)).expect("session"), LockTable::new(30)), Tokens::new(), APP, DOC);
        let hub = Hub::default();
        let endpoint = RelayEndpoint::new(URL, Token::new(HOST_TOKEN), "host-1").expect("endpoint");
        Mesh { host: RelayHost::new(room, endpoint), relay, hub, clients: BTreeMap::new(), inboxes: BTreeMap::new(), now: 0 }
    }

    fn new() -> Self {
        Self::over(RelayService::new(APP, DOC, Tokens::new()))
    }

    fn connect(&mut self) {
        self.host.connect(&self.hub.clone(), self.now).expect("dial");
        self.settle();
    }

    /// Every hop makes one pass, enough rounds to drain the loop: room → relay → clients → relay
    /// → room. The operations are idempotent, so a fixed count is deterministic.
    fn settle(&mut self) {
        for _ in 0..16 {
            for bytes in self.hub.sent() {
                self.relay.receive_room(&bytes, self.now).expect("the relay receives the room");
            }
            for bytes in self.relay.take_room() {
                self.hub.push(LinkEvent::Bytes(bytes));
            }
            self.host.pump(self.now);
            let ids: Vec<String> = self.clients.keys().cloned().collect();
            for id in &ids {
                for bytes in self.relay.take_peer(id) {
                    self.inboxes.entry(id.clone()).or_default().push_back(bytes);
                }
            }
            for id in &ids {
                let batch: Vec<Vec<u8>> = self.inboxes.get_mut(id).map(|queue| queue.drain(..).collect()).unwrap_or_default();
                for bytes in batch {
                    let Some(client) = self.clients.get_mut(id) else { continue };
                    for reply in client.receive(&bytes, self.now).expect("the client receives") {
                        self.relay.receive_peer(id, &reply).expect("the relay receives a peer");
                    }
                }
            }
        }
    }

    fn join(&mut self, client_id: &str, token: &str) {
        self.relay.peer_open(client_id);
        let endpoint = deckcraft_collab_adapter::Endpoint::new(URL, Token::new(token), client_id, DOC);
        let mut client = Client::new(endpoint);
        let auth = client.begin().expect("begin").expect("auth frame");
        self.clients.insert(client_id.into(), client);
        self.inboxes.entry(client_id.into()).or_default();
        self.relay.receive_peer(client_id, &auth).expect("the relay forwards the auth");
        self.settle();
    }

    fn submit_text(&mut self, client_id: &str, text: &str) {
        let shape = key(self.host.room().session().document().expect("room document"));
        let version = self.host.room().version();
        let set = deckcraft_collab_adapter::ChangeSet::new(
            format!("{client_id}:{version}"),
            version,
            client_id,
            vec![Op::TextSet { shape, text: text.into() }],
        );
        let bytes = self.clients.get_mut(client_id).expect("client").submit(set).expect("submit").expect("live");
        self.relay.receive_peer(client_id, &bytes).expect("the relay forwards the set");
        self.settle();
    }

    fn publish(&mut self, client_id: &str, slide: u64) {
        let frame = PresenceFrame {
            entries: vec![PresenceEntry { actor: client_id.into(), kind: PresenceKind::Slide, value: json!(slide), at: self.now }],
            ..PresenceFrame::default()
        };
        let Some(bytes) = self.clients.get_mut(client_id).expect("client").publish(frame).expect("publish") else {
            return;
        };
        self.relay.receive_peer(client_id, &bytes).expect("the relay forwards presence");
        self.settle();
    }

    fn events(&mut self, client_id: &str) -> Vec<ClientEvent> {
        self.clients.get_mut(client_id).map(Client::take_events).unwrap_or_default()
    }

    fn status(&self, client_id: &str) -> Status {
        self.clients.get(client_id).map(|client| client.status().clone()).unwrap_or(Status::Closed)
    }
}

#[test]
fn a_room_and_two_clients_converge_through_the_shared_relay() {
    let mut mesh = Mesh::new();
    assert_eq!(mesh.host.status(), &RelayStatus::Closed);
    mesh.connect();
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 0 });
    assert_eq!(mesh.hub.dials(), 1);
    assert_eq!(mesh.host.take_events().first(), Some(&RelayEvent::Registered { host_id: "host-1".into(), sequence: 0 }));
    assert!(mesh.relay.is_registered());
    assert_eq!(mesh.relay.sequence(), 0);

    mesh.join("alice", "alice-token");
    assert_eq!(mesh.status("alice"), Status::Synced);
    assert!(matches!(mesh.events("alice").first(), Some(ClientEvent::Ready { role: Role::Editor, version: 0, .. })));
    mesh.join("bob", "bob-token");
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 2 });

    // Presence is a routed answer: the room fans it out, the relay passes the bytes through.
    mesh.publish("alice", 1);
    let presence = mesh.clients.get("bob").expect("bob").presence();
    assert_eq!(presence.get("alice", PresenceKind::Slide).and_then(|entry| entry.value.as_u64()), Some(1));
    assert_eq!(mesh.relay.sequence(), 0, "presence is not journaled");

    // An accepted set is journaled before the room sees its acknowledgment.
    mesh.submit_text("alice", "Shared");
    assert_eq!(mesh.host.room().version(), 1);
    let applied = mesh.events("bob").into_iter().find_map(|event| match event {
        ClientEvent::Apply { version, set } => Some((version, set)),
        _ => None,
    });
    let (version, set) = applied.expect("bob receives the set the room accepted");
    assert_eq!(version, 1);
    let mut replica = Session::new(engine_with(&seed())).expect("replica");
    replica.apply_remote(set).expect("apply");
    let room_document = serde_json::to_value(mesh.host.room().session().document()).expect("room");
    let copy = serde_json::to_value(replica.document()).expect("replica");
    assert_eq!(room_document, copy, "both replicas hold the same deck");

    assert_eq!(mesh.relay.sequence(), 1);
    assert_eq!(mesh.relay.history().len(), 1);
    assert_eq!(mesh.host.committed(), 1);
    let committed = mesh.host.take_events().into_iter().find(|event| matches!(event, RelayEvent::Committed { .. }));
    assert_eq!(committed, Some(RelayEvent::Committed { sequence: 1 }));
}

#[test]
fn the_durable_sequence_and_the_journal_survive_a_restart() {
    let mut mesh = Mesh::new();
    mesh.connect();
    mesh.join("alice", "alice-token");
    mesh.submit_text("alice", "One");
    mesh.submit_text("alice", "Two");
    assert_eq!(mesh.relay.sequence(), 2);
    let journal = mesh.relay.journal();

    let restarted = RelayService::with_journal(APP, DOC, Tokens::new(), journal).expect("restart");
    assert_eq!(restarted.sequence(), 2, "the counter comes back from the journal");
    let history = restarted.history();
    assert_eq!(history.len(), 2);
    let first = craft_live_relay::Envelope::decode(&history[0]).expect("envelope");
    let craft_live::Body::Frame(frame) = first.body else { panic!("a committed set is an opaque frame") };
    let ServerMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Apply { version, .. } } = ServerMsg::decode(frame.bytes()).expect("frame")
    else {
        panic!("the journal holds the accepted set");
    };
    assert_eq!(version, 1);
}

#[test]
fn a_journal_that_cannot_append_refuses_the_commit_and_keeps_the_sequence() {
    /// Reports an empty journal and refuses every append: a full disk.
    struct Failing;

    impl Journal for Failing {
        fn read_all(&self) -> Result<Vec<Vec<u8>>, String> {
            Ok(Vec::new())
        }

        fn append(&self, _entry: &[u8]) -> Result<(), String> {
            Err("the disk is full".into())
        }
    }

    let mut mesh = Mesh::over(RelayService::with_journal(APP, DOC, Tokens::new(), Arc::new(Failing)).expect("journal"));
    mesh.connect();
    mesh.join("alice", "alice-token");
    mesh.submit_text("alice", "Shared");
    assert_eq!(mesh.host.room().version(), 1, "the room is still authoritative");
    assert_eq!(mesh.relay.sequence(), 0, "nothing was made durable");
    assert!(mesh.relay.history().is_empty());

    let failed = mesh.host.take_events().into_iter().find_map(|event| match event {
        RelayEvent::CommitFailed { sequence, retryable, .. } => Some((sequence, retryable)),
        _ => None,
    });
    assert_eq!(failed, Some((0, true)), "the cabinet is told the durable point did not move");
    assert_eq!(mesh.host.committed(), 0);
}

#[test]
fn only_a_writing_room_with_the_right_ticket_registers() {
    let mut relay = RelayService::new(APP, DOC, Tokens::new());
    let register = |token: &str, app: &str, doc: &str| HostMsg::Register {
        token: Token::new(token),
        app: app.into(),
        doc: doc.into(),
        host_id: "host-1".into(),
        now: 0,
    };

    relay.receive_room(&register("viewer-host", APP, DOC).encode().expect("encode"), 0).expect("frame");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert!(matches!(answers.first(), Some(RelayMsg::Error { code, retryable: false, .. }) if code == "forbidden"));
    assert!(!relay.is_registered());

    relay.receive_room(&register("other-doc", APP, DOC).encode().expect("encode"), 0).expect("frame");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert!(matches!(answers.first(), Some(RelayMsg::Error { code, .. }) if code == "wrong_doc"));

    relay.receive_room(&register(HOST_TOKEN, "wordcraft", DOC).encode().expect("encode"), 0).expect("frame");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert!(matches!(answers.first(), Some(RelayMsg::Error { code, .. }) if code == "wrong_app"));

    relay.receive_room(&register("stale-host", APP, DOC).encode().expect("encode"), 0).expect("frame");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert!(matches!(answers.first(), Some(RelayMsg::Error { code, .. }) if code == "expired"));

    relay.receive_room(&register(HOST_TOKEN, APP, DOC).encode().expect("encode"), 0).expect("frame");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert_eq!(answers, vec![RelayMsg::Registered { host_id: "host-1".into(), app: APP.into(), doc: DOC.into(), sequence: 0 }]);
    assert!(relay.is_registered());

    // A commit moves the counter, and a room that registers again learns it.
    relay.receive_room(&HostMsg::Commit { body: "{}".into() }.encode().expect("encode"), 0).expect("commit");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert_eq!(answers, vec![RelayMsg::Committed { sequence: 1 }]);
    relay.receive_room(&register(HOST_TOKEN, APP, DOC).encode().expect("encode"), 0).expect("frame");
    let answers: Vec<RelayMsg> = relay.take_room().iter().map(|bytes| RelayMsg::decode(bytes).expect("relay message")).collect();
    assert!(matches!(answers.first(), Some(RelayMsg::Registered { sequence: 1, .. })));
}

#[test]
fn a_frame_the_relay_does_not_decode_is_refused_by_the_room() {
    let mut mesh = Mesh::new();
    mesh.connect();
    mesh.join("alice", "alice-token");
    assert_eq!(mesh.relay.peers().count(), 1);

    // Not a `ClientMsg`: the relay forwards it as text, the room refuses it and asks for the
    // socket to be closed. Nothing here decodes a `HostFrame`.
    let _ = mesh.events("alice");
    mesh.relay.receive_peer("alice", b"{\"type\":\"unknown\"}").expect("the relay forwards the bytes");
    mesh.settle();
    assert!(matches!(mesh.status("alice"), Status::Error { retryable: false, .. }));
    let events = mesh.events("alice");
    assert!(
        events.iter().any(|event| matches!(event, ClientEvent::Closed { retryable: false, .. })),
        "the room's refusal reaches the socket: {events:?}"
    );
    assert!(!mesh.relay.is_open("alice"), "the room asked for the socket to be closed");
    assert_eq!(mesh.relay.peers().count(), 0);
}

#[test]
fn an_answer_to_an_unknown_socket_is_dropped() {
    let mut relay = RelayService::new(APP, DOC, Tokens::new());
    let register = HostMsg::Register { token: Token::new(HOST_TOKEN), app: APP.into(), doc: DOC.into(), host_id: "host-1".into(), now: 0 };
    relay.receive_room(&register.encode().expect("encode"), 0).expect("register");
    let _ = relay.take_room();

    relay
        .receive_room(&HostMsg::Out { to: Route::One { client_id: "nobody".into() }, message: "{}".into() }.encode().expect("encode"), 0)
        .expect("route");
    assert!(relay.take_peer("nobody").is_empty(), "an unknown socket has nowhere to deliver");

    relay.peer_open("alice");
    let opened = relay.take_room();
    assert_eq!(RelayMsg::decode(&opened[0]).expect("relay message"), RelayMsg::PeerOpen { client_id: "alice".into() });
    relay.receive_room(&HostMsg::Out { to: Route::All, message: "{}".into() }.encode().expect("encode"), 0).expect("route");
    assert_eq!(relay.take_peer("alice"), vec![b"{}".to_vec()]);

    relay.receive_room(&HostMsg::ClosePeer { client_id: "alice".into(), reason: "refused".into() }.encode().expect("encode"), 0).expect("close");
    relay.receive_room(&HostMsg::Out { to: Route::All, message: "{}".into() }.encode().expect("encode"), 0).expect("route");
    assert!(relay.take_peer("alice").is_empty(), "a closed socket stops receiving");

    assert!(relay.receive_peer("alice", &[0xff, 0x00]).is_ok(), "a closed socket has no message to forward");
}

#[test]
fn the_envelope_round_trips_the_new_frames() {
    let commit = HostMsg::Commit { body: "{\"type\":\"frame\"}".into() };
    assert_eq!(HostMsg::decode(&commit.encode().expect("encode")).expect("decode"), commit);
    let committed = RelayMsg::Committed { sequence: 7 };
    assert_eq!(RelayMsg::decode(&committed.encode().expect("encode")).expect("decode"), committed);
    let failed = RelayMsg::CommitFailed { sequence: 7, message: "full".into(), retryable: true };
    assert_eq!(RelayMsg::decode(&failed.encode().expect("encode")).expect("decode"), failed);
}
