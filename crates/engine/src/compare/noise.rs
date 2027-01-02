//! What saving a file may rewrite in an object without changing it: numbers are rounded, outlines
//! rescaled, angles turned a full circle, and the parts it keeps renumbered.

use std::borrow::Cow;
use std::collections::HashMap;

use deckcraft_model::{MediaId, Shape};
use serde_json::{Map, Value};

use crate::media_refs::visit_mut;

/// Give the objects of `rev` that only differ in how they were written the values of their match.
/// `media` maps each repeated picture or file of the open presentation to its first copy.
pub fn settle(cur: &[Shape], rev: &mut [Shape], media: &HashMap<MediaId, MediaId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for r in rev {
        let Some(c) = cur.iter().find(|c| c.id == r.id) else { continue };
        if c == r {
            continue;
        }
        let mut first = c.clone();
        visit_mut::shape(&mut first, &mut |id: &mut MediaId| *id = media.get(id).copied().unwrap_or(*id));
        if let (Ok(a), Ok(b)) = (serde_json::to_value(&first), serde_json::to_value(&*r))
            && same(&a, &b, "")
        {
            *r = c.clone();
        } else if let Some(ch) = r.children_mut() {
            settle(c.children(), ch, media, depth + 1);
        }
    }
}

fn same(a: &Value, b: &Value, key: &str) -> bool {
    match (a, b) {
        _ if a == b => true,
        (Value::Number(x), Value::Number(y)) => {
            let (Some(x), Some(y)) = (x.as_f64(), y.as_f64()) else { return false };
            let turn = (x - y).rem_euclid(360.0);
            // Below 1 are fractions and other small amounts, where a thousandth is an edit.
            let rounding = if x.abs().max(y.abs()) < 1.0 { 1e-4 } else { 1e-3 };
            (x - y).abs() < rounding || (key == "rot" && turn.min(360.0 - turn) < 1e-3)
        }
        // The plain grid by its name in a presentation and by its id in a .pptx.
        (Value::String(x), Value::String(y)) if key == "style" => {
            [x, y].iter().all(|s| matches!(s.as_str(), "grid" | "{5940675A-B579-460E-94D1-54222C63F5DA}"))
        }
        (Value::Array(x), Value::Array(y)) => {
            // `parts` of a kept object: relationship id, type, content.
            let from = usize::from(key == "part" && x.len() == 3);
            // A chart's data is written in full.
            if matches!(key, "values" | "xValues" | "sizes") {
                return false;
            }
            if key != "parts" {
                return x.len() == y.len() && x.iter().zip(y).skip(from).all(|(x, y)| same(x, y, ""));
            }
            // Without the preview when only one of the two has it.
            let added = x.iter().any(preview) != y.iter().any(preview);
            let files = |v: &'_ [Value]| -> Vec<Value> {
                let mut v: Vec<_> = v.iter().filter(|p| !(added && preview(p))).cloned().collect();
                v.sort_by_key(|p| p.get(1).and_then(Value::as_str).map(str::to_string));
                v
            };
            let (x, y) = (files(x), files(y));
            x.len() == y.len() && x.iter().zip(&y).all(|(x, y)| same(x, y, "part"))
        }
        (Value::Object(x), Value::Object(y)) if key == "kept" => ["parts", "rels"].iter().all(|k| kept(x.get(*k), y.get(*k))),
        (Value::Object(x), Value::Object(y)) => {
            let path = outline(x).zip(outline(y));
            let drawn = path.as_ref().is_some_and(|(p, q)| p.len() == q.len() && p.iter().zip(q).all(|(p, q)| p.near(q)));
            x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))).all(|k| match (k.as_str(), x.get(k), y.get(k)) {
                ("w" | "h" | "d", ..) if drawn => true,
                ("raw" | "xml", Some(Value::String(a)), Some(Value::String(b))) => {
                    // Reading XML makes every line end one line feed.
                    let lines = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
                    let (x, y, a2, b2) = (links(x), links(y), lines(a), lines(b));
                    let (c, d) = (markup(&a2, &x, true), markup(&b2, &y, true));
                    // A save gives an object the picture it is shown with when it has none. When both
                    // have one, a change to it is an edit.
                    a == b && x == y || c == d || has_picture(&c) != has_picture(&d) && markup(&a2, &x, false) == markup(&b2, &y, false)
                }
                (k, a, b) => same(a.unwrap_or(&Value::Null), b.unwrap_or(&Value::Null), k),
            })
        }
        _ => false,
    }
}

/// The picture an object is shown with, which is also in its `preview`: a save adds it to the parts.
fn preview(part: &Value) -> bool {
    part.get(1).and_then(Value::as_str).is_some_and(|t| t.ends_with("/image"))
}

/// The parts a chart or object brings along, whatever they are called in each file. What a link out
/// of the file points at is not such a name.
fn kept(a: Option<&Value>, b: Option<&Value>) -> bool {
    let list = |v: Option<&Value>| -> Vec<Value> {
        let mut v = v.and_then(Value::as_array).cloned().unwrap_or_default();
        for o in v.iter_mut().filter_map(Value::as_object_mut) {
            let external = o.get("external").and_then(Value::as_bool) == Some(true);
            for name in ["name", "part", "target", "id"].iter().filter(|n| !external || **n != "target") {
                o.remove(*name);
            }
        }
        v
    };
    let (a, b) = (list(a), list(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| same(a, b, ""))
}

/// What each relationship id in the XML of a chart or object stands for: where a link out of the file
/// goes, the media item of a part, or the place of a chart's relationship among them, which
/// [`kept`] compares in order.
fn links(o: &Map<String, Value>) -> HashMap<&str, Cow<'_, str>> {
    fn list(v: Option<&Value>) -> &[Value] {
        v.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
    }
    let rels = list(o.get("kept").and_then(|k| k.get("rels"))).iter().enumerate().filter_map(|(i, r)| {
        let out = r.get("external").and_then(Value::as_bool) == Some(true);
        let to = r.get("target").and_then(Value::as_str).filter(|_| out).map_or_else(|| i.to_string().into(), Cow::Borrowed);
        Some((r.get("id")?.as_str()?, to))
    });
    let parts = list(o.get("parts")).iter().filter_map(|p| Some((p.get(0)?.as_str()?, p.get(2)?.to_string().into())));
    rels.chain(parts).collect()
}

/// Whether the `markup` of an object has the picture it is shown with.
fn has_picture(markup: &[Cow<'_, str>]) -> bool {
    markup.iter().any(|t| t == "p:pic")
}

/// The tags, attributes and texts of an XML part, without its declaration, the ids that only hold
/// within a file and the white space that only sets it out. The picture it is shown with is there
/// only if `pictures` says so. A relationship id is what it stands for in `links`.
fn markup<'a>(xml: &'a str, links: &HashMap<&str, Cow<'a, str>>, pictures: bool) -> Vec<Cow<'a, str>> {
    let mut rest = xml.trim_start_matches('\u{feff}');
    let mut out = vec![];
    let mut picture = false;
    let mut opened = false;
    while !rest.is_empty() {
        let (text, tag) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
        let end = tag_end(tag);
        let (tag, after) = tag.split_at(end);
        rest = after;
        // White space alone is a text only when it is all an element holds.
        if !picture && (!text.trim_ascii().is_empty() || (!text.is_empty() && opened && tag.starts_with("</"))) {
            out.push(text.into());
        }
        opened = false;
        if tag.starts_with("<?") {
            continue;
        }
        if tag.starts_with("<!") {
            if !picture {
                out.push(tag.into());
            }
            continue;
        }
        let inside = tag.trim_start_matches('<').trim_end_matches('>');
        let closed = inside.ends_with('/');
        let mut parts = attributes(inside.trim_end_matches('/'));
        let name = parts.next().unwrap_or_default();
        match name {
            "p:pic" if !pictures => picture = !closed,
            "/p:pic" if !pictures => picture = false,
            _ if picture => {}
            _ => {
                out.push(name.into());
                // A save numbers that picture anew.
                for t in parts.filter(|t| !t.starts_with("spid=") && !(name == "p:cNvPr" && t.starts_with("id="))) {
                    match t.split_once('=').filter(|_| t.starts_with("r:")) {
                        Some((name, id)) => {
                            if let Some(to) = links.get(id.trim_matches(['"', '\''])) {
                                out.extend([name.into(), to.clone()]);
                            }
                        }
                        None => out.push(t.into()),
                    }
                }
                if closed {
                    out.push("/".into());
                } else if name.starts_with('/') {
                    out.pop();
                    out.push("/".into());
                } else {
                    opened = true;
                }
            }
        }
    }
    out
}

/// Where the markup that `s` starts with ends: a `>` inside a quoted value, a comment or a CDATA
/// section doesn't end it.
fn tag_end(s: &str) -> usize {
    for (open, close) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
        if s.starts_with(open) {
            return s.find(close).map_or(s.len(), |i| i + close.len());
        }
    }
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if q == c => quote = None,
            Some(_) => {}
            None if c == '>' => return i + 1,
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None => {}
        }
    }
    s.len()
}

/// The name of a tag and its attributes, split at the white space outside quotes.
fn attributes(tag: &str) -> impl Iterator<Item = &str> {
    let mut quote = None;
    tag.split(move |c: char| {
        match quote {
            Some(q) if q == c => quote = None,
            None if matches!(c, '"' | '\'') => quote = Some(c),
            _ => {}
        }
        quote.is_none() && c.is_ascii_whitespace()
    })
    .filter(|t| !t.is_empty())
}

enum Step<'a> {
    Op(&'a str),
    At(f64),
}

impl Step<'_> {
    fn near(&self, other: &Self) -> bool {
        match (self, other) {
            (Step::Op(a), Step::Op(b)) => a == b,
            (Step::At(a), Step::At(b)) => (a - b).abs() < 2e-3,
            _ => false,
        }
    }
}

/// A path as fractions of its own box; `None` when it isn't one, or has arcs.
fn outline(o: &Map<String, Value>) -> Option<Vec<Step<'_>>> {
    let size = [o.get("w")?.as_f64()?, o.get("h")?.as_f64()?].map(|n| if n > 0.0 { n } else { 1.0 });
    let mut sides = size.iter().cycle();
    o.get("d")?
        .as_str()?
        .split_ascii_whitespace()
        .map(|t| match t.parse::<f64>() {
            Ok(n) => sides.next().map(|side| Step::At(n / side)),
            Err(_) => "MLCQZ".contains(t).then_some(Step::Op(t)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::same;

    #[test]
    fn what_a_save_rewrites_is_not_a_change() {
        let ole = |spid: &str, id: &str, extra: &str| json!({"xml": format!("<p:oleObj{spid} name=\"Equation\" r:id=\"{id}\"><p:embed/>{extra}</p:oleObj>")});
        let picture = "<p:pic><p:nvPicPr/><a:blip r:embed=\"rId4\"/></p:pic>";
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let (object, image) = (format!("{rel}/oleObject"), format!("{rel}/image"));
        let shown = |id: &str, pic: &str| {
            let number = pic.trim_start_matches("rId");
            let xml = format!("<p:oleObj r:id=\"{id}\"><p:pic><p:cNvPr id=\"{number}\" name=\"\"/><a:blip r:embed=\"{pic}\"/></p:pic></p:oleObj>");
            json!({"xml": xml, "parts": [[id, object, 7], [pic, image, 8]]})
        };
        let linked = |a: &str, b: &str| {
            let rel = |id: &str, to: &str| json!({"id": id, "target": format!("https://example.com/{to}"), "external": true});
            json!({"raw": format!("<a:hlinkClick r:id=\"{a}\"/><a:hlinkClick r:id=\"{b}\"/>"), "kept": {"rels": [rel(a, "a"), rel(b, "b")]}})
        };
        for (a, b) in [
            (linked("rId1", "rId2"), linked("rId7", "rId3")),
            (json!({"rot": -10.0, "insetL": 5.400002502677223}), json!({"rot": 350.0, "insetL": 5.4})),
            (json!({"w": 320.0, "h": 240.0, "d": "M 0 240 L 160 0 Z"}), json!({"w": 100000.0, "h": 75000.0, "d": "M 0 75000 L 50000 0 Z"})),
            (ole(" spid=\"_x0000_s92162\"", "rId4", ""), ole("", "rId3", picture)),
            (json!({"parts": [["rId4", object, 7]]}), json!({"parts": [["rId3", object, 7], ["rId4", image, 8]]})),
            (shown("rId4", "rId5"), shown("rId2", "rId9")),
            (json!({"raw": "<?xml version=\"1.0\"?>\r\n<c:chart/>"}), json!({"raw": "<?xml version=\"1.0\"?>\n<c:chart/>"})),
            (json!({"xml": "<a:p>\n  <a:r  b=\"1\"></a:r>\n</a:p>"}), json!({"xml": "<a:p><a:r b=\"1\"/></a:p>"})),
            (json!({"raw": "<c:v>Dec\r\n2016</c:v><c:v>\r\n</c:v>"}), json!({"raw": "<c:v>Dec\n2016</c:v><c:v>\n</c:v>"})),
            (
                json!({"kept": {"rels": [{"id": "rId1", "target": "../embeddings/a.xlsx", "external": false}]}}),
                json!({"kept": {"rels": [{"id": "rId2", "target": "../embeddings/b.xlsx", "external": false}]}}),
            ),
            (
                json!({"kept": {"parts": [{"name": "ppt/charts/colors1.xml", "data": "x"}]}}),
                json!({"kept": {"parts": [{"name": "ppt/charts/kept2.xml", "data": "x"}]}}),
            ),
        ] {
            assert!(same(&a, &b, ""), "{a}\n{b}");
        }
    }

    #[test]
    fn an_edit_is_a_change() {
        let ole = |space: &str| json!({"xml": format!("<p:oleObj name=\"A {space}B\"/>")});
        let after_picture = |pic: &str, name: &str| json!({"xml": format!("<p:oleObj>{pic}<p:blipFill/></p:pic ><p:x name=\"{name}\"/></p:oleObj>")});
        // Which of its links or parts each reference names.
        let chart = |a: &str, b: &str, external: bool| {
            let rel = |id: &str| json!({"id": id, "target": format!("to {id}"), "external": external});
            json!({"raw": format!("<a:hlinkClick r:id=\"{a}\"/><a:hlinkClick r:id=\"{b}\"/>"), "kept": {"rels": [rel("rId1"), rel("rId2")]}})
        };
        let object =
            |a: &str, b: &str| json!({"xml": format!("<x r:a=\"{a}\" r:b=\"{b}\"/>"), "parts": [["rId1", "x/data", 7], ["rId2", "x/data", 8]]});
        // An object with the picture it is shown with, before and after an edit to that picture.
        let shown = |crop: &str, width: u32, image: u32| {
            let pic = format!("<p:pic><p:blipFill><a:blip r:embed=\"rId5\"/>{crop}</p:blipFill><p:spPr><a:ext cx=\"{width}\"/></p:spPr></p:pic>");
            json!({"xml": format!("<p:oleObj r:id=\"rId4\">{pic}</p:oleObj>"), "parts": [["rId4", "x/oleObject", 7], ["rId5", "x/image", image]]})
        };
        assert!(same(&shown("", 9, 8), &shown("", 9, 8), ""));
        for (a, b) in [
            (shown("", 9, 8), shown("<a:srcRect l=\"10000\"/>", 9, 8)),
            (shown("<a:srcRect l=\"10000\"/>", 9, 8), shown("<a:srcRect l=\"20000\"/>", 9, 8)),
            (shown("", 9, 8), shown("", 10, 8)),
            (shown("", 9, 8), shown("", 9, 6)),
            (chart("rId1", "rId2", true), chart("rId2", "rId1", true)),
            (chart("rId1", "rId2", false), chart("rId2", "rId1", false)),
            (object("rId1", "rId2"), object("rId2", "rId1")),
            (json!({"rot": 10.0}), json!({"rot": 350.0})),
            (json!({"insetL": 5.4}), json!({"insetL": 365.4})),
            (json!({"w": 320.0, "h": 240.0, "d": "M 0 240 L 160 0 Z"}), json!({"w": 320.0, "h": 240.0, "d": "M 0 240 L 170 0 Z"})),
            (json!({"xml": "<p:oleObj r:id=\"rId4\" name=\"A\"/>"}), json!({"xml": "<p:oleObj r:id=\"rId4\" name=\"B\"/>"})),
            (json!({"parts": [["rId4", "x/oleObject", 7]]}), json!({"parts": [["rId4", "x/oleObject", 8]]})),
            (json!({"kept": {"parts": [{"name": "a", "data": "x"}]}}), json!({"kept": {"parts": [{"name": "a", "data": "y"}]}})),
            (json!({"anchor": null}), json!({"anchor": "middle"})),
            (json!({"alpha": 0.0005}), json!({"alpha": 0.0012})),
            (json!({"values": [10.0005]}), json!({"values": [10.0012]})),
            (ole(""), ole(" ")),
            (json!({"xml": "<a:t>A B</a:t>"}), json!({"xml": "<a:t>A  B</a:t>"})),
            (json!({"xml": "<a:t></a:t>"}), json!({"xml": "<a:t> </a:t>"})),
            (after_picture("<p:pic>", "A"), after_picture("<p:pic>", "B")),
            (after_picture("\n<p:pic a=\">\">", "A"), after_picture("\n<p:pic a=\">\">", "B")),
            (
                json!({"kept": {"rels": [{"id": "rId1", "target": "https://example.com/a", "external": true}]}}),
                json!({"kept": {"rels": [{"id": "rId1", "target": "https://example.com/b", "external": true}]}}),
            ),
        ] {
            assert!(!same(&a, &b, ""), "{a}\n{b}");
        }
    }
}
