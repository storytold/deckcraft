//! Local proofing for ordinary slide text. Results stay out of spelling edits and the document.

use std::collections::HashSet;

use craft::proof::{Issue, ProofLang};
use deckcraft_engine::DocState;
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{Bullet, Paragraph, RunKind};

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
            let mut language = None;
            let checkable = |run: &deckcraft_model::text::Run, language: &mut Option<ProofLang>| {
                let props = resolve::run(&ctx, shape, p, &run.props);
                let tag = props.lang.as_deref().map_or(fallback, |tag| ProofLang::from_tag(Some(tag)));
                run.kind == RunKind::Text
                    && props.no_proof != Some(true)
                    && props.link.is_none()
                    && tag.is_english()
                    && *language.get_or_insert(tag) == tag
            };
            if !p.is_empty() && p.runs.iter().all(|run| checkable(run, &mut language)) {
                out.push((Tag::Shape { id: shape.id, para }, p.clone()));
            }
        }
    }
    out
}

pub(super) fn ranges(paragraph: &Paragraph, lang: &str) -> Vec<(usize, usize)> {
    if paragraph.runs.iter().map(|run| run.text.len()).sum::<usize>() > MAX_PARAGRAPH_BYTES {
        return vec![];
    }
    let text = paragraph.text();
    // Craft's grammar issue covers both words, while DeckCraft's spelling mark covers the second.
    let repeated = repeated_pair_ranges(paragraph, lang);
    let offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).chain(std::iter::once(text.len())).collect();
    craft::proof::check_grammar_in(&text, ProofLang::En)
        .into_iter()
        .filter_map(|issue| character_range(&offsets, &issue))
        .filter(|range| !repeated.contains(range))
        .collect()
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

fn character_range(offsets: &[usize], issue: &Issue) -> Option<(usize, usize)> {
    let start = offsets.binary_search(&issue.start).ok()?;
    let end = offsets.binary_search(&issue.end).ok()?;
    (start < end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::{character_range, ranges};
    use craft::proof::ProofLang;
    use deckcraft_model::text::Paragraph;

    #[test]
    fn duplicate_repeat_marks_leave_other_grammar_and_spelling_ranges() {
        let p = Paragraph::new("Résumé slide slide , a apple.");
        let text = p.text();
        let offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).chain(std::iter::once(text.len())).collect();
        let provider = craft::proof::check_grammar_in(&text, ProofLang::En);
        assert!(provider.iter().any(|issue| character_range(&offsets, issue) == Some((7, 18))));
        let spelling = deckcraft_engine::spell::repeated(&p, "en-US");
        assert_eq!(spelling.iter().map(|w| (w.start, w.end)).collect::<Vec<_>>(), [(13, 18)]);
        let mut marks = ranges(&p, "en-US");
        marks.sort_unstable();
        assert_eq!(marks, [(18, 20), (21, 22)], "the punctuation and article marks survive");
    }
}
