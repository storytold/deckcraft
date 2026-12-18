//! The room's durable store: an append-only journal of accepted change sets and the snapshot the
//! tail replays onto.
//!
//! A room that restarts must come back at the version it stopped at. The store keeps two files in
//! one directory: `snapshot.json`, a [`Snapshot`] image written when the room is anchored and again
//! every `snapshot_after` accepted sets, and `journal.bin`, one length-prefixed record per accepted
//! set, flushed with `fsync` before the room fans the set out. A restore is `snapshot` plus the
//! records newer than its version, applied through [`Session::apply_remote`] — the same path a
//! joining replica follows, so the document, the replicated `Texts` sequence and the per-actor
//! history are rebuilt, not trusted from bytes.
//!
//! A record is only written after the set was accepted, and it is acknowledged to its author after
//! the bytes are durable. A process that dies mid-write therefore leaves a torn tail: the record it
//! was writing was never acknowledged, so [`Store::open`] drops exactly that partial record and the
//! room starts at the last complete one. A record that is not truncated but corrupt is refused —
//! silently skipping it would move the version over a hole.
//!
//! A journal that only ever grows keeps every accepted set for the life of the room. [`Store::compact`]
//! folds them into the image — the room's current document becomes the base at the head, the records
//! it covers are cut back to the header — and [`Store::needs_compaction`] says when a store with a
//! threshold has reached it. The image is made durable before the records are cut, so a crash between
//! the two leaves records at or below the image's version, which a restore already skips.
//!
//! A room that has no peer and never accepted a set holds nothing but the opening image, and the
//! source document still describes it. [`Store::reap`] drops such a room's files after its TTL; a
//! room that accepted a set is never dropped, however idle, and the live room outlives its files
//! ([`Store::revive`] writes the anchor again before the next set is journaled).
//!
//! The store never logs a record: its errors name a path, an offset and (for a replay) the wire's
//! reject code, never a slide, a text or a token.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use deckcraft_collab_adapter::{ChangeSet, RejectCode, Session, Snapshot};
use serde::{Deserialize, Serialize};

use crate::media::{self, MediaStore};

/// The bytes `journal.bin` starts with. A file that does not begin with them is not this store.
pub const JOURNAL_MAGIC: &[u8; 8] = b"DECKJRN1";

/// The journal file inside the store directory.
pub const JOURNAL_FILE: &str = "journal.bin";

/// The snapshot file inside the store directory.
pub const SNAPSHOT_FILE: &str = "snapshot.json";

/// The largest record the journal accepts. One record carries one change set, far below this
/// bound; a length field above it is a corrupt file, not a record.
pub const RECORD_LIMIT: usize = 16 * 1024 * 1024;

/// Bytes of the little-endian length that precedes every record.
const LENGTH_BYTES: usize = 4;

static SNAPSHOT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Why the store could not be opened, read back or appended to.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The file system refused an operation the store cannot continue without.
    #[error("store {path}: {step} failed: {source}")]
    Io {
        /// The store directory or file.
        path: PathBuf,
        /// What the store was doing.
        step: &'static str,
        /// What the file system reported.
        source: std::io::Error,
    },
    /// The journal does not begin with [`JOURNAL_MAGIC`].
    #[error("store {path}: the journal does not begin with this store's header")]
    Header {
        /// The journal file.
        path: PathBuf,
    },
    /// A length field is zero or above [`RECORD_LIMIT`], or a complete record does not decode.
    #[error("store {path}: the record at byte {offset} is not one this store wrote")]
    Record {
        /// The journal file.
        path: PathBuf,
        /// Where the record starts.
        offset: u64,
    },
    /// The file is no longer the bytes this store validated: a record was lost or an outsider
    /// wrote after the store opened.
    #[error("store {path}: the journal changed after it was opened (opened at {expected} bytes, {actual} now)")]
    Changed {
        /// The journal file.
        path: PathBuf,
        /// The length the store validated.
        expected: u64,
        /// The length the file has now.
        actual: u64,
    },
    /// A previous append failed and the file could not be put back at its durable prefix.
    #[error("store {path} is unusable after: {reason}")]
    Broken {
        /// The journal file.
        path: PathBuf,
        /// Why the rollback failed.
        reason: String,
    },
    /// There are records but no snapshot to replay them onto: the base document is missing.
    #[error("store {path}: the journal holds {records} record(s) but there is no snapshot to replay them onto")]
    Unanchored {
        /// The store directory.
        path: PathBuf,
        /// How many complete records the journal holds.
        records: usize,
    },
    /// A record does not land on the head the replay reached: the journal is not contiguous.
    #[error("store {path}: record {record} carries version {reached} but the room is at {version}")]
    Version {
        /// The journal file.
        path: PathBuf,
        /// The zero-based record position after the snapshot.
        record: usize,
        /// The version the record names.
        reached: u64,
        /// The head the replay reached before it.
        version: u64,
    },
    /// The room refused a journaled set on replay. Only the wire code is carried: a reject message
    /// can name an object, and a record's bytes are never quoted into an error.
    #[error("store {path}: record {record} was refused on replay ({code})")]
    Replay {
        /// The journal file.
        path: PathBuf,
        /// The zero-based record position after the snapshot.
        record: usize,
        /// The wire code the session answered with.
        code: &'static str,
    },
    /// A snapshot image does not decode.
    #[error("snapshot {path}: {source}")]
    Image {
        /// The snapshot file.
        path: PathBuf,
        /// What the JSON codec reported.
        source: serde_json::Error,
    },
    /// The snapshot decoded but its journal did not replay into a room.
    #[error("snapshot {path}: the image does not restore a room")]
    Restore {
        /// The snapshot file.
        path: PathBuf,
    },
    /// A blob the image names could not be read back from the room's media directory.
    #[error("store {path}: media {id} could not be read")]
    Media {
        /// The media directory.
        path: PathBuf,
        /// The id the image names.
        id: u32,
    },
    /// A delivery marked durable did not carry an accepted change set.
    #[error("the durable delivery does not carry an accepted change set")]
    NotDurable,
    /// Compaction has no document to make the new base.
    #[error("store {path}: the room has no document to fold the journal into")]
    NoDocument {
        /// The store directory.
        path: PathBuf,
    },
}

/// One accepted set as the journal keeps it: the head it reached and the set itself.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    version: u64,
    set: ChangeSet,
}

/// What the store remembers about the journal it validated.
struct Durable {
    entries: usize,
    len: u64,
    since_snapshot: u64,
    broken: Option<String>,
    /// The version of the image on disk, once it is known: `load` reads it and every write of an
    /// image records it. `None` means no image has been read or written yet.
    image: Option<u64>,
    /// The second the room was last seen holding no peer, if it is idle.
    idle_since: Option<u64>,
    /// An idle sweep removed this store's files; the next accepted set writes the anchor again.
    evicted: bool,
}

/// The durable half of one room: the journal and the snapshot beside it.
pub struct Store {
    dir: PathBuf,
    snapshot_after: u64,
    compact_after: u64,
    durable: Mutex<Durable>,
}

impl Store {
    /// Open or create the store in `dir`. A missing journal becomes an empty one; a journal that
    /// ends in a torn record is truncated to the last complete record, because that record was
    /// never acknowledged. A corrupt header, a corrupt length or a foreign file is refused.
    ///
    /// `snapshot_after` is how many accepted sets may follow the last snapshot before the room
    /// writes a new one. Zero disables threshold snapshots (the anchor image is still written).
    /// Compaction is off until [`with_compaction`](Self::with_compaction) names a threshold.
    pub fn open(dir: impl Into<PathBuf>, snapshot_after: u64) -> Result<Self, StoreError> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(|source| io_error(&dir, "create the directory", source))?;
        let path = dir.join(JOURNAL_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(io_error(&path, "read", source)),
        };
        let (entries, len) = if bytes.is_empty() {
            create_journal(&path)?;
            (0, JOURNAL_MAGIC.len() as u64)
        } else {
            let split = split(&path, &bytes)?;
            match split.torn {
                // The last write was interrupted before the record was acknowledged. Dropping it
                // puts the file back at its durable prefix; the room starts at the record before.
                Some(offset) => {
                    truncate(&path, offset)?;
                    (split.entries.len(), offset)
                }
                None => (split.entries.len(), bytes.len() as u64),
            }
        };
        Ok(Store {
            dir,
            snapshot_after,
            compact_after: 0,
            durable: Mutex::new(Durable { entries, len, since_snapshot: 0, broken: None, image: None, idle_since: None, evicted: false }),
        })
    }

    /// The store's directory. The media directory lives beside the journal and the image.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The store that folds its journal into the image once `compact_after` accepted sets follow
    /// the last one. Zero leaves compaction to an explicit [`compact`](Self::compact) call.
    pub fn with_compaction(mut self, compact_after: u64) -> Self {
        self.compact_after = compact_after;
        self
    }

    /// How many accepted sets the journal may hold before it is folded. Zero means it never is
    /// on its own.
    pub fn compaction_threshold(&self) -> u64 {
        self.compact_after
    }

    /// Whether the journal has reached the threshold and should be folded now.
    pub fn needs_compaction(&self) -> bool {
        self.compact_after != 0 && self.lock().entries as u64 >= self.compact_after
    }

    /// The version the image on disk sits at, once the store has read or written one.
    pub fn image_version(&self) -> Option<u64> {
        self.lock().image
    }

    /// Whether an idle sweep removed this store's files, so the next accepted set rewrites the
    /// anchor before it is journaled.
    pub fn evicted(&self) -> bool {
        self.lock().evicted
    }

    /// How many complete records the journal holds.
    pub fn records(&self) -> usize {
        self.lock().entries
    }

    /// The durable byte length of the journal, header included.
    pub fn bytes(&self) -> u64 {
        self.lock().len
    }

    /// Whether the room should write a new snapshot now.
    pub fn needs_snapshot(&self) -> bool {
        self.snapshot_after != 0 && self.lock().since_snapshot >= self.snapshot_after
    }

    /// Rebuild the room the store holds, or `None` when the store is fresh. Media payloads are
    /// restored from the store's directory when one is handed in; see [`load_with_media`](Self::load_with_media).
    ///
    /// The snapshot is restored first, then every record newer than its version is applied in
    /// order. A record at or below the snapshot's version is already inside the image and is
    /// skipped; a record that skips or repeats a version refuses the restore instead of moving the
    /// head over a hole.
    pub fn load(&self) -> Result<Option<Session>, StoreError> {
        self.load_with_media(None)
    }

    /// The same restore with the room's media store, so a payload the image names by id is read
    /// from the store before the journal replays. A blob the store does not hold stays a
    /// placeholder: the upload may land later, and the live room installs it when it does.
    pub fn load_with_media(&self, media: Option<&MediaStore>) -> Result<Option<Session>, StoreError> {
        let entries = self.read_all()?;
        let image = self.read_snapshot()?;
        let Some(snapshot) = image else {
            if entries.is_empty() {
                self.set_since(0);
                return Ok(None);
            }
            return Err(StoreError::Unanchored { path: self.dir.clone(), records: entries.len() });
        };
        let snapshot_version = snapshot.version;
        self.lock().image = Some(snapshot_version);
        let payloads = match media {
            Some(store) => {
                let mut payloads = Vec::with_capacity(snapshot.media.len());
                for id in &snapshot.media {
                    match store.read(*id) {
                        Ok(Some(bytes)) => payloads.push((*id, bytes)),
                        Ok(None) => {}
                        Err(_) => return Err(StoreError::Media { path: self.dir.join(media::MEDIA_DIR), id: *id }),
                    }
                }
                payloads
            }
            None => Vec::new(),
        };
        let mut session = snapshot.restore_with(payloads).map_err(|_| StoreError::Restore { path: self.snapshot_path() })?;
        let mut since = 0;
        for (index, entry) in entries.iter().enumerate() {
            let record: Record = serde_json::from_slice(&entry.1).map_err(|_| StoreError::Record { path: self.journal_path(), offset: entry.0 })?;
            if record.version <= snapshot_version {
                continue;
            }
            if record.version != session.version().saturating_add(1) {
                return Err(StoreError::Version { path: self.journal_path(), record: index, reached: record.version, version: session.version() });
            }
            let applied = session.apply_remote(record.set).map_err(|reject| StoreError::Replay {
                path: self.journal_path(),
                record: index,
                code: reject_code(reject.code),
            })?;
            if applied.version != record.version {
                return Err(StoreError::Version { path: self.journal_path(), record: index, reached: record.version, version: applied.version });
            }
            since += 1;
        }
        // A journal step can create a media entry the image predates (a picture inserted by media
        // id): the replay above made its placeholder, so fill every payload the store holds but
        // the restored document still lacks.
        if let Some(store) = media
            && let Some(document) = session.document()
        {
            let loaded: std::collections::BTreeSet<u32> = document.embedded_payloads().into_iter().map(|(id, ..)| id).collect();
            let missing: Vec<u32> = document.embedded_payload_ids().into_iter().filter(|id| !loaded.contains(id)).collect();
            for id in missing {
                match store.read(id) {
                    Ok(Some(bytes)) => {
                        session.install_media(id, bytes);
                    }
                    Ok(None) => {}
                    Err(_) => return Err(StoreError::Media { path: self.dir.join(media::MEDIA_DIR), id }),
                }
            }
        }
        self.set_since(since);
        Ok(Some(session))
    }

    /// Anchor a fresh store: write the opening image when there is none. A store that already holds
    /// records without a snapshot is refused, because no base could replay them.
    pub fn begin(&self, session: &Session) -> Result<(), StoreError> {
        match fs::metadata(self.snapshot_path()) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&self.snapshot_path(), "inspect", source)),
        }
        if self.records() > 0 {
            return Err(StoreError::Unanchored { path: self.dir.clone(), records: self.records() });
        }
        self.snapshot(session)
    }

    /// Append one accepted set and flush it with `fsync`. On failure the journal is back at its
    /// previous length, so the version the record would have carried is not durable.
    pub fn append(&self, version: u64, set: &ChangeSet) -> Result<(), StoreError> {
        let record = Record { version, set: set.clone() };
        let payload = serde_json::to_vec(&record).map_err(|source| StoreError::Image { path: self.journal_path(), source })?;
        self.write_record(&payload)
    }

    /// Write the room's current image and make it the threshold base. The journal is not truncated:
    /// records at or below the image's version are skipped on restore, and
    /// [`compact`](Self::compact) is the step that cuts them.
    pub fn snapshot(&self, session: &Session) -> Result<(), StoreError> {
        let image = session.snapshot();
        self.write_image(&image)?;
        self.set_since(0);
        Ok(())
    }

    /// Fold the journal into the image: the room's current document becomes the base at its head,
    /// the image carries no journal, and the records it covers are cut back to the header. Returns
    /// the version the image sits at, or `None` for a store that never accepted a set.
    ///
    /// The image is durable before the journal is cut, so a crash between the two leaves records at
    /// or below the image's version, which a restore already skips. The live session is only read:
    /// its per-actor history and `Texts` sequence stay, so an undo still reaches the sets a client
    /// made before the fold.
    pub fn compact(&self, session: &Session) -> Result<Option<u64>, StoreError> {
        {
            let state = self.lock();
            if let Some(reason) = &state.broken {
                return Err(StoreError::Broken { path: self.journal_path(), reason: reason.clone() });
            }
            // An evicted store never accepted a set, so it has no journal to fold.
            if state.evicted {
                return Ok(None);
            }
        }
        let Some(document) = session.document_arc() else {
            return Err(StoreError::NoDocument { path: self.dir.clone() });
        };
        let mut image = session.snapshot();
        image.base = document;
        image.base_version = image.version;
        image.journal.clear();
        self.write_image(&image)?;
        self.truncate_journal()?;
        self.set_since(0);
        Ok(Some(image.version))
    }

    /// Note that the room held no peer at `now`. The first observation starts the clock, so a room
    /// is measured from the moment it was last held; [`busy`](Self::busy) restarts the measurement.
    pub fn idle(&self, now: u64) {
        let mut state = self.lock();
        if state.idle_since.is_none() {
            state.idle_since = Some(now);
        }
    }

    /// The room took a peer again: the idle clock is cleared.
    pub fn busy(&self) {
        self.lock().idle_since = None;
    }

    /// Drop a room that no peer has held for `ttl` seconds and that never accepted a set, and
    /// return whether its files were removed.
    ///
    /// The room's data cannot be lost by construction: the image is the source document at version
    /// zero, and the source still describes it, so a restart reopens from the document. A room that
    /// accepted a set holds an image or records that describe edits nobody else has, and is never
    /// dropped, however idle; neither is a store whose validation broke.
    pub fn reap(&self, now: u64, ttl: u64) -> bool {
        if ttl == 0 {
            return false;
        }
        let mut state = self.lock();
        if state.broken.is_some() || state.evicted || state.entries > 0 || state.image != Some(0) {
            return false;
        }
        let Some(since) = state.idle_since else {
            state.idle_since = Some(now);
            return false;
        };
        if now.saturating_sub(since) < ttl {
            return false;
        }
        match self.remove_files() {
            Ok(()) => {
                state.entries = 0;
                state.len = 0;
                state.image = None;
                state.idle_since = None;
                state.evicted = true;
                true
            }
            Err(reason) => {
                state.broken = Some(reason);
                false
            }
        }
    }

    /// Write the anchor again after [`reap`](Self::reap) removed it: the room's session outlived
    /// its files, so its image becomes the base and the journal starts empty.
    pub fn revive(&self, session: &Session) -> Result<(), StoreError> {
        let path = self.journal_path();
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(JOURNAL_MAGIC).map_err(|source| io_error(&path, "write the header", source))?;
                file.sync_all().map_err(|source| io_error(&path, "flush the header", source))?;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(source) => return Err(io_error(&path, "create", source)),
        }
        {
            let mut state = self.lock();
            state.entries = 0;
            state.len = JOURNAL_MAGIC.len() as u64;
            state.evicted = false;
        }
        self.snapshot(session)
    }

    /// Write one image through a temporary name: a reader never sees half an image.
    fn write_image(&self, image: &Snapshot) -> Result<(), StoreError> {
        let bytes = image.encode().map_err(|source| StoreError::Image { path: self.snapshot_path(), source })?;
        let path = self.snapshot_path();
        let temporary = self.dir.join(format!(".snapshot-{}-{}.tmp", std::process::id(), SNAPSHOT_SEQUENCE.fetch_add(1, Ordering::Relaxed)));
        let written = (|| -> std::io::Result<()> {
            let mut file = File::create(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, &path)?;
            if let Ok(directory) = File::open(&self.dir) {
                let _ = directory.sync_all();
            }
            Ok(())
        })();
        match written {
            Ok(()) => {
                self.lock().image = Some(image.version);
                Ok(())
            }
            Err(source) => {
                let _ = fs::remove_file(&temporary);
                Err(io_error(&path, "write the snapshot", source))
            }
        }
    }

    /// Cut the journal back to its header and make the cut durable.
    fn truncate_journal(&self) -> Result<(), StoreError> {
        let mut state = self.lock();
        let path = self.journal_path();
        let result = (|| -> std::io::Result<()> {
            let file = OpenOptions::new().write(true).open(&path)?;
            file.set_len(JOURNAL_MAGIC.len() as u64)?;
            file.sync_all()
        })();
        match result {
            Ok(()) => {
                state.entries = 0;
                state.len = JOURNAL_MAGIC.len() as u64;
                Ok(())
            }
            Err(source) => Err(io_error(&path, "cut the journal back to its header", source)),
        }
    }

    /// Remove the journal and the image; the directory stays, so a `Store` keeps its path.
    fn remove_files(&self) -> Result<(), String> {
        for path in [self.journal_path(), self.snapshot_path()] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(format!("removing {} failed: {error}", path.display())),
            }
        }
        if let Ok(directory) = File::open(&self.dir) {
            let _ = directory.sync_all();
        }
        Ok(())
    }

    fn snapshot_path(&self) -> PathBuf {
        self.dir.join(SNAPSHOT_FILE)
    }

    fn journal_path(&self) -> PathBuf {
        self.dir.join(JOURNAL_FILE)
    }

    fn lock(&self) -> MutexGuard<'_, Durable> {
        self.durable.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_since(&self, since: u64) {
        self.lock().since_snapshot = since;
    }

    fn read_snapshot(&self) -> Result<Option<Snapshot>, StoreError> {
        let path = self.snapshot_path();
        match fs::read(&path) {
            Ok(bytes) => Snapshot::decode(&bytes).map(Some).map_err(|source| StoreError::Image { path, source }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(source) => Err(io_error(&path, "read the snapshot", source)),
        }
    }

    /// Every complete record, after checking the journal is still the file the store validated.
    fn read_all(&self) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        let state = self.lock();
        if let Some(reason) = &state.broken {
            return Err(StoreError::Broken { path: self.journal_path(), reason: reason.clone() });
        }
        let path = self.journal_path();
        let bytes = fs::read(&path).map_err(|source| io_error(&path, "read", source))?;
        if bytes.len() as u64 != state.len {
            return Err(StoreError::Changed { path, expected: state.len, actual: bytes.len() as u64 });
        }
        let split = split(&path, &bytes)?;
        if split.torn.is_some() {
            return Err(StoreError::Changed { path, expected: state.len, actual: bytes.len() as u64 });
        }
        Ok(split.entries.into_iter().map(|(offset, bytes)| (offset, bytes.to_vec())).collect())
    }

    fn write_record(&self, payload: &[u8]) -> Result<(), StoreError> {
        let mut state = self.lock();
        let path = self.journal_path();
        if let Some(reason) = &state.broken {
            return Err(StoreError::Broken { path, reason: reason.clone() });
        }
        if payload.is_empty() || payload.len() > RECORD_LIMIT {
            return Err(StoreError::Record { path, offset: state.len });
        }
        let actual = fs::metadata(&path).map_err(|source| io_error(&path, "inspect", source))?.len();
        if actual != state.len {
            return Err(StoreError::Changed { path, expected: state.len, actual });
        }
        let mut framed = Vec::with_capacity(LENGTH_BYTES + payload.len());
        framed.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        framed.extend_from_slice(payload);
        let written = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new().append(true).open(&path)?;
            file.write_all(&framed)?;
            file.sync_all()
        })();
        match written {
            Ok(()) => {
                state.len += framed.len() as u64;
                state.entries += 1;
                state.since_snapshot = state.since_snapshot.saturating_add(1);
                Ok(())
            }
            Err(error) => match rollback(&path, state.len) {
                Ok(()) => Err(io_error(&path, "append and flush", error)),
                Err(reason) => {
                    state.broken = Some(reason.clone());
                    Err(StoreError::Broken { path, reason })
                }
            },
        }
    }
}

/// A store error names the file system, never a record's bytes.
fn io_error(path: &Path, step: &'static str, source: std::io::Error) -> StoreError {
    StoreError::Io { path: path.to_owned(), step, source }
}

/// The wire term for a refused replay, so an error carries a code instead of a message.
fn reject_code(code: RejectCode) -> &'static str {
    match code {
        RejectCode::Forbidden => "forbidden",
        RejectCode::Stale => "stale",
        RejectCode::Invalid => "invalid",
        RejectCode::Dead => "dead",
        RejectCode::UndoConflict => "undoConflict",
        RejectCode::Locked => "locked",
    }
}

/// Write the header of a missing journal and make the name durable.
fn create_journal(path: &Path) -> Result<(), StoreError> {
    let mut file = OpenOptions::new().append(true).create(true).open(path).map_err(|source| io_error(path, "create", source))?;
    file.write_all(JOURNAL_MAGIC).map_err(|source| io_error(path, "write the header", source))?;
    file.sync_all().map_err(|source| io_error(path, "flush the header", source))?;
    Ok(())
}

/// Put the file back at `len` after a failed append. Returns why the rollback itself failed.
fn rollback(path: &Path, len: u64) -> Result<(), String> {
    let result = (|| -> std::io::Result<()> {
        let file = OpenOptions::new().write(true).open(path)?;
        file.set_len(len)?;
        file.sync_all()
    })();
    result.map_err(|error| format!("rolling back to {len} bytes failed: {error}"))
}

/// Cut the journal back to its last complete record.
fn truncate(path: &Path, len: u64) -> Result<(), StoreError> {
    let result = (|| -> std::io::Result<()> {
        let file = OpenOptions::new().write(true).open(path)?;
        file.set_len(len)?;
        file.sync_all()
    })();
    result.map_err(|source| io_error(path, "truncate the torn tail", source))
}

/// What one pass over the journal found: every complete record and where a torn one starts.
struct Split<'a> {
    entries: Vec<(u64, &'a [u8])>,
    torn: Option<u64>,
}

/// Split a journal into complete records. A length header that is not fully written, or a payload
/// shorter than its length, is the torn tail; a zero or oversized length is corruption.
fn split<'a>(path: &Path, bytes: &'a [u8]) -> Result<Split<'a>, StoreError> {
    if bytes.len() < JOURNAL_MAGIC.len() || &bytes[..JOURNAL_MAGIC.len()] != JOURNAL_MAGIC {
        return Err(StoreError::Header { path: path.to_owned() });
    }
    let mut rest = &bytes[JOURNAL_MAGIC.len()..];
    let mut offset = JOURNAL_MAGIC.len() as u64;
    let mut entries = Vec::new();
    while !rest.is_empty() {
        if rest.len() < LENGTH_BYTES {
            return Ok(Split { entries, torn: Some(offset) });
        }
        let length = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        if length == 0 || length > RECORD_LIMIT {
            return Err(StoreError::Record { path: path.to_owned(), offset });
        }
        if rest.len() < LENGTH_BYTES + length {
            return Ok(Split { entries, torn: Some(offset) });
        }
        entries.push((offset, &rest[LENGTH_BYTES..LENGTH_BYTES + length]));
        rest = &rest[LENGTH_BYTES + length..];
        offset += (LENGTH_BYTES + length) as u64;
    }
    Ok(Split { entries, torn: None })
}
