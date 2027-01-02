use super::catalog::{START_SCREEN, edit_command_of, is_ui_command};
use super::files::SaveOutcome;
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{SlideApp, Value, ViewMode, backstage, doc_window, json, qat};
use crate::i18n;
use craft::ui::patterns::panels::CommandPalette;
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
use deckcraft_model::{ShapeId, SlideId};

/// Grid spacing in points accepted by the command and its form.
pub(crate) const GRID_SPACING_RANGE: std::ops::RangeInclusive<f64> = 1.0..=288.0;

fn grid_options_touched(p: &Value) -> bool {
    ["spacing", "snap", "smartGuides", "gridlines", "guides"].iter().any(|k| p.get(*k).is_some())
}

fn grid_flag(p: &Value, key: &str) -> Result<Option<bool>, String> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

/// Commands that can insert, remove or reorder slides, or replace the whole deck. A recording take
/// is keyed by slide position, so changing the deck order while it is unsaved would move captured
/// material to another slide or make the take unfinalizable. Undo and Redo are refused too: an undo
/// of an insertion ahead of the recorded slide moves that slide and its captured material.
fn changes_deck_order(id: &str) -> bool {
    matches!(
        id,
        "edit.undo"
            | "edit.redo"
            | "slide.new"
            | "slide.duplicate"
            | "slide.delete"
            | "slide.move"
            | "slide.fromOutline"
            | "slide.reuse"
            | "section.add"
            | "section.remove"
            | "section.removeAll"
            | "section.move"
            | "file.revert"
    )
}

/// Whether `edit.copy`/`edit.cut`/`edit.delete` with `params` is aimed at the slide list rather
/// than shapes or text. Mirrors `slides_scope` in the engine.
fn slides_scope(session: &deckcraft_engine::Session, params: &Value) -> bool {
    params.get("scope").and_then(Value::as_str) == Some("slides")
        || session.active().is_some_and(|d| d.selection.shapes.is_empty() && d.selection.text.is_none() && !d.selection.slides.is_empty())
}

/// Whether `edit.delete`/`edit.cut` with `params` takes the engine's slide-deletion branch rather
/// than editing shapes or text.
fn deletes_slides(session: &deckcraft_engine::Session, params: &Value) -> bool {
    slides_scope(session, params) && params.get("ids").and_then(Value::as_array).is_none()
}

/// Shapes on `slide`, with the hidden/locked flags `edit.selectAll` filters on.
fn shapes_on_slide(session: &deckcraft_engine::Session, slide: usize) -> Vec<(ShapeId, bool, bool)> {
    let Some(d) = session.active().and_then(|d| d.doc.slides.get(slide)) else { return Vec::new() };
    let mut out = Vec::new();
    deckcraft_model::walk(&d.shapes, &mut |shape, _| out.push((shape.id, shape.hidden, shape.locked)));
    out
}

/// The batch's current edited text body, when it can be resolved.
fn text_body_for_state<'a>(session: &'a deckcraft_engine::Session, state: &BatchResolution) -> Option<&'a deckcraft_model::text::TextBody> {
    if !state.text_editing {
        return None;
    }
    let d = session.active()?;
    let slide = d.doc.slides.get(state.slide)?;
    if state.text_notes {
        return Some(&slide.notes);
    }
    let id = state.text_shape?;
    let mut shape = None;
    deckcraft_model::walk(&slide.shapes, &mut |candidate, _| {
        if candidate.id == id {
            shape = Some(candidate);
        }
    });
    let shape = shape?;
    if let (Some((row, col)), deckcraft_model::ShapeKind::Table(table)) = (state.text_cell, &shape.kind) {
        return table.cell(row, col).map(|cell| &cell.text);
    }
    shape.text.as_ref()
}

/// Start offset of the paragraph holding `caret`.
fn paragraph_start(body: &deckcraft_model::text::TextBody, caret: usize) -> usize {
    let mut offset = 0;
    for paragraph in &body.paragraphs {
        let end = offset + paragraph.char_len();
        if caret <= end {
            return offset;
        }
        offset = end + 1;
    }
    offset
}

/// Previous word boundary for a `wordLeft` move.
fn word_left(body: &deckcraft_model::text::TextBody, caret: usize) -> usize {
    let chars: Vec<char> = body.text().chars().collect();
    let mut at = caret.min(chars.len());
    while at > 0 && chars[at - 1].is_whitespace() {
        at -= 1;
    }
    while at > 0 && !chars[at - 1].is_whitespace() {
        at -= 1;
    }
    at
}

/// Next word boundary for a `wordRight` move.
fn word_right(body: &deckcraft_model::text::TextBody, caret: usize) -> usize {
    let chars: Vec<char> = body.text().chars().collect();
    let mut at = caret.min(chars.len());
    while at < chars.len() && chars[at].is_whitespace() {
        at += 1;
    }
    while at < chars.len() && !chars[at].is_whitespace() {
        at += 1;
    }
    at
}

/// Start offset of the next paragraph after `caret` (engine `paraDown`), or the current end.
fn paragraph_down(body: &deckcraft_model::text::TextBody, caret: usize) -> usize {
    let mut offset = 0;
    for (index, paragraph) in body.paragraphs.iter().enumerate() {
        let end = offset + paragraph.char_len();
        if caret <= end {
            return if index + 1 < body.paragraphs.len() { end + 1 } else { end };
        }
        offset = end + 1;
    }
    offset
}

/// End offset of the paragraph holding `caret`.
fn paragraph_end(body: &deckcraft_model::text::TextBody, caret: usize) -> usize {
    let mut offset = 0;
    for paragraph in &body.paragraphs {
        let end = offset + paragraph.char_len();
        if caret <= end {
            return end;
        }
        offset = end + 1;
    }
    offset
}

/// Character length of the batch's current edited text body, when it can be resolved.
fn selected_text_len(session: &deckcraft_engine::Session, state: &BatchResolution) -> Option<usize> {
    text_body_for_state(session, state).map(|body| body.text().chars().count())
}

/// Whether `id` names a shape on `slide`.
fn shape_on_slide(session: &deckcraft_engine::Session, slide: usize, id: ShapeId) -> bool {
    shapes_on_slide(session, slide).iter().any(|(shape, _, _)| *shape == id)
}

/// Top-level selectable shapes, as `edit.selectAll` sees them (groups are selected as one shape).
fn selectable_on_slide(session: &deckcraft_engine::Session, slide: usize) -> Vec<ShapeId> {
    session
        .active()
        .and_then(|d| d.doc.slides.get(slide))
        .map(|slide| slide.shapes.iter().filter(|shape| !shape.hidden && !shape.locked).map(|shape| shape.id).collect())
        .unwrap_or_default()
}

/// The plain text a slide copy leaves on the clipboard: the selected slides' titles, or the
/// current slide's when the slide selection is empty.
fn slide_titles(session: &deckcraft_engine::Session, state: &BatchResolution) -> String {
    let Some(d) = session.active() else { return String::new() };
    let ids =
        if state.slides.is_empty() { d.doc.slides.get(state.slide).map(|slide| vec![slide.id]).unwrap_or_default() } else { state.slides.clone() };
    ids.iter().filter_map(|id| d.doc.slides.iter().find(|slide| slide.id == *id)).map(|slide| slide.title()).collect::<Vec<_>>().join("\n")
}

/// Batch state that later children resolve against instead of the selection/clipboard at preflight.
#[derive(Default)]
struct BatchResolution {
    slide: usize,
    shapes: Vec<ShapeId>,
    text_editing: bool,
    text_notes: bool,
    text_range: bool,
    text_anchor: usize,
    text_caret: usize,
    text_len: usize,
    text_shape: Option<ShapeId>,
    text_cell: Option<(usize, usize)>,
    range_anchor: Option<(SlideId, SlideId)>,
    slides: Vec<SlideId>,
    cells: Option<(ShapeId, (usize, usize), (usize, usize))>,
    /// An implicit Cut already copied its content before removing it: the clipboard arm must not
    /// recompute it from the post-removal selection.
    clipboard_ready: bool,
    clipboard_slides: bool,
    clipboard_text: bool,
    clipboard_shapes: bool,
    clipboard_plain: String,
    comparing: bool,
    unsettled: bool,
    /// A layout-dependent vertical move left the selection uncertain across text exit.
    text_vertical: bool,
    /// Explicit-ID Cut began with a shape selected (the engine copies that shape first).
    cut_had_shape: bool,
}

/// Flatten a `(paragraph, char)` text position to a character offset.
fn flat_text_offset(body: &deckcraft_model::text::TextBody, pos: (usize, usize)) -> usize {
    let mut offset = 0;
    for (index, paragraph) in body.paragraphs.iter().enumerate() {
        if index == pos.0 {
            return offset + pos.1.min(paragraph.char_len());
        }
        offset += paragraph.char_len() + 1;
    }
    offset
}

impl BatchResolution {
    fn from_session(session: &deckcraft_engine::Session) -> Self {
        let Some(d) = session.active() else { return BatchResolution::default() };
        let metrics = d.selection.text.as_ref().and_then(|text| {
            deckcraft_engine::cmd::text::body_of(d, text)
                .map(|body| (flat_text_offset(body, text.anchor), flat_text_offset(body, text.caret), body.text().chars().count()))
        });
        let (text_anchor, text_caret, text_len) = metrics.unwrap_or_default();
        BatchResolution {
            slide: d.selection.slide,
            shapes: d.selection.shapes.clone(),
            text_editing: d.selection.text.is_some(),
            text_notes: d.selection.text.as_ref().is_some_and(|t| t.notes),
            text_range: d.selection.text.as_ref().is_some_and(|t| t.is_range()),
            text_anchor,
            text_caret,
            text_len,
            text_shape: d.selection.text.as_ref().filter(|t| !t.notes).map(|t| t.shape),
            text_cell: d.selection.text.as_ref().and_then(|t| t.cell),
            range_anchor: d.selection.range_anchor,
            slides: d.selection.slides.clone(),
            cells: d.selection.cells,
            clipboard_ready: false,
            clipboard_slides: !session.clipboard.slides.is_empty(),
            clipboard_text: session.clipboard.text.is_some(),
            clipboard_shapes: !session.clipboard.shapes.is_empty(),
            clipboard_plain: session.clipboard.plain.clone(),
            comparing: d.compare.is_some(),
            unsettled: false,
            text_vertical: false,
            cut_had_shape: false,
        }
    }

    fn slide_scope(&self) -> bool {
        self.shapes.is_empty() && !self.text_editing && !self.slides.is_empty()
    }
}

/// Whether `edit.paste`/`edit.pasteSpecial` with `params` inserts the internal slide clipboard as
/// the batch's state resolves it.
fn pastes_slides(session: &deckcraft_engine::Session, id: &str, params: &Value, state: &BatchResolution) -> bool {
    if !state.clipboard_slides {
        return false;
    }
    match id {
        "edit.paste" => {
            let external_text = params.get("text").and_then(Value::as_str).is_some_and(|t| t != state.clipboard_plain);
            if external_text {
                return false;
            }
            let pastes_text = state.text_editing && (state.text_notes || state.clipboard_text || !state.clipboard_shapes);
            let _ = session;
            if state.text_vertical {
                // Layout-dependent movement can leave slides on the clipboard even when the
                // simulated collapse says text.
                return !external_text;
            }
            !pastes_text
        }
        "edit.pasteSpecial" => matches!(
            params.get("as").and_then(Value::as_str).unwrap_or("destinationTheme"),
            "destinationTheme" | "useDestinationTheme" | "keepSource" | "keepSourceFormatting"
        ),
        _ => false,
    }
}

/// Whether running `id` with `params` can change the deck's slides: an order change, slide
/// deletion through `edit.delete`/`edit.cut`, structural review acceptance, or a slide-clipboard
/// paste.
fn command_changes_deck_order(app: &SlideApp, id: &str, params: &Value) -> bool {
    changes_deck_order(id)
        || match id {
            "edit.delete" | "edit.cut" => deletes_slides(&app.session, params),
            "edit.paste" | "edit.pasteSpecial" => {
                let state = BatchResolution::from_session(&app.session);
                pastes_slides(&app.session, id, params, &state)
            }
            "review.accept" => app.session.active().is_some_and(|d| d.compare.is_some()),
            "edit.batch" => batch_changes_deck_order(app, params),
            _ => false,
        }
}

/// A batch can carry slide-order changes as children; those run in the engine and would otherwise
/// bypass the app's direct-command check. Each child is checked against the state earlier children
/// leave behind (selection, clipboard, comparison), and nested batches are inspected too.
fn batch_changes_deck_order(app: &SlideApp, p: &Value) -> bool {
    let mut state = BatchResolution::from_session(&app.session);
    batch_changes_deck_order_in(app, p, &mut state)
}

fn batch_changes_deck_order_in(app: &SlideApp, p: &Value, state: &mut BatchResolution) -> bool {
    let empty = Value::Null;
    let Some(commands) = p.get("commands").and_then(Value::as_array) else { return false };
    for c in commands {
        let Some(id) = c.get("id").and_then(Value::as_str) else { continue };
        let params = c.get("params").filter(|v| !v.is_null()).unwrap_or(&empty);
        if batch_child_changes_deck_order(app, id, params, state) {
            return true;
        }
        match id {
            "edit.selectAll" => {
                if params.get("scope").and_then(Value::as_str) == Some("slides") {
                    state.shapes.clear();
                    state.text_editing = false;
                    state.text_notes = false;
                    state.text_shape = None;
                    state.slides = app.session.active().map(|d| d.doc.slides.iter().map(|slide| slide.id).collect()).unwrap_or_default();
                } else if !state.text_editing {
                    state.shapes = selectable_on_slide(&app.session, state.slide);
                    state.text_editing = false;
                    state.text_notes = false;
                    state.text_shape = None;
                }
            }
            "edit.select" => apply_edit_select(app, state, params),
            "edit.deselect" => {
                if state.text_editing {
                    if !state.text_notes {
                        state.shapes = state.text_shape.into_iter().collect();
                    }
                } else {
                    state.shapes.clear();
                }
                state.text_editing = false;
                state.text_notes = false;
                state.text_shape = None;
            }
            "text.exit" => {
                state.text_editing = false;
                state.text_notes = false;
                state.text_shape = None;
            }
            "text.edit" => {
                let notes = params.get("notes").and_then(Value::as_bool) == Some(true);
                let id = params.get("id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()).map(ShapeId);
                if notes {
                    state.text_editing = true;
                    state.text_notes = true;
                    state.text_range = false;
                    state.text_shape = None;
                    state.shapes.clear();
                } else if let Some(id) = id.filter(|id| shape_on_slide(&app.session, state.slide, *id)) {
                    state.text_editing = true;
                    state.text_notes = false;
                    state.text_range = false;
                    state.text_shape = Some(id);
                    state.text_cell = params.get("cell").and_then(Value::as_array).and_then(|cell| {
                        let row = cell.first()?.as_u64().and_then(|row| usize::try_from(row).ok())?;
                        let col = cell.get(1)?.as_u64().and_then(|col| usize::try_from(col).ok())?;
                        Some((row, col))
                    });
                    state.shapes = vec![id];
                }
                // An id that names no shape makes the child fail: leave the state as it was.
                if state.text_editing {
                    state.text_len = selected_text_len(&app.session, state).unwrap_or(0);
                    // `text.edit` places the caret at the body end.
                    state.text_anchor = state.text_len;
                    state.text_caret = state.text_len;
                    state.text_range = false;
                }
            }
            "slide.go" | "slide.next" | "slide.prev" | "slide.first" | "slide.last" => {
                let Some(d) = app.session.active() else { return false };
                let next = match id {
                    "slide.go" => params.get("index").and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok()).or_else(|| {
                        params.get("id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()).and_then(|id| d.doc.slide_index(SlideId(id)))
                    }),
                    "slide.next" => Some(state.slide.saturating_add(1)),
                    "slide.prev" => Some(state.slide.saturating_sub(1)),
                    "slide.first" => Some(0),
                    "slide.last" => Some(d.doc.slides.len().saturating_sub(1)),
                    _ => None,
                };
                // `slide.go` refuses an out-of-range index; only next/prev/first/last clamp.
                let next = if id == "slide.go" {
                    next.filter(|next| *next < d.doc.slides.len())
                } else {
                    next.map(|next| next.min(d.doc.slides.len().saturating_sub(1)))
                };
                if let Some(next) = next
                    && let Some(slide) = d.doc.slides.get(next)
                {
                    state.slide = next;
                    state.slides = vec![slide.id];
                    state.shapes.clear();
                    state.text_editing = false;
                    state.text_notes = false;
                    state.text_shape = None;
                    state.range_anchor = None;
                }
            }
            "slide.selectSlides" | "slide.selectRange" => {
                let Some(d) = app.session.active() else { return false };
                let add = params.get("add").and_then(Value::as_bool).unwrap_or(false);
                let mut requested: Vec<SlideId> = Vec::new();
                let mut last = None;
                if id == "slide.selectSlides" {
                    requested.extend(
                        params
                            .get("ids")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_u64)
                            .filter_map(|id| u32::try_from(id).ok())
                            .map(SlideId),
                    );
                    requested.extend(
                        params
                            .get("indices")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_u64)
                            .filter_map(|index| usize::try_from(index).ok())
                            .filter_map(|index| d.doc.slides.get(index))
                            .map(|slide| slide.id),
                    );
                    last = requested.last().and_then(|id| d.doc.slide_index(*id));
                } else if let Some(to) = params.get("to").and_then(Value::as_u64).and_then(|to| usize::try_from(to).ok()) {
                    let from = params
                        .get("from")
                        .and_then(Value::as_u64)
                        .and_then(|from| usize::try_from(from).ok())
                        .or_else(|| {
                            state
                                .range_anchor
                                .filter(|(_, end)| Some(*end) == d.doc.slides.get(state.slide).map(|slide| slide.id))
                                .and_then(|(anchor, _)| d.doc.slide_index(anchor))
                        })
                        .unwrap_or(state.slide);
                    if to < d.doc.slides.len() && from < d.doc.slides.len() {
                        let (a, b) = (from.min(to), from.max(to));
                        requested.extend(d.doc.slides.iter().skip(a).take(b - a + 1).map(|slide| slide.id));
                        last = Some(to);
                    }
                }
                if !requested.is_empty() || id == "slide.selectSlides" {
                    if add {
                        for id in requested {
                            if !state.slides.contains(&id) {
                                state.slides.push(id);
                            }
                        }
                    } else {
                        state.slides = requested;
                    }
                    if let Some(last) = last {
                        state.slide = last;
                    }
                    state.range_anchor = if id == "slide.selectRange" {
                        let anchor = params
                            .get("anchor")
                            .and_then(Value::as_u64)
                            .and_then(|id| u32::try_from(id).ok())
                            .map(SlideId)
                            .or_else(|| d.doc.slides.get(state.slide).map(|slide| slide.id));
                        anchor.and_then(|anchor| d.doc.slides.get(state.slide).map(|slide| (anchor, slide.id)))
                    } else {
                        params
                            .get("anchor")
                            .and_then(Value::as_u64)
                            .and_then(|id| u32::try_from(id).ok())
                            .map(SlideId)
                            .zip(d.doc.slides.get(state.slide).map(|slide| slide.id))
                    };
                    state.shapes.clear();
                    state.text_editing = false;
                    state.text_notes = false;
                    state.text_shape = None;
                }
            }
            "text.select" => {
                let pos = |value: Option<&Value>| {
                    value.and_then(Value::as_array).and_then(|pair| {
                        let para = pair.first()?.as_u64()?;
                        let ch = pair.get(1)?.as_u64()?;
                        Some((usize::try_from(para).ok()?, usize::try_from(ch).ok()?))
                    })
                };
                if state.text_editing
                    && let Some(anchor) = pos(params.get("anchor"))
                {
                    let caret = pos(params.get("caret")).unwrap_or(anchor);
                    if let Some(body) = text_body_for_state(&app.session, state) {
                        state.text_len = body.text().chars().count();
                        state.text_anchor = flat_text_offset(body, anchor);
                        state.text_caret = flat_text_offset(body, caret);
                        state.text_range = state.text_anchor != state.text_caret;
                    }
                }
            }
            "text.selectAll" => {
                if state.text_editing {
                    state.text_len = selected_text_len(&app.session, state).unwrap_or(0);
                    state.text_anchor = 0;
                    state.text_caret = state.text_len;
                    state.text_range = state.text_len > 0;
                }
            }
            "text.move" => {
                if state.text_editing {
                    let to = params.get("to").and_then(Value::as_str).unwrap_or("right");
                    let known = matches!(
                        to,
                        "right"
                            | "left"
                            | "wordRight"
                            | "wordLeft"
                            | "up"
                            | "down"
                            | "paraUp"
                            | "paraDown"
                            | "start"
                            | "end"
                            | "lineStart"
                            | "lineEnd"
                            | "paraStart"
                            | "paraEnd"
                    );
                    // The engine rejects an unknown direction; skip only this transition and keep
                    // classifying later children.
                    if known {
                        if matches!(to, "up" | "down") {
                            // Line layout decides whether a vertical move produces a range. In text
                            // editing the scope stays text; otherwise an uncertain selection can let a
                            // later paste insert slides, so mark the batch unsettled.
                            if state.text_editing {
                                state.text_range = true;
                            }
                            state.text_vertical = true;
                        }
                        let body = text_body_for_state(&app.session, state);
                        let caret = match to {
                            "end" => state.text_len,
                            "lineEnd" | "paraEnd" => body.map_or(state.text_len, |body| paragraph_end(body, state.text_caret)),
                            "start" => 0,
                            "lineStart" | "paraStart" => body.map_or(0, |body| paragraph_start(body, state.text_caret)),
                            "paraUp" => body.map_or(0, |body| paragraph_start(body, state.text_caret)),
                            "paraDown" => body.map_or(state.text_len, |body| paragraph_down(body, state.text_caret)),
                            "wordLeft" => body.map_or(0, |body| word_left(body, state.text_caret)),
                            "wordRight" => body.map_or(state.text_len, |body| word_right(body, state.text_caret)),
                            "left" | "up" => state.text_caret.saturating_sub(1),
                            _ => state.text_caret.saturating_add(1).min(state.text_len),
                        };
                        let extend = params.get("extend").and_then(Value::as_bool).unwrap_or(false);
                        state.text_caret = caret;
                        if !extend {
                            state.text_anchor = caret;
                        }
                        state.text_range = state.text_anchor != state.text_caret;
                    }
                }
            }
            "edit.copy" | "edit.cut" => {
                let explicit_shapes = id == "edit.cut" && params.get("ids").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty());
                if state.clipboard_ready {
                    state.clipboard_ready = false;
                } else if explicit_shapes {
                    // Copy precedence: explicit slide scope wins, then the pre-Cut selection.
                    if params.get("scope").and_then(Value::as_str) == Some("slides") || (state.slide_scope() && !state.cut_had_shape) {
                        state.clipboard_slides = true;
                        state.clipboard_text = false;
                        state.clipboard_shapes = false;
                        state.clipboard_plain = slide_titles(&app.session, state);
                    } else {
                        state.clipboard_slides = false;
                        state.clipboard_text = false;
                        state.clipboard_shapes = true;
                        state.clipboard_plain = String::new();
                    }
                } else if state.text_editing && !state.text_range {
                    // A caret copy is a no-op: the previous clipboard stays.
                } else if state.text_editing {
                    state.clipboard_slides = false;
                    state.clipboard_text = true;
                    state.clipboard_shapes = false;
                    state.clipboard_plain = String::new();
                    if id == "edit.cut" {
                        let at = state.text_anchor.min(state.text_caret);
                        state.text_anchor = at;
                        state.text_caret = at;
                        state.text_range = false;
                    }
                } else if params.get("scope").and_then(Value::as_str) == Some("slides") || state.slide_scope() {
                    state.clipboard_slides = true;
                    state.clipboard_text = false;
                    state.clipboard_shapes = false;
                    state.clipboard_plain = slide_titles(&app.session, state);
                } else {
                    state.clipboard_slides = false;
                    state.clipboard_text = false;
                    state.clipboard_shapes = !state.shapes.is_empty();
                    state.clipboard_plain = String::new();
                }
            }
            "text.insert" => {
                // Insertion collapses the range in the engine; a later Copy is a caret no-op.
                state.text_range = false;
                state.text_anchor = state.text_caret;
                state.unsettled = true;
            }
            "text.delete" => {
                // Deletion collapses the selection to a caret in the engine; a later Copy is a
                // caret no-op and keeps whatever clipboard (e.g. slides) was already there.
                if state.text_editing {
                    let at = state.text_anchor.min(state.text_caret);
                    state.text_anchor = at;
                    state.text_caret = at;
                    state.text_range = false;
                }
            }
            "review.compare" => state.comparing = true,
            _ => {}
        }
    }
    false
}

/// Apply `edit.select`'s add/toggle semantics to the simulated shape selection.
fn apply_edit_select(app: &SlideApp, state: &mut BatchResolution, params: &Value) {
    let ids = params.get("ids").and_then(Value::as_array);
    let mut valid: Vec<ShapeId> = ids
        .map(|ids| ids.iter().filter_map(Value::as_u64).filter_map(|id| u32::try_from(id).ok()).map(ShapeId).collect())
        .unwrap_or_else(|| params.get("id").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok()).map(ShapeId).into_iter().collect());
    valid.retain(|id| shape_on_slide(&app.session, state.slide, *id));
    let add = params.get("add").and_then(Value::as_bool).unwrap_or(false);
    let toggle = params.get("toggle").and_then(Value::as_bool).unwrap_or(false);
    if toggle {
        for id in valid {
            if let Some(at) = state.shapes.iter().position(|shape| *shape == id) {
                state.shapes.remove(at);
            } else {
                state.shapes.push(id);
            }
        }
    } else if add {
        for id in valid {
            if !state.shapes.contains(&id) {
                state.shapes.push(id);
            }
        }
    } else {
        state.shapes = valid;
    }
    state.text_editing = false;
    state.text_notes = false;
    state.text_shape = None;
    state.cells = None;
}

/// Whether this batch child can change the deck's slides once earlier children have run.
fn batch_child_changes_deck_order(app: &SlideApp, id: &str, params: &Value, state: &mut BatchResolution) -> bool {
    let slide_scope = params.get("scope").and_then(Value::as_str) == Some("slides") || state.slide_scope();
    let unsettled_structural = match id {
        "edit.delete" | "edit.cut" => params.get("ids").and_then(Value::as_array).is_none(),
        "edit.paste" | "edit.pasteSpecial" | "review.accept" => true,
        _ => false,
    };
    if state.unsettled && unsettled_structural {
        return true;
    }
    if changes_deck_order(id) {
        return true;
    }
    // Implicit Delete/Cut (no `ids`) follows the engine's own branch before a later child reads
    // the selection: text editing keeps the text state, a selected table cell clears its text
    // without touching shapes, and shapes are removed from the simulated selection.
    if matches!(id, "edit.delete" | "edit.cut") && params.get("ids").and_then(Value::as_array).is_none() {
        if state.text_editing {
            if id == "edit.delete" {
                let at = state.text_anchor.min(state.text_caret);
                state.text_anchor = at;
                state.text_caret = at;
                state.text_range = false;
            }
            return false;
        }
        if state.cells.is_some_and(|(table, _, _)| state.shapes == [table]) {
            if id == "edit.cut" {
                state.clipboard_slides = false;
                state.clipboard_text = true;
                state.clipboard_shapes = false;
                state.clipboard_plain = String::new();
                state.clipboard_ready = true;
            }
            return false;
        }
        if id == "edit.cut" {
            state.clipboard_slides = false;
            state.clipboard_text = false;
            state.clipboard_shapes = !state.shapes.is_empty();
            state.clipboard_plain = String::new();
            state.clipboard_ready = true;
        }
        state.shapes.clear();
        return slide_scope;
    }
    // A successful shape Delete/Cut removes those shapes from the simulated selection before a
    // later child is classified: otherwise a second Delete would look like a slide deletion.
    if matches!(id, "edit.delete" | "edit.cut")
        && let Some(ids) = params.get("ids").and_then(Value::as_array)
    {
        if id == "edit.cut" {
            // The engine copies the selected shapes before removing them; a slide-scope check
            // after removal must not turn that shape clipboard into a slide clipboard.
            state.cut_had_shape =
                state.shapes.iter().any(|shape| ids.iter().filter_map(Value::as_u64).any(|id| u32::try_from(id).ok() == Some(shape.0)));
            state.clipboard_slides = false;
            state.clipboard_text = false;
            state.clipboard_shapes = !state.shapes.is_empty();
            state.clipboard_plain = String::new();
        }
        state.shapes.retain(|shape| !ids.iter().filter_map(Value::as_u64).any(|id| u32::try_from(id).ok() == Some(shape.0)));
        if id == "edit.cut" {
            return false;
        }
    }
    match id {
        "edit.delete" | "edit.cut" => slide_scope && params.get("ids").and_then(Value::as_array).is_none(),
        "edit.paste" | "edit.pasteSpecial" => pastes_slides(&app.session, id, params, state),
        "review.accept" => state.comparing || app.session.active().is_some_and(|d| d.compare.is_some()),
        "edit.batch" => {
            if batch_changes_deck_order_in(app, params, state) {
                return true;
            }
            // An atomic nested batch may roll its selection back on failure; later
            // selection-dependent commands cannot be classified from this state.
            if params.get("atomic").and_then(Value::as_bool) == Some(true) {
                state.unsettled = true;
            }
            false
        }
        _ => false,
    }
}

impl SlideApp {
    /// Run a command by id (UI commands here, everything else in the engine). Errors show in the
    /// status bar and are returned.
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        if id != "shape.altText" {
            crate::panels::flush_alt_text(self);
        }
        // A focused Record notes draft is part of the document a direct persistence command writes.
        if matches!(id, "file.save" | "file.saveAs" | "file.saveTemplate" | "file.saveBytes" | "file.export") {
            let uid = self.session.active().map(|doc| doc.uid);
            if let Err(error) = crate::show::flush_record_notes(self, uid) {
                self.set_status(error.clone());
                return Err(error);
            }
        }
        // A direct `file.close` (a control client or script) must not drop a take owned by the
        // document it closes; File ▸ Close and Quit go through the closing guard instead.
        if id == "file.close"
            && let Some(uid) = self.session.active().map(|d| d.uid)
        {
            let take = self.show.as_ref().is_some_and(|show| show.has_unsaved_take() && show.doc_uid.is_none_or(|owner| owner == uid));
            let audio = self.audio_recording() && self.audio_target_uid() == Some(uid);
            let notes = crate::show::has_unsaved_notes(self.show.as_ref(), self.session.active().map(|d| d.uid), uid);
            if take || audio || notes {
                let message = if notes {
                    "Finish or discard the notes draft before closing the presentation".to_string()
                } else {
                    "Finish or discard the recording before closing the presentation".to_string()
                };
                self.set_status(message.clone());
                return Err(message);
            }
        }
        // Microphone capture is the person's decision: folder-confined agent requests can edit
        // and navigate the open presentation, but cannot start the host microphone.
        if deckcraft_engine::file_access::current().is_some() {
            let captures = id == "audio.record"
                || id == "show.record"
                || id == "record.start"
                || (id == "show.start" && params.get("rehearse").and_then(Value::as_bool) == Some(true));
            if captures {
                let message = "Microphone recording is not available to agent requests: start it in the app".to_string();
                self.set_status(message.clone());
                return Err(message);
            }
        }
        if matches!(id, "show.record" | "show.preview") {
            if self.audio_recording() {
                let message = "Stop or cancel the audio recording first: it owns the microphone".to_string();
                self.set_status(message.clone());
                return Err(message);
            }
            if self.show.as_ref().is_some_and(crate::show::Show::has_unsaved_take) {
                let message = "Finish the recording before starting another show".to_string();
                self.set_status(message.clone());
                return Err(message);
            }
        }
        // A take buffers ink, narration, laser and timings by slide index; deck-order changes
        // during a captured recording would move that data to another slide. Refuse structural
        // edits until the take is committed or discarded, including children of an engine batch.
        let order_change = command_changes_deck_order(self, id, &params);
        let active_uid = self.session.active().map(|d| d.uid);
        if order_change
            && active_uid.is_some_and(|uid| {
                self.show.as_ref().is_some_and(|show| {
                    !show.recording_preview && (show.has_unsaved_take_for(uid) || (self.dialogs.closing.is_some() && show.doc_uid == Some(uid)))
                })
            })
        {
            let message = "finish the recording before changing the slide order".to_string();
            self.set_status(message.clone());
            return Err(message);
        }
        // The current slide by place and by id: a delete or an undo can put another slide at the same place.
        let current = |d: &deckcraft_engine::DocState| (d.uid, d.selection.slide, d.current_slide().map(|slide| slide.id));
        let before = self.session.active().map(current);
        let r = if is_ui_command(id) {
            self.run_ui(id, &params)
        } else if id == "file.save" && self.host.files().saves_to_page() && params.get("path").is_none() {
            match self.session.active() {
                Some(d) => {
                    let uid = d.uid;
                    let (name, _, _) = super::files::save_target(d);
                    match deckcraft_engine::cmd::file::validate_presentation_save(Some(&name), params.get("format").and_then(Value::as_str)) {
                        Err(error) => Err(error.to_string()),
                        Ok(()) => match self.save_document(uid) {
                            SaveOutcome::Saved | SaveOutcome::Downloaded => Ok(json!({"path": name})),
                            SaveOutcome::Pending => Ok(json!({"path": name, "pending": true})),
                            SaveOutcome::Cancelled => Err("The save was cancelled".into()),
                            SaveOutcome::Failed(reason) => Err(reason),
                        },
                    }
                }
                None => Err("no presentation is open".into()),
            }
        } else {
            self.session.execute(id, &params).map_err(|e| e.to_string())
        };
        match &r {
            Ok(v) if matches!(id, "comment.next" | "comment.prev") => {
                if let (Some(slide), Some(index)) = (
                    v.get("slide").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()),
                    v.get("index").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()),
                ) {
                    // PLAN: assumed crate::panels::comments::focus_comment(app: &mut SlideApp, slide: usize, index: usize) -> () (panels-w13)
                    crate::panels::comments::focus_comment(self, slide, index);
                    let _ = self.run_ui("view.pane", &json!({"pane": "comments"}));
                }
            }
            Ok(_) => {}
            Err(e) => self.set_status(e.clone()),
        }
        if id == "file.revert"
            && r.is_ok()
            && let Some(uid) = self.session.active().map(|doc| doc.uid)
        {
            self.record.detach_target_for(uid);
        }
        self.drain_requests();
        if let Some(d) = self.session.active()
            && before != Some(current(d))
        {
            self.slide_reveal = d.current_slide().map(|slide| slide.id);
        }
        r
    }

    /// The `language` setting, the language the interface is drawn in, and every one it can be
    /// (`app.language`).
    fn language_state(&self) -> Value {
        let available: Vec<Value> = i18n::Lang::all().map(|l| json!({"code": l.code(), "name": l.name()})).collect();
        json!({"language": self.ui.language, "current": i18n::Lang::from_pref(&self.ui.language).code(), "available": available})
    }

    fn flag(&mut self, params: &Value, cur: bool) -> bool {
        params.get("on").and_then(Value::as_bool).unwrap_or(!cur)
    }

    fn run_ui(&mut self, id: &str, p: &Value) -> Result<Value, String> {
        match id {
            "tool.set" => {
                let requested: deckcraft_engine::ToolKind = serde_json::from_value(p.clone()).map_err(|e| format!("invalid tool: {e}"))?;
                let kind = if p.get("toggle").and_then(Value::as_bool).unwrap_or(false) && self.session.tool.kind == requested {
                    deckcraft_engine::ToolKind::Select
                } else {
                    requested
                };
                self.session.set_tool(kind);
            }
            "view.handoutPerPage" => {
                let n = p.get("n").and_then(Value::as_u64).filter(|n| matches!(*n, 1 | 2 | 3 | 4 | 6 | 9)).ok_or("`n` must be 1, 2, 3, 4, 6 or 9")?;
                self.ui.handout_per_page = n as u8;
                return Ok(json!({"n": n}));
            }
            "view.normal" => self.ui.view = ViewMode::Normal,
            "view.outline" => self.ui.view = ViewMode::Outline,
            "view.sorter" => self.ui.view = ViewMode::Sorter,
            "view.notesPage" => self.ui.view = ViewMode::NotesPage,
            "view.reading" => self.start_show(self.session.active().map(|d| d.selection.slide).unwrap_or(0), true),
            "view.notes" => self.ui.notes = self.flag(p, self.ui.notes),
            "view.ruler" => self.ui.ruler = self.flag(p, self.ui.ruler),
            "view.gridlines" => self.ui.gridlines = self.flag(p, self.ui.gridlines),
            "view.guides" => {
                self.ui.guides = self.flag(p, self.ui.guides);
                // A presentation without guides gets PowerPoint's two centre guides.
                if self.ui.guides && self.session.active().is_some_and(|d| d.doc.guides.is_empty()) {
                    let _ = self.session.execute("guide.add", &json!({"defaults": true}));
                }
            }
            "view.gridOptions" => {
                if grid_options_touched(p) {
                    let spacing = match p.get("spacing") {
                        None => None,
                        Some(raw) => {
                            let n = raw.as_f64().filter(|v| v.is_finite()).ok_or("`spacing` must be a finite number of points")?;
                            if !GRID_SPACING_RANGE.contains(&n) {
                                return Err("`spacing` must be from 1 to 288 points".into());
                            }
                            Some(n)
                        }
                    };
                    let snap = grid_flag(p, "snap")?;
                    let smart = grid_flag(p, "smartGuides")?;
                    let gridlines = grid_flag(p, "gridlines")?;
                    let guides = grid_flag(p, "guides")?;
                    if let Some(n) = spacing {
                        self.session.prefs.grid_spacing = n;
                    }
                    if let Some(b) = snap {
                        self.session.prefs.snap_to_grid = b;
                    }
                    if let Some(b) = smart {
                        self.session.prefs.smart_guides = b;
                        self.ui.smart_guides = b;
                    }
                    if let Some(b) = gridlines {
                        self.ui.gridlines = b;
                    }
                    if let Some(b) = guides {
                        self.ui.guides = b;
                        // As View › Guides: a presentation without guides gets the two centre guides.
                        if b && self.session.active().is_some_and(|d| d.doc.guides.is_empty()) {
                            let _ = self.session.execute("guide.add", &json!({"defaults": true}));
                        }
                    }
                } else {
                    self.open_dialog("gridOptions", p.clone());
                }
                return Ok(json!({
                    "spacing": self.session.prefs.grid_spacing,
                    "snap": self.session.prefs.snap_to_grid,
                    "smartGuides": self.session.prefs.smart_guides,
                    "gridlines": self.ui.gridlines,
                    "guides": self.ui.guides,
                }));
            }
            "view.zoomIn" | "view.zoomOut" => {
                let cur = self.ui.zoom.unwrap_or_else(|| self.canvas_scale());
                let steps = [0.1, 0.25, 0.33, 0.5, 0.66, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];
                let next = if id == "view.zoomIn" {
                    steps.iter().copied().find(|s| *s > cur + 0.01).unwrap_or(4.0)
                } else {
                    steps.iter().rev().copied().find(|s| *s < cur - 0.01).unwrap_or(0.1)
                };
                self.ui.zoom = Some(next);
            }
            "view.zoom" => {
                let pct = p.get("percent").and_then(Value::as_f64).ok_or("missing `percent`")?;
                self.ui.zoom = Some((pct as f32 / 100.0).clamp(0.1, 4.0));
            }
            "view.zoomDialog" => self.open_dialog("zoom", p.clone()),
            "view.fit" => self.ui.zoom = None,
            "review.thesaurusPane" => {
                let word = match p.get("word").and_then(Value::as_str) {
                    Some(w) => w.to_string(),
                    None => self
                        .session
                        .execute("review.thesaurus", &json!({}))
                        .ok()
                        .and_then(|r| r["word"].as_str().map(String::from))
                        .unwrap_or_default(),
                };
                self.thesaurus_query = word;
                self.ui.pane = Some("thesaurus".into());
            }
            "view.pane" => {
                let pane = p.get("pane").and_then(Value::as_str).map(String::from);
                self.ui.pane =
                    if pane.is_some() && pane == self.ui.pane && p.get("toggle").and_then(Value::as_bool).unwrap_or(false) { None } else { pane };
                if let Some(tab) = p.get("tab").and_then(Value::as_str) {
                    self.ui.format_tab = tab.to_string();
                }
            }
            "view.tab" => {
                let tab = p.get("tab").and_then(Value::as_str).ok_or("missing `tab`")?;
                self.ui.tab = tab.to_string();
                self.ui.ribbon_collapsed = false;
            }
            "view.collapseRibbon" => self.ui.ribbon_collapsed = !self.ui.ribbon_collapsed,
            "view.dark" => {
                let on = self.flag(p, self.ui.brightness == crate::Brightness::Dark);
                self.ui.brightness = if on { crate::Brightness::Dark } else { crate::Brightness::Light };
            }
            "view.grayscale" => self.ui.grayscale = self.flag(p, self.ui.grayscale),
            "view.newWindow" => return doc_window::command(self, p),
            "show.start" => {
                if let Some(name) = p.get("custom").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    self.try_start_custom_show(name, false)?;
                } else {
                    let from = self.show_from(p)?.unwrap_or_else(|| self.show_start_index());
                    let presenter = if self.ui.presenter_view { crate::show::PresenterStart::Setting } else { crate::show::PresenterStart::Off };
                    self.try_start_show_with(from, false, presenter)?;
                }
                if let Some(show) = self.show.as_mut() {
                    show.rehearse = p.get("rehearse").and_then(Value::as_bool).unwrap_or(false);
                }
            }
            "show.presenter" => {
                self.ui.presenter_view = self.flag(p, self.ui.presenter_view);
                if self.presenter_disabled {
                    return Ok(json!({"on": false, "window": false}));
                }
                return Ok(json!({"on": self.ui.presenter_view, "window": !cfg!(target_arch = "wasm32") || self.services.presenter.is_some()}));
            }
            "show.keepCursor" => {
                self.ui.show_keep_cursor = self.flag(p, self.ui.show_keep_cursor);
                if let Some(s) = self.show.as_mut() {
                    s.keep_cursor = self.ui.show_keep_cursor;
                }
            }
            "show.end" => {
                let now = self.frame_time;
                crate::show::end_show(self, now)?;
            }
            "record.start" => {
                if self.audio_recording() {
                    let message = "Stop or cancel the audio recording first: it owns the microphone".to_string();
                    self.set_status(message.clone());
                    return Err(message);
                }
                if self.show.as_ref().is_some_and(crate::show::Show::has_unsaved_take) {
                    let message = "Finish the recording before starting another show".to_string();
                    self.set_status(message.clone());
                    return Err(message);
                }
                let from = self.show_from(p)?.unwrap_or_else(|| self.show_start_index());
                let slides = self.session.active().map_or(0, |d| d.doc.slides.len());
                if slides == 0 {
                    return Err("no slides".into());
                }
                if from >= slides {
                    return Err(format!("`from` is not a slide: {from}"));
                }
                let presenter = if self.ui.presenter_view { crate::show::PresenterStart::Setting } else { crate::show::PresenterStart::Off };
                self.try_start_show_with(from, false, presenter)?;
                let now = self.frame_time;
                let ui_caller = self.session.ui_caller();
                if let Some(show) = self.show.as_mut() {
                    show.record = true;
                    show.recording_preview = false;
                    show.start_record_view(now);
                    show.record_view.mic_authorized = ui_caller;
                }
                if ui_caller && let Some(show) = self.show.as_mut() {
                    crate::show::start_show_mic(&mut self.services.mic, show);
                }
                let show = self.show.as_ref().ok_or_else(|| "no presentation open".to_string())?;
                return Ok(show.record_view.state_json(show.state.slide, now));
            }
            "record.toggle" | "record.pause" | "record.resume" | "record.stop" | "record.reset" | "record.undo" => {
                let cmd = match id {
                    "record.toggle" => crate::show::record::RecordControl::Toggle,
                    "record.pause" => crate::show::record::RecordControl::Pause,
                    "record.resume" => crate::show::record::RecordControl::Resume,
                    "record.stop" => crate::show::record::RecordControl::Stop,
                    "record.reset" => crate::show::record::RecordControl::Reset,
                    _ => crate::show::record::RecordControl::Undo,
                };
                let raw = self.frame_time;
                let mut show = self.show.take().ok_or_else(|| "the Record view is not open".to_string())?;
                let now = show.clock(raw);
                let result = crate::show::record::control_now(self, &mut show, cmd, now);
                self.show = Some(show);
                return result;
            }
            "record.discard" => {
                if !self.session.ui_caller() {
                    return Err("the retained recording can only be discarded from the DeckCraft window".into());
                }
                let discarded = if let Some(show) = self.show.as_mut() {
                    let was = show.record_view.awaiting_retry || show.record_view.captured;
                    if was {
                        let mut rec = std::mem::take(&mut show.record_view);
                        rec.discard(show);
                        show.record_view = rec;
                    }
                    was
                } else {
                    false
                };
                if discarded {
                    self.set_status(crate::tl!("The retained recording was discarded."));
                    return Ok(json!({"discarded": true}));
                }
                return Err("no retained recording to discard".into());
            }
            "animation.preview" => {
                if p.get("on").and_then(Value::as_bool) == Some(false) {
                    self.anim_preview = None;
                    return Ok(json!({"playing": false}));
                }
                let from = match p.get("from") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_u64().map(|v| usize::try_from(v).unwrap_or(usize::MAX)).ok_or("`from` must be an effect index")?),
                };
                return self.start_anim_preview(from);
            }
            "app.home" => {
                let on = self.flag(p, self.backstage_open());
                if on {
                    self.open_backstage(backstage::Page::Home);
                } else {
                    self.close_backstage();
                }
            }
            "app.backstage" => {
                if !p.get("on").and_then(Value::as_bool).unwrap_or(true) {
                    self.close_backstage();
                    return Ok(json!({"page": self.backstage.as_ref().map(|b| b.page.id())}));
                }
                let page = match p.get("page").and_then(Value::as_str) {
                    Some(id) => backstage::Page::parse(id).ok_or_else(|| format!("unknown File page `{id}`"))?,
                    None => backstage::Page::Home,
                };
                if page.needs_doc() && self.session.active().is_none() {
                    return Err(format!("File › {} needs an open presentation", page.label()));
                }
                self.open_backstage(page);
                if p.get("keyboard").and_then(Value::as_bool).unwrap_or(false)
                    && let Some(backstage) = self.backstage.as_mut()
                {
                    backstage.focus_shown = true;
                }
                return Ok(json!({"page": page.id()}));
            }
            "app.closePresentation" => self.close_presentation(),
            "app.print" => {
                if self.session.active().is_none() {
                    return Err("nothing to print: no presentation is open".into());
                }
                return Ok(json!({"printed": self.print_pdf(p.clone())}));
            }
            "app.about" => self.open_dialog("about", p.clone()),
            "app.checkUpdates" => {
                // Managed installs explain their external update path instead of checking.
                #[cfg(not(target_arch = "wasm32"))]
                updates_ui::request_check(self)?;
                #[cfg(target_arch = "wasm32")]
                return Err("updates are handled by the browser: reload the page".into());
            }
            "app.palette" => {
                if !self.palette_open {
                    self.palette_state = Default::default();
                }
                // The overlay opened last wins: the non-blocking icon sheet makes way for the palette.
                self.icon_sheet = None;
                self.palette_open = true;
            }
            "app.preferences" => self.open_dialog("preferences", p.clone()),
            "app.language" => {
                if let Some(v) = p.get("language") {
                    let code = v.as_str().and_then(i18n::normalize_pref).ok_or_else(|| {
                        let offered: Vec<&str> = std::iter::once(i18n::AUTO).chain(i18n::Lang::all().map(i18n::Lang::code)).collect();
                        format!("`language` must be one of {}", offered.join(", "))
                    })?;
                    self.ui.language = code.to_string();
                }
                return Ok(self.language_state());
            }
            "app.openDialog" => self.pick_and_open(),
            "app.forgetRecent" => {
                let path = p.get("path").and_then(Value::as_str).ok_or("missing `path`")?;
                if !self.ui.recent.iter().any(|recent| recent == path) {
                    return Err(format!("`{path}` is not in the Recent list"));
                }
                self.forget_recent(path);
                return Ok(json!({"recent": self.ui.recent}));
            }
            "app.insertPictureDialog" => self.pick_and_insert("picture", "insert.picture"),
            "app.smartArtPictureDialog" => {
                if !self.host.files().can_pick() {
                    return Err("picking a Diagram picture needs the desktop app".into());
                }
                self.pick_and_run("picture", "smartArt.picture", p.clone());
            }
            "app.changePictureDialog" => self.pick_and_insert("picture", "picture.change"),
            "app.insertAudioDialog" => self.pick_and_insert("audio", "insert.audio"),
            "audio.record" => {
                if deckcraft_engine::file_access::current().is_some() {
                    let message = "Microphone recording is not available to agent requests: start it in the app".to_string();
                    self.set_status(message.clone());
                    return Err(message);
                }
                self.start_audio_recording()?;
                return Ok(json!({"recording": self.audio_recording()}));
            }
            "app.reuseSlidesDialog" => {
                let keep = p.get("keepFormatting").and_then(Value::as_bool).unwrap_or(false);
                if let Some(path) = p.get("path").and_then(Value::as_str) {
                    // PLAN: assumed SlideApp::begin_reuse(&mut self, path: String, keep: bool) (shell-w6)
                    self.begin_reuse(path.to_string(), keep);
                } else {
                    self.pick_and_reuse(keep);
                }
            }
            "app.insertVideoDialog" => self.pick_and_insert("video", "insert.video"),
            "app.saveAsDialog" => self.save_as_dialog("deckcraft"),
            "app.saveAsShowDialog" => {
                let outcome = self.export_copies("ppsx", json!({}), None);
                return match outcome {
                    SaveOutcome::Saved | SaveOutcome::Downloaded => Ok(json!({"exported": true})),
                    SaveOutcome::Pending => Ok(json!({"exported": false, "pending": true})),
                    SaveOutcome::Cancelled => Err("The save was cancelled".into()),
                    SaveOutcome::Failed(reason) => Err(reason),
                };
            }
            "app.exportDialog" => self.open_dialog("export", p.clone()),
            "app.pasteSpecial" => self.open_dialog("pasteSpecial", p.clone()),
            "app.browseThemeDialog" => {
                if self.session.active().is_none() {
                    return Err("open a presentation first".into());
                }
                if self.host.files().can_pick() {
                    self.pick_and_insert("theme", "design.browseTheme");
                } else {
                    // The browser's asynchronous picker would open the file as a new document.
                    self.set_status("Browse for Themes needs the desktop app for now".to_string());
                }
            }
            "app.qat" => return qat::command(self, p),
            "app.find" | "app.replace" if self.session.active().is_some() => {
                self.open_dialog("find", json!({"replace": id == "app.replace"}));
            }
            "app.find" | "app.replace" => return self.run_ui("app.palette", &Value::Null),
            "app.compareDialog" => {
                if self.session.active().is_none() {
                    return Err("open the presentation to compare first".into());
                }
                if self.host.files().can_pick() {
                    self.pick_and_insert("open", "review.compare");
                } else {
                    // The browser's asynchronous picker would open the file as a new document.
                    self.set_status("Compare needs the desktop app for now".to_string());
                }
            }
            "app.dialog" => {
                let d = p.get("id").and_then(Value::as_str).ok_or("missing `id`")?;
                self.open_dialog(d, p.clone());
            }
            "app.links" => {
                use deckcraft_engine::links::{APP_PAGE, APPS, DISCORD, GITHUB, WEBSITE};
                return Ok(json!({"discord": DISCORD, "website": WEBSITE, "apps": APPS, "appPage": APP_PAGE, "github": GITHUB}));
            }
            _ => return Err(format!("unknown UI command `{id}`")),
        }
        Ok(Value::Null)
    }
}

impl SlideApp {
    /// Runs a fired command using the clipboard installed in this pass's context.
    pub(crate) fn fire(&mut self, ctx: &egui::Context, fired: &Fired) {
        if fired.phase == FirePhase::Release {
            return;
        }
        let id = edit_command_of(&fired.command.id);
        if matches!(id, "edit.undo" | "edit.redo") && ctx.text_edit_focused() {
            // A focused text field owns undo/redo; the document must not step back underneath it.
            return;
        }
        if self.session.active().is_none() && !START_SCREEN.contains(&id) {
            return;
        }
        // The File view covers the slide: its keys edit nothing behind it.
        if fired.source == FireSource::Key && self.backstage_open() && (id.starts_with("edit.") || id.starts_with("text.")) {
            return;
        }
        if fired.source == FireSource::Palette {
            CommandPalette::remember(&mut self.palette_recents, fired.command.clone());
        }
        // Ctrl+= and Ctrl+Shift+= are also Subscript and Superscript: the key formats while text or shapes are
        // selected and zooms only with nothing to format. Buttons keep zooming. With the File view open the
        // remap is skipped, so the key zooms as before and formats nothing behind the File view (#2652).
        let id = if id == "view.zoomIn"
            && fired.source == FireSource::Key
            && !self.backstage_open()
            && self.session.active().is_some_and(|d| d.selection.text.is_some() || !d.selection.shapes.is_empty())
        {
            if fired.mods.shift || ctx.input(|i| i.modifiers.shift) { "format.superscript" } else { "format.subscript" }
        } else {
            id
        };
        match id {
            "edit.paste" | "edit.pasteText" if !["text", "html"].iter().any(|key| fired.command.params.get(*key).is_some()) => {
                if id == "edit.pasteText" {
                    self.paste_text(ctx);
                } else {
                    self.paste(ctx, fired.pasted.clone());
                }
            }
            "edit.copy" | "edit.cut" if fired.command.key_text().as_ref() == fired.command.id.as_str() => {
                self.publish_clipboard(ctx, id == "edit.cut");
            }
            "file.save" if fired.command.params.get("path").is_none() => self.save(),
            "show.fromStart" => self.start_show(self.show_start_index(), false),
            "review.spelling" => self.open_dialog("spelling", fired.command.params.clone()),
            id => {
                let params = if fired.command.params.is_null() { json!({}) } else { fired.command.params.clone() };
                if let Ok(reply) = self.run(id, params)
                    && matches!(id, "edit.copy" | "edit.cut")
                {
                    self.offer_clipboard(ctx, &reply);
                }
            }
        }
    }
}
