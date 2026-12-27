//! Reading and writing the files a command names by path.
//!
//! Public byte reads and writes go through [`read_file`] and [`write_file`]; saved-file comparisons
//! use [`file_matches_baseline`] under write authority without exposing bytes. Automation roots
//! ([`crate::file_access`]) are checked here. A command module calling `std::fs` itself would bypass
//! them; a test in `file_access` keeps that from happening.

/// The destination behind an existing file path, recorded while the file is still open.
pub fn resolved_path(path: &str) -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().into_owned())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        None
    }
}

/// Match the original path spelling or an OS-canonical destination against the saved source.
/// A recorded canonical identity also protects the target after its opening symlink disappears.
/// This is not hard-link identity or transport-specific virtual alias resolution.
pub fn same_file_path(open_path: &str, opened_resolved: Option<&str>, save_path: &str) -> bool {
    if open_path == save_path {
        return true;
    }
    opened_resolved.zip(resolved_path(save_path)).is_some_and(|(opened, target)| opened == target)
}

/// Stable, non-cryptographic FNV-1a-64 over the exact file bytes, also persisted in recovery.
/// This detects ordinary external edits; it is not an adversarial integrity guarantee.
pub fn fingerprint(bytes: &[u8]) -> u64 {
    fingerprint_chunk(FINGERPRINT_OFFSET, bytes)
}

pub(crate) const FINGERPRINT_ALGORITHM: &str = "fnv1a64-v1";
const FINGERPRINT_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fingerprint_chunk(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Compare a saved baseline using write authority, without returning the destination's bytes.
/// Public reads still require the independent automation read root.
#[cfg(not(target_arch = "wasm32"))]
pub fn file_matches_baseline(path: &str, expected: u64) -> Result<bool, String> {
    // Hash chunks with the same specified algorithm as in-memory and recovered baselines.
    use std::io::Read;

    crate::file_access::check_write(path)?;
    let err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("{path}: the file was moved or deleted since it was opened or saved; use Save As to choose a different name or location")
        }
        _ => format!("{path}: {e}"),
    };
    let mut file = std::fs::File::open(path).map_err(err)?;
    let metadata = file.metadata().map_err(err)?;
    if !metadata.is_file() {
        return Err(format!("{path}: not a regular file"));
    }
    let len = metadata.len();
    check_read_size(path, len)?;
    let mut hash = FINGERPRINT_OFFSET;
    let mut buffer = [0; 8192];
    let mut read = 0;
    loop {
        let count = file.read(&mut buffer).map_err(err)?;
        if count == 0 {
            break;
        }
        read += count as u64;
        check_read_size(path, read)?;
        hash = fingerprint_chunk(hash, &buffer[..count]);
    }
    Ok(read == len && hash == expected)
}

#[cfg(target_arch = "wasm32")]
pub fn file_matches_baseline(path: &str, _expected: u64) -> Result<bool, String> {
    Err(format!("{path}: files are accessed through the browser on the web"))
}

/// The bytes of the file at `path`, inside the automation read root when there is one.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_file(path: &str) -> Result<Vec<u8>, String> {
    read_file_with(
        path,
        |path| std::fs::metadata(path).map(|metadata| (metadata.is_file(), metadata.len())).map_err(|error| error.to_string()),
        |path| std::fs::read(path).map_err(|error| error.to_string()),
    )
}

#[cfg(target_arch = "wasm32")]
pub fn read_file(path: &str) -> Result<Vec<u8>, String> {
    Err(format!("{path}: files are opened through the browser on the web"))
}

/// Write `bytes` to the file at `path`, inside the automation write root when there is one.
///
/// The bytes go to a temporary sibling first and are renamed over `path`, so a failed save never
/// truncates the old file. The sibling is in the same folder, so it is inside the root whenever
/// `path` is.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_file(path: &str, bytes: &[u8]) -> Result<(), String> {
    write_file_if_unchanged(path, bytes, None)
}

/// Recheck the expected bytes immediately before replacing a file. This closes the time spent
/// writing the temporary file, though an external writer can still race the final rename: std
/// has no portable conditional rename and this crate forbids unsafe platform calls.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_file_if_unchanged(path: &str, bytes: &[u8], expected: Option<u64>) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    crate::file_access::check_write(path)?;
    let err = |e: std::io::Error| format!("{path}: {e}");

    let target_path = match std::fs::canonicalize(path) {
        Ok(canonical) => canonical,
        Err(_) => std::path::PathBuf::from(path),
    };
    let existing_perms = std::fs::metadata(&target_path).ok().map(|m| m.permissions());

    let mut attempts = 0;
    let (tmp, mut file) = loop {
        // A short fixed-size name: appending to the target's name could exceed the file name limit.
        let tmp_name = format!(".deckcraft.{}.{}.saving", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
        let tmp = target_path.with_file_name(tmp_name);
        // The sibling must pass the same check: when `path` is the write root itself it lands outside.
        crate::file_access::check_write(&tmp.to_string_lossy())?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempts < 16 => attempts += 1,
            Err(e) => return Err(err(e)),
        }
    };
    if let Some(perms) = existing_perms {
        let _ = file.set_permissions(perms);
    }
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Some(expected) = expected
        && written.is_ok()
    {
        match file_matches_baseline(path, expected) {
            Ok(true) => {}
            Ok(false) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("{path}: file changed on disk since it was opened or saved; save under a different name to keep both versions"));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
    let result = written.and_then(|()| std::fs::rename(&tmp, &target_path));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err(e));
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub fn write_file(path: &str, _bytes: &[u8]) -> Result<(), String> {
    Err(format!("{path}: saving to a path is not available in the browser"))
}

#[cfg(target_arch = "wasm32")]
pub fn write_file_if_unchanged(path: &str, _bytes: &[u8], _expected: Option<u64>) -> Result<(), String> {
    Err(format!("{path}: saving to a path is not available in the browser"))
}

/// The size in bytes of the file at `path`; `None` when it can't be read (or is outside the
/// automation read root, so File › Info doesn't reveal files the agent may not read).
#[cfg(not(target_arch = "wasm32"))]
pub fn file_len(path: &str) -> Option<u64> {
    crate::file_access::check_read(path).ok()?;
    std::fs::metadata(path).ok().map(|m| m.len())
}

#[cfg(target_arch = "wasm32")]
pub fn file_len(_path: &str) -> Option<u64> {
    None
}

/// Checks read access and regular-file metadata before reading through the callbacks.
/// Rejects metadata or returned bytes over 2 GiB, retaining the path in errors.
pub fn read_file_with<M, R>(path: &str, metadata: M, read: R) -> Result<Vec<u8>, String>
where
    M: FnOnce(&str) -> Result<(bool, u64), String>,
    R: FnOnce(&str) -> Result<Vec<u8>, String>,
{
    crate::file_access::check_read(path)?;
    let (regular, len) = metadata(path).map_err(|error| format!("{path}: {error}"))?;
    if !regular {
        return Err(format!("{path}: not a regular file"));
    }
    check_read_size(path, len)?;
    let bytes = read(path).map_err(|error| format!("{path}: {error}"))?;
    check_read_size(path, bytes.len() as u64)?;
    Ok(bytes)
}

fn check_read_size(path: &str, len: u64) -> Result<(), String> {
    const MAX_FILE_SIZE: u64 = 2 << 30;
    if len > MAX_FILE_SIZE { Err(format!("{path}: file size {len} exceeds 2 GiB limit")) } else { Ok(()) }
}

/// `path` as compared for "the same file": resolved on disk where it exists (so `a/../deck.pptx`
/// and a different case on Windows match), else as given, as the UI compares them (#2191).
pub fn same_file_key(path: &str) -> std::path::PathBuf {
    #[cfg(not(target_arch = "wasm32"))]
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    std::path::PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_file_rejects_directory() {
        let dir = std::env::temp_dir();
        let res = read_file(dir.to_str().unwrap());
        assert!(res.is_err());
    }

    #[test]
    fn write_file_preserves_permissions_and_writes_content() {
        let tmp_dir = std::env::temp_dir().join("deckcraft_io_test");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let test_file = tmp_dir.join("test_write.txt");
        let path_str = test_file.to_str().unwrap();

        assert!(write_file(path_str, b"hello world").is_ok());
        let read = read_file(path_str).unwrap();
        assert_eq!(read, b"hello world");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o640);
            std::fs::set_permissions(&test_file, perms).unwrap();

            assert!(write_file(path_str, b"updated world").is_ok());
            let new_meta = std::fs::metadata(&test_file).unwrap();
            assert_eq!(new_meta.permissions().mode() & 0o777, 0o640);
        }

        let _ = std::fs::remove_file(&test_file);
        let _ = std::fs::remove_dir(&tmp_dir);
    }

    #[test]
    fn write_file_overwrites_file_with_name_near_the_length_limit() {
        let dir = std::env::temp_dir().join("deckcraft_io_long_name_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(format!("{}.pptx", "a".repeat(250)));
        std::fs::write(&file, b"old").unwrap();
        let path_str = file.to_str().unwrap();

        write_file(path_str, b"new").unwrap();
        assert_eq!(read_file(path_str).unwrap(), b"new");

        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn write_file_to_the_write_root_itself_creates_no_sibling_outside_it() {
        let base = std::env::temp_dir().join(format!("deckcraft_io_root_test_{}", std::process::id()));
        let root = base.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[], std::slice::from_ref(&root)).unwrap().unwrap();
        let res = crate::file_access::confine(Some(&roots), || write_file(root.to_str().unwrap(), b"x"));
        assert!(res.unwrap_err().contains("outside the write root"));
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1, "only the root is there");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Streaming comparisons must agree with opened-byte baselines across buffer boundaries.
    #[test]
    fn baseline_comparison_handles_empty_files_and_buffer_boundaries() {
        let dir = std::env::temp_dir().join(format!("deckcraft-baseline-chunks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for len in [0, 8192, 8193] {
            let path = dir.join(format!("{len}.deckcraft"));
            let path = path.to_str().unwrap();
            let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            std::fs::write(path, &bytes).unwrap();
            assert!(file_matches_baseline(path, fingerprint(&bytes)).unwrap());
            let mut changed = bytes;
            changed.push(1);
            assert!(!file_matches_baseline(path, fingerprint(&changed)).unwrap());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Persisted baselines must not change with compiler, architecture, or chunk boundaries.
    #[test]
    fn fingerprint_uses_the_persisted_fnv1a64_format() {
        for (bytes, expected) in [(b"".as_slice(), 0xcbf2_9ce4_8422_2325), (b"a", 0xaf63_dc4c_8601_ec8c), (b"foobar", 0x8594_4171_f739_67e8)] {
            assert_eq!(fingerprint(bytes), expected);
            let split = bytes.len() / 2;
            assert_eq!(fingerprint_chunk(fingerprint(&bytes[..split]), &bytes[split..]), expected);
        }
    }

    #[test]
    fn missing_baseline_destination_explains_how_to_save_elsewhere() {
        let dir = std::env::temp_dir().join(format!("deckcraft-baseline-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moved.deckcraft");
        let error = file_matches_baseline(path.to_str().unwrap(), fingerprint(b"old")).unwrap_err();
        assert!(error.contains("moved or deleted") && error.contains("different name or location"), "{error}");
        assert!(write_file_if_unchanged(path.to_str().unwrap(), b"new", Some(fingerprint(b"old"))).is_err());
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "failed replacement cleans up its sibling");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
