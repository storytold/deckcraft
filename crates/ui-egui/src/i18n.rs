//! Brazilian Portuguese (`pt-BR`) localization built on `craft::i18n`.
//!
//! Embeds DeckCraft's `pt-br.tsv` catalog, resolves `System | English | Português (Brasil)` via
//! `craft::i18n::I18n`, and installs the active `Lang` on the `craft::host::Host`.

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use craft::host::Host;
use craft::i18n::{I18n, Lang};
use serde::{Deserialize, Serialize};

/// Embedded Brazilian Portuguese catalog in 3-column `craft-i18n` format.
const CATALOG_PT_BR: &str = include_str!("i18n/pt-br.tsv");

/// User preference for the interface language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InterfaceLanguage {
    /// Follow the operating system or browser locale.
    #[default]
    System,
    /// Force English.
    En,
    /// Force Brazilian Portuguese.
    PtBr,
}

impl InterfaceLanguage {
    /// Parses a persisted preference or command code (`system`, `en`, `pt-br`, `pt`).
    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "system" | "auto" => Some(Self::System),
            "en" | "en-us" | "en-gb" => Some(Self::En),
            "pt" | "pt-br" | "pt-pt" => Some(Self::PtBr),
            _ => None,
        }
    }

    /// Canonical serialized code for this preference.
    pub const fn code(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::En => "en",
            Self::PtBr => "pt-br",
        }
    }

    /// Resolves this preference to a `craft::i18n::Lang` using `i18n`.
    pub fn resolve(self, i18n: &I18n) -> Lang {
        match self {
            Self::System => i18n.system_lang(),
            Self::En => Lang::EN,
            Self::PtBr => i18n.from_code("pt-br").unwrap_or(Lang::EN),
        }
    }
}

/// Shared `craft::i18n::I18n` catalog embedding English and Brazilian Portuguese.
pub fn catalog() -> Arc<I18n> {
    static I18N: OnceLock<Arc<I18n>> = OnceLock::new();
    Arc::clone(I18N.get_or_init(|| {
        let (i18n, problems) = I18n::from_owned([("pt-br".to_string(), String::new(), CATALOG_PT_BR.to_string())], &["pt-br"]);
        for problem in problems {
            log::warn!("i18n catalog: {problem}");
        }
        Arc::new(i18n)
    }))
}

/// Resolves `pref` against `host`'s catalog (or the embedded catalog) and returns the active `Lang`.
pub fn resolve_lang(host: &Host, pref: InterfaceLanguage) -> Lang {
    host.i18n().map_or_else(|| pref.resolve(&catalog()), |i18n| pref.resolve(i18n))
}

/// Updates the `Host` installed on `ctx` to use `pref`.
pub fn set_language(ctx: &egui::Context, pref: InterfaceLanguage) {
    if let Some(host) = Host::try_of_ctx(ctx) {
        let lang = resolve_lang(&host, pref);
        host.with_lang(lang).install(ctx);
    }
}

/// Translates `text` using the `I18n` catalog and active `Lang` installed on `ctx`.
pub fn tr_ctx<'a>(ctx: &egui::Context, text: &'a str) -> Cow<'a, str> {
    if let Some(host) = Host::try_of_ctx(ctx)
        && let Some(i18n) = host.i18n()
    {
        return Cow::Owned(i18n.t(host.lang(), text).to_string());
    }
    Cow::Borrowed(text)
}

/// Translates `text` using the `I18n` catalog and active `Lang` installed on `ui.ctx()`.
pub fn tr_ui<'a>(ui: &egui::Ui, text: &'a str) -> Cow<'a, str> {
    tr_ctx(ui.ctx(), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_passes_craft_i18n_validation() {
        let i18n = catalog();
        let problems = i18n.check_all();
        assert!(problems.is_empty(), "catalog validation problems: {problems:?}");
    }

    #[test]
    fn language_codes_and_resolution() {
        let i18n = catalog();
        assert_eq!(InterfaceLanguage::from_code("system"), Some(InterfaceLanguage::System));
        assert_eq!(InterfaceLanguage::from_code("pt-BR"), Some(InterfaceLanguage::PtBr));
        assert_eq!(InterfaceLanguage::from_code("en"), Some(InterfaceLanguage::En));
        assert_eq!(InterfaceLanguage::from_code("xx"), None);

        let pt = InterfaceLanguage::PtBr.resolve(&i18n);
        assert_eq!(i18n.code(pt), "pt-br");
        assert_eq!(i18n.name(pt), "Português (Brasil)");
        assert_eq!(InterfaceLanguage::En.resolve(&i18n), Lang::EN);
    }

    #[test]
    fn portuguese_translations_resolve() {
        let i18n = catalog();
        let pt = InterfaceLanguage::PtBr.resolve(&i18n);
        for (source, expected) in [
            ("Cut", "Recortar"),
            ("Copy", "Copiar"),
            ("Paste", "Colar"),
            ("Home", "Página Inicial"),
            ("Insert", "Inserir"),
            ("Status Bar", "Barra de Status"),
            ("Diagram", "Diagrama"),
            ("Decorative Text", "Texto Decorativo"),
            ("Stop color", "Cor da parada"),
            ("Interface Language", "Idioma da Interface"),
        ] {
            assert_eq!(i18n.t(pt, source), expected);
            assert_eq!(i18n.t(Lang::EN, source), source);
        }
    }
}
