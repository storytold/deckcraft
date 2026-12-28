//! Edit menu: undo/redo, clipboard, duplicate, delete, select all.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_model::text::TextBody;
use deckcraft_model::{MediaId, MediaItem, Shape, ShapeId, Slide, SlideId};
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
            "edit.cut",
            "Cut",
            ["Home", "Clipboard"],
            Some("Cmd+X"),
            "{scope?: slides} → {text, html?, copied: false at a caret, warning?: cross-window slides unavailable}",
            has_doc,
            cut
        ),
        cmd!(noundo "edit.copy", "Copy", ["Home", "Clipboard"], Some("Cmd+C"), "{scope?: slides} → {text, html?, copied: false at a caret, warning?: cross-window slides unavailable}", has_doc, copy),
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
        let plain = slide_titles(&slides);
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
    Ok(copy_reply(s, t, html, !caret))
}

/// Refusing a transport payload does not discard the full in-window copy. Both automation and
/// the installed clipboard UI report that other windows can receive only the titles.
fn copy_reply(s: &Session, text: String, html: String, copied: bool) -> Value {
    let transferable = html.starts_with(SLIDES_MARK);
    let mut reply = json!({"text": text, "html": html, "copied": copied});
    if copied && !s.clipboard.slides.is_empty() && !transferable {
        reply["warning"] = json!(
            "Slides stay in this window. In other windows use Paste and Match Formatting for titles only; the slide payload could not be admitted."
        );
    }
    reply
}

/// HTML for what was just copied, when it is text (a selection, or the text on the copied shapes)
/// or slides.
fn copied_html(s: &mut Session) -> String {
    if !s.clipboard.slides.is_empty() {
        let (html, id) = slides_html(s);
        s.clipboard.slides_payload = Some(id);
        return html;
    }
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
        return Ok(json!({"text": t, "html": "", "copied": false}));
    }
    let html = copied_html(s);
    delete(s, p)?;
    Ok(copy_reply(s, t, html, true))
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

/// Copied slides reach another DeckCraft process (a deck opened from the file manager) in the
/// clipboard HTML: a comment holding them as a `.deckcraft` file in base64, before their titles.
const SLIDES_MARK: &str = "<!--deckcraft-slides:";
/// A refused package still identifies its title-only offer, so another window never mistakes
/// matching titles for its own older full-slide copy.
const SLIDES_TITLES_MARK: &str = "<!--deckcraft-slide-titles:";
/// Larger copies paste only in the window they were copied in.
const MAX_SLIDES_B64: usize = 16 << 20;
const SLIDES_REFUSED: &str = "Slide payload could not be admitted; nothing was pasted. Use Paste and Match Formatting to paste its titles only.";

/// A structured slide copy cannot be reduced to title text by an ordinary text-editor paste.
/// Both headless commands and focused GUI text hosts use this same protocol policy.
pub fn slide_clipboard_text_refusal(html: &str) -> Option<&'static str> {
    (html.contains(SLIDES_MARK) || html.contains(SLIDES_TITLES_MARK)).then_some(
        "Slides were not pasted into text. Use Paste and Match Formatting for titles only; leave text editing to paste full slides when available.",
    )
}

/// The plain text copied slides leave: their titles, a line each.
fn slide_titles(slides: &[Slide]) -> String {
    slides.iter().map(|x| x.title()).collect::<Vec<_>>().join("\n")
}

/// Selected slide content is permitted, including notes, comment authors/replies/anchors,
/// accessibility text, animations, diagrams and chart resources. Add-in tags and opaque slide
/// and shape extension metadata are not. Explicit fields prevent future slide metadata from
/// crossing the clipboard by default.
fn exported_slide(slide: &Slide) -> Slide {
    fn shape(s: &Shape) -> Shape {
        Shape {
            id: s.id,
            name: s.name.clone(),
            xfrm: s.xfrm,
            kind: match &s.kind {
                deckcraft_model::ShapeKind::Group { children, child } => {
                    deckcraft_model::ShapeKind::Group { children: children.iter().map(shape).collect(), child: *child }
                }
                other => other.clone(),
            },
            geom: s.geom.clone(),
            ph: s.ph.clone(),
            fill: s.fill.clone(),
            line: s.line.clone(),
            effects: s.effects.clone(),
            style: s.style.clone(),
            text: s.text.clone(),
            hidden: s.hidden,
            locked: s.locked,
            text_box: s.text_box,
            descr: s.descr.clone(),
            title: s.title.clone(),
            decorative: s.decorative,
            click: s.click.clone(),
            hover: s.hover.clone(),
            tags: vec![],
            raw_ext: None,
            diagram: s.diagram.clone(),
        }
    }
    let shapes = slide.shapes.iter().map(shape).collect();
    Slide {
        id: slide.id,
        layout: slide.layout,
        name: slide.name.clone(),
        shapes,
        background: slide.background.clone(),
        hidden: slide.hidden,
        show_master_shapes: slide.show_master_shapes,
        transition: slide.transition.clone(),
        animations: slide.animations.clone(),
        notes: slide.notes.clone(),
        has_notes_slide: slide.has_notes_slide,
        comments: slide.comments.clone(),
        color_map: slide.color_map.clone(),
        tags: vec![],
        raw_ext: None,
    }
}

/// The clipboard HTML for the copied slides and the identity of the payload it carries:
/// `<!--deckcraft-slides:{id}:{base64}-->` before the visible titles. A refused payload uses a
/// title-only marker instead; its identity keeps full local paste distinct from foreign titles.
fn slides_html(s: &Session) -> (String, u64) {
    let c = &s.clipboard;
    let visible = richclip::body_to_html(&TextBody::from_text(&c.plain));
    // Media saved as is can't shrink: past the limit, don't serialize it only to drop it.
    let stored =
        c.media.iter().filter(|m| deckcraft_format::is_compressed(&m.content_type)).fold(0usize, |total, m| total.saturating_add(m.data.len()));
    if stored.div_ceil(3).saturating_mul(4) > MAX_SLIDES_B64 {
        return titles_only_html(visible);
    }
    let Ok(st) = s.doc() else { return titles_only_html(visible) };
    // Paste consumes only slides and their direct media references. Keep neutral layout ids so
    // checked loading does not repair them to a different id, not the source masters' content.
    // Build an allowlist, never a clone: properties, kept package parts, tags, shows, raw XML,
    // notes/handout masters and unused layouts must not become public clipboard HTML.
    let masters = st
        .doc
        .masters
        .iter()
        .filter_map(|m| {
            let layouts: Vec<_> = m
                .layouts
                .iter()
                .filter(|l| c.slides.iter().any(|s| s.layout == l.id))
                .map(|l| deckcraft_model::Layout { id: l.id, ..Default::default() })
                .collect();
            (!layouts.is_empty()).then(|| Arc::new(deckcraft_model::Master { id: m.id, layouts, ..Default::default() }))
        })
        .collect();
    let mut deck = deckcraft_model::Presentation {
        slide_size: st.doc.slide_size,
        notes_size: st.doc.notes_size,
        slides: c.slides.iter().map(exported_slide).map(Arc::new).collect(),
        masters,
        media: c
            .media
            .iter()
            .map(|m| MediaItem { id: m.id, name: m.name.clone(), content_type: m.content_type.clone(), data: m.data.clone(), link: None })
            .collect(),
        notes_master: None,
        handout_master: None,
        sections: vec![],
        custom_shows: vec![],
        show: Default::default(),
        header_footer: Default::default(),
        props: Default::default(),
        default_text_style: Default::default(),
        first_slide_number: 1,
        next_id: 0,
        embedded_fonts: vec![],
        table_styles: vec![],
        tags: vec![],
        kept_parts: vec![],
        guides: vec![],
        raw_ext: None,
    };
    deck.fix_next_id();
    match deckcraft_format::save(&deck) {
        Ok(bytes) if bytes.len().div_ceil(3) * 4 <= MAX_SLIDES_B64 && admitted_slide_deck(&bytes).is_some() => {
            let id = {
                use std::hash::{Hash, Hasher};
                let mut h = std::hash::DefaultHasher::new();
                bytes.hash(&mut h);
                h.finish()
            };
            (format!("{SLIDES_MARK}{id:016x}:{}-->{visible}", super::base64_encode(&bytes)), id)
        }
        _ => titles_only_html(visible),
    }
}

/// This identity is not authentication: it only distinguishes separate copy operations. A fresh
/// random-state hasher keeps identical titles copied by different windows distinct.
fn titles_only_html(visible: String) -> (String, u64) {
    use std::hash::{BuildHasher, Hasher};
    let id = std::collections::hash_map::RandomState::new().build_hasher().finish();
    (format!("{SLIDES_TITLES_MARK}{id:016x}-->{visible}"), id)
}

fn titles_only_identity(html: &str) -> Option<u64> {
    let rest = html.get(html.find(SLIDES_TITLES_MARK)? + SLIDES_TITLES_MARK.len()..)?;
    u64::from_str_radix(rest.get(..rest.find("-->")?)?, 16).ok()
}

/// The payload identity and base64 in clipboard HTML from [`slides_html`].
fn slides_payload(html: &str) -> Option<(u64, &str)> {
    let start = html.find(SLIDES_MARK)? + SLIDES_MARK.len();
    let rest = html.get(start..)?;
    let (id, rest) = rest.split_once(':')?;
    let id = u64::from_str_radix(id, 16).ok()?;
    Some((id, rest.get(..rest.find("-->")?)?))
}

/// The slides and their media in a payload. Clipboard bytes are untrusted: the size is capped and
/// the file goes through the checked loader.
fn load_slides(b64: &str) -> Option<(Vec<Slide>, Vec<MediaItem>)> {
    if b64.len() > MAX_SLIDES_B64 {
        return None;
    }
    let deck = admitted_slide_deck(&super::base64_decode(b64)?)?;
    let referenced: std::collections::HashSet<_> = deck.slides.iter().flat_map(|slide| crate::media_refs::slide_media(slide)).collect();
    let media = deck
        .media
        .into_iter()
        .filter(|item| referenced.contains(&item.id))
        .map(|mut item| {
            item.link = None;
            item
        })
        .collect();
    Some((deck.slides.iter().map(|x| exported_slide(x)).collect(), media))
}

/// Sender and receiver apply the same admission check, including references missing from the
/// manifest itself (the format loader can only report damaged entries the manifest lists).
fn admitted_slide_deck(bytes: &[u8]) -> Option<deckcraft_model::Presentation> {
    let (deck, damaged) = deckcraft_format::load_clipboard_checked(bytes).ok()?;
    if !damaged.is_empty()
        || deck.slides.is_empty()
        || deck
            .slides
            .iter()
            .flat_map(|slide| crate::media_refs::slide_media(slide))
            .any(|id| deck.media(id).is_none_or(|media| media.data.is_empty()))
    {
        return None;
    }
    Some(deck)
}

fn paste(s: &mut Session, p: &Value) -> Result<Value> {
    // Windows hands clipboard text over with CRLF line ends; ours are LF.
    let text = str_param(p, "text").map(|t| if t == "\u{2060}" { String::new() } else { t.replace("\r\n", "\n") });
    let text = text.as_deref();
    let html = str_param(p, "html");
    if s.doc()?.selection.text.is_some()
        && let Some(refusal) = html.and_then(slide_clipboard_text_refusal)
    {
        return Err(bad("edit.paste", refusal));
    }
    if let Some(html) = html
        && html.contains(SLIDES_TITLES_MARK)
        && titles_only_identity(html).is_none_or(|id| s.clipboard.slides_payload != Some(id))
    {
        return Err(bad("edit.paste", SLIDES_REFUSED));
    }
    // Slides copied in another DeckCraft process arrive in the clipboard HTML; slides this session
    // copied carry its own payload identity and paste from its clipboard as before. A marker left
    // behind by an older copy is not taken: the clipboard text no longer says those slides' titles.
    if let Some(html) = html
        && html.contains(SLIDES_MARK)
    {
        let (id, b64) = slides_payload(html).ok_or_else(|| bad("edit.paste", SLIDES_REFUSED))?;
        if s.clipboard.slides_payload != Some(id) {
            let Some((slides, media)) = load_slides(b64) else {
                // Never fall through to a previous local copy with matching titles, or claim that
                // only the readable subset of an untrusted package was pasted.
                return Err(bad("edit.paste", SLIDES_REFUSED));
            };
            let plain = slide_titles(&slides);
            if text.is_none_or(|t| t == plain) {
                s.clipboard = crate::Clipboard { slides, media, plain, slides_payload: Some(id), ..Default::default() };
            }
        }
    }
    // External plain text (from the system clipboard) wins when given and differs from ours.
    // HTML from Pages or Keynote keeps bold, italic and underline when it says the same words.
    if let Some(t) = text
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_slide_payload_boundary_is_admitted_or_refused_whole() {
        use std::io::{Cursor, Read, Write};
        let session = Session::with_new();
        let original = deckcraft_format::save(&session.doc().unwrap().doc).unwrap();
        let padded = |size: usize| {
            let mut input = zip::ZipArchive::new(Cursor::new(&original)).unwrap();
            let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for i in 0..input.len() {
                let mut entry = input.by_index(i).unwrap();
                let mut bytes = vec![];
                entry.read_to_end(&mut bytes).unwrap();
                out.start_file(entry.name(), zip::write::SimpleFileOptions::default()).unwrap();
                out.write_all(&bytes).unwrap();
            }
            out.start_file("padding", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            out.write_all(&vec![0; size]).unwrap();
            out.finish().unwrap().into_inner()
        };
        let overhead = padded(0).len();
        let raw_limit = MAX_SLIDES_B64 / 4 * 3;
        // The decoder permits whitespace: use it to exercise limit-1 and limit+1 bytes
        // with otherwise valid packages, rather than only base64's four-byte increments.
        for (raw, spaces, accepted) in [(raw_limit - 3, 3, true), (raw_limit, 0, true), (raw_limit, 1, false)] {
            let mut encoded = super::super::base64_encode(&padded(raw - overhead));
            encoded.push_str(&" ".repeat(spaces));
            assert_eq!(encoded.len(), raw.div_ceil(3) * 4 + spaces);
            assert_eq!(load_slides(&encoded).is_some(), accepted, "encoded bytes {}", encoded.len());
            let mut destination = Session::with_new();
            let before = destination.doc().unwrap().doc.clone();
            let result = destination.execute("edit.paste", &json!({"text": "", "html": format!("{SLIDES_MARK}1:{encoded}-->")}));
            if accepted {
                assert_eq!(result.unwrap()["slides"], 1);
            } else {
                assert!(result.unwrap_err().to_string().contains("nothing was pasted"));
                assert_eq!(destination.doc().unwrap().doc, before);
            }
        }
    }

    #[test]
    fn sender_admission_refusals_preserve_the_complete_local_copy() {
        for (case, command) in ["manifest", "inflated", "items"].into_iter().flat_map(|case| ["edit.copy", "edit.cut"].map(|command| (case, command)))
        {
            let mut source = Session::with_new();
            {
                let state = source.doc_mut().unwrap();
                let doc = Arc::make_mut(&mut state.doc);
                if case == "manifest" {
                    Arc::make_mut(&mut doc.slides[0]).notes = TextBody::from_text(&"x".repeat(8 << 20));
                } else if case == "inflated" {
                    let media = doc.add_media("large.bin", "application/octet-stream", vec![0; (32 << 20) + 1]).unwrap();
                    Arc::make_mut(&mut doc.slides[0]).background = Some(deckcraft_model::Background::Fill {
                        fill: deckcraft_model::style::Fill::Picture(deckcraft_model::style::PictureFill { media, ..Default::default() }),
                    });
                } else {
                    let mut chart = deckcraft_model::chart::Chart::default();
                    chart.kept.parts = (0..4097)
                        .map(|i| deckcraft_model::chart::ChartPart {
                            name: format!("part/{i}"),
                            content_type: "application/octet-stream".into(),
                            bytes: vec![1],
                            native_entry: None,
                        })
                        .collect();
                    Arc::make_mut(&mut doc.slides[0])
                        .shapes
                        .push(Shape { kind: deckcraft_model::ShapeKind::Chart(Box::new(chart)), ..Default::default() });
                }
            }
            let before = source.doc().unwrap().doc.slides[0].clone();
            let copied = source.execute(command, &json!({"scope": "slides"})).unwrap();
            assert!(copied["warning"].as_str().unwrap().contains("titles only"), "{case}, {command}");
            assert!(slides_payload(copied["html"].as_str().unwrap()).is_none(), "{case}, {command}");
            source.execute("edit.paste", &copied).unwrap();
            let state = source.doc().unwrap();
            let pasted = state.doc.slides.last().unwrap();
            assert_eq!(pasted.notes, before.notes, "{case}, {command}");
            assert_eq!(pasted.shapes.len(), before.shapes.len(), "{case}, {command}");
            for (made, original) in pasted.shapes.iter().zip(&before.shapes) {
                assert_eq!(made.kind, original.kind, "{case}, {command}");
            }
            assert_eq!(&source.clipboard.slides[0], before.as_ref());
        }
    }

    #[test]
    fn foreign_titles_only_offers_do_not_reuse_matching_local_slides() {
        let mut source = Session::with_new();
        source.execute("slide.new", &json!({"title": "Matching title"})).unwrap();
        {
            let state = source.doc_mut().unwrap();
            let doc = Arc::make_mut(&mut state.doc);
            let slide = Arc::make_mut(doc.slides.last_mut().unwrap());
            slide.notes = TextBody::from_text(&"n".repeat(8 << 20));
            state.selection.slides = vec![slide.id];
        }
        let copied = source.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        let mut destination = Session::with_new();
        destination.execute("slide.new", &json!({"title": "Matching title"})).unwrap();
        destination.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        let before = destination.doc().unwrap().doc.clone();
        for html in [copied["html"].clone(), json!("<!--deckcraft-slide-titles:not-an-id-->"), json!("<!--deckcraft-slides:not-an-id:AAAA-->")] {
            let error = destination.execute("edit.paste", &json!({"text": copied["text"], "html": html})).unwrap_err();
            assert!(error.to_string().contains("nothing was pasted"));
            assert!(error.to_string().contains("Paste and Match Formatting"));
            assert_eq!(destination.doc().unwrap().doc, before, "neither stale local slides nor a title-only substitute is pasted");
        }
    }

    #[test]
    fn structured_slide_commands_refuse_text_editing_without_partial_titles() {
        for limited in [false, true] {
            let mut source = Session::with_new();
            source.execute("slide.new", &json!({"title": "Shared slide"})).unwrap();
            if limited {
                let state = source.doc_mut().unwrap();
                let doc = Arc::make_mut(&mut state.doc);
                Arc::make_mut(doc.slides.last_mut().unwrap()).notes = TextBody::from_text(&"n".repeat(8 << 20));
            }
            let copied = source.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
            let mut destination = Session::with_new();
            let title = destination.doc().unwrap().doc.slides[0].shapes[0].id;
            destination.execute("text.edit", &json!({"id": title.0})).unwrap();
            destination.type_text("Keep this selection").unwrap();
            destination.execute("text.selectAll", &json!({})).unwrap();
            let before = destination.doc().unwrap().doc.clone();
            let error = destination.execute("edit.paste", &copied).unwrap_err();
            assert!(error.to_string().contains("not pasted into text"));
            assert_eq!(destination.doc().unwrap().doc, before);
            destination.execute("edit.pasteText", &json!({"text": copied["text"]})).unwrap();
            assert_eq!(destination.doc().unwrap().shape(title).unwrap().text.as_ref().unwrap().text(), "Shared slide");
        }
    }

    #[test]
    fn unavailable_referenced_resources_are_refused_before_publication() {
        for linked in [false, true] {
            let mut source = Session::with_new();
            {
                let state = source.doc_mut().unwrap();
                let doc = Arc::make_mut(&mut state.doc);
                let media = if linked {
                    let id = doc.add_media("linked.png", "image/png", vec![]).unwrap();
                    doc.media.iter_mut().find(|media| media.id == id).unwrap().link = Some("https://example.invalid/owned-picture.png".into());
                    id
                } else {
                    MediaId(999)
                };
                Arc::make_mut(&mut doc.slides[0]).background = Some(deckcraft_model::Background::Fill {
                    fill: deckcraft_model::style::Fill::Picture(deckcraft_model::style::PictureFill { media, ..Default::default() }),
                });
            }
            let copied = source.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
            assert!(copied["warning"].as_str().unwrap().contains("could not be admitted"));
            let bytes = deckcraft_format::save(&source.doc().unwrap().doc).unwrap();
            let encoded = super::super::base64_encode(&bytes);
            assert!(load_slides(&encoded).is_none());
        }
    }

    #[test]
    fn refused_foreign_payload_never_pastes_a_stale_local_copy() {
        let mut session = Session::with_new();
        let copied = session.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        let before = session.doc().unwrap().doc.clone();
        let error = session.execute("edit.paste", &json!({"text": copied["text"], "html": "<!--deckcraft-slides:1:AAAA-->"})).unwrap_err();
        assert!(error.to_string().contains("nothing was pasted"));
        assert_eq!(session.doc().unwrap().doc, before);
    }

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

        let copied = s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        let mut foreign = Session::with_new();
        foreign.execute("edit.paste", &copied).unwrap();
        check(&foreign, 1);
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
