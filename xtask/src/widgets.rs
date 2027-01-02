//! `cargo xtask widgets`: keeps the UI on the suite's shared widgets, with the suite's own checker
//! (craft-design-lint).
//!
//! `clippy.toml` must carry the suite's template, which makes `cargo clippy` refuse stock egui widgets, stock
//! tooltips and raw colour constructors. The sources named in `design-lint.toml` are then read for literal
//! sizes, named colour constants and style changes, and each file's count is held at its baseline.

use std::path::Path;

use craft_design_lint::{Baseline, Config, check, check_clippy, write_clippy};

/// The design-lint findings the UI had when the check was added. A count may fall, never rise.
const BASELINE: &str = "design-lint.baseline.toml";

const USAGE: &str = "usage: cargo xtask widgets [--write|--list]";

/// `--list` prints every finding. `--write` merges the template into `clippy.toml` and records the counts
/// again: use it after removing findings, never to admit one.
pub fn run(root: &Path, option: Option<&str>) -> Result<(), String> {
    let text = |e: craft_design_lint::Error| e.to_string();
    let config = Config::load(&root.join("design-lint.toml")).map_err(text)?;
    let baseline = root.join(BASELINE);
    match option {
        Some("--write") => {
            write_clippy(root).map_err(text)?;
            let report = check(&config, root).map_err(text)?;
            std::fs::write(&baseline, Baseline::from_report(&report).to_toml()).map_err(|e| format!("{BASELINE}: {e}"))?;
            println!("Wrote clippy.toml and {BASELINE}: {}", report.summary_line());
            Ok(())
        }
        Some("--list") => {
            print!("{}", check(&config, root).map_err(text)?.render_with_table());
            Ok(())
        }
        Some(other) => Err(format!("unknown option `{other}`\n{USAGE}")),
        None => {
            check_clippy(root).map_err(text)?;
            let result = Baseline::load(&baseline).map_err(text)?.check(&check(&config, root).map_err(text)?);
            print!("{}", result.render());
            if result.exit_code() == 0 { Ok(()) } else { Err("design-system findings above the baseline".into()) }
        }
    }
}
