//! Edit menu: undo/redo, clipboard, duplicate, delete, select all.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_model::text::TextBody;
use deckcraft_model::{MediaId, Shape, ShapeId, Slide, SlideId};
use serde_json::{Value, json};

use super::{
    CommandSpec, NO_ID_SPACE, bad, base64_encode, bool_or, can_redo, can_undo, cmd, has_doc, has_selection, has_slide, id_param, ids_param, ok,
    richclip, str_param, targets, xfrm_of,
};
use crate::{Clipboard, Composition, HistoryEntry, Interaction, Presentation, Result, Selection, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("edit.batch", "Batch Edit", [], None, "{commands: [{id, params?}], atomic?: bool} — runs the commands as one undo step", has_doc, batch),
        cmd!(noundo "edit.undo", "Undo", ["Edit"], Some("Cmd+Z"), "{}", can_undo, undo),
        cmd!(noundo "edit.redo", "Redo", ["Edit"], Some("Cmd+Y"), "{}", can_redo, redo),
        cmd!("edit.cut", "Cut", ["Home", "Clipboard"], Some("Cmd+X"), "{scope?: slides} → {text, html?}", has_doc, cut),
        cmd!(noundo "edit.copy", "Copy", ["Home", "Clipboard"], Some("Cmd+C"), "{scope?: slides} → {text, html?}", has_doc, copy),
        cmd!(
            "edit.paste",
            "Paste",
            ["Home", "Clipboard"],
            Some("Cmd+V"),
            "{text?: plain text to paste, html?: rich text from another app, scope?: slides}",
            has_doc,
            paste
        ),
        cmd!(
            "edit.pasteSpecial",
            "Paste Special",
            ["Home", "Clipboard"],
            None,
            "{as: destinationTheme|keepSource|picture|text} — Use Destination Theme, Keep Source Formatting, Picture (PNG), Keep Text Only",
            has_doc,
            paste_special
        ),
        cmd!("edit.pasteText", "Paste and Match Formatting", ["Edit"], Some("Cmd+Shift+V"), "{text?}", has_doc, paste_text),
        cmd!("edit.duplicate", "Duplicate", ["Edit"], Some("Cmd+D"), "{ids?}", has_selection, duplicate),
        cmd!("edit.delete", "Delete", ["Edit"], Some("Delete"), "{ids?, scope?: slides}", has_doc, delete),
        cmd!(noundo "edit.selectAll", "Select All", ["Edit"], Some("Cmd+A"), "{scope?: slides}", has_slide, select_all),
        cmd!(noundo "edit.deselect", "Deselect", [], Some("Escape"), "{}", has_doc, deselect),
        cmd!(noundo "edit.select", "Select Objects", [], None, "{ids: [id], add?: bool, toggle?: bool}", has_slide, select),
    ]
}

fn restore(s: &mut Session, redo: bool) -> Result<Value> {
    let vertex_kind = s.tool.vertex_kind.clone();
    let st = s.doc_mut()?;
    let (from, to) = if redo { (&mut st.history.redo, &mut st.history.undo) } else { (&mut st.history.undo, &mut st.history.redo) };
    let Some(e) = from.pop() else { return ok() };
    to.push(HistoryEntry { label: e.label.clone(), doc: st.doc.clone(), selection: st.selection.clone(), vertex_kind });
    st.doc = e.doc;
    st.selection = e.selection;
    st.interaction = None;
    // A later shape can get an undone copy's id: Duplicate starts over with the usual offset.
    st.last_duplicate = None;
    st.revision += 1;
    // The point type Edit Points remembered with the restored document: handle drags follow it.
    s.tool.vertex_kind = e.vertex_kind;
    Ok(json!({"label": e.label}))
}

fn undo(s: &mut Session, _p: &Value) -> Result<Value> {
    restore(s, false)
}
fn redo(s: &mut Session, _p: &Value) -> Result<Value> {
    restore(s, true)
}

fn slides_scope(s: &Session, p: &Value) -> bool {
    str_param(p, "scope") == Some("slides")
        || s.active().is_some_and(|d| d.selection.shapes.is_empty() && d.selection.text.is_none() && !d.selection.slides.is_empty())
}

fn copy_inner(s: &mut Session, p: &Value) -> Result<String> {
    let st = s.doc()?;
    // Text selection.
    if let Some(t) = &st.selection.text {
        if t.is_range() {
            let body = super::text::body_of(st, t).cloned().unwrap_or_default();
            let (a, b) = t.ordered();
            let plain = deckcraft_model::edit::text_range(&body, a, b);
            let sliced = deckcraft_model::edit::slice(&body, a, b);
            s.clipboard = crate::Clipboard { text: Some(sliced), plain: plain.clone(), ..Default::default() };
            return Ok(plain);
        }
        return Ok(String::new());
    }
    if slides_scope(s, p) {
        let ids: Vec<SlideId> =
            if st.selection.slides.is_empty() { st.current_slide().map(|x| vec![x.id]).unwrap_or_default() } else { st.selection.slides.clone() };
        let slides: Vec<Slide> = ids.iter().filter_map(|id| st.doc.slide(*id).cloned()).collect();
        let mut mids = vec![];
        for sl in &slides {
            mids.extend(crate::media_refs::slide_media(sl));
        }
        let media = st.doc.media.iter().filter(|m| mids.contains(&m.id)).cloned().collect();
        let plain = slides.iter().map(|x| x.title()).collect::<Vec<_>>().join("\n");
        s.clipboard = crate::Clipboard { slides, media, plain: plain.clone(), ..Default::default() };
        return Ok(plain);
    }
    // Selected table cells copy as their text: a tab between cells and a paragraph per row.
    if let Some(plain) = super::table::selected_cells_text(st).filter(|_| p.get("id").is_none() && p.get("ids").is_none()) {
        s.clipboard = crate::Clipboard { text: Some(TextBody::from_text(&plain)), plain: plain.clone(), ..Default::default() };
        return Ok(plain);
    }
    let mut shapes: Vec<Shape> = st
        .selection
        .shapes
        .iter()
        .filter_map(|id| {
            st.shape(*id).cloned().map(|mut sh| {
                if sh.xfrm.is_none() {
                    sh.xfrm = Some(xfrm_of(&st.doc, &st.selection, &sh));
                }
                sh
            })
        })
        .collect();
    // A shape in a group is copied with the box it is drawn in, so it pastes where it was seen.
    for sh in &mut shapes {
        if let Some(x) = sh.xfrm.and_then(|x| box_on_slide(&st.doc, &st.selection, st.shapes(), sh.id, &x)) {
            sh.xfrm = Some(x);
        }
    }
    // Copying is the last chance to read what a placeholder inherits: a cut removes it, and the
    // paste can be in another deck. Slide Master view pastes the originals instead.
    let placeholders: Vec<Shape> = shapes.iter().filter(|x| x.ph.is_some()).cloned().collect();
    detach_on_slide(&st.doc, &st.selection, &mut shapes);
    let mids = crate::media_refs::shapes_media(&shapes);
    let media = st.doc.media.iter().filter(|m| mids.contains(&m.id)).cloned().collect();
    let plain = shapes.iter().filter_map(|x| x.text.as_ref().map(|t| t.text())).collect::<Vec<_>>().join("\n");
    // The theme of what is being edited: a slide's or layout's colour map, else the master's.
    let source_theme = super::text::ctx_for(&st.doc, &st.selection).map(|ctx| crate::SourceTheme {
        colors: ctx.master.theme.colors.clone(),
        color_map: ctx.color_map.clone(),
        fonts: ctx.master.theme.fonts.clone(),
    });
    s.clipboard = crate::Clipboard { shapes, placeholders, media, plain: plain.clone(), source_theme, ..Default::default() };
    Ok(plain)
}

/// On a slide, a copy of a placeholder is a regular shape: give `shapes` the look they inherit
/// there. In Slide Master view a copy stays a placeholder, so this changes nothing.
pub(crate) fn detach_on_slide(doc: &deckcraft_model::Presentation, sel: &crate::Selection, shapes: &mut [Shape]) {
    if sel.target == crate::Target::Slides
        && let Some(ctx) = super::text::ctx_for(doc, sel)
    {
        shapes.iter_mut().for_each(|sh| deckcraft_model::resolve::detach_placeholder(&ctx, sh));
    }
}

/// Where shape `id` is drawn on the slide when it is inside a group: `x`, its box in its group's
/// space, mapped out through each group around it, as Ungroup places a freed shape. `None` for a
/// shape on the top level or not found. A turned shape in a group stretched more one way than the
/// other is drawn skewed, which a box cannot hold, so it gets the unskewed box Ungroup gives it.
fn box_on_slide(
    doc: &deckcraft_model::Presentation,
    sel: &crate::Selection,
    shapes: &[Shape],
    id: ShapeId,
    x: &deckcraft_geom::Xfrm,
) -> Option<deckcraft_geom::Xfrm> {
    fn rec(
        doc: &deckcraft_model::Presentation,
        sel: &crate::Selection,
        shapes: &[Shape],
        id: ShapeId,
        x: &deckcraft_geom::Xfrm,
        depth: usize,
    ) -> Option<deckcraft_geom::Xfrm> {
        if depth > 64 {
            return None;
        }
        shapes.iter().find_map(|sh| {
            let deckcraft_model::ShapeKind::Group { children, child } = &sh.kind else {
                return None;
            };
            let inner = if children.iter().any(|c| c.id == id) { *x } else { rec(doc, sel, children, id, x, depth + 1)? };
            Some(super::arrange::child_to_parent(&xfrm_of(doc, sel, sh), child, &inner))
        })
    }
    rec(doc, sel, shapes, id, x, 0)
}

fn copying_caret(s: &Session) -> bool {
    s.active().is_some_and(|d| d.selection.text.as_ref().is_some_and(|t| !t.is_range()))
}

fn copy(s: &mut Session, p: &Value) -> Result<Value> {
    // A caret copies nothing; the previous clipboard must not leak into this answer.
    let caret = copying_caret(s);
    let t = copy_inner(s, p)?;
    let html = if caret { String::new() } else { copied_html(s) };
    Ok(json!({"text": t, "html": html}))
}

/// HTML for what was just copied, when it is text (a selection, or the text on the copied shapes).
fn copied_html(s: &Session) -> String {
    if let Some(body) = &s.clipboard.text {
        return richclip::body_to_html(body);
    }
    let mut paragraphs = Vec::new();
    for sh in &s.clipboard.shapes {
        if let Some(t) = &sh.text {
            paragraphs.extend(t.paragraphs.clone());
        }
    }
    if paragraphs.is_empty() {
        return String::new();
    }
    richclip::body_to_html(&TextBody { paragraphs, ..Default::default() })
}

fn cut(s: &mut Session, p: &Value) -> Result<Value> {
    let caret = copying_caret(s);
    let t = copy_inner(s, p)?;
    if caret {
        // Nothing is selected, so there is nothing to cut; `delete` would remove the next character.
        return Ok(json!({"text": t, "html": ""}));
    }
    let html = copied_html(s);
    delete(s, p)?;
    Ok(json!({"text": t, "html": html}))
}

/// Give pasted shapes fresh ids (groups included) and return the old-to-new map. Connector ends
/// attached to a shape that was copied too follow its copy; ends attached to a shape outside the
/// copied set are detached (the connector keeps its geometry), so a copy never stays glued to
/// the original or to an unrelated shape that happens to share an id in another deck.
pub(crate) fn reid(cmd: &str, doc: &mut deckcraft_model::Presentation, shapes: &mut [Shape]) -> Result<HashMap<ShapeId, ShapeId>> {
    fn rec(
        cmd: &str,
        doc: &mut deckcraft_model::Presentation,
        shapes: &mut [Shape],
        map: &mut HashMap<ShapeId, ShapeId>,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 {
            return Ok(());
        }
        for s in shapes {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
            map.insert(s.id, id);
            s.id = id;
            if let Some(ch) = s.children_mut() {
                rec(cmd, doc, ch, map, depth + 1)?;
            }
        }
        Ok(())
    }
    let mut map = HashMap::new();
    rec(cmd, doc, shapes, &mut map, 0)?;
    walk_mut(shapes, &mut |s| {
        if let deckcraft_model::ShapeKind::Connector { start, end } = &mut s.kind {
            for e in [start, end] {
                *e = e.and_then(|(id, site)| map.get(&id).map(|n| (*n, site)));
            }
        }
    });
    Ok(map)
}

/// Point copied animations at the copies: targets and triggers in `map` follow it; an animation
/// whose target wasn't copied is dropped, and a trigger that wasn't copied is cleared.
pub(crate) fn remap_animations(anims: &mut Vec<deckcraft_model::Animation>, map: &HashMap<ShapeId, ShapeId>) {
    anims.retain_mut(|a| {
        let Some(n) = map.get(&a.shape) else { return false };
        a.shape = *n;
        a.trigger = a.trigger.and_then(|t| map.get(&t).copied());
        true
    });
}

/// Point copied comments, and their replies, at the copies of their shapes (`map`: old → new);
/// an anchor whose shape was not copied is cleared.
pub(crate) fn remap_comments(comments: &mut [deckcraft_model::Comment], map: &HashMap<ShapeId, ShapeId>) {
    fn rec(comments: &mut [deckcraft_model::Comment], map: &HashMap<ShapeId, ShapeId>, depth: usize) {
        if depth > 64 {
            return;
        }
        for c in comments {
            c.shape = c.shape.and_then(|id| map.get(&id).copied());
            rec(&mut c.replies, map, depth + 1);
        }
    }
    rec(comments, map, 0);
}

/// Visit every shape mutably, depth-first (groups included, depth-bounded like `walk`).
pub(crate) fn walk_mut(shapes: &mut [Shape], f: &mut dyn FnMut(&mut Shape)) {
    fn rec(shapes: &mut [Shape], f: &mut dyn FnMut(&mut Shape), depth: usize) {
        if depth > 64 {
            return;
        }
        for s in shapes {
            f(s);
            if let Some(ch) = s.children_mut() {
                rec(ch, f, depth + 1);
            }
        }
    }
    rec(shapes, f, 0);
}

/// Rewrite a media id the clipboard used (`map`: clipboard id to destination id).
fn remap_media(map: &HashMap<MediaId, MediaId>) -> impl FnMut(&mut MediaId) + '_ {
    move |id: &mut MediaId| {
        if let Some(n) = map.get(id) {
            *id = *n;
        }
    }
}

/// Add the clipboard's media to `doc` and return the ids that changed: an id already used in
/// `doc` by other bytes (another deck) gets a fresh id, and the pasted shapes must use it.
fn bring_media(cmd: &str, doc: &mut deckcraft_model::Presentation, media: &[deckcraft_model::MediaItem]) -> Result<HashMap<MediaId, MediaId>> {
    let mut map = HashMap::new();
    for m in media {
        match doc.media(m.id) {
            None => {
                // Keeps the foreign id, so later ids must start past it.
                doc.media.push(m.clone());
                doc.next_id = doc.next_id.max(m.id.0);
            }
            Some(x) if x.data == m.data => {}
            Some(_) => {
                let id = doc.add_media(&m.name, &m.content_type, m.data.as_ref().clone()).ok_or_else(|| bad(cmd, NO_ID_SPACE))?;
                map.insert(m.id, id);
            }
        }
    }
    Ok(map)
}

fn paste(s: &mut Session, p: &Value) -> Result<Value> {
    // External plain text (from the system clipboard) wins when given and differs from ours.
    // HTML from Pages or Keynote keeps bold, italic and underline when it says the same words.
    if let Some(t) = str_param(p, "text")
        && t != s.clipboard.plain
    {
        if let Some(html) = str_param(p, "html")
            && let Some(body) = richclip::html_to_body(html)
            && richclip::same_words(&body.text(), t)
        {
            return paste_external_body(s, &body);
        }
        return paste_plain(s, t);
    }
    let (editing, notes) = s.doc()?.selection.text.as_ref().map_or((false, false), |t| (true, t.notes));
    // Copied shapes are pasted as shapes even while a text box is being edited (the caret leaves it), but never into the notes.
    if editing && (notes || s.clipboard.text.is_some() || s.clipboard.shapes.is_empty()) {
        if let Some(body) = s.clipboard.text.clone() {
            return super::text::paste_body(s, &body);
        }
        let plain = s.clipboard.plain.clone();
        return paste_plain(s, &plain);
    }
    let clip = s.clipboard.clone();
    if !clip.slides.is_empty() {
        let at = s.doc()?.selection.slide + 1;
        return s.edit(|doc, sel| {
            let at = at.min(doc.slides.len());
            let media = bring_media("edit.paste", doc, &clip.media)?;
            let mut new_ids = vec![];
            for (k, sl) in clip.slides.iter().enumerate() {
                let mut sl = sl.clone();
                sl.id = SlideId(doc.alloc_id().ok_or_else(|| bad("edit.paste", NO_ID_SPACE))?);
                let map = reid("edit.paste", doc, &mut sl.shapes)?;
                remap_animations(&mut sl.animations, &map);
                remap_comments(&mut sl.comments, &map);
                crate::media_refs::visit_mut::slide(&mut sl, &mut remap_media(&media));
                if doc.layout(sl.layout).is_none() {
                    sl.layout = doc.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();
                }
                new_ids.push(sl.id);
                let i = (at + k).min(doc.slides.len());
                doc.slides.insert(i, Arc::new(sl));
            }
            // After a slide in no section the copies stay in none, so the sections keep the slide order.
            if at.checked_sub(1).and_then(|i| doc.slides.get(i)).is_none_or(|prev| doc.section_of(prev.id).is_some()) {
                super::slide::reassign_sections(doc, &new_ids, at);
            }
            sel.slide = (at + new_ids.len()).saturating_sub(1).min(doc.slides.len().saturating_sub(1));
            sel.slides = new_ids.clone();
            sel.shapes.clear();
            Ok(json!({"slides": new_ids.len()}))
        });
    }
    if !clip.shapes.is_empty() {
        s.clipboard.pastes += 1;
        let off = s.prefs.duplicate_offset * s.clipboard.pastes as f64;
        // Pasting on another slide keeps the position; on the same slide it offsets.
        let same_slide = s.doc().ok().is_some_and(|d| clip.shapes.iter().any(|c| d.shape(c.id).is_some()));
        let off = if same_slide { off } else { 0.0 };
        return s.edit(|doc, sel| {
            let media = bring_media("edit.paste", doc, &clip.media)?;
            let mut shapes = clip.shapes.clone();
            if sel.target != crate::Target::Slides {
                for sh in &mut shapes {
                    if let Some(original) = clip.placeholders.iter().find(|p| p.id == sh.id) {
                        sh.clone_from(original);
                    }
                }
            }
            reid("edit.paste", doc, &mut shapes)?;
            crate::media_refs::visit_mut::shapes(&mut shapes, &mut remap_media(&media));
            let (mut taken, mut count) = super::current_names(doc, sel);
            for sh in &mut shapes {
                // Only a name already on the slide is changed (two shapes with one name are what the
                // issue is about); otherwise it stays, as Morph pairs shapes across slides by name.
                if taken.contains(&sh.name)
                    && let Some((base, n)) = sh.name.rsplit_once(' ')
                    && !n.is_empty()
                    && n.bytes().all(|b| b.is_ascii_digit())
                {
                    sh.name = super::insert::first_free_name(base, &taken, count);
                }
                deckcraft_model::walk(std::slice::from_ref(sh), &mut |m, _| {
                    taken.insert(m.name.clone());
                    count += 1;
                });
                if let Some(x) = sh.xfrm.as_mut() {
                    x.x += off;
                    x.y += off;
                }
                // A placeholder pasted on a slide becomes a regular shape. One copied from a slide
                // already has its look; see `copy_inner`.
                if sh.ph.is_some() && sel.target == crate::Target::Slides {
                    sh.ph = None;
                }
            }
            let ids: Vec<ShapeId> = shapes.iter().map(|x| x.id).collect();
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.paste", "no slide"))?;
            list.extend(shapes);
            sel.shapes = ids.clone();
            sel.text = None;
            Ok(json!({"ids": ids}))
        });
    }
    if !clip.plain.is_empty() {
        let t = clip.plain.clone();
        return paste_plain(s, &t);
    }
    ok()
}

fn paste_external_body(s: &mut Session, body: &TextBody) -> Result<Value> {
    if s.doc()?.selection.text.is_some() {
        return super::text::paste_body(s, body);
    }
    let plain = body.text();
    let st = s.doc()?;
    let size = st.doc.slide_size;
    let rect = [size.width * 0.25, size.height * 0.4, size.width * 0.5, 40.0];
    let made = s.execute("insert.textBox", &json!({"rect": rect, "text": plain}))?;
    let raw = made.get("id").and_then(Value::as_u64).ok_or_else(|| bad("edit.paste", "no text box"))?;
    let id = u32::try_from(raw).map_err(|_| bad("edit.paste", "no text box"))?;
    let body = body.clone();
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.paste", "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(list, ShapeId(id)).ok_or_else(|| bad("edit.paste", "no text box"))?;
        if let Some(t) = sh.text.as_mut() {
            let (wrap, autofit) = (t.body.wrap, t.body.autofit);
            *t = body.clone();
            t.body.wrap = wrap;
            t.body.autofit = autofit;
        }
        sel.shapes = vec![ShapeId(id)];
        sel.text = None;
        Ok(json!({"id": id}))
    })
}

fn paste_plain(s: &mut Session, text: &str) -> Result<Value> {
    if s.doc()?.selection.text.is_some() {
        return super::text::insert_text(s, text, None);
    }
    // No text box being edited: a new text box with the text.
    let st = s.doc()?;
    let size = st.doc.slide_size;
    let rect = [size.width * 0.25, size.height * 0.4, size.width * 0.5, 40.0];
    s.execute("insert.textBox", &json!({"rect": rect, "text": text}))
}

fn paste_special(s: &mut Session, p: &Value) -> Result<Value> {
    match str_param(p, "as").unwrap_or("destinationTheme") {
        "destinationTheme" | "useDestinationTheme" => paste(s, &json!({})),
        "text" | "keepTextOnly" => paste_text(s, &json!({})),
        "keepSource" | "keepSourceFormatting" => {
            let saved = s.clipboard.clone();
            if let Some(theme) = &saved.source_theme {
                bake_theme(&mut s.clipboard.shapes, theme);
                bake_theme(&mut s.clipboard.placeholders, theme);
            }
            let r = paste(s, &json!({}));
            let pastes = s.clipboard.pastes;
            s.clipboard = saved;
            s.clipboard.pastes = pastes;
            r
        }
        "picture" => paste_picture(s),
        other => Err(bad("edit.pasteSpecial", format!("unknown `as`: {other} (destinationTheme, keepSource, picture, text)"))),
    }
}

/// Replace theme colours and theme fonts with the values they have in `scheme` / `fonts`, so the
/// shapes keep their look under another theme.
pub(crate) fn bake_theme(shapes: &mut [Shape], theme: &crate::SourceTheme) {
    fn rec(v: &mut Value, theme: &crate::SourceTheme, depth: usize) {
        if depth > 256 {
            return;
        }
        match v {
            Value::Object(o) => {
                if o.get("kind").and_then(Value::as_str) == Some("scheme")
                    && let Some(slot) = o.get("slot").and_then(|x| serde_json::from_value::<deckcraft_color::SchemeSlot>(x.clone()).ok())
                    && slot != deckcraft_color::SchemeSlot::PhClr
                    && let Ok(rgb) = serde_json::to_value(theme.colors.get(deckcraft_model::map_slot(&theme.color_map, slot)))
                {
                    o.clear();
                    o.insert("kind".into(), json!("rgb"));
                    o.insert("rgb".into(), rgb);
                    return;
                }
                for x in o.values_mut() {
                    rec(x, theme, depth + 1);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| rec(x, theme, depth + 1)),
            Value::String(t) if t.starts_with('+') => {
                let set = match t.get(1..3) {
                    Some("mj") => &theme.fonts.major,
                    Some("mn") => &theme.fonts.minor,
                    _ => return,
                };
                let face = match t.get(3..) {
                    Some("-lt") => &set.latin,
                    Some("-ea") => &set.ea,
                    Some("-cs") => &set.cs,
                    _ => return,
                };
                if !face.is_empty() {
                    *t = face.clone();
                }
            }
            _ => {}
        }
    }
    for sh in shapes.iter_mut() {
        let Ok(mut v) = serde_json::to_value(&*sh) else { continue };
        rec(&mut v, theme, 0);
        if let Ok(baked) = serde_json::from_value::<Shape>(v) {
            *sh = baked;
        }
    }
}

/// Paste Special › Picture: the copied shapes drawn into one PNG picture.
fn paste_picture(s: &mut Session) -> Result<Value> {
    let mut clip = s.clipboard.clone();
    if clip.shapes.is_empty() {
        return Err(bad("edit.pasteSpecial", "copy shapes first to paste them as a picture"));
    }
    if let Some(theme) = &clip.source_theme {
        bake_theme(&mut clip.shapes, theme);
    }
    let st = s.doc()?;
    let mut doc = (*st.doc).clone();
    let media = bring_media("edit.pasteSpecial", &mut doc, &clip.media)?;
    crate::media_refs::visit_mut::shapes(&mut clip.shapes, &mut remap_media(&media));
    let mut slide = st.current_slide().cloned().ok_or_else(|| bad("edit.pasteSpecial", "no slide"))?;
    let xs: Vec<deckcraft_geom::Xfrm> = clip.shapes.iter().filter_map(|x| x.xfrm).collect();
    let b = super::arrange::union_bounds(&xs).ok_or_else(|| bad("edit.pasteSpecial", "nothing to draw"))?;
    let gx = deckcraft_geom::Xfrm::new(b.x0, b.y0, b.width(), b.height());
    let gid = ShapeId(u32::MAX - 1);
    let one = if clip.shapes.len() == 1 {
        let mut sh = clip.shapes[0].clone();
        sh.id = gid;
        sh
    } else {
        Shape { id: gid, xfrm: Some(gx), kind: deckcraft_model::ShapeKind::Group { children: clip.shapes.clone(), child: gx }, ..Default::default() }
    };
    slide.shapes = vec![one];
    const SCALE: f64 = 2.0;
    let img = deckcraft_render::render_shape(&doc, &slide, gid, SCALE).ok_or_else(|| bad("edit.pasteSpecial", "the shapes could not be drawn"))?;
    // render_shape draws the bounds plus an 8 pt margin (room for shadows and outlines).
    let (w, h) = (img.width as f64 / SCALE, img.height as f64 / SCALE);
    let same_slide = clip.shapes.iter().any(|c| st.shape(c.id).is_some());
    let off = if same_slide { s.prefs.duplicate_offset } else { 0.0 };
    let png = img.to_png();
    s.execute("insert.picture", &json!({"data": base64_encode(&png), "name": "Picture.png", "rect": [b.x0 - 8.0 + off, b.y0 - 8.0 + off, w, h]}))
}

fn paste_text(s: &mut Session, p: &Value) -> Result<Value> {
    let t = str_param(p, "text").map(String::from).unwrap_or_else(|| s.clipboard.plain.clone());
    paste_plain(s, &t)
}

/// Duplicate gives a copy the next automatic name ("Rectangle 4" after "Rectangle 1"), as
/// PowerPoint does, and keeps a name the user chose. PowerPoint tells the two apart by comparing
/// the number with the shape's id; ids here are numbered across the deck, so any "{kind} {n}"
/// counts as automatic.
fn rename_automatic(sh: &mut Shape, taken: &mut std::collections::HashSet<String>, count: usize) {
    let base = if sh.is_group() { "Group".to_string() } else { super::insert::auto_name_base(sh) };
    let n = sh.name.strip_prefix(&base).and_then(|r| r.strip_prefix(' '));
    if n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        sh.name = super::insert::first_free_name(&base, taken, count);
        taken.insert(sh.name.clone());
    }
}

fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    let off = s.prefs.duplicate_offset;
    let last = s.doc()?.last_duplicate.clone();
    let (new_ids, made) = s.edit(|doc, sel| {
        let list = super::current_shapes(doc, sel).cloned().unwrap_or_default();
        let mut copies: Vec<Shape> = list.iter().filter(|x| ids.contains(&x.id)).cloned().collect();
        // A shape inside a group is copied into that group, with the map from the group's space onto
        // the slide so that its copy is offset on the slide as a top-level copy is.
        let top = copies.len();
        let mut to_slide = vec![None; top];
        for id in grouped_targets(&list, &ids) {
            if let Some((m, a)) = crate::connect::locate(doc, sel, &list, id) {
                copies.push(m.clone());
                to_slide.push(Some(a));
            }
        }
        let sources: Vec<ShapeId> = copies.iter().map(|c| c.id).collect();
        let boxes: Vec<_> = copies.iter().map(|c| xfrm_of(doc, sel, c)).collect();
        detach_on_slide(doc, sel, &mut copies);
        // Duplicating the copies of the last Duplicate again repeats how far they were moved
        // since (#966); anything else gets the usual offset.
        let (dx, dy) = last
            .filter(|(slide, target, pairs)| {
                *slide == sel.slide && *target == sel.target && pairs.len() == sources.len() && pairs.iter().all(|(_, c)| sources.contains(c))
            })
            .and_then(|(_, _, pairs)| {
                let (src, copy) = pairs.first()?;
                // Measured on the slide, so the copy of a shape in a group repeats its drawn move.
                let (a, to_a) = crate::connect::locate(doc, sel, &list, *src)?;
                let (b, to_b) = crate::connect::locate(doc, sel, &list, *copy)?;
                let (a, b) = (xfrm_of(doc, sel, a), xfrm_of(doc, sel, b));
                let d = to_b * deckcraft_geom::Point::new(b.x, b.y) - to_a * deckcraft_geom::Point::new(a.x, a.y);
                (d.x.is_finite() && d.y.is_finite()).then_some((d.x, d.y))
            })
            .unwrap_or((off, off));
        reid("edit.duplicate", doc, &mut copies)?;
        // Every name on the slide, group members included, so a copy never repeats one.
        let mut taken = std::collections::HashSet::new();
        let mut count = 0;
        deckcraft_model::walk(&list, &mut |sh, _| {
            taken.insert(sh.name.clone());
            count += 1;
        });
        walk_mut(&mut copies, &mut |c| {
            rename_automatic(c, &mut taken, count);
            count += 1;
        });
        for ((c, b), to) in copies.iter_mut().zip(boxes).zip(&to_slide) {
            let (dx, dy) = to.map_or((dx, dy), |a| offset_in(a, dx, dy));
            let mut x = b;
            x.x += dx;
            x.y += dy;
            c.xfrm = Some(x);
            if sel.target == crate::Target::Slides {
                c.ph = None;
            }
        }
        let new_ids: Vec<ShapeId> = copies.iter().map(|c| c.id).collect();
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.duplicate", "no slide"))?;
        let mut copies = copies.into_iter();
        shapes.extend(copies.by_ref().take(top));
        // A member's copy goes last among its group's children, as a top-level copy goes last on the slide.
        for (c, src) in copies.zip(sources.iter().skip(top)) {
            deckcraft_model::sibling_list_mut(shapes, *src).ok_or_else(|| bad("edit.duplicate", "no such shape"))?.push(c);
        }
        sel.shapes = new_ids.clone();
        let made = (sel.slide, sel.target, sources.into_iter().zip(new_ids.iter().copied()).collect());
        Ok((new_ids, made))
    })?;
    s.doc_mut()?.last_duplicate = Some(made);
    Ok(json!({"ids": new_ids}))
}

/// The shapes in `ids` that are inside groups, in drawing order, without those in a group that is
/// in `ids` too: they are copied along with it.
fn grouped_targets(list: &[Shape], ids: &[ShapeId]) -> Vec<ShapeId> {
    fn rec(shapes: &[Shape], ids: &[ShapeId], nested: bool, out: &mut Vec<ShapeId>, depth: usize) {
        if depth > 64 {
            return;
        }
        for sh in shapes {
            if !ids.contains(&sh.id) {
                rec(sh.children(), ids, true, out, depth + 1);
            } else if nested {
                out.push(sh.id);
            }
        }
    }
    let mut out = vec![];
    rec(list, ids, false, &mut out, 0);
    out
}

/// The offset in the space `to_slide` maps onto the slide that moves a shape by (`dx`, `dy`) on
/// the slide. A group with no width or height draws nothing, and the offset stays as it is.
fn offset_in(to_slide: deckcraft_geom::Affine, dx: f64, dy: f64) -> (f64, f64) {
    let back = to_slide.inverse();
    let v = back * deckcraft_geom::Point::new(dx, dy) - back * deckcraft_geom::Point::ZERO;
    if v.x.is_finite() && v.y.is_finite() { (v.x, v.y) } else { (dx, dy) }
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    if s.doc()?.selection.text.is_some() && ids_param(p, "ids").is_none() {
        return super::text::delete_dir(s, "forward");
    }
    if slides_scope(s, p) && ids_param(p, "ids").is_none() {
        return s.execute("slide.delete", &json!({}));
    }
    // With table cells selected, Delete clears their text and keeps the table, as in PowerPoint.
    let sel = &s.doc()?.selection;
    if ids_param(p, "ids").is_none() && p.get("id").is_none() && sel.cells.is_some_and(|c| sel.shapes == [c.0]) {
        return super::table::clear_selected_cells(s);
    }
    let ids = targets(s, p)?;
    if ids.is_empty() {
        return ok();
    }
    s.edit(|doc, sel| {
        let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| bad("edit.delete", "no slide"))?;
        let mut before = Vec::new();
        deckcraft_model::walk(shapes, &mut |s, _| before.push(s.id));
        let n = remove_shapes(shapes, &ids);
        // Everything that is gone: the given ids plus group descendants and emptied groups.
        let mut left = Vec::new();
        deckcraft_model::walk(shapes, &mut |s, _| left.push(s.id));
        let mut gone = ids.clone();
        gone.extend(before.into_iter().filter(|i| !left.contains(i)));
        // Animations of deleted shapes go too.
        if sel.target == crate::Target::Slides
            && let Some(sl) = doc.slides.get_mut(sel.slide)
        {
            let sl = Arc::make_mut(sl);
            sl.animations.retain(|a| !gone.contains(&a.shape));
            // Effects triggered by a deleted shape fall back to the main sequence.
            for a in sl.animations.iter_mut().filter(|a| a.trigger.is_some_and(|t| gone.contains(&t))) {
                a.trigger = None;
            }
        }
        sel.shapes.retain(|i| !ids.contains(i));
        sel.text = None;
        Ok(json!({"deleted": n}))
    })
}

/// Remove shapes by id anywhere in the tree; empty groups go too.
pub(crate) fn remove_shapes(shapes: &mut Vec<Shape>, ids: &[ShapeId]) -> usize {
    let before = count(shapes);
    fn rec(v: &mut Vec<Shape>, ids: &[ShapeId], depth: usize) {
        v.retain(|s| !ids.contains(&s.id));
        if depth > 64 {
            return;
        }
        for s in v.iter_mut() {
            if let Some(ch) = s.children_mut() {
                rec(ch, ids, depth + 1);
            }
        }
        v.retain(|s| !s.is_group() || !s.children().is_empty());
    }
    rec(shapes, ids, 0);
    before.saturating_sub(count(shapes))
}

fn count(v: &[Shape]) -> usize {
    let mut n = 0;
    deckcraft_model::walk(v, &mut |_, _| n += 1);
    n
}

fn select_all(s: &mut Session, p: &Value) -> Result<Value> {
    match p.get("scope") {
        None | Some(Value::Null) => {}
        Some(Value::String(v)) if v == "slides" => return select_all_slides(s),
        Some(_) => return Err(bad("edit.selectAll", "scope must be \"slides\"")),
    }
    if s.doc()?.selection.text.is_some() {
        return s.execute("text.selectAll", &json!({}));
    }
    s.select(|_, sel| {
        sel.text = None;
    })?;
    let ids: Vec<ShapeId> = s.doc()?.shapes().iter().filter(|x| !x.hidden && !x.locked).map(|x| x.id).collect();
    s.select(|_, sel| sel.shapes = ids.clone())?;
    Ok(json!({"ids": ids}))
}

/// Thumbnail-pane / sorter select all: every slide, hidden ones included. The current
/// slide stays where it is (the canvas must not jump), so this is not `slide.selectSlides`.
fn select_all_slides(s: &mut Session) -> Result<Value> {
    if s.doc()?.selection.target != crate::Target::Slides {
        return Err(bad("edit.selectAll", "the slide list is not shown while editing a master"));
    }
    let ids: Vec<SlideId> = s.doc()?.doc.slides.iter().map(|x| x.id).collect();
    s.select(|_, sel| {
        sel.slides = ids.clone();
        sel.shapes.clear();
        sel.text = None;
        sel.cells = None;
    })?;
    Ok(json!({"selected": ids}))
}

fn deselect(s: &mut Session, _p: &Value) -> Result<Value> {
    s.painter = None;
    s.anim_painter = None;
    s.select(|_, sel| {
        if let Some(t) = sel.text.take() {
            // Esc while editing text selects the shape.
            if !t.notes {
                sel.shapes = vec![t.shape];
            }
        } else {
            sel.shapes.clear();
            sel.cells = None;
        }
    })?;
    ok()
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = match ids_param(p, "ids") {
        Some(v) => v,
        None => id_param(p, "id", "edit.select")?.map(|i| vec![i]).unwrap_or_default(),
    };
    let add = bool_or(p, "add", false);
    let toggle = bool_or(p, "toggle", false);
    let valid: Vec<ShapeId> = ids.into_iter().filter(|i| s.active().is_some_and(|d| d.shape(*i).is_some())).collect();
    s.select(|_, sel| {
        sel.text = None;
        sel.cells = None;
        if toggle {
            for i in &valid {
                if let Some(k) = sel.shapes.iter().position(|x| x == i) {
                    sel.shapes.remove(k);
                } else {
                    sel.shapes.push(*i);
                }
            }
        } else if add {
            for i in &valid {
                if !sel.shapes.contains(i) {
                    sel.shapes.push(*i);
                }
            }
        } else {
            sel.shapes = valid.clone();
        }
    })?;
    Ok(json!({"selected": s.doc()?.selection.shapes}))
}
/// Run several commands as one edit: the outer command pushes a single undo step for all of them
/// (an inner command sees a depth above zero and keeps its own step only for a nested call).
fn batch(s: &mut Session, p: &Value) -> Result<Value> {
    let Some(commands) = p.get("commands").and_then(Value::as_array) else {
        return Err(bad("edit.batch", "missing `commands`"));
    };
    if commands.len() > 10_000 {
        return Err(bad("edit.batch", "more than 10,000 commands"));
    }
    // A missing `id` is a request bug, not a per-command failure: refuse the whole batch
    // before anything runs, so a later error cannot leave a half-applied take behind.
    if commands.iter().any(|c| c.get("id").and_then(Value::as_str).is_none()) {
        return Err(bad("edit.batch", "each command needs an `id`"));
    }
    let atomic = p.get("atomic").and_then(Value::as_bool).unwrap_or(false);
    let original = if atomic { batch_snapshot(s) } else { None };
    let mut ran = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let mut panicked = false;
    for c in commands {
        let Some(id) = c.get("id").and_then(Value::as_str) else {
            return Err(bad("edit.batch", "each command needs an `id`"));
        };
        // Closing, opening or switching the document mid-batch would pull the document out
        // from under the later entries (the outer rollback cannot restore a closed document,
        // and later entries would run against whatever document became active): report such
        // entries and carry on with the still-open document.
        if matches!(
            id,
            "file.close"
                | "file.new"
                | "file.open"
                | "file.openBytes"
                | "file.adopt"
                | "file.recovery.open"
                | "file.recovery.save"
                | "file.recovery.discard"
                | "file.revert"
                | "file.save"
                | "file.saveAs"
                | "file.saveTemplate"
                | "file.export"
                | "window.next"
        ) {
            failed.push(format!("{id}: a batch cannot change the open document"));
            continue;
        }
        if matches!(id, "edit.undo" | "edit.redo") {
            failed.push(format!("{id}: a batch cannot change history"));
            continue;
        }
        // The engine rolls a failed command back only at depth 0; an inner one is put back here,
        // so a half-applied command never joins the batch's single undo step. Commands such as
        // `text.deleteSurrounding` that manage their own history entry must not add a child step
        // inside a batch; the outer batch pushes the one undo step.
        let before = batch_snapshot(s);
        let interaction_before = s.active().and_then(|d| d.interaction.clone());
        let undo_len = s.active().map_or(0, |d| d.history.undo.len());
        let redo_before = s.active().map(|d| d.history.redo.clone()).unwrap_or_default();
        let limits = s.active().map(|d| (d.history.limit, d.history.byte_limit));
        let params = c.get("params").cloned().filter(|v| !v.is_null()).unwrap_or_else(|| Value::Object(Default::default()));
        // A child step must not evict history while it runs: at the limit `push_undo` drops the
        // oldest step, so truncating back to `undo_len` would keep a stack that no longer holds it
        // and the outer batch step would drop a second, unrelated step. Lift both limits for the
        // child and put them back with it, so the truncation restores exactly what was there.
        if let Some(st) = s.active_mut() {
            st.history.limit = usize::MAX;
            st.history.byte_limit = usize::MAX;
        }
        let panics_before = s.panics_caught;
        let outcome = s.execute(id, &params);
        panicked |= s.panics_caught != panics_before;
        if let Some(st) = s.active_mut() {
            // The batch is the one undo step; a deferred AutoCorrect entry would add a second.
            st.autocorrected = None;
            if let Some((limit, byte_limit)) = limits {
                st.history.limit = limit;
                st.history.byte_limit = byte_limit;
            }
            // A child that completed an interaction started before the batch pushed that
            // interaction's own undo step without changing the presentation. Keep that entry;
            // the batch owns only the steps its children added after it.
            let mut keep = undo_len;
            if let Some(interaction) = &interaction_before
                && st.interaction.as_ref().is_none_or(|cur| cur.label != interaction.label || !Arc::ptr_eq(&cur.doc, &interaction.doc))
                && let Some(entry) = st.history.undo.get(undo_len)
                && entry.label == interaction.label
                && Arc::ptr_eq(&entry.doc, &interaction.doc)
                && entry.selection == interaction.selection
                && entry.vertex_kind == interaction.vertex_kind
            {
                keep = undo_len + 1;
            }
            if st.history.undo.len() > keep {
                st.history.undo.truncate(keep);
            }
            st.history.redo = redo_before;
        }
        match outcome {
            Ok(v) => {
                if id == "edit.batch" {
                    // A nested batch reports its own run count and failures: merge them so a
                    // caller never sees `ran: 1, failed: []` for an inner batch that ran nothing.
                    ran += v.get("ran").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
                    if let Some(inner) = v.get("failed").and_then(Value::as_array) {
                        failed.extend(inner.iter().filter_map(|f| f.as_str().map(String::from)));
                    }
                } else {
                    ran += 1;
                }
            }
            // One bad clip must not discard the rest of the take: report it and carry on.
            Err(e) => {
                if let Some(before) = before.as_ref() {
                    batch_restore(s, before);
                }
                failed.push(format!("{id}: {e}"));
            }
        }
    }
    // An atomic batch is all-or-nothing: any failed entry restores the presentation, selection and
    // in-progress text/pointer state the batch started from, so a caller replacing a recording
    // cannot leave half of it written or a child's composition/interaction behind.
    if atomic && !failed.is_empty() {
        if let Some(original) = original.as_ref() {
            batch_restore(s, original);
            // A child may have panicked after editing and the guard saved that intermediate state;
            // write recovery again so a crash after the rollback does not restore the reverted edit.
            if panicked
                && let Some(dir) = s.recovery_dir.clone()
                && let Err(e) = crate::recovery::save(s, &dir)
            {
                log::error!("recovery save after atomic rollback failed: {e}");
            }
        }
        ran = 0;
    }
    Ok(json!({"ran": ran, "failed": failed}))
}

#[derive(Clone)]
struct BatchSnapshot {
    uid: u64,
    doc: Arc<Presentation>,
    selection: Selection,
    composition: Option<Composition>,
    interaction: Option<Interaction>,
    last_duplicate: Option<(usize, crate::Target, Vec<(ShapeId, ShapeId)>)>,
    clipboard: Clipboard,
}

fn batch_snapshot(s: &Session) -> Option<BatchSnapshot> {
    s.active().map(|d| BatchSnapshot {
        uid: d.uid,
        doc: d.doc.clone(),
        selection: d.selection.clone(),
        composition: d.composition.clone(),
        interaction: d.interaction.clone(),
        last_duplicate: d.last_duplicate.clone(),
        clipboard: s.clipboard.clone(),
    })
}

/// Put the active document back to `snap`; returns whether anything visible changed.
fn batch_restore(s: &mut Session, snap: &BatchSnapshot) -> bool {
    let Some(st) = s.active_mut() else { return false };
    if st.uid != snap.uid {
        return false;
    }
    let changed = !Arc::ptr_eq(&st.doc, &snap.doc)
        || st.selection != snap.selection
        || st.composition.is_some() != snap.composition.is_some()
        || st.interaction.is_some() != snap.interaction.is_some();
    st.doc = snap.doc.clone();
    st.selection = snap.selection.clone();
    st.composition = snap.composition.clone();
    st.interaction = snap.interaction.clone();
    st.last_duplicate = snap.last_duplicate.clone();
    if changed {
        st.revision += 1;
    }
    s.clipboard = snap.clipboard.clone();
    changed
}

#[cfg(test)]
mod batch_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde_json::json;

    use crate::Session;

    /// A batch over the limit runs nothing: the caller sees the refusal, not a partial take.
    #[test]
    fn a_batch_over_the_limit_runs_no_command() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let before = s.doc().unwrap().revision;
        let slides = s.doc().unwrap().doc.slides.len();
        let commands: Vec<serde_json::Value> = (0..10_001).map(|_| json!({"id": "slide.new", "params": {"layout": "blank"}})).collect();
        let err = s.execute("edit.batch", &json!({"commands": commands})).unwrap_err();
        assert!(err.to_string().contains("10,000"), "{err}");
        assert_eq!(s.doc().unwrap().revision, before, "nothing ran before the refusal");
        assert_eq!(s.doc().unwrap().doc.slides.len(), slides, "no slide was added");
    }

    #[test]
    fn a_batch_cannot_switch_documents_or_change_history() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        let first = s.documents()[0].uid;
        s.set_active(0);
        let before = s.doc().unwrap().doc.slides.len();
        let v = s
            .execute(
                "edit.batch",
                &json!({"commands": [
                    {"id": "window.next", "params": {"index": 1}},
                    {"id": "slide.new", "params": {"layout": "blank"}},
                    {"id": "edit.undo"}
                ]}),
            )
            .unwrap();
        assert_eq!(s.active().unwrap().uid, first, "the batch stays on its document");
        assert_eq!(v["ran"], 1);
        let failed = v["failed"].as_array().unwrap();
        assert!(failed.iter().any(|f| f.as_str().unwrap().contains("window.next")), "{failed:?}");
        assert!(failed.iter().any(|f| f.as_str().unwrap().contains("edit.undo")), "{failed:?}");
        assert_eq!(s.doc().unwrap().doc.slides.len(), before + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), before, "the batch is one undo step");
    }

    /// Every entry needs an `id`: the old `command` alias is not read.
    #[test]
    fn a_batch_entry_needs_an_id_not_a_command_alias() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let err = s.execute("edit.batch", &json!({"commands": [{"command": "slide.new", "params": {"layout": "blank"}}]})).unwrap_err();
        assert!(err.to_string().contains("each command needs an `id`"), "{err}");
    }

    /// A child step that manages its own history entry must not evict history inside a batch: at
    /// the limit its push drops the oldest step, and the truncation back to the batch's length then
    /// keeps a stack that no longer holds it.
    #[test]
    fn a_child_step_at_the_history_limit_evicts_nothing() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("insert.textBox", &json!({"rect": [100, 50, 400, 40]})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.execute("text.insert", &json!({"text": "abc"})).unwrap();
        s.active_mut().unwrap().history.limit = 2;
        s.execute("format.paragraph", &json!({"align": "center"})).unwrap();
        s.execute("format.paragraph", &json!({"align": "left"})).unwrap();
        let steps = |s: &Session| -> (Vec<String>, Vec<usize>) {
            let st = s.active().unwrap();
            (
                st.history.undo.iter().map(|e| e.label.clone()).collect(),
                st.history.undo.iter().map(|e| std::sync::Arc::as_ptr(&e.doc) as usize).collect(),
            )
        };
        let (before_labels, before_docs) = steps(&s);
        assert!(before_labels.len() >= 2, "there is history to evict: {before_labels:?}");
        s.execute("edit.batch", &json!({"commands": [{"id": "text.deleteSurrounding", "params": {"before": 1, "after": 0, "bytes": false}}]}))
            .unwrap();
        let (after_labels, after_docs) = steps(&s);
        assert!(!after_labels.iter().any(|l| l == "Delete Text"), "the child step must not stay in history: {after_labels:?}");
        assert_eq!(after_labels.last().map(String::as_str), Some("Batch Edit"), "{after_labels:?}");
        assert_eq!(
            after_docs[after_docs.len() - 2],
            *before_docs.last().unwrap(),
            "the step before the batch must survive the child push: {after_labels:?}"
        );
    }

    /// A missing `id` anywhere refuses the whole batch before anything runs: a later entry
    /// must not leave a half-applied take behind.
    #[test]
    fn a_missing_id_anywhere_runs_no_command() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let slides = s.doc().unwrap().doc.slides.len();
        let commands = vec![json!({"id": "slide.new", "params": {"layout": "blank"}}), json!({"params": {"layout": "blank"}})];
        let err = s.execute("edit.batch", &json!({"commands": commands})).unwrap_err();
        assert!(err.to_string().contains("each command needs an `id`"), "{err}");
        assert_eq!(s.doc().unwrap().doc.slides.len(), slides, "nothing ran before the refusal");
    }

    /// A failed atomic batch puts back selection-only changes too: `slide.go`, `edit.select` and
    /// `edit.deselect` leave the presentation Arc alone, so an Arc equality check alone missed them.
    #[test]
    fn a_failed_atomic_batch_restores_a_selection_change() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let shape = s.execute("insert.textBox", &json!({"rect": [100, 50, 400, 40]})).unwrap()["id"].as_u64().unwrap();
        let shape_slide = s.active().unwrap().selection.slide;
        let other = 1 - shape_slide;

        // slide.go moves only the selection; the failed batch returns to the starting slide.
        s.execute("edit.deselect", &json!({})).unwrap();
        s.execute("slide.go", &json!({"index": other})).unwrap();
        let v = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "slide.go", "params": {"index": shape_slide}},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        assert_eq!(v["ran"], 0);
        assert_eq!(s.active().unwrap().selection.slide, other, "slide.go is rolled back");

        // edit.select inside a failed atomic batch leaves the selection as it was.
        s.execute("slide.go", &json!({"index": shape_slide})).unwrap();
        s.execute("edit.deselect", &json!({})).unwrap();
        assert!(s.active().unwrap().selection.shapes.is_empty());
        let v = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "edit.select", "params": {"ids": [shape]}},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        assert_eq!(v["ran"], 0);
        assert!(s.active().unwrap().selection.shapes.is_empty(), "edit.select is rolled back: {:?}", s.active().unwrap().selection.shapes);

        // edit.deselect inside a failed atomic batch keeps the selected shape.
        s.execute("edit.select", &json!({"ids": [shape]})).unwrap();
        assert_eq!(s.active().unwrap().selection.shapes, vec![deckcraft_model::ShapeId(shape as u32)]);
        let v = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "edit.deselect"},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        assert_eq!(v["ran"], 0);
        assert_eq!(s.active().unwrap().selection.shapes, vec![deckcraft_model::ShapeId(shape as u32)], "edit.deselect is rolled back");
    }

    /// A failed atomic batch restores the composition state the batch started from: a child's
    /// pending preedit must not survive and swallow the next character typed.
    #[test]
    fn a_failed_atomic_batch_restores_composition_state() {
        let mut s = Session::with_new();
        let id = s.execute("insert.textBox", &json!({"rect": [100, 50, 400, 40]})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.execute("text.select", &json!({"anchor": [0, 0], "caret": [0, 0]})).unwrap();
        s.execute("text.insert", &json!({"text": "abc"})).unwrap();
        s.execute("text.select", &json!({"anchor": [0, 0], "caret": [0, 0]})).unwrap();
        let text = |s: &Session| {
            s.doc()
                .unwrap()
                .current_slide()
                .unwrap()
                .shapes
                .iter()
                .find(|sh| sh.id.0 == id as u32)
                .and_then(|sh| sh.text.as_ref())
                .map(|t| t.text())
                .unwrap_or_default()
        };

        let v = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "text.compose", "params": {"text": "X"}},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        assert_eq!(v["ran"], 0);
        assert!(s.doc().unwrap().composition.is_none(), "the failed batch leaves no stale composition");
        assert_eq!(text(&s), "abc");
        s.execute("text.compose", &json!({"text": "Y"})).unwrap();
        assert_eq!(text(&s), "Yabc", "the next composition replaces the caret, not a rolled-back range");
    }

    /// A failed atomic batch restores the pointer interaction it replaced, and does not clear a
    /// valid interaction that existed before the batch.
    #[test]
    fn a_failed_atomic_batch_restores_interaction_state() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 80.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        let undo_len = s.active().unwrap().history.undo.len();

        let v = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "shape.rotate", "params": {"by": 10.0, "gesture": "move", "ids": [id]}},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        assert_eq!(v["ran"], 0);
        assert!(s.active().unwrap().interaction.is_none(), "a child gesture is rolled back with the batch");
        s.execute("shape.move", &json!({"dx": 10.0, "dy": 0.0})).unwrap();
        assert_eq!(s.active().unwrap().history.undo.len(), undo_len + 1, "an ordinary edit records its undo step");

        // A valid interaction from before the batch is preserved by the rollback.
        s.execute("shape.rotate", &json!({"by": 5.0, "gesture": "move", "ids": [id]})).unwrap();
        let v = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "shape.move", "params": {"dx": 5.0, "dy": 0.0, "ids": [id]}},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        assert_eq!(v["ran"], 0);
        assert_eq!(s.active().unwrap().interaction.as_ref().map(|i| i.label.as_str()), Some("Rotation"), "the existing interaction survives");
    }

    /// Document-changing entries cannot run inside a batch: they are reported and the later
    /// entries still run against the still-open document.
    #[test]
    fn document_changing_entries_are_reported_not_run() {
        for id in [
            "file.close",
            "file.new",
            "file.open",
            "file.openBytes",
            "file.adopt",
            "file.recovery.open",
            "file.recovery.save",
            "file.recovery.discard",
            "file.revert",
            "file.save",
            "file.saveAs",
            "file.saveTemplate",
            "file.export",
        ] {
            let mut s = Session::with_new();
            s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
            let uid = s.doc().unwrap().uid;
            let v = s.execute("edit.batch", &json!({"commands": [{"id": id}, {"id": "slide.new", "params": {"layout": "blank"}}]})).unwrap();
            let failed = v.get("failed").and_then(|f| f.as_array()).cloned().unwrap_or_default();
            assert_eq!(failed.len(), 1, "{id}: {v}");
            assert!(failed[0].as_str().is_some_and(|m| m.contains(id)), "{id}: {v}");
            assert_eq!(v.get("ran").and_then(|r| r.as_u64()), Some(1), "{id}: {v}");
            assert_eq!(s.doc().unwrap().uid, uid, "{id}: the document is still open");
        }
    }

    #[test]
    fn a_batch_preserves_the_completion_step_of_an_earlier_interaction() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 80.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        s.execute("shape.rotate", &json!({"by": 5.0, "gesture": "move", "ids": [id]})).unwrap();
        let n = s.active().unwrap().history.undo.len();
        s.execute("edit.batch", &json!({"commands": [{"id": "shape.rotate", "params": {"gesture": "end"}}]})).unwrap();
        assert_eq!(s.active().unwrap().history.undo.len(), n + 1, "the rotation stays undoable");
        assert_eq!(s.active().unwrap().history.undo.last().unwrap().label, "Rotation");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!((s.doc().unwrap().shape(crate::ShapeId(id as u32)).unwrap().xfrm.unwrap().rot - 0.0).abs() < 0.01);
    }

    #[test]
    fn an_atomic_rollback_restores_the_last_duplicate_offset() {
        let mut s = Session::with_new();
        let a = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 80.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [a]})).unwrap();
        let b = s.execute("edit.duplicate", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        s.execute("shape.move", &json!({"dx": 37.0, "dy": 11.0, "ids": [b]})).unwrap();
        // Duplicate+moving B again teaches `last_duplicate` B's displacement; this duplicates the
        // moved B, not A, so redo the base state after a rollback.
        let _ = s
            .execute(
                "edit.batch",
                &json!({"atomic": true, "commands": [
                    {"id": "edit.duplicate", "params": {"ids": [b]}},
                    {"id": "no.such.command"}
                ]}),
            )
            .unwrap();
        let c = s.execute("edit.duplicate", &json!({"ids": [b]})).unwrap()["ids"][0].as_u64().unwrap();
        let pos = |id: u64| {
            let sh = s.doc().unwrap().shape(crate::ShapeId(id as u32)).unwrap();
            let x = sh.xfrm.unwrap();
            (x.x, x.y)
        };
        let (bx, by) = pos(b);
        let (cx, cy) = pos(c);
        assert!((cx - bx).abs() > 1.0 || (cy - by).abs() > 1.0, "the next Duplicate uses an offset: {cx},{cy} vs {bx},{by}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_slides_keep_comments_attached_to_their_copied_shapes() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50]})).unwrap()["id"].as_u64().unwrap();
        let original = ShapeId(u32::try_from(id).unwrap());
        s.execute("comment.add", &json!({"text": "Check these figures", "id": id})).unwrap();

        let check = |s: &Session, index: usize| {
            let slide = &s.doc().unwrap().doc.slides[index];
            let anchor = slide.comments[0].shape.expect("the pasted comment keeps its anchor");
            assert_ne!(anchor, original, "the pasted shape has a fresh id");
            assert!(slide.shapes.iter().any(|shape| shape.id == anchor), "comment points to a shape on the pasted slide");
        };

        s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        s.execute("edit.paste", &json!({"scope": "slides"})).unwrap();
        check(&s, 1);
        assert_eq!(s.doc().unwrap().doc.slides[0].comments[0].shape, Some(original));

        let mut other = Session::with_new();
        // Allocate a colliding shape id in the destination deck; it must not acquire the comment.
        let other_id = other.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10, 10, 50, 50]})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(other_id, id);
        other.clipboard = s.clipboard.clone();
        other.execute("edit.paste", &json!({"scope": "slides"})).unwrap();
        check(&other, 1);
        assert!(other.doc().unwrap().doc.slides[0].comments.is_empty());

        s.execute("slide.go", &json!({"index": 0})).unwrap();
        s.execute("edit.cut", &json!({"scope": "slides"})).unwrap();
        s.execute("edit.paste", &json!({"scope": "slides"})).unwrap();
        check(&s, 1);
    }

    #[test]
    fn pasted_slides_join_the_section_of_the_slide_they_follow() {
        let mut s = Session::with_new();
        for t in ["B", "C"] {
            s.execute("slide.new", &json!({"title": t})).expect("new");
        }
        s.execute("section.add", &json!({"name": "First", "at": 0})).expect("First");
        s.execute("section.add", &json!({"name": "Second", "at": 2})).expect("Second");
        let before = s.doc().expect("doc").doc.sections.clone();

        s.execute("slide.go", &json!({"index": 0})).expect("go");
        s.execute("edit.copy", &json!({"scope": "slides"})).expect("copy");
        s.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");

        let st = s.doc().expect("doc");
        let pasted = st.doc.slides[1].id;
        assert_eq!(st.selection.slides, vec![pasted]);
        let sec = st.doc.section_of(pasted).and_then(|i| st.doc.sections.get(i)).map(|x| x.name.as_str());
        assert_eq!(sec, Some("First"), "sections {:?}", st.doc.sections);
        let order: Vec<_> = st.doc.sections.iter().flat_map(|x| x.slides.iter().copied()).collect();
        let slides: Vec<_> = st.doc.slides.iter().map(|x| x.id).collect();
        assert_eq!(order, slides, "sections follow the slide order");
        s.execute("edit.undo", &json!({})).expect("undo");
        assert_eq!(s.doc().expect("doc").doc.sections, before, "undo restores the sections");
    }

    #[test]
    fn slides_pasted_after_a_slide_in_no_section_join_none() {
        let mut s = Session::with_new();
        for t in ["B", "C"] {
            s.execute("slide.new", &json!({"title": t})).expect("new");
        }
        s.execute("section.add", &json!({"name": "First", "at": 0})).expect("First");
        s.execute("section.add", &json!({"name": "Second", "at": 1})).expect("Second");
        s.edit(|doc, _| {
            let last = doc.slides.last().expect("slide").id;
            for sec in &mut doc.sections {
                sec.slides.retain(|x| *x != last);
            }
            Ok(json!({}))
        })
        .expect("edit");
        let before = s.doc().expect("doc").doc.sections.clone();

        s.execute("slide.go", &json!({"index": 2})).expect("go");
        s.execute("edit.copy", &json!({"scope": "slides"})).expect("copy");
        s.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");

        let st = s.doc().expect("doc");
        let pasted = st.doc.slides[3].id;
        assert_eq!(st.doc.section_of(pasted), None, "sections {:?}", st.doc.sections);
        assert_eq!(st.doc.sections, before, "no section gains the copy");
    }
}
