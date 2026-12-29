//! What saving a file may rewrite in an object without changing it: numbers are rounded, outlines
//! rescaled, angles turned a full circle, and the parts it keeps renumbered.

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
            (x - y).abs() < 1e-3 || (key == "rot" && turn.min(360.0 - turn) < 1e-3)
        }
        (Value::String(x), Value::String(y)) if matches!(key, "raw" | "xml") => markup(x).eq(markup(y)),
        // The plain grid by its name in a presentation and by its id in a .pptx.
        (Value::String(x), Value::String(y)) if key == "style" => {
            [x, y].iter().all(|s| matches!(s.as_str(), "grid" | "{5940675A-B579-460E-94D1-54222C63F5DA}"))
        }
        (Value::Array(x), Value::Array(y)) => {
            // `parts` of a kept object: relationship id, type, content.
            let from = usize::from(key == "part" && x.len() == 3);
            if key != "parts" {
                return x.len() == y.len() && x.iter().zip(y).skip(from).all(|(x, y)| same(x, y, ""));
            }
            let files = |v: &'_ [Value]| -> Vec<Value> {
                {
                    let mut v: Vec<_> = v.iter().filter(|p| !preview(p)).cloned().collect();
                    v.sort_by_key(|p| p.get(1).and_then(Value::as_str).map(str::to_string));
                    v
                }
            };
            let (x, y) = (files(x), files(y));
            x.len() == y.len() && x.iter().zip(&y).all(|(x, y)| same(x, y, "part"))
        }
        (Value::Object(x), Value::Object(y)) if key == "kept" => ["parts", "rels"].iter().all(|k| kept(x.get(*k), y.get(*k))),
        (Value::Object(x), Value::Object(y)) => {
            let path = outline(x).zip(outline(y));
            let drawn = path.as_ref().is_some_and(|(p, q)| p.len() == q.len() && p.iter().zip(q).all(|(p, q)| p.near(q)));
            x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))).all(|k| {
                (drawn && matches!(k.as_str(), "w" | "h" | "d")) || same(x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), k)
            })
        }
        _ => false,
    }
}

/// The picture an object is shown with, which is also in its `preview`: a save adds it to the parts.
fn preview(part: &Value) -> bool {
    part.get(1).and_then(Value::as_str).is_some_and(|t| t.ends_with("/image"))
}

/// The parts a chart or object brings along, whatever they are called in each file.
fn kept(a: Option<&Value>, b: Option<&Value>) -> bool {
    let list = |v: Option<&Value>| -> Vec<Value> {
        let mut v = v.and_then(Value::as_array).cloned().unwrap_or_default();
        for o in v.iter_mut().filter_map(Value::as_object_mut) {
            for name in ["name", "part", "target", "id"] {
                o.remove(name);
            }
        }
        v
    };
    let (a, b) = (list(a), list(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| same(a, b, ""))
}

/// The pieces of an XML part, without its declaration, the picture it is shown with and the ids that only hold within a file.
fn markup(xml: &str) -> impl Iterator<Item = &str> {
    let body = xml.trim_start_matches('\u{feff}').trim_start();
    let body = if body.starts_with("<?xml") { body.split_once("?>").map_or(body, |(_, b)| b) } else { body };
    let mut picture = false;
    body.split_inclusive('>')
        .filter(move |t| {
            picture |= t.starts_with("<p:pic>");
            let keep = !picture;
            picture &= !t.ends_with("</p:pic>");
            keep
        })
        .flat_map(|t| t.split_ascii_whitespace())
        .map(|t| t.trim_end_matches(['>', '/']))
        .filter(|t| !t.is_empty() && !t.starts_with("r:") && !t.starts_with("spid="))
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
        for (a, b) in [
            (json!({"rot": -10.0, "insetL": 5.400002502677223}), json!({"rot": 350.0, "insetL": 5.4})),
            (json!({"w": 320.0, "h": 240.0, "d": "M 0 240 L 160 0 Z"}), json!({"w": 100000.0, "h": 75000.0, "d": "M 0 75000 L 50000 0 Z"})),
            (ole(" spid=\"_x0000_s92162\"", "rId4", ""), ole("", "rId3", picture)),
            (json!({"parts": [["rId4", object, 7]]}), json!({"parts": [["rId3", object, 7], ["rId4", image, 8]]})),
            (json!({"raw": "<?xml version=\"1.0\"?>\r\n<c:chart/>"}), json!({"raw": "<?xml version=\"1.0\"?>\n<c:chart/>"})),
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
        for (a, b) in [
            (json!({"rot": 10.0}), json!({"rot": 350.0})),
            (json!({"insetL": 5.4}), json!({"insetL": 365.4})),
            (json!({"w": 320.0, "h": 240.0, "d": "M 0 240 L 160 0 Z"}), json!({"w": 320.0, "h": 240.0, "d": "M 0 240 L 170 0 Z"})),
            (json!({"xml": "<p:oleObj r:id=\"rId4\" name=\"A\"/>"}), json!({"xml": "<p:oleObj r:id=\"rId4\" name=\"B\"/>"})),
            (json!({"parts": [["rId4", "x/oleObject", 7]]}), json!({"parts": [["rId4", "x/oleObject", 8]]})),
            (json!({"kept": {"parts": [{"name": "a", "data": "x"}]}}), json!({"kept": {"parts": [{"name": "a", "data": "y"}]}})),
            (json!({"anchor": null}), json!({"anchor": "middle"})),
        ] {
            assert!(!same(&a, &b, ""), "{a}\n{b}");
        }
    }
}
