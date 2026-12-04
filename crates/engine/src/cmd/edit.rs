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
use crate::{HistoryEntry, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "edit.undo", "Undo", ["Edit"], Some("Cmd+Z"), "{}", can_undo, undo),
        cmd!(noundo "edit.redo", "Redo", ["Edit"], Some("Cmd+Y"), "{}", can_redo, redo),
        cmd!(
            "edit.batch",
            "Batch Edit",
            [],
            None,
            "{commands: [{command, params?}]} → {results: [{command, result}]} — runs the commands in order as one step; one undo undoes them all. A shape.rotate gesture open before the batch that a command ends keeps its own undo step, before the batch's. The batch fails when a command fails, or when a shape.rotate gesture a command started is still open after the last one (end it in the batch with gesture: end). A failed batch names the step in its error and leaves the presentation, the selection, the default shape look, the Format and Animation Painters, whether a gesture is open, the AutoCorrect options, which GIFs are paused and Edit Points as they were, and no dialog, pane or playback a step asked for reaches the app. Some state is not rolled back, such as the clipboard and the user dictionary. At most 1000 commands; file.*, window.*, edit.undo, edit.redo, edit.batch, show.fromStart, show.fromCurrent, text.compose and text.commit are refused before any command runs",
            has_doc,
            batch
        ),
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
            let media = bring_media("edit.paste", doc, &clip.media)?;
            let mut new_ids = vec![];
            for (k, sl) in clip.slides.iter().enumerate() {
                let mut sl = sl.clone();
                sl.id = SlideId(doc.alloc_id().ok_or_else(|| bad("edit.paste", NO_ID_SPACE))?);
                let map = reid("edit.paste", doc, &mut sl.shapes)?;
                remap_animations(&mut sl.animations, &map);
                crate::media_refs::visit_mut::slide(&mut sl, &mut remap_media(&media));
                if doc.layout(sl.layout).is_none() {
                    sl.layout = doc.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();
                }
                new_ids.push(sl.id);
                let i = (at + k).min(doc.slides.len());
                doc.slides.insert(i, Arc::new(sl));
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

/// Most commands one `edit.batch` runs.
const MAX_BATCH: usize = 1000;

/// Commands `edit.batch` refuses: they reach outside the presentation (files, windows, the slide
/// show), rewrite its undo history, or hold an input method's composition open across commands.
fn batch_refuses(id: &str) -> bool {
    id.starts_with("file.")
        || id.starts_with("window.")
        || matches!(id, "edit.batch" | "edit.undo" | "edit.redo" | "show.fromStart" | "show.fromCurrent" | "text.compose" | "text.commit")
}

/// Run several commands as one step. The steps run nested, so none of them adds an undo step or
/// a journal record of its own. The batch fails at the first step that fails, or after the last
/// step when a gesture a step started is still open (see `run_steps`). Then the outer command puts
/// the presentation back, and this puts back the selection, the list of missing fonts, the record
/// of the last Duplicate, the comparison in progress (Review ▸ Compare), the default shape look,
/// the Format and Animation Painters, whether a gesture is open, the AutoCorrect options, which
/// animated GIFs are paused, Edit Points and the requests to the app. Some state is not rolled
/// back, such as the clipboard and the user dictionary. Undo entries a step pushes itself (Delete
/// Text) are dropped with the history saved before the first step, so the batch stays one undo
/// step either way. A gesture open before the batch that a step ends keeps its own undo step,
/// before the batch's, as if the gesture had ended just before the batch.
fn batch(s: &mut Session, p: &Value) -> Result<Value> {
    let list = p.get("commands").and_then(Value::as_array).ok_or_else(|| bad("edit.batch", "missing `commands`: [{command, params?}]"))?;
    if list.len() > MAX_BATCH {
        return Err(bad("edit.batch", format!("{} commands; one batch runs at most {MAX_BATCH}", list.len())));
    }
    // Every step is checked before any runs, so a batch that cannot run changes nothing.
    let mut steps = Vec::with_capacity(list.len());
    for (i, c) in list.iter().enumerate() {
        let id = c.get("command").and_then(Value::as_str).ok_or_else(|| bad("edit.batch", format!("step {i}: missing `command`")))?;
        if super::find_command(id).is_none() {
            return Err(bad("edit.batch", format!("step {i}: unknown command `{id}`")));
        }
        if batch_refuses(id) {
            return Err(bad(
                "edit.batch",
                format!(
                    "step {i}: `{id}` cannot run in a batch (files, windows, the slide show, undo and redo, and input-method composition stay outside)"
                ),
            ));
        }
        let params = match c.get("params") {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        };
        steps.push((id, params));
    }
    let (history, selection, missing_fonts, last_duplicate, compare, interaction, auto_list) = {
        let st = s.doc()?;
        (
            st.history.clone(),
            st.selection.clone(),
            st.missing_fonts.clone(),
            st.last_duplicate.clone(),
            st.compare.clone(),
            st.interaction.clone(),
            st.auto_list.clone(),
        )
    };
    let (default_look, painter, anim_painter) = (s.default_look.clone(), s.painter.clone(), s.anim_painter.clone());
    let (prefs, gif_paused, ui_requests) = (s.prefs.clone(), s.gif_paused.clone(), s.ui_requests.clone());
    let (edit_points, edit_vertex, edit_segment) = (s.tool.edit_points, s.tool.edit_vertex, s.tool.edit_segment);
    // Whether the gesture open now, if one is, has changed the presentation: ending it now would
    // add its undo step.
    let gesture_changed = {
        let st = s.doc()?;
        st.interaction.as_ref().is_some_and(|g| !Arc::ptr_eq(&g.doc, &st.doc))
    };
    match run_steps(s, &steps) {
        Ok(results) => {
            // The outer command adds the batch's one undo step after this returns. Putting the
            // history back also drops the undo step a step pushed when it ended the gesture open
            // before the batch. That gesture gets its own undo step back, ahead of the batch's,
            // when it had changed the presentation before the batch: the batch then undoes as if
            // the gesture had ended just before it.
            if let Ok(st) = s.doc_mut() {
                st.history = history;
                if let Some(g) = interaction
                    && gesture_changed
                    && !st.interaction.as_ref().is_some_and(|now| Arc::ptr_eq(&now.doc, &g.doc))
                {
                    crate::push_undo(st, HistoryEntry { label: g.label, doc: g.doc, selection: g.selection, vertex_kind: g.vertex_kind });
                }
            }
            Ok(json!({"results": results}))
        }
        Err(e) => {
            // The outer command puts the presentation back only when it changed; steps that
            // only selected still moved the selection, font.replace listed the missing fonts
            // of a presentation that is now put back, edit.duplicate recorded copies that are
            // gone (the next Duplicate would lose the offset it repeats), and review.compare
            // and review.endCompare opened or closed a comparison, which is not an undo step.
            // shape.setDefault, the two painters (format.painter, animation.painter; edit.deselect
            // clears both) and a shape.rotate gesture are not undo steps either. A gesture left
            // open would hold back the undo steps of the edits after the batch, and the step that
            // ends it would go back to the presentation as it was partway through the batch.
            // text.autocorrect changes preferences the app saves when it quits, media.gifPlay
            // pauses or plays a GIF, and shape.editPoints turns Edit Points on or off and drops
            // the point or segment picked in it (the outer command puts back the point type it
            // remembers). Requests to open a dialog or a pane or to play media reach the app
            // after the command, failed or not, and a step's error reaches it in the batch's
            // error, so the queue goes back to what it was. A Backspace step that undid a list
            // AutoFormat had just started used up the record of it, and the next Backspace
            // undoes that list again in the presentation put back.
            if let Ok(st) = s.doc_mut() {
                st.history = history;
                st.selection = selection;
                st.missing_fonts = missing_fonts;
                st.last_duplicate = last_duplicate;
                st.compare = compare;
                st.interaction = interaction;
                st.auto_list = auto_list;
            }
            s.default_look = default_look;
            s.painter = painter;
            s.anim_painter = anim_painter;
            s.prefs = prefs;
            s.gif_paused = gif_paused;
            s.ui_requests = ui_requests;
            s.tool.edit_points = edit_points;
            s.tool.edit_vertex = edit_vertex;
            s.tool.edit_segment = edit_segment;
            Err(e)
        }
    }
}

/// Run the steps of a batch in order, stopping at the first that fails. A gesture a step started
/// that is still open after the last step fails the batch too: its undo step would begin partway
/// through the batch, so undoing it would leave the batch's earlier edits behind, to go with the
/// undo step before the batch. A gesture that was open before the batch and is still open after
/// it takes the batch's edits into its undo step, as it does any command's.
fn run_steps(s: &mut Session, steps: &[(&str, Value)]) -> Result<Vec<Value>> {
    // One gesture is told from the next by the presentation it began with (`Session::begin`
    // keeps it), compared after every step. One step cannot end a gesture and start another:
    // `shape.rotate` with `gesture: "end"` starts none, and `begin` does nothing while one is
    // open. `open` keeps the presentation alive, so a later one cannot take over its address.
    let mut open = gesture_start(s);
    let mut began = None;
    let mut results = Vec::with_capacity(steps.len());
    for (i, (id, params)) in steps.iter().enumerate() {
        let r =
            s.execute(id, params).map_err(|e| bad("edit.batch", format!("step {i} (`{id}`) failed, so the presentation was left as it was: {e}")))?;
        results.push(json!({"command": id, "result": r}));
        let now = gesture_start(s);
        let same = match (&open, &now) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if !same {
            began = now.as_ref().map(|_| (i, *id));
            open = now;
        }
    }
    if let Some((i, id)) = began {
        return Err(bad(
            "edit.batch",
            format!(
                "step {i} (`{id}`) started a gesture that is still open after the last step, so the presentation was left as it was: end it in the same batch with `shape.rotate` and `gesture: \"end\"`, or run the gesture outside a batch"
            ),
        ));
    }
    Ok(results)
}

/// The presentation the open gesture began with, if one is open.
fn gesture_start(s: &Session) -> Option<Arc<deckcraft_model::Presentation>> {
    s.active().and_then(|st| st.interaction.as_ref()).map(|g| g.doc.clone())
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod batch_tests;
