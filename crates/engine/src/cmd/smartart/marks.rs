//! Links, language and proofing set on part of a node's text (#2214). The outline keeps plain
//! text, so these are read off the shapes' runs before a regeneration, follow their node through
//! the outline edit and are put back on the new shapes.

use std::collections::{HashMap, VecDeque};

use deckcraft_model::text::{Hyperlink, Paragraph, Run, RunKind, RunProps};
use deckcraft_model::{MarkedText, NodeMarks};

use super::nodes::{Owned, owners};
use super::{Diagram, DiagramNode, Shape, Xfrm};

/// A paragraph as it was typed: each run's text and marks.
type Runs = MarkedText;

/// A paragraph that shows a node's text: (shape, paragraph, node, is the job title).
type Slot = (usize, usize, usize, bool);

/// The run properties that live on a node's text and not in the outline or the graphic's style.
fn run_marks(p: &RunProps) -> RunProps {
    RunProps {
        link: p.link.clone(),
        hover: p.hover.clone(),
        lang: p.lang.clone(),
        alt_lang: p.alt_lang.clone(),
        no_proof: p.no_proof,
        ..RunProps::default()
    }
}

fn paragraph(shapes: &[Shape], shape: usize, para: usize) -> Option<&Paragraph> {
    shapes.get(shape)?.text.as_ref()?.paragraphs.get(para)
}

/// The paragraphs of `shapes` showing the nodes of `d`, and whether that pairing is certain.
fn slots(d: &Diagram, area: Xfrm, shapes: &[Shape]) -> (Vec<Slot>, bool) {
    if d.imported {
        return (slots_by_text(d, shapes), true);
    }
    let (owned, sure) = owners(d, area, shapes);
    let mut out = vec![];
    for Owned { shape, nodes, title } in owned {
        if shapes.get(shape).and_then(|sh| sh.text.as_ref()).is_some_and(|b| b.paragraphs.len() == nodes.len() || title) {
            out.extend(nodes.iter().enumerate().map(|(p, n)| (shape, p, *n, title)));
        }
    }
    (out, sure)
}

/// An imported drawing doesn't follow our layout: pair paragraphs with nodes by their text, in
/// order, and only where as many paragraphs as nodes have it.
fn slots_by_text(d: &Diagram, shapes: &[Shape]) -> Vec<Slot> {
    let mut shown: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    // In the order the shapes were made, so restacking them doesn't swap equal texts.
    let mut made: Vec<(usize, &Shape)> = shapes.iter().enumerate().collect();
    made.sort_by_key(|(_, sh)| sh.id.0);
    for (s, sh) in made {
        for (p, para) in sh.text.iter().flat_map(|b| &b.paragraphs).enumerate() {
            shown.entry(para.text()).or_default().push((s, p));
        }
    }
    let mut wanted: HashMap<&str, Vec<(usize, bool)>> = HashMap::new();
    for (i, n) in d.nodes.iter().enumerate() {
        for (text, title) in [(&n.text, false), (&n.title, true)] {
            if !text.is_empty() {
                wanted.entry(text).or_default().push((i, title));
            }
        }
    }
    let mut out = vec![];
    for (text, nodes) in wanted {
        if let Some(at) = shown.get(text).filter(|at| at.len() == nodes.len()) {
            out.extend(at.iter().zip(nodes).map(|(&(s, p), (i, title))| (s, p, i, title)));
        }
    }
    out
}

/// The marked text of the name or job title of a node.
fn part(node: &mut NodeMarks, title: bool) -> &mut Runs {
    if title { &mut node.title } else { &mut node.text }
}

/// Drop the marks of the parts that `slots` show: the shapes hold those.
fn forget_shown(marks: &mut [NodeMarks], slots: &[Slot]) {
    for &(_, _, n, title) in slots {
        if let Some(node) = marks.get_mut(n) {
            part(node, title).clear();
        }
    }
}

/// The marks on the text of each node of `d`: as `shapes` show it, else as the node kept them.
pub(super) fn capture(d: &Diagram, area: Xfrm, shapes: &[Shape]) -> Vec<NodeMarks> {
    let mut out: Vec<NodeMarks> = d.nodes.iter().map(|n| n.kept_marks.clone()).collect();
    let (slots, sure) = slots(d, area, shapes);
    forget_shown(&mut out, &slots);
    // Better no link than one on somebody else's box.
    if !sure {
        return out;
    }
    for (s, p, n, title) in slots {
        let (Some(para), Some(node)) = (paragraph(shapes, s, p), out.get_mut(n)) else { continue };
        if para.runs.iter().any(|r| r.kind != RunKind::Text) {
            continue;
        }
        let into = part(node, title);
        if into.is_empty() && para.runs.iter().any(|r| run_marks(&r.props) != RunProps::default()) {
            *into = para.runs.iter().map(|r| (r.text.clone(), run_marks(&r.props))).collect();
        }
    }
    out
}

/// Marks for a replaced outline: nodes keeping their text keep theirs, equal texts in order (or,
/// when their number changed, those still in their place first); the rest pair up in order when as
/// many are left on both sides (renamed nodes).
pub(super) fn realign(old: &[DiagramNode], new: &[DiagramNode], mut marks: Vec<NodeMarks>) -> Vec<NodeMarks> {
    marks.resize_with(old.len(), NodeMarks::default);
    let count = |nodes: &[DiagramNode], text: &str| nodes.iter().filter(|n| n.text == text).count();
    // As many equal texts as before means they only moved, so they stay in order.
    let in_place: Vec<Option<usize>> = new
        .iter()
        .enumerate()
        .map(|(i, n)| (old.get(i).is_some_and(|o| o.text == n.text) && count(old, &n.text) != count(new, &n.text)).then_some(i))
        .collect();
    let mut by_text: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (i, n) in old.iter().enumerate() {
        if in_place.get(i) != Some(&Some(i)) {
            by_text.entry(&n.text).or_default().push_back(i);
        }
    }
    let from: Vec<Option<usize>> =
        new.iter().zip(in_place).map(|(n, at)| at.or_else(|| by_text.get_mut(n.text.as_str()).and_then(VecDeque::pop_front))).collect();
    let mut left: Vec<usize> = by_text.into_values().flatten().collect();
    left.sort_unstable();
    let renamed = left.len() == from.iter().filter(|f| f.is_none()).count();
    let mut left = left.into_iter().filter(|_| renamed);
    from.into_iter().map(|f| f.or_else(|| left.next()).and_then(|i| marks.get_mut(i)).map(std::mem::take).unwrap_or_default()).collect()
}

/// Whether `c` belongs to a script written without spaces (Thai, Lao, Myanmar and Khmer too).
fn unspaced(c: char) -> bool {
    c >= '\u{2E80}' || matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}')
}

/// Whether `c` separates words: a space or punctuation, but not an apostrophe. Combining marks
/// are neither, so they never split a word.
fn separator(c: char) -> bool {
    c.is_whitespace()
        || (c.is_ascii_punctuation() && c != '\'')
        || matches!(c, '¡' | '«' | '»' | '¿' | '،' | '؛' | '؟' | '۔' | '।' | '॥')
        // General, CJK and full-width punctuation.
        || matches!(c, '\u{2010}'..='\u{2018}' | '\u{201A}'..='\u{2027}' | '\u{2030}'..='\u{205E}')
        || matches!(c, '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301F}' | '\u{30FB}')
        || matches!(c, '\u{FF01}'..='\u{FF06}' | '\u{FF08}'..='\u{FF0F}' | '\u{FF1A}'..='\u{FF20}' | '\u{FF3B}'..='\u{FF40}' | '\u{FF5B}'..='\u{FF65}')
}

/// The marks of the scripts without spaces that stay with the character before them.
fn combining(c: char) -> bool {
    matches!(c, '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}' | '\u{0EB1}' | '\u{0EB4}'..='\u{0EBC}' | '\u{0EC8}'..='\u{0ECE}')
        || matches!(c, '\u{102B}'..='\u{103E}' | '\u{1056}'..='\u{1059}' | '\u{105E}'..='\u{1060}' | '\u{1062}'..='\u{1064}')
        || matches!(c, '\u{1067}'..='\u{106D}' | '\u{1071}'..='\u{1074}' | '\u{1082}'..='\u{108D}' | '\u{108F}' | '\u{109A}'..='\u{109D}')
        || matches!(c, '\u{17B4}'..='\u{17D3}' | '\u{17DD}' | '\u{3099}' | '\u{309A}' | '\u{FE00}'..='\u{FE0F}')
}

/// Whether a word starts at character `i`: after a separator, and at every character of a script
/// written without spaces.
fn word_start(s: &[char], i: usize) -> bool {
    let Some(&c) = s.get(i).filter(|c| !separator(**c)) else { return false };
    let Some(&before) = i.checked_sub(1).and_then(|k| s.get(k)) else { return true };
    // The Khmer and Myanmar signs that stack the next consonant under this one.
    let stacks = matches!(before, '\u{17D2}' | '\u{1039}');
    separator(before) || (!combining(c) && !stacks && (unspaced(c) || unspaced(before)))
}

/// Whether text may be cut before character `i` without splitting a word (scripts written without
/// spaces may be cut anywhere).
fn word_edge(s: &[char], i: usize) -> bool {
    let inside = |c: char| c.is_alphanumeric() && !unspaced(c);
    match (i.checked_sub(1).and_then(|k| s.get(k)), s.get(i)) {
        (Some(a), Some(b)) => !inside(*a) || !inside(*b),
        _ => true,
    }
}

/// The letters and digits of `s`, without their case: what a correction is judged on.
fn letters(s: &[char]) -> Vec<char> {
    s.iter().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// The part of `new` that a correction of `old` covers: the run of words that has the most of
/// `old`'s letters, in order, for its length. `None` when that can't be told: no run of words has
/// half of them, another one is about as close or holds them all, or the text is too long to search.
/// Several words count as one run only where at least half of the letters of each (most, for one of
/// up to two) are `old`'s, not yet found in the words before it; where that leaves out a word the
/// correction starts with, it can't be told either. `same` says both hold the same letters.
fn corrected_words(old: &[char], new: &[char], same: bool) -> Option<(usize, usize)> {
    let starts: Vec<usize> = (0..new.len()).filter(|&i| word_start(new, i)).collect();
    // Without spaces every character counts as a word, so growth is what tells of added ones.
    let characters = |s: &[char]| s.iter().filter(|c| !combining(**c)).count();
    let no_longer = new.iter().all(|&c| unspaced(c) && !separator(c)) && characters(new) <= characters(old);
    // One word, the same letters or no more characters: nothing was added.
    if same || no_longer || starts.len() <= 1 {
        return Some((0, new.len()));
    }
    let old = letters(old);
    // Long texts are not searched: the cost grows with the square of their length.
    if old.is_empty() || old.len().saturating_mul(new.len()) > 10_000 {
        return None;
    }
    let ends: Vec<usize> = (1..=new.len())
        .filter(|&i| new.get(i - 1).is_some_and(|c| !separator(*c)) && new.get(i).is_none_or(|c| separator(*c) || word_start(new, i)))
        .collect();
    // Each run of words as (from, to, common letters, edit distance, letters, whether its words
    // belong together), up to 4 times as long. Swapping two neighbouring letters is one edit.
    let scan = |seen: &mut dyn FnMut(usize, usize, usize, usize, usize, bool)| {
        for (w, &from) in starts.iter().enumerate() {
            // common[k]: the longest common subsequence of old[..k] and the words from `from` on;
            // edits[k]: their edit distance.
            let mut common = vec![0usize; old.len() + 1];
            let mut edits: Vec<usize> = (0..=old.len()).collect();
            // The distances one letter back, for swapped letters, and room for the next ones.
            let (mut earlier, mut next) = (edits.clone(), edits.clone());
            let mut last = None;
            let (mut at, mut length) = (from, 0);
            // Whether every word so far is mostly made of letters of `old`.
            let mut solid = true;
            for &to in ends.iter().skip(w) {
                let word = letters(new.get(at..to).unwrap_or_default());
                let found = common.last().copied().unwrap_or_default();
                for &c in &word {
                    let mut diagonal = 0;
                    let mut left = 0;
                    for (k, cell) in old.iter().zip(common.iter_mut().skip(1)) {
                        let up = *cell;
                        *cell = if *k == c { diagonal + 1 } else { up.max(left) };
                        (diagonal, left) = (up, *cell);
                    }
                    length += 1;
                    let mut left = length;
                    if let Some(first) = next.first_mut() {
                        *first = left;
                    }
                    for (i, ((k, pair), cell)) in old.iter().zip(edits.windows(2)).zip(next.iter_mut().skip(1)).enumerate() {
                        let &[diagonal, up] = pair else { continue };
                        left = (diagonal + usize::from(*k != c)).min(up + 1).min(left + 1);
                        if let Some(j) = i.checked_sub(1)
                            && last == Some(*k)
                            && old.get(j) == Some(&c)
                        {
                            left = left.min(earlier.get(j).map_or(left, |d| d + 1));
                        }
                        *cell = left;
                    }
                    std::mem::swap(&mut earlier, &mut edits);
                    std::mem::swap(&mut edits, &mut next);
                    last = Some(c);
                }
                let single = at == from;
                at = to;
                let total = common.last().copied().unwrap_or_default();
                // Every character of a script without spaces is a word: one changed is no added word.
                // Half of a short word can be chance: "be" after "Hom" needs both its letters.
                let gain = 2 * total.saturating_sub(found);
                let own = gain > word.len() || (word.len() > 2 && gain == word.len());
                solid &= own || word.iter().any(|c| unspaced(*c)) || word.is_empty();
                let distance = if length == 0 { old.len() } else { edits.last().copied().unwrap_or_default() };
                seen(from, to, total, distance, length, single || solid);
                if length > 4 * old.len() {
                    break;
                }
            }
        }
    };
    let (mut score, mut best) = (0, None);
    scan(&mut |from, to, common, distance, length, together| {
        // A letter of `old` found is worth up to three letters that are not in it.
        if together && 2 * common >= old.len() && 4 * common > length + score {
            score = 4 * common - length;
            best = Some((from, to, distance));
        }
    });
    let (first, last, near) = best?;
    let mut rival = false;
    scan(&mut |from, to, common, distance, length, together| {
        // A run that starts earlier and is as good, but for a word too far from `old`: what is left
        // of it would take the action on to another word.
        rival |= !together && from < first && to > first && 2 * common >= old.len() && 4 * common >= length + score;
        let apart = to <= first || from >= last;
        // All the old letters, or hardly further from them than the best.
        let close = common == old.len() || (distance <= near.max(1) && 2 * distance <= old.len());
        rival |= apart && close && length <= 2 * old.len();
    });
    let whole = |i: usize, all: usize| if starts.first() == Some(&i) || ends.last() == Some(&i) { all } else { i };
    (!rival).then(|| (whole(first, 0), whole(last, new.len())))
}

/// The marks of each character of `text`: the unchanged words at its start and end keep theirs.
/// Typed text takes the language of a neighbouring word, and a link or hover action only when
/// typed inside one. A corrected word keeps its action, but words added beside it do not; where
/// the corrected word can't be told apart, the action is dropped from the typed text.
fn char_marks(runs: &Runs, text: &[char]) -> Vec<RunProps> {
    let old: Vec<char> = runs.iter().flat_map(|(t, _)| t.chars()).collect();
    let marks: Vec<&RunProps> = runs.iter().flat_map(|(t, m)| t.chars().map(move |_| m)).collect();
    let (m, n) = (old.len(), text.len());
    let same_start = old.iter().zip(text).take_while(|(a, b)| a == b).count();
    let mut head = same_start;
    while head > 0 && !(word_edge(&old, head) && word_edge(text, head)) {
        head -= 1;
    }
    let same_end = old.iter().rev().zip(text.iter().rev()).take_while(|(a, b)| a == b).count();
    let mut tail = same_end.min(m.min(n) - head);
    while tail > 0 && !(word_edge(&old, m - tail) && word_edge(text, n - tail)) {
        tail -= 1;
    }
    let before = head.checked_sub(1).and_then(|k| marks.get(k)).copied();
    let after = marks.get(m - tail).copied();
    // The language comes from the nearest letter or digit kept on either side: punctuation or a
    // space left over is no neighbour to take one from.
    let letter = |c: &char| c.is_alphanumeric();
    // The nearer side wins, the left one on a tie.
    let left = old[..head].iter().rposition(letter);
    let right = old[m - tail..].iter().position(letter).map(|k| m - tail + k);
    let neighbour = match (left, right) {
        (Some(l), Some(r)) => Some(if r - (m - tail) < head - 1 - l { r } else { l }),
        _ => left.or(right),
    };
    let mut typed = neighbour.and_then(|k| marks.get(k)).map(|p| (*p).clone()).unwrap_or_default();
    // Characters of the replaced words that are still there: half or more makes it a correction.
    let replaced = head..m - tail;
    let (start, end) = (same_start - head, same_end.min(m.min(n) - same_start).saturating_sub(tail));
    let survive = start + end;
    // The same letters with other spacing, capitals or punctuation are a correction too.
    let same = old.get(replaced.clone()).map(letters).is_some_and(|l| !l.is_empty() && Some(l) == text.get(head..n - tail).map(letters));
    let corrected = survive * 2 >= replaced.len() || same;
    let inherit = |get: &dyn Fn(&RunProps) -> &Option<Hyperlink>| {
        let (b, a) = (before.and_then(|p| get(p).as_ref()), after.and_then(|p| get(p).as_ref()));
        let Some(first) = marks.get(replaced.clone()).and_then(|r| r.first()) else {
            // Words typed between two others: only inside one and the same action.
            return b.filter(|b| Some(*b) == a).cloned();
        };
        let had = get(first).as_ref()?;
        let inside = marks.get(replaced.clone()).is_some_and(|r| r.iter().all(|p| get(p).as_ref() == Some(had)));
        (inside && (corrected || b == Some(had) || a == Some(had))).then(|| had.clone())
    };
    typed.link = inherit(&|p| &p.link);
    typed.hover = inherit(&|p| &p.hover);
    let mut out: Vec<RunProps> = marks.iter().take(head).map(|p| (*p).clone()).collect();
    out.resize(n - tail, typed);
    // Also where it is no correction: an action that goes on at one side stops at added words.
    if !replaced.is_empty() {
        // No range: only text with the same action on both sides stays inside it.
        let (from, to) = corrected_words(&old[replaced], &text[head..n - tail], same).unwrap_or((n, 0));
        // A side where the same action goes on has no added words to leave out.
        let goes_on = |side: Option<&RunProps>, p: &RunProps| (side.is_some_and(|s| s.link == p.link), side.is_some_and(|s| s.hover == p.hover));
        for (i, p) in out.iter_mut().skip(head).enumerate() {
            let (before, after) = (goes_on(before, p), goes_on(after, p));
            if (i < from && !before.0) || (i >= to && !after.0) {
                p.link = None;
            }
            if (i < from && !before.1) || (i >= to && !after.1) {
                p.hover = None;
            }
        }
    }
    out.extend(marks.iter().skip(m - tail).map(|p| (*p).clone()));
    out
}

/// `chars` as runs, split where the marks change.
fn split_runs(chars: &[char], marks: Vec<RunProps>) -> Runs {
    let mut parts = Runs::new();
    for (c, m) in chars.iter().zip(marks) {
        match parts.last_mut() {
            Some((text, last)) if *last == m => text.push(*c),
            _ => parts.push((c.to_string(), m)),
        }
    }
    parts
}

/// Carry kept marks over to the node's `text` as it is now, by the rules for shown text.
fn follow(runs: &mut Runs, text: &str) {
    if runs.is_empty() || runs.iter().flat_map(|(t, _)| t.chars()).eq(text.chars()) {
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    *runs = split_runs(&chars, char_marks(runs, &chars));
    if runs.iter().all(|(_, m)| *m == RunProps::default()) {
        runs.clear();
    }
}

/// Keep on the nodes of `d` the marks that its new `shapes` have no place for.
pub(super) fn keep_hidden(d: &mut Diagram, area: Xfrm, shapes: &[Shape], mut marks: Vec<NodeMarks>) {
    forget_shown(&mut marks, &slots(d, area, shapes).0);
    let mut marks = marks.into_iter();
    for node in &mut d.nodes {
        let mut kept = marks.next().unwrap_or_default();
        follow(&mut kept.text, &node.text);
        follow(&mut kept.title, &node.title);
        node.kept_marks = kept;
    }
}

/// The layout's one run split where the marks change, each part keeping the layout's size and
/// colour.
fn marked_runs(layout: &Run, runs: &Runs) -> Vec<Run> {
    let chars: Vec<char> = layout.text.chars().collect();
    split_runs(&chars, char_marks(runs, &chars))
        .into_iter()
        .map(|(text, m)| {
            let mut r = layout.clone();
            r.text = text;
            r.props.link = m.link.or(r.props.link);
            r.props.hover = m.hover.or(r.props.hover);
            r.props.lang = m.lang.or(r.props.lang);
            r.props.alt_lang = m.alt_lang.or(r.props.alt_lang);
            r.props.no_proof = m.no_proof.or(r.props.no_proof);
            r
        })
        .collect()
}

/// Put the nodes' marks back on the regenerated `shapes` of `d`.
pub(super) fn restore(d: &Diagram, area: Xfrm, shapes: &mut [Shape], marks: &[NodeMarks]) {
    for (s, p, n, title) in slots(d, area, shapes).0 {
        let Some(node) = marks.get(n) else { continue };
        let runs = if title { &node.title } else { &node.text };
        let Some(para) = shapes.get_mut(s).and_then(|sh| sh.text.as_mut()).and_then(|b| b.paragraphs.get_mut(p)) else { continue };
        let [run] = para.runs.as_slice() else { continue };
        if run.kind == RunKind::Text && !run.text.is_empty() && !runs.is_empty() {
            para.runs = marked_runs(run, runs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> RunProps {
        let link = serde_json::from_value(serde_json::json!({"action": {"kind": "url", "url": "https://example.com"}})).ok();
        assert!(link.is_some());
        RunProps { link, ..RunProps::default() }
    }

    fn lang(l: &str, p: RunProps) -> RunProps {
        RunProps { lang: Some(l.into()), ..p }
    }

    /// The linked parts and the parts with a language of `new`, after typing it over `runs`.
    fn typed(runs: &[(&str, RunProps)], new: &str) -> (String, String) {
        let runs: Runs = runs.iter().map(|(t, p)| (t.to_string(), p.clone())).collect();
        let chars: Vec<char> = new.chars().collect();
        let marks = char_marks(&runs, &chars);
        let pick = |has: &dyn Fn(&RunProps) -> bool| chars.iter().zip(&marks).map(|(c, m)| if has(m) { *c } else { '.' }).collect();
        (pick(&|m| m.link.is_some()), pick(&|m| m.lang.is_some()))
    }

    #[test]
    fn a_correction_inside_a_link_stays_linked() {
        let plain = RunProps::default;
        let runs = [("Read ", plain()), ("the guide", link()), (" now", plain())];
        assert_eq!(typed(&runs, "Read the guiXde now").0, ".....the guiXde....");
        assert_eq!(typed(&runs, "Read the guides now").0, ".....the guides....");
        assert_eq!(typed(&[("Home", link())], "Hoome").0, "Hoome");
        // Another language on one side does not end the link.
        let runs = [("Read ", link()), ("guide", lang("en-GB", link()))];
        assert_eq!(typed(&runs, "Read new guide").0, "Read new guide");
    }

    #[test]
    fn a_corrected_link_covers_the_corrected_words_only() {
        // The linked text, what is typed over it and the part of that which stays linked.
        let cases = [
            ("Home", "Hoome", "Hoome"),
            ("Home", "Homework page", "Homework....."),
            ("Home", "New Hoome", "....Hoome"),
            ("Home", "Hoome theme", "Hoome......"),
            ("Home", "Hot Hoome", "....Hoome"),
            ("Home Pag", "Homes Pages", "Homes Pages"),
            ("Homepage", "Home page", "Home page"),
            ("Homepage", "Home pages", "Home pages"),
            ("Homepag", "Home page", "Home page"),
            ("cant", "can not", "can...."),
            ("cant stop", "can not stop", "can not stop"),
            ("Alot", "A lot", "A lot"),
            ("alot", "A lot", "A lot"),
            ("alot", "A lot.", "A lot."),
            ("infact", "In fact", "In fact"),
            ("infact", "In fact,", "In fact,"),
            ("abit", "a bit", "a bit"),
            ("Ina", "In a", "In a"),
            ("A lot", "Alot", "Alot"),
        ];
        for (old, new, linked) in cases {
            assert_eq!(typed(&[(old, link())], new).0, linked, "{old} -> {new}");
        }
        let runs = [("Read my ", link()), ("Home", link()), (" now", RunProps::default())];
        assert_eq!(typed(&runs, "Read my Homework page now").0, "Read my Homework.........");
    }

    #[test]
    fn an_action_never_moves_to_another_word() {
        let long = "a".repeat(100);
        let appended = format!("{}b word", "a".repeat(99));
        let cases = [("Home", "Hoome home"), ("Home", "Hone homes"), ("Home", "Homework home"), (long.as_str(), appended.as_str())];
        for (old, new) in cases {
            let none = ".".repeat(new.chars().count());
            assert_eq!(typed(&[(old, link())], new).0, none, "{old} -> {new}");
            let hover = RunProps { hover: link().link, ..RunProps::default() };
            let chars: Vec<char> = new.chars().collect();
            assert!(char_marks(&vec![(old.into(), hover)], &chars).iter().all(|m| m.hover.is_none()), "{old} -> {new}");
        }
        // Too long to search, but nothing was added.
        let one_word = format!("{}b", "a".repeat(100));
        assert_eq!(typed(&[(long.as_str(), link())], &one_word).0, one_word);
    }

    /// The parts of `new` with the link, after typing it over `old`, linked as a whole. A hover
    /// action must cover the same parts.
    fn linked(old: &str, new: &str) -> String {
        let chars: Vec<char> = new.chars().collect();
        let hover = RunProps { hover: link().link, ..RunProps::default() };
        let hovered: String =
            chars.iter().zip(char_marks(&vec![(old.into(), hover)], &chars)).map(|(c, m)| if m.hover.is_some() { *c } else { '.' }).collect();
        let linked = typed(&[(old, link())], new).0;
        assert_eq!(linked, hovered, "{old} -> {new}");
        linked
    }

    #[test]
    fn an_action_going_on_at_one_side_leaves_added_words_out() {
        let cases = [
            ("User guide", "User gide guidebook", "User .............."),
            ("See report", "See rport reports", "See ............."),
            ("my Home", "my Hme homestead", "my Hme.........."),
            ("guide User", "guidebook gide User", ".............. User"),
            ("report See", "reports rport See", "............. See"),
            ("Home now", "homestead Hme now", "..........Hme now"),
            // No word holds half of the old letters.
            ("User guide", "User nice day", "User ........"),
        ];
        for (old, new, kept) in cases {
            assert_eq!(linked(old, new), kept, "{old} -> {new}");
        }
    }

    #[test]
    fn a_swapped_letter_word_is_a_rival() {
        for (old, new, kept) in [("see page", "see pgae pages", "see .........."), ("our page", "our pgae and pages", "our ..............")] {
            assert_eq!(linked(old, new), kept, "{old} -> {new}");
        }
    }

    #[test]
    fn a_correction_of_several_words_neither_moves_nor_loses_its_link() {
        let cases = [
            // "will" is too far from "wont" and "not" alone would be another word.
            ("wont", "will not", "........"),
            ("Ann Rpt", "Annual Report", "Annual Report"),
            ("Homepg", "Home page", "Home page"),
            ("cant", "can not", "can...."),
            ("decant", "de can not", "de can...."),
        ];
        for (old, new, kept) in cases {
            assert_eq!(linked(old, new), kept, "{old} -> {new}");
        }
    }

    #[test]
    fn a_stray_letter_does_not_pull_an_added_word_into_the_link() {
        for new in ["Hom etc", "Hom the", "Hom be"] {
            let kept = format!("Hom{}", ".".repeat(new.len() - 3));
            assert_eq!(linked("Home", new), kept, "Home -> {new}");
        }
    }

    #[test]
    fn punctuation_and_unspaced_scripts_separate_added_words() {
        let cases = [
            ("Home", "Hoome,extra", "Hoome......"),
            ("Home", "Hoome-extra", "Hoome......"),
            ("Home", "Hoome/extra", "Hoome......"),
            ("Home", "extra/Hoome", "......Hoome"),
            ("Home", "Hoome、東京", "Hoome..."),
            ("東京都庁", "東京部庁大阪", "東京部庁.."),
        ];
        for (old, new, kept) in cases {
            assert_eq!(linked(old, new), kept, "{old} -> {new}");
        }
    }

    #[test]
    fn a_link_stays_whole_where_nothing_was_added() {
        let cases = [
            ("my Home", "my Castle"),
            ("東京都庁", "東京大阪"),
            ("e-mail", "e-mial"),
            ("cant", "can't"),
            ("Read the guide", "Read the old guide"),
            // Hindi with a virama and Thai with tone marks, one letter mistyped.
            ("नमस्ते", "नमस्थे"),
            ("ผู้ใหญ่", "ผู้ไหญ่"),
        ];
        for (old, new) in cases {
            assert_eq!(linked(old, new), new, "{old} -> {new}");
        }
    }

    #[test]
    fn a_corrected_hover_action_leaves_added_words_out() {
        let hover = RunProps { hover: link().link, ..RunProps::default() };
        let chars: Vec<char> = "Hoome theme".chars().collect();
        let marks = char_marks(&vec![("Home".into(), hover)], &chars);
        assert_eq!(marks.iter().map(|m| m.hover.is_some()).collect::<Vec<_>>(), [[true; 5].as_slice(), &[false; 6]].concat());
    }

    #[test]
    fn replacing_unlinked_text_between_links_takes_no_link() {
        let runs = [("A ", link()), ("old", RunProps::default()), (" B", link())];
        assert_eq!(typed(&runs, "A new B").0, "A ... B");
    }

    #[test]
    fn punctuation_alone_passes_no_language_on() {
        assert_eq!(typed(&[("Home.", lang("en-GB", RunProps::default()))], "Shape.").1, ".....\u{2e}");
    }

    #[test]
    fn replaced_words_take_the_language_across_an_unmarked_space() {
        let gb = || lang("en-GB", RunProps::default());
        let runs = [("Hello", gb()), (" ", RunProps::default()), ("world", gb())];
        assert_eq!(typed(&runs, "Hi world").1, "Hi.world");
        assert_eq!(typed(&runs, "Hello there").1, "Hello.there");
    }

    #[test]
    fn replaced_words_take_the_language_of_the_nearer_letter() {
        let (gb, fr) = (|| lang("en-GB", RunProps::default()), || lang("fr-FR", RunProps::default()));
        let spoken = |gap: &str, new: &str| {
            let runs: Runs = vec![("A".into(), gb()), (gap.into(), RunProps::default()), ("B".into(), fr())];
            let chars: Vec<char> = new.chars().collect();
            let at = chars.iter().position(|c| *c == 'n').unwrap_or_default();
            char_marks(&runs, &chars).get(at).and_then(|p| p.lang.clone())
        };
        assert_eq!(spoken("   old ", "A   new B"), fr().lang);
        assert_eq!(spoken(" old   ", "A new   B"), gb().lang);
        // A tie goes to the left.
        assert_eq!(spoken(" old ", "A new B"), gb().lang);
    }

    #[test]
    fn scripts_without_spaces_keep_marks_on_their_unchanged_characters() {
        let runs = [("สวัสดีครับ", lang("th-TH", link()))];
        let (linked, spoken) = typed(&runs, "สวัสดีครับผม");
        assert!(linked.starts_with("สวัสดีครับ"), "{linked}");
        assert_eq!(spoken, "สวัสดีครับผม");
    }

    #[test]
    fn a_renamed_node_leaves_its_equal_sibling_its_marks() {
        let node =
            |t: &str| DiagramNode { text: t.into(), level: 0, picture: None, assistant: false, title: String::new(), kept_marks: Default::default() };
        let marked = NodeMarks { text: vec![("Test".into(), link())], title: vec![] };
        let out = realign(&[node("Test"), node("Test")], &[node("Tests"), node("Test")], vec![marked, NodeMarks::default()]);
        assert_eq!(out.iter().map(|m| !m.text.is_empty()).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn equal_texts_keep_their_order_when_other_nodes_come_and_go() {
        let node =
            |t: &str| DiagramNode { text: t.into(), level: 0, picture: None, assistant: false, title: String::new(), kept_marks: Default::default() };
        let marked = || NodeMarks { text: vec![("A".into(), link())], title: vec![] };
        let linked = |m: Vec<NodeMarks>| m.iter().map(|m| !m.text.is_empty()).collect::<Vec<_>>();
        let out = realign(&[node("B"), node("A"), node("A")], &[node("A"), node("A")], vec![NodeMarks::default(), marked()]);
        assert_eq!(linked(out), [true, false]);
        let out = realign(&[node("A"), node("A")], &[node("X"), node("A"), node("A")], vec![marked()]);
        assert_eq!(linked(out), [false, true, false]);
    }
}
