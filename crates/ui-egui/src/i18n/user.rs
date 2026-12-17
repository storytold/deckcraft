//! Languages people install themselves, from a translation file, without touching the source.
//!
//! The flow is two files. [`template`] writes a JSON file with every translatable string, its
//! English text, a stable id and notes for the translator (a person, or an AI the file explains
//! itself to). [`import`] reads the filled-in file back, checks all of it, and only then installs
//! the language for this run: the file is *data*, never run, and a file that breaks a rule is
//! refused whole with a list of what is wrong, so a half-valid language is never installed.
//!
//! An installed language is a craft-i18n catalog built at run time (the same TSV the embedded
//! languages use, rules and plurals included), so lookup, fallback to English, `{placeholders}`
//! and plural forms behave exactly as for the built-in ones. The app keeps the catalog text in its
//! settings store (`DeckSettings.languages`) and installs it again at the next start
//! ([`install_saved`]).
//!
//! The format is documented in `docs/translation-format.md`.

use std::collections::BTreeSet;
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use craft_i18n::I18n;
use serde_json::{Value, json};

use super::{CRAFT_I18N, LANGUAGES, Lang, Message, well_formed_code};

/// The `format` field of a template.
pub const FORMAT: &str = "deckcraft-translation";
/// The `version` field of a template this build writes and reads.
pub const VERSION: u64 = 1;
/// A larger file is not a translation.
pub const MAX_BYTES: usize = 8 << 20;
/// Most strings a file may carry (the interface has about a thousand).
const MAX_STRINGS: usize = 20_000;
/// Longest source text or translation, in characters.
const MAX_TEXT: usize = 4096;
/// Longest language name, in characters.
const MAX_NAME: usize = 64;
/// Most catalog text kept with the settings for the next start, all languages together. The
/// settings file has a size limit of its own, and past it no setting would be saved at all.
pub const MAX_SAVED_BYTES: usize = 6 << 20;
/// Most languages a person can install, so a loop of imports can't grow memory without bound.
pub const MAX_LANGUAGES: usize = 16;
/// Most problems listed for one file; the rest are counted.
const MAX_PROBLEMS: usize = 25;

/// An installed language: its catalog text and the lookup built from it. Both are leaked, since
/// craft-i18n looks up in `'static` text; installs are capped by [`MAX_LANGUAGES`] and by the size
/// limits, so what leaks is bounded.
struct Installed {
    code: &'static str,
    tsv: &'static str,
    i18n: &'static I18n,
}

/// Bytes of catalog text leaked so far, and the most a session may leak.
static LEAKED: AtomicUsize = AtomicUsize::new(0);
const LEAK_BUDGET: usize = 64 << 20;

static REGISTRY: RwLock<Vec<Installed>> = RwLock::new(Vec::new());

fn registry() -> std::sync::RwLockReadGuard<'static, Vec<Installed>> {
    REGISTRY.read().unwrap_or_else(|e| e.into_inner())
}

fn registry_mut() -> std::sync::RwLockWriteGuard<'static, Vec<Installed>> {
    REGISTRY.write().unwrap_or_else(|e| e.into_inner())
}

/// An installed language by its code (any case).
pub(super) fn lang(code: &str) -> Option<Lang> {
    let reg = registry();
    of(reg.iter().find(|l| l.code.eq_ignore_ascii_case(code.trim()))?)
}

/// The installed languages, in the order they were installed.
pub(super) fn all() -> Vec<Lang> {
    // One read guard for the whole walk: taking a second one per entry could block behind a
    // waiting writer and hang both threads.
    registry().iter().filter_map(of).collect()
}

fn of(l: &Installed) -> Option<Lang> {
    let lang = l.i18n.from_code(l.code)?;
    Some(Lang { lang, catalogs: Some(l.i18n) })
}

/// The installed language a locale tag (`it_IT.UTF-8`) matches, for following the system language.
/// A language whose code is the tag itself wins over one that only matches its parent
/// (`pt-pt` before `pt` for `pt_PT`), whatever the order they were installed in.
pub(super) fn match_tag(tag: &str) -> Option<Lang> {
    let reg = registry();
    let exact: String = tag.split(['.', '@']).next().unwrap_or("").trim().to_ascii_lowercase().replace('_', "-");
    if let Some(l) = reg.iter().find(|l| l.code.eq_ignore_ascii_case(&exact)) {
        return of(l);
    }
    reg.iter().find_map(|l| {
        let matched = l.i18n.match_tag(tag)?;
        (l.i18n.code(matched) == l.code).then_some(Lang { lang: matched, catalogs: Some(l.i18n) })
    })
}

/// The catalog text of an installed language, for the host to keep.
pub fn catalog_of(code: &str) -> Option<&'static str> {
    registry().iter().find(|l| l.code.eq_ignore_ascii_case(code)).map(|l| l.tsv)
}

/// Is this code an installed (not built-in) language?
pub fn is_installed(code: &str) -> bool {
    registry().iter().any(|l| l.code.eq_ignore_ascii_case(code.trim()))
}

/// Remove an installed language. `true` when there was one. A built-in language can't be removed.
pub fn remove(code: &str) -> bool {
    let mut reg = registry_mut();
    let before = reg.len();
    reg.retain(|l| !l.code.eq_ignore_ascii_case(code.trim()));
    reg.len() != before
}

/// Is this one of the languages built into the app (including English)?
fn is_builtin(code: &str) -> bool {
    LANGUAGES.iter().any(|l| l.eq_ignore_ascii_case(code)) || code.eq_ignore_ascii_case("en") || code.eq_ignore_ascii_case("pseudo")
}

// ---------------------------------------------------------------------------------------------
// Catalog text
// ---------------------------------------------------------------------------------------------

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            _ => return None,
        }
    }
    Some(out)
}

/// The `{name}` placeholders of a text, in order.
fn placeholders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once('{') {
        let Some((name, after)) = after.split_once('}') else { break };
        found.push(format!("{{{name}}}"));
        rest = after;
    }
    found
}

/// A stable id for a string: FNV-1a (64 bits) over its context and English text. It changes only
/// when the English text does, so a translation of an older version still lines up with the
/// strings that did not change, and an edited or corrupted row can be told from a good one.
pub fn id_of(context: &str, source: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in context.bytes().chain(std::iter::once(0)).chain(source.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Every (context, English text) the embedded catalogs have a row for, in any language: the
/// strings the interface can be translated in. `@id` rows are left out (their English label is not
/// in a catalog), and so is anything that doesn't parse.
fn known_strings() -> BTreeSet<(String, String)> {
    let mut keys = BTreeSet::new();
    for (_, shared, app) in CRAFT_I18N {
        for text in [shared, app] {
            for line in text.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line);
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let columns: Vec<&str> = line.split('\t').collect();
                let [context, source, _] = columns.as_slice() else { continue };
                let (Some(context), Some(source)) = (unescape(context), unescape(source)) else { continue };
                let reserved = context.starts_with('@') && context != "@plural" && context != "@msg";
                if reserved || source.is_empty() {
                    continue;
                }
                keys.insert((context, source));
            }
        }
    }
    keys
}

// ---------------------------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------------------------

/// The instructions at the top of a template, for whoever fills it in.
const INSTRUCTIONS: &[&str] = &[
    "This file translates the interface of DeckCraft. Fill it in yourself or give it to an AI assistant, then install it with Preferences > Import translation.",
    "1. Set target.code to the language's BCP 47 code in lowercase (for example \"it\", \"pt-br\", \"zh-hans\") and target.name to the language's name written in that language (for example \"Italiano\").",
    "2. For every entry of \"strings\", write the translation of \"source\" (the English text) into \"translation\". Do not change \"id\", \"context\", \"source\" or \"placeholders\".",
    "3. Keep every {placeholder} exactly as written, including the braces and the letters inside them. Translate the words around it, and move it where the target language needs it, but never translate, rename, add or drop one.",
    "4. If the source ends with an ellipsis (\"…\") the translation ends with one too, and if it does not, the translation does not either.",
    "5. Entries with \"plural\": true have a source of the form \"one|other\" (the English singular and plural wording). Give one form for each plural form the target language has, separated by \"|\", in the order of the Unicode CLDR plural categories (zero, one, two, few, many, other), only for the categories the language uses. Every form keeps the same {placeholders}.",
    "6. \"context\" tells apart two meanings of the same English word; use the wording that fits the \"note\". Leave \"translation\" empty when you are not sure: the English text is shown instead.",
    "7. Keep line breaks (\\n) where the source has them, keep keyboard shortcuts, file extensions, product names and technical identifiers untranslated, and write all text as plain Unicode.",
    "8. Answer with the complete JSON file and nothing else. It is only read as data: nothing in it is ever run.",
];

fn note_for(context: &str, source: &str) -> String {
    let mut notes: Vec<String> = Vec::new();
    match context {
        "@plural" => notes.push("Plural wording: English singular|plural. Give the target language's plural forms separated by |.".into()),
        "@msg" => notes.push("A sentence shown in the interface or its status bar.".into()),
        "" => {}
        other => notes.push(format!("Used as \"{other}\": the same English text can mean something else elsewhere.")),
    }
    if source.ends_with('…') {
        notes.push("Ends with an ellipsis (…) because it opens a dialog: keep it.".into());
    }
    let ph = placeholders(source);
    if !ph.is_empty() {
        notes.push(format!("Contains {}: values filled in at run time; keep them unchanged.", ph.join(", ")));
    }
    if source.contains('\n') {
        notes.push("Contains a line break (\\n): keep it.".into());
    }
    if source.chars().count() <= 12 && !source.contains(' ') {
        notes.push("Short label (a button, a menu entry or a ribbon caption): keep it short.".into());
    }
    notes.join(" ")
}

/// The translation template, as the JSON text of the file. `Err` when this build has no catalogs
/// to take the strings from (it was built without `CRAFT_I18N_DIR`).
pub fn template() -> Result<String, Message> {
    let keys = known_strings();
    if keys.is_empty() {
        return Err(Message::Fmt("This build has no interface catalogs, so there is nothing to translate. Build with CRAFT_I18N_DIR set.", vec![]));
    }
    let strings: Vec<Value> = keys
        .iter()
        .map(|(context, source)| {
            json!({
                "id": id_of(context, source),
                "context": context,
                "source": source,
                "plural": context == "@plural",
                "placeholders": placeholders(source),
                "note": note_for(context, source),
                "translation": "",
            })
        })
        .collect();
    let file = json!({
        "format": FORMAT,
        "version": VERSION,
        "app": "DeckCraft",
        "app_version": env!("CARGO_PKG_VERSION"),
        "target": { "code": "", "name": "" },
        "instructions": INSTRUCTIONS,
        "strings": strings,
    });
    serde_json::to_string_pretty(&file).map_err(|e| Message::Fmt("Could not write the template: {error}", vec![("error", e.to_string())]))
}

// ---------------------------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------------------------

/// What an import did, for the report shown to the person.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub code: String,
    pub name: String,
    /// Strings of the file that have a translation.
    pub translated: usize,
    /// Strings in the file.
    pub total: usize,
    /// This replaced a language of the same code that was already installed.
    pub replaced: bool,
    /// Things worth knowing that did not stop the install.
    pub warnings: Vec<Message>,
    /// The catalog text to keep for the next start ([`install_saved`]).
    pub catalog: String,
}

fn problem(template: &'static str, args: Vec<(&'static str, String)>) -> Message {
    Message::Fmt(template, args)
}

/// A short, single-line excerpt of `text` for messages.
fn excerpt(text: &str) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut short: String = flat.chars().take(40).collect();
    if flat.chars().count() > 40 {
        short.push('…');
    }
    short
}

/// Check `bytes` as a translation file and, if all of it is sound, install the language.
///
/// Nothing is installed unless there is no problem: the file's structure, its language code and
/// name, each string's id, and what craft-i18n requires of a catalog (the same `{placeholders}`,
/// the same trailing `…`, the right number of plural forms, no invisible characters). Strings left
/// empty are fine: they show in English, and the report says how many.
pub fn import(bytes: &[u8]) -> Result<Imported, Vec<Message>> {
    if bytes.len() > MAX_BYTES {
        return Err(vec![problem("The file is too large to be a translation (limit {limit} MB).", vec![("limit", (MAX_BYTES >> 20).to_string())])]);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| vec![problem("The file is not UTF-8 text.", vec![])])?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: Value = serde_json::from_str(text).map_err(|e| vec![problem("The file is not valid JSON: {error}", vec![("error", e.to_string())])])?;
    let Some(root) = root.as_object() else {
        return Err(vec![problem("The file is not a translation: its top level must be an object.", vec![])]);
    };
    if root.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(vec![problem("The file is not a DeckCraft translation (its \"format\" is not \"{format}\").", vec![("format", FORMAT.into())])]);
    }
    match root.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(newer) if newer > VERSION => {
            return Err(vec![problem(
                "The file is from a newer version of DeckCraft (format version {version}); update DeckCraft to read it.",
                vec![("version", newer.to_string())],
            )]);
        }
        _ => return Err(vec![problem("The file's \"version\" must be {version}.", vec![("version", VERSION.to_string())])]),
    }

    let mut problems: Vec<Message> = Vec::new();

    // The language.
    let target = root.get("target").and_then(Value::as_object);
    let code = target.and_then(|t| t.get("code")).and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase().replace('_', "-");
    let name = target.and_then(|t| t.get("name")).and_then(Value::as_str).unwrap_or("").trim().to_string();
    if code.is_empty() {
        problems.push(problem("target.code is empty: write the language's code, for example \"it\".", vec![]));
    } else if !well_formed_code(&code) {
        problems
            .push(problem("target.code \"{code}\" is not a language code (use letters like \"it\" or \"pt-br\").", vec![("code", excerpt(&code))]));
    } else if is_builtin(&code) {
        problems.push(problem("\"{code}\" is already built into DeckCraft and can't be replaced.", vec![("code", code.clone())]));
    }
    if name.is_empty() {
        problems.push(problem("target.name is empty: write the language's name in that language, for example \"Italiano\".", vec![]));
    } else if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        problems.push(problem("target.name must be a single line of at most {max} characters.", vec![("max", MAX_NAME.to_string())]));
    }

    // The strings.
    let Some(strings) = root.get("strings").and_then(Value::as_array) else {
        problems.push(problem("The file has no \"strings\" list.", vec![]));
        return Err(problems);
    };
    if strings.len() > MAX_STRINGS {
        problems.push(problem(
            "The file has {count} strings; the limit is {max}.",
            vec![("count", strings.len().to_string()), ("max", MAX_STRINGS.to_string())],
        ));
        return Err(problems);
    }

    struct Row {
        label: String,
        line: String,
    }
    let mut rows: Vec<Row> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut present: BTreeSet<(String, String)> = BTreeSet::new();
    let mut empty = 0usize;
    for (i, entry) in strings.iter().enumerate() {
        let n = (i + 1).to_string();
        let Some(entry) = entry.as_object() else {
            problems.push(problem("String {n}: must be an object.", vec![("n", n)]));
            continue;
        };
        let field = |key: &str| entry.get(key).and_then(Value::as_str);
        let (Some(source), Some(translation)) = (field("source"), field("translation")) else {
            problems.push(problem("String {n}: \"source\" and \"translation\" must both be text.", vec![("n", n)]));
            continue;
        };
        let context = field("context").unwrap_or("");
        let label = excerpt(source);
        if source.is_empty() || source.chars().count() > MAX_TEXT || translation.chars().count() > MAX_TEXT || context.chars().count() > 128 {
            problems.push(problem("\"{label}\": empty or too long (limit {max} characters).", vec![("label", label), ("max", MAX_TEXT.to_string())]));
            continue;
        }
        if context.starts_with('@') && context != "@plural" && context != "@msg" {
            problems.push(problem(
                "\"{label}\": the context \"{context}\" is not translatable here.",
                vec![("label", label), ("context", excerpt(context))],
            ));
            continue;
        }
        let id = id_of(context, source);
        if field("id") != Some(id.as_str()) {
            problems.push(problem("\"{label}\": its id does not match its context and source text; the file was edited or damaged. Do not change \"id\", \"context\" or \"source\".", vec![("label", label)]));
            continue;
        }
        if !seen.insert(id) {
            problems.push(problem("\"{label}\": listed twice.", vec![("label", label)]));
            continue;
        }
        present.insert((context.to_string(), source.to_string()));
        if translation.trim().is_empty() {
            empty += 1;
            continue;
        }
        rows.push(Row { label, line: format!("{}\t{}\t{}", escape(context), escape(source), escape(translation)) });
    }
    if problems.is_empty() && rows.is_empty() {
        problems.push(problem("No string has a translation yet: fill in \"translation\" in the file.", vec![]));
    }
    if !problems.is_empty() {
        return Err(capped(problems));
    }

    // The catalog: a header, the language's name, then the rows. Row N of the text is line N + 3.
    let mut catalog =
        format!("# Installed translation ({code}), imported from a DeckCraft translation file.\n@id\tlanguage.name\t{}\n", escape(&name));
    for row in &rows {
        catalog.push_str(&row.line);
        catalog.push('\n');
    }
    let total = strings.len();
    let (i18n, replaced, mut warnings) = build(&code, catalog.clone()).map_err(|errors| {
        capped(
            errors
                .into_iter()
                .map(|(line, error)| {
                    let label = line.checked_sub(3).and_then(|i| rows.get(i)).map_or_else(|| "?".to_string(), |r| r.label.clone());
                    problem("\"{label}\": {error}", vec![("label", label), ("error", error)])
                })
                .collect(),
        )
    })?;

    let known = known_strings();
    let unknown = present.difference(&known).count();
    let missing = if known.is_empty() { 0 } else { known.difference(&present).count() };
    if unknown > 0 && !known.is_empty() {
        warnings.push(problem(
            "{count} strings are not used by this version of DeckCraft and were kept but have no effect.",
            vec![("count", unknown.to_string())],
        ));
    }
    if missing > 0 {
        warnings
            .push(problem("{count} strings of this version are missing from the file and show in English.", vec![("count", missing.to_string())]));
    }
    if empty > 0 {
        warnings.push(problem("{count} strings have no translation yet and show in English.", vec![("count", empty.to_string())]));
    }
    register(&code, catalog.clone(), i18n)?;
    Ok(Imported { code, name, translated: rows.len(), total, replaced, warnings, catalog })
}

fn capped(mut problems: Vec<Message>) -> Vec<Message> {
    if problems.len() > MAX_PROBLEMS {
        let more = problems.len() - MAX_PROBLEMS;
        problems.truncate(MAX_PROBLEMS);
        problems.push(problem("…and {count} more problems.", vec![("count", more.to_string())]));
    }
    problems
}

/// Build the lookup for a catalog and check every row. `Err` lists `(line, problem)` for each row
/// craft-i18n would skip. The warnings are things that don't stop the install.
fn build(code: &str, catalog: String) -> Result<(&'static I18n, bool, Vec<Message>), Vec<(usize, String)>> {
    // craft-i18n reads `'static` text, so what is built here is leaked, also when it is refused.
    // A budget keeps a loop of bad imports from growing memory without bound.
    if LEAKED.fetch_add(catalog.len(), Ordering::Relaxed) > LEAK_BUDGET {
        return Err(vec![(0, "too many translation files were tried in this session; restart DeckCraft to try again".into())]);
    }
    let code: &'static str = Box::leak(code.to_string().into_boxed_str());
    let catalog: &'static str = Box::leak(catalog.into_boxed_str());
    let embedded: &'static craft_i18n::Embedded = Box::leak(Box::new([(code, "", catalog)]));
    let (i18n, setup) = I18n::new(embedded, &[code]);
    let mut warnings = Vec::new();
    for p in setup {
        // "no plural rules": the language works, with plurals in English.
        if p.contains("no plural rules") {
            warnings.push(problem("Plural forms of this language are not known to DeckCraft; counts show in English.", vec![]));
        } else {
            return Err(vec![(0, p)]);
        }
    }
    let found = i18n.check_all();
    if !found.is_empty() {
        return Err(found.iter().map(|p| split_problem(p)).collect());
    }
    let i18n: &'static I18n = Box::leak(Box::new(i18n));
    Ok((i18n, is_installed(code), warnings))
}

/// `de/app: line 5: placeholders differ…` → (5, `placeholders differ…`).
fn split_problem(problem: &str) -> (usize, String) {
    let Some((_, rest)) = problem.split_once(": line ") else { return (0, problem.to_string()) };
    let Some((n, message)) = rest.split_once(": ") else { return (0, rest.to_string()) };
    (n.trim().parse().unwrap_or(0), message.trim().to_string())
}

fn register(code: &str, catalog: String, i18n: &'static I18n) -> Result<(), Vec<Message>> {
    let mut reg = registry_mut();
    if !reg.iter().any(|l| l.code.eq_ignore_ascii_case(code)) && reg.len() >= MAX_LANGUAGES {
        return Err(vec![problem("At most {max} languages can be installed; remove one first.", vec![("max", MAX_LANGUAGES.to_string())])]);
    }
    reg.retain(|l| !l.code.eq_ignore_ascii_case(code));
    let code: &'static str = Box::leak(code.to_string().into_boxed_str());
    let tsv: &'static str = Box::leak(catalog.into_boxed_str());
    reg.push(Installed { code, tsv, i18n });
    Ok(())
}

/// Install a language kept from an earlier run (`catalog` is the text [`import`] returned). A
/// catalog that no longer passes (damaged on disk) is skipped with a warning in the log.
pub fn install_saved(code: &str, catalog: &str) -> bool {
    let code = code.trim().to_ascii_lowercase();
    if catalog.len() > MAX_BYTES || !well_formed_code(&code) || is_builtin(&code) {
        log::warn!("saved language {code:?} ignored: not a usable language");
        return false;
    }
    if !catalog.lines().any(|l| l.starts_with("@id\tlanguage.name\t")) {
        log::warn!("saved language {code:?} ignored: it has no name");
        return false;
    }
    match build(&code, catalog.to_string()) {
        Ok((i18n, _, _)) => register(&code, catalog.to_string(), i18n).is_ok(),
        Err(errors) => {
            log::warn!("saved language {code:?} ignored: {} problem(s), first: {:?}", errors.len(), errors.first());
            false
        }
    }
}

/// Counts for the Preferences list: how many strings of this build the language translates.
pub fn coverage(code: &str) -> Option<(usize, usize)> {
    let lang = lang(code)?;
    let known = known_strings();
    if known.is_empty() {
        return None;
    }
    let done = known.iter().filter(|(c, s)| lang.i18n().get(lang.lang, c, s).is_some()).count();
    Some((done, known.len()))
}

/// The strings with the English text as a map from id, for tests.
#[cfg(test)]
pub(crate) fn known_by_id() -> std::collections::BTreeMap<String, (String, String)> {
    known_strings().into_iter().map(|(c, s)| (id_of(&c, &s), (c, s))).collect()
}

#[cfg(test)]
mod tests;
