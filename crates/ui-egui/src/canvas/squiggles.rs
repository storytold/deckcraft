//! Spelling squiggles: misspelt words on the current slide (shapes and table cells) and in the
//! speaker notes get a wavy underline. Checks use the host's job queue; without background lanes,
//! the queue runs on the UI thread within a bounded budget per pass. Marks appear only when all
//! paragraphs of the current text are checked. The word the caret is in isn't marked.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use craft::host::queue::{JobQueue, Priority, QueueOptions};
use craft::host::{Jobs, Wake};
use craft::ui::canvas_controls::SpellingMarks;
use craft::ui::contract::Show;
use deckcraft_engine::DocState;
use deckcraft_geom::Point;
use deckcraft_model::{Paragraph, ShapeId};

/// Milliseconds of checking per pass on the UI thread (the web build).
pub const FRAME_BUDGET_MS: f64 = 4.0;

/// Where a checked paragraph is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    Shape {
        id: ShapeId,
        para: usize,
    },
    Cell {
        id: ShapeId,
        row: usize,
        col: usize,
        para: usize,
    },
    /// A line of the notes, starting at character `start` of the notes text.
    Notes {
        start: usize,
    },
}

fn now_ms() -> f64 {
    craft::platform::clock::monotonic_ms()
}

fn hash_of(v: &impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// Default spell-check language for untagged runs: the first run with a non-RTL language tag,
/// else US English. Auto-tagging typed Hebrew/Arabic with `he-IL`/`ar-SA` must not switch the
/// deck-wide default for untagged Latin runs (#3174).
fn default_lang(st: &DocState) -> String {
    for sl in &st.doc.slides {
        let mut found = None;
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            if found.is_none()
                && let Some(t) = &sh.text
            {
                found = t
                    .paragraphs
                    .iter()
                    .flat_map(|p| &p.runs)
                    .find_map(|r| r.props.lang.as_deref().filter(|l| !deckcraft_model::bidi::is_rtl_lang(l)).map(str::to_owned));
            }
        });
        if let Some(l) = found {
            return l;
        }
    }
    "en-US".into()
}

/// A word under a squiggle: `(tag, start, end)`.
type Mark = (Tag, usize, usize);

/// Checks paragraphs through the host and retains document-space spelling marks.
pub struct Squiggles {
    jobs: Arc<dyn Jobs>,
    wake: Wake,
    options: QueueOptions,
    queue: Option<JobQueue<u64, Vec<(usize, usize)>>>,
    cache: HashMap<u64, Vec<(usize, usize)>>,
    user: Option<u64>,
    /// Check on the UI thread even where threads exist; set before the first update or notes check.
    pub force_inline: bool,
    /// Document-space underlines, independent of framework layout passes.
    lines: Vec<(Mark, Point, Point)>,
    // PLAN: plan error: removing Key must retain the document/revision/slide/dictionary identity of lines_for.
    lines_for: Option<(usize, u64, usize, u64)>,
    /// Off (tests or the setting).
    pub disabled: bool,
    /// The misspelt word a context menu is open on.
    pub menu_word: Option<MenuWord>,
    /// The same for the notes pane (`Tag::Notes`, `start` in the line).
    pub notes_menu: Option<MenuWord>,
    /// Words skipped with Ignore All this session (lower-case).
    ignored: Vec<String>,
}

/// A misspelt word under the pointer, with corrections.
#[derive(Clone, Debug)]
pub struct MenuWord {
    pub tag: Tag,
    pub start: usize,
    pub word: String,
    pub suggestions: Vec<String>,
    /// A repeated word: Delete Repeated Word removes characters `from..start + word`.
    pub delete_from: Option<usize>,
}

/// Proofing languages offered by Review › Language: (name, tag).
pub const LANGS: &[(&str, &str)] = &[
    ("English (United States)", "en-US"),
    ("English (United Kingdom)", "en-GB"),
    ("English (Australia)", "en-AU"),
    ("English (Canada)", "en-CA"),
    ("Español (España)", "es-ES"),
    ("Español (México)", "es-MX"),
    ("Français (France)", "fr-FR"),
    ("Français (Canada)", "fr-CA"),
    ("Deutsch (Deutschland)", "de-DE"),
    ("Deutsch (Schweiz)", "de-CH"),
    ("Italiano", "it-IT"),
    ("Nederlands", "nl-NL"),
    ("Português (Brasil)", "pt-BR"),
    ("Português (Portugal)", "pt-PT"),
    ("Polski", "pl-PL"),
    ("Svenska", "sv-SE"),
    ("Dansk", "da-DK"),
    ("Norsk bokmål", "nb-NO"),
    ("Suomi", "fi-FI"),
    ("Čeština", "cs-CZ"),
    ("Українська", "uk-UA"),
    ("Русский", "ru-RU"),
    ("Беларуская", "be-BY"),
    ("Српски (ћирилица)", "sr-Cyrl-RS"),
    ("Srpski (latinica)", "sr-Latn-RS"),
    ("Türkçe", "tr-TR"),
    ("Ελληνικά", "el-GR"),
    ("日本語", "ja-JP"),
    ("中文(中国)", "zh-CN"),
    ("한국어", "ko-KR"),
    ("العربية", "ar-SA"),
    ("עברית", "he-IL"),
];

/// The display name of a language tag (the tag itself when it isn't in [`LANGS`]).
pub fn lang_name(tag: &str) -> String {
    LANGS.iter().find(|(_, t)| t.eq_ignore_ascii_case(tag)).map_or_else(|| tag.to_string(), |(n, _)| n.to_string())
}

/// A language name the current interface fonts can actually draw: the native name when every
/// character has a glyph, otherwise the tag. On a machine without a Korean, Chinese or Hebrew
/// face, egui 0.37's strict missing-glyph policy would abort the frame instead of drawing boxes,
/// so state the fallback explicitly (and never skip the row).
pub fn display_lang_name(ctx: &egui::Context, tag: &str) -> String {
    let name = lang_name(tag);
    if ctx.fonts_mut(|f| f.has_glyphs(&egui::FontId::proportional(13.0), &name)) { name } else { tag.to_string() }
}

/// The flagged word (misspelt or repeated) of `pp` starting at `start`, with what the menu offers.
pub fn menu_word(pp: &Paragraph, default: &str, tag: Tag, start: usize) -> Option<MenuWord> {
    let w = deckcraft_engine::spell::misspelt(pp, default, &[]).into_iter().find(|w| w.start == start)?;
    let suggestions =
        if w.repeated.is_some() { vec![] } else { deckcraft_engine::spell::dictionary(&w.lang).map(|d| d.suggest(&w.text, 5)).unwrap_or_default() };
    Some(MenuWord { tag, start, word: w.text, suggestions, delete_from: w.repeated })
}

impl Squiggles {
    fn prepare(&mut self) -> u64 {
        let user = deckcraft_engine::spell::user_generation();
        if self.queue.is_none() || self.user != Some(user) {
            if self.queue.is_none() && self.force_inline {
                self.options.lanes = 0;
            }
            // Drop before draining: even a finished same-key result belongs to its dictionary.
            self.queue = None;
            self.queue = Some(JobQueue::new(self.jobs.clone(), self.wake.clone(), self.options.clone()));
            self.cache.clear();
            self.lines.clear();
            self.lines_for = None;
            self.user = Some(user);
        }
        user
    }

    fn check(&mut self, paras: Vec<(Tag, Paragraph)>, lang: &str) -> Option<Vec<Mark>> {
        let queue = self.queue.as_ref()?;
        while let Some(finished) = queue.try_recv() {
            self.cache.insert(finished.key, finished.result);
        }
        let mut keys = Vec::with_capacity(paras.len());
        for (tag, p) in paras {
            let key = hash_of(&(serde_json::to_string(&p.runs).unwrap_or_default(), lang));
            keys.push((tag, key));
            if !self.cache.contains_key(&key) && !queue.contains(&key) {
                let lang = lang.to_owned();
                queue.submit(key, Priority::VISIBLE, move |_| {
                    deckcraft_engine::spell::misspelt(&p, &lang, &[]).into_iter().map(|w| (w.start, w.end)).collect()
                });
            }
        }
        if self.options.lanes == 0 {
            let started = now_ms();
            while now_ms() - started < FRAME_BUDGET_MS && queue.run_inline(1) != 0 {}
        }
        while let Some(finished) = queue.try_recv() {
            self.cache.insert(finished.key, finished.result);
        }
        let mut ranges = vec![];
        // A shared paragraph key still has one tag per occurrence, in document order.
        for (tag, key) in keys {
            ranges.extend(self.cache.get(&key)?.iter().map(|&(a, b)| (tag, a, b)));
        }
        if self.cache.len() > 20_000 {
            self.cache.clear();
        }
        Some(ranges)
    }

    fn is_ignored(&self, word: &str) -> bool {
        !self.ignored.is_empty() && self.ignored.contains(&word.to_lowercase())
    }

    /// Ask for a check of the current slide if it changed, take in finished checks, and return the
    /// underlines to draw (slide coordinates).
    pub fn update(&mut self, st: &DocState) -> Vec<(Point, Point)> {
        if self.disabled {
            return vec![];
        }
        let user = self.prepare();
        let key = (Arc::as_ptr(&st.doc) as usize, st.revision, st.selection.slide, user);
        if self.lines_for != Some(key) {
            self.lines.clear();
            self.lines_for = None;
            let mut paras = vec![];
            if let Some(sl) = st.doc.slides.get(st.selection.slide) {
                deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                    if let Some(t) = &sh.text {
                        for (i, p) in t.paragraphs.iter().enumerate() {
                            paras.push((Tag::Shape { id: sh.id, para: i }, p.clone()));
                        }
                    }
                    if let deckcraft_model::ShapeKind::Table(tb) = &sh.kind {
                        for (r, row) in tb.rows.iter().enumerate() {
                            for (c, cell) in row.cells.iter().enumerate() {
                                if cell.is_covered() {
                                    continue;
                                }
                                for (i, p) in cell.text.paragraphs.iter().enumerate() {
                                    paras.push((Tag::Cell { id: sh.id, row: r, col: c, para: i }, p.clone()));
                                }
                            }
                        }
                    }
                });
            }
            let Some(ranges) = self.check(paras, &default_lang(st)) else { return vec![] };
            for (tag, a, b) in ranges {
                let under = match tag {
                    Tag::Shape { id, para } => deckcraft_engine::cmd::text::range_underlines(st, id, &[(para, a, b)]),
                    Tag::Cell { id, row, col, para } => deckcraft_engine::cmd::text::cell_range_underlines(st, id, row, col, &[(para, a, b)]),
                    Tag::Notes { .. } => vec![],
                };
                self.lines.extend(under.into_iter().map(|(p, q)| ((tag, a, b), p, q)));
            }
            self.lines_for = Some(key);
        }
        // Not under the word the caret is in.
        let typing = st.selection.text.as_ref().filter(|t| !t.notes).map(|t| (t.shape, t.cell, t.caret));
        let under_caret = |tag: &Tag, a: usize, b: usize| {
            typing.is_some_and(|(s, cell, (cp, cc))| {
                let here = match *tag {
                    Tag::Shape { id, para } => cell.is_none() && id == s && para == cp,
                    Tag::Cell { id, row, col, para } => cell == Some((row, col)) && id == s && para == cp,
                    Tag::Notes { .. } => false,
                };
                here && cc >= a && cc <= b
            })
        };
        self.lines
            .iter()
            .filter(|((tag, a, b), _, _)| !under_caret(tag, *a, *b))
            .filter(|((tag, a, b), _, _)| self.ignored.is_empty() || !word_of(st, *tag, *a, *b).is_some_and(|w| self.is_ignored(&w)))
            .map(|(_, a, b)| (*a, *b))
            .collect()
    }

    /// The misspelt character ranges of the notes text being shown (`caret` is the cursor's
    /// character index, whose word isn't marked); empty until the check is in.
    pub fn notes(&mut self, text: &str, lang: &str, caret: Option<usize>) -> Vec<(usize, usize)> {
        self.checked_notes(text, lang, caret).unwrap_or_default()
    }

    fn checked_notes(&mut self, text: &str, lang: &str, caret: Option<usize>) -> Option<Vec<(usize, usize)>> {
        if self.disabled {
            return Some(vec![]);
        }
        self.prepare();
        let mut paras = vec![];
        let mut start = 0;
        for line in text.split('\n') {
            paras.push((Tag::Notes { start }, Paragraph::new(line)));
            start += line.chars().count() + 1;
        }
        let ranges = self.check(paras, lang)?;
        let chars: Vec<char> = text.chars().collect();
        Some(
            ranges
                .iter()
                .filter_map(|&(tag, a, b)| match tag {
                    Tag::Notes { start } => Some((start + a, start + b)),
                    _ => None,
                })
                .filter(|(a, b)| !caret.is_some_and(|c| c >= *a && c <= *b))
                .filter(|(a, b)| {
                    self.ignored.is_empty() || !self.is_ignored(&chars.get(*a..*b).map(|c| c.iter().collect::<String>()).unwrap_or_default())
                })
                .collect(),
        )
    }

    /// Skip `word` everywhere for the rest of the session.
    pub fn ignore(&mut self, word: &str) {
        self.ignored.push(word.to_lowercase());
    }

    /// The squiggled word at slide point `p` (within `tol` points of its underline).
    pub fn word_at(&self, st: &DocState, p: Point, tol: f64) -> Option<MenuWord> {
        let ((tag, start, end), _, _) = *self.lines.iter().find(|(_, a, b)| {
            let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
            // From the line's top (a word is about a line high above its underline) to just below it.
            p.x >= x0 - tol && p.x <= x1 + tol && p.y <= a.y.max(b.y) + tol && p.y >= a.y.min(b.y) - 24.0
        })?;
        let _ = end;
        menu_word(&paragraph_of(st, tag)?, &default_lang(st), tag, start)
    }

    /// Wait (tests) until the slide's check for `st` is in.
    pub fn settle(&mut self, st: &DocState) -> Vec<(Point, Point)> {
        for _ in 0..2000 {
            let v = self.update(st);
            if self.disabled || self.lines_for.is_some() {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        vec![]
    }

    /// Wait (tests) until the notes check for `text` is in.
    pub fn settle_notes(&mut self, text: &str, lang: &str) -> Vec<(usize, usize)> {
        for _ in 0..2000 {
            if let Some(v) = self.checked_notes(text, lang, None) {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        vec![]
    }
}

fn paragraph_of(st: &DocState, tag: Tag) -> Option<Paragraph> {
    let sl = st.doc.slides.get(st.selection.slide)?;
    match tag {
        Tag::Shape { id, para } => deckcraft_model::find_shape(&sl.shapes, id)?.text.as_ref()?.paragraphs.get(para).cloned(),
        Tag::Cell { id, row, col, para } => match &deckcraft_model::find_shape(&sl.shapes, id)?.kind {
            deckcraft_model::ShapeKind::Table(tb) => tb.cell(row, col)?.text.paragraphs.get(para).cloned(),
            _ => None,
        },
        Tag::Notes { .. } => None,
    }
}

fn word_of(st: &DocState, tag: Tag, a: usize, b: usize) -> Option<String> {
    Some(paragraph_of(st, tag)?.text().chars().skip(a).take(b - a).collect())
}

/// Shows spelling marks over the slide picture through the canvas environment's flag style.
pub(crate) fn show_marks(app: &mut crate::SlideApp, ui: &mut egui::Ui, space: &craft::ui::canvas::CanvasSpace) {
    if app.anim_preview_active() {
        return;
    }
    let Some(st) = app.session.active() else { return };
    let lines = app.squiggles.update(st);
    let _ = SpellingMarks::new(&lines).show_at(ui, space.view.rect);
}

impl Squiggles {
    /// Retains host services and builds the queue lazily so callers can choose inline checking.
    pub(crate) fn new(jobs: Arc<dyn Jobs>, wake: Wake) -> Squiggles {
        Self {
            jobs,
            wake,
            options: QueueOptions { lanes: QueueOptions::default_lanes().min(1), name: "deckcraft-spelling", ..QueueOptions::default() },
            queue: None,
            cache: HashMap::new(),
            user: None,
            force_inline: false,
            lines: vec![],
            lines_for: None,
            disabled: false,
            menu_word: None,
            notes_menu: None,
            ignored: vec![],
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use deckcraft_engine::Session;
    use serde_json::json;

    use super::default_lang;

    #[test]
    fn default_lang_skips_rtl_tags() {
        let mut s = Session::with_new();
        let id = s.execute("insert.textBox", &json!({"rect": [10, 10, 400, 100], "text": ""})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.execute("text.insert", &json!({"text": "שלום "})).unwrap();
        s.execute("text.insert", &json!({"text": "Hello"})).unwrap();
        assert_eq!(default_lang(s.doc().unwrap()), "en-US");
    }
}
