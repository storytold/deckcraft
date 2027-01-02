//! Where the desktop app keeps its per-user data: `ui.json`, `prefs.json`, `logs/`, the crash
//! recovery folder and the user dictionary all live under the directory [`config_dir`] returns.
//!
//! In order:
//! 1. A selected Nightly profile root ([`crate::launch_profile`]): everything lives under it, and
//!    nothing is read from or written to a stable folder.
//! 2. A portable copy ([`crate::platform_dir::portable_dir`]): `DeckCraftData` beside the executable.
//! 3. The platform convention: macOS `~/Library/Application Support/DeckCraft`, Windows
//!    `%APPDATA%\DeckCraft`, Linux `$XDG_CONFIG_HOME/deckcraft` or `~/.config/deckcraft`.
//!
//! There is no `DECKCRAFT_CONFIG_DIR` override. The `craft-nightly` fence ([`crate::profile_root`])
//! refuses a `portable.txt` marker beside a nightly executable.

use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The isolated Nightly profile root (from `--launch-profile nightly-v1` or direct self-isolation).
    Override,
    /// `DeckCraftData` beside a portable copy's executable.
    Portable,
    /// The platform convention (stable).
    Platform,
}

#[derive(Clone, Debug)]
pub struct DataDir {
    pub dir: Option<PathBuf>,
    pub mode: Mode,
}

/// The data directory for this process, resolved once.
pub fn current() -> &'static DataDir {
    static DIR: OnceLock<DataDir> = OnceLock::new();
    DIR.get_or_init(|| match crate::launch_profile::current().root() {
        Some(root) => DataDir { dir: Some(root.to_path_buf()), mode: Mode::Override },
        None => stable(exe_dir()),
    })
}

fn stable(exe_dir: Option<PathBuf>) -> DataDir {
    match portable_dir(exe_dir) {
        Ok(Some(dir)) => return DataDir { dir: Some(dir), mode: Mode::Portable },
        Ok(None) => {}
        Err(warning) => log::warn!("{warning}"),
    }
    DataDir { dir: platform_dir(|key| std::env::var_os(key)), mode: Mode::Platform }
}

/// The per-user settings directory (see the module docs).
pub fn config_dir() -> Option<PathBuf> {
    current().dir.clone()
}

use crate::platform_dir::{exe_dir, platform_dir, portable_dir};

/// The crash-recovery folder: inside the data directory for Nightly and a portable copy, otherwise the platform's own folder
/// (`deckcraft_engine::recovery::default_dir`, which keeps autosaves out of the synced config).
fn recovery_dir_for(current: &DataDir) -> Option<PathBuf> {
    match current {
        DataDir { dir: Some(root), mode: Mode::Override | Mode::Portable } => Some(root.join("Recovery")),
        _ => deckcraft_engine::recovery::default_dir(),
    }
}

/// [`recovery_dir_for`] for this process.
pub fn recovery_dir() -> Option<PathBuf> {
    recovery_dir_for(current())
}

/// The user dictionary (`user.dic`, the words "Add to dictionary" keeps): inside the data directory for
/// Nightly and a portable copy, otherwise the platform's dictionary folder.
fn user_dictionary_for(current: &DataDir) -> Option<PathBuf> {
    match current {
        DataDir { dir: Some(root), mode: Mode::Override | Mode::Portable } => Some(root.join("Dictionaries").join("user.dic")),
        _ => None,
    }
}

/// [`user_dictionary_for`] for this process.
pub fn user_dictionary() -> Option<PathBuf> {
    user_dictionary_for(current())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, OsString> {
        pairs.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    #[test]
    fn platform_dirs_follow_the_platform_convention() {
        let home = if cfg!(windows) { r"C:\Users\me" } else { "/home/me" };
        let env = env(&[("HOME", home), ("APPDATA", r"C:\Users\me\AppData\Roaming"), ("XDG_CONFIG_HOME", "/xdg/config")]);
        let dir = platform_dir(|k| env.get(k).cloned()).expect("a platform directory");
        if cfg!(target_os = "macos") {
            assert_eq!(dir, PathBuf::from(home).join("Library/Application Support/DeckCraft"));
        } else if cfg!(windows) {
            assert_eq!(dir, PathBuf::from(r"C:\Users\me\AppData\Roaming").join("DeckCraft"));
        } else {
            assert_eq!(dir, PathBuf::from("/xdg/config").join("deckcraft"));
        }
    }

    /// Recovery and the dictionary follow the profile; stable keeps the engine's own folders and
    /// writes no per-profile dictionary.
    #[test]
    fn the_nightly_profile_owns_recovery_and_the_dictionary() {
        let root = PathBuf::from("/nightly-data/profiles/deckcraft");
        let profile = DataDir { dir: Some(root.clone()), mode: Mode::Override };
        assert_eq!(recovery_dir_for(&profile), Some(root.join("Recovery")));
        assert_eq!(user_dictionary_for(&profile), Some(root.join("Dictionaries").join("user.dic")));
        let stable = DataDir { dir: None, mode: Mode::Platform };
        assert_eq!(user_dictionary_for(&stable), None);
        assert_eq!(recovery_dir_for(&stable), deckcraft_engine::recovery::default_dir());
    }

    /// The marker moves everything, recovery and dictionary included, beside the executable; when
    /// that can't be written the user's folders are used, so nothing is lost.
    #[test]
    fn a_portable_copy_keeps_everything_beside_the_executable() {
        let exe_dir = std::env::temp_dir().join(format!("deckcraft-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&exe_dir);
        std::fs::create_dir_all(&exe_dir).unwrap();
        assert_eq!(stable(Some(exe_dir.clone())).mode, Mode::Platform);
        assert!(!exe_dir.join("DeckCraftData").exists(), "no marker, nothing created");

        std::fs::write(exe_dir.join("portable.txt"), "").unwrap();
        let portable = stable(Some(exe_dir.clone()));
        assert_eq!(portable.mode, Mode::Portable);
        assert!(portable.dir.as_ref().is_some_and(|dir| dir.is_dir() && dir.starts_with(&exe_dir)));
        for path in [recovery_dir_for(&portable), user_dictionary_for(&portable)] {
            assert!(path.is_some_and(|path| path.starts_with(&exe_dir)));
        }

        // A file where the folder should be stands in for a read-only drive.
        std::fs::remove_dir_all(exe_dir.join("DeckCraftData")).unwrap();
        std::fs::write(exe_dir.join("DeckCraftData"), "").unwrap();
        assert_eq!(stable(Some(exe_dir.clone())).mode, Mode::Platform);
        let _ = std::fs::remove_dir_all(&exe_dir);
    }

    /// The process resolves its data directory once; every caller must get that same decision.
    #[test]
    fn the_data_directory_is_resolved_once() {
        let resolved = current();
        assert!(std::ptr::eq(resolved, current()));
        assert_eq!(resolved.dir, config_dir());
    }
}
