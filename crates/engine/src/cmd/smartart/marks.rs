//! Links, language and proofing set on part of a node's text (#2214). The outline keeps plain
//! text, so these are read off the shapes' runs before a regeneration, follow their node through
//! the outline edit and are put back on the new shapes.

use std::collections::{HashMap, VecDeque};

use deckcraft_model::text::{Paragraph, Run, RunKind, RunProps};

use super::paint::layout_items;
use super::{Diagram, DiagramNode, Shape, Xfrm};

/// A paragraph as it was typed: each run's text and marks.
type Runs = Vec<(String, RunProps)>;

/// The marked text of one node: its name and, in a name-and-title chart, its job title.
#[derive(Clone, Default)]
pub(super) struct NodeMarks {
    text: Runs,
    title: Runs,
}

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

/// The paragraphs of `shapes` showing the nodes of `d`.
fn slots(d: &Diagram, shapes: &[Shape]) -> Vec<Slot> {
    if d.imported {
        return slots_by_text(d, shapes);
    }
    let map = layout_items(d, Xfrm::new(0.0, 0.0, 100.0, 100.0));
    let mut out = vec![];
    // The node of the one-node shape just before, whose job title box may follow.
    let mut last = None;
    for (s, (sh, (_, idx))) in shapes.iter().zip(&map).enumerate() {
        let previous = std::mem::replace(&mut last, if let [i] = idx.as_slice() { Some(*i) } else { None });
        let Some(body) = &sh.text else { continue };
        if idx.is_empty() {
            if d.kind == "nameTitleOrgChart"
                && let Some(n) = previous
            {
                out.push((s, 0, n, true));
            }
        } else if body.paragraphs.len() == idx.len() {
            out.extend(idx.iter().enumerate().map(|(p, n)| (s, p, *n, false)));
        }
    }
    out
}

/// An imported drawing doesn't follow our layout: pair paragraphs with nodes by their text, in
/// order, and only where as many paragraphs as nodes have it.
fn slots_by_text(d: &Diagram, shapes: &[Shape]) -> Vec<Slot> {
    let mut shown: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (s, sh) in shapes.iter().enumerate() {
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

/// The marks on the text of each node of `d`, as `shapes` show it.
pub(super) fn capture(d: &Diagram, shapes: &[Shape]) -> Vec<NodeMarks> {
    let mut out = vec![NodeMarks::default(); d.nodes.len()];
    for (s, p, n, title) in slots(d, shapes) {
        let (Some(para), Some(node)) = (paragraph(shapes, s, p), out.get_mut(n)) else { continue };
        if para.runs.iter().any(|r| r.kind != RunKind::Text) {
            continue;
        }
        let into = if title { &mut node.title } else { &mut node.text };
        if into.is_empty() && para.runs.iter().any(|r| run_marks(&r.props) != RunProps::default()) {
            *into = para.runs.iter().map(|r| (r.text.clone(), run_marks(&r.props))).collect();
        }
    }
    out
}

/// Marks for a replaced outline: nodes keeping their text keep theirs; the rest pair up in order
/// when as many are left on both sides (renamed nodes).
pub(super) fn realign(old: &[DiagramNode], new: &[DiagramNode], mut marks: Vec<NodeMarks>) -> Vec<NodeMarks> {
    marks.resize_with(old.len(), NodeMarks::default);
    let mut by_text: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (i, n) in old.iter().enumerate() {
        by_text.entry(&n.text).or_default().push_back(i);
    }
    let from: Vec<Option<usize>> = new.iter().map(|n| by_text.get_mut(n.text.as_str()).and_then(VecDeque::pop_front)).collect();
    let mut left: Vec<usize> = by_text.into_values().flatten().collect();
    left.sort_unstable();
    let renamed = left.len() == from.iter().filter(|f| f.is_none()).count();
    let mut left = left.into_iter().filter(|_| renamed);
    from.into_iter().map(|f| f.or_else(|| left.next()).and_then(|i| marks.get_mut(i)).map(std::mem::take).unwrap_or_default()).collect()
}

/// Whether text may be cut before character `i` without splitting a word (scripts written without
/// spaces may be cut anywhere).
fn word_edge(s: &[char], i: usize) -> bool {
    let inside = |c: char| c.is_alphanumeric() && c < '\u{2E80}';
    match (i.checked_sub(1).and_then(|k| s.get(k)), s.get(i)) {
        (Some(a), Some(b)) => !inside(*a) || !inside(*b),
        _ => true,
    }
}

/// The marks of each character of `text`: the unchanged words at its start and end keep theirs.
/// Typed text takes the language of its neighbour, and a link only inside one.
fn char_marks(runs: &Runs, text: &[char]) -> Vec<RunProps> {
    let old: Vec<char> = runs.iter().flat_map(|(t, _)| t.chars()).collect();
    let marks: Vec<&RunProps> = runs.iter().flat_map(|(t, m)| t.chars().map(move |_| m)).collect();
    let (m, n) = (old.len(), text.len());
    let mut head = old.iter().zip(text).take_while(|(a, b)| a == b).count();
    while head > 0 && !(word_edge(&old, head) && word_edge(text, head)) {
        head -= 1;
    }
    let mut tail = old.iter().rev().zip(text.iter().rev()).take_while(|(a, b)| a == b).count().min(m.min(n) - head);
    while tail > 0 && !(word_edge(&old, m - tail) && word_edge(text, n - tail)) {
        tail -= 1;
    }
    let before = head.checked_sub(1).and_then(|k| marks.get(k)).copied();
    let after = marks.get(m - tail).copied();
    let mut typed = before.or(after).cloned().unwrap_or_default();
    if before != after {
        typed.link = None;
        typed.hover = None;
    }
    let mut out: Vec<RunProps> = marks.iter().take(head).map(|p| (*p).clone()).collect();
    out.resize(n - tail, typed);
    out.extend(marks.iter().skip(m - tail).map(|p| (*p).clone()));
    out
}

/// The layout's one run split where the marks change, each part keeping the layout's size and
/// colour.
fn marked_runs(layout: &Run, runs: &Runs) -> Vec<Run> {
    let chars: Vec<char> = layout.text.chars().collect();
    let mut parts: Vec<(String, RunProps)> = vec![];
    for (c, m) in chars.iter().zip(char_marks(runs, &chars)) {
        match parts.last_mut() {
            Some((text, last)) if *last == m => text.push(*c),
            _ => parts.push((c.to_string(), m)),
        }
    }
    parts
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
pub(super) fn restore(d: &Diagram, shapes: &mut [Shape], marks: &[NodeMarks]) {
    for (s, p, n, title) in slots(d, shapes) {
        let Some(node) = marks.get(n) else { continue };
        let runs = if title { &node.title } else { &node.text };
        let Some(para) = shapes.get_mut(s).and_then(|sh| sh.text.as_mut()).and_then(|b| b.paragraphs.get_mut(p)) else { continue };
        let [run] = para.runs.as_slice() else { continue };
        if run.kind == RunKind::Text && !run.text.is_empty() && !runs.is_empty() {
            para.runs = marked_runs(run, runs);
        }
    }
}
