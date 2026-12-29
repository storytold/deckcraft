//! Source and release packages must retain the same document-sandbox boundary.
fn finish_args(manifest: &str) -> Vec<&str> {
    manifest
        .split("finish-args:")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .take_while(|line| line.is_empty() || line.starts_with(' ') || line.starts_with('#'))
        .filter_map(|line| line.trim().strip_prefix("- "))
        .map(|arg| arg.trim_matches(['\'', '"']))
        .collect()
}

#[test]
fn flatpak_update_permissions() {
    let manifests = [
        include_str!("../../../packaging/linux/flatpak/ai.storyteller.deckcraft.bundle.yml"),
        include_str!("../../../packaging/linux/flatpak/ai.storyteller.deckcraft.yml"),
    ];
    let args = manifests.map(finish_args);
    assert_eq!(args[0], args[1], "source and release permissions must agree");
    for permissions in args {
        assert!(permissions.contains(&"--share=network"), "documents retain network access");
        assert!(
            !permissions.iter().any(|arg| arg.starts_with("--talk-name=") || arg.starts_with("--system-talk-name=")),
            "document parsers must not be granted host-command service access"
        );
    }
}
