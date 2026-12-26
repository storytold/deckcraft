//! Media bytes by id: a deck names an asset, the room keeps the payload beside the document.
//!
//! A change set never carries media bytes — a picture, a font or a clip travels by id, and the
//! authoritative room serves the bytes from its own store. The store is the room's directory plus
//! `media/`: `<id>.bin` holds the payload and `<id>.type` the content type the uploader named.
//! Every write goes through a temporary name that is flushed with `fsync` before its rename, so a
//! reader sees the previous blob or the new one, never half of either.
//!
//! Nothing here logs or counts content: a blob is addressed by an id, an error names a path and a
//! step, and the operating surface only reports how many blobs and bytes the room holds.
//!
//! There is no manifest. A blob exists when its file does, so a restart serves what a previous
//! process wrote without an index to trust; [`retain`](MediaStore::retain) is the sweep that drops
//! a blob the room's document no longer names, and [`remove_all`](MediaStore::remove_all) is the
//! end of a room the idle TTL reaped.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// The directory inside a room's store directory that holds its blobs.
pub const MEDIA_DIR: &str = "media";

/// The suffix of a payload file.
pub const MEDIA_SUFFIX: &str = ".bin";

/// The suffix of the file that names a payload's content type.
pub const MEDIA_TYPE_SUFFIX: &str = ".type";

/// What a GET answers for a blob stored without a type.
pub const DEFAULT_CONTENT_TYPE: &str = "application/octet-stream";

static WRITE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Why a blob could not be read, written or swept.
#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    /// The file system refused an operation the store cannot continue without.
    #[error("media {path}: {step} failed: {source}")]
    Io {
        /// The blob or its content type.
        path: PathBuf,
        /// What the store was doing.
        step: &'static str,
        /// What the file system reported.
        source: std::io::Error,
    },
    /// The id is not one the model allocates, so no blob can be named by it.
    #[error("media id {id} is not an asset id")]
    Id {
        /// The refused id.
        id: u64,
    },
}

/// What one sweep removed: blobs and their bytes. Content is never named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sweep {
    /// Payload files removed.
    pub blobs: u64,
    /// Their bytes.
    pub bytes: u64,
}

#[derive(Debug, Default)]
struct Counts {
    blobs: u64,
    bytes: u64,
}

/// One room's media directory. Cheap to share: the counts are the only mutable state and a blob's
/// truth is its file.
pub struct MediaStore {
    dir: PathBuf,
    counts: Mutex<Counts>,
}

impl MediaStore {
    /// Open (or create) the directory and count the blobs already in it, so a restart reports the
    /// media it inherited before anyone uploads.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, std::io::Error> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let counts = scan(&dir)?;
        Ok(MediaStore { dir, counts: Mutex::new(counts) })
    }

    /// The media directory, for an embedder that backs it up or sizes it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Payload files the room holds.
    pub fn blobs(&self) -> u64 {
        self.lock().blobs
    }

    /// Their byte length.
    pub fn bytes(&self) -> u64 {
        self.lock().bytes
    }

    /// The payload for `id`, or `None` when the room holds no blob with that id.
    pub fn read(&self, id: u32) -> Result<Option<Vec<u8>>, MediaError> {
        let id = media_id(id)?;
        let path = self.blob_path(id);
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(source) => Err(MediaError::Io { path, step: "read the payload", source }),
        }
    }

    /// The content type stored beside `id`, or the default when the uploader named none.
    pub fn content_type(&self, id: u32) -> String {
        let Ok(id) = media_id(id) else { return DEFAULT_CONTENT_TYPE.to_string() };
        match fs::read_to_string(self.type_path(id)) {
            Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
            _ => DEFAULT_CONTENT_TYPE.to_string(),
        }
    }

    /// Store one payload and the content type the uploader named. Uploading the same bytes with the
    /// same type again writes nothing: a resend of one asset is the same room.
    pub fn put(&self, id: u32, content_type: &str, bytes: &[u8]) -> Result<(), MediaError> {
        let id = media_id(id)?;
        let path = self.blob_path(id);
        let previous = match fs::metadata(&path) {
            Ok(meta) => Some(meta.len()),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(source) => return Err(MediaError::Io { path, step: "inspect the payload", source }),
        };
        let unchanged =
            previous == Some(bytes.len() as u64) && self.content_type(id) == content_type && fs::read(&path).map(|old| old == bytes).unwrap_or(false);
        if unchanged {
            return Ok(());
        }
        // The type first: a payload is only served with the type written beside it.
        self.write_atomic(&self.type_path(id), content_type.as_bytes(), "write the content type")?;
        self.write_atomic(&path, bytes, "write the payload")?;
        let mut counts = self.lock();
        match previous {
            Some(len) => counts.bytes = counts.bytes.saturating_sub(len),
            None => counts.blobs += 1,
        }
        counts.bytes += bytes.len() as u64;
        Ok(())
    }

    /// Drop every blob whose id is not in `referenced`, and the content types left behind by them.
    /// Returns what was removed; the counts are re-read from the directory, so a concurrent write
    /// is counted rather than guessed at.
    pub fn retain(&self, referenced: &BTreeSet<u32>) -> Result<Sweep, MediaError> {
        let mut removed = Sweep::default();
        for entry in self.entries("list the media directory")? {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            // A crash between the temporary write and its rename leaves a file nothing reads.
            if name.ends_with(".tmp") {
                self.remove(&entry.path())?;
                continue;
            }
            let payload = blob_id(name);
            let Some(id) = payload.or_else(|| type_id(name)) else { continue };
            if referenced.contains(&id) {
                continue;
            }
            if payload.is_some() {
                removed.blobs += 1;
                removed.bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            }
            self.remove(&entry.path())?;
        }
        self.recount()?;
        Ok(removed)
    }

    /// Remove every media file of the room. The directory stays, so the live room can write the
    /// next blob without reopening.
    pub fn remove_all(&self) -> Result<Sweep, MediaError> {
        let mut removed = Sweep::default();
        for entry in self.entries("list the media directory")? {
            let name = entry.file_name();
            let is_payload = name.to_str().and_then(blob_id).is_some();
            if is_payload {
                removed.blobs += 1;
                removed.bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            }
            self.remove(&entry.path())?;
        }
        if let Ok(directory) = File::open(&self.dir) {
            let _ = directory.sync_all();
        }
        *self.lock() = Counts::default();
        Ok(removed)
    }

    fn entries(&self, step: &'static str) -> Result<Vec<fs::DirEntry>, MediaError> {
        let read = fs::read_dir(&self.dir).map_err(|source| MediaError::Io { path: self.dir.clone(), step, source })?;
        let mut entries = Vec::new();
        for entry in read {
            entries.push(entry.map_err(|source| MediaError::Io { path: self.dir.clone(), step, source })?);
        }
        Ok(entries)
    }

    /// Write `bytes` through a temporary name: a reader never sees half a blob.
    fn write_atomic(&self, path: &Path, bytes: &[u8], step: &'static str) -> Result<(), MediaError> {
        let stem = path.file_name().and_then(|name| name.to_str()).unwrap_or("blob");
        let temporary = self.dir.join(format!(".{stem}-{}-{}.tmp", std::process::id(), WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)));
        let written = (|| -> std::io::Result<()> {
            let mut file = File::create(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, path)?;
            if let Ok(directory) = File::open(&self.dir) {
                let _ = directory.sync_all();
            }
            Ok(())
        })();
        written.map_err(|source| {
            let _ = fs::remove_file(&temporary);
            MediaError::Io { path: path.to_owned(), step, source }
        })
    }

    fn remove(&self, path: &Path) -> Result<(), MediaError> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(source) => Err(MediaError::Io { path: path.to_owned(), step: "remove", source }),
        }
    }

    fn recount(&self) -> Result<(), MediaError> {
        let counts = scan(&self.dir).map_err(|source| MediaError::Io { path: self.dir.clone(), step: "count the media directory", source })?;
        *self.lock() = counts;
        Ok(())
    }

    fn blob_path(&self, id: u32) -> PathBuf {
        self.dir.join(format!("{id}{MEDIA_SUFFIX}"))
    }

    fn type_path(&self, id: u32) -> PathBuf {
        self.dir.join(format!("{id}{MEDIA_TYPE_SUFFIX}"))
    }

    fn lock(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A zero id names no asset: the model allocates from one up.
fn media_id(id: u32) -> Result<u32, MediaError> {
    if id == 0 {
        return Err(MediaError::Id { id: u64::from(id) });
    }
    Ok(id)
}

/// The asset id a payload file name names.
fn blob_id(name: &str) -> Option<u32> {
    name.strip_suffix(MEDIA_SUFFIX).and_then(|stem| stem.parse().ok()).filter(|id| *id != 0)
}

/// The asset id a content-type file name names.
fn type_id(name: &str) -> Option<u32> {
    name.strip_suffix(MEDIA_TYPE_SUFFIX).and_then(|stem| stem.parse().ok()).filter(|id| *id != 0)
}

/// Count the payload files in `dir`. A content type alone is not a blob.
fn scan(dir: &Path) -> std::io::Result<Counts> {
    let mut counts = Counts::default();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if blob_id(name).is_some() {
            counts.blobs += 1;
            counts.bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        }
    }
    Ok(counts)
}
