//! Preferences › Interface language: the translation template, installing a translation file and
//! removing an installed language. What a file may contain and how it is checked is in
//! [`crate::i18n::user`]; this is the part that talks to the host (pickers, files, downloads, what
//! is kept for the next start) and remembers what the dialog says about the last try.

use super::{SlideApp, Value, json};
use crate::i18n::{self, Message, user};

/// The file name the template is offered under.
const TEMPLATE_NAME: &str = "deckcraft-translation-template.json";

/// What the last template export, import or removal did, for Preferences to show. A long list of
/// problems reads better there than in a toast that fades.
#[derive(Clone, Debug)]
pub(crate) struct TranslationReport {
    pub(crate) headline: Message,
    pub(crate) details: Vec<Message>,
}

fn joined(messages: &[Message]) -> String {
    messages.iter().map(Message::english).collect::<Vec<_>>().join("; ")
}

impl SlideApp {
    fn report_translation(&mut self, headline: Message, details: Vec<Message>) {
        self.translation_report = Some(TranslationReport { headline, details });
    }

    /// Reports a failure and returns its English text, for the command's error.
    fn translation_failed(&mut self, headline: &'static str, details: Vec<Message>) -> String {
        let text = if details.is_empty() { Message::Fmt(headline, vec![]).english() } else { joined(&details) };
        self.report_translation(Message::Fmt(headline, vec![]), details);
        text
    }

    /// `app.downloadTranslationTemplate`: hands the template out as a file. With a `path` it is
    /// written there; otherwise the save picker asks (desktop) or the browser downloads it.
    pub(crate) fn download_translation_template(&mut self, p: &Value) -> Result<Value, String> {
        let bytes = match user::template() {
            Ok(text) => text.into_bytes(),
            Err(why) => return Err(self.translation_failed("The translation template could not be created.", vec![why])),
        };
        if let Some(path) = p.get("path").and_then(Value::as_str) {
            if let Err(e) = self.write_translation_template(std::path::Path::new(path), &bytes) {
                return Err(
                    self.translation_failed("The translation template could not be saved.", vec![Message::Fmt("{error}", vec![("error", e)])])
                );
            }
            self.translation_template_done(Ok(path.to_string()));
            return Ok(json!({ "saved": path }));
        }
        self.queue_translation_template(TEMPLATE_NAME, bytes);
        Ok(Value::Null)
    }

    /// Records what became of the template: where it went, or why it did not.
    pub(super) fn translation_template_done(&mut self, saved: Result<String, String>) {
        match saved {
            Ok(name) => {
                let headline = Message::Fmt("Saved the translation template: {name}", vec![("name", name)]);
                self.set_status_message(headline.clone());
                self.report_translation(headline, vec![]);
            }
            Err(e) => {
                self.translation_failed("The translation template could not be saved.", vec![Message::Fmt("{error}", vec![("error", e)])]);
            }
        }
    }

    /// `app.importTranslation`: installs a translation file. `text` is the file's content, `path`
    /// a file to read; without either the picker asks.
    pub(crate) fn import_translation(&mut self, p: &Value) -> Result<Value, String> {
        if let Some(text) = p.get("text").and_then(Value::as_str) {
            return self.install_translation(text.as_bytes());
        }
        let Some(path) = p.get("path").and_then(Value::as_str) else {
            self.pick_translation();
            return Ok(Value::Null);
        };
        let path = std::path::Path::new(path);
        if let Some(refused) = self.refuse_large_translation(path) {
            return Err(refused);
        }
        // Read through the host, which applies the agent's file roots.
        let bytes = self.host.files().read(path).map_err(|e| {
            self.translation_failed("The translation file could not be read.", vec![Message::Fmt("{error}", vec![("error", e.to_string())])])
        })?;
        self.install_translation(&bytes)
    }

    /// A translation file larger than [`user::MAX_BYTES`] is refused before it is read, so a huge
    /// file picked or named by path can't stall the interface or exhaust memory. `Some` is the
    /// refusal (already reported to Preferences). The browser hands over contents the page has
    /// already read; [`user::import`] checks those.
    pub(super) fn refuse_large_translation(&mut self, path: &std::path::Path) -> Option<String> {
        // Through the host's file service, so an agent confined to some folders learns nothing
        // about a path outside them: its metadata is refused like its content. A failure here is
        // left for the read to report.
        if self.host.files().read_metadata(path).is_ok_and(|(_, len)| len > user::MAX_BYTES as u64) {
            let limit = (user::MAX_BYTES >> 20).to_string();
            let why = Message::Fmt("The file is too large to be a translation (limit {limit} MB).", vec![("limit", limit)]);
            return Some(self.translation_failed("The translation was not installed.", vec![why]));
        }
        None
    }

    /// Checks `bytes` and installs the language they hold, keeping it for the next start when the
    /// host can. What was wrong with a file that is refused goes to the report, readably.
    pub(crate) fn install_translation(&mut self, bytes: &[u8]) -> Result<Value, String> {
        match user::import(bytes) {
            Ok(done) => {
                let mut details = Vec::new();
                let (code, catalog) = (done.code.clone(), done.catalog.clone());
                details.extend(done.warnings.iter().cloned());
                // What the settings file can hold is bounded (it goes read-only past its limit and
                // would then keep no setting at all), so the saved catalogs share a budget.
                let others: usize = self.store.get().languages.iter().filter(|(c, _)| **c != code).map(|(_, text)| text.len()).sum();
                if others + catalog.len() <= user::MAX_SAVED_BYTES {
                    self.store.update(|saved| {
                        saved.languages.insert(code, catalog);
                    });
                    if !self.store.is_persistent() || self.store.is_read_only() {
                        details.push(Message::Fmt("The settings can't be saved here, so this language lasts until DeckCraft closes.", vec![]));
                    }
                } else {
                    // A replaced language that can't be kept in its new form must not return in its old one.
                    self.store.update(|saved| {
                        saved.languages.remove(&code);
                    });
                    details.push(Message::Fmt(
                        "Installed languages take too much room to keep another for the next start, so this one lasts until DeckCraft closes. Remove a language to keep it.",
                        vec![],
                    ));
                }
                let template = if done.replaced {
                    "Updated {name}: {translated} of {total} strings translated."
                } else {
                    "Installed {name}: {translated} of {total} strings translated."
                };
                let headline = Message::Fmt(
                    template,
                    vec![("name", done.name.clone()), ("translated", done.translated.to_string()), ("total", done.total.to_string())],
                );
                self.set_status_message(headline.clone());
                let result = json!({
                    "code": done.code, "name": done.name, "translated": done.translated, "total": done.total,
                    "replaced": done.replaced, "warnings": details.iter().map(Message::english).collect::<Vec<_>>(),
                });
                self.report_translation(headline, details);
                Ok(result)
            }
            Err(problems) => Err(self.translation_failed("The translation was not installed.", problems)),
        }
    }

    /// `app.removeLanguage`: removes an installed language (never a built-in one). If it is the
    /// interface language, the interface follows the system again.
    pub(crate) fn remove_language(&mut self, p: &Value) -> Result<Value, String> {
        let asked = p.get("code").and_then(Value::as_str).ok_or("missing `code`")?;
        // One canonical code for every step: the registry, the selection and the saved map.
        let code = asked.trim().to_ascii_lowercase();
        let name = i18n::Lang::from_code(&code).map(|l| l.name().to_string());
        if !user::remove(&code) {
            return Err(format!("`{asked}` is not an installed language"));
        }
        if self.ui.language.eq_ignore_ascii_case(&code) {
            self.ui.language = i18n::AUTO.to_string();
        }
        let details = Vec::new();
        self.store.update(|saved| {
            saved.languages.remove(&code);
        });
        let headline = Message::Fmt("Removed {name}.", vec![("name", name.unwrap_or_else(|| code.clone()))]);
        self.set_status_message(headline.clone());
        self.report_translation(headline, details);
        Ok(json!({ "removed": code }))
    }
}
