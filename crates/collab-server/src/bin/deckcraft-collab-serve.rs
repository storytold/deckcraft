//! A runnable room listener around [`Server`]: the deployment entry point, and the process the
//! browser acceptance run dials.
//!
//! Environment (a token, a document byte and an actor name never reach a log):
//! - `DECKCRAFT_COLLAB_ADDR`: `host:port` to bind, default `127.0.0.1:8810`;
//! - `DECKCRAFT_COLLAB_SECRET`: the HS256 key the cabinet signs tickets with (required);
//! - `DECKCRAFT_COLLAB_APP` (default `deckcraft`) and `DECKCRAFT_COLLAB_ROOM` (default `deck-1`):
//!   the names a ticket has to carry;
//! - `DECKCRAFT_COLLAB_STORE`: a directory for the journal, the snapshot and the media blobs;
//!   without it the room is in memory and has no media route;
//! - `DECKCRAFT_COLLAB_OPEN`: a `.pptx` to open as the room's document (default: the sample deck);
//! - `DECKCRAFT_COLLAB_PICTURE`: a `.png` to insert on the room's first slide, so the room holds a
//!   media id a joining client fetches through the asset route;
//! - `DECKCRAFT_COLLAB_TTL`: seconds a room that never accepted a set may sit empty before its
//!   files are swept;
//! - `DECKCRAFT_COLLAB_CERT` and `DECKCRAFT_COLLAB_KEY`: PEM files; the listener then terminates
//!   `wss://` itself (both or neither).
//!
//! The seeded document's own pictures are written into the room's media store at startup, so a
//! client that joins fetches them by id the way it fetches an uploaded one.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::net::TcpListener;
use std::process::ExitCode;

use deckcraft_collab_adapter::{Host, JwtAuthenticator, LockTable, RoomServer, Session};
use deckcraft_collab_server::{Limits, Server, Store, Tls};
use deckcraft_engine::Session as Engine;
use serde_json::json;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("deckcraft-collab-serve: {error}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<(), String> {
    let addr = variable("ADDR").unwrap_or_else(|| "127.0.0.1:8810".into());
    let secret = variable("SECRET").ok_or("DECKCRAFT_COLLAB_SECRET is required: the HS256 key the cabinet signs tickets with")?;
    let app = variable("APP").unwrap_or_else(|| "deckcraft".into());
    let room = variable("ROOM").unwrap_or_else(|| "deck-1".into());
    let store_dir = variable("STORE");
    let seed = variable("OPEN");
    let picture = variable("PICTURE");
    let ttl = variable("TTL").map(parse_seconds).transpose()?;
    let (cert, key) = (variable("CERT"), variable("KEY"));

    let mut engine = Engine::with_new();
    match &seed {
        Some(path) => {
            engine.execute("file.open", &json!({"path": path})).map_err(|error| format!("the seed presentation cannot be opened: {error}"))?;
        }
        None => deckcraft_engine::sample::open_sample(&mut engine).map_err(|error| format!("the sample deck cannot be built: {error}"))?,
    }
    if let Some(path) = &picture {
        let bytes = std::fs::read(path).map_err(|error| format!("the picture {path} cannot be read: {error}"))?;
        let name = std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "picture.png".into());
        engine
            .execute("insert.picture", &json!({"name": name, "data": base64(&bytes)}))
            .map_err(|error| format!("the picture {path} cannot be inserted: {error}"))?;
    }
    // The document's own payloads, kept before the engine moves into the room: a snapshot names
    // media ids and not their bytes, so the store seeds them here.
    let seeded: Vec<(u32, String, Vec<u8>)> = engine
        .doc()
        .map_err(|error| format!("the room's document cannot be read: {error}"))?
        .doc
        .media
        .iter()
        .filter(|item| !item.data.is_empty())
        .map(|item| (item.id.0, item.content_type.clone(), item.data.as_ref().clone()))
        .collect();
    let session = Session::new(engine).map_err(|reject| format!("the room's document cannot open: {reject:?}"))?;
    let auth = JwtAuthenticator::new(secret, app.clone(), room.clone());
    let limits = Limits::default();

    let mut server = match store_dir {
        Some(dir) => {
            let store = Store::open(dir, 64).map_err(|error| format!("the room's store cannot be opened: {error}"))?;
            Server::open(store, auth, app.clone(), room.clone(), limits, move || session)
                .map_err(|error| format!("the room cannot be rebuilt: {error}"))?
        }
        None => Server::new(RoomServer::new(Host::new(session, LockTable::new(30)), auth, app.clone(), room.clone()), limits),
    };
    if let Some(ttl) = ttl {
        server = server.with_idle_ttl(ttl);
    }
    match (&cert, &key) {
        (Some(cert), Some(key)) => {
            let tls = Tls::from_files(cert, key).map_err(|error| format!("the listener's identity cannot be loaded: {error}"))?;
            server = server.with_tls(tls);
        }
        (None, None) => {}
        _ => return Err("DECKCRAFT_COLLAB_CERT and DECKCRAFT_COLLAB_KEY go together".into()),
    }
    let seeded_count = seed_media(&server, &seeded);
    let scheme = if server.tls().is_some() { "wss" } else { "ws" };
    let listener = TcpListener::bind(&addr).map_err(|error| format!("{addr} cannot be bound: {error}"))?;
    println!(
        "deckcraft-collab-serve: {scheme}://{addr}/ws room={room} app={app} store={}",
        if server.store().is_some() { "durable" } else { "memory" }
    );
    if seeded_count > 0 {
        println!("deckcraft-collab-serve: {seeded_count} seeded media blob(s) in the room's store");
    }
    server.serve(listener).map_err(|error| format!("the listener stopped: {error}"))
}

/// Write the seeded document's payloads into the room's media store. Returns how many landed; an
/// id the store refuses stays a placeholder, which is what a client shows for a missing blob.
fn seed_media(server: &Server<JwtAuthenticator>, media: &[(u32, String, Vec<u8>)]) -> usize {
    let Some(store) = server.media() else {
        return 0;
    };
    let mut seeded = 0;
    for (id, content_type, bytes) in media {
        match store.put(*id, content_type, bytes) {
            Ok(()) => seeded += 1,
            Err(error) => eprintln!("deckcraft-collab-serve: media {id} could not be kept: {error}"),
        }
    }
    seeded
}

/// base64 as the engine's file and picture commands take it (RFC 4648's standard alphabet).
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let combined = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        out.push(ALPHABET[((combined >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((combined >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[((combined >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(combined & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn variable(name: &str) -> Option<String> {
    std::env::var(format!("DECKCRAFT_COLLAB_{name}")).ok().filter(|value| !value.is_empty())
}

fn parse_seconds(text: String) -> Result<u64, String> {
    text.parse::<u64>().map_err(|_| format!("DECKCRAFT_COLLAB_TTL is seconds, not `{text}`"))
}

#[cfg(test)]
mod tests {
    use super::{base64, parse_seconds};

    #[test]
    fn the_idle_ttl_is_seconds() {
        assert_eq!(parse_seconds("90".into()), Ok(90));
        assert!(parse_seconds("soon".into()).is_err(), "a word is refused, not read as zero");
    }

    #[test]
    fn base64_pads_the_last_group() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }
}
