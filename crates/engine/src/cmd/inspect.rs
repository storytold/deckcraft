//! Inspection for agents: the deck, slides and shapes as JSON (verify work without screenshots).

use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::Hyperlink;
use deckcraft_model::{Presentation, Shape, ShapeKind, Slide};
use serde_json::{Value, json};

use super::text::ctx_for;
use super::{CommandSpec, always, bad, cmd, has_doc, id_param, opt_usize_param, str_param, xfrm_of};
use crate::{Result, Selection, Session, Target};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "document.inspect", "Inspect Presentation", [], None, "{} → slides with titles, layouts, shape counts; selection; size; theme", has_doc, document),
        cmd!(query "slide.inspect", "Inspect Slide", [], None, "{index? | master?, layout?} → the slide's shapes with ids, kinds, boxes, text, fills, animations, transition, notes (text, and notesBody with its formatting); of a master or layout: {editing: {kind, name}, master?, layout?, background, shapes}. Without params: what the view edits, so the master or layout in Slide Master view, or the handout or notes master in those views", has_doc, slide),
        cmd!(query "slide.actions", "Inspect Slide Actions", [], None, "{index?} → {index, slideId, actions: [{owner, event, type, target, hyperlink}]}; lists shape click/hover actions and text-run links/hover actions (including table cells) without executing them", has_doc, actions),
        cmd!(query "shape.inspect", "Inspect Shape", [], None, "{id} → full shape JSON plus its effective box", has_doc, shape),
        cmd!(query "commands.list", "List Commands", [], None, "{filter?: substring} → [{id, label, params, enabled}]", always, commands),
    ]
}

fn document(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let d = &st.doc;
    let slides: Vec<Value> = d
        .slides
        .iter()
        .enumerate()
        .map(|(i, sl)| {
            let layout = d.layout(sl.layout).map(|(_, l)| l.name.clone()).unwrap_or_default();
            json!({"index": i, "id": sl.id, "title": sl.title(), "layout": layout, "shapes": sl.shapes.len(), "hidden": sl.hidden, "transition": sl.transition.as_ref().map(|t| t.kind.clone()), "animations": sl.animations.len(), "notes": sl.notes_text()})
        })
        .collect();
    let m = d.masters.first();
    Ok(json!({
        "title": st.title(),
        "path": st.path,
        "dirty": st.is_dirty(),
        "slideSize": [d.slide_size.width, d.slide_size.height],
        "slides": slides,
        "sections": d.sections.iter().map(|x| json!({"name": x.name, "slides": x.slides.len()})).collect::<Vec<_>>(),
        "theme": m.map(|m| m.theme.name.clone()),
        "fonts": m.map(|m| json!({"major": m.theme.fonts.major.latin, "minor": m.theme.fonts.minor.latin})),
        "layouts": m.map(|m| m.layouts.iter().map(|l| json!({"id": l.id, "name": l.name})).collect::<Vec<_>>()),
        "selection": serde_json::to_value(&st.selection).unwrap_or_default(),
        "media": d.media.iter().map(|x| json!({"id": x.id, "name": x.name, "type": x.content_type, "bytes": x.data.len()})).collect::<Vec<_>>(),
        "undo": st.history.undo.last().map(|e| e.label.clone()),
        "redo": st.history.redo.last().map(|e| e.label.clone()),
    }))
}

pub fn shape_summary(ctx: Option<&Ctx>, sh: &Shape, depth: usize) -> Value {
    let x = ctx.map(|c| resolve::xfrm(c, sh)).or(sh.xfrm).unwrap_or_default();
    let fill = ctx.map(|c| {
        let (f, ph) = resolve::fill(c, sh);
        match f {
            Some(deckcraft_model::Fill::Solid { color }) => json!(format!("#{}", c.color(&color, ph).hex())),
            Some(deckcraft_model::Fill::None) | None => json!("none"),
            Some(other) => json!(serde_json::to_value(&other).ok().and_then(|v| v.get("kind").cloned()).unwrap_or_default()),
        }
    });
    let mut v = json!({
        "id": sh.id,
        "name": sh.name,
        "kind": sh.kind_name(),
        "box": [round(x.x), round(x.y), round(x.w), round(x.h)],
        "rotation": x.rot,
    });
    if let Some(o) = v.as_object_mut() {
        if let Some(p) = &sh.ph {
            o.insert("placeholder".into(), json!(p.kind.xml()));
        }
        if let Some(n) = sh.geom.preset_name()
            && matches!(sh.kind, ShapeKind::Shape | ShapeKind::Connector { .. })
        {
            o.insert("preset".into(), json!(n));
        }
        if let Some(t) = &sh.text
            && !t.is_empty()
        {
            o.insert("text".into(), json!(t.text()));
        }
        if let Some(f) = fill {
            o.insert("fill".into(), f);
        }
        if sh.hidden {
            o.insert("hidden".into(), json!(true));
        }
        if !sh.descr.is_empty() {
            o.insert("altText".into(), json!(sh.descr));
        }
        match &sh.kind {
            ShapeKind::Table(t) => {
                o.insert("table".into(), json!({"rows": t.n_rows(), "cols": t.n_cols(), "style": t.style, "cells": t.rows.iter().map(|r| r.cells.iter().map(|c| c.text.text()).collect::<Vec<_>>()).collect::<Vec<_>>()}));
            }
            ShapeKind::Chart(c) => {
                o.insert("chart".into(), json!({"type": c.kind.label(), "title": c.title, "categories": c.categories, "series": c.series.iter().map(|s| json!({"name": s.name, "values": s.values})).collect::<Vec<_>>()}));
            }
            ShapeKind::Group { children, .. } if depth < 8 => {
                o.insert("children".into(), Value::Array(children.iter().map(|c| shape_summary(None, c, depth + 1)).collect()));
            }
            ShapeKind::Media(m) => {
                o.insert("media".into(), json!({"id": m.media, "video": m.video, "autoplay": m.autoplay, "loop": m.loop_play}));
            }
            _ => {}
        }
    }
    v
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn background(c: &Ctx, slide: Option<&Slide>) -> Value {
    match resolve::background(c, slide) {
        (deckcraft_model::Fill::Solid { color }, ph) => json!(format!("#{}", c.color(&color, ph).hex())),
        (f, _) => serde_json::to_value(&f).ok().and_then(|v| v.get("kind").cloned()).unwrap_or_default(),
    }
}

fn slide(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "slide.inspect";
    let st = s.doc()?;
    let index = opt_usize_param(p, "index", CMD)?;
    let master = opt_usize_param(p, "master", CMD)?;
    let layout = opt_usize_param(p, "layout", CMD)?;
    let target = match (index, master, layout) {
        (Some(_), None, None) => Target::Slides,
        (Some(_), ..) => return Err(bad(CMD, "give `index` or `master`/`layout`, not both")),
        (None, Some(master), Some(layout)) => Target::Layout { master, layout },
        (None, Some(master), None) => Target::Master { master },
        (None, None, Some(_)) => return Err(bad(CMD, "`layout` needs `master`")),
        (None, None, None) => st.selection.target,
    };
    if target != Target::Slides {
        return master_page(&st.doc, target);
    }
    let i = index.unwrap_or(st.selection.slide);
    let sl = st.doc.slides.get(i).ok_or_else(|| bad(CMD, format!("no slide {i}")))?;
    let ctx = Ctx::for_slide(&st.doc, sl);
    let shapes: Vec<Value> = sl.shapes.iter().map(|sh| shape_summary(ctx.as_ref(), sh, 0)).collect();
    let bg = ctx.as_ref().map(|c| background(c, Some(sl)));
    Ok(json!({
        "index": i,
        "id": sl.id,
        "layout": st.doc.layout(sl.layout).map(|(_, l)| l.name.clone()),
        "title": sl.title(),
        "background": bg,
        "shapes": shapes,
        "transition": serde_json::to_value(&sl.transition).unwrap_or_default(),
        "animations": serde_json::to_value(&sl.animations).unwrap_or_default(),
        "notes": sl.notes_text(),
        "notesBody": sl.notes,
        "comments": sl.comments.len(),
        "hidden": sl.hidden,
    }))
}

/// The master or layout `target` names, read like a slide.
fn master_page(doc: &Presentation, target: Target) -> Result<Value> {
    let sel = Selection { target, ..Default::default() };
    let (Some(ctx), Some(editing)) = (ctx_for(doc, &sel), crate::editing(doc, target)) else {
        return Err(bad("slide.inspect", format!("no such master or layout: {}", json!(target))));
    };
    let shapes = ctx.layout.map_or(&ctx.master.shapes, |l| &l.shapes);
    let mut v = json!({
        "editing": editing,
        "background": background(&ctx, None),
        "shapes": shapes.iter().map(|sh| shape_summary(Some(&ctx), sh, 0)).collect::<Vec<_>>(),
    });
    if let Target::Master { master } | Target::Layout { master, .. } = target {
        v["master"] = json!(master);
    }
    if let Target::Layout { layout, .. } = target {
        v["layout"] = json!(layout);
    }
    Ok(v)
}

fn actions(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = opt_usize_param(p, "index", "slide.actions")?.unwrap_or(st.selection.slide);
    let sl = st.doc.slides.get(i).ok_or_else(|| bad("slide.actions", format!("no slide {i}")))?;
    let mut found = Vec::new();
    for sh in &sl.shapes {
        collect_actions(sh, &mut Vec::new(), &mut found);
    }
    Ok(json!({"index": i, "slideId": sl.id, "actions": found}))
}

fn collect_actions(sh: &Shape, path: &mut Vec<Value>, found: &mut Vec<Value>) {
    path.push(json!({"id": sh.id, "name": sh.name}));
    let owner = json!({"shapeId": sh.id, "shapeName": sh.name, "path": path});
    if let Some(link) = &sh.click {
        found.push(action_entry(owner.clone(), "click", link));
    }
    if let Some(link) = &sh.hover {
        found.push(action_entry(owner.clone(), "hover", link));
    }
    if let Some(text) = &sh.text {
        collect_text_actions(text, &owner, found);
    }
    if let ShapeKind::Table(table) = &sh.kind {
        for (row_index, row) in table.rows.iter().enumerate() {
            for (cell_index, cell) in row.cells.iter().enumerate() {
                let mut cell_owner = owner.clone();
                cell_owner["tableRowIndex"] = json!(row_index);
                cell_owner["tableCellIndex"] = json!(cell_index);
                collect_text_actions(&cell.text, &cell_owner, found);
            }
        }
    }
    if let ShapeKind::Group { children, .. } = &sh.kind {
        for child in children {
            collect_actions(child, path, found);
        }
    }
    path.pop();
}

fn collect_text_actions(text: &deckcraft_model::text::TextBody, owner: &Value, found: &mut Vec<Value>) {
    for (paragraph_index, paragraph) in text.paragraphs.iter().enumerate() {
        for (run_index, run) in paragraph.runs.iter().enumerate() {
            for (event, link) in [("textLink", run.props.link.as_ref()), ("textHover", run.props.hover.as_ref())] {
                if let Some(link) = link {
                    let mut text_owner = owner.clone();
                    text_owner["paragraphIndex"] = json!(paragraph_index);
                    text_owner["runIndex"] = json!(run_index);
                    text_owner["text"] = json!(run.content());
                    found.push(action_entry(text_owner, event, link));
                }
            }
        }
    }
}

fn action_entry(owner: Value, event: &str, link: &Hyperlink) -> Value {
    let action = serde_json::to_value(&link.action).unwrap_or_default();
    let kind = action.get("kind").cloned().unwrap_or(Value::Null);
    let target = ["url", "slide", "name", "path"].iter().find_map(|key| action.get(key).cloned()).unwrap_or(Value::Null);
    json!({"owner": owner, "event": event, "type": kind, "target": target, "hyperlink": link})
}

fn shape(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let id =
        id_param(p, "id", "shape.inspect")?.or_else(|| st.selection.shapes.first().copied()).ok_or_else(|| bad("shape.inspect", "missing `id`"))?;
    let sh = st.shape(id).ok_or_else(|| bad("shape.inspect", format!("no shape {id}")))?;
    let x = xfrm_of(&st.doc, &st.selection, sh);
    Ok(json!({"shape": serde_json::to_value(sh).unwrap_or_default(), "box": x}))
}

fn commands(s: &mut Session, p: &Value) -> Result<Value> {
    let f = str_param(p, "filter").unwrap_or("").to_ascii_lowercase();
    Ok(Value::Array(
        s.commands()
            .into_iter()
            .filter(|c| f.is_empty() || c.id.to_ascii_lowercase().contains(&f) || c.label.to_ascii_lowercase().contains(&f))
            .map(|c| serde_json::to_value(c).unwrap_or_default())
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_geom::Xfrm;
    use deckcraft_model::table::Row;
    use deckcraft_model::text::{Action, Paragraph, Run, RunProps, TextBody};
    use deckcraft_model::{Cell, Shape, ShapeId, ShapeKind, Table};

    fn link(action: Action) -> Hyperlink {
        Hyperlink { action, tooltip: String::new(), highlight_click: false, sound: None, stop_sound: false, zoom_return: None }
    }

    fn ids(v: &Value) -> Vec<u64> {
        v["shapes"].as_array().unwrap().iter().map(|s| s["id"].as_u64().unwrap()).collect()
    }

    /// #1152: in Slide Master view an agent reads what it edits, not the slide behind it.
    #[test]
    fn slide_inspect_reads_the_master_or_layout_in_view() {
        let mut s = Session::with_new();
        for view in [json!({"master": 0}), json!({"master": 0, "layout": 1})] {
            s.execute("view.slideMaster", &view).unwrap();
            let before = ids(&s.execute("slide.inspect", &json!({})).unwrap());
            s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 20, 30, 40]})).unwrap();
            let v = s.execute("slide.inspect", &json!({})).unwrap();
            let added: Vec<u64> = ids(&v).into_iter().filter(|id| !before.contains(id)).collect();
            assert_eq!(added.len(), 1, "{v}");
            assert_eq!(v["shapes"].as_array().unwrap().last().unwrap()["box"], json!([10.0, 20.0, 30.0, 40.0]));
            assert_eq!(v["editing"]["kind"], if view.get("layout").is_some() { "layout" } else { "master" });
            // The slide itself stays readable from that view.
            let slide = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
            assert_eq!(slide["index"], 0);
            assert!(slide.get("editing").is_none() && !ids(&slide).contains(&added[0]));
        }
    }

    #[test]
    fn slide_inspect_reads_the_handout_or_notes_master_in_view() {
        let mut s = Session::with_new();
        for (view, kind) in [("view.handoutMaster", "handout"), ("view.notesMaster", "notesMaster")] {
            s.execute(view, &json!({})).unwrap();
            let v = s.execute("slide.inspect", &json!({})).unwrap();
            assert_eq!(v["editing"]["kind"], kind, "{v}");
            assert!(!ids(&v).is_empty(), "{v}");
        }
    }

    #[test]
    fn slide_inspect_reads_a_master_or_layout_without_changing_the_view() {
        let mut s = Session::with_new();
        let view = s.doc().unwrap().selection.clone();
        for p in [json!({"master": 0}), json!({"master": 0, "layout": 1})] {
            let v = s.execute("slide.inspect", &p).unwrap();
            assert_eq!((&v["master"], v.get("layout")), (&p["master"], p.get("layout")));
            assert!(!ids(&v).is_empty());
            assert_eq!(s.doc().unwrap().selection, view);
            s.execute("view.slideMaster", &p).unwrap();
            assert_eq!(s.execute("slide.inspect", &json!({})).unwrap(), v, "the same answer as from the view");
            s.execute("view.closeMaster", &json!({})).unwrap();
        }
    }

    #[test]
    fn slide_inspect_refuses_indexes_that_name_nothing() {
        let mut s = Session::with_new();
        for p in [
            json!({"index": 99}),
            json!({"index": -1}),
            json!({"index": "0"}),
            json!({"master": 99}),
            json!({"master": 0, "layout": 99}),
            json!({"master": -1}),
            json!({"layout": 0}),
            json!({"index": 0, "master": 0}),
        ] {
            assert!(s.execute("slide.inspect", &p).is_err(), "{p}");
        }
    }

    #[test]
    fn slide_actions_lists_group_shape_and_text_actions() {
        let mut s = Session::with_new();
        let mut child = Shape { id: ShapeId(12), name: "Child".into(), ..Default::default() };
        child.click = Some(link(Action::NextSlide));
        child.hover = Some(link(Action::Url { url: "https://example.com/hover".into() }));
        let run_props = RunProps { link: Some(link(Action::Slide { slide: deckcraft_model::SlideId(7) })), ..Default::default() };
        let mut paragraph = Paragraph::new("linked");
        paragraph.runs = vec![Run::with("linked", run_props)];
        child.text = Some(TextBody { paragraphs: vec![paragraph], ..Default::default() });
        let group = Shape {
            id: ShapeId(11),
            name: "Group".into(),
            kind: ShapeKind::Group { children: vec![child], child: Xfrm::default() },
            ..Default::default()
        };
        let st = s.doc_mut().unwrap();
        let slide_index = st.selection.slide;
        let presentation = std::sync::Arc::make_mut(&mut st.doc);
        std::sync::Arc::make_mut(&mut presentation.slides[slide_index]).shapes = vec![group];

        let v = s.execute("slide.actions", &json!({})).unwrap();
        let actions = v["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 3, "{v}");
        assert_eq!(actions[0]["event"], "click");
        assert_eq!(actions[0]["type"], "nextSlide");
        assert_eq!(actions[0]["owner"]["path"][0]["name"], "Group");
        assert_eq!(actions[0]["owner"]["path"][1]["id"], 12);
        assert_eq!(actions[1]["event"], "hover");
        assert_eq!(actions[1]["target"], "https://example.com/hover");
        assert_eq!(actions[2]["event"], "textLink");
        assert_eq!(actions[2]["owner"]["runIndex"], 0);
        assert_eq!(actions[2]["target"], 7);

        let cell_props = RunProps { hover: Some(link(Action::Url { url: "https://example.com/cell".into() })), ..Default::default() };
        let mut cell_text = TextBody::from_text("cell link");
        cell_text.paragraphs[0].runs = vec![Run::with("cell link", cell_props)];
        let table =
            Table { rows: vec![Row { cells: vec![Cell { text: cell_text, ..Default::default() }], ..Default::default() }], ..Default::default() };
        let table_shape = Shape { id: ShapeId(13), name: "Table".into(), kind: ShapeKind::Table(table), ..Default::default() };
        let st = s.doc_mut().unwrap();
        let presentation = std::sync::Arc::make_mut(&mut st.doc);
        std::sync::Arc::make_mut(&mut presentation.slides[slide_index]).shapes.push(table_shape);
        let v = s.execute("slide.actions", &json!({})).unwrap();
        let table_action = v["actions"].as_array().unwrap().last().cloned().unwrap();
        assert_eq!(table_action["event"], "textHover");
        assert_eq!(table_action["owner"]["tableRowIndex"], 0);
        assert_eq!(table_action["owner"]["tableCellIndex"], 0);
        assert_eq!(table_action["target"], "https://example.com/cell");
    }

    #[test]
    fn slide_actions_returns_empty_array_for_slide_without_actions() {
        let mut s = Session::with_new();
        let v = s.execute("slide.actions", &json!({})).unwrap();
        assert_eq!(v["actions"], json!([]));
    }

    #[test]
    fn slide_actions_refuses_a_bad_index_instead_of_using_the_selection() {
        let mut s = Session::with_new();
        for index in [json!(-1), json!("0"), json!(1.5)] {
            assert!(s.execute("slide.actions", &json!({"index": index})).is_err(), "{index}");
        }
    }
}
