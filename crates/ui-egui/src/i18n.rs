//! Interface languages. Code keeps English text as the lookup key; the craft-i18n catalogs give the
//! text shown. Command ids, the control channel, the CLI and MCP never see translated text.
//!
//! Lookup, fallback, plural forms, language names and matching a system locale to a catalog
//! (`zh-TW`, `zh-HK`, `zh-MO` and `zh-Hant-*` all pick `zh-hant`; `zh-CN` and `zh-Hans` don't) are
//! the `craft-i18n` crate's, in craft-libs. The framework's components take their words from the
//! catalogs the [`craft::host::Host`] holds, so a language change is a new host installed on the
//! context. DeckCraft decides which languages it offers, stores the choice, and labels its own
//! commands.
//!
//! The catalogs: `build.rs` embeds DeckCraft's own (`i18n/<locale>/deckcraft.tsv`) and, when
//! `CRAFT_I18N_DIR` names a storytold/craft-i18n checkout, that checkout's shared `common.tsv`
//! (the framework's words: OK, Cancel, Search…) with them. Without the checkout the framework's
//! own words stay English. A missing translation shows the English and never fails a build.
//!
//! # Adding a language
//! Add its catalog, `i18n/<code>/deckcraft.tsv` with an `@id language.name` row, and its code to
//! [`LANGUAGES`].

use std::sync::{Arc, LazyLock};

use craft::i18n::{I18n, Lang};

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

/// The stored choice that follows the system's language.
pub const AUTO: &str = "auto";

/// The languages DeckCraft offers, English first, as lowercase BCP 47 codes. One is offered only
/// when its catalog is embedded.
///
/// The web build stays English: it bundles no Chinese face and the browser lends it no installed
/// fonts, so a Traditional Chinese interface would draw empty boxes there.
pub const LANGUAGES: &[&str] = if cfg!(target_arch = "wasm32") { &["en"] } else { &["en", "zh-hant"] };

static CATALOGS: LazyLock<Arc<I18n>> = LazyLock::new(|| {
    let (i18n, problems) = I18n::new(CRAFT_I18N, LANGUAGES);
    for problem in problems {
        log::warn!("interface catalogs: {problem}");
    }
    Arc::new(i18n)
});

/// The embedded catalogs, offering exactly [`LANGUAGES`]; the host is built with them.
pub fn catalogs() -> &'static Arc<I18n> {
    &CATALOGS
}

/// The language a stored choice shows: [`AUTO`], or a code this build can't show (a newer
/// version's, a catalog left out of the build), follows the system's language, English when the
/// system's isn't offered.
pub fn resolve(choice: &str) -> Lang {
    let i18n = catalogs();
    if choice.eq_ignore_ascii_case(AUTO) {
        return i18n.system_lang();
    }
    i18n.match_tag(choice).unwrap_or_else(|| i18n.system_lang())
}

/// The stored choice a requested code names: [`AUTO`], or the code of an offered language for any
/// tag that matches it (`zh-TW` → `zh-hant`). `None` when this build can't show it.
pub fn choice(requested: &str) -> Option<String> {
    let requested = requested.trim();
    if requested.eq_ignore_ascii_case(AUTO) {
        return Some(AUTO.to_owned());
    }
    let i18n = catalogs();
    i18n.match_tag(requested).map(|lang| i18n.code(lang).to_owned())
}

/// The languages to pick from, English first: (stored code, the language's name in itself).
pub fn offered() -> Vec<(&'static str, &'static str)> {
    let i18n = catalogs();
    i18n.languages().into_iter().map(|lang| (i18n.code(lang), i18n.name(lang))).collect()
}

/// A command's label in `lang`: the catalog's `@id` row for the command, else its row for the
/// English label, else the English.
pub fn command_label<'a>(lang: Lang, id: &str, english: &'a str) -> &'a str {
    if lang == Lang::EN {
        return english;
    }
    catalogs().tid(lang, id, english)
}
