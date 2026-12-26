//! Crash recovery (PowerPoint's AutoRecover): unsaved changes of every open presentation are
//! written to a recovery folder (`file.recovery.save`, called on a timer by the app and after a
//! command panics); saving or closing a presentation removes its entry; after a crash
//! `file.recovery.open` reopens what was left there as unsaved presentations that remember where
//! they were saved.
//!
//! An entry is `<uid>.deckcraft` (the presentation) plus `<uid>.json` (`{"path", "title",
//! "saved", "owner"}`: the original file, the title, when it was written (Unix seconds) and the
//! instance that owns it). Unacknowledged media losses are kept separately in `<uid>.repair.json`,
//! so older instances can still read ownership metadata and cannot erase the loss report by
//! rewriting their known fields.
//!
//! Several instances share the folder. Document uids are unique across processes, each instance
//! holds a lock on `owner-<instance>.lock` while it runs, and `file.recovery.open` leaves alone
//! the entries of an instance whose lock is still held. Opening an entry doesn't delete it: the
//! recovered presentation keeps the entry's uid, so the snapshot stays on disk until the next
//! recovery save replaces it or a save of the presentation removes it.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{DocState, EngineError, Result, Session};

/// The platform's per-user recovery folder.
pub fn default_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support/DeckCraft/Recovery"));
    }
    if cfg!(target_os = "windows") {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("DeckCraft").join("Recovery"));
    }
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".local/share"))).map(|d| d.join("deckcraft/recovery"))
}

/// Uids and instance ids stay below 2^53 so they survive JSON numbers read as `f64`.
pub(crate) const UID_MASK: u64 = (1 << 53) - 1;

/// This process's random id, with the low 24 bits clear so its document uids (id + counter) don't
/// run into another instance's.
pub fn instance_id() -> u64 {
    static ID: OnceLock<u64> = OnceLock::new();
    *ID.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        // No PIDs and no std::time on wasm (`std::process::id()` and
        // `SystemTime::now()` panic there): the browser clock stands in.
        #[cfg(target_arch = "wasm32")]
        h.write_u64(js_sys::Date::now() as u64);
        #[cfg(not(target_arch = "wasm32"))]
        h.write_u32(std::process::id());
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            h.write_u128(d.as_nanos());
        }
        // Never 0: old entries are numbered from 1.
        ((h.finish() & UID_MASK) & !0xFF_FFFF).max(1 << 24)
    })
}

fn lock_path(dir: &Path, owner: u64) -> PathBuf {
    dir.join(format!("owner-{owner}.lock"))
}

/// Hold this instance's lock in `dir` for the rest of the process (once per folder).
fn claim_dir(dir: &Path) -> Result<()> {
    static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
    let mut held = HELD.lock().map_err(|e| EngineError::Other(format!("recovery: could not acquire instance lock: {e}")))?;
    let previous = held.iter().position(|(d, _)| d == dir);
    let path = lock_path(dir, instance_id());
    if previous.is_some() && path.is_file() {
        return Ok(());
    }
    let file = File::create(&path)
        .and_then(|f| f.try_lock().map(|()| f).map_err(std::io::Error::other))
        .map_err(|e| EngineError::Other(format!("recovery: could not lock {}: {e}", path.display())))?;
    if let Some(previous) = previous {
        held[previous].1 = file;
    } else {
        held.push((dir.to_path_buf(), file));
    }
    Ok(())
}

struct TakeoverGuard(File);

impl Drop for TakeoverGuard {
    fn drop(&mut self) {
        // A forked child can briefly retain this file description before exec.
        // Explicit unlock releases it even while an inherited or cloned handle is alive.
        if let Err(error) = self.0.unlock() {
            log::warn!("recovery: could not release takeover coordination: {error}");
        }
    }
}

/// Serialize owner inspection and takeover across instances; absent folders have no entries.
fn takeover_lock(dir: &Path) -> Result<Option<TakeoverGuard>> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let path = dir.join("takeover.lock");
    if std::fs::metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(EngineError::Other("Recovery coordination requires a regular lock file; check the recovery folder".into()));
    }
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| EngineError::Other(format!("Could not coordinate recovery: {e}; check the recovery folder's permissions and try again")))?;
    file.try_lock().map_err(|e| EngineError::Other(format!("Could not coordinate recovery: {e}; close other instances and try again")))?;
    Ok(Some(TakeoverGuard(file)))
}

/// Whether another running instance holds `owner`'s lock in `dir`.
fn owner_alive(dir: &Path, owner: u64) -> bool {
    let Ok(f) = File::open(lock_path(dir, owner)) else { return false };
    matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// Write `bytes` to `path` through a temporary file and a rename, so a crash never leaves it torn.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp).map_err(|e| EngineError::Other(format!("{}: {e}", tmp.display())))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        EngineError::Other(format!("{}: {e}", path.display()))
    })
}

/// Presentations reopened per start; the rest stay on disk for the next one, so a folder
/// full of entries can't stall start-up.
pub const MAX_REOPEN: usize = 32;
/// Bound failed parsing/takeover work separately, leaving room past a full reopen quota.
const MAX_FAILED_REOPEN: usize = MAX_REOPEN * 4;
/// Largest entry read back.
const MAX_ENTRY_BYTES: u64 = 2 << 30;
const MAX_META_BYTES: u64 = 8 << 20;
/// Ownership must remain readable by older instances, whose sidecar limit is 64 KiB.
const MAX_OWNER_META_BYTES: u64 = 64 << 10;

fn json_bytes(value: &impl Serialize, limit: u64) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(|e| EngineError::Other(format!("recovery metadata: {e}")))?;
    if bytes.len() as u64 > limit {
        return Err(EngineError::Other("Recovery metadata is too large; no checkpoint was changed".into()));
    }
    Ok(bytes)
}

/// `p` as bytes when it's a regular file no bigger than `max`: reading a FIFO left where an
/// entry belongs would block start-up forever.
fn read_regular(p: &Path, max: u64) -> Option<Vec<u8>> {
    let m = std::fs::metadata(p).ok()?;
    (m.is_file() && m.len() <= max).then(|| std::fs::read(p).ok()).flatten()
}

fn files(dir: &Path, uid: u64) -> (PathBuf, PathBuf) {
    (dir.join(format!("{uid}.deckcraft")), dir.join(format!("{uid}.json")))
}

fn repair_path(dir: &Path, uid: u64) -> PathBuf {
    dir.join(format!("{uid}.repair.json"))
}

fn write_repair_record(dir: &Path, uid: u64, media: &[String]) -> Result<()> {
    let path = repair_path(dir, uid);
    if media.is_empty() && !path.exists() {
        return Ok(());
    }
    write_atomic(&path, &json_bytes(&media, MAX_META_BYTES)?)
}

fn checkpoint_damage(dir: &Path, uid: u64, meta: &mut Value, mut media: Vec<String>) -> Result<crate::cmd::file::Damage> {
    let path = repair_path(dir, uid);
    if path.try_exists().map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))? {
        let bytes =
            read_regular(&path, MAX_META_BYTES).ok_or_else(|| EngineError::Other(format!("{}: unreadable recovery loss report", path.display())))?;
        let previous: Vec<String> = serde_json::from_slice(&bytes).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?;
        media.extend(previous);
    }
    // Move diagnostics written by the earlier in-development layout into the independent record.
    if let Some(Value::Array(previous)) = meta.as_object_mut().and_then(|object| object.remove("damagedMedia")) {
        media.extend(previous.into_iter().filter_map(|value| match value {
            Value::String(message) => Some(message),
            _ => None,
        }));
    }
    media.sort_unstable();
    media.dedup();
    Ok(crate::cmd::file::Damage { media, ..Default::default() })
}

fn now_secs() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

/// Remove a presentation's recovery entry (it was saved or closed).
pub fn discard(dir: &Path, uid: u64) -> Result<()> {
    let (d, m) = files(dir, uid);
    // Keep ownership and loss evidence until the checkpoint is confirmed absent.
    for path in [d, m, repair_path(dir, uid)] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(EngineError::Other(format!("Could not remove recovery entry {}: {e}", path.display()))),
        }
    }
    Ok(())
}

/// Write entries for the unsaved presentations (and drop those of saved ones). Returns how many
/// were written.
pub fn save(s: &Session, dir: &Path) -> Result<usize> {
    // On Unix every folder made here is owner-only (`0o700`), like the entries in it: with the
    // default mode other accounts could list them. A folder that already exists keeps its mode.
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| EngineError::Other(format!("{}: {e}", dir.display())))?;
    claim_dir(dir)?;
    let mut n = 0;
    let mut failures = Vec::new();
    for d in s.documents() {
        let result = (|| {
            if !d.is_dirty() {
                return discard(dir, d.uid);
            }
            let (doc, meta) = files(dir, d.uid);
            let m = json!({"path": d.path, "title": d.title(), "saved": now_secs(), "owner": instance_id()});
            let metadata = json_bytes(&m, MAX_OWNER_META_BYTES)?;
            let bytes = deckcraft_format::save(&d.doc).map_err(|e| EngineError::Other(e.to_string()))?;
            let replacing = doc.try_exists().map_err(|e| EngineError::Other(format!("{}: {e}", doc.display())))?;
            if !replacing {
                write_repair_record(dir, d.uid, &d.recovery_damage)?;
                // Publish readable ownership before a first checkpoint becomes discoverable.
                write_atomic(&meta, &metadata)?;
                write_atomic(&doc, &bytes)?;
            } else {
                let previous = read_regular(&meta, MAX_META_BYTES).and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
                if previous.as_ref().and_then(|value| value.get("path")) != Some(&m["path"]) {
                    // Neither the old nor the new snapshot may borrow the other's Save As
                    // destination if either publication fails or the process stops between them.
                    let mut detached = m.clone();
                    detached["path"] = Value::Null;
                    write_atomic(&meta, &json_bytes(&detached, MAX_OWNER_META_BYTES)?)?;
                }
                if !d.recovery_damage.is_empty() {
                    write_repair_record(dir, d.uid, &d.recovery_damage)?;
                }
                write_atomic(&doc, &bytes)?;
                // An acknowledged repair report belongs to the old snapshot until replacement.
                if d.recovery_damage.is_empty() {
                    write_repair_record(dir, d.uid, &[])?;
                }
                write_atomic(&meta, &metadata)?;
            }
            n += 1;
            Ok(())
        })();
        if let Err(error) = result {
            failures.push(format!("{}: {error}", d.title()));
        }
    }
    if !failures.is_empty() {
        return Err(EngineError::Other(failures.join("\n")));
    }
    Ok(n)
}

/// Entries in `dir`: (uid, metadata).
pub fn list(dir: &Path) -> Vec<(u64, Value)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(std::ffi::OsStr::to_str) != Some("deckcraft") {
            continue;
        }
        if !std::fs::metadata(&p).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Some(uid) = p.file_stem().and_then(std::ffi::OsStr::to_str).and_then(|s| s.parse::<u64>().ok()) else { continue };
        // Metadata is a file on disk: anything but an object (corrupt, hand-edited) counts as none.
        let meta = read_regular(&p.with_extension("json"), MAX_META_BYTES)
            .and_then(|t| serde_json::from_slice::<Value>(&t).ok())
            .filter(Value::is_object)
            .unwrap_or(json!({}));
        out.push((uid, meta));
    }
    out.sort_by_key(|e| e.0);
    out
}

/// Documents opened by recovery, including losses that require saving a repaired copy.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenReport {
    pub opened: Vec<usize>,
    pub damaged_documents: Vec<RecoveredDamage>,
    pub failed_entries: Vec<RecoveryFailure>,
}

/// A checkpoint preserved on disk because it could not be read or safely taken over.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryFailure {
    pub uid: u64,
    pub title: String,
    pub message: String,
}

/// Damage in an opened checkpoint, identified by its document index.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredDamage {
    pub document: usize,
    pub damaged_media: Vec<String>,
}

/// Reopen every entry left by an instance that is no longer running as an unsaved presentation.
/// Entries stay on disk, now owned by this instance: the presentation keeps the entry's uid, so
/// the next recovery save replaces the snapshot and saving or closing it removes it. Entries of a
/// running instance, unreadable entries and entries already open here are left alone. Returns the
/// opened documents' indices and damage diagnostics. Damaged checkpoints open as unassociated
/// repaired copies; healthy checkpoints remember their original save destination. At most
/// [`MAX_REOPEN`] are opened per start, the newest first; the rest wait for the next one.
pub fn open(s: &mut Session, dir: &Path) -> Result<OpenReport> {
    let me = instance_id();
    let mut report = OpenReport::default();
    let mut notices = Vec::new();
    // Different instance locks do not serialize simultaneous takeovers. Hold one stable
    // folder lock while reading owners and committing ownership; the next opener re-reads.
    let _takeover = takeover_lock(dir)?;
    let mut entries = list(dir);
    entries.sort_by_key(|(uid, meta)| std::cmp::Reverse((meta.get("saved").and_then(Value::as_u64).unwrap_or(0), *uid)));
    let cursor_path = dir.join("reopen-cursor.json");
    let cursor = read_regular(&cursor_path, 64).and_then(|bytes| serde_json::from_slice::<u64>(&bytes).ok());
    if let Some(position) = cursor.and_then(|uid| entries.iter().position(|entry| entry.0 == uid)) {
        entries.drain(..=position);
    }
    let mut last_attempted = None;
    let mut paused = false;
    for (uid, mut meta) in entries {
        if report.opened.len() >= MAX_REOPEN {
            break;
        }
        if report.failed_entries.len() >= MAX_FAILED_REOPEN {
            notices
                .push("Recovery paused after repeated failures. Try again to continue with remaining presentations; check the recovery folder for failed entries.".into());
            paused = true;
            break;
        }
        if s.documents().iter().any(|d| d.uid == uid) {
            continue;
        }
        if let Some(owner) = meta.get("owner").and_then(Value::as_u64)
            && owner != me
            && owner_alive(dir, owner)
        {
            continue;
        }
        last_attempted = Some(uid);
        let (doc, meta_path) = files(dir, uid);
        let title = meta.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or("Presentation").to_string();
        let loaded = read_regular(&doc, MAX_ENTRY_BYTES)
            .ok_or_else(|| EngineError::Other("Checkpoint is unreadable or exceeds the recovery size limit".into()))
            .and_then(|bytes| deckcraft_format::load_checked(&bytes).map_err(|e| EngineError::Other(format!("Invalid recovery checkpoint: {e}"))));
        let (d, media) = match loaded {
            Ok(loaded) => loaded,
            Err(e) => {
                notices.push(format!("Could not recover {title}: {e}. Check the recovery folder's permissions and try again."));
                report.failed_entries.push(RecoveryFailure { uid, title, message: e.to_string() });
                continue;
            }
        };
        let damaged = match checkpoint_damage(dir, uid, &mut meta, media) {
            Ok(damaged) => damaged,
            Err(e) => {
                notices.push(format!("Could not recover {title}: {e}. Check the recovery folder's permissions and try again."));
                report.failed_entries.push(RecoveryFailure { uid, title, message: e.to_string() });
                continue;
            }
        };
        let path = meta.get("path").and_then(Value::as_str).filter(|_| damaged.is_empty()).map(str::to_string);
        // Take the entry over (so another instance starting now leaves it alone), keeping its
        // snapshot until this one writes a newer one.
        if let Err(e) = claim_dir(dir) {
            log::warn!("{e}");
            notices.push(format!("Could not recover {title}: {e}. Check the recovery folder's permissions and try again."));
            report.failed_entries.push(RecoveryFailure { uid, title, message: e.to_string() });
            continue;
        }
        if let Some(o) = meta.as_object_mut() {
            o.insert("owner".into(), json!(me));
            // Detachment and loss diagnostics must reach disk before a later checkpoint
            // can replace the damaged package with a clean serialization of the repaired model.
            o.insert("path".into(), json!(path));
        }
        if let Err(e) = json_bytes(&meta, MAX_OWNER_META_BYTES).and_then(|bytes| {
            write_repair_record(dir, uid, &damaged.media)?;
            write_atomic(&meta_path, &bytes)
        }) {
            log::warn!("recovery: {e}");
            notices.push(format!("Could not recover {title}: {e}. Check the recovery folder's permissions and try again."));
            report.failed_entries.push(RecoveryFailure { uid, title, message: e.to_string() });
            continue;
        }
        let mut st = DocState::new(d, path, format!("{title} (Recovered)"));
        if !damaged.is_empty() {
            notices.push(format!("{title}: {}", crate::cmd::file::damage_message(&damaged)));
            st.title.push_str(" (Repaired)");
            st.recovery_damage.clone_from(&damaged.media);
        }
        st.uid = uid;
        // Unsaved: the copy on disk (if any) is older than what was recovered.
        st.saved_doc = std::sync::Arc::new((*st.doc).clone());
        st.revision += 1;
        let document = s.add_document(st);
        report.opened.push(document);
        if !damaged.is_empty() {
            report.damaged_documents.push(RecoveredDamage { document, damaged_media: damaged.media });
        }
    }
    if paused {
        if let Some(uid) = last_attempted {
            write_atomic(&cursor_path, &json_bytes(&uid, 64)?)?;
        }
    } else {
        match std::fs::remove_file(&cursor_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(EngineError::Other(format!("Could not clear recovery continuation: {error}"))),
        }
    }
    if !notices.is_empty() {
        s.ui_requests.push(crate::UiRequest::Message { text: notices.join("\n\n") });
    }
    remove_stale_locks(dir);
    Ok(report)
}

/// Delete the lock files of instances that are no longer running.
fn remove_stale_locks(dir: &Path) {
    let me = instance_id();
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(owner) =
            name.to_str().and_then(|n| n.strip_prefix("owner-")).and_then(|n| n.strip_suffix(".lock")).and_then(|n| n.parse::<u64>().ok())
        else {
            continue;
        };
        if owner != me && !owner_alive(dir, owner) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("deckcraft-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Original generated fixture: a solid PNG and text, saved by DeckCraft's public commands.
    fn checkpoint_with_picture(dir: &Path, linked_only: bool) -> (PathBuf, Vec<u8>, u64, String) {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 80, 120, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut s = Session::with_new();
        s.execute("insert.picture", &json!({"name": "generated.png", "data": crate::cmd::base64_encode(&png.into_inner())})).unwrap();
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 300, 200, 60], "text": "Original generated recovery text"})).unwrap();
        if linked_only {
            s.edit(|doc, _| {
                doc.media[0].link = Some("https://example.invalid/generated.png".into());
                doc.media[0].data = std::sync::Arc::new(Vec::new());
                Ok(())
            })
            .unwrap();
        }
        std::fs::create_dir_all(dir).unwrap();
        let original = dir.join("original.deckcraft");
        s.execute("file.saveAs", &json!({"path": original.to_string_lossy()})).unwrap();
        let original_bytes = std::fs::read(&original).unwrap();
        s.execute("slide.notes", &json!({"text": "Unsaved recovered text"})).unwrap();
        s.recovery_dir = Some(dir.to_path_buf());
        s.execute("file.recovery.save", &json!({})).unwrap();
        let st = s.doc().unwrap();
        (original, original_bytes, st.uid, format!("media/{}", st.doc.media[0].id.0))
    }

    fn remove_checkpoint_member(checkpoint: &Path, member: &str) {
        let mut input = zip::ZipArchive::new(std::io::Cursor::new(std::fs::read(checkpoint).unwrap())).unwrap();
        let mut output = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for i in 0..input.len() {
            let entry = input.by_index(i).unwrap();
            if entry.name() != member {
                output.raw_copy_file(entry).unwrap();
            }
        }
        std::fs::write(checkpoint, output.finish().unwrap().into_inner()).unwrap();
    }

    #[test]
    fn damaged_recovery_reports_loss_and_cannot_save_over_the_original() {
        let dir = temp("recovery-damaged-media");
        let (original, original_bytes, uid, member) = checkpoint_with_picture(&dir, false);
        let (checkpoint, metadata) = files(&dir, uid);
        remove_checkpoint_member(&checkpoint, &member);
        let damaged_bytes = std::fs::read(&checkpoint).unwrap();
        let mut s = Session::new();
        s.recovery_dir = Some(dir.clone());
        let reply = s.execute("file.recovery.open", &json!({})).unwrap();
        assert_eq!(reply["opened"], json!([0]));
        let st = s.doc().unwrap();
        assert!(st.path.is_none(), "a repaired checkpoint must not retain its original overwrite path");
        assert!(st.is_dirty());
        assert_eq!(st.uid, uid);
        assert!(st.title().contains("(Repaired)"));
        assert!(st.doc.media[0].data.is_empty());
        assert_eq!(reply["damagedDocuments"][0]["document"], reply["opened"][0]);
        assert!(reply["damagedDocuments"][0]["damagedMedia"].as_array().unwrap().iter().any(|v| v.as_str().unwrap().contains(&member)));
        assert!(s.ui_requests.iter().any(|r| matches!(r, crate::UiRequest::Message { text } if text.contains("repaired copy"))));
        assert_eq!(s.execute("file.save", &json!({})).unwrap()["needsPath"], true);
        assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        assert_eq!(std::fs::read(&checkpoint).unwrap(), damaged_bytes, "ordinary Save must preserve the recoverable checkpoint");
        assert!(metadata.exists());
        let repaired = dir.join("repaired.deckcraft");
        s.execute("file.saveAs", &json!({"path": repaired.to_string_lossy()})).unwrap();
        let (saved, damage) = deckcraft_format::load_checked(&std::fs::read(&repaired).unwrap()).unwrap();
        assert!(damage.is_empty());
        assert_eq!(saved.slides.len(), s.doc().unwrap().doc.slides.len());
        assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        assert!(!s.doc().unwrap().is_dirty());
        assert!(!checkpoint.exists());
        assert!(!metadata.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repaired_recovery_keeps_detachment_and_loss_after_checkpoint_replacement() {
        for fail_metadata in [false, true] {
            let dir = temp(if fail_metadata { "recovery-repair-meta-failure" } else { "recovery-repair-checkpoint" });
            let (original, original_bytes, uid, member) = checkpoint_with_picture(&dir, false);
            let (checkpoint, metadata) = files(&dir, uid);
            remove_checkpoint_member(&checkpoint, &member);
            let mut s = Session::new();
            s.recovery_dir = Some(dir.clone());
            s.execute("file.recovery.open", &json!({})).unwrap();
            let persisted: Value = serde_json::from_slice(&std::fs::read(&metadata).unwrap()).unwrap();
            assert!(persisted["path"].is_null(), "detachment must precede replacement of the damaged package");
            let persisted_loss: Vec<String> = serde_json::from_slice(&std::fs::read(repair_path(&dir, uid)).unwrap()).unwrap();
            assert!(persisted_loss.iter().any(|message| message.contains(&member)));
            if fail_metadata {
                std::fs::create_dir(metadata.with_extension("json.tmp")).unwrap();
            }
            assert_eq!(s.execute("file.recovery.save", &json!({})).is_err(), fail_metadata);
            let (_, damage) = deckcraft_format::load_checked(&std::fs::read(&checkpoint).unwrap()).unwrap();
            assert!(damage.is_empty(), "an existing detached checkpoint retains its owner and loss record if the metadata refresh fails");
            if fail_metadata {
                std::fs::remove_dir(metadata.with_extension("json.tmp")).unwrap();
            }
            let mut resumed = Session::new();
            resumed.recovery_dir = Some(dir.clone());
            let reply = resumed.execute("file.recovery.open", &json!({})).unwrap();
            assert!(resumed.doc().unwrap().path.is_none());
            assert!(reply["damagedDocuments"][0]["damagedMedia"].as_array().unwrap().iter().any(|value| value.as_str().unwrap().contains(&member)));
            assert_eq!(resumed.execute("file.save", &json!({})).unwrap()["needsPath"], true);
            assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
            let repaired = dir.join("accepted-repaired.deckcraft");
            resumed.execute("file.saveAs", &json!({"path": repaired.to_string_lossy()})).unwrap();
            assert!(resumed.doc().unwrap().recovery_damage.is_empty());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn first_checkpoint_requires_readable_owner_metadata_and_preserves_later_documents() {
        let dir = temp("recovery-first-owner-write");
        let mut source = Session::with_new();
        source.execute("slide.notes", &json!({"text": "first unsaved document"})).unwrap();
        let uid = source.doc().unwrap().uid;
        let (checkpoint, metadata) = files(&dir, uid);
        std::fs::create_dir_all(metadata.with_extension("json.tmp")).unwrap();
        source.execute("file.new", &json!({})).unwrap();
        source.execute("slide.notes", &json!({"text": "later unsaved document"})).unwrap();
        let later = source.doc().unwrap().uid;
        assert!(save(&source, &dir).is_err());
        assert!(!checkpoint.exists(), "a discoverable checkpoint must never lack its live owner");
        assert!(!metadata.exists());
        assert!(files(&dir, later).0.exists(), "one failed write must not stop unrelated checkpoints");
        std::fs::remove_dir(metadata.with_extension("json.tmp")).unwrap();
        assert_eq!(save(&source, &dir).unwrap(), 2);
        let persisted: Value = serde_json::from_slice(&std::fs::read(metadata).unwrap()).unwrap();
        assert_eq!(persisted["owner"], instance_id());
        assert!(owner_alive(&dir, instance_id()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_display_metadata_does_not_stop_later_checkpoints() {
        let dir = temp("recovery-oversized-display");
        let mut source = Session::with_new();
        source.execute("slide.notes", &json!({"text": "retain this checkpoint"})).unwrap();
        let uid = source.doc().unwrap().uid;
        save(&source, &dir).unwrap();
        let (checkpoint, metadata) = files(&dir, uid);
        let before = (std::fs::read(&checkpoint).unwrap(), std::fs::read(&metadata).unwrap());
        source.doc_mut().unwrap().title = "x".repeat(MAX_OWNER_META_BYTES as usize);
        source.execute("file.new", &json!({})).unwrap();
        source.execute("slide.notes", &json!({"text": "later recoverable work"})).unwrap();
        let later = source.doc().unwrap().uid;
        assert!(save(&source, &dir).is_err());
        assert_eq!(std::fs::read(&checkpoint).unwrap(), before.0);
        assert_eq!(std::fs::read(&metadata).unwrap(), before.1);
        let (doc, _) = deckcraft_format::load_checked(&std::fs::read(files(&dir, later).0).unwrap()).unwrap();
        assert_eq!(doc.slides[0].notes.text(), "later recoverable work");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_checkpoint_removal_preserves_owner_and_loss_report_and_reports_failure() {
        let dir = temp("recovery-discard-failure");
        let mut source = Session::with_new();
        source.recovery_dir = Some(dir.clone());
        source.execute("slide.notes", &json!({"text": "recoverable repaired work"})).unwrap();
        source.doc_mut().unwrap().recovery_damage = vec!["Missing generated picture".into()];
        save(&source, &dir).unwrap();
        let uid = source.doc().unwrap().uid;
        let (checkpoint, metadata) = files(&dir, uid);
        let bytes = std::fs::read(&checkpoint).unwrap();
        let before = (std::fs::read(&metadata).unwrap(), std::fs::read(repair_path(&dir, uid)).unwrap());
        std::fs::remove_file(&checkpoint).unwrap();
        std::fs::create_dir(&checkpoint).unwrap();
        assert!(source.execute("file.recovery.discard", &json!({"uid": uid})).is_err());
        assert_eq!(std::fs::read(&metadata).unwrap(), before.0);
        assert_eq!(std::fs::read(repair_path(&dir, uid)).unwrap(), before.1);
        source.close_document(0);
        assert!(
            source
                .ui_requests
                .iter()
                .any(|request| matches!(request, crate::UiRequest::Message { text } if text.contains("Could not remove recovery entry")))
        );
        std::fs::remove_dir(&checkpoint).unwrap();
        std::fs::write(&checkpoint, bytes).unwrap();
        let report = open(&mut Session::new(), &dir).unwrap();
        assert_eq!(report.damaged_documents[0].damaged_media, vec!["Missing generated picture"]);
        discard(&dir, uid).unwrap();
        assert!(!checkpoint.exists() && !metadata.exists() && !repair_path(&dir, uid).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bulk_discard_attempts_later_entries_after_a_metadata_removal_failure() {
        let dir = temp("recovery-bulk-discard-failure");
        std::fs::create_dir_all(&dir).unwrap();
        for uid in [1, 2] {
            std::fs::write(files(&dir, uid).0, b"checkpoint").unwrap();
        }
        std::fs::create_dir(files(&dir, 1).1).unwrap();
        std::fs::write(files(&dir, 2).1, b"{}").unwrap();
        let mut session = Session::new();
        session.recovery_dir = Some(dir.clone());
        let error = session.execute("file.recovery.discard", &json!({})).unwrap_err();
        assert!(error.to_string().contains("Could not remove recovery entry"));
        assert!(files(&dir, 1).1.is_dir());
        assert!(!files(&dir, 2).0.exists() && !files(&dir, 2).1.exists(), "an independent later entry must still be discarded");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn successful_save_reports_cleanup_warning_without_claiming_destination_failure() {
        let dir = temp("recovery-save-cleanup-warning");
        let mut session = Session::with_new();
        session.recovery_dir = Some(dir.clone());
        session.execute("slide.notes", &json!({"text": "saved despite recovery cleanup failure"})).unwrap();
        let uid = session.doc().unwrap().uid;
        std::fs::create_dir_all(files(&dir, uid).0).unwrap();
        let destination = dir.join("approved.deckcraft");
        let reply = session.execute("file.saveAs", &json!({"path": destination.to_string_lossy()})).unwrap();
        assert!(reply["cleanupWarning"].as_str().unwrap().contains("Could not remove recovery entry"));
        assert!(!session.doc().unwrap().is_dirty());
        assert_eq!(session.doc().unwrap().path.as_deref(), destination.to_str());
        let saved = deckcraft_format::load(&std::fs::read(&destination).unwrap()).unwrap();
        assert_eq!(saved.slides[0].notes.text(), "saved despite recovery cleanup failure");
        assert!(
            session
                .ui_requests
                .iter()
                .any(|request| matches!(request, crate::UiRequest::Message { text } if text.contains("Presentation saved, but")))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_replacement_never_associates_an_old_repair_with_a_new_save_destination() {
        let dir = temp("recovery-failed-replacement-destination");
        let (_, _, uid, member) = checkpoint_with_picture(&dir, false);
        let (checkpoint, metadata) = files(&dir, uid);
        remove_checkpoint_member(&checkpoint, &member);
        let mut session = Session::new();
        session.recovery_dir = Some(dir.clone());
        open(&mut session, &dir).unwrap();
        save(&session, &dir).unwrap();
        let old_checkpoint = std::fs::read(&checkpoint).unwrap();
        let old_report = std::fs::read(repair_path(&dir, uid)).unwrap();
        session.execute("slide.notes", &json!({"text": "approved snapshot B"})).unwrap();
        let approved_snapshot = session.doc().unwrap().doc.clone();
        let destination = dir.join("approved.deckcraft");
        let approved_bytes = deckcraft_format::save(&approved_snapshot).unwrap();
        std::fs::write(&destination, &approved_bytes).unwrap();
        session.execute("slide.notes", &json!({"text": "later unsaved snapshot C"})).unwrap();
        crate::cmd::file::mark_saved_snapshot(&mut session, uid, approved_snapshot, Some(destination.to_string_lossy().into_owned())).unwrap();
        let blocked = checkpoint.with_extension("deckcraft.tmp");
        std::fs::create_dir(&blocked).unwrap();
        assert!(save(&session, &dir).is_err());
        assert_eq!(std::fs::read(&checkpoint).unwrap(), old_checkpoint);
        assert_eq!(std::fs::read(repair_path(&dir, uid)).unwrap(), old_report);
        let persisted: Value = serde_json::from_slice(&std::fs::read(metadata).unwrap()).unwrap();
        assert!(persisted["path"].is_null());
        assert_eq!(persisted["owner"], instance_id());
        let mut resumed = Session::new();
        resumed.recovery_dir = Some(dir.clone());
        let report = open(&mut resumed, &dir).unwrap();
        assert!(!report.damaged_documents.is_empty());
        assert!(resumed.doc().unwrap().path.is_none());
        assert_eq!(resumed.execute("file.save", &json!({})).unwrap()["needsPath"], true);
        assert_eq!(std::fs::read(&destination).unwrap(), approved_bytes);
        std::fs::remove_dir(blocked).unwrap();
        save(&session, &dir).unwrap();
        let mut latest = Session::new();
        open(&mut latest, &dir).unwrap();
        assert_eq!(latest.doc().unwrap().path.as_deref(), destination.to_str());
        assert_eq!(latest.doc().unwrap().doc.slides[0].notes.text(), "later unsaved snapshot C");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recovery_skips_entries_when_lock_or_owner_metadata_cannot_be_written() {
        let dir = temp("recovery-claim-failure");
        std::fs::create_dir_all(&dir).unwrap();
        let source = Session::with_new();
        let uid = source.doc().unwrap().uid;
        let (checkpoint, metadata) = files(&dir, uid);
        let bytes = deckcraft_format::save(&source.doc().unwrap().doc).unwrap();
        std::fs::write(&checkpoint, &bytes).unwrap();
        let before = json!({"path": "original.deckcraft", "owner": 0}).to_string();
        std::fs::write(&metadata, &before).unwrap();
        let lock = lock_path(&dir, instance_id());
        std::fs::create_dir(&lock).unwrap();
        let mut recovered = Session::new();
        let failed = open(&mut recovered, &dir).unwrap();
        assert!(failed.opened.is_empty());
        assert_eq!(failed.failed_entries.len(), 1);
        assert_eq!(failed.failed_entries[0].uid, uid);
        assert!(
            recovered.ui_requests.iter().any(|request| matches!(request, crate::UiRequest::Message { text } if text.contains("Could not recover")))
        );
        assert!(recovered.documents().is_empty());
        assert!(save(&source, &dir).is_err());
        assert_eq!(std::fs::read(&checkpoint).unwrap(), bytes);
        assert_eq!(std::fs::read_to_string(&metadata).unwrap(), before);
        std::fs::remove_dir(lock).unwrap();
        let temporary = metadata.with_extension("json.tmp");
        std::fs::create_dir(&temporary).unwrap();
        let failed = open(&mut recovered, &dir).unwrap();
        assert!(failed.opened.is_empty());
        assert_eq!(failed.failed_entries.len(), 1);
        assert_eq!(failed.failed_entries[0].uid, uid);
        assert!(recovered.documents().is_empty());
        assert_eq!(std::fs::read(&checkpoint).unwrap(), bytes);
        assert_eq!(std::fs::read_to_string(&metadata).unwrap(), before);
        std::fs::remove_dir(temporary).unwrap();
        assert_eq!(open(&mut recovered, &dir).unwrap().opened, vec![0]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inherited_lock_handles_do_not_block_the_next_recovery() {
        let dir = temp("recovery-inherited-takeover-lock");
        let mut source = Session::with_new();
        source.execute("slide.notes", &json!({"text": "work retained across takeover handles"})).unwrap();
        save(&source, &dir).unwrap();
        let uid = source.doc().unwrap().uid;
        let guard = takeover_lock(&dir).unwrap().unwrap();
        let inherited = guard.0.try_clone().unwrap();
        drop(guard);
        let mut recovered = Session::new();
        let report = open(&mut recovered, &dir).unwrap();
        assert_eq!(recovered.documents()[report.opened[0]].uid, uid);
        assert_eq!(recovered.doc().unwrap().doc.slides[0].notes.text(), "work retained across takeover handles");
        drop(inherited);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn recovery_rejects_a_fifo_takeover_lock_without_waiting() {
        let dir = temp("recovery-fifo-takeover-lock");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(dir.join("takeover.lock")).status().unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel();
        let recovery = dir.clone();
        std::thread::spawn(move || {
            let _ = tx.send(open(&mut Session::new(), &recovery).is_err());
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(2)).expect("recovery blocked on a nonregular lock file"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recovery_reclaims_a_recreated_directory_and_serializes_takeover() {
        let dir = temp("recovery-recreated-directory");
        let mut source = Session::with_new();
        source.execute("slide.notes", &json!({"text": "recovery ownership"})).unwrap();
        save(&source, &dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        save(&source, &dir).unwrap();
        assert!(owner_alive(&dir, instance_id()), "the recreated folder must contain the live instance lock");
        let lock = File::create(dir.join("takeover.lock")).unwrap();
        lock.try_lock().unwrap();
        let before = list(&dir);
        assert!(open(&mut Session::new(), &dir).is_err(), "another takeover must not inspect or claim entries concurrently");
        assert_eq!(list(&dir), before);
        lock.unlock().unwrap();
        assert_eq!(open(&mut Session::new(), &dir).unwrap().opened.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recovery_retains_large_loss_reports_and_refuses_unreadable_metadata_before_writing() {
        let dir = temp("recovery-large-diagnostics");
        let mut source = Session::with_new();
        source.execute("slide.notes", &json!({"text": "old checkpoint"})).unwrap();
        source.doc_mut().unwrap().recovery_damage = (0..2000).map(|i| format!("Missing chart member media/charts/{i}.xml")).collect();
        save(&source, &dir).unwrap();
        let uid = source.doc().unwrap().uid;
        let (checkpoint, metadata) = files(&dir, uid);
        assert!(std::fs::metadata(&metadata).unwrap().len() <= MAX_OWNER_META_BYTES);
        assert!(std::fs::metadata(repair_path(&dir, uid)).unwrap().len() > MAX_OWNER_META_BYTES);
        let mut recovered = Session::new();
        let report = open(&mut recovered, &dir).unwrap();
        assert_eq!(report.damaged_documents[0].damaged_media.len(), 2000);
        assert!(recovered.doc().unwrap().path.is_none());
        let before = (std::fs::read(&checkpoint).unwrap(), std::fs::read(&metadata).unwrap(), std::fs::read(repair_path(&dir, uid)).unwrap());
        source.doc_mut().unwrap().recovery_damage = vec!["x".repeat(MAX_META_BYTES as usize)];
        source.execute("slide.notes", &json!({"text": "must not replace checkpoint"})).unwrap();
        assert!(save(&source, &dir).is_err());
        assert_eq!(std::fs::read(&checkpoint).unwrap(), before.0);
        assert_eq!(std::fs::read(&metadata).unwrap(), before.1);
        assert_eq!(std::fs::read(repair_path(&dir, uid)).unwrap(), before.2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_newer_entries_do_not_starve_an_older_healthy_checkpoint() {
        let dir = temp("recovery-failed-entry-quota");
        std::fs::create_dir_all(&dir).unwrap();
        let source = Session::with_new();
        let bytes = deckcraft_format::save(&source.doc().unwrap().doc).unwrap();
        for uid in 1..=MAX_REOPEN as u64 + 1 {
            let (checkpoint, metadata) = files(&dir, uid);
            std::fs::write(checkpoint, &bytes).unwrap();
            std::fs::write(&metadata, json!({"saved": uid, "title": format!("Checkpoint {uid}")}).to_string()).unwrap();
            if uid != 1 {
                std::fs::create_dir(metadata.with_extension("json.tmp")).unwrap();
            }
        }
        for _ in 0..2 {
            let mut session = Session::new();
            let report = open(&mut session, &dir).unwrap();
            assert_eq!(report.failed_entries.len(), MAX_REOPEN);
            assert_eq!(report.opened.len(), 1);
            assert_eq!(session.documents()[report.opened[0]].uid, 1, "an older healthy entry opens on each retry or restart");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repair_records_survive_legacy_metadata_rewrites_and_migrate_large_sidecars() {
        let dir = temp("recovery-legacy-sidecar");
        std::fs::create_dir_all(&dir).unwrap();
        let source = Session::with_new();
        let uid = source.doc().unwrap().uid;
        let (checkpoint, metadata) = files(&dir, uid);
        let bytes = deckcraft_format::save(&source.doc().unwrap().doc).unwrap();
        std::fs::write(&checkpoint, &bytes).unwrap();
        let losses: Vec<_> = (0..2000).map(|i| format!("Missing chart member media/charts/{i}.xml")).collect();
        // The earlier branch format carried all loss details in the owner metadata.
        std::fs::write(&metadata, json!({"path": "unsafe-original.deckcraft", "damagedMedia": losses}).to_string()).unwrap();
        assert!(std::fs::metadata(&metadata).unwrap().len() > MAX_OWNER_META_BYTES);
        let mut recovered = Session::new();
        let report = open(&mut recovered, &dir).unwrap();
        assert_eq!(report.damaged_documents[0].damaged_media.len(), losses.len());
        let legacy_bytes = read_regular(&metadata, MAX_OWNER_META_BYTES).expect("an older reader must still see ownership");
        let legacy_meta: Value = serde_json::from_slice(&legacy_bytes).unwrap();
        assert_eq!(legacy_meta["owner"], instance_id());
        assert!(legacy_meta["path"].is_null());
        assert!(owner_alive(&dir, legacy_meta["owner"].as_u64().unwrap()));
        // An older version's unattended save rewrites only its known owner fields and package.
        std::fs::write(&checkpoint, deckcraft_format::save(&recovered.doc().unwrap().doc).unwrap()).unwrap();
        std::fs::write(&metadata, json!({"path": null, "title": "Legacy rewrite", "owner": 0}).to_string()).unwrap();
        let mut resumed = Session::new();
        let report = open(&mut resumed, &dir).unwrap();
        assert_eq!(report.damaged_documents[0].damaged_media.len(), losses.len());
        assert!(resumed.doc().unwrap().path.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_save_as_acknowledges_repairs_without_losing_later_edits_or_destination() {
        let dir = temp("recovery-deferred-repaired-save");
        let (_, _, uid, member) = checkpoint_with_picture(&dir, false);
        let (checkpoint, _) = files(&dir, uid);
        remove_checkpoint_member(&checkpoint, &member);
        let mut session = Session::new();
        session.recovery_dir = Some(dir.clone());
        session.execute("file.recovery.open", &json!({})).unwrap();
        let snapshot = session.doc().unwrap().doc.clone();
        let repaired = dir.join("approved-copy.deckcraft");
        std::fs::write(&repaired, deckcraft_format::save(&snapshot).unwrap()).unwrap();
        session.execute("slide.notes", &json!({"text": "later unsaved edit"})).unwrap();
        crate::cmd::file::mark_saved_snapshot(&mut session, uid, snapshot, Some(repaired.to_string_lossy().into_owned())).unwrap();
        assert!(session.doc().unwrap().is_dirty());
        assert!(session.doc().unwrap().recovery_damage.is_empty());
        save(&session, &dir).unwrap();
        let mut resumed = Session::new();
        let report = open(&mut resumed, &dir).unwrap();
        assert!(report.damaged_documents.is_empty());
        assert_eq!(resumed.doc().unwrap().path.as_deref(), repaired.to_str());
        assert_eq!(resumed.doc().unwrap().doc.slides[0].notes.text(), "later unsaved edit");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reverting_a_repaired_recovery_keeps_its_checkpoint_until_explicit_save() {
        let dir = temp("recovery-repaired-revert");
        let (_, _, uid, member) = checkpoint_with_picture(&dir, false);
        let (checkpoint, _) = files(&dir, uid);
        remove_checkpoint_member(&checkpoint, &member);
        let mut recovered = Session::new();
        recovered.recovery_dir = Some(dir.clone());
        recovered.execute("file.recovery.open", &json!({})).unwrap();
        recovered.execute("file.revert", &json!({})).unwrap();
        assert!(recovered.doc().unwrap().is_dirty(), "a repaired copy has no acknowledged saved baseline");
        recovered.execute("file.recovery.save", &json!({})).unwrap();
        assert!(checkpoint.exists());
        let repaired = dir.join("accepted-repaired.deckcraft");
        recovered.execute("file.saveAs", &json!({"path": repaired.to_string_lossy()})).unwrap();
        assert!(!recovered.doc().unwrap().is_dirty());
        assert!(!checkpoint.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recovery_queues_one_notice_containing_each_repaired_document() {
        let dir = temp("recovery-batch-damage");
        let (_, _, uid, member) = checkpoint_with_picture(&dir, false);
        let (checkpoint, metadata) = files(&dir, uid);
        remove_checkpoint_member(&checkpoint, &member);
        let other_uid = uid + 1;
        let (other_checkpoint, other_metadata) = files(&dir, other_uid);
        std::fs::copy(&checkpoint, other_checkpoint).unwrap();
        let mut first: Value = serde_json::from_slice(&std::fs::read(&metadata).unwrap()).unwrap();
        first["title"] = json!("First repaired presentation");
        std::fs::write(&metadata, first.to_string()).unwrap();
        first["title"] = json!("Second repaired presentation");
        std::fs::write(other_metadata, first.to_string()).unwrap();
        let mut s = Session::new();
        let report = open(&mut s, &dir).unwrap();
        assert_eq!(report.damaged_documents.len(), 2);
        let notices: Vec<_> = s
            .ui_requests
            .iter()
            .filter_map(|request| match request {
                crate::UiRequest::Message { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("First repaired presentation"));
        assert!(notices[0].contains("Second repaired presentation"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn intact_and_linked_only_recovery_keep_their_original_save_destination() {
        for linked_only in [false, true] {
            let dir = temp(if linked_only { "recovery-linked-only" } else { "recovery-intact-media" });
            let (original, original_bytes, uid, _) = checkpoint_with_picture(&dir, linked_only);
            let mut s = Session::new();
            s.recovery_dir = Some(dir.clone());
            let reply = s.execute("file.recovery.open", &json!({})).unwrap();
            assert_eq!(reply["opened"], json!([0]));
            assert_eq!(reply["damagedDocuments"], json!([]));
            assert_eq!(s.doc().unwrap().path.as_deref(), original.to_str());
            assert!(s.doc().unwrap().is_dirty());
            assert!(!s.doc().unwrap().title().contains("(Repaired)"));
            assert!(!s.ui_requests.iter().any(|r| matches!(r, crate::UiRequest::Message { .. })));
            assert_eq!(s.doc().unwrap().doc.media[0].data.is_empty(), linked_only);
            s.execute("file.save", &json!({})).unwrap();
            let saved_bytes = std::fs::read(&original).unwrap();
            assert_ne!(saved_bytes, original_bytes, "healthy recovery should save its unsaved text to the original");
            let (_, damage) = deckcraft_format::load_checked(&saved_bytes).unwrap();
            assert!(damage.is_empty());
            assert!(!s.doc().unwrap().is_dirty());
            assert!(!files(&dir, uid).0.exists());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn instance_identity_is_stable_nonzero_and_json_safe() {
        let id = instance_id();
        assert_eq!(instance_id(), id);
        assert!(id != 0 && id <= UID_MASK);
        assert_eq!(id & 0xFF_FFFF, 0);
        let encoded = serde_json::to_value(id).unwrap();
        assert_eq!(encoded.as_f64().unwrap() as u64, id);
    }

    #[test]
    fn recovers_unsaved_presentations() {
        let dir = temp("recovery");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        // Only the edited presentation is written.
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        assert_eq!(save(&s, &dir).unwrap(), 1);
        assert_eq!(list(&dir).len(), 1);
        // "Crash": a new session reopens it, unsaved, with its slides.
        let mut s2 = Session::new();
        assert_eq!(open(&mut s2, &dir).unwrap().opened.len(), 1);
        let st = s2.doc().unwrap();
        assert!(st.is_dirty());
        assert_eq!(st.doc.slides.len(), 2);
        assert!(st.title().ends_with("(Recovered)"));
        assert_eq!(list(&dir).len(), 1, "the snapshot stays until it is replaced or saved");
        // A second "crash" before any checkpoint: the presentation is recovered again.
        let mut s3 = Session::new();
        assert_eq!(open(&mut s3, &dir).unwrap().opened.len(), 1);
        assert_eq!(s3.doc().unwrap().doc.slides.len(), 2);
        // Opening again in the same session doesn't duplicate it.
        assert!(open(&mut s3, &dir).unwrap().opened.is_empty());
        // Saving the recovered presentation drops the entry.
        s3.recovery_dir = Some(dir.clone());
        let path = dir.join("saved.deckcraft");
        s3.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
        assert!(list(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uids_are_unique_beyond_this_process() {
        let a = DocState::new(Default::default(), None, "a".into());
        let b = DocState::new(Default::default(), None, "b".into());
        assert_ne!(a.uid, b.uid);
        // Not the small per-process numbers every instance used to start from.
        assert!(a.uid >= 1 << 24 && a.uid <= UID_MASK);
    }

    #[test]
    fn another_running_instance_keeps_its_entries() {
        let dir = temp("recovery-shared");
        std::fs::create_dir_all(&dir).unwrap();
        // Another instance (its own owner id and uid, its lock held) has an unsaved presentation.
        let other = instance_id() ^ (1 << 40);
        let lock = File::create(lock_path(&dir, other)).unwrap();
        lock.try_lock().unwrap();
        let mut o = Session::new();
        o.execute("file.new", &json!({})).unwrap();
        o.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let bytes = deckcraft_format::save(&o.doc().unwrap().doc).unwrap();
        let uid = other + 5;
        let (d, m) = files(&dir, uid);
        std::fs::write(&d, bytes).unwrap();
        std::fs::write(&m, json!({"title": "Theirs", "owner": other}).to_string()).unwrap();
        // This instance saving its clean and dirty presentations leaves that entry alone...
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        assert_eq!(save(&s, &dir).unwrap(), 1);
        assert!(list(&dir).iter().any(|e| e.0 == uid));
        // ...and a recovery open here skips it while its owner runs.
        let mut s2 = Session::new();
        let opened = open(&mut s2, &dir).unwrap();
        assert!(s2.documents().iter().all(|d| d.uid != uid), "{opened:?}");
        assert!(lock_path(&dir, other).exists(), "a live owner's lock stays");
        // Once the owner is gone, its entry is recovered and its lock file cleaned up. Unlock
        // rather than only drop: a child spawned meanwhile by a parallel test (mkfifo) shares the
        // open file and would keep the lock held until it execs.
        lock.unlock().unwrap();
        drop(lock);
        let mut s3 = Session::new();
        open(&mut s3, &dir).unwrap();
        assert!(s3.documents().iter().any(|d| d.uid == uid && d.title().starts_with("Theirs")));
        assert!(!lock_path(&dir, other).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_entries_are_skipped() {
        let dir = temp("recovery-corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("7.deckcraft"), b"not a presentation").unwrap();
        std::fs::write(dir.join("7.json"), b"[1, 2]").unwrap();
        let mut s = Session::new();
        let report = open(&mut s, &dir).unwrap();
        assert!(report.opened.is_empty());
        assert_eq!(report.failed_entries[0].uid, 7);
        assert!(report.failed_entries[0].message.contains("Invalid recovery checkpoint"));
        assert!(s.ui_requests.iter().any(|request| matches!(request, crate::UiRequest::Message { text } if text.contains("Could not recover"))));
        assert_eq!(std::fs::read(dir.join("7.deckcraft")).unwrap(), b"not a presentation");
        assert_eq!(std::fs::read(dir.join("7.json")).unwrap(), b"[1, 2]");
        s.recovery_dir = Some(dir.clone());
        let v = s.execute("file.recovery.list", &json!({})).unwrap();
        assert_eq!(v.as_array().map(Vec::len), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_checkpoints_are_reported_without_reading_or_removing_them() {
        let dir = temp("recovery-unreadable-checkpoint");
        std::fs::create_dir_all(&dir).unwrap();
        let checkpoint = files(&dir, 7).0;
        File::create(&checkpoint).unwrap().set_len(MAX_ENTRY_BYTES + 1).unwrap();
        let mut session = Session::new();
        let report = open(&mut session, &dir).unwrap();
        assert!(report.opened.is_empty());
        assert_eq!(report.failed_entries[0].uid, 7);
        assert!(report.failed_entries[0].message.contains("unreadable"));
        assert!(
            session.ui_requests.iter().any(|request| matches!(request, crate::UiRequest::Message { text } if text.contains("Could not recover")))
        );
        assert_eq!(std::fs::metadata(checkpoint).unwrap().len(), MAX_ENTRY_BYTES + 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repeated_invalid_checkpoints_bound_recovery_work_and_report_remaining_entries() {
        let dir = temp("recovery-bounded-failures");
        std::fs::create_dir_all(&dir).unwrap();
        for uid in 1..=MAX_FAILED_REOPEN as u64 + 1 {
            std::fs::write(files(&dir, uid).0, b"not a presentation").unwrap();
        }
        let mut session = Session::new();
        let report = open(&mut session, &dir).unwrap();
        assert!(report.opened.is_empty());
        assert!(report.failed_entries.len() < list(&dir).len(), "recovery must stop parsing repeated failures");
        assert!(session.ui_requests.iter().any(|request| matches!(request, crate::UiRequest::Message { text } if text.contains("Recovery paused"))));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recovery_continues_past_persistent_failures_after_a_restart() {
        let dir = temp("recovery-failure-continuation");
        std::fs::create_dir_all(&dir).unwrap();
        let source = Session::with_new();
        let bytes = deckcraft_format::save(&source.doc().unwrap().doc).unwrap();
        std::fs::write(files(&dir, 1).0, bytes).unwrap();
        for uid in 2..=MAX_FAILED_REOPEN as u64 + 1 {
            std::fs::write(files(&dir, uid).0, b"not a presentation").unwrap();
        }
        let first = open(&mut Session::new(), &dir).unwrap();
        assert!(first.opened.is_empty());
        assert_eq!(first.failed_entries.len(), MAX_FAILED_REOPEN);
        let mut restarted = Session::new();
        let continued = open(&mut restarted, &dir).unwrap();
        assert_eq!(restarted.documents()[continued.opened[0]].uid, 1, "a fresh session resumes beyond the persistent failures");
        for uid in 2..=MAX_FAILED_REOPEN as u64 + 1 {
            assert_eq!(std::fs::read(files(&dir, uid).0).unwrap(), b"not a presentation");
        }
        assert!(!dir.join("reopen-cursor.json").exists(), "a completed scan resets continuation");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// On Unix the recovery folder is owner-only like its entries, and a folder that already
    /// exists keeps its mode.
    #[cfg(unix)]
    #[test]
    fn the_recovery_folder_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let base = temp("recovery-modes");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let new = base.join("recovery");
        save(&s, &new).unwrap();
        assert_eq!(mode(&new) & 0o077, 0, "the new recovery folder has group or other bits");
        let picked = base.join("picked");
        std::fs::create_dir_all(&picked).unwrap();
        std::fs::set_permissions(&picked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let before = mode(&picked);
        save(&s, &picked).unwrap();
        assert_eq!(mode(&picked), before, "an existing folder keeps its mode");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A FIFO where an entry or its metadata belongs is skipped rather than read (that blocked
    /// start-up forever), and a folder full of entries reopens only [`MAX_REOPEN`] per start.
    #[cfg(unix)]
    #[test]
    fn hostile_recovery_folders_dont_stall_start_up() {
        let dir = temp("recovery-hostile");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        save(&s, &dir).unwrap();
        let (good, _) = files(&dir, s.doc().unwrap().uid);
        for i in 1..=(MAX_REOPEN as u64 + 3) {
            std::fs::copy(&good, dir.join(format!("{}.deckcraft", 100_000 + i))).unwrap();
        }
        for name in ["5.deckcraft", "6.json"] {
            let _ = std::process::Command::new("mkfifo").arg(dir.join(name)).status();
        }
        std::fs::write(dir.join("6.deckcraft"), std::fs::read(&good).unwrap()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let d = dir.clone();
        std::thread::spawn(move || {
            let mut s2 = Session::new();
            let _ = tx.send(open(&mut s2, &d).map(|v| v.opened.len()).unwrap_or(0));
        });
        let n = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("recovery hung");
        assert_eq!(n, MAX_REOPEN);
        // Every entry stays on disk (main keeps snapshots until a newer save); the 32 opened plus
        // the rest that wait for the next start.
        assert_eq!(list(&dir).len(), MAX_REOPEN + 5, "the rest wait for the next start");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
