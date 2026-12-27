//! Home › Editing: Find and Replace across slide text, table cells and speaker notes.

use std::sync::Arc;

use deckcraft_model::text::RunKind;
use deckcraft_model::{Paragraph, Shape, ShapeKind, Slide, TextBody};
use serde_json::{Value, json};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use super::{CommandSpec, bad, bool_or, cmd, has_doc, str_param};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "text.find",
            "Find",
            ["Home", "Editing"],
            None,
            "{text, matchCase?: bool, wholeWords?: bool} → [{slide, shape (null = notes), cell?: [row, col], para, start, end}] (char offsets in the paragraph)",
            has_doc,
            find
        ),
        cmd!(
            "text.replace",
            "Replace",
            ["Home", "Editing"],
            None,
            "{text, with, matchCase?, wholeWords?, scope?: body|titles|notes|all (body: text in non-title placeholders, text boxes, shapes and tables; titles: title placeholders; notes: the notes; default all), at?: a text.find match (omitted/null: replace all)} → {replaced, slides: the indices of the slides that changed}. A non-null at must be a valid complete location (shape is required; null means speaker notes); malformed or partial targets are refused before any edit.",
            has_doc,
            replace
        ),
    ]
}

/// Where a text body lives on a slide.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Loc {
    shape: Option<u64>,
    cell: Option<(usize, usize)>,
}

/// What kind of text a body is, for `text.replace`'s `scope`: a title placeholder's, the notes',
/// or any other (body placeholders, text boxes, shapes, table cells).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Scope {
    Titles,
    Body,
    Notes,
}

impl Scope {
    /// `scope: body|titles|notes|all`; `None` is all.
    fn from(p: &Value, cmd: &str) -> Result<Option<Self>> {
        Ok(match str_param(p, "scope") {
            None | Some("all") => None,
            Some("body") => Some(Scope::Body),
            Some("titles") | Some("title") => Some(Scope::Titles),
            Some("notes") => Some(Scope::Notes),
            Some(other) => return Err(bad(cmd, format!("`scope` is `{other}`; it takes body|titles|notes|all"))),
        })
    }
}

/// Visit every text body on a slide: shapes depth-first (groups, table cells), then the notes.
fn bodies(slide: &mut Slide, f: &mut dyn FnMut(Loc, Scope, &mut TextBody)) {
    fn rec(shapes: &mut [Shape], depth: usize, f: &mut dyn FnMut(Loc, Scope, &mut TextBody)) {
        if depth > 64 {
            return;
        }
        for sh in shapes {
            let id = Some(u64::from(sh.id.0));
            let scope = if sh.ph_type().is_some_and(deckcraft_model::PhType::is_title) { Scope::Titles } else { Scope::Body };
            if let Some(t) = &mut sh.text {
                f(Loc { shape: id, cell: None }, scope, t);
            }
            match &mut sh.kind {
                ShapeKind::Table(t) => {
                    for (r, row) in t.rows.iter_mut().enumerate() {
                        for (c, cell) in row.cells.iter_mut().enumerate() {
                            f(Loc { shape: id, cell: Some((r, c)) }, Scope::Body, &mut cell.text);
                        }
                    }
                }
                ShapeKind::Group { children, .. } => rec(children, depth + 1, f),
                _ => {}
            }
        }
    }
    rec(&mut slide.shapes, 0, f);
    f(Loc { shape: None, cell: None }, Scope::Notes, &mut slide.notes);
}

struct Opts {
    pat: Vec<char>,
    case: bool,
    whole: bool,
}

impl Opts {
    fn from(p: &Value, cmd: &str) -> Result<Self> {
        let pat: Vec<char> = str_param(p, "text").unwrap_or("").chars().collect();
        if pat.is_empty() {
            return Err(bad(cmd, "missing `text`"));
        }
        Ok(Opts { pat, case: bool_or(p, "matchCase", false), whole: bool_or(p, "wholeWords", false) })
    }
    fn eq(&self, a: char, b: char) -> bool {
        a == b || (!self.case && a.to_lowercase().eq(b.to_lowercase()))
    }
    /// Non-overlapping matches as char ranges.
    fn matches(&self, text: &[char]) -> Vec<(usize, usize)> {
        let n = self.pat.len();
        let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_' || c.general_category_group() == GeneralCategoryGroup::Mark);
        let mut out = vec![];
        let mut i = 0;
        while i + n <= text.len() {
            let hit = text[i..i + n].iter().zip(&self.pat).all(|(a, b)| self.eq(*a, *b))
                && (!self.whole || (!word(i.checked_sub(1).and_then(|j| text.get(j))) && !word(text.get(i + n))));
            if hit {
                out.push((i, i + n));
                i += n;
            } else {
                i += 1;
            }
        }
        out
    }
}

fn para_chars(p: &Paragraph) -> Vec<char> {
    p.runs.iter().flat_map(|r| r.content().chars()).collect()
}

/// Matches that lie wholly in plain text runs (never inside a field, equation or break).
fn para_matches(p: &Paragraph, o: &Opts) -> Vec<(usize, usize)> {
    let mut spans = vec![];
    let mut off = 0;
    for r in &p.runs {
        let n = r.char_len();
        spans.push((off, off + n, matches!(r.kind, RunKind::Text)));
        off += n;
    }
    o.matches(&para_chars(p)).into_iter().filter(|&(a, b)| spans.iter().all(|&(s, e, text)| text || e <= a || s >= b || s == e)).collect()
}

/// Replace chars `a..b` of the paragraph; the replacement takes the first run's formatting.
fn splice(p: &mut Paragraph, a: usize, b: usize, with: &str) {
    let mut off = 0;
    let mut placed = false;
    for r in &mut p.runs {
        let chars: Vec<char> = r.content().chars().collect();
        let (s, e) = (off, off + chars.len());
        off = e;
        if e <= a || s >= b {
            continue;
        }
        let keep_head: String = chars[..a.saturating_sub(s)].iter().collect();
        let keep_tail: String = chars[b.saturating_sub(s).min(chars.len())..].iter().collect();
        r.text = if placed { keep_tail } else { format!("{keep_head}{with}{keep_tail}") };
        placed = true;
    }
    if p.runs.len() > 1 {
        p.runs.retain(|r| !(r.text.is_empty() && matches!(r.kind, RunKind::Text)));
    }
}

fn find(s: &mut Session, p: &Value) -> Result<Value> {
    let o = Opts::from(p, "text.find")?;
    let st = s.doc()?;
    let mut out = vec![];
    for (i, sl) in st.doc.slides.iter().enumerate() {
        let mut sl = (**sl).clone();
        bodies(&mut sl, &mut |loc, _, t| {
            for (pi, para) in t.paragraphs.iter().enumerate() {
                for (a, b) in para_matches(para, &o) {
                    out.push(json!({"slide": i, "shape": loc.shape, "cell": loc.cell.map(|(r, c)| [r, c]), "para": pi, "start": a, "end": b}));
                }
            }
        });
    }
    Ok(Value::Array(out))
}

#[derive(Clone, Copy)]
struct Target {
    slide: usize,
    loc: Loc,
    para: usize,
    start: usize,
    end: Option<usize>,
}

impl Target {
    fn from(p: &Value) -> Result<Option<Self>> {
        let Some(v) = p.get("at").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        if !v.is_object() {
            return Err(bad("text.replace", "`at` must be an object or null"));
        }
        let index = |value: Option<&Value>, key: &str| {
            value
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| bad("text.replace", format!("`at.{key}` must be a nonnegative integer index")))
        };
        let shape = match v.get("shape") {
            None => return Err(bad("text.replace", "`at.shape` is required; use null for speaker notes")),
            Some(Value::Null) => None,
            Some(value) => Some(
                value.as_u64().filter(|id| u32::try_from(*id).is_ok()).ok_or_else(|| bad("text.replace", "`at.shape` must be a shape ID or null"))?,
            ),
        };
        let cell = match v.get("cell") {
            None | Some(Value::Null) => None,
            Some(Value::Array(c)) if c.len() == 2 => Some((index(c.first(), "cell[0]")?, index(c.get(1), "cell[1]")?)),
            Some(_) => return Err(bad("text.replace", "`at.cell` must contain exactly two integer indices or be null")),
        };
        if cell.is_some() && shape.is_none() {
            return Err(bad("text.replace", "`at.cell` requires a shape ID"));
        }
        let start = index(v.get("start"), "start")?;
        let end = v.get("end").map(|value| index(Some(value), "end")).transpose()?;
        if end.is_some_and(|end| end < start) {
            return Err(bad("text.replace", "`at.end` must not precede `at.start`"));
        }
        Ok(Some(Self { slide: index(v.get("slide"), "slide")?, loc: Loc { shape, cell }, para: index(v.get("para"), "para")?, start, end }))
    }
}

fn replace(s: &mut Session, p: &Value) -> Result<Value> {
    let o = Opts::from(p, "text.replace")?;
    let with = str_param(p, "with").unwrap_or("").to_string();
    let at = Target::from(p)?;
    let scope = Scope::from(p, "text.replace")?;
    let (count, slides) = s.edit(|doc, _| {
        let mut count = 0;
        let mut slides = vec![];
        for (i, slp) in doc.slides.iter_mut().enumerate() {
            if at.is_some_and(|a| a.slide != i) {
                continue;
            }
            let mut sl = (**slp).clone();
            let mut changed = 0;
            bodies(&mut sl, &mut |loc, kind, t| {
                if at.is_some_and(|a| a.loc != loc) || scope.is_some_and(|s| s != kind) {
                    return;
                }
                for (pi, para) in t.paragraphs.iter_mut().enumerate() {
                    if at.is_some_and(|a| a.para != pi) {
                        continue;
                    }
                    for (a, b) in para_matches(para, &o).into_iter().rev() {
                        if at.is_some_and(|x| x.start != a || x.end.is_some_and(|end| end != b)) {
                            continue;
                        }
                        splice(para, a, b, &with);
                        changed += 1;
                    }
                }
            });
            if changed > 0 {
                *slp = Arc::new(sl);
                count += changed;
                slides.push(i);
            }
        }
        if count == 0 {
            return Err(bad("text.replace", "no matches"));
        }
        Ok((count, slides))
    })?;
    Ok(json!({"replaced": count, "slides": slides}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_model::{Run, RunProps};

    fn opts(t: &str, case: bool, whole: bool) -> Opts {
        Opts { pat: t.chars().collect(), case, whole }
    }

    #[test]
    fn matching_honours_case_and_whole_words() {
        let t: Vec<char> = "Cat cat category".chars().collect();
        assert_eq!(opts("cat", false, false).matches(&t).len(), 3);
        assert_eq!(opts("cat", true, false).matches(&t).len(), 2);
        assert_eq!(opts("cat", false, true).matches(&t), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn whole_word_boundaries_include_unicode_combining_marks() {
        let latin: Vec<char> = "cafe\u{301}ine cafe! café".chars().collect();
        assert_eq!(opts("cafe", false, true).matches(&latin), vec![(9, 13)]);

        // Hebrew niqqud is a combining mark outside the Latin combining-diacritic block.
        let hebrew: Vec<char> = "אבְג אב!".chars().collect();
        assert_eq!(opts("אב", true, true).matches(&hebrew), vec![(5, 7)]);
    }

    fn text_run(t: &str) -> Run {
        Run { text: t.into(), props: RunProps::default(), kind: RunKind::Text }
    }

    fn br() -> Run {
        Run { text: String::new(), props: RunProps::default(), kind: RunKind::Break }
    }

    #[test]
    fn a_match_never_spans_a_line_break() {
        let p = Paragraph { runs: vec![text_run("a"), br(), text_run("b")], ..Default::default() };
        assert!(para_matches(&p, &opts("ab", true, false)).is_empty());
    }

    #[test]
    fn offsets_count_a_line_break_as_one_char() {
        let p = Paragraph { runs: vec![text_run("ab"), br(), text_run("cd")], ..Default::default() };
        assert_eq!(para_matches(&p, &opts("cd", true, false)), vec![(3, 5)]);
    }

    #[test]
    fn splice_after_a_line_break_keeps_the_break() {
        let mut p = Paragraph { runs: vec![text_run("ab"), br(), text_run("cd")], ..Default::default() };
        splice(&mut p, 3, 5, "X");
        assert_eq!(p.text(), "ab\u{b}X");
        assert_eq!(p.runs[1].kind, RunKind::Break);
    }

    #[test]
    fn splice_across_runs_keeps_the_first_runs_format() {
        let bold = RunProps { bold: Some(true), ..Default::default() };
        let mut p = Paragraph {
            runs: vec![
                Run { text: "Hel".into(), props: bold.clone(), kind: RunKind::Text },
                Run { text: "lo world".into(), props: RunProps::default(), kind: RunKind::Text },
            ],
            ..Default::default()
        };
        splice(&mut p, 1, 5, "ola");
        assert_eq!(para_chars(&p).iter().collect::<String>(), "Hola world");
        assert_eq!(p.runs[0].text, "Hola");
        assert_eq!(p.runs[0].props, bold);
    }
}
