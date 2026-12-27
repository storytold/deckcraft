//! Local proofing for ordinary slide text. Results stay out of spelling edits and the document.

use std::{borrow::Cow, collections::HashSet, ops::Range};

use craft::proof::ProofLang;
use deckcraft_engine::DocState;
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{Bullet, Paragraph, Run, RunKind, RunProps};

use super::squiggles::Tag;

// The same paragraph-size ceiling as WordCraft's built-in proofing.
const MAX_PARAGRAPH_BYTES: usize = 100_000;

pub(super) fn paragraphs(st: &DocState, default: &str) -> Vec<(Tag, Paragraph)> {
    let Some(slide) = st.doc.slides.get(st.selection.slide) else { return vec![] };
    let Some(ctx) = Ctx::for_slide(&st.doc, slide) else { return vec![] };
    let fallback = ProofLang::from_tag(Some(default));
    let mut out = Vec::new();
    for shape in slide.shapes.iter().filter(|s| !s.hidden && s.text_box && s.ph.is_none()) {
        let Some(text) = &shape.text else { continue };
        for (para, p) in text.paragraphs.iter().enumerate() {
            if !matches!(resolve::para(&ctx, shape, p).bullet, None | Some(Bullet::None)) {
                continue;
            }
            if p.runs.iter().map(|run| run.content().len()).sum::<usize>() > MAX_PARAGRAPH_BYTES {
                continue;
            }
            // Put effective language and exclusions in the queued input and its cache key.
            let runs: Vec<_> = p
                .runs
                .iter()
                .map(|run| {
                    let props = resolve::run(&ctx, shape, p, &run.props);
                    Run {
                        kind: run.kind.clone(),
                        text: run.text.clone(),
                        props: RunProps {
                            lang: props.lang,
                            no_proof: if props.link.is_some() { Some(true) } else { props.no_proof },
                            ..Default::default()
                        },
                    }
                })
                .collect();
            if runs.iter().any(|run| !run.content().is_empty() && prose_language(run, fallback).is_some()) {
                out.push((Tag::Shape { id: shape.id, para }, Paragraph { runs, ..Default::default() }));
            }
        }
    }
    out
}

fn prose_language(run: &Run, fallback: ProofLang) -> Option<ProofLang> {
    let lang = run.props.lang.as_deref().map_or(fallback, |tag| ProofLang::from_tag(Some(tag)));
    (run.kind == RunKind::Text && run.props.no_proof != Some(true) && run.props.link.is_none() && lang.is_english()).then_some(lang)
}

fn prose_spans(paragraph: &Paragraph, fallback: ProofLang) -> Vec<(Range<usize>, ProofLang)> {
    let mut spans: Vec<(Range<usize>, ProofLang)> = Vec::new();
    let mut cursor = 0;
    for run in &paragraph.runs {
        let start = cursor;
        cursor += run.content().len();
        if start == cursor {
            continue;
        }
        let Some(lang) = prose_language(run, fallback) else { continue };
        if let Some((span, _)) = spans.last_mut().filter(|(span, prev_lang)| span.end == start && *prev_lang == lang) {
            span.end = cursor;
        } else {
            spans.push((start..cursor, lang));
        }
    }
    spans
}

/// An excluded run can start or end inside a word. Do not check the leftover word fragment.
fn complete_words(text: &str, span: Range<usize>) -> (usize, &str) {
    let word = |c: char| c.is_alphanumeric() || deckcraft_model::words::is_combining_mark(c) || matches!(c, '\'' | '’' | '-');
    let mut eligible = &text[span.start..span.end];
    let lo = eligible.len();
    if text[..span.start].chars().next_back().is_some_and(word) {
        eligible = eligible.trim_start_matches(word);
    }
    let start = span.start + lo - eligible.len();
    if text[span.end..].chars().next().is_some_and(word) {
        eligible = eligible.trim_end_matches(word);
    }
    (start, eligible)
}

pub(super) fn ranges(paragraph: &Paragraph, lang: &str) -> Vec<(usize, usize)> {
    if paragraph.runs.iter().map(|run| run.content().len()).sum::<usize>() > MAX_PARAGRAPH_BYTES {
        return vec![];
    }
    let text = paragraph.text();
    // Craft's grammar issue covers both words, while DeckCraft's spelling mark covers the second.
    let repeated = repeated_pair_ranges(paragraph, lang);
    let offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).chain(std::iter::once(text.len())).collect();
    let mut marks = Vec::new();
    for (span, tag) in prose_spans(paragraph, ProofLang::from_tag(Some(lang))) {
        let (start, eligible) = complete_words(&text, span);
        if eligible.is_empty() {
            continue;
        }
        // A capital token consumes the provider's first-word rule. The non-word object
        // separator prevents a repeat or article rule crossing from it into the fragment.
        let input = if start == 0 { Cow::Borrowed(eligible) } else { Cow::Owned(format!("X\u{fffc}{eligible}")) };
        let prefix = input.len() - eligible.len();
        for issue in craft::proof::check_grammar_in(&input, tag) {
            let Some(begin) = issue.start.checked_sub(prefix) else { continue };
            if let Some(range) = character_range(&offsets, start + begin, start + issue.end - prefix)
                && !repeated.contains(&range)
            {
                marks.push(range);
            }
        }
    }
    marks
}

fn repeated_pair_ranges(paragraph: &Paragraph, lang: &str) -> HashSet<(usize, usize)> {
    use deckcraft_engine::spell::{paragraph_words, repeated};
    let second_words: HashSet<_> = repeated(paragraph, lang).into_iter().filter_map(|w| Some((w.repeated?, w.start, w.end))).collect();
    if second_words.is_empty() {
        return HashSet::new();
    }
    paragraph_words(paragraph, lang)
        .windows(2)
        .filter_map(|pair| {
            let [first, second] = pair else { return None };
            second_words.contains(&(first.end, second.start, second.end)).then_some((first.start, second.end))
        })
        .collect()
}

fn character_range(offsets: &[usize], begin: usize, end: usize) -> Option<(usize, usize)> {
    let start = offsets.binary_search(&begin).ok()?;
    let end = offsets.binary_search(&end).ok()?;
    (start < end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{character_range, paragraphs, ranges};
    use craft::proof::ProofLang;
    use deckcraft_engine::Session;
    use deckcraft_model::text::{Action, Hyperlink, Paragraph, Run, RunKind, RunProps};
    use serde_json::json;

    fn marked_text(p: &Paragraph) -> Vec<String> {
        let text = p.text();
        ranges(p, "en-US").into_iter().map(|(start, end)| text.chars().skip(start).take(end - start).collect()).collect()
    }

    #[test]
    fn mixed_runs_keep_prose_marks_at_original_character_offsets() {
        let mut session = Session::with_new();
        session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        session.execute("insert.textBox", &json!({"text": "Fixture", "rect": [100, 100, 400, 120]})).unwrap();
        let st = session.active_mut().unwrap();
        let slide = Arc::make_mut(&mut Arc::make_mut(&mut st.doc).slides[0]);
        let p = &mut slide.shapes.last_mut().unwrap().text.as_mut().unwrap().paragraphs[0];
        p.def_props.no_proof = Some(true);
        let plain = || RunProps { no_proof: Some(false), ..Default::default() };
        p.runs = vec![
            Run::with("Rés", plain()),
            Run::with("umé , and continue. ", plain()),
            Run::with(
                "a apple , ",
                RunProps {
                    link: Some(Hyperlink {
                        action: Action::Url { url: "https://example.test/".into() },
                        tooltip: String::new(),
                        highlight_click: false,
                        sound: None,
                        stop_sound: false,
                        zoom_return: None,
                    }),
                    ..plain()
                },
            ),
            Run::with("once , then read. ", plain()),
            Run { kind: RunKind::Break, text: String::new(), props: plain() },
            Run { kind: RunKind::Field { field: "slidenum".into() }, text: "a apple , ".into(), props: plain() },
            Run::new("a apple  "),
            Run::with("un arbre , ", RunProps { lang: Some("fr-FR".into()), ..plain() }),
            Run::with("A apple .", RunProps { lang: Some("en-GB".into()), ..plain() }),
        ];
        let expected = p.text();
        let selected = paragraphs(st, "en-US");
        assert_eq!(selected.len(), 1);
        let checked = &selected[0].1;
        assert_eq!(checked.text(), expected);
        assert_eq!(marked_text(checked), [" ,", " ,", "A", " ."]);
    }

    #[test]
    fn excluded_words_do_not_supply_grammar_context_or_clip_neighboring_words() {
        let p = Paragraph {
            runs: vec![Run::new("A ev"), Run::with("ent", RunProps { no_proof: Some(true), ..Default::default() }), Run::new("ful outing , again.")],
            ..Default::default()
        };
        assert_eq!(marked_text(&p), [" ,"]);
    }

    #[test]
    fn duplicate_repeat_marks_leave_other_grammar_and_spelling_ranges() {
        let p = Paragraph::new("Résumé slide slide , a apple.");
        let text = p.text();
        let offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).chain(std::iter::once(text.len())).collect();
        let provider = craft::proof::check_grammar_in(&text, ProofLang::En);
        assert!(provider.iter().any(|issue| character_range(&offsets, issue.start, issue.end) == Some((7, 18))));
        let spelling = deckcraft_engine::spell::repeated(&p, "en-US");
        assert_eq!(spelling.iter().map(|w| (w.start, w.end)).collect::<Vec<_>>(), [(13, 18)]);
        let mut marks = ranges(&p, "en-US");
        marks.sort_unstable();
        assert_eq!(marks, [(18, 20), (21, 22)], "the punctuation and article marks survive");
    }
}
