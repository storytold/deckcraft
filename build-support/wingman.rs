pub fn main() {
    println!("cargo::rustc-check-cfg=cfg(craft_wingman)");
    // Cargo can unify the extended model through render without selecting the
    // importer feature. Its Presentation literal must match the actual model.
    let package = env!("CARGO_PKG_NAME");
    let extended_pptx = package == "deckcraft-pptx" && std::env::var_os("DEP_DECKCRAFT_MODEL_WINGMAN").is_some();
    if std::env::var_os("DEP_CRAFT_WINGMAN_EDITOR_ENABLED").is_some() && (std::env::var_os("CARGO_FEATURE_WINGMAN").is_some() || extended_pptx) {
        println!("cargo::rustc-cfg=craft_wingman");
        if package == "deckcraft-model" {
            println!("cargo::metadata=wingman=1");
        }
    } else if package.ends_with("-ui-egui") {
        println!("cargo::warning=Wingman skipped: requires the wingman feature and adjacent craft-ai-integrations checkout");
    }
}
