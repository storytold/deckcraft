//! Spelling squiggles: misspelt words on the current slide (shapes and table cells) and in the
//! speaker notes get a wavy underline. Checks use the host's job queue; without background lanes,
//! the queue runs on the UI thread within a bounded budget per pass. Marks appear only when all
//! paragraphs of the current text are checked. The word the caret is in isn't marked.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use craft::behavior::PartKey;
use craft::host::queue::{JobQueue, Priority, QueueOptions};
use craft::host::{Jobs, Wake};
use craft::theme::variant::Tone;
use craft::ui::canvas_controls::SpellingMarks;
use craft::ui::contract::{Role, Show, SubNode};
use craft::ui::primitives::FlagMark;
use craft::ui::runtime::access::{SubDecl, report_sub};
use craft::ui::runtime::env::with_env;
use deckcraft_engine::DocState;
use deckcraft_geom::Point;
use deckcraft_model::{Paragraph, ShapeId};

use super::grammar;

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

struct InlineBudget {
    deadline: f64,
    ran_job: bool,
}

impl InlineBudget {
    fn new(deadline: f64) -> Self {
        Self { deadline, ran_job: false }
    }

    fn frame() -> Self {
        Self::new(now_ms() + FRAME_BUDGET_MS)
    }
}

fn hash_of(v: &impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

fn default_lang(st: &DocState) -> String {
    for sl in &st.doc.slides {
        let mut found = None;
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            if found.is_none()
                && let Some(t) = &sh.text
            {
                found = t.paragraphs.iter().flat_map(|p| &p.runs).find_map(|r| r.props.lang.clone());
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
type SlideKey = (usize, u64, usize, u64);
type Underline = (Mark, Point, Point);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ProofJob {
    content: u64,
    // A cancelled running job keeps its queue key until it returns.
    grammar_epoch: Option<u64>,
}

#[derive(Default)]
struct GrammarMarks {
    segments: Vec<(Point, Point)>,
    count: usize,
}

#[derive(Clone, Copy, Hash)]
enum Check {
    Spelling,
    Grammar,
}

/// Checks paragraphs through the host and retains document-space spelling marks.
pub struct Squiggles {
    jobs: Arc<dyn Jobs>,
    wake: Wake,
    options: QueueOptions,
    queue: Option<JobQueue<ProofJob, Vec<(usize, usize)>>>,
    cache: HashMap<u64, Vec<(usize, usize)>>,
    user: Option<u64>,
    /// Check on the UI thread even where threads exist; set before the first update or notes check.
    pub force_inline: bool,
    /// Document-space underlines, independent of framework layout passes.
    lines: Vec<Underline>,
    // PLAN: plan error: removing Key must retain the document/revision/slide/dictionary identity of lines_for.
    lines_for: Option<SlideKey>,
    grammar_scope: Option<SlideKey>,
    grammar_epoch: u64,
    grammar_lines: Vec<Underline>,
    grammar_lines_for: Option<SlideKey>,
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
            self.grammar_lines.clear();
            self.grammar_lines_for = None;
            self.user = Some(user);
        }
        user
    }

    /// Retire old grammar work before either pane can spend the shared inline budget.
    pub(crate) fn sync_grammar_scope(&mut self, document: Option<&DocState>) {
        let scope = document
            .filter(|st| !self.disabled && st.selection.target == deckcraft_engine::Target::Slides)
            .map(|st| (Arc::as_ptr(&st.doc) as usize, st.revision, st.selection.slide, deckcraft_engine::spell::user_generation()));
        if self.grammar_scope == scope {
            return;
        }
        self.grammar_scope = scope;
        self.grammar_epoch = self.grammar_epoch.wrapping_add(1);
        if let Some(queue) = &self.queue {
            queue.reprioritize(|job, priority| job.grammar_epoch.is_none().then_some(priority));
        }
    }

    fn check(&mut self, paras: Vec<(Tag, Paragraph)>, lang: &str, kind: Check, budget: &mut InlineBudget) -> Option<Vec<Mark>> {
        let queue = self.queue.as_ref()?;
        while let Some(finished) = queue.try_recv() {
            self.cache.insert(finished.key.content, finished.result);
        }
        let grammar_epoch = match kind {
            Check::Spelling => None,
            Check::Grammar => Some(self.grammar_epoch),
        };
        let mut keys = Vec::with_capacity(paras.len());
        for (tag, p) in paras {
            let key = hash_of(&(kind, serde_json::to_string(&p.runs).unwrap_or_default(), lang));
            keys.push((tag, key));
            let job = ProofJob { content: key, grammar_epoch };
            if !self.cache.contains_key(&key) && !queue.contains(&job) {
                let lang = lang.to_owned();
                queue.submit(job, Priority::VISIBLE, move |_| match kind {
                    Check::Spelling => deckcraft_engine::spell::misspelt(&p, &lang, &[]).into_iter().map(|w| (w.start, w.end)).collect(),
                    Check::Grammar => grammar::ranges(&p, &lang),
                });
            }
        }
        if self.options.lanes == 0 {
            // Discovery can spend the whole frame budget. Still let a pending check run so
            // the queue makes progress, sharing that first job across spelling and grammar.
            while (!budget.ran_job || now_ms() < budget.deadline) && queue.run_inline(1) != 0 {
                budget.ran_job = true;
            }
        }
        while let Some(finished) = queue.try_recv() {
            self.cache.insert(finished.key.content, finished.result);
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
    fn update(&mut self, st: &DocState, budget: &mut InlineBudget) -> Vec<(Point, Point)> {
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
            let Some(ranges) = self.check(paras, &default_lang(st), Check::Spelling, budget) else { return vec![] };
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
        self.lines
            .iter()
            .filter(|((tag, a, b), _, _)| !under_caret(st, *tag, *a, *b))
            .filter(|((tag, a, b), _, _)| self.ignored.is_empty() || !word_of(st, *tag, *a, *b).is_some_and(|w| self.is_ignored(&w)))
            .map(|(_, a, b)| (*a, *b))
            .collect()
    }

    fn grammar_marks(&mut self, st: &DocState, enabled: bool, budget: &mut InlineBudget) -> GrammarMarks {
        self.sync_grammar_scope(enabled.then_some(st));
        let Some(key) = self.grammar_scope else { return GrammarMarks::default() };
        self.prepare();
        if self.grammar_lines_for != Some(key) {
            self.grammar_lines.clear();
            self.grammar_lines_for = None;
            let lang = default_lang(st);
            let paras = grammar::paragraphs(st, &lang);
            let Some(ranges) = self.check(paras, &lang, Check::Grammar, budget) else { return GrammarMarks::default() };
            for (tag, a, b) in ranges {
                let Tag::Shape { id, para } = tag else { continue };
                let lines = deckcraft_engine::cmd::text::range_underlines(st, id, &[(para, a, b)]);
                self.grammar_lines.extend(lines.into_iter().map(|(p, q)| ((tag, a, b), p, q)));
            }
            self.grammar_lines_for = Some(key);
        }
        let mut visible = HashSet::new();
        let segments = self
            .grammar_lines
            .iter()
            .filter(|((tag, start, end), _, _)| !under_caret(st, *tag, *start, *end))
            .map(|(mark, a, b)| {
                visible.insert(*mark);
                (*a, *b)
            })
            .collect();
        GrammarMarks { segments, count: visible.len() }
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
        let ranges = self.check(paras, lang, Check::Spelling, &mut InlineBudget::frame())?;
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
            let v = self.update(st, &mut InlineBudget::frame());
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

// Do not flag the range the user is currently typing in.
fn under_caret(st: &DocState, tag: Tag, start: usize, end: usize) -> bool {
    let Some(t) = st.selection.text.as_ref().filter(|t| !t.notes) else { return false };
    let (para, ch) = t.caret;
    if !(start..=end).contains(&ch) {
        return false;
    }
    match tag {
        Tag::Shape { id, para: p } => t.cell.is_none() && id == t.shape && p == para,
        Tag::Cell { id, row, col, para: p } => t.cell == Some((row, col)) && id == t.shape && p == para,
        Tag::Notes { .. } => false,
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

/// Shows spelling and grammar marks over the slide picture.
pub(crate) fn show_marks(app: &mut crate::SlideApp, ui: &mut egui::Ui, space: &craft::ui::canvas::CanvasSpace, canvas: egui::Id) {
    if app.anim_preview_active() {
        return;
    }
    let Some(st) = app.session.active() else { return };
    let mut budget = InlineBudget::frame();
    let spelling = app.squiggles.update(st, &mut budget);
    let _ = SpellingMarks::new(&spelling).show_at(ui, space.view.rect);
    let grammar = app.squiggles.grammar_marks(st, app.session.prefs.check_english_grammar, &mut budget);
    if !grammar.segments.is_empty() {
        let _ = with_env(
            ui,
            |env| {
                env.values.set(FlagMark::Straight);
            },
            |ui| SpellingMarks::new(&grammar.segments).tone(Tone::Accent).show_at(ui, space.view.rect),
        );
        if craft::ui::runtime::measure::active(ui.ctx()) {
            return;
        }
        let label = crate::i18n::tn(grammar.count as u64, "{n} grammar issue on this slide", "{n} grammar issues on this slide");
        let node = SubNode::new(PartKey::new("grammar summary").into(), Role::STATUS);
        report_sub(
            ui.ctx(),
            &SubDecl {
                owner: canvas,
                component: "Canvas",
                node: &node,
                rect: space.view.rect,
                enabled: true,
                focusable: false,
                clickable: false,
                active: false,
                face: None,
                label: &label,
                parent: canvas,
            },
        );
    }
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
            grammar_scope: None,
            grammar_epoch: 0,
            grammar_lines: vec![],
            grammar_lines_for: None,
            disabled: false,
            menu_word: None,
            notes_menu: None,
            ignored: vec![],
        }
    }
}

#[cfg(test)]
mod grammar_tests {
    use super::{Check, InlineBudget, Squiggles, Tag};
    use crate::Services;
    use crate::test_harness::{Framed, harness_framed};
    use craft::host::{AppInfo, Host, Wake};
    use deckcraft_engine::{Session, spell};
    use deckcraft_model::text::{Paragraph, RunProps, TextBody};
    use egui::accesskit::{Action, Role};
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn an_expired_frame_still_checks_one_pending_paragraph() {
        let host = Host::builder(AppInfo { id: "deckcraft", name: "DeckCraft", version: "test" }).build();
        let mut squiggles = Squiggles::new(host.jobs_shared().clone(), Wake::new(|| {}));
        squiggles.force_inline = true;
        squiggles.prepare();

        let paragraphs = || {
            vec![
                (Tag::Shape { id: deckcraft_model::ShapeId(1), para: 0 }, Paragraph::new("One , two.")),
                (Tag::Shape { id: deckcraft_model::ShapeId(1), para: 1 }, Paragraph::new("Three , four.")),
            ]
        };
        let mut budget = InlineBudget::new(f64::NEG_INFINITY);
        assert!(squiggles.check(paragraphs(), "en-US", Check::Grammar, &mut budget).is_none());
        assert_eq!(squiggles.cache.len(), 1);
        assert!(squiggles.check(paragraphs(), "en-US", Check::Grammar, &mut budget).is_none(), "a second check shares the same frame budget");
        assert_eq!(squiggles.cache.len(), 1);
        let mut next = InlineBudget::new(f64::NEG_INFINITY);
        let marks = squiggles.check(paragraphs(), "en-US", Check::Grammar, &mut next).expect("both jobs finished over two passes");
        assert_eq!(marks.len(), 2);
    }

    #[test]
    fn leaving_grammar_scope_cancels_only_obsolete_grammar_work() {
        let host = Host::builder(AppInfo { id: "deckcraft", name: "DeckCraft", version: "test" }).build();
        let mut squiggles = Squiggles::new(host.jobs_shared().clone(), Wake::new(|| {}));
        squiggles.force_inline = true;
        squiggles.prepare();
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        session.execute("slide.go", &json!({"index": 0})).unwrap();
        squiggles.sync_grammar_scope(session.active());

        let spelling = super::ProofJob { content: 10, grammar_epoch: None };
        let old_grammar = super::ProofJob { content: 20, grammar_epoch: Some(squiggles.grammar_epoch) };
        let queue = squiggles.queue.as_ref().unwrap();
        queue.submit(spelling, super::Priority::VISIBLE, |_| vec![(1, 2)]);
        queue.submit(old_grammar, super::Priority::VISIBLE, |_| vec![(2, 3)]);
        squiggles.sync_grammar_scope(session.active());
        assert!(squiggles.queue.as_ref().unwrap().contains(&old_grammar));

        session.execute("slide.go", &json!({"index": 1})).unwrap();
        squiggles.sync_grammar_scope(session.active());
        let new_grammar = super::ProofJob { content: old_grammar.content, grammar_epoch: Some(squiggles.grammar_epoch) };
        let queue = squiggles.queue.as_ref().unwrap();
        assert!(!queue.contains(&old_grammar));
        assert!(queue.contains(&spelling));
        assert!(old_grammar != new_grammar, "a previous running job cannot occupy the new slide's key");
        queue.submit(new_grammar, super::Priority::VISIBLE, |_| vec![(3, 4)]);

        squiggles.sync_grammar_scope(None);
        let queue = squiggles.queue.as_ref().unwrap();
        assert!(!queue.contains(&new_grammar));
        assert_eq!(queue.run_inline(2), 1);
        let result = queue.try_recv().expect("spelling still runs");
        assert!(result.key == spelling);
        assert_eq!(result.result, [(1, 2)]);
        assert!(queue.try_recv().is_none());
    }

    #[test]
    fn the_canvas_exposes_each_visible_grammar_issue_once_without_taking_focus() {
        let locale = "en-x-deck-grammar-summary";
        spell::install(locale, spell::Dictionary::parse(b"SET UTF-8\n", b"2\nOne\ntwo\n"));
        let mut session = Session::with_new();
        session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        session.execute("insert.textBox", &json!({"text": "One , two.", "rect": [100, 100, 400, 120]})).unwrap();
        let st = session.active_mut().unwrap();
        let shape = Arc::make_mut(&mut Arc::make_mut(&mut st.doc).slides[0]).shapes.last_mut().unwrap();
        shape.text.as_mut().unwrap().paragraphs[0].runs[0].props.lang = Some(locale.into());
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        session.execute("slide.go", &json!({"index": 0})).unwrap();

        let mut h = harness_framed(
            session,
            Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |app, ui| {
                app.squiggles.force_inline = true;
                app.logic(ui.ctx());
                app.ui(ui);
            },
        );
        let summary = "1 grammar issue on this slide";
        let has_summary = |h: &egui_kittest::Harness<'_, Framed>| h.query_by_role_and_label(Role::Status, summary).is_some();
        h.run_steps(3);
        assert!(!has_summary(&h), "grammar checking starts off");
        h.get_by_role_and_label(Role::Button, "Zoom In").focus();
        h.run_steps(2);
        let focus = h.ctx.memory(|m| m.focused()).expect("the zoom button has focus");

        h.state_mut().session.prefs.check_english_grammar = true;
        h.run_steps(6);
        let canvas = h.get_by_role_and_label(Role::Canvas, "Slide canvas");
        let status = canvas.get_by_role_and_label(Role::Status, summary);
        let node = status.accesskit_node();
        assert!(!node.data().supports_action(Action::Focus));
        assert!(!node.data().supports_action(Action::Click));
        assert_eq!(h.ctx.memory(|m| m.focused()), Some(focus));

        // A wrapped range can contribute more than one painted segment to the same issue.
        let segment = h.state().squiggles.grammar_lines[0];
        h.state_mut().squiggles.grammar_lines.push(segment);
        h.run_steps(2);
        assert!(has_summary(&h));
        assert!(h.query_by_role_and_label(Role::Status, "2 grammar issues on this slide").is_none());
        assert_eq!(h.ctx.memory(|m| m.focused()), Some(focus));

        h.state_mut().session.execute("slide.go", &json!({"index": 1})).unwrap();
        h.run_steps(3);
        assert!(!has_summary(&h), "an empty slide has no grammar summary");
        h.state_mut().session.execute("slide.go", &json!({"index": 0})).unwrap();
        h.run_steps(5);
        assert!(has_summary(&h));
        h.state_mut().session.prefs.check_english_grammar = false;
        h.run_steps(2);
        assert!(!has_summary(&h));
    }

    #[test]
    fn english_grammar_marks_toggle_without_touching_spelling_or_the_deck() {
        let locale = "en-x-deck2939";
        spell::install(locale, spell::Dictionary::parse(b"SET UTF-8\n", "2\nRésumé\nslide\n".as_bytes()));
        let mut session = Session::with_new();
        session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        session.execute("insert.textBox", &json!({"text": "Résumé , sldie.", "rect": [100, 100, 400, 120]})).unwrap();
        let st = session.active_mut().unwrap();
        let shape = Arc::make_mut(&mut Arc::make_mut(&mut st.doc).slides[0]).shapes.last_mut().unwrap();
        let id = shape.id;
        let mut text = TextBody::from_text("Résumé , sldie.\nRésumé, slide.\nRésumé , slide.\nRésumé , slide.");
        for p in &mut text.paragraphs {
            p.runs[0].props = RunProps { lang: Some(locale.into()), ..Default::default() };
        }
        text.paragraphs[2].runs[0].props.no_proof = Some(true);
        text.paragraphs[3].runs[0].props.lang = Some("fr-FR".into());
        shape.text = Some(text);
        let mut h = harness_framed(
            session,
            Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |app, ui| {
                app.squiggles.force_inline = true;
                app.logic(ui.ctx());
                app.ui(ui);
            },
        );
        let snapshot = h.state().session.active().unwrap().clone();
        let app = h.state_mut();
        assert_eq!(app.squiggles.options.lanes, 0, "the first canvas frame uses the inline queue");
        let eligible = super::grammar::paragraphs(&snapshot, locale);
        assert_eq!(eligible.iter().map(|(tag, _)| *tag).collect::<Vec<_>>(), [Tag::Shape { id, para: 0 }, Tag::Shape { id, para: 1 }]);
        assert_eq!(super::grammar::ranges(&eligible[0].1, locale), [(6, 8)]);
        assert!(super::grammar::ranges(&eligible[1].1, locale).is_empty());
        let inline = || InlineBudget::new(f64::INFINITY);

        let typing_marks = app.squiggles.settle(&snapshot);
        let spelling = deckcraft_engine::cmd::text::range_underlines(&snapshot, id, &[(0, 9, 14)]);
        let grammar = deckcraft_engine::cmd::text::range_underlines(&snapshot, id, &[(0, 6, 8)]);
        assert!(!spelling.is_empty() && !grammar.is_empty());
        let first_spelling: Vec<_> =
            app.squiggles.lines.iter().filter_map(|((tag, _, _), a, b)| (*tag == Tag::Shape { id, para: 0 }).then_some((*a, *b))).collect();
        assert_eq!(first_spelling, spelling);
        assert!(!app.session.prefs.check_english_grammar);
        assert!(app.squiggles.grammar_marks(&snapshot, false, &mut inline()).segments.is_empty());
        assert!(app.squiggles.grammar_lines_for.is_none());

        app.session.prefs.check_english_grammar = true;
        assert_eq!(app.squiggles.grammar_marks(&snapshot, true, &mut inline()).segments, grammar);
        app.session.prefs.check_english_grammar = false;
        assert!(app.squiggles.grammar_marks(&snapshot, false, &mut inline()).segments.is_empty());
        assert_eq!(app.squiggles.settle(&snapshot), typing_marks);
        assert_eq!(app.squiggles.grammar_marks(&snapshot, true, &mut inline()).segments, grammar);

        // A newer document cannot reuse the previous grammar range.
        let mut edited = snapshot.clone();
        let shape = Arc::make_mut(&mut Arc::make_mut(&mut edited.doc).slides[0]).shapes.last_mut().unwrap();
        shape.text.as_mut().unwrap().paragraphs[0].runs[0].text = "Résumé, sldie.".into();
        edited.revision += 1;
        assert!(app.squiggles.grammar_marks(&edited, true, &mut inline()).segments.is_empty());

        let after = app.session.active().unwrap();
        assert!(Arc::ptr_eq(&after.doc, &snapshot.doc));
        assert_eq!(after.selection, snapshot.selection);
        assert_eq!(after.revision, snapshot.revision);
        assert_eq!((after.history.undo.len(), after.history.redo.len()), (snapshot.history.undo.len(), snapshot.history.redo.len()));
    }
}
