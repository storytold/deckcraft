//! Reading and writing the files a command names by path.
//!
//! Every such read and write goes through [`read_file`] and [`write_file`], so the automation
//! roots ([`crate::file_access`]) are checked in one place. A command module that called
//! `std::fs` itself would bypass them; a test in `file_access` keeps that from happening.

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
    write_file_impl(std::path::Path::new(path), bytes, false)
}

/// Create a new file without replacing an existing directory entry, including late arrivals.
/// Volumes without hard links use an exclusive copy; readers may observe that copy in progress.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_file_new(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    write_file_impl(path, bytes, true)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_file_impl(path: &std::path::Path, bytes: &[u8], create_new: bool) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    crate::file_access::check_write_path(path)?;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());

    // A no-replace save must also refuse symlinks, not resolve and write their targets.
    let target_path = if create_new { path.to_path_buf() } else { std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()) };
    let existing_perms = std::fs::metadata(&target_path).ok().map(|m| m.permissions());

    let mut attempts = 0;
    let (tmp, mut file) = loop {
        // A short fixed-size name: appending to the target's name could exceed the file name limit.
        let tmp_name = format!(".deckcraft.{}.{}.saving", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
        let tmp = target_path.with_file_name(tmp_name);
        // The sibling must pass the same check: when `path` is the write root itself it lands outside.
        crate::file_access::check_write_path(&tmp)?;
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
    let result = written.and_then(|()| {
        if create_new {
            match std::fs::hard_link(&tmp, &target_path) {
                Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => copy_new(&tmp, &target_path)?,
                linked => linked?,
            }
            let _ = std::fs::remove_file(&tmp);
        } else {
            std::fs::rename(&tmp, &target_path)?;
        }
        // The bytes are synced before commit; make the directory entry durable too.
        // The commit already succeeded, so unsupported directory sync is best effort.
        #[cfg(unix)]
        if let Ok(parent) =
            std::fs::File::open(target_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| std::path::Path::new(".")))
        {
            let _ = parent.sync_all();
        }
        Ok(())
    });
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err(e));
    }
    Ok(())
}

/// Fallback for FAT/exFAT and other volumes without hard links. Exclusivity is preserved,
/// but readers may see the new file before copying finishes; this is not an atomic rename.
#[cfg(not(target_arch = "wasm32"))]
fn copy_new(staged: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(target)?;
    let result = std::fs::File::open(staged).and_then(|mut input| {
        std::io::copy(&mut input, &mut output)?;
        output.sync_all()
    });
    drop(output);
    if result.is_err() {
        let _ = std::fs::remove_file(target);
    }
    result
}

#[cfg(target_arch = "wasm32")]
pub fn write_file(path: &str, _bytes: &[u8]) -> Result<(), String> {
    Err(format!("{path}: saving to a path is not available in the browser"))
}

#[cfg(target_arch = "wasm32")]
pub fn write_file_new(path: &std::path::Path, _bytes: &[u8]) -> Result<(), String> {
    Err(format!("{}: saving to a path is not available in the browser", path.display()))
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

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn new_file_commit_allows_exactly_one_concurrent_writer() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = Scratch(std::env::temp_dir().join(format!("deckcraft-new-file-{}-{stamp}", std::process::id())));
        std::fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("Quarterly.pptx");
        let barrier = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let writers: Vec<_> = [b"first".as_slice(), b"second".as_slice()]
                .into_iter()
                .map(|bytes| {
                    let path = &path;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        (write_file_new(path, bytes), bytes)
                    })
                })
                .collect();
            writers.into_iter().map(|writer| writer.join().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(results.iter().filter(|(result, _)| result.is_ok()).count(), 1);
        let winner = results.iter().find(|(result, _)| result.is_ok()).unwrap().1;
        assert_eq!(std::fs::read(&path).unwrap(), winner);
        assert!(write_file_new(&path, b"third").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), winner);
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1, "temporary siblings cleaned up");
        write_file(path.to_str().unwrap(), b"confirmed replacement").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"confirmed replacement");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn exclusive_copy_fallback_keeps_existing_entries_and_cleans_failed_copies() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("deckcraft-copy-new-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let staged = dir.join("staged");
        let target = dir.join("new");
        std::fs::write(&staged, b"complete content").unwrap();
        copy_new(&staged, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"complete content");
        std::fs::write(&staged, b"other writer").unwrap();
        assert_eq!(copy_new(&staged, &target).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&target).unwrap(), b"complete content");
        let failed = dir.join("failed");
        assert!(copy_new(&dir.join("missing-stage"), &failed).is_err());
        assert!(!failed.exists(), "failed exclusive copies are removed");
        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(copy_new(&staged, &link).is_err());
            assert_eq!(std::fs::read(&target).unwrap(), b"complete content");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn create_only_native_paths_preserve_bytes_and_enforce_confinement() {
        use crate::file_access::{AutomationRoots, confine};
        use std::os::unix::ffi::OsStringExt;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("deckcraft-native-new-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let root = dir.join(std::ffi::OsString::from_vec(b"root-\xff".to_vec()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join(std::ffi::OsString::from_vec(b"deck-\xfe.pptx".to_vec()));
        let roots = AutomationRoots::new(&[], std::slice::from_ref(&root)).unwrap().unwrap();
        confine(Some(&roots), || {
            write_file_new(&path, b"native path").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"native path");
            assert!(write_file_new(&dir.join("outside"), b"denied").is_err());
            let link = root.join("escape");
            std::os::unix::fs::symlink(&dir, &link).unwrap();
            assert!(write_file_new(&link.join("outside"), b"denied").is_err());
        });
        assert!(!dir.join("outside").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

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
}
