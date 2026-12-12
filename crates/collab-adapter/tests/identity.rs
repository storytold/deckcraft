//! Conformance for the JWT exchange and the cabinet identity: a signed token resolves to the peer
//! the room speaks for, expires on the room's clock, and cannot be borrowed under another actor.
//! The verifier is the real [`JwtAuthenticator`]; the room is the real [`Host`], so a refused set
//! leaves the authoritative document and version untouched.

use std::sync::Arc;

use deckcraft_collab_adapter::{
    APP, AuthError, Authenticator, ChangeSet, Client, ClientEvent, ClientMsg, Delivery, Endpoint, Host, JwtAuthenticator, JwtClaims, LockTable, Op,
    PresenceEntry, PresenceFrame, PresenceKind, RejectCode, Role, RoomServer, ServerMsg, Session, ShapeKey, Token, WireError,
};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
use serde_json::json;

const DOC: &str = "deck-1";
const SECRET: &[u8] = b"cabinet-test-secret";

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

fn cabinet() -> JwtAuthenticator {
    JwtAuthenticator::new(SECRET, APP, DOC)
}

fn claims(sub: &str, role: Role, exp: u64) -> JwtClaims {
    JwtClaims { sub: sub.into(), app: APP.into(), doc: DOC.into(), role, sid: format!("sid-{sub}"), iat: 1_000, exp }
}

fn alice(exp: u64) -> JwtClaims {
    claims("alice", Role::Editor, exp)
}

fn room(auth: JwtAuthenticator) -> RoomServer<JwtAuthenticator> {
    let session = Session::new(engine_with(&seed())).expect("session");
    RoomServer::new(Host::new(session, LockTable::new(30)), auth, APP, DOC)
}

fn auth_frame(token: &Token, client_id: &str) -> Vec<u8> {
    ClientMsg::Auth { token: token.clone(), client_id: client_id.into(), app: APP.into(), doc: DOC.into(), last_version: None }
        .encode()
        .expect("encode")
}

fn submit_frame(id: &str, actor: &str, shape: ShapeKey, text: &str) -> Vec<u8> {
    let set = ChangeSet::new(id, 0, actor, vec![Op::TextSet { shape, text: text.into() }]);
    ClientMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Submit { set } }.encode().expect("encode")
}

fn delivery_message(delivery: &Delivery) -> ServerMsg {
    ServerMsg::decode(&delivery.bytes).expect("decode")
}

fn base64url(text: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in text.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let combined = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        out.push(ALPHABET[((combined >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((combined >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((combined >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(combined & 0x3f) as usize] as char);
        }
    }
    out
}

fn assert_auth_code(error: WireError, code: &str) {
    match error {
        WireError::Auth(AuthError { code: actual, .. }) => assert_eq!(actual, code),
        other => panic!("expected an auth refusal, got {other:?}"),
    }
}

#[test]
fn a_signed_token_round_trips_into_the_cabinet_identity() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let identity = auth.identify(&token, 1_500).expect("identify");
    assert_eq!(
        identity,
        deckcraft_collab_adapter::Claims {
            sub: "alice".into(),
            app: APP.into(),
            doc: DOC.into(),
            role: Role::Editor,
            sid: "sid-alice".into(),
            exp: 2_000
        }
    );
}

#[test]
fn a_tampered_signature_is_refused() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let mut parts: Vec<&str> = token.expose().split('.').collect();
    let signature = parts.pop().expect("signature");
    let mut flipped: Vec<char> = signature.chars().collect();
    if let Some(first) = flipped.first_mut() {
        *first = if *first == 'A' { 'B' } else { 'A' };
    }
    let flipped: String = flipped.into_iter().collect();
    parts.push(flipped.as_str());
    let forged = Token::new(parts.join("."));
    assert!(matches!(auth.verify(&forged, 1_000), Err(AuthError { code: "signature", .. })));
}

#[test]
fn an_expired_token_is_refused() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    assert!(matches!(auth.verify(&token, 2_000), Err(AuthError { code: "expired", .. })));
    assert!(auth.verify(&token, 1_999).is_ok());
}

#[test]
fn a_token_for_another_app_or_document_is_refused() {
    let auth = cabinet();
    let mut other_app = alice(2_000);
    other_app.app = "wordcraft".into();
    let token = auth.issue(&other_app).expect("issue");
    assert!(matches!(auth.verify(&token, 1_000), Err(AuthError { code: "wrong_app", .. })));

    let mut other_doc = alice(2_000);
    other_doc.doc = "deck-2".into();
    let token = auth.issue(&other_doc).expect("issue");
    assert!(matches!(auth.verify(&token, 1_000), Err(AuthError { code: "wrong_doc", .. })));
}

#[test]
fn an_unsigned_token_is_refused_before_its_payload_is_trusted() {
    let auth = cabinet();
    let header = base64url(br#"{"alg":"none","typ":"JWT"}"#);
    let payload = base64url(&serde_json::to_vec(&alice(2_000)).expect("payload"));
    let token = Token::new(format!("{header}.{payload}."));
    assert!(matches!(auth.verify(&token, 1_000), Err(AuthError { code: "unsupported", .. })));
}

#[test]
fn the_room_welcomes_the_identity_the_token_carries() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let mut server = room(cabinet());
    let deliveries = server.accept(&auth_frame(&token, "alice"), 1_000).expect("accept");
    assert_eq!(deliveries.len(), 2);
    match delivery_message(&deliveries[0]) {
        ServerMsg::Welcome { actor, session_id, role, app, version, expires_at } => {
            assert_eq!(actor, "alice");
            assert_eq!(session_id, "sid-alice");
            assert_eq!(role, Role::Editor);
            assert_eq!(app, APP);
            assert_eq!(version, 0);
            assert_eq!(expires_at, 2_000);
        }
        other => panic!("expected welcome, got {other:?}"),
    }
    assert!(server.has_peer("alice"));
    assert!(!deliveries[1].bytes.windows(token.expose().len()).any(|window| window == token.expose().as_bytes()));
}

#[test]
fn the_client_records_the_cabinet_identity_from_the_welcome() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let mut server = room(cabinet());
    let mut client = Client::new(Endpoint::new("ws://test/ws", token.clone(), "alice", DOC));
    let first = client.begin().expect("begin").expect("auth frame");
    let deliveries = server.accept(&first, 1_000).expect("accept");
    for delivery in &deliveries {
        client.receive(&delivery.bytes, 1_000).expect("client accepts");
    }
    let events = client.take_events();
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::Ready { actor, session_id, role: Role::Editor, expires_at: 2_000, .. }
            if actor.as_str() == "alice" && session_id.as_str() == "sid-alice"
    )));
}

#[test]
fn an_expired_token_is_refused_at_the_door() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let mut server = room(cabinet());
    assert_auth_code(server.accept(&auth_frame(&token, "alice"), 2_000).expect_err("refused"), "expired");
    assert!(!server.has_peer("alice"));
}

#[test]
fn a_peer_cannot_submit_under_another_actor() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let mut server = room(cabinet());
    server.accept(&auth_frame(&token, "alice"), 1_000).expect("accept");
    let shape = key(server.session().document().expect("the room document"));

    let spoofed = submit_frame("set-1", "bob", shape, "taken over");
    let deliveries = server.receive("alice", &spoofed, 1_000).expect("dispatch");
    assert_eq!(deliveries.len(), 1);
    match delivery_message(&deliveries[0]) {
        ServerMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Rejected { reject } } => {
            assert_eq!(reject.code, RejectCode::Forbidden);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(server.version(), 0, "the forged set moved nothing");

    let legitimate = submit_frame("set-2", "alice", shape, "hello");
    let deliveries = server.receive("alice", &legitimate, 1_000).expect("dispatch");
    assert!(
        deliveries
            .iter()
            .any(|delivery| matches!(delivery_message(delivery), ServerMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Accepted { .. } }))
    );
    assert_eq!(server.version(), 1);
}

#[test]
fn a_socket_that_outlives_its_token_is_retired() {
    let auth = cabinet();
    let token = auth.issue(&alice(2_000)).expect("issue");
    let mut server = room(cabinet());
    server.accept(&auth_frame(&token, "alice"), 1_000).expect("accept");
    let presence = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Slide, value: json!(2), at: 1_000 }],
        ..PresenceFrame::default()
    };
    let bytes = ClientMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Presence { frame: presence } }.encode().expect("encode");
    server.receive("alice", &bytes, 1_000).expect("presence");
    assert!(!server.session().presence().is_empty());

    let ping = ClientMsg::Ping { ts: 1 }.encode().expect("ping");
    let deliveries = server.receive("alice", &ping, 2_000).expect("retired");
    assert!(!server.has_peer("alice"));
    assert!(server.session().presence().is_empty(), "the retired session left the panel");
    assert!(deliveries.iter().any(|delivery| matches!(delivery_message(delivery), ServerMsg::Close { retryable: true, .. })));
    assert!(deliveries.iter().any(|delivery| matches!(delivery_message(delivery), ServerMsg::Left { .. })));
}

#[test]
fn a_presence_publish_is_filtered_to_the_authenticated_actor() {
    let auth = cabinet();
    let mut server = room(cabinet());
    server.accept(&auth_frame(&auth.issue(&alice(2_000)).expect("alice"), "alice"), 1_000).expect("alice");
    server.accept(&auth_frame(&auth.issue(&claims("bob", Role::Editor, 2_000)).expect("bob"), "bob"), 1_000).expect("bob");

    let spoofed = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Slide, value: json!(3), at: 1_000 }],
        ..PresenceFrame::default()
    };
    let bytes = ClientMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Presence { frame: spoofed } }.encode().expect("encode");
    assert!(server.receive("bob", &bytes, 1_000).expect("dropped").is_empty());
    assert!(server.session().presence().get("alice", PresenceKind::Slide).is_none());

    let honest = PresenceFrame {
        entries: vec![PresenceEntry { actor: "bob".into(), kind: PresenceKind::Slide, value: json!(3), at: 1_000 }],
        ..PresenceFrame::default()
    };
    let bytes = ClientMsg::Frame { frame: deckcraft_collab_adapter::HostFrame::Presence { frame: honest } }.encode().expect("encode");
    let deliveries = server.receive("bob", &bytes, 1_000).expect("accepted");
    assert_eq!(deliveries.len(), 1);
    assert!(server.session().presence().get("bob", PresenceKind::Slide).is_some());
}
