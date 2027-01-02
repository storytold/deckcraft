use super::paint::layout_items;
use super::{Diagram, DiagramNode, MAX_LEVEL, MAX_SHAPES, Shape, Xfrm};

/// Nodes from text lines: each leading tab is one outline level.
pub fn nodes_from_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<DiagramNode> {
    lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let tabs = l.chars().take_while(|c| *c == '\t').count();
            DiagramNode {
                text: l.trim().to_string(),
                level: u8::try_from(tabs).unwrap_or(MAX_LEVEL).min(MAX_LEVEL),
                picture: None,
                assistant: false,
                title: String::new(),
                ..Default::default()
            }
        })
        .collect()
}

/// Levels made consistent: the first node is top level and no node is more than one level
/// deeper than the node before it.
pub fn normalize(nodes: &mut [DiagramNode]) {
    let mut prev: Option<u8> = None;
    for n in nodes.iter_mut() {
        n.level = match prev {
            None => 0,
            Some(p) => n.level.min(p.saturating_add(1)).min(MAX_LEVEL),
        };
        prev = Some(n.level);
    }
}

/// Index one past the last descendant of node `i`.
fn subtree_end(nodes: &[DiagramNode], i: usize) -> usize {
    let lv = nodes.get(i).map(|n| n.level).unwrap_or(0);
    let mut j = i + 1;
    while nodes.get(j).is_some_and(|n| n.level > lv) {
        j += 1;
    }
    j
}

/// Add a node next to node `index` (PowerPoint's Add Shape After/Before/Below/Above). Returns the
/// new node's index.
pub fn add(nodes: &mut Vec<DiagramNode>, index: Option<usize>, position: &str, text: &str) -> usize {
    let Some(i) = index.filter(|i| *i < nodes.len()) else {
        nodes.push(DiagramNode { text: text.into(), level: 0, picture: None, assistant: false, title: String::new(), ..Default::default() });
        return nodes.len() - 1;
    };
    let lv = nodes[i].level;
    let (at, level) = match position {
        "before" => (i, lv),
        "below" => (subtree_end(nodes, i), (lv + 1).min(MAX_LEVEL)),
        "above" => {
            let end = subtree_end(nodes, i);
            for n in &mut nodes[i..end] {
                n.level = (n.level + 1).min(MAX_LEVEL);
            }
            (i, lv)
        }
        "assistant" => (i + 1, (lv + 1).min(MAX_LEVEL)),
        _ => (subtree_end(nodes, i), lv),
    };
    nodes.insert(
        at,
        DiagramNode { text: text.into(), level, picture: None, assistant: position == "assistant", title: String::new(), ..Default::default() },
    );
    at
}

/// Remove node `i`; its sub-points move up one level.
pub fn remove(nodes: &mut Vec<DiagramNode>, i: usize) -> bool {
    if i >= nodes.len() {
        return false;
    }
    let end = subtree_end(nodes, i);
    for n in &mut nodes[i + 1..end] {
        n.level = n.level.saturating_sub(1);
    }
    nodes.remove(i);
    normalize(nodes);
    true
}

/// Move node `i` and its sub-points one level up. False when it is already top level.
pub fn promote_node(nodes: &mut [DiagramNode], i: usize) -> bool {
    if nodes.get(i).is_none_or(|n| n.level == 0) {
        return false;
    }
    let end = subtree_end(nodes, i);
    for n in &mut nodes[i..end] {
        n.level -= 1;
    }
    true
}

/// Move node `i` and its sub-points one level down, under the node before it. False when there is
/// nothing to go under.
pub fn demote_node(nodes: &mut [DiagramNode], i: usize) -> bool {
    let (Some(prev), Some(cur)) = (i.checked_sub(1).and_then(|p| nodes.get(p)), nodes.get(i)) else { return false };
    if cur.level > prev.level || cur.level >= MAX_LEVEL {
        return false;
    }
    let end = subtree_end(nodes, i);
    if nodes[i..end].iter().any(|n| n.level >= MAX_LEVEL) {
        return false;
    }
    for n in &mut nodes[i..end] {
        n.level += 1;
    }
    true
}

/// A generated shape and the nodes whose text it shows (none for arrows and lines).
pub(super) type Item = (Shape, Vec<usize>);

/// Top-level nodes, each with its sub-points.
pub(super) fn groups(d: &Diagram) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = vec![];
    for (i, n) in d.nodes.iter().enumerate() {
        match out.last_mut() {
            Some(g) if n.level > 0 => g.push(i),
            _ => out.push(vec![i]),
        }
    }
    out.truncate(MAX_SHAPES);
    out
}

/// A child shape and the node text it shows: one node per paragraph, or a job title box.
pub(super) struct Owned {
    pub shape: usize,
    pub nodes: Vec<usize>,
    pub title: bool,
}

fn same_place(a: &Xfrm, b: &Xfrm) -> bool {
    [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)].iter().all(|(a, b)| (a - b).abs() < 0.5)
}

/// Which of `children` (in a group whose child space is `area`) shows which node, whatever their
/// stacking order (`arrange.reorder` changes it). Boxes still where the layout puts them go by
/// place. Once one was moved, they go by the ids the layout gave them, in order; `false` says that
/// pairing is a guess, because the boxes were restacked as well, their number changed, their ids
/// have a gap, or an unmoved box sits at another one's place.
pub(super) fn owners(d: &Diagram, area: Xfrm, children: &[Shape]) -> (Vec<Owned>, bool) {
    // Each layout box with text, and what it shows. A job title box follows its one-node shape.
    let mut last = None;
    let items: Vec<(usize, Option<Xfrm>, Option<(Vec<usize>, bool)>)> = layout_items(d, area)
        .into_iter()
        .enumerate()
        .map(|(k, (sh, idx))| {
            let previous = std::mem::replace(&mut last, if let [i] = idx.as_slice() { Some(*i) } else { None });
            let shows = if !idx.is_empty() {
                Some((idx, false))
            } else if d.kind == "nameTitleOrgChart" && sh.text.is_some() {
                previous.map(|n| (vec![n], true))
            } else {
                None
            };
            (k, sh.xfrm, shows)
        })
        .collect();
    let by_place: Option<Vec<usize>> = items
        .iter()
        .filter(|(_, _, shows)| shows.is_some())
        .map(|(_, at, _)| {
            let mut found = children
                .iter()
                .enumerate()
                .filter(|(_, c)| c.text.is_some() && c.xfrm.as_ref().zip(at.as_ref()).is_some_and(|(a, b)| same_place(a, b)));
            found.next().filter(|_| found.next().is_none()).map(|(s, _)| s)
        })
        .collect();
    let mut by_id: Vec<usize> = (0..children.len()).collect();
    // Ids are given out in layout order and stay with a box that is moved or restacked. Where they
    // disagree with the places (two boxes swapped), neither says who owns what.
    let ascending =
        |order: &[usize]| order.windows(2).all(|w| matches!(w, [a, b] if children.get(*a).map(|c| c.id.0) < children.get(*b).map(|c| c.id.0)));
    by_id.sort_by_key(|&s| children.get(s).map(|c| c.id.0));
    // The layout and copying give out ids without a gap. A gap means that a box was deleted and another
    // added, such as a duplicate, which sits a little off and so looks like a moved box.
    let id_at = |s: Option<&usize>| s.and_then(|&s| children.get(s)).map(|c| c.id.0 as usize);
    let ids_in_a_row = id_at(by_id.first()).zip(id_at(by_id.last())).is_some_and(|(a, b)| b.checked_sub(a) == children.len().checked_sub(1));
    // A box that wasn't moved must sit at its own item's place, not at another's: otherwise one box
    // was deleted and another duplicated, or an older copy got new ids in stacking order.
    let at_item = |s: usize, k: usize| {
        let at = |x: Option<&Xfrm>| children.get(s).and_then(|c| c.xfrm.as_ref()).zip(x).is_some_and(|(a, b)| same_place(a, b));
        items.get(k).is_some_and(|i| at(i.1.as_ref())) || !items.iter().any(|i| at(i.1.as_ref()))
    };
    let sure = match &by_place {
        Some(order) => ascending(order),
        None => {
            children.len() == items.len()
                && ascending(&(0..children.len()).collect::<Vec<_>>())
                && ids_in_a_row
                && by_id.iter().enumerate().all(|(k, &s)| at_item(s, k))
        }
    };
    let mut placed = by_place.map(Vec::into_iter);
    let out = items
        .into_iter()
        .filter_map(|(k, _, shows)| {
            let (nodes, title) = shows?;
            let shape = match &mut placed {
                Some(p) => p.next(),
                None => by_id.get(k).copied(),
            }?;
            Some(Owned { shape, nodes, title })
        })
        .collect();
    (out, sure)
}

/// Read text typed into the diagram's shapes back into its nodes. Nothing is read where the pairing
/// of boxes and nodes is a guess: the text would rename another node.
pub(super) fn sync_text(d: &mut Diagram, area: Xfrm, children: &[Shape]) {
    if d.imported {
        return;
    }
    let (owned, sure) = owners(d, area, children);
    if !sure {
        return;
    }
    for Owned { shape, nodes, title } in owned {
        let Some(body) = children.get(shape).and_then(|c| c.text.as_ref()) else { continue };
        if body.paragraphs.len() != nodes.len() {
            continue;
        }
        for (p, i) in body.paragraphs.iter().zip(nodes) {
            if let Some(n) = d.nodes.get_mut(i) {
                if title {
                    n.title = p.text();
                } else {
                    n.text = p.text();
                }
            }
        }
    }
}
