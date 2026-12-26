//! Conformance for the relay link: the room registers at a `wss://` relay, the relay multiplexes
//! client sockets into it, and the frames are the same ones a direct socket carries.
//!
//! The relay double below decodes the host's envelope only: a client message travels as an opaque
//! string, exactly as a real relay routes it. The clients are the adapter's own `Client` state
//! machine, so a set the wire carries is the set the room applies to the shared deck.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use deckcraft_collab_adapter::{
    APP, AuthError, Authenticator, Claims, Client, ClientEvent, Dial, Host, HostMsg, Link, LinkError, LinkEvent, LockTable, NativeDial, Op,
    PresenceEntry, PresenceFrame, PresenceKind, RejectCode, RelayEndpoint, RelayEvent, RelayHost, RelayMsg, RelayStatus, RelayUrl, Role, RoomServer,
    Route, Scope, ServerMsg, Session, ShapeKey, Status, Token,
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

fn claims(sub: &str, role: Role, exp: u64) -> Claims {
    Claims { sub: sub.into(), app: APP.into(), doc: DOC.into(), role, sid: format!("sid-{sub}"), exp }
}

/// The same token table the direct-socket suite uses, plus the host's own ticket: a relay checks
/// the room's token with the same verifier the room checks its peers with.
struct Tokens(BTreeMap<&'static str, Claims>);

impl Tokens {
    fn new() -> Self {
        let mut table = BTreeMap::new();
        table.insert("alice-token", claims("alice", Role::Editor, u64::MAX));
        table.insert("bob-token", claims("bob", Role::Editor, u64::MAX));
        table.insert("vic-token", claims("vic", Role::Viewer, u64::MAX));
        table.insert(HOST_TOKEN, claims("host", Role::Owner, u64::MAX));
        table.insert("stale-host-token", claims("host", Role::Owner, 10));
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

    fn bytes(&self, message: RelayMsg) {
        self.push(LinkEvent::Bytes(message.encode().expect("relay message")));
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
    fn dial(&self, _url: &RelayUrl) -> Result<Box<dyn Link>, LinkError> {
        *self.dials.lock().expect("dials") += 1;
        self.push(LinkEvent::Open);
        Ok(Box::new(HubLink { hub: self.clone(), closed: false }))
    }
}

/// The relay double: it decodes the host's envelope, keeps one `Client` per virtual socket and
/// routes an answer by audience. It never decodes a client message or a host frame.
struct Relay {
    hub: Hub,
    registered: Option<String>,
    clients: BTreeMap<String, Client>,
    inboxes: BTreeMap<String, VecDeque<Vec<u8>>>,
    closed: BTreeMap<String, String>,
    tokens: Tokens,
    now: u64,
    /// The double's durable counter: this suite only needs the room to see the acknowledgment.
    sequence: u64,
}

impl Relay {
    fn new(hub: Hub) -> Self {
        Relay {
            hub,
            registered: None,
            clients: BTreeMap::new(),
            inboxes: BTreeMap::new(),
            closed: BTreeMap::new(),
            tokens: Tokens::new(),
            now: 0,
            sequence: 0,
        }
    }

    /// Everything the room wrote. A register is answered; an answer is routed.
    fn drain(&mut self) {
        for bytes in self.hub.sent() {
            match HostMsg::decode(&bytes).expect("host message") {
                HostMsg::Register { token, app, doc, host_id, now } => match self.tokens.identify(&token, now) {
                    Ok(claims) if claims.app == app && claims.doc == doc => {
                        self.registered = Some(host_id.clone());
                        self.hub.bytes(RelayMsg::Registered { host_id, app, doc, sequence: self.sequence });
                        for client_id in self.clients.keys() {
                            self.hub.bytes(RelayMsg::PeerOpen { client_id: client_id.clone() });
                        }
                    }
                    Ok(_) => self.hub.bytes(RelayMsg::Close { reason: "the token is for another application or document".into(), retryable: true }),
                    Err(error) => self.hub.bytes(RelayMsg::Close { reason: error.message.into(), retryable: error.retryable }),
                },
                HostMsg::Out { to, message } => self.route(to, message),
                HostMsg::Commit { .. } => {
                    self.sequence = self.sequence.saturating_add(1);
                    self.hub.bytes(RelayMsg::Committed { sequence: self.sequence });
                }
                HostMsg::ClosePeer { client_id, reason } => {
                    // The two answers the room wrote before this frame are still delivered; the
                    // socket is marked closed so nothing new is routed into it.
                    self.closed.insert(client_id, reason);
                }
                HostMsg::Ping { ts } => self.hub.bytes(RelayMsg::Pong { ts }),
                HostMsg::Leave => self.registered = None,
            }
        }
    }

    fn route(&mut self, to: Route, message: String) {
        let bytes = message.into_bytes();
        match to {
            Route::One { client_id } => {
                if !self.closed.contains_key(&client_id) {
                    self.inboxes.entry(client_id).or_default().push_back(bytes);
                }
            }
            Route::AllExcept { client_id } => {
                for (id, inbox) in &mut self.inboxes {
                    if id != &client_id && !self.closed.contains_key(id) {
                        inbox.push_back(bytes.clone());
                    }
                }
            }
            Route::All => {
                for (id, inbox) in &mut self.inboxes {
                    if !self.closed.contains_key(id) {
                        inbox.push_back(bytes.clone());
                    }
                }
            }
        }
    }

    /// A client socket opens and says who it is: the relay opens the virtual socket and hands the
    /// first client frame to the room unchanged.
    fn join(&mut self, client_id: &str, token: &str) {
        let endpoint = deckcraft_collab_adapter::Endpoint::new(URL, Token::new(token), client_id, DOC);
        let mut client = Client::new(endpoint);
        let auth = client.begin().expect("begin").expect("auth frame");
        self.clients.insert(client_id.into(), client);
        self.inboxes.entry(client_id.into()).or_default();
        self.hub.bytes(RelayMsg::PeerOpen { client_id: client_id.into() });
        self.hub.bytes(RelayMsg::Peer { client_id: client_id.into(), message: String::from_utf8(auth).expect("utf8") });
    }

    fn relay_from_client(&mut self, client_id: &str, bytes: Vec<u8>) {
        self.hub.bytes(RelayMsg::Peer { client_id: client_id.into(), message: String::from_utf8(bytes).expect("utf8") });
    }

    /// Hand every queued answer to its client and forward what the client replies with.
    fn deliver(&mut self) -> bool {
        let mut progress = false;
        let ids: Vec<String> = self.inboxes.keys().cloned().collect();
        for id in ids {
            let batch: Vec<Vec<u8>> = self.inboxes.get_mut(&id).map(|queue| queue.drain(..).collect()).unwrap_or_default();
            for bytes in batch {
                progress = true;
                let Some(client) = self.clients.get_mut(&id) else { continue };
                let replies = client.receive(&bytes, self.now).expect("client receive");
                for reply in replies {
                    self.relay_from_client(&id, reply);
                }
            }
        }
        progress
    }

    fn close_socket(&mut self, client_id: &str) {
        self.clients.remove(client_id);
        self.hub.bytes(RelayMsg::PeerClosed { client_id: client_id.into() });
    }

    fn events(&mut self, client_id: &str) -> Vec<ClientEvent> {
        self.clients.get_mut(client_id).map(Client::take_events).unwrap_or_default()
    }

    fn status(&self, client_id: &str) -> Status {
        self.clients.get(client_id).map(|client| client.status().clone()).unwrap_or(Status::Closed)
    }
}

/// The room, its relay and the sockets between them.
struct Mesh {
    host: RelayHost<Tokens>,
    relay: Relay,
    hub: Hub,
    now: u64,
}

impl Mesh {
    /// A room on the seed deck, registering with `token`. Nothing is dialed yet.
    fn new(token: &str) -> Self {
        let document = seed();
        let room = RoomServer::new(Host::new(Session::new(engine_with(&document)).expect("session"), LockTable::new(30)), Tokens::new(), APP, DOC);
        let hub = Hub::default();
        let endpoint = RelayEndpoint::new(URL, Token::new(token), "host-1").expect("endpoint");
        Mesh { host: RelayHost::new(room, endpoint), relay: Relay::new(hub.clone()), hub, now: 0 }
    }

    fn connect(&mut self) {
        self.host.connect(&self.hub.clone(), self.now).expect("dial");
        self.settle();
    }

    /// Every hop makes one pass, enough rounds to drain the loop: host → relay → clients → relay
    /// → host. The operations are idempotent, so a fixed count is deterministic.
    fn settle(&mut self) {
        for _ in 0..16 {
            self.relay.drain();
            self.host.pump(self.now);
            self.relay.deliver();
        }
    }

    fn join(&mut self, client_id: &str, token: &str) {
        self.relay.join(client_id, token);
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
        let bytes = self.relay.clients.get_mut(client_id).expect("client").submit(set).expect("submit").expect("live");
        self.relay.relay_from_client(client_id, bytes);
        self.settle();
    }
}

#[test]
fn the_room_registers_over_a_secure_relay_and_two_clients_converge() {
    let mut mesh = Mesh::new(HOST_TOKEN);
    assert!(RelayUrl::parse(URL).expect("a wss url").is_secure());
    assert_eq!(RelayUrl::parse("wss://").expect_err("no host").to_string(), "unsupported url: the relay url has no host");
    assert!(RelayUrl::parse("https://relay.test/room").is_err(), "only a websocket url is dialed");

    assert_eq!(mesh.host.status(), &RelayStatus::Closed);
    mesh.connect();
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 0 }, "the room is registered");
    assert_eq!(mesh.hub.dials(), 1);
    assert_eq!(mesh.host.take_events().first(), Some(&RelayEvent::Registered { host_id: "host-1".into(), sequence: 0 }));

    mesh.join("alice", "alice-token");
    assert_eq!(mesh.relay.status("alice"), Status::Synced);
    let ready = mesh.relay.events("alice");
    assert!(matches!(ready.first(), Some(ClientEvent::Ready { role: Role::Editor, version: 0, .. })));
    assert!(matches!(ready.get(1), Some(ClientEvent::Welcome { version: 0, .. })), "a join is answered with the room's image");
    mesh.join("bob", "bob-token");
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 2 });

    mesh.submit_text("alice", "Shared");
    assert_eq!(mesh.host.room().version(), 1);
    let applied = mesh.relay.events("bob").into_iter().find_map(|event| match event {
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
}

#[test]
fn a_relay_that_closes_the_room_reconnects_after_the_backoff() {
    let mut mesh = Mesh::new(HOST_TOKEN);
    mesh.connect();
    mesh.join("alice", "alice-token");
    mesh.submit_text("alice", "Once");
    assert_eq!(mesh.host.room().version(), 1);

    // The socket dies without a frame: the room retires its peers and schedules the redial.
    mesh.hub.push(LinkEvent::Closed { reason: "the relay dropped the socket".into() });
    mesh.settle();
    assert!(matches!(mesh.host.status(), RelayStatus::Offline { attempt: 1, .. }), "the redial is scheduled");
    assert_eq!(mesh.host.open().len(), 0, "every virtual socket died with the link");
    assert_eq!(mesh.host.room().session().version(), 1, "the document survives");
    mesh.relay.clients.remove("alice");
    mesh.relay.inboxes.remove("alice");

    // Too early: the backoff keeps the room offline.
    mesh.host.tick(&mesh.hub.clone(), mesh.now).expect("early tick");
    assert_eq!(mesh.hub.dials(), 1);
    mesh.now = deckcraft_collab_adapter::retry_delay(1);
    mesh.host.tick(&mesh.hub.clone(), mesh.now).expect("redial");
    mesh.settle();
    assert_eq!(mesh.hub.dials(), 2, "the second dial is the reconnect");
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 0 }, "the room re-registers under the same id");
    assert_eq!(mesh.host.room().version(), 1, "the same room, not a fresh one");

    // The client's own socket went with the link; it reconnects to the re-registered room.
    mesh.join("alice", "alice-token");
    assert_eq!(mesh.relay.status("alice"), Status::Synced);
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 1 });
}

#[test]
fn an_expired_cabinet_token_is_refused_and_a_fresh_one_registers() {
    let mut mesh = Mesh::new("stale-host-token");
    mesh.now = 20; // past the host ticket's exp
    mesh.connect();
    assert_eq!(mesh.host.status(), &RelayStatus::Closed, "the relay refused the expired ticket");
    assert!(
        mesh.host.take_events().iter().any(|event| matches!(event, RelayEvent::Retired { retryable: false, .. })),
        "the same ticket cannot be retried: the cabinet has to issue a fresh one"
    );

    // The cabinet exchange hands the host a new token; that is the transition back to a redial.
    mesh.host.refresh(Token::new(HOST_TOKEN), mesh.now);
    mesh.host.tick(&mesh.hub.clone(), mesh.now).expect("redial with the fresh token");
    mesh.settle();
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 0 });
    assert_eq!(mesh.hub.dials(), 2, "the expired ticket is replaced, the room is the same");
}

#[test]
fn a_viewer_is_refused_over_the_relay_and_an_editor_takes_the_lock() {
    let mut mesh = Mesh::new(HOST_TOKEN);
    mesh.connect();
    mesh.join("alice", "alice-token");
    mesh.join("vic", "vic-token");

    // A viewer cannot take a write lock and cannot submit a structural step.
    let bytes = mesh.relay.clients.get_mut("vic").expect("vic").lock(Scope::presentation()).expect("lock").expect("live");
    mesh.relay.relay_from_client("vic", bytes);
    mesh.settle();
    let rejected = mesh.relay.events("vic").into_iter().find_map(|event| match event {
        ClientEvent::Rejected { reject } => Some(reject),
        _ => None,
    });
    assert_eq!(rejected.expect("the lock is refused").code, RejectCode::Forbidden);
    let set = deckcraft_collab_adapter::ChangeSet::new("vic:0", 0, "vic", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let bytes = mesh.relay.clients.get_mut("vic").expect("vic").submit(set).expect("submit").expect("live");
    mesh.relay.relay_from_client("vic", bytes);
    mesh.settle();
    assert_eq!(mesh.host.room().version(), 0, "a refused set moves nothing");

    // An editor takes the presentation lock over the wire, then the structural step applies.
    let bytes = mesh.relay.clients.get_mut("alice").expect("alice").lock(Scope::presentation()).expect("lock").expect("live");
    mesh.relay.relay_from_client("alice", bytes);
    mesh.settle();
    let locked = mesh.relay.events("alice").into_iter().find_map(|event| match event {
        ClientEvent::Locked { scope, holder, expires_at } => Some((scope, holder, expires_at)),
        _ => None,
    });
    let (scope, holder, expires_at) = locked.expect("the lock is granted");
    assert_eq!(scope, Scope::presentation());
    assert_eq!(holder, None, "no other session kept it");
    assert_eq!(expires_at, mesh.now + 30, "the TTL is the room's");
    assert_eq!(mesh.relay.clients.get("alice").expect("alice").held().len(), 1);

    let set = deckcraft_collab_adapter::ChangeSet::new("alice:0", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let bytes = mesh.relay.clients.get_mut("alice").expect("alice").submit(set).expect("submit").expect("live");
    mesh.relay.relay_from_client("alice", bytes);
    mesh.settle();
    assert_eq!(mesh.host.room().version(), 1, "with the lock the step applies");
    assert_eq!(mesh.host.room().session().document().expect("doc").slides.len(), 2);

    // The unlock frees the scope and the panel hears it.
    let bytes = mesh.relay.clients.get_mut("alice").expect("alice").unlock(Scope::presentation()).expect("unlock");
    mesh.relay.relay_from_client("alice", bytes);
    mesh.settle();
    assert!(mesh.relay.events("alice").iter().any(|event| matches!(event, ClientEvent::Unlocked { released: true })));
    assert!(mesh.host.room().session().document().is_some());
}

#[test]
fn a_socket_the_relay_drops_takes_its_presence_out_of_the_panel() {
    let mut mesh = Mesh::new(HOST_TOKEN);
    mesh.connect();
    mesh.join("alice", "alice-token");
    mesh.join("bob", "bob-token");

    let frame = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Slide, value: json!(1), at: 0 }],
        ..PresenceFrame::default()
    };
    let bytes = mesh.relay.clients.get_mut("alice").expect("alice").publish(frame).expect("publish").expect("live");
    mesh.relay.relay_from_client("alice", bytes);
    mesh.settle();
    assert!(mesh.relay.events("bob").iter().any(|event| matches!(event, ClientEvent::Presence { .. })));
    assert_eq!(mesh.host.room().session().presence().get("alice", PresenceKind::Slide).map(|entry| entry.value.clone()), Some(json!(1)));

    mesh.relay.close_socket("alice");
    mesh.settle();
    assert!(mesh.relay.events("bob").iter().any(|event| matches!(event, ClientEvent::Left { client_id } if client_id == "alice")));
    assert_eq!(mesh.host.room().session().presence().get("alice", PresenceKind::Slide), None, "the panel loses the peer");
    assert_eq!(mesh.host.room().version(), 0, "presence never moves a version");
    assert_eq!(mesh.host.status(), &RelayStatus::Live { peers: 1 });
}

#[test]
fn an_unknown_token_never_becomes_a_socket() {
    let mut mesh = Mesh::new(HOST_TOKEN);
    mesh.connect();
    mesh.join("mallory", "not-a-token");

    let error = mesh.relay.events("mallory").into_iter().find_map(|event| match event {
        ClientEvent::Error { code, retryable, .. } => Some((code, retryable)),
        _ => None,
    });
    assert_eq!(error, Some(("invalid".into(), false)), "the refused peer is told why");
    assert!(mesh.relay.closed.contains_key("mallory"), "the relay is asked to stop it");
    assert_eq!(mesh.host.room().peer_count(), 0, "no socket was created");
    assert_eq!(mesh.host.room().version(), 0);
    assert!(mesh.host.take_events().iter().any(|event| matches!(event, RelayEvent::PeerRefused { client_id, .. } if client_id == "mallory")));
}

#[test]
fn a_native_link_refuses_a_secure_url_instead_of_downgrading() {
    let error = match NativeDial.dial(&RelayUrl::parse("wss://relay.test/room").expect("url")) {
        Ok(_) => panic!("a plain link cannot terminate TLS"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("TLS termination"), "the reason names the seam: {error}");
    let error = deckcraft_collab_adapter::RelayEndpoint::new("ws://relay.test/room", Token::new(HOST_TOKEN), "").expect_err("a host id is required");
    assert!(error.to_string().contains("host id"));
    let endpoint = deckcraft_collab_adapter::RelayEndpoint::new("ws://relay.test:9000/room", Token::new(HOST_TOKEN), "host-1").expect("a plain url");
    assert_eq!(endpoint.url().as_str(), "ws://relay.test:9000/room");
    assert!(!format!("{endpoint:?}").contains(HOST_TOKEN), "the token never reaches a log");
}

#[test]
fn the_relay_envelope_round_trips_and_never_carries_the_token_in_debug() {
    let register = HostMsg::Register { token: Token::new(HOST_TOKEN), app: APP.into(), doc: DOC.into(), host_id: "host-1".into(), now: 0 };
    assert_eq!(HostMsg::decode(&register.encode().expect("encode")).expect("decode"), register);
    assert!(!format!("{register:?}").contains(HOST_TOKEN));

    let out = HostMsg::Out { to: Route::One { client_id: "alice".into() }, message: "{}".into() };
    assert_eq!(HostMsg::decode(&out.encode().expect("encode")).expect("decode"), out);
    let region = RelayMsg::Peer { client_id: "alice".into(), message: "{\"type\":\"frame\"}".into() };
    assert_eq!(RelayMsg::decode(&region.encode().expect("encode")).expect("decode"), region);
    let error = RelayMsg::decode(b"not json").expect_err("a broken frame is a protocol error");
    assert!(error.to_string().contains("expected"), "serde names the problem: {error}");

    // A wrong application or document is a protocol error the host's loop turns into a redial.
    let mut host = RelayHost::new(
        RoomServer::new(Host::new(Session::new(engine_with(&seed())).expect("session"), LockTable::new(30)), Tokens::new(), APP, DOC),
        RelayEndpoint::new(URL, Token::new(HOST_TOKEN), "host-1").expect("endpoint"),
    );
    let wrong = RelayMsg::Registered { host_id: "host-1".into(), app: "wordcraft".into(), doc: DOC.into(), sequence: 0 };
    assert!(host.receive(&wrong.encode().expect("encode"), 0).is_err(), "another application is not this room");
    let ok = RelayMsg::Registered { host_id: "host-1".into(), app: APP.into(), doc: DOC.into(), sequence: 0 };
    assert!(host.receive(&ok.encode().expect("encode"), 0).expect("ok").is_empty());
    assert!(host.status().is_live());
    let _ = ServerMsg::Pong { ts: 0 };
}
