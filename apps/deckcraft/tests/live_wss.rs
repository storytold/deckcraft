//! The desktop's own `wss://` room, end to end (increment 22).
//!
//! The pump opens a session through the native client: the ticket is the cabinet's HS256 JWT, the
//! trust bundle is the deployment's own root, and the listener is the crate the deployment runs.
//! Two windows joined over the tunnel converge on one deck, and a secure session without its root
//! is a named refusal on the status bar rather than a plain-text dial.
//!
//! No certificate here is a secret and every file stays in the test's temp directory.

#![cfg(all(feature = "collab", not(target_arch = "wasm32")))]

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{APP, Host, JwtAuthenticator, JwtClaims, LockTable, Role, RoomServer, Session as CollabSession, Token};
use deckcraft_collab_client::Tls;
use deckcraft_collab_server::{Limits, Server, Store, Tls as ServerTls};
use deckcraft_engine::Session as Engine;
use deckcraft_ui_egui::collab::HostSession;
use deckcraft_ui_egui::collab::live::SessionPump;
use deckcraft_ui_egui::presence::LinkState;
use deckcraft_ui_egui::{Platform, SlideApp};
use serde_json::{Value, json};

const DOC: &str = "deck-wss";
/// The cabinet's signing key for this binary. It is not a deployment secret.
const SECRET: &[u8] = b"deckcraft-ui-wss-cabinet";

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

fn seed() -> Engine {
    let mut engine = Engine::with_new();
    engine.execute("file.new", &json!({})).expect("a presentation");
    engine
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

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("deckcraft-ui-wss-{}-{}-{}", std::process::id(), now(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
        let session = CollabSession::new(seed()).expect("session");
        let room = RoomServer::new(Host::new(session, LockTable::new(30)), auth.clone(), APP, DOC);
        let server = Server::new(room, Limits::default()).with_tls(ServerTls::from_files(cert, key).expect("the identity loads"));
        thread::spawn(move || {
            let _ = server.serve(listener);
        });
        Room { url: format!("wss://localhost:{port}/ws"), auth }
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

    fn session(&self, sub: &str) -> HostSession {
        HostSession::from_parts(DOC, self.url.clone(), self.ticket(sub).expose(), "editor", Some(sub.into()), None).expect("a session")
    }
}

impl Room {
    /// A room with a durable store: the document names one picture and its bytes live in the
    /// store's media directory, so only `GET /rooms/<room>/media/<id>` inside the tunnel serves
    /// them. The join snapshot names the id and carries no bytes, exactly as a deployment does.
    fn start_with_media(cert: PathBuf, key: PathBuf) -> (Self, u32, Vec<u8>) {
        let bytes = b"picture-over-the-wss-tunnel".to_vec();
        let mut engine = seed();
        let id = {
            let state = engine.doc_mut().expect("doc");
            let document = Arc::make_mut(&mut state.doc);
            document.add_media("logo.png", "image/png", bytes.clone()).expect("the room holds the picture").0
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir =
            std::env::temp_dir().join(format!("deckcraft-ui-wss-media-{}-{}-{}", std::process::id(), now(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).expect("the room's directory exists");
        let store = Store::open(&dir, 1000).expect("a durable store");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("local address").port();
        let auth = JwtAuthenticator::new(SECRET, APP, DOC);
        let server = Server::open(store, auth.clone(), APP, DOC, Limits::default(), move || CollabSession::new(engine).expect("session"))
            .expect("the durable room opens");
        server.media().expect("the room has a media store").put(id, "image/png", &bytes).expect("the payload is stored");
        let server = server.with_tls(ServerTls::from_files(cert, key).expect("the identity loads"));
        thread::spawn(move || {
            let _ = server.serve(listener);
        });
        (Room { url: format!("wss://localhost:{port}/ws"), auth }, id, bytes)
    }
}

/// A window with its engine, exactly as the desktop builds one.
fn app(ctx: &egui::Context) -> SlideApp {
    let host = craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: "DeckCraft", version: "test" })
        .files(Arc::new(craft::host::ScriptedFiles::new()))
        .build();
    let platform = Platform {
        install: craft::ui::runtime::InstallSpec::new(Default::default(), Arc::new(craft::window::system::SystemWindows))
            .app_id("deckcraft")
            .clipboard(craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::MemoryClipboard::default())),
        host,
        settings: craft::settings::Location::Memory,
        intake: None,
        audio_out: None,
        control: None,
        frame: craft::window::policy::Frame::Native,
        at_exit: None,
    };
    let mut app = SlideApp::new(ctx, platform).expect("test window");
    app.session = Engine::with_new();
    app
}

fn document(app: &SlideApp) -> Value {
    json!(&*app.session.active().expect("a document").doc)
}

/// Whether the deck carries `needle` anywhere, so the test can name what it waits for without
/// knowing a shape id or the text body's nesting.
fn carries(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text.contains(needle),
        Value::Array(items) => items.iter().any(|item| carries(item, needle)),
        Value::Object(fields) => fields.values().any(|field| carries(field, needle)),
        _ => false,
    }
}

/// Whether the window's document now holds the room's picture `id` with exactly `bytes`. The
/// payload is not in the document's JSON, so the check reads the model the replica installed.
fn media_is(app: &SlideApp, id: u32, bytes: &[u8]) -> bool {
    app.session
        .active()
        .and_then(|document| document.doc.media.iter().find(|item| item.id.0 == id).map(|item| item.data.as_slice() == bytes))
        .unwrap_or(false)
}

/// Tick both windows until `ready`, or give up after ten seconds. The room is a real socket, so
/// this is the one test that sleeps; the pump's own cases drive a MockHub without it.
fn settle(
    ada_ctx: &egui::Context,
    ada: &mut SlideApp,
    ada_pump: &mut SessionPump,
    bo_ctx: &egui::Context,
    bo: &mut SlideApp,
    bo_pump: &mut SessionPump,
    ready: impl Fn(&SlideApp, &SlideApp, bool, bool) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let _ = ada_pump.tick(ada, ada_ctx, Duration::from_millis(10));
        let _ = bo_pump.tick(bo, bo_ctx, Duration::from_millis(10));
        if ready(ada, bo, ada_pump.joined(), bo_pump.joined()) {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn two_desktop_windows_join_over_wss_and_share_the_deck() {
    let (root, cert, key) = certificate();
    let tls = Tls::from_pem(root.as_bytes()).expect("the root loads");
    let room = Room::start(cert, key);
    // The runtime installs once per context, so each window of this one process owns its own.
    let ada_ctx = egui::Context::default();
    let bo_ctx = egui::Context::default();

    let mut ada = app(&ada_ctx);
    let mut bo = app(&bo_ctx);
    ada.apply_collab_session(room.session("ada@example.com"));
    bo.apply_collab_session(room.session("bo@example.com"));

    let mut ada_pump = SessionPump::with_trust(Some(tls.clone()));
    let mut bo_pump = SessionPump::with_trust(Some(tls));
    assert!(
        settle(&ada_ctx, &mut ada, &mut ada_pump, &bo_ctx, &mut bo, &mut bo_pump, |ada, bo, ada_joined, bo_joined| {
            ada.presence.status == LinkState::Synced && bo.presence.status == LinkState::Synced && ada_joined && bo_joined
        }),
        "both windows join the room: ada {:?}, bo {:?}",
        ada.status,
        bo.status
    );
    assert!(ada_pump.active() && bo_pump.active(), "the live room is each window's editor");
    assert_eq!(document(&ada), document(&bo), "the join snapshot is one deck on both sides");

    // Ada's edit is captured as the room's edit and travels the tunnel; Bo adopts the accepted set.
    ada.run("shape.insert", json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0], "text": "Tunnel"})).expect("the shape is inserted");
    assert!(
        settle(&ada_ctx, &mut ada, &mut ada_pump, &bo_ctx, &mut bo, &mut bo_pump, |ada, bo, _, _| {
            // Ada's own set is adopted by the room and reaches Bo; both windows then hold one deck.
            carries(&document(bo), "Tunnel") && document(ada) == document(bo)
        }),
        "bo adopts ada's set: ada {:?}, bo {:?}; ada carries Tunnel: {}, equal: {}",
        ada.status,
        bo.status,
        carries(&document(&ada), "Tunnel"),
        document(&ada) == document(&bo)
    );
    assert_eq!(document(&ada), document(&bo), "both windows hold one deck after the edit");
    assert_eq!(ada.presence.status, LinkState::Synced, "ada's pane shows the transport's state");
    assert!(
        settle(&ada_ctx, &mut ada, &mut ada_pump, &bo_ctx, &mut bo, &mut bo_pump, |_, bo, _, _| {
            bo.presence.participants.iter().any(|peer| peer.name.starts_with("ada"))
        }),
        "bo's pane lists ada: {:?}",
        bo.presence.participants
    );
}

#[test]
fn a_secure_session_without_its_root_is_a_named_refusal() {
    let (root, cert, key) = certificate();
    let room = Room::start(cert, key);
    let _ = root;
    let ctx = egui::Context::default();

    let mut ada = app(&ctx);
    ada.apply_collab_session(room.session("ada@example.com"));
    let mut pump = SessionPump::with_trust(None);
    let step = pump.tick(&mut ada, &ctx, Duration::ZERO).expect("the app has a session");
    assert!(!pump.active(), "a wss:// session does not fall back to a plain socket");
    assert!(step.status.is_none(), "no transport state was claimed");
    let note = ada.status.as_ref().expect("the refusal is on the status bar").0.clone();
    assert!(note.starts_with("Collaboration:"), "{note}");
    assert!(note.contains("trust anchors"), "the reason names the missing anchors: {note}");
}

#[test]
fn a_picture_arrives_over_the_wss_tunnel() {
    // The document names a picture and the room's store holds its bytes; the join snapshot carries
    // the id and none of the payload, so every window fetches `GET /rooms/<room>/media/<id>` —
    // which is `https://` here — through the very anchors the socket dialed.
    let (root, cert, key) = certificate();
    let tls = Tls::from_pem(root.as_bytes()).expect("the root loads");
    let (room, id, bytes) = Room::start_with_media(cert, key);
    let ada_ctx = egui::Context::default();
    let bo_ctx = egui::Context::default();

    let mut ada = app(&ada_ctx);
    let mut bo = app(&bo_ctx);
    ada.apply_collab_session(room.session("ada@example.com"));
    bo.apply_collab_session(room.session("bo@example.com"));

    let mut ada_pump = SessionPump::with_trust(Some(tls.clone()));
    let mut bo_pump = SessionPump::with_trust(Some(tls));
    assert!(
        settle(&ada_ctx, &mut ada, &mut ada_pump, &bo_ctx, &mut bo, &mut bo_pump, |ada, bo, ada_joined, bo_joined| {
            ada_joined && bo_joined && media_is(ada, id, &bytes) && media_is(bo, id, &bytes)
        }),
        "both windows fetch the room's picture over the tunnel: ada {:?}, bo {:?}; ada has it: {}, bo has it: {}",
        ada.status,
        bo.status,
        media_is(&ada, id, &bytes),
        media_is(&bo, id, &bytes)
    );
    assert!(media_is(&ada, id, &bytes), "ada holds the payload the room served");
    assert!(media_is(&bo, id, &bytes), "bo holds the payload the room served");
}
