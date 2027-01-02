//! Check the immutable writer sources and keep PDF reading out of production exports.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const SHARED_REPO: &str = "https://github.com/storytold/craft-libs";
const SHARED_REV: &str = "c8d0749ed004c8fc9a3b3f83095fd7ab9013e6cc";
const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";

pub fn run(root: &Path) -> Result<(), String> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(["metadata", "--locked", "--format-version", "1"])
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!("cargo metadata: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    validate(&metadata)?;
    // Metadata merges target features even with --filter-platform. Check Cargo's
    // selected feature graph separately so native compression never enables threads on WASM.
    let output =
        Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into())).arg("-vV").output().map_err(|e| format!("rustc host: {e}"))?;
    if !output.status.success() {
        return Err(format!("rustc host: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let version = String::from_utf8(output.stdout).map_err(|e| format!("rustc host: {e}"))?;
    let host = version.lines().find_map(|line| line.strip_prefix("host: ")).ok_or("rustc did not report its host target")?;
    // Exporter graph across all targets: covers every platform's reader and feature edges, not only host and wasm.
    // `{f}` is needed here too: a feature only one platform enables must not pass unseen.
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        // --no-dedupe: a deduplicated repeat prints its features with a " (*)" marker, which would
        // corrupt the feature list. Every node must carry its full feature set.
        .args([
            "tree",
            "--locked",
            "--target",
            "all",
            "--edges",
            "normal,build",
            "--package",
            "deckcraft-pdf",
            "--no-dedupe",
            "--prefix",
            "none",
            "--format",
            "{p}|{f}",
        ])
        .output()
        .map_err(|e| format!("cargo tree (all targets): {e}"))?;
    if !output.status.success() {
        return Err(format!("cargo tree (all targets): {}", String::from_utf8_lossy(&output.stderr)));
    }
    validate_all_targets(&String::from_utf8_lossy(&output.stdout)).map_err(|e| format!("all targets: {e}"))?;
    for (target, parallel) in [(host, true), ("wasm32-unknown-unknown", false)] {
        let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .current_dir(root)
            .args([
                "tree",
                "--locked",
                "--target",
                target,
                "--edges",
                "normal,build",
                "--package",
                "deckcraft-pdf",
                "--depth",
                "2",
                "--no-dedupe",
                "--prefix",
                "none",
                "--format",
                "{p}|{f}",
            ])
            .output()
            .map_err(|e| format!("cargo tree ({target}): {e}"))?;
        if !output.status.success() {
            return Err(format!("cargo tree ({target}): {}", String::from_utf8_lossy(&output.stderr)));
        }
        let tree = String::from_utf8_lossy(&output.stdout);
        validate_target_features(&tree, parallel).map_err(|e| format!("{target}: {e}"))?;
        validate_craft_pdf_features(&tree).map_err(|e| format!("{target}: {e}"))?;
    }
    println!("PDF writer: pinned craft-pdf/Krilla; native-only parallel compression; parser assertions are development-only");
    Ok(())
}

fn validate(metadata: &Value) -> Result<(), String> {
    let packages = metadata.get("packages").and_then(Value::as_array).ok_or("cargo metadata has no packages")?;
    let nodes = metadata.get("resolve").and_then(|r| r.get("nodes")).and_then(Value::as_array).ok_or("cargo metadata has no resolved nodes")?;
    let one_package = |name: &str| -> Result<&Value, String> {
        let matches: Vec<_> = packages.iter().filter(|p| p.get("name").and_then(Value::as_str) == Some(name)).collect();
        if matches.len() != 1 {
            return Err(format!("{name}: expected one resolved package, found {}", matches.len()));
        }
        matches.first().copied().ok_or_else(|| format!("missing {name}"))
    };
    let source = format!("git+{SHARED_REPO}?rev={SHARED_REV}#{SHARED_REV}");
    for (name, version, expected_source, expected_features) in [
        ("craft-pdf", "0.1.0", source.as_str(), None),
        ("krilla", "0.8.2", source.as_str(), Some(vec!["raster-images", "rayon", "simple-text"])),
        ("hayro-syntax", "0.7.2", REGISTRY, Some(vec!["std"])),
    ] {
        let package = one_package(name)?;
        if package.get("version").and_then(Value::as_str) != Some(version) || package.get("source").and_then(Value::as_str) != Some(expected_source) {
            return Err(format!("{name}: expected {version} from {expected_source}; got {package}"));
        }
        // craft-pdf features are checked per target in validate_craft_pdf_features: this
        // metadata is unified across the whole workspace and every target, so a Windows-only
        // print dependency would otherwise be reported as an exporter feature.
        let Some(expected_features) = expected_features else {
            continue;
        };
        let id = package.get("id").and_then(Value::as_str).ok_or_else(|| format!("{name}: missing package id"))?;
        let node = nodes.iter().find(|n| n.get("id").and_then(Value::as_str) == Some(id)).ok_or_else(|| format!("{name}: no resolved node"))?;
        let features = node.get("features").and_then(Value::as_array).ok_or_else(|| format!("{name}: no resolved features"))?;
        let actual: BTreeSet<_> = features.iter().filter_map(Value::as_str).collect();
        let expected: BTreeSet<_> = expected_features.into_iter().collect();
        if actual != expected {
            return Err(format!("{name}: expected features {expected:?}; got {features:?}"));
        }
    }
    Ok(())
}

/// PDF reader crates that must stay out of the exporter. hayro-ccitt and hayro-jbig2 are bi-level
/// image codecs shared by PDF, PostScript and TIFF through craft-stream-codecs (craft-metafile needs
/// TIFF fax strips), so they are not PDF readers and are deliberately not listed. hayro-write is a
/// writer and is likewise allowed.
const PDF_READER_CRATES: [&str; 3] = ["hayro", "hayro-syntax", "hayro-interpret"];

/// Krilla features every target's exporter needs, and the one native-only extra the all-target union may add.
const KRILLA_REQUIRED: [&str; 2] = ["raster-images", "simple-text"];
const KRILLA_NATIVE_ONLY: &str = "rayon";

/// Checks the whole exporter graph across all targets (the `{p}|{f}` output of `cargo tree --target all`).
/// Features are unioned over every target, so a platform-only feature shows up here even when the host
/// and WASM trees are exact. Fails closed: each gate requires its crate to be present.
fn validate_all_targets(tree: &str) -> Result<(), String> {
    validate_production_readers(tree)?;
    validate_craft_pdf_features(tree)?;
    validate_all_target_krilla(tree)
}

/// Rejects PDF reader crates in deckcraft-pdf's own normal/build graph, across all targets.
/// Metadata edges are unified over the whole workspace, so they can show a reader that only a
/// different member's feature activates. Fails closed when the exporter is missing from the output.
fn validate_production_readers(tree: &str) -> Result<(), String> {
    let mut found_exporter = false;
    for name in tree.lines().filter_map(|line| line.split_whitespace().next()) {
        if name == "deckcraft-pdf" {
            found_exporter = true;
        }
        if PDF_READER_CRATES.contains(&name) {
            return Err(format!("unexpected production PDF reader dependency {name}"));
        }
    }
    if !found_exporter {
        return Err("missing deckcraft-pdf in the exporter's dependency graph".into());
    }
    Ok(())
}

/// Every krilla line in the all-target graph must contain the required features and nothing beyond
/// them plus the native-only rayon. At least one krilla line must exist.
fn validate_all_target_krilla(tree: &str) -> Result<(), String> {
    let required = BTreeSet::from(KRILLA_REQUIRED);
    let allowed: BTreeSet<&str> = required.iter().copied().chain([KRILLA_NATIVE_ONLY]).collect();
    let mut found = false;
    for (package, features) in package_features(tree, "krilla v") {
        found = true;
        let actual = parse_features(features);
        if !actual.is_subset(&allowed) || !required.is_subset(&actual) {
            return Err(format!("{package}: expected {required:?} plus optional {KRILLA_NATIVE_ONLY}; got {actual:?}"));
        }
    }
    if !found {
        return Err("missing Krilla in the exporter's all-target dependency graph".into());
    }
    Ok(())
}

fn validate_target_features(tree: &str, parallel: bool) -> Result<(), String> {
    let mut expected = BTreeSet::from(["raster-images", "simple-text"]);
    if parallel {
        expected.insert("rayon");
    }
    let mut found = false;
    for (package, features) in package_features(tree, "krilla v") {
        found = true;
        let actual = parse_features(features);
        if actual != expected {
            return Err(format!("{package}: expected features {expected:?}; got {actual:?}"));
        }
    }
    if !found {
        return Err("missing Krilla in the exporter's target dependency graph".into());
    }
    Ok(())
}

/// Checks the craft-pdf features selected for the exporter in one graph (one target, or all targets).
/// Every craft-pdf line must match exactly, and at least one must exist (fails closed on an empty graph).
fn validate_craft_pdf_features(tree: &str) -> Result<(), String> {
    let expected = BTreeSet::from(["write", "write-simple-text"]);
    let mut found = false;
    for (package, features) in package_features(tree, "craft-pdf v") {
        found = true;
        let actual = parse_features(features);
        if actual != expected {
            return Err(format!("{package}: expected features {expected:?}; got {actual:?}"));
        }
    }
    if !found {
        return Err("missing craft-pdf in the exporter's dependency graph".into());
    }
    Ok(())
}

/// The `{p}|{f}` lines whose package starts with `prefix`, as (package, comma-separated features) pairs.
fn package_features<'a>(tree: &'a str, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    tree.lines().filter_map(|line| line.split_once('|')).filter(move |(package, _)| package.starts_with(prefix))
}

/// Parses a comma-separated feature list. An empty list is the empty set, never a phantom "" feature.
fn parse_features(features: &str) -> BTreeSet<&str> {
    if features.is_empty() { BTreeSet::new() } else { features.split(',').collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn metadata() -> Value {
        let source = format!("git+{SHARED_REPO}?rev={SHARED_REV}#{SHARED_REV}");
        json!({
            "packages": [
                {"id":"app", "name":"deckcraft-pdf"},
                {"id":"writer", "name":"craft-pdf", "version":"0.1.0", "source":source},
                {"id":"backend", "name":"krilla", "version":"0.8.2", "source":source},
                {"id":"parser", "name":"hayro-syntax", "version":"0.7.2", "source":REGISTRY}
            ],
            "resolve":{"nodes":[
                {"id":"app", "deps":[{"pkg":"writer", "dep_kinds":[{"kind":null}]}, {"pkg":"parser", "dep_kinds":[{"kind":"dev"}]}]},
                {"id":"writer", "features":["write","write-simple-text"], "deps":[{"pkg":"backend", "dep_kinds":[{"kind":null}]}]},
                {"id":"backend", "features":["raster-images","rayon","simple-text"], "deps":[]},
                {"id":"parser", "features":["std"], "deps":[]}
            ]}
        })
    }

    #[test]
    fn parallel_compression_is_required_only_on_native_targets() {
        let serial = "krilla v0.8.2 (pinned)|raster-images,simple-text\n";
        let parallel = "krilla v0.8.2 (pinned)|raster-images,rayon,simple-text\n";
        assert!(validate_target_features(serial, false).is_ok());
        assert!(validate_target_features(parallel, true).is_ok());
        assert!(validate_target_features(serial, true).is_err());
        assert!(validate_target_features(parallel, false).is_err());
        assert!(validate_target_features("", false).is_err());
    }

    #[test]
    fn rejects_unpinned_or_duplicate_writer_sources() {
        assert!(validate(&metadata()).is_ok());
        for source in [Value::Null, json!(REGISTRY), json!("git+https://github.com/storytold/craft-libs#other")] {
            let mut m = metadata();
            m["packages"][1]["source"] = source;
            assert!(validate(&m).is_err());
        }
        let mut m = metadata();
        let duplicate = m["packages"][2].clone();
        m["packages"].as_array_mut().unwrap().push(duplicate);
        assert!(validate(&m).is_err());
    }

    #[test]
    fn rejects_import_features_and_missing_text_shaping() {
        for (node, features) in
            [(2, json!(["raster-images", "rayon", "simple-text", "pdf"])), (2, json!(["raster-images"])), (3, json!(["std", "images"]))]
        {
            let mut m = metadata();
            m["resolve"]["nodes"][node]["features"] = features;
            assert!(validate(&m).is_err());
        }
    }

    const WRITER: &str = "craft-pdf v0.1.0 (git+https://github.com/storytold/craft-libs?rev=c8d0749ed004c8fc9a3b3f83095fd7ab9013e6cc#c8d0749ed004c8fc9a3b3f83095fd7ab9013e6cc)";

    fn writer_line(features: &str) -> String {
        format!("{WRITER}|{features}\n")
    }

    /// An all-target exporter graph: the deckcraft-pdf line, one craft-pdf line, and one krilla line.
    fn all_target_tree(writer_features: &str, krilla_features: &str) -> String {
        let exporter = "deckcraft-pdf v0.20.0 (path)|\n";
        let writer = writer_line(writer_features);
        format!("{exporter}{writer}krilla v0.8.2 (pinned)|{krilla_features}\n")
    }

    #[test]
    fn craft_pdf_exporter_features_must_match_exactly_per_target() {
        // (b) the exact exporter set passes.
        assert!(validate_craft_pdf_features(&writer_line("write,write-simple-text")).is_ok());
        // (a) extra features selected for the exporter fail, including reader-side ones.
        for features in ["content,write,write-simple-text", "cos,write,write-simple-text", "write,write-simple-text,crypt", "write", ""] {
            assert!(validate_craft_pdf_features(&writer_line(features)).is_err(), "{features}");
        }
        // (c) the exporter graph must contain craft-pdf at all; krilla alone is not enough.
        assert!(validate_craft_pdf_features("").is_err());
        assert!(validate_craft_pdf_features("krilla v0.8.2 (pinned)|raster-images,simple-text\n").is_err());
    }

    #[test]
    fn craft_pdf_duplicate_lines_must_all_match() {
        let tree = format!("{}{}", writer_line("write,write-simple-text"), writer_line("content,write,write-simple-text"));
        assert!(validate_craft_pdf_features(&tree).is_err());
        let tree = format!("{}{}", writer_line("write,write-simple-text"), writer_line("write,write-simple-text"));
        assert!(validate_craft_pdf_features(&tree).is_ok());
    }

    #[test]
    fn windows_print_features_do_not_fail_the_exporter_metadata_check() {
        // craft-libs craft-print enables craft-pdf/content on Windows only. Workspace-wide
        // metadata then unifies it with the exporter's features; the exporter check must still pass.
        let mut m = metadata();
        m["resolve"]["nodes"][1]["features"] = json!(["content", "default", "write", "write-simple-text"]);
        assert!(validate(&m).is_ok());
        // Target-scoped exporter features are still exact, so the real exporter graph is checked.
        assert!(validate_craft_pdf_features(&writer_line("content,write,write-simple-text")).is_err());
    }

    #[test]
    fn production_reader_in_exporter_tree_fails_directly_or_transitively() {
        let exporter = "deckcraft-pdf v0.20.0 (path)|\n";
        assert!(validate_production_readers(exporter).is_ok());
        // Each reader crate fails when it is the direct exporter dependency.
        assert!(validate_production_readers(&format!("{exporter}hayro-syntax v0.7.2 (registry)|std\n")).is_err());
        assert!(validate_production_readers(&format!("{exporter}hayro-interpret v0.1.0 (registry)|\n")).is_err());
        assert!(validate_production_readers(&format!("{exporter}hayro v0.5.0 (registry)|\n")).is_err());
        // A reader reached only transitively (craft-pdf -> hayro-syntax) is still in the flattened tree.
        assert!(validate_production_readers(&format!("{exporter}craft-pdf v0.1.0 (git)|write\nhayro-syntax v0.7.2 (registry)|std\n")).is_err());
        // Bi-level codecs are not PDF readers and pass.
        assert!(validate_production_readers(&format!("{exporter}craft-pdf v0.1.0 (git)|write\nhayro-jbig2 v0.3.0 (registry)|\n")).is_ok());
        assert!(validate_production_readers(&format!("{exporter}craft-stream-codecs v0.1.0 (git)|\nhayro-ccitt v0.2.0 (registry)|\n")).is_ok());
    }

    #[test]
    fn workspace_unified_reader_edge_does_not_fail_the_exporter_checks() {
        // Metadata lists craft-pdf -> hayro-syntax when some workspace member enables a feature
        // that needs it. The exporter's own tree, which lacks hayro, is what the gate checks.
        let mut m = metadata();
        m["resolve"]["nodes"][1]["deps"] = json!([
            {"pkg":"backend", "dep_kinds":[{"kind":null}]},
            {"pkg":"parser", "dep_kinds":[{"kind":null}]}
        ]);
        assert!(validate(&m).is_ok());
        assert!(
            validate_production_readers(
                "deckcraft-pdf v0.20.0 (path)|\ncraft-pdf v0.1.0 (git)|write,write-simple-text\nkrilla v0.8.2 (git)|raster-images,simple-text\n"
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_incomplete_dependency_metadata() {
        let mut m = metadata();
        m["resolve"] = Value::Null;
        assert!(validate(&m).is_err());
        let mut m = metadata();
        m["packages"].as_array_mut().unwrap().retain(|p| p["name"] != "hayro-syntax");
        assert!(validate(&m).is_err());
    }

    #[test]
    fn empty_or_exporterless_tree_fails_closed() {
        assert!(validate_production_readers("").is_err());
        assert!(validate_production_readers("krilla v0.8.2 (git)|raster-images,simple-text\n").is_err());
    }

    #[test]
    fn all_target_exact_exporter_features_pass() {
        // rayon is native-only, so the all-target union legitimately carries it.
        assert!(validate_all_targets(&all_target_tree("write,write-simple-text", "raster-images,rayon,simple-text")).is_ok());
        // Without rayon the subset rule still passes.
        assert!(validate_all_targets(&all_target_tree("write,write-simple-text", "raster-images,simple-text")).is_ok());
    }

    #[test]
    fn all_target_craft_pdf_non_host_drift_fails() {
        // Non-host-only drift: a feature enabled only on macOS/FreeBSD/Windows never reaches the host or
        // wasm trees, so an exact host/wasm line passes while the all-target union carries the extra feature.
        assert!(validate_craft_pdf_features(&writer_line("write,write-simple-text")).is_ok());
        assert!(validate_all_targets(&all_target_tree("content,write,write-simple-text", "raster-images,simple-text")).is_err());
        // Same drift as a separate line beside an exact one: every craft-pdf line must match.
        let writer = writer_line("write,write-simple-text");
        let drift = writer_line("content,write,write-simple-text");
        let tree = format!("deckcraft-pdf v0.20.0 (path)|\n{writer}{drift}krilla v0.8.2 (pinned)|raster-images,simple-text\n");
        assert!(validate_all_targets(&tree).is_err());
    }

    #[test]
    fn all_target_krilla_features_are_a_bounded_subset() {
        for krilla in [
            "raster-images,simple-text,pdf",
            "raster-images,pdf,rayon,simple-text",
            "raster-images,simple-text,rayon,content",
            "raster-images",
            "simple-text",
            "rayon,simple-text",
            "raster-images,rayon",
            "",
            "raster-images,,simple-text",
        ] {
            assert!(validate_all_targets(&all_target_tree("write,write-simple-text", krilla)).is_err(), "{krilla}");
        }
    }

    #[test]
    fn all_target_missing_exporter_or_dependency_fails_closed() {
        let exporter = "deckcraft-pdf v0.20.0 (path)|\n";
        let writer = writer_line("write,write-simple-text");
        let krilla = "krilla v0.8.2 (pinned)|raster-images,simple-text\n";
        assert!(validate_all_targets(&format!("{exporter}{writer}{krilla}")).is_ok());
        // No exporter line.
        assert!(validate_all_targets(&format!("{writer}{krilla}")).is_err());
        // No craft-pdf line.
        assert!(validate_all_targets(&format!("{exporter}{krilla}")).is_err());
        // No krilla line.
        assert!(validate_all_targets(&format!("{exporter}{writer}")).is_err());
        assert!(validate_all_targets("").is_err());
    }

    #[test]
    fn all_target_duplicate_krilla_line_with_drift_fails() {
        let exporter = "deckcraft-pdf v0.20.0 (path)|\n";
        let writer = writer_line("write,write-simple-text");
        let krilla = "krilla v0.8.2 (pinned)|raster-images,simple-text\n";
        let drift = "krilla v0.8.2 (pinned)|raster-images,pdf,simple-text\n";
        assert!(validate_all_targets(&format!("{exporter}{writer}{krilla}{drift}")).is_err());
    }

    #[test]
    fn all_target_readers_fail_and_codecs_pass() {
        let base = all_target_tree("write,write-simple-text", "raster-images,simple-text");
        assert!(validate_all_targets(&base).is_ok());
        assert!(validate_all_targets(&format!("{base}hayro-syntax v0.7.2 (registry)|std\n")).is_err());
        assert!(validate_all_targets(&format!("{base}hayro-interpret v0.1.0 (registry)|\n")).is_err());
        assert!(validate_all_targets(&format!("{base}hayro-jbig2 v0.3.0 (registry)|\n")).is_ok());
        assert!(validate_all_targets(&format!("{base}hayro-ccitt v0.2.0 (registry)|\n")).is_ok());
    }

    #[test]
    fn empty_feature_lists_are_the_empty_set() {
        assert!(parse_features("").is_empty());
        assert!(validate_target_features("krilla v0.8.2 (pinned)|\n", false).is_err());
        assert!(validate_craft_pdf_features("craft-pdf v0.1.0 (pinned)|\n").is_err());
        assert!(validate_all_target_krilla("krilla v0.8.2 (pinned)|\n").is_err());
        assert!(validate_all_targets(&all_target_tree("", "raster-images,simple-text")).is_err());
    }
}
