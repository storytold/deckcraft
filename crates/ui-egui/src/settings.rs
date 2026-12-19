//! DeckCraft's settings representation and independent import of legacy UI and preference files.
//! The framework store owns persistence; application values are brought into range before use.

use std::path::Path;

use craft::settings::migrate::LegacyInput;
use craft::settings::{LegacyFile, SectionError, Settings};
use deckcraft_engine::Prefs;
use serde::{Deserialize, Serialize};

use crate::UiState;

/// The legacy UI state file name.
pub const UI_FILE: &str = "ui.json";
/// The legacy engine preferences file name.
pub const PREFS_FILE: &str = "prefs.json";

const LEGACY_MAX_BYTES: usize = 4 << 20;

/// The application settings stored by the framework.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct DeckSettings {
    /// The window's saved interface state.
    #[serde(default)]
    pub(crate) ui: UiState,
    /// The engine's saved editing preferences.
    #[serde(default)]
    pub(crate) prefs: Prefs,
}

impl Settings for DeckSettings {
    const APP_ID: &'static str = "deckcraft";
    const SCHEMA_VERSION: u32 = 1;
}

impl DeckSettings {
    /// Returns settings with values brought into range.
    pub(crate) fn sanitized(self) -> DeckSettings {
        Self { ui: self.ui.sanitized(), prefs: self.prefs.sanitized() }
    }
}

/// Imports the legacy files from the authoritative configured settings directory.
pub(crate) fn legacy(dir: &Path) -> Vec<LegacyFile<DeckSettings>> {
    vec![LegacyFile { paths: vec![dir.join(UI_FILE), dir.join(PREFS_FILE)], parse: parse_legacy }]
}

fn parse_legacy(files: &[LegacyInput<'_>]) -> Result<(DeckSettings, Vec<SectionError>), String> {
    let [ui, prefs] = files else {
        return Err("expected UI and preferences slots".into());
    };
    if matches!(ui, Ok(None)) && matches!(prefs, Ok(None)) {
        return Err("no legacy settings files".into());
    }
    let mut errors = Vec::new();
    // Fixed slots keep a missing UI file from interpreting preferences as interface state.
    let settings = DeckSettings { ui: parse_section(ui, "ui", &mut errors), prefs: parse_section(prefs, "prefs", &mut errors) };
    Ok((settings, errors))
}

fn parse_section<T: serde::de::DeserializeOwned + Default>(input: &LegacyInput<'_>, section: &str, errors: &mut Vec<SectionError>) -> T {
    let parsed = match input {
        Ok(None) => return T::default(),
        Err(error) => Err(error.to_string()),
        Ok(Some(bytes)) if bytes.len() > LEGACY_MAX_BYTES => Err("legacy settings section exceeds 4 MiB".into()),
        Ok(Some(bytes)) => std::str::from_utf8(bytes)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(text).map_err(|error| error.to_string())),
    };
    match parsed {
        Ok(value) => value,
        Err(message) => {
            errors.push(SectionError { section: section.into(), message });
            T::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::settings::{Location, OpenOptions, SaveStatus, SettingsStore, Source};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn dir(name: &str) -> std::io::Result<std::path::PathBuf> {
        let path = std::env::temp_dir().join(format!("deckcraft-settings-{}-{name}", std::process::id()));
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }
        std::fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn options(dir: &Path) -> OpenOptions<DeckSettings> {
        OpenOptions::new(Location::Dir(dir.to_path_buf())).legacy(legacy(dir))
    }

    #[test]
    fn saved_slide_size_presets_round_trip_and_old_preferences_default() -> TestResult {
        let old: Prefs = serde_json::from_str("{}")?;
        assert!(old.slide_size_presets.is_empty());

        let path = dir("slide-size-presets")?;
        let mut settings = DeckSettings::default();
        settings.prefs.slide_size_presets.push(("Floor :: A/B".into(), 420.0, 595.0));
        let (mut store, _) = SettingsStore::open_with(options(&path));
        store.set(settings.clone());
        store.flush()?;
        drop(store);
        let (reopened, report) = SettingsStore::open_with(options(&path));
        assert!(matches!(report.source, Source::File));
        assert!(report.section_errors.is_empty());
        assert_eq!(reopened.get().prefs.slide_size_presets, settings.prefs.slide_size_presets);
        drop(reopened);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    fn app_saved_slide_size_preset_flushes_and_case_update_reopens_once() -> TestResult {
        let path = dir("app-slide-size-preset")?;
        let mut harness = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 600.0)),
            |platform| platform.settings = Location::Dir(path.clone()),
        );
        harness.run_steps(2);
        harness.state_mut().save_slide_size_preset("Écran".into(), 960.0, 540.0);
        harness.state_mut().save_slide_size_preset("écran".into(), 720.0, 540.0);
        assert_eq!(harness.state().session.prefs.slide_size_presets, vec![("écran".into(), 720.0, 540.0)]);
        assert_eq!(harness.state().store.get().prefs.slide_size_presets, vec![("écran".into(), 720.0, 540.0)]);
        assert!(harness.state().store.is_dirty());

        let tick = harness.state_mut().store.tick(web_time::Instant::now());
        match tick.status {
            SaveStatus::Saved => {}
            SaveStatus::Pending => {
                let due = tick.next_deadline.expect("pending save should report its deadline");
                assert!(matches!(harness.state_mut().store.tick(due).status, SaveStatus::Saved));
            }
            status => panic!("expected a successful settings save, got {status:?}"),
        }

        let (reopened, report) = SettingsStore::open_with(options(&path));
        assert!(matches!(report.source, Source::File));
        assert!(report.section_errors.is_empty());
        assert_eq!(reopened.get().prefs.slide_size_presets, vec![("écran".into(), 720.0, 540.0)]);
        drop(reopened);
        harness.state_mut().leave();
        drop(harness);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    fn malformed_slide_size_presets_do_not_discard_legacy_preferences() -> TestResult {
        let wrong_shape = serde_json::json!({"gridSpacing": 11.0, "slideSizePresets": {"bad": ["Wide", 960.0, 540.0]}}).to_string();
        let (settings, errors) = parse_legacy(&[Ok(None), Ok(Some(wrong_shape.as_bytes()))])?;
        assert!(errors.is_empty());
        assert_eq!(settings.prefs.grid_spacing, 11.0);
        assert!(settings.prefs.slide_size_presets.is_empty());

        let mixed_entries = serde_json::json!({
            "gridSpacing": 13.0,
            "slideSizePresets": [["Wide", 960.0, 540.0], ["bad width", "wide", 540.0], "not a preset", ["Tall", 420.0, 595.0]]
        })
        .to_string();
        let (settings, errors) = parse_legacy(&[Ok(None), Ok(Some(mixed_entries.as_bytes()))])?;
        assert!(errors.is_empty());
        assert_eq!(settings.prefs.grid_spacing, 13.0);
        assert_eq!(settings.prefs.slide_size_presets, vec![("Wide".into(), 960.0, 540.0), ("Tall".into(), 420.0, 595.0)]);
        Ok(())
    }

    #[test]
    fn duplicate_saved_slide_sizes_keep_first_valid_trimmed_unicode_lowercase_name() -> TestResult {
        let prefs = serde_json::json!({
            "gridSpacing": 17.0,
            "slideSizePresets": [
                [" Sheet ", 960.0, 540.0],
                ["sheet", 720.0, 540.0],
                ["Bad", 20.0, 540.0],
                [" bAD ", 420.0, 595.0],
                ["Other", 720.0, 540.0],
                ["Écran", 960.0, 540.0],
                [" écran ", 720.0, 540.0],
                ["Straße", 960.0, 540.0],
                ["STRASSE", 720.0, 540.0]
            ]
        })
        .to_string();
        let (settings, errors) = parse_legacy(&[Ok(None), Ok(Some(prefs.as_bytes()))])?;
        assert!(errors.is_empty());
        let settings = settings.sanitized();
        assert_eq!(settings.prefs.grid_spacing, 17.0);
        assert_eq!(
            settings.prefs.slide_size_presets,
            vec![
                ("Sheet".into(), 960.0, 540.0),
                ("bAD".into(), 420.0, 595.0),
                ("Other".into(), 720.0, 540.0),
                ("Écran".into(), 960.0, 540.0),
                ("Straße".into(), 960.0, 540.0),
                ("STRASSE".into(), 720.0, 540.0),
            ]
        );
        Ok(())
    }

    #[test]
    fn out_of_range_values_are_brought_into_range() -> TestResult {
        let recent: Vec<String> = (0..5000).map(|i| format!("/tmp/deck{i}.pptx")).collect();
        let ui = serde_json::json!({
            "zoom": 1.0e30, "sorterZoom": -4.0, "uiScale": 1.0e9, "notesHeight": 1.0e30,
            "thumbsWidth": -1.0e30, "paneWidth": 3.4e38, "tab": "x".repeat(10_000), "pane": "y".repeat(500),
            "recent": recent,
        })
        .to_string();
        let prefs = serde_json::json!({
            "gridSpacing": 0.0, "duplicateOffset": 1.0e300, "undoLimit": u64::MAX,
            "recoveryMinutes": -5.0, "author": "a".repeat(100_000),
        })
        .to_string();
        let (settings, errors) = parse_legacy(&[Ok(Some(ui.as_bytes())), Ok(Some(prefs.as_bytes()))])?;
        assert!(errors.is_empty());
        let hostile = settings.clone();
        let sanitized = settings.sanitized();
        assert_eq!(sanitized.clone().sanitized(), sanitized);
        let DeckSettings { ui, prefs } = sanitized;
        assert!(ui.zoom.is_some_and(|zoom| crate::ZOOM_RANGE.contains(&zoom)));
        assert_ne!(ui.zoom, hostile.ui.zoom);
        for (value, before) in [
            (ui.sorter_zoom, hostile.ui.sorter_zoom),
            (ui.ui_scale, hostile.ui.ui_scale),
            (ui.notes_height, hostile.ui.notes_height),
            (ui.thumbs_width, hostile.ui.thumbs_width),
            (ui.pane_width, hostile.ui.pane_width),
        ] {
            assert!(value.is_finite());
            assert_ne!(value, before);
        }
        assert_eq!(ui.tab, UiState::default().tab);
        assert!(ui.pane.is_none());
        assert_eq!(ui.recent.len(), crate::RECENT_MAX);
        assert_eq!(prefs.grid_spacing, Prefs::default().grid_spacing);
        for (value, before) in [
            (prefs.grid_spacing, hostile.prefs.grid_spacing),
            (prefs.duplicate_offset, hostile.prefs.duplicate_offset),
            (prefs.recovery_minutes, hostile.prefs.recovery_minutes),
        ] {
            assert!(value.is_finite());
            assert_ne!(value, before);
        }
        assert!(prefs.undo_limit <= deckcraft_engine::MAX_UNDO_LIMIT);
        assert!(prefs.author.chars().count() < hostile.prefs.author.chars().count());
        let (zero, errors) = parse_legacy(&[Ok(Some(br#"{"zoom":0}"#)), Ok(None)])?;
        assert!(errors.is_empty());
        assert!(zero.sanitized().ui.zoom.is_none());
        Ok(())
    }

    #[test]
    fn the_window_opens_with_hostile_saved_state() -> TestResult {
        let hostile = DeckSettings {
            ui: UiState {
                zoom: Some(1.0e30),
                notes_height: 1.0e30,
                thumbs_width: -1.0e30,
                pane: Some("format".into()),
                pane_width: 1.0e30,
                ..Default::default()
            },
            ..Default::default()
        };
        let stray = DeckSettings { ui: UiState { zoom: Some(1.0e4), ..Default::default() }, ..Default::default() };
        for (name, settings) in [("hostile", hostile), ("stray", stray)] {
            let path = dir(name)?;
            let (mut store, _) = SettingsStore::open_with(options(&path));
            let expected = settings.clone().sanitized();
            store.set(settings);
            store.flush()?;
            drop(store);
            let mut h = crate::test_harness::harness_with(
                deckcraft_engine::Session::with_new(),
                crate::Services::default(),
                egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)),
                |platform| platform.settings = Location::Dir(path.clone()),
            );
            h.run_steps(4);
            assert_eq!(h.state().ui.zoom, expected.ui.zoom);
            let scale = h.state().canvas_scale();
            assert!(scale >= *crate::ZOOM_RANGE.start() - 1e-3 && scale <= *crate::ZOOM_RANGE.end() + 1e-3, "{scale}");
            drop(h);
            std::fs::remove_dir_all(path)?;
        }
        Ok(())
    }

    #[test]
    fn legacy_ui_and_prefs_import_once_and_stay() -> TestResult {
        let ui = UiState { zoom: Some(1.5), recent: vec!["/saved.pptx".into()], ..Default::default() };
        let prefs = Prefs { units: deckcraft_geom::Unit::Centimeters, ..Default::default() };
        let both = DeckSettings { ui: ui.clone(), prefs: prefs.clone() };
        let ui_only = DeckSettings { ui, ..Default::default() };
        let prefs_only = DeckSettings { prefs, ..Default::default() };
        let ui_bytes = serde_json::to_vec(&both.ui)?;
        let prefs_bytes = serde_json::to_vec(&both.prefs)?;
        let oversized = vec![b' '; LEGACY_MAX_BYTES + 1];
        let valid_ui = Some(ui_bytes.as_slice());
        let valid_prefs = Some(prefs_bytes.as_slice());
        let cases = [
            ("both", valid_ui, valid_prefs, false, &both, None),
            ("prefs-only", None, valid_prefs, false, &prefs_only, None),
            ("ui-only", valid_ui, None, false, &ui_only, None),
            ("damaged-prefs", valid_ui, Some(b"{".as_slice()), false, &ui_only, Some("prefs")),
            ("invalid-utf8", valid_ui, Some(b"\xff".as_slice()), false, &ui_only, Some("prefs")),
            ("oversized", valid_ui, Some(oversized.as_slice()), false, &ui_only, Some("prefs")),
            ("read-error", valid_ui, None, true, &ui_only, Some("prefs")),
            ("damaged-ui", Some(b"{".as_slice()), valid_prefs, false, &prefs_only, Some("ui")),
        ];
        for (name, ui_input, prefs_input, unreadable_prefs, expected, damaged) in cases {
            let path = dir(name)?;
            for (file, bytes) in [(UI_FILE, ui_input), (PREFS_FILE, prefs_input)] {
                if let Some(bytes) = bytes {
                    std::fs::write(path.join(file), bytes)?;
                }
            }
            if unreadable_prefs {
                std::fs::create_dir(path.join(PREFS_FILE))?;
            }
            let (mut store, report) = SettingsStore::open_with(options(&path));
            assert!(matches!(report.source, Source::Legacy(_)));
            assert_eq!(store.get(), expected);
            assert_eq!(report.section_errors.len(), usize::from(damaged.is_some()));
            if let Some(section) = damaged {
                assert!(report.section_errors.iter().all(|error| error.section == section && !error.message.is_empty()));
            }
            store.flush()?;
            assert!(path.join(craft::settings::store::CONFIG_FILE).is_file());
            drop(store);
            for (file, bytes) in [(UI_FILE, ui_input), (PREFS_FILE, prefs_input)] {
                if let Some(bytes) = bytes {
                    assert_eq!(std::fs::read(path.join(file))?, bytes);
                }
            }
            if unreadable_prefs {
                assert!(path.join(PREFS_FILE).is_dir());
                std::fs::remove_dir(path.join(PREFS_FILE))?;
            }
            let (isolated, _) = SettingsStore::<DeckSettings>::open_with(OpenOptions::new(Location::Memory).legacy(legacy(&path)));
            assert_eq!(isolated.get(), &DeckSettings::default());
            std::fs::write(path.join(UI_FILE), b"{}")?;
            std::fs::write(path.join(PREFS_FILE), b"{}")?;
            let (reopened, report) = SettingsStore::open_with(options(&path));
            assert!(matches!(report.source, Source::File));
            assert!(report.section_errors.is_empty());
            assert_eq!(reopened.get(), expected);
            drop(reopened);
            std::fs::remove_dir_all(path)?;
        }
        let absent = dir("absent")?;
        let (store, report) = SettingsStore::open_with(options(&absent));
        assert!(matches!(report.source, Source::Defaults));
        assert!(report.section_errors.is_empty());
        assert_eq!(store.get(), &DeckSettings::default());
        assert!(parse_legacy(&[Ok(None), Ok(None)]).is_err());
        std::fs::remove_dir_all(absent)?;
        Ok(())
    }
}
