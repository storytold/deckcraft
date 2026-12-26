//! The operating surface: the room's state and the listener's counters, without a document byte.
//!
//! Neither answer carries a slide, a token or an actor name: a health probe learns the room's
//! version, its peer count and whether its owner ended it, and a scraper reads numbers. The
//! counters are atomics the socket loops bump; reading them needs no room lock.

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};

/// What one listener has done since it started.
#[derive(Debug, Default)]
pub struct Counters {
    pub active: AtomicU64,
    pub total: AtomicU64,
    pub refused: AtomicU64,
    pub upgrades: AtomicU64,
    pub frames_in: AtomicU64,
    pub frames_out: AtomicU64,
    pub auth_failures: AtomicU64,
    pub bytes_in: AtomicU64,
    /// Accepted sets the journal refused to keep.
    pub store_failures: AtomicU64,
    /// Threshold snapshots written.
    pub snapshots: AtomicU64,
    /// Journals folded into their image.
    pub compactions: AtomicU64,
    /// Empty rooms whose files an idle sweep removed.
    pub ttl_removals: AtomicU64,
    /// Media payloads stored by an upload.
    pub media_puts: AtomicU64,
    /// Media blobs a reference sweep or an idle sweep removed.
    pub media_gc: AtomicU64,
}

/// The room state a health answer reports.
pub struct Status {
    pub version: u64,
    pub peers: usize,
    pub closed: bool,
    /// Complete records in the room's journal; zero for an in-memory room.
    pub records: u64,
    /// Durable bytes in the room's journal; zero for an in-memory room.
    pub bytes: u64,
    /// The version the image on disk sits at; zero when there is none yet.
    pub image: u64,
    /// Media blobs the room holds.
    pub media_blobs: u64,
    /// Their byte length.
    pub media_bytes: u64,
}

/// `/healthz`: `ok` while the room admits joins, `closed` once its owner ended it.
pub fn health_json(status: &Status) -> String {
    let state = if status.closed { "closed" } else { "ok" };
    format!(
        "{{\"status\":\"{state}\",\"version\":{},\"peers\":{},\"closed\":{},\"journalRecords\":{},\"journalBytes\":{},\"imageVersion\":{},\"mediaBlobs\":{},\"mediaBytes\":{}}}\n",
        status.version, status.peers, status.closed, status.records, status.bytes, status.image, status.media_blobs, status.media_bytes
    )
}

/// `/metrics`: the Prometheus text format, one line per counter.
pub fn metrics_text(status: &Status, counters: &Counters) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# HELP deckcraft_room_version The accepted change-set version of the room.");
    let _ = writeln!(out, "# TYPE deckcraft_room_version gauge");
    let _ = writeln!(out, "deckcraft_room_version {}", status.version);
    let _ = writeln!(out, "# HELP deckcraft_room_peers Authenticated sockets in the room.");
    let _ = writeln!(out, "# TYPE deckcraft_room_peers gauge");
    let _ = writeln!(out, "deckcraft_room_peers {}", status.peers);
    let _ = writeln!(out, "# HELP deckcraft_room_closed 1 once the owner ended the room.");
    let _ = writeln!(out, "# TYPE deckcraft_room_closed gauge");
    let _ = writeln!(out, "deckcraft_room_closed {}", u8::from(status.closed));
    let _ = writeln!(out, "# HELP deckcraft_journal_records Complete records in the room's journal.");
    let _ = writeln!(out, "# TYPE deckcraft_journal_records gauge");
    let _ = writeln!(out, "deckcraft_journal_records {}", status.records);
    let _ = writeln!(out, "# HELP deckcraft_journal_bytes Durable bytes in the room's journal.");
    let _ = writeln!(out, "# TYPE deckcraft_journal_bytes gauge");
    let _ = writeln!(out, "deckcraft_journal_bytes {}", status.bytes);
    let _ = writeln!(out, "# HELP deckcraft_image_version The version the room's image on disk sits at.");
    let _ = writeln!(out, "# TYPE deckcraft_image_version gauge");
    let _ = writeln!(out, "deckcraft_image_version {}", status.image);
    let _ = writeln!(out, "# HELP deckcraft_media_blobs Media payloads the room holds.");
    let _ = writeln!(out, "# TYPE deckcraft_media_blobs gauge");
    let _ = writeln!(out, "deckcraft_media_blobs {}", status.media_blobs);
    let _ = writeln!(out, "# HELP deckcraft_media_bytes Bytes those payloads occupy.");
    let _ = writeln!(out, "# TYPE deckcraft_media_bytes gauge");
    let _ = writeln!(out, "deckcraft_media_bytes {}", status.media_bytes);
    for (name, help, counter) in [
        ("deckcraft_connections_active", "Sockets the listener serves right now.", &counters.active),
        ("deckcraft_connections_total", "Sockets the listener accepted.", &counters.total),
        ("deckcraft_connections_refused_total", "Sockets refused by the connection limit.", &counters.refused),
        ("deckcraft_upgrades_total", "WebSocket upgrades completed.", &counters.upgrades),
        ("deckcraft_frames_in_total", "Client frames dispatched to the room.", &counters.frames_in),
        ("deckcraft_frames_out_total", "Room frames written to a socket.", &counters.frames_out),
        ("deckcraft_auth_failures_total", "Joins refused by the authenticator or the room.", &counters.auth_failures),
        ("deckcraft_bytes_in_total", "Client frame payload bytes read.", &counters.bytes_in),
        ("deckcraft_store_failures_total", "Accepted sets the journal refused to keep.", &counters.store_failures),
        ("deckcraft_snapshots_total", "Threshold snapshots written.", &counters.snapshots),
        ("deckcraft_compactions_total", "Journals folded into their image.", &counters.compactions),
        ("deckcraft_ttl_removals_total", "Empty rooms an idle sweep removed from disk.", &counters.ttl_removals),
        ("deckcraft_media_puts_total", "Media payloads stored by an upload.", &counters.media_puts),
        ("deckcraft_media_gc_total", "Media blobs a reference sweep or an idle sweep removed.", &counters.media_gc),
    ] {
        let _ = writeln!(out, "# HELP {name} {help}");
        let _ = writeln!(out, "# TYPE {name} counter");
        let _ = writeln!(out, "{name} {}", counter.load(Ordering::Relaxed));
    }
    out
}
