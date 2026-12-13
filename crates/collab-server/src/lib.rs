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
//! mutex the connection loops serialize on, so a slow socket cannot stall a submit. Durability is
//! not here yet: the journal lives with the room, and snapshots, compaction, a TTL and media
//! assets are the next increments.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod frame;
mod health;
mod http;

pub use health::{Counters, Status};

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{Audience, Authenticator, ClientMsg, Delivery, RoomServer, ServerMsg, WireError};

const READ_POLL: Duration = Duration::from_millis(100);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// What one listener admits. A room is a handful of people, not a fan-out service; a frame that
/// carries a change set is bounded by the deck, not by a media blob (media travels by id).
#[derive(Clone, Debug)]
pub struct Limits {
    pub connections: usize,
    pub frame_bytes: usize,
    pub header_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { connections: 64, frame_bytes: 4 * 1024 * 1024, header_bytes: http::MAX_HEADER }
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
}

impl<A: Authenticator> Clone for Server<A> {
    fn clone(&self) -> Self {
        Server {
            room: Arc::clone(&self.room),
            sockets: Arc::clone(&self.sockets),
            counters: Arc::clone(&self.counters),
            generations: Arc::clone(&self.generations),
            limits: self.limits.clone(),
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
        }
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

    /// One socket from request to retirement.
    fn handle(&self, stream: TcpStream) {
        self.counters.active.fetch_add(1, Ordering::Relaxed);
        self.counters.total.fetch_add(1, Ordering::Relaxed);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(READ_POLL));
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        self.route_request(stream);
        self.counters.active.fetch_sub(1, Ordering::Relaxed);
    }

    fn route_request(&self, mut stream: TcpStream) {
        let request = match http::read_request(&mut stream, self.limits.header_bytes) {
            Ok(request) => request,
            Err(_) => {
                let _ = http::write_response(&mut stream, "400 Bad Request", "text/plain", "bad request\n");
                return;
            }
        };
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

    fn health(&self) -> (&'static str, String) {
        let status = self.room_status();
        (if status.closed { "503 Service Unavailable" } else { "200 OK" }, health::health_json(&status))
    }

    fn room_status(&self) -> Status {
        let room = self.lock_room();
        Status { version: room.version(), peers: room.peer_count(), closed: room.is_closed() }
    }

    /// The framed exchange: drain what the room wrote, read what the peer sent, dispatch. The
    /// first frame must be an auth; everything after it belongs to the identity the room resolved.
    fn socket(&self, mut stream: TcpStream) {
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
                match self.lock_room().receive(&id, &payload, now()) {
                    Ok(deliveries) => self.route(deliveries),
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
        self.route(deliveries);
        Ok((client_id, generation))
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
    }

    fn lock_room(&self) -> MutexGuard<'_, RoomServer<A>> {
        self.room.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_sockets(&self) -> MutexGuard<'_, BTreeMap<String, Socket>> {
        self.sockets.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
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
