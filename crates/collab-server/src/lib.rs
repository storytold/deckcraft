//! DeckCraft's sync server: one authoritative room behind a network listener.
//!
//! The document seam, the wire and the dispatch already exist in `deckcraft-collab-adapter`: a
//! [`RoomServer`] turns a [`ClientMsg`] into a call on the room's [`Host`](deckcraft_collab_adapter::Host)
//! and names an audience for every answer. This crate is the listening half — an RFC 6455 server
//! over `std::net`, one room per listener, the same JSON `ClientMsg`/`ServerMsg` frames a browser
//! and a desktop already speak, and a cabinet ticket verified by the room's own
//! [`Authenticator`]. Signing and issuance stay with the cabinet; a token, a document byte or an
//! actor name never reaches a log.
//!
//! `/healthz` and `/metrics` answer a plain GET before any upgrade and behind no token. The
//! connection count and the frame size are capped up front, and the authoritative room is one
//! mutex the connection loops serialize on, so a slow socket cannot stall a submit.
//!
//! A room can be opened behind a [`Store`]: each accepted change set is appended to a journal on
//! disk before it is fanned out, a snapshot is written every threshold, and [`Server::open`]
//! rebuilds the room from `snapshot` plus the journal tail at startup. A torn tail is dropped (that
//! record was never acknowledged) and a corrupt record is refused, never skipped. The journal is
//! folded into the image at a threshold ([`Server::compact`]) and a room that never accepted a set
//! is dropped from disk after an idle TTL ([`Server::reap`]); a room that holds an accepted set is
//! never dropped.
//!
//! A listener that terminates `wss://` itself takes its identity from files with [`Tls`] and is
//! built with [`Server::with_tls`]. The handshake completes before any HTTP byte is parsed, a
//! failed handshake is refused like a full room (no route, no answer, the same counter), and every
//! route — `/healthz`, `/metrics`, the media route and the upgrade — answers inside the tunnel
//! unchanged. The key is read once at startup and never logged.
//!
//! Media assets travel by id: a payload is stored under `media/<id>.bin` in the room's directory,
//! uploaded and fetched over `/rooms/<room>/media/<id>` behind the cabinet's ticket, and never
//! carried inside a change set or answered into a counter. The media route resolves the ticket
//! through the room's own [`Authenticator::identify`] — the same verifier the first socket frame
//! reaches — so a viewer reads but does not upload and a foreign ticket is refused.
//! [`Server::media_gc`] drops a blob the room's document no longer names, and an idle sweep takes
//! the media with the files it removes.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod frame;
mod health;
mod http;
mod media;
mod store;
mod tls;

pub use health::{Counters, Status};
pub use media::{DEFAULT_CONTENT_TYPE, MEDIA_DIR, MEDIA_SUFFIX, MEDIA_TYPE_SUFFIX, MediaError, MediaStore, Sweep};
pub use store::{JOURNAL_FILE, JOURNAL_MAGIC, RECORD_LIMIT, SNAPSHOT_FILE, Store, StoreError};
pub use tls::{Tls, TlsError};

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{
    Audience, Authenticator, Claims, ClientMsg, Delivery, Host, HostFrame, LockTable, RoomServer, ServerMsg, Session, Token, WireError,
};

const READ_POLL: Duration = Duration::from_millis(100);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// What one listener admits. A room is a handful of people, not a fan-out service; a frame that
/// carries a change set is bounded by the deck, not by a media blob (media travels by id, and a
/// blob has its own [`media_bytes`](Limits::media_bytes) cap).
#[derive(Clone, Debug)]
pub struct Limits {
    pub connections: usize,
    pub frame_bytes: usize,
    pub header_bytes: usize,
    /// The largest media payload one upload may carry.
    pub media_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { connections: 64, frame_bytes: 4 * 1024 * 1024, header_bytes: http::MAX_HEADER, media_bytes: 32 * 1024 * 1024 }
    }
}

/// The outbound half of one admitted socket. `generation` tells a retire of the same client id
/// from the one a reconnect replaced.
struct Socket {
    generation: u64,
    out: Sender<Vec<u8>>,
}

/// The listening server around one room. Cloning shares the room and the registry, so the accept
/// loop hands each connection thread a handle of its own.
pub struct Server<A: Authenticator> {
    room: Arc<Mutex<RoomServer<A>>>,
    sockets: Arc<Mutex<BTreeMap<String, Socket>>>,
    counters: Arc<Counters>,
    generations: Arc<AtomicU64>,
    limits: Limits,
    /// The journal a durable accepted set is written to before it is fanned out, when the room is
    /// opened behind one. Without it the room is in-memory only.
    store: Option<Arc<Store>>,
    /// How long a durable room that never accepted a set may sit without a peer before its files
    /// are dropped. `None` never sweeps on its own.
    idle_ttl: Option<u64>,
    /// The room's media blobs, when the room is opened with a store. A room without one has no
    /// directory to keep bytes in, so its media route does not exist.
    media: Option<Arc<MediaStore>>,
    /// The TLS identity the listener presents, when it terminates `wss://` itself. `None` serves
    /// plain `ws://`; the routes and the framed exchange are the same either way.
    tls: Option<Arc<Tls>>,
}

impl<A: Authenticator> Clone for Server<A> {
    fn clone(&self) -> Self {
        Server {
            room: Arc::clone(&self.room),
            sockets: Arc::clone(&self.sockets),
            counters: Arc::clone(&self.counters),
            generations: Arc::clone(&self.generations),
            limits: self.limits.clone(),
            store: self.store.as_ref().map(Arc::clone),
            idle_ttl: self.idle_ttl,
            media: self.media.as_ref().map(Arc::clone),
            tls: self.tls.as_ref().map(Arc::clone),
        }
    }
}

impl<A: Authenticator + Send + 'static> Server<A> {
    pub fn new(room: RoomServer<A>, limits: Limits) -> Self {
        Server {
            room: Arc::new(Mutex::new(room)),
            sockets: Arc::new(Mutex::new(BTreeMap::new())),
            counters: Arc::new(Counters::default()),
            generations: Arc::new(AtomicU64::new(0)),
            limits,
            store: None,
            idle_ttl: None,
            media: None,
            tls: None,
        }
    }

    /// Terminate `wss://` on this listener with the given identity. Without it the listener serves
    /// plain `ws://`. No route changes: `/healthz`, `/metrics` and the media route answer inside the
    /// tunnel with the same bodies, and the first frame is still the cabinet's ticket.
    pub fn with_tls(mut self, tls: Tls) -> Self {
        self.tls = Some(Arc::new(tls));
        self
    }

    /// Whether the listener terminates TLS, and with which identity.
    pub fn tls(&self) -> Option<&Tls> {
        self.tls.as_deref()
    }

    /// Serve a room that survives a restart. The store is read first: a snapshot plus the journal
    /// tail rebuild the room; a fresh store is anchored to `opening()` and its image written before
    /// the first client joins. Every accepted set is then journaled before it reaches a peer.
    ///
    /// `opening` is only called when the store holds no room, so a restart never opens the source
    /// document a second time.
    pub fn open(
        store: Store,
        auth: A,
        app: impl Into<String>,
        doc: impl Into<String>,
        limits: Limits,
        opening: impl FnOnce() -> Session,
    ) -> Result<Self, StoreError> {
        let media_dir = store.dir().join(media::MEDIA_DIR);
        let media = MediaStore::open(&media_dir).map_err(|source| StoreError::Io { path: media_dir, step: "open the media directory", source })?;
        let session = match store.load_with_media(Some(&media))? {
            Some(session) => session,
            None => {
                let session = opening();
                store.begin(&session)?;
                session
            }
        };
        let room = RoomServer::new(Host::new(session, LockTable::new(30)), auth, app, doc);
        let mut server = Self::new(room, limits);
        server.store = Some(Arc::new(store));
        server.media = Some(Arc::new(media));
        Ok(server)
    }

    /// The store the room is journaled to, when it is.
    pub fn store(&self) -> Option<&Store> {
        self.store.as_deref()
    }

    /// The room's media store, when it has a directory to keep blobs in.
    pub fn media(&self) -> Option<&MediaStore> {
        self.media.as_deref()
    }

    /// Drop a durable room's files once no peer has held it for `seconds`. Zero (the default)
    /// leaves the sweep to an embedder that owns its own clock and calls [`reap`](Self::reap).
    ///
    /// Only a room that never accepted a set is ever dropped: its image is the source document at
    /// version zero and the source still describes it. The listener sweeps when its last socket
    /// retires, because that is the moment a one-room listener learns the room became empty.
    pub fn with_idle_ttl(mut self, seconds: u64) -> Self {
        self.idle_ttl = (seconds > 0).then_some(seconds);
        self
    }

    /// The idle TTL the listener sweeps with, in seconds, when it does.
    pub fn idle_ttl(&self) -> Option<u64> {
        self.idle_ttl
    }

    /// Fold the room's journal into its image and cut the journal back to its header. Returns the
    /// version the image sits at, or `None` for an in-memory room or a store with nothing folded.
    ///
    /// The room lock is held across the write so a set cannot be accepted between the image and the
    /// cut; a set that was already accepted but not yet journaled is inside the image, and its
    /// record, if it lands afterwards, is at or below the image's version and skipped on restore.
    pub fn compact(&self) -> Result<Option<u64>, StoreError> {
        let Some(store) = self.store.as_ref() else {
            return Ok(None);
        };
        let room = self.lock_room();
        let folded = store.compact(room.session());
        drop(room);
        match &folded {
            Ok(Some(_)) => {
                self.counters.compactions.fetch_add(1, Ordering::Relaxed);
            }
            Ok(None) => {}
            Err(_) => {
                self.counters.store_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
        folded
    }

    /// Drop the room's files if no peer holds it and it never accepted a set, `ttl` seconds having
    /// passed since it was last seen empty. Returns whether the files were removed.
    ///
    /// The clock is the caller's: an embedder can drive the sweep from its own tick without a
    /// background thread, and a listener calls it when its last socket retires.
    pub fn reap(&self, now: u64, ttl: u64) -> bool {
        let Some(store) = self.store.as_ref() else {
            return false;
        };
        if ttl == 0 {
            return false;
        }
        // The guard is dropped before the store is touched, so a slow disk never blocks a join.
        let held = {
            let room = self.lock_room();
            room.peer_count()
        };
        if held > 0 {
            store.busy();
            return false;
        }
        store.idle(now);
        if !store.reap(now, ttl) {
            return false;
        }
        self.counters.ttl_removals.fetch_add(1, Ordering::Relaxed);
        // The room's files are gone, so its media goes with them: no document is left to name a
        // blob, and the live room outlives both.
        if let Some(media) = self.media.as_ref() {
            match media.remove_all() {
                Ok(swept) => {
                    self.counters.media_gc.fetch_add(swept.blobs, Ordering::Relaxed);
                }
                Err(_) => {
                    self.counters.store_failures.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        true
    }

    /// Drop every media blob the room's current document does not name, and report what was
    /// removed. The reference set is the document's own media inventory: an id outside it is a
    /// leftover of a deck that lost its asset, not something a reader can reach.
    ///
    /// The room lock is held only to read the inventory, so a slow sweep never blocks a submit.
    /// An in-memory room has no media directory and sweeps nothing.
    pub fn media_gc(&self) -> Result<Sweep, MediaError> {
        let Some(media) = self.media.as_ref() else {
            return Ok(Sweep::default());
        };
        let referenced: BTreeSet<u32> = {
            let room = self.lock_room();
            room.session().document().map(|document| document.referenced_payload_ids().into_iter().collect()).unwrap_or_default()
        };
        let swept = media.retain(&referenced)?;
        self.counters.media_gc.fetch_add(swept.blobs, Ordering::Relaxed);
        Ok(swept)
    }

    /// Accept sockets until the listener stops. One thread per connection; the room's lock is
    /// never held across a read or a write.
    pub fn serve(self, listener: TcpListener) -> io::Result<()> {
        for incoming in listener.incoming() {
            let mut stream = incoming?;
            if self.counters.active.load(Ordering::Relaxed) as usize >= self.limits.connections {
                self.counters.refused.fetch_add(1, Ordering::Relaxed);
                let _ = http::write_response(&mut stream, "503 Service Unavailable", "text/plain", "the room is full\n");
                continue;
            }
            let connection = self.clone();
            let spawned = thread::Builder::new().name("deckcraft-collab-server".into()).spawn(move || connection.handle(stream));
            if spawned.is_err() {
                self.counters.refused.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// One socket from request to retirement. When the listener terminates TLS, the handshake is
    /// completed before any HTTP byte is parsed; a failed one closes the socket with no route and no
    /// answer, and it is one connection (`connections_total`) that never became an upgrade. Every
    /// counter keeps the meaning it had on a plain listener. Everything after the handshake is the
    /// plain path.
    fn handle(&self, stream: TcpStream) {
        self.counters.active.fetch_add(1, Ordering::Relaxed);
        self.counters.total.fetch_add(1, Ordering::Relaxed);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(READ_POLL));
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        match self.tls.as_ref() {
            None => self.route_request(stream),
            Some(tls) => {
                // A peer that is not speaking TLS is not served and learns nothing: no route was
                // reached and no answer is written. The socket is counted once as a connection.
                if let Ok(mut stream) = tls.accept(stream) {
                    self.route_request(&mut stream);
                    // One request per connection, so the tunnel is closed here: a peer that reads
                    // to the end sees the end of a TLS stream, not a reset.
                    tls.close(&mut stream);
                }
            }
        }
        self.counters.active.fetch_sub(1, Ordering::Relaxed);
    }

    fn route_request(&self, mut stream: impl Read + Write) {
        let mut request = match http::read_request(&mut stream, self.limits.header_bytes) {
            Ok(request) => request,
            Err(_) => {
                let _ = http::write_response(&mut stream, "400 Bad Request", "text/plain", "bad request\n");
                return;
            }
        };
        if let Some((room, id)) = media_target(&request.target).map(|(room, id)| (room.to_string(), id)) {
            self.media_route(&mut stream, &mut request, &room, id);
            return;
        }
        if request.method != "GET" {
            let _ = http::write_response(&mut stream, "405 Method Not Allowed", "text/plain", "only GET is served\n");
            return;
        }
        match request.target.as_str() {
            "/healthz" => {
                let (status, body) = self.health();
                let _ = http::write_response(&mut stream, status, "application/json", &body);
                return;
            }
            "/metrics" => {
                let body = health::metrics_text(&self.room_status(), &self.counters);
                let _ = http::write_response(&mut stream, "200 OK", "text/plain; version=0.0.4", &body);
                return;
            }
            _ => {}
        }
        let Some(key) = request.websocket_key() else {
            let _ = http::write_response(&mut stream, "404 Not Found", "text/plain", "no such route\n");
            return;
        };
        if stream.write_all(frame::upgrade_response(key).as_bytes()).is_err() {
            return;
        }
        self.counters.upgrades.fetch_add(1, Ordering::Relaxed);
        self.socket(stream);
    }

    /// Who a plain-HTTP request is: the bearer value verified by the room's own authenticator,
    /// the same [`Authenticator::identify`] a socket's first frame uses. Any refused ticket is a
    /// `401`; the token is never echoed into the answer.
    fn media_identity(&self, request: &http::Request) -> Result<Claims, &'static str> {
        let Some(bearer) = request.bearer() else {
            return Err("401 Unauthorized");
        };
        self.lock_room().identify(&Token::new(bearer), now()).map_err(|_| "401 Unauthorized")
    }

    /// One asset of the room this listener serves: `PUT` stores a payload with its type, `GET`
    /// answers the bytes. The room segment must name this listener's document, so an embedder that
    /// fronts several rooms cannot fetch one room's blob through another's path. Neither the
    /// payload, its type nor its id is logged or counted as content; the counters count blobs.
    ///
    /// Unlike `/healthz` and `/metrics`, the route is not tokenless: an asset is room content, so
    /// the request must carry `Authorization: Bearer <ticket>` and the room's own authenticator
    /// resolves it through [`RoomServer::identify`] — the same verifier the first socket frame
    /// reaches, with no wire or contract change. A refused ticket is `401`; a viewer may read but
    /// not upload, so a viewer's `PUT` is `403`.
    fn media_route(&self, stream: &mut (impl Read + Write), request: &mut http::Request, room: &str, id: u32) {
        let Some(media) = self.media.as_ref() else {
            let _ = http::write_response(stream, "404 Not Found", "text/plain", "no such route\n");
            return;
        };
        // Identity first: the room name, an id and a payload are room content, not an operating
        // answer, so an unauthenticated request learns nothing about them.
        let claims = match self.media_identity(request) {
            Ok(claims) => claims,
            Err(status) => {
                let _ = http::write_response(stream, status, "text/plain", "a valid cabinet ticket is required\n");
                return;
            }
        };
        if self.lock_room().doc() != room {
            let _ = http::write_response(stream, "404 Not Found", "text/plain", "no such room\n");
            return;
        }
        match request.method.as_str() {
            "PUT" => {
                // A viewer's ticket identifies the peer but carries no write: the same gate the
                // room applies to a change set, checked before the body is read.
                if !claims.role.may_write() {
                    let _ = http::write_response(stream, "403 Forbidden", "text/plain", "this ticket may not upload media\n");
                    return;
                }
                let Some(length) = request.content_length() else {
                    let _ = http::write_response(stream, "411 Length Required", "text/plain", "a content length is required\n");
                    return;
                };
                if length > self.limits.media_bytes {
                    self.refuse_media(stream, "413 Payload Too Large", "the asset is larger than this room accepts\n");
                    return;
                }
                let content_type = request.content_type().to_string();
                let body = match http::read_body(stream, request.body_prefix(), length) {
                    Ok(body) => body,
                    Err(_) => {
                        let _ = http::write_response(stream, "400 Bad Request", "text/plain", "the body did not arrive\n");
                        return;
                    }
                };
                if body.len() > self.limits.media_bytes {
                    self.refuse_media(stream, "413 Payload Too Large", "the asset is larger than this room accepts\n");
                    return;
                }
                match media.put(id, &content_type, &body) {
                    Ok(()) => {
                        // A payload is not in the document's JSON and never in a change set, so the
                        // room installs the bytes into its own document: a commit or export after
                        // the upload carries the picture, not the placeholder a restart restored.
                        self.lock_room().install_media(id, body);
                        self.counters.media_puts.fetch_add(1, Ordering::Relaxed);
                        let _ = http::write_response(stream, "200 OK", "text/plain", "stored\n");
                    }
                    Err(_) => {
                        self.counters.store_failures.fetch_add(1, Ordering::Relaxed);
                        let _ = http::write_response(stream, "500 Internal Server Error", "text/plain", "the room could not keep the asset\n");
                    }
                }
            }
            "GET" => match media.read(id) {
                Ok(Some(bytes)) => {
                    let content_type = media.content_type(id);
                    let _ = http::write_bytes(stream, "200 OK", &content_type, &bytes);
                }
                Ok(None) => {
                    let _ = http::write_response(stream, "404 Not Found", "text/plain", "no such asset\n");
                }
                Err(_) => {
                    let _ = http::write_response(stream, "500 Internal Server Error", "text/plain", "the room could not read the asset\n");
                }
            },
            _ => {
                let _ = http::write_response(stream, "405 Method Not Allowed", "text/plain", "media is served by PUT and GET\n");
            }
        }
    }

    /// Answer an upload the room will not take. The body is never read into memory: the announced
    /// length is already over the cap, so the refusal is written first and what the client may
    /// still be sending is drained up to the cap, so the answer is read instead of lost to a reset
    /// when the socket closes over unread data.
    fn refuse_media(&self, stream: &mut (impl Read + Write), status: &str, body: &str) {
        let _ = http::write_response(stream, status, "text/plain", body);
        let _ = http::drain(stream, self.limits.media_bytes);
    }

    fn health(&self) -> (&'static str, String) {
        let status = self.room_status();
        (if status.closed { "503 Service Unavailable" } else { "200 OK" }, health::health_json(&status))
    }

    fn room_status(&self) -> Status {
        let room = self.lock_room();
        let (records, bytes, image) =
            self.store.as_ref().map_or((0, 0, 0), |store| (store.records() as u64, store.bytes(), store.image_version().unwrap_or(0)));
        let (blobs, media_bytes) = self.media.as_ref().map_or((0, 0), |media| (media.blobs(), media.bytes()));
        Status { version: room.version(), peers: room.peer_count(), closed: room.is_closed(), records, bytes, image, media_blobs: blobs, media_bytes }
    }

    /// The framed exchange: drain what the room wrote, read what the peer sent, dispatch. The
    /// first frame must be an auth; everything after it belongs to the identity the room resolved.
    fn socket(&self, mut stream: impl Read + Write) {
        let (out, incoming) = mpsc::channel::<Vec<u8>>();
        let mut client: Option<String> = None;
        let mut generation = 0;
        loop {
            match incoming.try_recv() {
                Ok(bytes) => {
                    let closing = matches!(ServerMsg::decode(&bytes), Ok(ServerMsg::Close { .. }));
                    if frame::write_frame(&mut stream, frame::BINARY, &bytes).is_err() {
                        break;
                    }
                    self.counters.frames_out.fetch_add(1, Ordering::Relaxed);
                    if closing {
                        let _ = frame::write_frame(&mut stream, frame::CLOSE, &[]);
                        break;
                    }
                }
                Err(TryRecvError::Empty) => {}
                // A reconnect with the same client id registered a newer outbox; this socket is
                // retired without touching the room.
                Err(TryRecvError::Disconnected) => return,
            }
            let (opcode, payload) = match frame::read_frame(&mut stream, self.limits.frame_bytes) {
                Ok(Some(message)) => message,
                // The poll window elapsed; the outbox is drained again before the next read.
                Ok(None) => continue,
                // A close, a broken frame or a peer that stopped writing ends the socket.
                Err(_) => break,
            };
            if opcode == frame::CLOSE {
                let _ = frame::write_frame(&mut stream, frame::CLOSE, &[]);
                break;
            }
            if opcode == frame::PING {
                if frame::write_frame(&mut stream, frame::PONG, &payload).is_err() {
                    break;
                }
                continue;
            }
            // A browser writes JSON as a text frame; the native link writes it as binary.
            if !matches!(opcode, frame::TEXT | frame::BINARY) {
                continue;
            }
            self.counters.frames_in.fetch_add(1, Ordering::Relaxed);
            self.counters.bytes_in.fetch_add(payload.len() as u64, Ordering::Relaxed);
            if let Some(id) = client.clone() {
                // The room's guard must be gone before the answers are journaled: dispatch takes
                // the same room lock again to snapshot, and a guard held across it would deadlock.
                let received = self.lock_room().receive(&id, &payload, now());
                match received {
                    Ok(deliveries) => self.dispatch(&id, deliveries),
                    Err(error) => {
                        let answer = error_answer(&error);
                        self.route(vec![Delivery { to: Audience::One(id), bytes: answer, durable: false }]);
                        break;
                    }
                }
                continue;
            }
            match self.admit(&payload, &out) {
                Ok((id, admitted)) => {
                    client = Some(id);
                    generation = admitted;
                }
                Err(answer) => {
                    let _ = frame::write_frame(&mut stream, frame::BINARY, &answer);
                    return;
                }
            }
        }
        if let Some(id) = client {
            self.retire(&id, generation);
        }
    }

    /// The first frame: verify it with the room's authenticator, register the outbox and hand the
    /// join answers to the new socket. A refusal is answered to the socket alone and never joins.
    fn admit(&self, bytes: &[u8], out: &Sender<Vec<u8>>) -> Result<(String, u64), Vec<u8>> {
        let Ok(ClientMsg::Auth { client_id, .. }) = ClientMsg::decode(bytes) else {
            return Err(error_answer(&WireError::Protocol("the first frame must be auth".into())));
        };
        let deliveries = match self.lock_room().accept(bytes, now()) {
            Ok(deliveries) => deliveries,
            Err(error) => {
                self.counters.auth_failures.fetch_add(1, Ordering::Relaxed);
                return Err(error_answer(&error));
            }
        };
        let generation = self.generations.fetch_add(1, Ordering::Relaxed) + 1;
        self.lock_sockets().insert(client_id.clone(), Socket { generation, out: out.clone() });
        if let Some(store) = self.store.as_ref() {
            // A joined peer stops the idle clock: a room is only a candidate for the sweep while
            // nobody holds it.
            store.busy();
        }
        self.route(deliveries);
        Ok((client_id, generation))
    }

    /// Hand one peer's answers on. A durable accepted set is journaled before anyone sees it, so a
    /// peer never adopts a version the room would forget on restart. If the journal refuses, no
    /// peer adopts the set and the author is told to retry: the room's head has moved, a reconnect
    /// hands the room's image to every replica, and the author's resend is idempotent by id.
    ///
    /// After the answers are routed, a store that reached its thresholds writes an image or folds
    /// the journal into it; both are accelerators of the same room, so a failure is counted and the
    /// journal stays the truth.
    fn dispatch(&self, from: &str, deliveries: Vec<Delivery>) {
        let Some(store) = self.store.as_ref() else {
            self.route(deliveries);
            return;
        };
        if deliveries.iter().any(|delivery| delivery.durable) {
            self.install_stored_media();
        }
        let (durable, transient): (Vec<Delivery>, Vec<Delivery>) = deliveries.into_iter().partition(|delivery| delivery.durable);
        for delivery in &durable {
            let kept = decode_apply(&delivery.bytes).and_then(|(version, set)| self.keep(store, version, &set));
            if let Err(error) = kept {
                // Nothing is acknowledged: not the author's verdict and not a peer's copy.
                self.counters.store_failures.fetch_add(1, Ordering::Relaxed);
                self.route(vec![storage_answer(from, &error)]);
                return;
            }
        }
        self.route(transient);
        self.route(durable);
        if store.needs_snapshot() {
            let room = self.lock_room();
            let written = store.snapshot(room.session());
            drop(room);
            match written {
                Ok(()) => {
                    self.counters.snapshots.fetch_add(1, Ordering::Relaxed);
                }
                // The journal still holds every set; a snapshot is an accelerator, not the truth.
                Err(_) => {
                    self.counters.store_failures.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        if store.needs_compaction() {
            // The fold only cuts records the image already covers; a failure keeps the journal.
            let _ = self.compact();
        }
    }

    /// Put payloads the room's store already holds into the live document when an accepted set
    /// names a new media id. A client uploads the bytes before the step that names them, so the
    /// upload's own `install_media` had no entry to fill yet; the accepted step created the
    /// placeholder, and this fills it from the store.
    fn install_stored_media(&self) {
        let Some(media) = self.media.as_ref() else { return };
        let missing: Vec<u32> = {
            let room = self.lock_room();
            room.session()
                .document()
                .map(|document| document.media.iter().filter(|item| item.link.is_none() && item.data.is_empty()).map(|item| item.id.0).collect())
                .unwrap_or_default()
        };
        for id in missing {
            if let Ok(Some(bytes)) = media.read(id) {
                self.lock_room().install_media(id, bytes);
            }
        }
    }

    /// Journal one accepted set. An idle sweep may have dropped the store of a room that never held
    /// a set; the room is still live, so the anchor is written back before the first set lands.
    fn keep(&self, store: &Store, version: u64, set: &deckcraft_collab_adapter::ChangeSet) -> Result<(), StoreError> {
        if store.evicted() {
            let room = self.lock_room();
            let revived = store.revive(room.session());
            drop(room);
            revived?;
        }
        store.append(version, set)
    }

    fn route(&self, deliveries: Vec<Delivery>) {
        let sockets = self.lock_sockets();
        for delivery in deliveries {
            let targets: Vec<&String> = match &delivery.to {
                Audience::One(id) => sockets.get_key_value(id).map(|(id, _)| vec![id]).unwrap_or_default(),
                Audience::AllExcept(author) => sockets.keys().filter(|id| *id != author).collect(),
                Audience::All => sockets.keys().collect(),
            };
            for id in targets {
                if let Some(socket) = sockets.get(id) {
                    let _ = socket.out.send(delivery.bytes.clone());
                }
            }
        }
    }

    /// A socket is gone. If it still owns its client id, the room is told: its presence leaves and
    /// a reconnect recovers under the same actor. A socket a reconnect replaced changes nothing.
    fn retire(&self, client_id: &str, generation: u64) {
        {
            let mut sockets = self.lock_sockets();
            if sockets.get(client_id).map(|socket| socket.generation) != Some(generation) {
                return;
            }
            sockets.remove(client_id);
        }
        if let Ok(deliveries) = self.lock_room().disconnect(client_id) {
            self.route(deliveries);
        }
        // The last socket of a one-room listener is the moment the room became empty; a sweep here
        // is the only place the listener can know it without a background thread.
        if let Some(ttl) = self.idle_ttl {
            self.reap(now(), ttl);
        }
    }

    fn lock_room(&self) -> MutexGuard<'_, RoomServer<A>> {
        self.room.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_sockets(&self) -> MutexGuard<'_, BTreeMap<String, Socket>> {
        self.sockets.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// `/rooms/<room>/media/<id>`: which room an asset belongs to and its id. Zero is not an allocated
/// id, and an extra segment is not this route.
fn media_target(target: &str) -> Option<(&str, u32)> {
    let rest = target.strip_prefix("/rooms/")?;
    let mut parts = rest.split('/');
    let room = parts.next()?;
    if room.is_empty() || parts.next()? != "media" {
        return None;
    }
    let id: u32 = parts.next()?.parse().ok()?;
    if id == 0 || parts.next().is_some() {
        return None;
    }
    Some((room, id))
}

/// The version and set one durable delivery carries, decoded from the frame the peer would adopt.
fn decode_apply(bytes: &[u8]) -> Result<(u64, deckcraft_collab_adapter::ChangeSet), StoreError> {
    match ServerMsg::decode(bytes) {
        Ok(ServerMsg::Frame { frame: HostFrame::Apply { version, set } }) => Ok((version, set)),
        _ => Err(StoreError::NotDurable),
    }
}

/// What a peer is told when the journal refused: a code and a static message, no path and no byte
/// of the set.
fn storage_answer(from: &str, _error: &StoreError) -> Delivery {
    let message = ServerMsg::Error { code: "storage".into(), message: "the room could not keep the change; retry".into(), retryable: true };
    Delivery { to: Audience::One(from.to_string()), bytes: message.encode().unwrap_or_default(), durable: false }
}

/// A refusal as the peer reads it: the wire's `Error`, never a token or a document byte.
fn error_answer(error: &WireError) -> Vec<u8> {
    let message = match error {
        WireError::Auth(auth) => ServerMsg::Error { code: auth.code.into(), message: auth.message.into(), retryable: auth.retryable },
        WireError::Protocol(why) => ServerMsg::Error { code: "protocol".into(), message: why.clone(), retryable: false },
        WireError::State(why) => ServerMsg::Error { code: "state".into(), message: (*why).into(), retryable: false },
    };
    message.encode().unwrap_or_default()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::error_answer;
    use deckcraft_collab_adapter::{APP, AuthError, JwtAuthenticator, JwtClaims, Role, WireError};

    #[test]
    fn a_refusal_carries_the_wire_code_and_the_ticket_stays_out() {
        let auth = JwtAuthenticator::new(b"a-refusal-test-key", APP, "deck-1");
        let exp = 1;
        let issued =
            JwtClaims { sub: "alice".into(), app: APP.into(), doc: "deck-1".into(), role: Role::Editor, sid: "sid-alice".into(), iat: 0, exp };
        let token = auth.issue(&issued).unwrap_or_else(|_| deckcraft_collab_adapter::Token::new("no-ticket"));
        let signature = token.expose().rsplit('.').next().unwrap_or_default().to_string();
        let answer = error_answer(&WireError::Auth(AuthError::expired()));
        let text = String::from_utf8_lossy(&answer);
        assert!(text.contains("\"code\":\"expired\""), "{text}");
        assert!(!text.contains(&signature), "a refusal must not echo the ticket: {text}");
    }
}
