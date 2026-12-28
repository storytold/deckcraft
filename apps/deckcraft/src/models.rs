//! HTTPS download of a speech model, user-initiated from Subtitle Settings.
//!
//! The window is the consent screen: it shows the source, size, licence and hashes before the
//! first byte moves (the dialog reads them from [`deckcraft_asr::whisper_tiny`]). Nothing here
//! runs at start-up, on opening a file or when a pane opens; every file is written beside its
//! final name, checked against the manifest's size and SHA-256, and only then renamed, so an
//! interrupted download never leaves a file that looks installed.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use deckcraft_asr::model::{self, ModelFile, ModelManifest};
use deckcraft_engine::file_access;

/// Download every missing file of `manifest` into `dir`, reporting `(done, total)` bytes as it
/// goes, and write the provenance sidecar. `cancel` stops between reads and files and removes the
/// unfinished temporary file.
pub fn download(manifest: &ModelManifest, dir: &Path, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool) -> Result<(), String> {
    download_with(manifest, dir, progress, cancel, fetch)
}

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancelled(cancel) { Err("the download was cancelled".into()) } else { Ok(()) }
}

/// The download loop with an injectable fetch, so every failure path (a short body, an oversized
/// body, a hash mismatch, a refused URL) is testable without a network.
fn download_with<F>(manifest: &ModelManifest, dir: &Path, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool, fetch: F) -> Result<(), String>
where
    F: Fn(&ModelFile, &Path, u64, &mut u64, &mut dyn FnMut(u64, u64), &AtomicBool) -> Result<(), String>,
{
    manifest.validate()?;
    check_cancel(cancel)?;
    // An agent can press the same Download button as a person; the worker must stay inside the
    // folder grant that was in force when it was started.
    file_access::check_write_path(dir)?;
    // Existing model files are read before they are reused; read and write grants are separate.
    file_access::check_read_path(dir)?;
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{} is a symlink; refusing to install a model through it", dir.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // Commit the provenance sidecar before the model files: a later sidecar failure can no longer
    // leave a Ready model whose promised provenance never landed.
    model::write_sidecar(dir, manifest).map_err(|e| format!("cannot write the manifest sidecar: {e}"))?;
    let total = manifest.total_bytes();
    let mut done = 0u64;
    for file in &manifest.files {
        check_cancel(cancel)?;
        let name = file.safe_name().ok_or_else(|| format!("the manifest names an unsafe file: {}", file.name))?;
        file_access::check_read_path(&dir.join(name))?;
        if model::verify_file(dir, file).is_ok() {
            done = done.saturating_add(file.bytes).min(total);
            progress(done, total);
            continue;
        }
        fetch(file, dir, total, &mut done, progress, cancel)?;
    }
    check_cancel(cancel)?;
    progress(total, total);
    Ok(())
}

/// The HTTP agent for model downloads: a stalled host fails instead of blocking the download
/// thread forever, while the body budget stays generous for 151 MB on a slow link.
fn download_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        // Redirects are followed by `fetch`, one allowlisted hop at a time.
        .max_redirects(0)
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(60)))
        // Each read resets; this is the stall guard in the middle of a body.
        .timeout_per_read(Some(std::time::Duration::from_secs(60)))
        // The whole body, which is not reset by reads.
        .timeout_recv_body(Some(std::time::Duration::from_secs(60 * 60)))
        .build()
        .into()
}

fn fetch(file: &ModelFile, dir: &Path, total: u64, done: &mut u64, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool) -> Result<(), String> {
    check_cancel(cancel)?;
    let name = file.safe_name().ok_or_else(|| format!("the manifest names an unsafe file: {}", file.name))?;
    // The manifest is user-writable: no request until the URL is HTTPS on the model hub.
    if !model::model_url_allowed(&file.url) {
        return Err(format!("{name}: the source is not HTTPS on the model hub"));
    }
    let part = dir.join(format!("{name}.{}.part", std::process::id()));
    let dest = dir.join(name);
    if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{name}: refusing to write through a symlink"));
    }
    let mut url = file.url.clone();
    let mut response = None;
    for _ in 0..=5 {
        check_cancel(cancel)?;
        if !model::model_url_allowed(&url) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{name}: the source is not HTTPS on the model hub"));
        }
        let current = download_agent().get(&url).call().map_err(|e| format!("{name}: {e}"))?;
        if current.status().is_redirection() {
            let location = current
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| format!("{name}: a redirect has no usable location"))?;
            url = redirect_target(&url, location).ok_or_else(|| format!("{name}: a redirect leaves the allowed model hosts"))?;
            continue;
        }
        response = Some(current);
        break;
    }
    let mut response = response.ok_or_else(|| format!("{name}: too many redirects"))?;
    if !response.status().is_success() {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{name}: the server answered {}", response.status()));
    }
    let reader = response.body_mut().as_reader();
    store(file, StoreJob { part: &part, dest: &dest, total, done, progress, cancel }, reader)
}

/// Resolve a redirect target and require every hop to stay on the model-hub allowlist.
fn redirect_target(base: &str, location: &str) -> Option<String> {
    let candidate = if location.starts_with("https://") {
        location.to_string()
    } else if let Some(rest) = location.strip_prefix("//") {
        format!("https:{rest}")
    } else if location.starts_with('/') {
        let authority = base.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
        format!("https://{authority}{location}")
    } else {
        return None;
    };
    model::model_url_allowed(&candidate).then_some(candidate)
}

/// Write `reader` to `part`, verify it against `file`, then rename it over `dest`. Every failure
/// removes the temporary file, so a refused body never looks installed, and the temporary name
/// is created exclusively (`create_new`) so a planted file or symlink is not followed.
struct StoreJob<'a> {
    part: &'a Path,
    dest: &'a Path,
    total: u64,
    done: &'a mut u64,
    progress: &'a mut dyn FnMut(u64, u64),
    cancel: &'a AtomicBool,
}

fn store(file: &ModelFile, job: StoreJob<'_>, mut reader: impl Read) -> Result<(), String> {
    let StoreJob { part, dest, total, done, progress, cancel } = job;
    let name = file.safe_name().ok_or_else(|| format!("the manifest names an unsafe file: {}", file.name))?;
    let clean_up = |why: String| -> String {
        let _ = std::fs::remove_file(part);
        why
    };
    if let Err(error) = check_cancel(cancel) {
        return Err(clean_up(error));
    }
    // A stale temporary from an interrupted run is replaced, but a symlink there is removed as a
    // link (never followed) before the exclusive create.
    if std::fs::symlink_metadata(part).is_ok() {
        std::fs::remove_file(part).map_err(|e| clean_up(format!("{name}: {e}")))?;
    }
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(part).map_err(|e| clean_up(format!("{name}: {e}")))?;
    let mut buf = vec![0u8; 64 << 10];
    let mut written = 0u64;
    loop {
        if cancelled(cancel) {
            return Err(clean_up("the download was cancelled".into()));
        }
        let n = reader.read(&mut buf).map_err(|e| clean_up(format!("{name}: {e}")))?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        if written > file.bytes {
            return Err(clean_up(format!("{name}: the file is larger than the manifest says")));
        }
        out.write_all(buf.get(..n).unwrap_or_default()).map_err(|e| clean_up(format!("{name}: {e}")))?;
        *done = done.saturating_add(n as u64).min(total);
        progress(*done, total);
    }
    out.flush().map_err(|e| clean_up(format!("{name}: {e}")))?;
    drop(out);
    if cancelled(cancel) {
        return Err(clean_up("the download was cancelled".into()));
    }
    if written != file.bytes {
        return Err(clean_up(format!("{name}: got {written} bytes, the manifest says {}", file.bytes)));
    }
    // Verify the bytes that were written, then re-check the destination: a symlink planted while
    // the body was being read is refused rather than followed by the rename.
    let (len, hash) = model::sha256_file(part).map_err(|e| clean_up(format!("{name}: {e}")))?;
    if len != file.bytes || !hash.eq_ignore_ascii_case(&file.sha256) {
        return Err(clean_up(format!("{name}: the SHA-256 does not match the manifest")));
    }
    if cancelled(cancel) {
        return Err(clean_up("the download was cancelled".into()));
    }
    if std::fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(clean_up(format!("{name}: refusing to replace a symlink")));
    }
    std::fs::rename(part, dest).map_err(|e| clean_up(format!("{name}: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use deckcraft_asr::model::sha256_hex;

    fn temp(name: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("deckcraft-model-download-{}-{name}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn manifest_with(body: &[u8], url: &str) -> ModelManifest {
        ModelManifest {
            id: "test-model".into(),
            name: "Test".into(),
            repo: "owner/test".into(),
            revision: "0".into(),
            license: "MIT".into(),
            runtime: "candle-cpu".into(),
            license_url: "https://huggingface.co/owner/test".into(),
            files: vec![ModelFile { name: "model.safetensors".into(), bytes: body.len() as u64, sha256: sha256_hex(body), url: url.into() }],
        }
    }

    #[test]
    fn a_manifest_that_is_already_installed_downloads_nothing() {
        let d = temp("installed");
        let body = b"weights";
        let manifest = manifest_with(body, "https://huggingface.co/owner/test/model.safetensors");
        let model_dir = d.join(&manifest.id);
        std::fs::create_dir_all(&model_dir).unwrap();
        std::fs::write(model_dir.join("model.safetensors"), body).unwrap();
        let mut seen = Vec::new();
        download(&manifest, &model_dir, &mut |done, total| seen.push((done, total)), &AtomicBool::new(false)).unwrap();
        assert_eq!(seen.last(), Some(&(body.len() as u64, body.len() as u64)));
        // The sidecar is written and the file is untouched.
        assert!(model_dir.join("manifest.json").is_file());
        assert_eq!(std::fs::read(model_dir.join("model.safetensors")).unwrap(), body);
    }

    #[test]
    fn a_damaged_manifest_is_refused_before_any_network_call() {
        let d = temp("damaged");
        let mut manifest = manifest_with(b"x", "https://huggingface.co/owner/test/x");
        manifest.files[0].name = "../escape".into();
        let err = download(&manifest, &d, &mut |_, _| {}, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("unsafe"), "{err}");
    }

    #[test]
    fn a_url_off_the_model_hub_is_refused_before_a_request() {
        let file = manifest_with(b"x", "https://example.com/owner/test/x").files[0].clone();
        let mut done = 0;
        let err = fetch(&file, Path::new("."), 1, &mut done, &mut |_, _| {}, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("model hub"), "{err}");
        let mut plain = file.clone();
        plain.url = "http://huggingface.co/owner/test/x".into();
        let err = fetch(&plain, Path::new("."), 1, &mut done, &mut |_, _| {}, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("model hub"), "{err}");
    }

    fn store_body(name: &str, body: &[u8], server: &[u8]) -> Result<(), String> {
        let d = temp(name);
        let file = manifest_with(body, "https://huggingface.co/owner/test/model.safetensors").files[0].clone();
        let part = d.join(format!("model.safetensors.{}.part", std::process::id()));
        let dest = d.join("model.safetensors");
        let mut done = 0;
        let cancel = AtomicBool::new(false);
        let result = store(
            &file,
            StoreJob { part: &part, dest: &dest, total: file.bytes, done: &mut done, progress: &mut |_, _| {}, cancel: &cancel },
            server,
        );
        if result.is_ok() {
            assert!(!part.exists(), "the temporary file is renamed away");
            assert_eq!(std::fs::read(&dest).unwrap(), body);
        } else {
            assert!(!part.exists(), "a failure removes the temporary file");
            assert!(!dest.exists(), "a refused body is not installed");
        }
        result
    }

    #[test]
    fn a_short_body_is_refused_and_cleaned_up() {
        let err = store_body("short", b"weights", b"weig").unwrap_err();
        assert!(err.contains("got 4 bytes"), "{err}");
    }

    #[test]
    fn an_oversized_body_is_refused_and_cleaned_up() {
        let err = store_body("oversize", b"weights", b"weights plus more").unwrap_err();
        assert!(err.contains("larger than the manifest says"), "{err}");
    }

    #[test]
    fn a_hash_mismatch_is_refused_and_cleaned_up() {
        let err = store_body("hash", b"weights", b"WEIGHTS").unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
    }

    #[test]
    fn a_complete_body_is_verified_and_installed() {
        store_body("complete", b"weights", b"weights").unwrap();
    }

    #[test]
    fn the_download_loop_commits_provenance_before_a_fetch_failure() {
        let d = temp("failure");
        let manifest = manifest_with(b"weights", "https://huggingface.co/owner/test/model.safetensors");
        let model_dir = d.join(&manifest.id);
        let err =
            download_with(&manifest, &model_dir, &mut |_, _| {}, &AtomicBool::new(false), |_, _, _, _, _, _| Err("the server answered 503".into()))
                .unwrap_err();
        assert!(err.contains("503"), "{err}");
        assert!(model_dir.join("manifest.json").is_file(), "provenance is committed before the model files");
        assert!(!model_dir.join("model.safetensors").exists(), "the failed fetch leaves no model file");
        assert!(!model_dir.join(format!("manifest.json.{}.tmp", std::process::id())).exists(), "the sidecar temporary is gone");
    }

    #[test]
    fn the_download_loop_passes_the_transport_through() {
        let d = temp("injected");
        let manifest = manifest_with(b"weights", "https://huggingface.co/owner/test/model.safetensors");
        let model_dir = d.join(&manifest.id);
        let calls = std::cell::Cell::new(0usize);
        download_with(&manifest, &model_dir, &mut |_, _| {}, &AtomicBool::new(false), |file, dir, _, done, progress, _| {
            calls.set(calls.get() + 1);
            let part = dir.join(format!("{}.test.part", file.name));
            std::fs::write(&part, b"weights").unwrap();
            *done = file.bytes;
            progress(*done, file.bytes);
            std::fs::rename(part, dir.join(&file.name)).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(calls.get(), 1);
        assert!(model_dir.join("manifest.json").is_file());
    }

    struct CancelAfterFirstRead<'a> {
        cancel: &'a AtomicBool,
        done: bool,
    }

    impl Read for CancelAfterFirstRead<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.done {
                return Ok(0);
            }
            self.done = true;
            self.cancel.store(true, Ordering::Relaxed);
            buf[..7].copy_from_slice(b"weights");
            Ok(7)
        }
    }

    #[test]
    fn a_cancelled_transfer_removes_its_temporary_file() {
        let d = temp("cancel");
        let file = manifest_with(b"weights", "https://huggingface.co/owner/test/model.safetensors").files[0].clone();
        let part = d.join(format!("model.safetensors.{}.part", std::process::id()));
        let dest = d.join("model.safetensors");
        let cancel = AtomicBool::new(false);
        let mut done = 0;
        let err = store(
            &file,
            StoreJob { part: &part, dest: &dest, total: file.bytes, done: &mut done, progress: &mut |_, _| {}, cancel: &cancel },
            CancelAfterFirstRead { cancel: &cancel, done: false },
        )
        .unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        assert!(!part.exists(), "cancellation removes the unfinished temporary file");
        assert!(!dest.exists(), "a cancelled file is not installed");
        assert_eq!(done, 7, "progress recorded before cancellation is kept");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_destination_is_refused() {
        let d = temp("symlink");
        let file = manifest_with(b"weights", "https://huggingface.co/owner/test/model.safetensors").files[0].clone();
        std::fs::write(d.join("outside"), b"untouched").unwrap();
        std::os::unix::fs::symlink(d.join("outside"), d.join("model.safetensors")).unwrap();
        let part = d.join("part");
        let dest = d.join("model.safetensors");
        let mut done = 0;
        let cancel = AtomicBool::new(false);
        let err = store(
            &file,
            StoreJob { part: &part, dest: &dest, total: file.bytes, done: &mut done, progress: &mut |_, _| {}, cancel: &cancel },
            &b"weights"[..],
        )
        .unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(std::fs::read(d.join("outside")).unwrap(), b"untouched", "the link target is untouched");
        assert!(!part.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_temporary_file_is_not_followed() {
        let d = temp("symlink-part");
        let file = manifest_with(b"weights", "https://huggingface.co/owner/test/model.safetensors").files[0].clone();
        std::fs::write(d.join("outside"), b"untouched").unwrap();
        let part = d.join("part");
        std::os::unix::fs::symlink(d.join("outside"), &part).unwrap();
        let mut done = 0;
        let dest = d.join("model.safetensors");
        let cancel = AtomicBool::new(false);
        store(
            &file,
            StoreJob { part: &part, dest: &dest, total: file.bytes, done: &mut done, progress: &mut |_, _| {}, cancel: &cancel },
            &b"weights"[..],
        )
        .unwrap();
        assert_eq!(std::fs::read(d.join("outside")).unwrap(), b"untouched", "the planted link's target is untouched");
        assert_eq!(std::fs::read(d.join("model.safetensors")).unwrap(), b"weights");
    }
}
