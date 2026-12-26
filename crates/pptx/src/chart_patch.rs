//! New data in an imported chart's own XML. A chart rebuilt from the model keeps only what the
//! model holds, so number formats, text sizes and an automatic title would be lost.

use craft_drawingml::{chart as cd_chart, xmlx};
use craft_opc::{Rels, normalize, rels_path};
use craft_xml::{El, Local, Node};
use deckcraft_model::Chart;
use deckcraft_model::chart::ChartKept;
use std::collections::{HashMap, HashSet};

/// `new` (that is `old` with other series names, values or categories) written into `old`'s kept
/// chart part. `None` when the part can't take it: there is none, the model already differs from
/// it, the number of series changed, or a cache isn't one of the shapes handled here.
///
/// When no name, value or category differs, `old` is returned as it is. Otherwise the link to the
/// embedded workbook is dropped, because the workbook still has the old data.
pub fn replace_chart_data(old: &Chart, new: &Chart) -> Option<Chart> {
    let raw = old.raw.as_deref()?;
    if old.verbatim || old.series.len() != new.series.len() || old.category_levels != new.category_levels {
        return None;
    }
    // Only a part that still says what the model says may stand in for it.
    let mut read = read_part(raw)?;
    read.raw.clone_from(&old.raw);
    read.kept.clone_from(&old.kept);
    if read != *old {
        return None;
    }
    // Nothing changed: the workbook still matches the part, so the chart stays as it is.
    if old.categories == new.categories && old.series.iter().zip(&new.series).all(|(a, b)| a.name == b.name && a.values == b.values) {
        return Some(old.clone());
    }

    let mut root = xmlx::parse(raw.as_bytes()).ok()?;
    let mut workbook = vec![];
    drop_external_data(&mut root, &mut workbook);
    let plot = root.child_mut(Local("chart"))?.child_mut(Local("plotArea"))?;
    let series = plot.elements_mut().filter(|g| g.local().ends_with("Chart")).flat_map(|g| g.elements_mut().filter(|s| s.local() == "ser"));
    let mut patched = 0;
    for (i, ser) in series.enumerate() {
        let (was, is) = (old.series.get(i)?, new.series.get(i)?);
        if was.name != is.name {
            set_name(ser, &is.name)?;
        }
        if was.values != is.values {
            let val = if ser.child(Local("val")).is_some() { "val" } else { "yVal" };
            let cache = cache_mut(ser.child_mut(Local(val))?, "numRef", "numCache", "numLit")?;
            set_points(cache, &is.values.iter().map(|v| v.map(|v| v.to_string())).collect::<Vec<_>>())?;
        }
        if old.categories != new.categories {
            // Number and date caches, and multi-level ones, are left to the rebuild.
            let cache = cache_mut(ser.child_mut(Local("cat"))?, "strRef", "strCache", "strLit")?;
            set_points(cache, &new.categories.iter().cloned().map(Some).collect::<Vec<_>>())?;
        }
        patched += 1;
    }
    if patched != new.series.len() {
        return None;
    }

    let xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n{}", root.to_xml());
    let mut out = read_part(&xml)?;
    let took = out.categories == new.categories
        && out.series.len() == new.series.len()
        && out.series.iter().zip(&new.series).all(|(a, b)| a.name == b.name && a.values == b.values);
    if !took {
        return None;
    }
    out.raw = Some(xml);
    out.kept.clone_from(&old.kept);
    // Part names are compared the way the writer does (case-insensitive, no leading `/`), and a part
    // that another relationship of the chart or of a kept part still reaches stays.
    let stale: Vec<String> = out.kept.rels.iter().filter(|r| !r.external && workbook.contains(&r.id)).map(|r| normalize(&r.part)).collect();
    out.kept.rels.retain(|r| !workbook.contains(&r.id));
    let used = reached(&out.kept, &stale);
    // A part that goes takes its own relationships with it.
    let gone: HashSet<String> = stale.iter().filter(|n| !used.contains(*n)).flat_map(|n| [n.clone(), normalize(&rels_path(n))]).collect();
    out.kept.parts.retain(|p| !gone.contains(&normalize(&p.name)));
    Some(out)
}

/// The parts `kept` still reaches: from the chart's relationships and from the own `.rels` of every
/// kept part. A `stale` part's `.rels` count only once something else reaches it.
fn reached(kept: &ChartKept, stale: &[String]) -> HashSet<String> {
    let parts: HashMap<String, &[u8]> = kept.parts.iter().map(|p| (normalize(&p.name), p.bytes.as_slice())).collect();
    let mut used: HashSet<String> = kept.rels.iter().filter(|r| !r.external).map(|r| normalize(&r.part)).collect();
    let mut queue: Vec<String> = parts.keys().filter(|n| !stale.contains(n) || used.contains(*n)).cloned().collect();
    while let Some(source) = queue.pop() {
        let Some(rels) = parts.get(&normalize(&rels_path(&source))) else { continue };
        // Over the import byte budget the bytes are missing: what this part needs is unknown.
        if rels.is_empty() {
            used.extend(stale.iter().cloned());
        }
        // A target may name a part with its `%hh` escapes or decoded: the stored name decides.
        let stored = |name: &str| Some(normalize(name)).filter(|n| parts.contains_key(n));
        for r in Rels::parse_in(rels, &source, stored).list.into_iter().filter(|r| !r.external) {
            let target = normalize(&r.target);
            if used.insert(target.clone()) && stale.contains(&target) {
                queue.push(target);
            }
        }
    }
    used
}

/// Removes the links to the embedded workbook, also those inside `mc:AlternateContent`, and
/// collects their relationship ids.
fn drop_external_data(el: &mut El, ids: &mut Vec<String>) {
    el.children.retain_mut(|n| {
        let Node::El(e) = n else { return true };
        if e.local() == "externalData" {
            ids.extend(e.attr_local("id").map(str::to_string));
            return false;
        }
        if matches!(e.local(), "AlternateContent" | "Choice" | "Fallback") {
            drop_external_data(e, ids);
        }
        true
    });
}

fn read_part(xml: &str) -> Option<Chart> {
    cd_chart::read::read_chart_xml(xml.as_bytes()).map(crate::convert::chart_from)
}

/// The cache of a data source (`c:val`, `c:cat`): under its reference, or the literal itself.
fn cache_mut<'a>(source: &'a mut El, reference: &str, cache: &str, literal: &str) -> Option<&'a mut El> {
    if source.child(Local(reference)).is_some() {
        source.child_mut(Local(reference))?.child_mut(Local(cache))
    } else {
        source.child_mut(Local(literal))
    }
}

fn set_name(ser: &mut El, name: &str) -> Option<()> {
    let tx = ser.child_mut(Local("tx"))?;
    if let Some(v) = tx.child_mut(Local("v")) {
        v.children = vec![Node::Text(name.to_string())];
        return Some(());
    }
    set_points(tx.child_mut(Local("strRef"))?.child_mut(Local("strCache"))?, &[Some(name.to_string())])
}

/// Replace a cache's points. A point keeps its own attributes (a `formatCode`), and the cache
/// its format and extensions.
fn set_points(cache: &mut El, values: &[Option<String>]) -> Option<()> {
    let prefix = match cache.prefix() {
        "" => String::new(),
        p => format!("{p}:"),
    };
    // By index: searching the old points for each new one is quadratic.
    let mut old: HashMap<String, El> = HashMap::new();
    for pt in cache.children(Local("pt")) {
        if let Some(idx) = pt.attr("idx") {
            old.entry(idx.to_string()).or_insert_with(|| pt.clone());
        }
    }
    cache.children.retain(|n| !matches!(n, Node::El(e) if e.local() == "pt"));
    cache.child_mut(Local("ptCount"))?.set_attr("val", values.len());
    let at = cache.children.iter().position(|n| matches!(n, Node::El(e) if e.local() == "extLst")).unwrap_or(cache.children.len());
    let points: Vec<Node> = values
        .iter()
        .enumerate()
        .filter_map(|(i, value)| {
            let value = value.as_ref()?;
            let idx = i.to_string();
            let mut pt = old.remove(&idx).unwrap_or_else(|| El::new(format!("{prefix}pt")).with_attr("idx", &idx));
            pt.children = vec![Node::El(El::new(format!("{prefix}v")).with_text(value.clone()))];
            Some(Node::El(pt))
        })
        .collect();
    cache.children.splice(at..at, points);
    Some(())
}
