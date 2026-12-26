//! Conformance for the WebSocket transport over an in-memory pipe: two clients, the reconnect that
//! resends pending sets, presence fan-out, the viewer and the app token gate. The room is a real
//! `Host`, so a set the wire carries is the set the adapter applies to both engine replicas.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use deckcraft_collab_adapter::{
    APP, Audience, AuthError, Authenticator, Claims, Client, ClientEvent, ClientMsg, Endpoint, Host, LockTable, Op, PresenceEntry, PresenceFrame,
    PresenceKind, RejectCode, Role, RoomServer, Session, ShapeKey, Status, Token, WireError, retry_delay,
};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
use serde_json::json;

const DOC: &str = "deck-1";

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
    claims_with(sub, role, &format!("sid-{sub}"))
}

fn claims_with(sub: &str, role: Role, sid: &str) -> Claims {
    Claims { sub: sub.into(), app: APP.into(), doc: DOC.into(), role, sid: sid.into(), exp: u64::MAX }
}

/// A token table: the verifier a host would plug in. `bad` is not a key, so it fails like an
/// expired ticket. `alice-new-ticket` is the same account on a freshly issued cabinet session, so
/// it survives a revocation of `alice-token`.
struct Tokens(BTreeMap<&'static str, Claims>);

impl Tokens {
    fn new() -> Self {
        let mut table = BTreeMap::new();
        table.insert("alice-token", claims("alice", Role::Editor));
        table.insert("alice-new-ticket", claims_with("alice", Role::Editor, "sid-alice-2"));
        table.insert("bob-token", claims("bob", Role::Editor));
        table.insert("vic-token", claims("vic", Role::Viewer));
        table.insert("owner-token", claims("owner", Role::Owner));
        Tokens(table)
    }
}

impl Authenticator for Tokens {
    fn identify(&self, token: &Token, _now: u64) -> Result<Claims, AuthError> {
        self.0.get(token.expose()).cloned().ok_or_else(|| AuthError::invalid("the token is unknown"))
    }
}

/// Two clients and the room between them, over byte queues. The socket's `send`/`poll` pair is
/// collapsed into `send` + `pump`, which is exactly what a link loop does.
struct Net {
    server: RoomServer<Tokens>,
    clients: BTreeMap<String, Client>,
    inboxes: BTreeMap<String, VecDeque<Vec<u8>>>,
    lossy: BTreeSet<String>,
    now: u64,
}

impl Net {
    fn new() -> Self {
        let document = seed();
        let session = Session::new(engine_with(&document)).expect("session");
        Net {
            server: RoomServer::new(Host::new(session, LockTable::new(30)), Tokens::new(), APP, DOC),
            clients: BTreeMap::new(),
            inboxes: BTreeMap::new(),
            lossy: BTreeSet::new(),
            now: 0,
        }
    }

    fn join(&mut self, id: &str, token: &str) -> Result<(), WireError> {
        let endpoint = Endpoint::new("ws://test/ws", Token::new(token), id, DOC);
        let mut client = Client::new(endpoint);
        let auth = client.begin()?.ok_or(WireError::State("the client did not start"))?;
        self.clients.insert(id.into(), client);
        self.inboxes.entry(id.into()).or_default();
        self.send(id, auth)?;
        self.pump()
    }

    fn send(&mut self, id: &str, bytes: Vec<u8>) -> Result<(), WireError> {
        let deliveries = if self.server.has_peer(id) { self.server.receive(id, &bytes, self.now)? } else { self.server.accept(&bytes, self.now)? };
        self.route(deliveries);
        Ok(())
    }

    fn route(&mut self, deliveries: Vec<deckcraft_collab_adapter::Delivery>) {
        for delivery in deliveries {
            match delivery.to {
                Audience::One(client) => {
                    if !self.lossy.contains(&client) {
                        self.inboxes.entry(client).or_default().push_back(delivery.bytes);
                    }
                }
                Audience::AllExcept(author) => {
                    for (client, inbox) in &mut self.inboxes {
                        if client != &author && !self.lossy.contains(client) {
                            inbox.push_back(delivery.bytes.clone());
                        }
                    }
                }
                Audience::All => {
                    for (client, inbox) in &mut self.inboxes {
                        if !self.lossy.contains(client) {
                            inbox.push_back(delivery.bytes.clone());
                        }
                    }
                }
            }
        }
    }

    fn pump(&mut self) -> Result<(), WireError> {
        for _ in 0..64 {
            let ids: Vec<String> = self.clients.keys().cloned().collect();
            let mut progress = false;
            for id in ids {
                let batch: Vec<Vec<u8>> = self.inboxes.get_mut(&id).map(|queue| queue.drain(..).collect()).unwrap_or_default();
                for bytes in batch {
                    progress = true;
                    let Some(client) = self.clients.get_mut(&id) else { continue };
                    let replies = client.receive(&bytes, self.now)?;
                    for reply in replies {
                        self.send(&id, reply)?;
                    }
                }
            }
            if !progress {
                break;
            }
        }
        Ok(())
    }

    fn submit_text(&mut self, id: &str, text: &str) -> Result<(), WireError> {
        let shape = key(self.server.session().document().expect("the room document"));
        let set =
            deckcraft_collab_adapter::ChangeSet::new(format!("{id}:1"), self.server.version(), id, vec![Op::TextSet { shape, text: text.into() }]);
        let Some(bytes) = self.clients.get_mut(id).ok_or(WireError::State("no client"))?.submit(set)? else {
            return Ok(());
        };
        self.send(id, bytes)?;
        self.pump()
    }

    fn publish(&mut self, id: &str, slide: u64) -> Result<(), WireError> {
        let actor = id;
        let frame = PresenceFrame {
            entries: vec![PresenceEntry { actor: actor.into(), kind: PresenceKind::Slide, value: json!(slide), at: self.now }],
            ..PresenceFrame::default()
        };
        let Some(bytes) = self.clients.get_mut(id).ok_or(WireError::State("no client"))?.publish(frame)? else {
            return Ok(());
        };
        self.send(id, bytes)?;
        self.pump()
    }

    fn lock(&mut self, id: &str, scope: deckcraft_collab_adapter::Scope) -> Result<(), WireError> {
        let Some(bytes) = self.clients.get_mut(id).ok_or(WireError::State("no client"))?.lock(scope)? else {
            return Ok(());
        };
        self.send(id, bytes)?;
        self.pump()
    }

    fn disconnect(&mut self, id: &str) -> Result<(), WireError> {
        self.clients.get_mut(id).ok_or(WireError::State("no client"))?.disconnect("the socket dropped", self.now);
        let deliveries = self.server.disconnect(id)?;
        self.route(deliveries);
        self.pump()
    }

    fn reconnect(&mut self, id: &str) -> Result<(), WireError> {
        let Some(bytes) = self.clients.get_mut(id).ok_or(WireError::State("no client"))?.tick(self.now)? else {
            return Ok(());
        };
        self.send(id, bytes)?;
        self.pump()
    }

    fn events(&mut self, id: &str) -> Vec<ClientEvent> {
        self.clients.get_mut(id).map(Client::take_events).unwrap_or_default()
    }

    fn status(&self, id: &str) -> Status {
        self.clients.get(id).map(|client| client.status().clone()).unwrap_or(Status::Closed)
    }
}

#[test]
fn two_clients_converge_over_the_wire() {
    let mut net = Net::new();
    net.join("alice", "alice-token").expect("alice joins");
    assert_eq!(net.status("alice"), Status::Synced);
    let alice_events = net.events("alice");
    assert!(matches!(alice_events.first(), Some(ClientEvent::Ready { role: Role::Editor, version: 0, .. })));
    assert!(matches!(alice_events.get(1), Some(ClientEvent::Welcome { .. })));

    net.join("bob", "bob-token").expect("bob joins");
    net.publish("alice", 1).expect("presence");
    assert_eq!(net.events("bob").iter().filter(|event| matches!(event, ClientEvent::Presence { .. })).count(), 1);
    let presence = net.clients.get("bob").expect("bob").presence();
    assert_eq!(presence.get("alice", PresenceKind::Slide).and_then(|entry| entry.value.as_u64()), Some(1));

    net.submit_text("alice", "Shared").expect("alice types");
    let applied: Vec<ClientEvent> = net.events("bob").into_iter().filter(|event| matches!(event, ClientEvent::Apply { .. })).collect();
    let ClientEvent::Apply { version, set } = applied.first().expect("bob receives the accepted set") else { unreachable!() };
    assert_eq!(*version, 1);
    let mut replica = Session::new(engine_with(&seed())).expect("replica");
    replica.apply_remote(set.clone()).expect("apply");
    let room = serde_json::to_value(net.server.session().document()).expect("room document");
    let copy = serde_json::to_value(replica.document()).expect("replica document");
    assert_eq!(room, copy, "both replicas hold the same deck");
    assert_eq!(net.server.version(), 1);
}

#[test]
fn a_reconnect_resends_unconfirmed_sets_and_the_room_dedups_them() {
    let mut net = Net::new();
    net.join("alice", "alice-token").expect("join");
    // The room accepts the set, but its answer is lost with the socket.
    net.lossy.insert("alice".into());
    net.submit_text("alice", "Once").expect("submit");
    assert_eq!(net.server.version(), 1);
    assert_eq!(net.clients.get("alice").expect("alice").pending_len(), 1);

    net.lossy.clear();
    net.disconnect("alice").expect("the socket drops");
    assert!(matches!(net.status("alice"), Status::Offline { .. }));
    net.reconnect("alice").expect("too early: the backoff keeps the queue");
    assert!(matches!(net.status("alice"), Status::Offline { .. }));
    assert_eq!((retry_delay(1), retry_delay(7), retry_delay(99)), (500, 30_000, 30_000));
    net.now = retry_delay(1);
    net.reconnect("alice").expect("reconnect");
    assert_eq!(net.status("alice"), Status::Synced);
    let echoed = net.events("alice").into_iter().find(|event| matches!(event, ClientEvent::Applied { .. }));
    let Some(ClientEvent::Applied { version, replayed }) = echoed else { panic!("the resend is answered") };
    assert!(replayed, "the room recognised the duplicate set id");
    assert_eq!(version, 1, "a replay moves no version");
    assert_eq!(net.clients.get("alice").expect("alice").pending_len(), 0);
}

#[test]
fn a_set_queued_while_offline_travels_on_the_next_connection() {
    let mut net = Net::new();
    net.join("alice", "alice-token").expect("join");
    net.disconnect("alice").expect("drop");
    net.submit_text("alice", "Later").expect("queued");
    assert_eq!(net.server.version(), 0);
    assert_eq!((retry_delay(1), retry_delay(7), retry_delay(99)), (500, 30_000, 30_000));
    net.now = retry_delay(1);
    net.reconnect("alice").expect("reconnect");
    assert_eq!(net.server.version(), 1);
    let document = net.server.session().document().expect("room document");
    let text = document.slides[0].shapes[0].text.as_ref().map(deckcraft_model::TextBody::text).unwrap_or_default();
    assert_eq!(text, "Later");
    assert_eq!(net.status("alice"), Status::Synced);
}

#[test]
fn the_room_fans_presence_out_to_everyone_but_the_author() {
    let mut net = Net::new();
    net.join("alice", "alice-token").expect("alice");
    net.join("bob", "bob-token").expect("bob");
    net.publish("alice", 2).expect("publish");
    assert!(net.events("alice").iter().all(|event| !matches!(event, ClientEvent::Presence { .. })), "the author is not echoed");
    assert!(matches!(net.events("bob").last(), Some(ClientEvent::Presence { .. })));
    net.disconnect("bob").expect("bob leaves the socket");
    let left = net.events("alice").into_iter().any(|event| matches!(event, ClientEvent::Left { client_id } if client_id == "bob"));
    assert!(left, "the panel is told the peer is gone");
    assert_eq!(net.server.version(), 0, "presence never moves a version");
}

#[test]
fn a_viewer_is_refused_on_the_wire_but_reads() {
    let mut net = Net::new();
    net.join("vic", "vic-token").expect("viewer joins");
    assert!(matches!(net.status("vic"), Status::Synced));
    net.submit_text("vic", "nope").expect("sent");
    let rejected = net.events("vic").into_iter().find_map(|event| match event {
        ClientEvent::Rejected { reject } => Some(reject),
        _ => None,
    });
    let reject = rejected.expect("a refusal");
    assert_eq!(reject.code, RejectCode::Forbidden);
    assert_eq!(net.server.version(), 0);
    net.publish("vic", 1).expect("a viewer publishes presence");
    assert!(net.events("vic").is_empty(), "presence is not failed back");
}

#[test]
fn a_demoted_editor_is_refused_on_its_next_frame() {
    let mut net = Net::new();
    net.join("alice", "alice-token").expect("alice");
    net.join("bob", "bob-token").expect("bob");
    net.lock("alice", deckcraft_collab_adapter::Scope::presentation()).expect("alice takes the slide list");
    let held = net.events("alice").into_iter().any(|event| matches!(event, ClientEvent::Locked { holder: None, .. }));
    assert!(held, "the editor holds the scope");

    // The room demotes the live peer; its next frame is gated with the new role, no reconnect.
    assert_eq!(net.server.grant("alice", Role::Viewer), Some(Role::Editor));

    // A viewer may not hold a structural lock, so the demotion released it.
    net.lock("bob", deckcraft_collab_adapter::Scope::presentation()).expect("bob asks for it");
    let granted = net.events("bob").into_iter().any(|event| matches!(event, ClientEvent::Locked { holder: None, .. }));
    assert!(granted, "the demoted peer's scope is free");

    // Its next set is refused and the room does not move.
    net.submit_text("alice", "after the demotion").expect("sent");
    let reject = net
        .events("alice")
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::Rejected { reject } => Some(reject),
            _ => None,
        })
        .expect("the room refuses a viewer");
    assert_eq!(reject.code, RejectCode::Forbidden);
    assert_eq!(net.server.version(), 0, "a refused set moves nothing");

    // The demotion survives a reconnect on the old ticket: the roster, not the token, decides.
    net.disconnect("alice").expect("the socket drops");
    net.now = retry_delay(1);
    net.reconnect("alice").expect("alice reconnects");
    net.events("alice"); // the reconnect re-asks for the scope it held and is refused
    net.submit_text("alice", "still refused").expect("sent");
    let reject = net
        .events("alice")
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::Rejected { reject } => Some(reject),
            _ => None,
        })
        .expect("the reconnect does not restore the write");
    assert_eq!(reject.code, RejectCode::Forbidden);
}

#[test]
fn a_revoked_editor_is_closed_and_cannot_rejoin_with_the_same_ticket() {
    let mut net = Net::new();
    net.join("alice", "alice-token").expect("alice");
    net.join("bob", "bob-token").expect("bob");
    net.publish("alice", 3).expect("presence");
    assert!(net.clients.get("bob").expect("bob").presence().latest().any(|entry| entry.actor == "alice"), "bob sees alice");

    let deliveries = net.server.revoke("alice", "access revoked").expect("revoke");
    net.route(deliveries);
    net.pump().expect("deliveries");

    assert!(!net.server.has_peer("alice"), "the revoked socket is gone");
    let closed = net.events("alice").into_iter().any(|event| matches!(event, ClientEvent::Closed { retryable: false, .. }));
    assert!(closed, "the revoked participant is closed with a reason");
    assert!(matches!(net.status("alice"), Status::Error { retryable: false, .. }), "it does not retry");

    // The other participants lose its presence entry, through the removal frame the host fans out.
    let removed = net.events("bob").into_iter().any(|event| match event {
        ClientEvent::Presence { frame } => frame.removed.iter().any(|removal| removal.actor == "alice"),
        _ => false,
    });
    assert!(removed, "bob is told alice's session ended");
    assert!(net.clients.get("bob").expect("bob").presence().latest().all(|entry| entry.actor != "alice"), "alice's presence entry is gone");

    // The revoked ticket cannot rejoin; a ticket the cabinet issues afterwards is a new `sid`.
    let error = net.join("alice", "alice-token").expect_err("the revoked ticket is refused");
    assert!(matches!(error, WireError::Auth(AuthError { code: "revoked", .. })));
    net.join("alice-new", "alice-new-ticket").expect("a new ticket is admitted again");
}

#[test]
fn only_the_owner_closes_the_room() {
    let mut net = Net::new();
    net.join("bob", "bob-token").expect("bob");
    net.join("owner", "owner-token").expect("owner");

    // An editor cannot close: its own socket is answered and nothing moves.
    let answer = net.server.close("bob", "not mine to end").expect("answered");
    net.route(answer);
    net.pump().expect("deliveries");
    let code = net
        .events("bob")
        .into_iter()
        .find_map(|event| match event {
            ClientEvent::Error { code, .. } => Some(code),
            _ => None,
        })
        .expect("a refusal");
    assert_eq!(code, "forbidden");
    assert!(!net.server.is_closed(), "a stranger's request closes nothing");
    assert!(net.server.has_peer("owner"));

    // The owner ends the session: every socket is closed and nobody joins afterwards.
    let deliveries = net.server.close("owner", "the owner ended the session").expect("closed");
    net.route(deliveries);
    net.pump().expect("deliveries");
    assert!(net.server.is_closed());
    for id in ["bob", "owner"] {
        assert!(matches!(net.status(id), Status::Error { retryable: false, .. }), "{id} is closed");
    }
    let error = net.join("carol", "bob-token").expect_err("a closed room admits nobody");
    assert!(matches!(error, WireError::Auth(AuthError { code: "closed", .. })));
}

#[test]
fn a_token_for_another_application_is_refused() {
    let mut net = Net::new();
    let auth =
        ClientMsg::Auth { token: Token::new("alice-token"), client_id: "alice".into(), app: "wordcraft".into(), doc: DOC.into(), last_version: None };
    let error = net.server.accept(&auth.encode().expect("encode"), 0).expect_err("another app");
    assert!(matches!(error, WireError::Auth(_)));
    assert!(!format!("{error}").contains("alice-token"), "the token never reaches an error");

    let unknown =
        ClientMsg::Auth { token: Token::new("not-a-token"), client_id: "alice".into(), app: APP.into(), doc: DOC.into(), last_version: None };
    let error = net.server.accept(&unknown.encode().expect("encode"), 0).expect_err("unknown token");
    assert!(!format!("{error}").contains("not-a-token"));
    let token = Token::new("s3cret");
    assert_eq!(format!("{token:?}"), "Token(<redacted>)");
    assert!(!format!("{:?}", Endpoint::new("ws://test/ws", token, "alice", DOC)).contains("s3cret"));
}
