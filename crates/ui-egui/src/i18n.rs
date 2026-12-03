//! Embedded interface translations (English and Simplified Chinese) and font coverage checks.

use std::sync::{Arc, OnceLock};

use craft::host::Host;
use craft::i18n::{Embedded, I18n};

/// Embedded locale catalogs bundled into DeckCraft (`common` + `deckcraft`).
pub const EMBEDDED: &Embedded =
    &[("zh-hans", include_str!("i18n/zh-hans/common.tsv"), include_str!("i18n/zh-hans/deckcraft.tsv"))];

const SAMPLE_ZH_HANS: &str = "简体中文演示文稿文件开始插入视图";

/// Shared `I18n` catalog offering English (`en`) and Simplified Chinese (`zh-hans`).
pub fn catalog() -> &'static Arc<I18n> {
    static CATALOG: OnceLock<Arc<I18n>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let (i18n, problems) = I18n::new(EMBEDDED, &["en", "zh-hans"]);
        for problem in problems {
            log::warn!("i18n catalog issue: {problem}");
        }
        Arc::new(i18n)
    })
}

/// Maps a BCP-47 tag (such as `zh-CN`, `zh-Hans`, `en-US`) to an offered DeckCraft locale code.
/// Returns `None` for `"auto"` or unrecognised tags.
pub fn normalize_language(tag: &str) -> Option<&'static str> {
    let lower = tag.trim().to_ascii_lowercase().replace('_', "-");
    if lower.is_empty() || lower == "auto" {
        return None;
    }
    if lower == "zh" || lower.starts_with("zh-cn") || lower.starts_with("zh-sg") || lower.starts_with("zh-hans") {
        return Some("zh-hans");
    }
    if lower == "en" || lower.starts_with("en-") {
        return Some("en");
    }
    None
}

/// Returns `true` when loaded or embedded fonts can render UI labels in `code`.
pub fn can_display(code: &str) -> bool {
    match code {
        "en" => true,
        "zh-hans" => {
            if deckcraft_fonts::CRAFT_FONTS.iter().any(|f| !f.bytes.is_empty() && f.scripts.iter().any(|s| *s == "Hans" || *s == "Hani")) {
                return true;
            }
            let db = deckcraft_fonts::FontDb::global();
            if db.covers_loaded_text(SAMPLE_ZH_HANS) {
                return true;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if db.covers_text(SAMPLE_ZH_HANS) {
                return true;
            }
            false
        }
        _ => false,
    }
}

/// Translate `source` in `host`'s active interface language.
pub fn translate<'a>(host: &'a Host, source: &'a str) -> &'a str {
    host.i18n().map_or(source, |i18n| i18n.t(host.lang(), source))
}

/// Translate a dynamic runtime message template in `host`'s active interface language.
pub fn message(host: &Host, source: &str) -> String {
    host.i18n().map_or_else(|| source.to_owned(), |i18n| i18n.message(host.lang(), source))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use craft::host::AppInfo;

    #[test]
    fn catalog_has_no_problems_and_translates_key_labels() {
        let i18n = catalog();
        assert_eq!(i18n.check_all(), Vec::<String>::new());
        let zh = i18n.from_code("zh-hans").expect("zh-hans registered");
        assert_eq!(i18n.t(zh, "File"), "文件");
        assert_eq!(i18n.t(zh, "Home"), "主页");
        assert_eq!(i18n.t(zh, "View"), "视图");
        assert_eq!(i18n.t(zh, "Load System Installed Fonts"), "加载系统已安装字体");
        assert_eq!(i18n.message(zh, "Loaded 12 system fonts."), "已加载 12 个系统字体。");
        assert_eq!(i18n.message(zh, "All system fonts are already available."), "所有系统字体均已加载。");

        let host = Host::builder(AppInfo { id: "deckcraft", name: "DeckCraft", version: "0.20.0" })
            .i18n(Arc::clone(i18n))
            .lang(zh)
            .build();
        assert_eq!(translate(&host, "Presentation Views"), "演示文稿视图");
        assert_eq!(message(&host, "Installed font Test.ttf (2 faces)."), "已安装字体 Test.ttf（2 个字重）。");
    }

    #[test]
    fn normalizes_chinese_and_english_tags() {
        assert_eq!(normalize_language("zh-CN"), Some("zh-hans"));
        assert_eq!(normalize_language("zh_Hans_CN"), Some("zh-hans"));
        assert_eq!(normalize_language("en-US"), Some("en"));
        assert_eq!(normalize_language("auto"), None);
    }
}
