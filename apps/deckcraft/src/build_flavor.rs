//! Build-time channel is distinct from a launch selector. A runtime environment cannot promote a stable build.

pub use craft_nightly::BuildFlavor;

pub const COMPILED: BuildFlavor = if cfg!(deckcraft_nightly_v1) { BuildFlavor::NightlyV1 } else { BuildFlavor::Stable };

pub fn needs_native_error(flavor: BuildFlavor, desktop_session: bool) -> bool {
    desktop_session && flavor == BuildFlavor::NightlyV1
}

pub fn version(flavor: BuildFlavor, stable: &str) -> String {
    match flavor {
        BuildFlavor::Stable => stable.to_owned(),
        BuildFlavor::NightlyV1 => format!("{stable} (nightly-v1)"),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn only_a_nightly_desktop_refusal_requests_a_native_dialog() {
        assert!(needs_native_error(BuildFlavor::NightlyV1, true));
        assert!(!needs_native_error(BuildFlavor::NightlyV1, false));
        assert!(!needs_native_error(BuildFlavor::Stable, true));
        assert!(!needs_native_error(BuildFlavor::Stable, false));
    }

    #[test]
    fn nightly_direct_launch_self_isolates_into_canonical_profile_root() {
        let spec = crate::profile_root::spec();
        let expected_root = craft_nightly::canonical_profile_root(crate::profile_root::APP_ID).unwrap();
        let launch = craft_nightly::parse_startup(
            BuildFlavor::NightlyV1,
            &spec,
            [OsString::from("--sample"), OsString::from("deck.pptx")],
            &crate::launch_profile::startup_options(),
        )
        .unwrap();
        assert_eq!(launch.profile, craft_nightly::Profile::NightlyV1(expected_root));
        assert_eq!(launch.passthrough_args, [OsString::from("--sample"), OsString::from("deck.pptx")]);
    }

    #[test]
    fn stable_flavor_rejects_nightly_launch_flags() {
        let spec = crate::profile_root::spec();
        let root = if cfg!(windows) { r"C:\NightlyData\profiles\deckcraft" } else { "/nightly-data/profiles/deckcraft" };
        let result = craft_nightly::parse_startup(
            BuildFlavor::Stable,
            &spec,
            [
                OsString::from(craft_nightly::LAUNCH_PROFILE_FLAG),
                OsString::from(craft_nightly::NIGHTLY_V1_CONTRACT),
                OsString::from(craft_nightly::PROFILE_ROOT_FLAG),
                OsString::from(root),
            ],
            &crate::launch_profile::startup_options(),
        );
        assert!(matches!(result, Err(craft_nightly::ProfileError::NightlyFlagsInStableBuild)));
    }

    #[test]
    fn nightly_version_query_is_unambiguous_and_never_reinterprets_file_arguments() {
        let spec = crate::profile_root::spec();
        let opts = crate::launch_profile::startup_options();
        assert_eq!(version(BuildFlavor::Stable, "0.19.0"), "0.19.0");
        assert_eq!(version(BuildFlavor::NightlyV1, "0.19.0"), "0.19.0 (nightly-v1)");
        assert!(craft_nightly::parse_startup(BuildFlavor::NightlyV1, &spec, [OsString::from("--version")], &opts).unwrap().is_version_query());
        assert!(craft_nightly::parse_startup(BuildFlavor::NightlyV1, &spec, [OsString::from("-V")], &opts).unwrap().is_version_query());
        assert!(
            !craft_nightly::parse_startup(BuildFlavor::NightlyV1, &spec, [OsString::from("--"), OsString::from("--version")], &opts)
                .unwrap()
                .is_version_query()
        );
        assert!(!craft_nightly::parse_startup(BuildFlavor::NightlyV1, &spec, Vec::<OsString>::new(), &opts).unwrap().is_version_query());
    }
}
