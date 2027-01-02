//! Nightly-v1 bootstrap powered by `craft-nightly`. Selected before logging, updates, fonts or
//! saved state. Stable launches retain their original arguments and directory policy; direct
//! nightly launches self-isolate into [`craft_nightly::canonical_profile_root`].

use std::ffi::OsString;

use craft_nightly::{BuildFlavor, Launch, Profile, ProfileError, StartupOptions};

pub fn current() -> &'static Profile {
    craft_nightly::current().unwrap_or(&Profile::Stable)
}

pub fn startup_options() -> StartupOptions {
    StartupOptions::new()
}

/// Parses startup arguments for `flavor`, validates and prepares the isolated profile root when
/// running as [`BuildFlavor::NightlyV1`], and installs the resolved profile process-wide.
pub fn prepare(flavor: BuildFlavor, args: impl IntoIterator<Item = OsString>) -> Result<Launch, ProfileError> {
    let spec = crate::profile_root::spec();
    craft_nightly::prepare_launch(flavor, &spec, args, &startup_options())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use craft_nightly::{LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, canonical_profile_root, parse_startup};

    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn absolute() -> &'static str {
        if cfg!(windows) { r"C:\NightlyData\profiles\deckcraft" } else { "/nightly-data/profiles/deckcraft" }
    }

    #[test]
    fn stable_arguments_and_profile_are_unchanged() {
        let spec = crate::profile_root::spec();
        for argv in [args(&[]), args(&["--sample", "a.pptx"]), args(&["--", "--launch-profile", "file.pptx"])] {
            let launch = parse_startup(BuildFlavor::Stable, &spec, argv.clone(), &startup_options()).unwrap();
            assert_eq!(launch.profile, Profile::Stable);
            assert_eq!(launch.passthrough_args, argv);
        }
    }

    #[test]
    fn explicit_launcher_arguments_are_parsed_without_reinterpreting_file_names() {
        let spec = crate::profile_root::spec();
        let argv = args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--", "--profile-root", "talk with spaces.pptx"]);
        let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv, &startup_options()).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(PathBuf::from(absolute())));
        assert_eq!(launch.passthrough_args, args(&["--profile-root", "talk with spaces.pptx"]));
    }

    #[test]
    fn direct_nightly_launch_self_isolates_and_preserves_user_args() {
        let spec = crate::profile_root::spec();
        let expected_root = canonical_profile_root(crate::profile_root::APP_ID).unwrap();
        let launch = parse_startup(BuildFlavor::NightlyV1, &spec, args(&["--show", "deck.ppsx"]), &startup_options()).unwrap();
        assert_eq!(launch.profile, Profile::NightlyV1(expected_root));
        assert_eq!(launch.passthrough_args, args(&["--show", "deck.ppsx"]));
    }

    #[test]
    fn launcher_and_plain_version_queries_are_recognized() {
        let spec = crate::profile_root::spec();
        for argv in [
            args(&["--version"]),
            args(&["-V"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--version"]),
            args(&[PROFILE_ROOT_FLAG, absolute(), LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, "-V"]),
        ] {
            let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv.clone(), &startup_options()).unwrap();
            assert!(launch.is_version_query(), "{argv:?}");
        }
        for argv in [
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--version", "--version"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--help"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--", "--version"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--", "-V"]),
        ] {
            let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv.clone(), &startup_options()).unwrap();
            assert!(!launch.is_version_query(), "{argv:?}");
        }
    }

    #[test]
    fn separator_version_flag_is_a_literal_file_name() {
        let spec = crate::profile_root::spec();
        let argv = args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--", "--version"]);
        let launch = parse_startup(BuildFlavor::NightlyV1, &spec, argv, &startup_options()).unwrap();
        assert!(launch.has_launcher_separator());
        assert!(!launch.is_version_query());
        assert_eq!(launch.passthrough_args, args(&["--version"]));
        assert_eq!(launch.passthrough_args_with_launcher_separator(), args(&["--", "--version"]));
    }

    #[test]
    fn missing_duplicate_unknown_and_misplaced_profile_arguments_are_refused() {
        let spec = crate::profile_root::spec();
        for argv in [
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT]),
            args(&[PROFILE_ROOT_FLAG, absolute()]),
            args(&[LAUNCH_PROFILE_FLAG, "future-v2", PROFILE_ROOT_FLAG, absolute(), "--"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), "--"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute(), PROFILE_ROOT_FLAG, absolute(), "--"]),
            args(&[LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, "", "--"]),
            args(&["--sample", LAUNCH_PROFILE_FLAG, NIGHTLY_V1_CONTRACT, PROFILE_ROOT_FLAG, absolute()]),
        ] {
            assert!(parse_startup(BuildFlavor::NightlyV1, &spec, argv.clone(), &startup_options()).is_err(), "{argv:?}");
        }
    }
}
