//! The stable settings folder by the platform's convention, shared with `deckcraft-cli`, which
//! finds the open window's agent connection and the agent settings there (`app_dirs.rs` has the
//! whole resolution, Nightly profiles included).

use std::ffi::OsString;
use std::path::PathBuf;

use craft::settings::paths::{Portable, Probe, Rule, resolve_named};

/// Portable mode (#200): a `portable.txt` beside the executable (on macOS beside `DeckCraft.app`)
/// keeps everything in `DeckCraftData` there.
pub const PORTABLE: Portable = Portable { markers: &["portable.txt"], dir: "DeckCraftData" };

/// The folder of a portable copy whose executable is in `exe_dir`, created when missing. `None`
/// without the marker; the error says why a marked copy can't keep its data beside itself.
pub fn portable_dir(exe_dir: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    let platform = platform_dir(|key| std::env::var_os(key)).unwrap_or_default();
    let folder = platform.file_name().and_then(|name| name.to_str()).unwrap_or("deckcraft").to_owned();
    // No environment: DeckCraft has no `DECKCRAFT_CONFIG_DIR` override.
    let probe = Probe { env: Box::new(|_| None), exe_dir, platform_config_dir: platform.parent().map(Into::into) };
    let resolved = resolve_named("deckcraft", &folder, &PORTABLE, &craft::settings::Location::Auto, &probe);
    match resolved.warning {
        Some(warning) => Err(warning),
        None => Ok(resolved.dir.filter(|_| resolved.rule == Rule::Portable)),
    }
}

/// The folder holding this process's executable.
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Into::into)
}

/// The platform's settings directory. Read from the environment every call, so tests can vary it.
pub fn platform_dir(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        env("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/DeckCraft"))
    } else if cfg!(windows) {
        env("APPDATA").map(|a| PathBuf::from(a).join("DeckCraft"))
    } else {
        // An empty or relative XDG_CONFIG_HOME is ignored, as the XDG Base Directory spec says.
        env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|c| c.is_absolute())
            .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|c| c.join("deckcraft"))
    }
}
