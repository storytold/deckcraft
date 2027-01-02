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
    // Exporter graph across all targets: covers every platform's reader edges, not only host and wasm.
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(["tree", "--locked", "--target", "all", "--edges", "normal,build", "--package", "deckcraft-pdf", "--prefix", "none", "--format", "{p}"])
        .output()
        .map_err(|e| format!("cargo tree (all targets): {e}"))?;
    if !output.status.success() {
        return Err(format!("cargo tree (all targets): {}", String::from_utf8_lossy(&output.stderr)));
    }
    validate_production_readers(&String::from_utf8_lossy(&output.stdout)).map_err(|e| format!("all targets: {e}"))?;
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

fn validate_target_features(tree: &str, parallel: bool) -> Result<(), String> {
    let mut expected = BTreeSet::from(["raster-images", "simple-text"]);
    if parallel {
        expected.insert("rayon");
    }
    let mut found = false;
    for (package, features) in tree.lines().filter_map(|line| line.split_once('|')).filter(|(package, _)| package.starts_with("krilla v")) {
        found = true;
        let actual: BTreeSet<_> = features.split(',').collect();
        if actual != expected {
            return Err(format!("{package}: expected features {expected:?}; got {actual:?}"));
        }
    }
    if !found {
        return Err("missing Krilla in the exporter's target dependency graph".into());
    }
    Ok(())
}

/// Checks the craft-pdf features selected for the exporter in one target's normal/build graph.
/// Every craft-pdf line must match exactly, and at least one must exist (fails closed on an empty graph).
fn validate_craft_pdf_features(tree: &str) -> Result<(), String> {
    let expected = BTreeSet::from(["write", "write-simple-text"]);
    let mut found = false;
    for (package, features) in tree.lines().filter_map(|line| line.split_once('|')).filter(|(package, _)| package.starts_with("craft-pdf v")) {
        found = true;
        let actual: BTreeSet<_> = features.split(',').collect();
        if actual != expected {
            return Err(format!("{package}: expected features {expected:?}; got {actual:?}"));
        }
    }
    if !found {
        return Err("missing craft-pdf in the exporter's target dependency graph".into());
    }
    Ok(())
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
        let exporter = "deckcraft-pdf v0.20.0 (path)\n";
        assert!(validate_production_readers(exporter).is_ok());
        // Each reader crate fails when it is the direct exporter dependency.
        assert!(validate_production_readers(&format!("{exporter}hayro-syntax v0.7.2 (registry)\n")).is_err());
        assert!(validate_production_readers(&format!("{exporter}hayro-interpret v0.1.0 (registry)\n")).is_err());
        assert!(validate_production_readers(&format!("{exporter}hayro v0.5.0 (registry)\n")).is_err());
        // A reader reached only transitively (craft-pdf -> hayro-syntax) is still in the flattened tree.
        assert!(validate_production_readers(&format!("{exporter}craft-pdf v0.1.0 (git)\nhayro-syntax v0.7.2 (registry)\n")).is_err());
        // Bi-level codecs are not PDF readers and pass.
        assert!(validate_production_readers(&format!("{exporter}craft-pdf v0.1.0 (git)\nhayro-jbig2 v0.3.0 (registry)\n")).is_ok());
        assert!(validate_production_readers(&format!("{exporter}craft-stream-codecs v0.1.0 (git)\nhayro-ccitt v0.2.0 (registry)\n")).is_ok());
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
        assert!(validate_production_readers("deckcraft-pdf v0.20.0 (path)\ncraft-pdf v0.1.0 (git)\nkrilla v0.8.2 (git)\n").is_ok());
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
        assert!(validate_production_readers("krilla v0.8.2 (git)\n").is_err());
    }
}
