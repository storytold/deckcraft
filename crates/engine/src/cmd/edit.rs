//! Edit menu: undo/redo, clipboard, duplicate, delete, select all.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_model::text::TextBody;
use deckcraft_model::{MediaId, Shape, ShapeId, Slide, SlideId};
use serde_json::{Value, json};

use super::{
    CommandSpec, NO_ID_SPACE, bad, base64_encode, bool_or, can_redo, can_undo, cmd, has_doc, has_selection, has_slide, id_param, ids_param, ok,
    reuse, richclip, str_param, targets, xfrm_of,
};
use crate::{HistoryEntry, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "edit.undo", "Undo", ["Edit"], Some("Cmd+Z"), "{}", can_undo, undo),
        cmd!(noundo "edit.redo", "Redo", ["Edit"], Some("Cmd+Y"), "{}", can_redo, redo),
        cmd!("edit.cut", "Cut", ["Home", "Clipboard"], Some("Cmd+X"), "{scope?: slides} → {text, html?}", has_doc, cut),
        cmd!(noundo "edit.copy", "Copy", ["Home", "Clipboard"], Some("Cmd+C"), "{scope?: slides} → {text, html?}", has_doc, copy),
        cmd!(
            "edit.paste",
            "Paste",
            ["Home", "Clipboard"],
            Some("Cmd+V"),
            "{text?: plain text to paste, html?: rich text from another app, scope?: slides} → {ids | id: of a new text box | slides | caret, lostLinks?: links removed because their slide is in the presentation copied from, lostReturns?: zooms that no longer return}, null with nothing to paste",
            has_doc,
            paste
        ),
        cmd!(
            "edit.pasteSpecial",
            "Paste Special",
            ["Home", "Clipboard"],
            None,
            "{as: destinationTheme|keepSource|picture|text} — Use Destination Theme, Keep Source Formatting, Picture (PNG), Keep Text Only. → as edit.paste; picture: {id}; text: {id} of a new text box, or {caret}",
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
            s.clipboard = crate::Clipboard { text: Some(sliced), plain: plain.clone(), ..crate::Clipboard::copied_from(st) };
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
        s.clipboard = crate::Clipboard { slides, media, plain: plain.clone(), ..crate::Clipboard::copied_from(st) };
        return Ok(plain);
    }
    // Selected table cells copy as their text: a tab between cells and a paragraph per row.
    if let Some(plain) = super::table::selected_cells_text(st).filter(|_| p.get("id").is_none() && p.get("ids").is_none()) {
        s.clipboard = crate::Clipboard { text: Some(TextBody::from_text(&plain)), plain: plain.clone(), ..crate::Clipboard::copied_from(st) };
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
    s.clipboard = crate::Clipboard { shapes, placeholders, media, plain: plain.clone(), source_theme, ..crate::Clipboard::copied_from(st) };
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
fn walk_mut(shapes: &mut [Shape], f: &mut dyn FnMut(&mut Shape)) {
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

/// The slides that links from another presentation may still lead to: none, except in the file they were copied from,
/// closed and opened again, where a slide that is still the same keeps its links.
fn slides_still_there(clip: &crate::Clipboard, st: &crate::DocState) -> HashMap<SlideId, SlideId> {
    let Some(((file, then), path)) = clip.file.as_ref().zip(st.path.as_ref()) else { return HashMap::new() };
    if crate::io::same_file_key(file) != crate::io::same_file_key(path) {
        return HashMap::new();
    }
    then.slides.iter().filter(|sl| same_slide(sl, then, &st.doc)).map(|sl| (sl.id, sl.id)).collect()
}

/// Whether `slide` of `then` is the same in `now`, pictures included: their ids, like a slide's, can name others there.
fn same_slide(slide: &Slide, then: &deckcraft_model::Presentation, now: &deckcraft_model::Presentation) -> bool {
    let media = |doc: &deckcraft_model::Presentation, id| doc.media(id).map(|m| (m.data.clone(), m.link.clone()));
    now.slide(slide.id).is_some_and(|sl| sl == slide) && crate::media_refs::slide_media(slide).into_iter().all(|id| media(then, id) == media(now, id))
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
    // Slide ids repeat across presentations, so a link from another one is kept only when its
    // slide is pasted too, or when that one is this file opened again.
    let foreign = s.clipboard.from != Some(s.doc()?.uid);
    let still_there = if foreign { slides_still_there(&s.clipboard, s.doc()?) } else { HashMap::new() };
    let (editing, notes) = s.doc()?.selection.text.as_ref().map_or((false, false), |t| (true, t.notes));
    // Copied shapes are pasted as shapes even while a text box is being edited (the caret leaves it), but never into the notes.
    if editing && (notes || s.clipboard.text.is_some() || s.clipboard.shapes.is_empty()) {
        if let Some(mut body) = s.clipboard.text.clone() {
            let mut lost = reuse::Lost::default();
            if foreign {
                // Only the runs are pasted, so a link of a default or an end mark is not one to report.
                body.list_style = Default::default();
                for p in &mut body.paragraphs {
                    (p.def_props, p.end_props) = Default::default();
                }
                reuse::relink_text(&mut body, &[], false, &still_there, &mut lost);
            }
            let mut reply = super::text::paste_body(s, &body)?;
            lost.report(&mut reply);
            return Ok(reply);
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
            let mut copies = vec![];
            let mut slide_map = HashMap::new();
            for from in &clip.slides {
                let mut sl = from.clone();
                sl.id = SlideId(doc.alloc_id().ok_or_else(|| bad("edit.paste", NO_ID_SPACE))?);
                let map = reid("edit.paste", doc, &mut sl.shapes)?;
                remap_animations(&mut sl.animations, &map);
                remap_comments(&mut sl.comments, &map);
                crate::media_refs::visit_mut::slide(&mut sl, &mut remap_media(&media));
                if doc.layout(sl.layout).is_none() {
                    sl.layout = doc.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();
                }
                slide_map.insert(from.id, sl.id);
                copies.push(sl);
            }
            let mut lost = reuse::Lost::default();
            if foreign {
                slide_map.extend(still_there);
                for sl in &mut copies {
                    reuse::relink_shapes(None, &mut sl.shapes, &slide_map, &mut lost, 0);
                    reuse::relink_text(&mut sl.notes, &[], false, &slide_map, &mut lost);
                }
            }
            let new_ids: Vec<SlideId> = copies.iter().map(|sl| sl.id).collect();
            for (k, sl) in copies.into_iter().enumerate() {
                doc.slides.insert((at + k).min(doc.slides.len()), Arc::new(sl));
            }
            // After a slide in no section the copies stay in none, so the sections keep the slide order.
            if at.checked_sub(1).and_then(|i| doc.slides.get(i)).is_none_or(|prev| doc.section_of(prev.id).is_some()) {
                super::slide::reassign_sections(doc, &new_ids, at);
            }
            sel.slide = (at + new_ids.len()).saturating_sub(1).min(doc.slides.len().saturating_sub(1));
            sel.slides = new_ids.clone();
            sel.shapes.clear();
            let mut reply = json!({"slides": new_ids.len()});
            lost.report(&mut reply);
            Ok(reply)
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
            let mut lost = reuse::Lost::default();
            if foreign {
                reuse::relink_shapes(None, &mut shapes, &still_there, &mut lost, 0);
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
            let mut reply = json!({"ids": ids});
            lost.report(&mut reply);
            Ok(reply)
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

    /// #3342: a link in a pasted slide, shape or text leads to its slide's copy or nowhere, never to
    /// the slide that has the same id in the presentation pasted into. Inside one presentation it
    /// leads where it did.
    #[test]
    fn a_link_pasted_into_another_presentation_never_jumps_to_an_unrelated_slide() {
        let deck = || {
            let mut s = Session::with_new();
            for title in ["Two", "Three"] {
                s.execute("slide.new", &json!({"title": title})).unwrap();
            }
            s
        };
        let links = |s: &Session, slides: &[usize]| -> Vec<SlideId> {
            let doc = &s.doc().unwrap().doc;
            let mut found = vec![];
            for sl in slides.iter().map(|i| &doc.slides[*i]) {
                deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                    let runs = sh.text.iter().flat_map(|t| &t.paragraphs).flat_map(|p| &p.runs).map(|r| &r.props.link);
                    found.extend(runs.chain([&sh.click]).flatten().filter_map(|h| match h.action {
                        deckcraft_model::text::Action::Slide { slide } => Some(slide),
                        _ => None,
                    }));
                });
            }
            found
        };
        // Slide 0 has a shape linked to slide 1 and text linked to slide 2.
        let mut s = deck();
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        let shape = s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 200, 80]})).unwrap()["id"].clone();
        s.execute("insert.hyperlink", &json!({"id": shape, "slide": 1})).unwrap();
        let text = s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 200, 200, 80], "text": "Go"})).unwrap()["id"].clone();
        s.execute("text.edit", &json!({"id": text})).unwrap();
        s.execute("text.selectAll", &json!({})).unwrap();
        s.execute("insert.hyperlink", &json!({"slide": 2})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        let copied_text = s.clipboard.clone();
        s.execute("edit.deselect", &json!({})).unwrap();
        s.execute("edit.select", &json!({"ids": [shape, text]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        let copied_shapes = s.clipboard.clone();
        let ids: Vec<SlideId> = s.doc().unwrap().doc.slides.iter().map(|sl| sl.id).collect();
        let mut copied_slides = |picked: &[usize]| {
            s.doc_mut().unwrap().selection = crate::Selection { slides: picked.iter().map(|i| ids[*i]).collect(), ..Default::default() };
            s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
            s.clipboard.clone()
        };
        let (one, two, all) = (copied_slides(&[0]), copied_slides(&[0, 1]), copied_slides(&[0, 1, 2]));

        // (what was copied, slides pasted, places among them that the kept links lead to, links lost)
        let cases =
            [("shapes", copied_shapes, 0, vec![], 2), ("one slide", one, 1, vec![], 2), ("two", two, 2, vec![1], 1), ("all", all, 3, vec![1, 2], 0)];
        for (name, clip, pasted, kept, lost) in cases {
            let mut other = deck();
            other.execute("slide.go", &json!({"index": 0})).unwrap();
            let own: Vec<SlideId> = other.doc().unwrap().doc.slides.iter().map(|sl| sl.id).collect();
            assert_eq!(own, ids, "slide ids repeat across presentations");
            other.clipboard = clip.clone();
            let out = other.execute("edit.paste", &json!({})).unwrap();
            assert_eq!(out.get("lostLinks").and_then(Value::as_u64).unwrap_or(0), lost, "{name}: {out}");
            let slides: Vec<usize> = if pasted == 0 { vec![0] } else { (1..=pasted).collect() };
            let expected: Vec<SlideId> = kept.iter().map(|i| other.doc().unwrap().doc.slides[1 + i].id).collect();
            assert_eq!(links(&other, &slides), expected, "{name}");

            s.execute("slide.go", &json!({"index": 0})).unwrap();
            s.clipboard = clip;
            let out = s.execute("edit.paste", &json!({})).unwrap();
            let same = if pasted == 0 { vec![ids[1], ids[2], ids[1], ids[2]] } else { vec![ids[1], ids[2]] };
            assert_eq!((links(&s, if pasted == 0 { &[0] } else { &[1] }), out.get("lostLinks")), (same, None), "{name}, same presentation");
            s.execute("edit.undo", &json!({})).unwrap();
        }

        let mut other = deck();
        let into = other.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 200, 80], "text": "To: "})).unwrap()["id"].clone();
        other.execute("text.edit", &json!({"id": into})).unwrap();
        let mut only_unpasted_links = copied_text.clone();
        let paragraph = &mut only_unpasted_links.text.as_mut().unwrap().paragraphs[0];
        paragraph.def_props.link = paragraph.runs[0].props.link.take();
        paragraph.end_props.link.clone_from(&paragraph.def_props.link);
        for (clip, lost) in [(copied_text, 1), (only_unpasted_links, 0)] {
            other.clipboard = clip;
            let out = other.execute("edit.paste", &json!({})).unwrap();
            assert_eq!((out.get("lostLinks").and_then(Value::as_u64).unwrap_or(0), links(&other, &[2])), (lost, vec![]), "text: {out}");
        }
    }

    /// In its own file, closed and opened again, a copy keeps the links to slides that are still the same.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_copy_keeps_its_links_in_the_same_file_opened_again() {
        let dir = std::env::temp_dir().join(format!("deckcraft_reopened_paste_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["deck.deckcraft", "deck.pptx"] {
            let [path, other] = ["", "other-"].map(|prefix| json!({"path": dir.join(format!("{prefix}{name}"))}));
            let mut s = Session::with_new();
            for title in ["Two", "Three"] {
                s.execute("slide.new", &json!({"title": title})).unwrap();
            }
            s.execute("slide.go", &json!({"index": 0})).unwrap();
            for slide in [1, 2] {
                let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 200, 80]})).unwrap()["id"].clone();
                s.execute("insert.hyperlink", &json!({"id": id, "slide": slide})).unwrap();
            }
            s.execute("file.saveAs", &other).unwrap();
            s.execute("file.saveAs", &path).unwrap();
            s.execute("file.close", &json!({})).unwrap();
            s.execute("file.open", &path).unwrap();
            let linked: Vec<ShapeId> = s.doc().unwrap().doc.slides[0].shapes.iter().filter(|sh| sh.click.is_some()).map(|sh| sh.id).collect();
            assert_eq!(linked.len(), 2, "{name}");
            let mut copies = vec![];
            s.execute("edit.select", &json!({"ids": linked})).unwrap();
            for params in [json!({}), json!({"scope": "slides"})] {
                s.execute("edit.copy", &params).unwrap();
                copies.push(s.clipboard.clone());
            }
            s.execute("file.close", &json!({})).unwrap();

            // (file pasted into, whether slide 2 was changed after the copy, links lost)
            for (into, changed, lost) in [(&path, false, 0), (&path, true, 1), (&other, false, 2)] {
                for clip in &copies {
                    s.execute("file.open", into).unwrap();
                    if changed {
                        s.execute("slide.go", &json!({"index": 1})).unwrap();
                        s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 200, 80]})).unwrap();
                    }
                    s.execute("slide.go", &json!({"index": 0})).unwrap();
                    s.clipboard = clip.clone();
                    let out = s.execute("edit.paste", &json!({})).unwrap();
                    assert_eq!(out.get("lostLinks").and_then(Value::as_u64).unwrap_or(0), lost, "{into}, changed {changed}: {out}");
                    s.execute("file.close", &json!({"discard": true})).unwrap();
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A .pptx numbers its slides and pictures in order: after a swap, only the picture tells two slides apart.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_copy_does_not_take_a_swapped_picture_slide_for_the_one_it_led_to() {
        const PICTURES: [&str; 2] = [
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mP4z8AAAAMBAQD3A0FDAAAAAElFTkSuQmCC",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR42mNgYPgPAAEDAQA2dBFAAAAAAElFTkSuQmCC",
        ];
        let dir = std::env::temp_dir().join(format!("deckcraft_swapped_paste_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = json!({"path": dir.join("deck.pptx")});
        let mut s = Session::with_new();
        for picture in PICTURES {
            s.execute("slide.new", &json!({"layout": "Blank"})).unwrap();
            s.execute("design.background", &json!({"picture": picture})).unwrap();
        }
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 200, 80]})).unwrap()["id"].clone();
        s.execute("insert.hyperlink", &json!({"id": id, "slide": 1})).unwrap();
        s.execute("file.saveAs", &path).unwrap();
        s.execute("file.close", &json!({})).unwrap();

        s.execute("file.open", &path).unwrap();
        let linked = s.doc().unwrap().doc.slides[0].shapes.iter().find(|sh| sh.click.is_some()).unwrap().id;
        let before = s.doc().unwrap().doc.slides[1].clone();
        s.execute("edit.select", &json!({"ids": [linked]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("slide.move", &json!({"from": 2, "to": 1})).unwrap();
        s.execute("file.saveAs", &path).unwrap();
        s.execute("file.close", &json!({})).unwrap();

        s.execute("file.open", &path).unwrap();
        assert!(s.doc().unwrap().doc.slides[1] == before, "the slides are equal but for the picture's bytes");
        let out = s.execute("edit.paste", &json!({})).unwrap();
        assert_eq!(out.get("lostLinks").and_then(Value::as_u64), Some(1), "{out}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #3342: the same for a link in the notes, and for the slide a zoom comes back from.
    #[test]
    fn notes_and_zooms_pasted_into_another_presentation_keep_only_slides_pasted_with_them() {
        use deckcraft_model::text::{Action, Hyperlink};
        let link = |slide, zoom_return| {
            let action = Action::Slide { slide };
            Some(Hyperlink { action, tooltip: String::new(), highlight_click: false, sound: None, stop_sound: false, zoom_return })
        };
        let ids = [SlideId(901), SlideId(902), SlideId(903)];
        let mut slides = ids.map(|id| Slide { id, ..Default::default() });
        slides[0].shapes = vec![Shape { id: ShapeId(9), click: link(ids[1], Some(ids[2])), ..Default::default() }];
        slides[0].notes = TextBody::from_text("Go");
        slides[0].notes.paragraphs[0].runs[0].props.link = link(ids[2], None);
        // (slides pasted, links lost, returns lost)
        for (count, lost, returns) in [(1, 2, 0), (2, 1, 1), (3, 0, 0)] {
            let mut s = Session::with_new();
            s.clipboard = crate::Clipboard { slides: slides[..count].to_vec(), from: Some(u64::MAX), ..Default::default() };
            let out = s.execute("edit.paste", &json!({})).unwrap();
            let doc = &s.doc().unwrap().doc;
            let copy = |k: usize| (k < count).then(|| doc.slides[1 + k].id);
            let pasted = &doc.slides[1];
            let expected = copy(1).and_then(|slide| link(slide, copy(2)));
            assert_eq!(pasted.shapes[0].click, expected, "zoom, {count} slides");
            assert_eq!(pasted.notes.paragraphs[0].runs[0].props.link, copy(2).and_then(|slide| link(slide, None)), "notes, {count} slides");
            let n = |key: &str| out.get(key).and_then(Value::as_u64).unwrap_or(0);
            assert_eq!((n("lostLinks"), n("lostReturns")), (lost, returns), "{count} slides: {out}");
        }
    }
}
