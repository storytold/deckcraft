//! Emit `DECKCRAFT_BUILT_VERSION` using the same channel/version rules as the desktop app.

#[allow(dead_code)]
#[path = "../deckcraft/src/build_channel.rs"]
mod build_channel;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../deckcraft/src/build_channel.rs");
    println!("cargo::rerun-if-env-changed=DECKCRAFT_BUILD_CHANNEL");
    println!("cargo::rerun-if-env-changed=DECKCRAFT_VERSION");
    let nightly = match std::env::var("DECKCRAFT_BUILD_CHANNEL").as_deref() {
        Ok("nightly-v1") => true,
        // An empty value (an unset CI input) means the default stable build.
        Ok("stable" | "") | Err(std::env::VarError::NotPresent) => false,
        _ => {
            println!("cargo::error=unsupported DECKCRAFT_BUILD_CHANNEL (expected stable or nightly-v1)");
            std::process::exit(1);
        }
    };
    let built_version = if nightly {
        match std::env::var("DECKCRAFT_VERSION") {
            Ok(version) if build_channel::is_nightly_version(&version) => version,
            _ => {
                println!("cargo::error=nightly-v1 requires an explicit DECKCRAFT_VERSION feed identity");
                std::process::exit(1);
            }
        }
    } else {
        std::env::var("CARGO_PKG_VERSION").unwrap_or_default()
    };
    println!("cargo::rustc-env=DECKCRAFT_BUILT_VERSION={built_version}");
}
