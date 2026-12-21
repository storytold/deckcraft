//! Lean presentation context builder, selection inspector, and JSON command-plan parser.

use deckcraft_engine::Session;
use deckcraft_model::ShapeKind;
use serde::Deserialize;
use serde_json::{Value, json};

use super::client::AttachmentPayload;
use crate::i18n::fmt;

/// One DeckCraft engine/UI command requested by the AI planner.
#[derive(Clone, Debug, Deserialize)]
pub struct PlannedCommand {
    pub id: String,
    #[serde(default)]
    pub params: Value,
}

/// One turn returned by the AI planner.
#[derive(Clone, Debug, Deserialize)]
pub struct PlannerTurn {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub inspect_slides: Vec<usize>,
    #[serde(default)]
    pub commands: Vec<PlannedCommand>,
    #[serde(default = "default_done")]
    pub done: bool,
}

fn default_done() -> bool {
    true
}

/// Concise human-readable summary of what is currently selected on the active slide.
pub fn describe_selection(session: &Session) -> Option<String> {
    let st = session.active()?;
    if let Some(text_target) = &st.selection.text {
        let label = st.shape(text_target.shape).and_then(|s| s.text.as_ref()).map(|b| b.text()).unwrap_or_default();
        let preview = truncate_line(&label, 34);
        let id_str = text_target.shape.0.to_string();
        return Some(if preview.is_empty() {
            fmt(tl!("Editing text in object #{id}"), &[("id", &id_str)])
        } else {
            fmt(tl!("Editing #{id} (\"{preview}\")"), &[("id", &id_str), ("preview", &preview)])
        });
    }
    let count = st.selection.shapes.len();
    if count == 0 {
        return None;
    }
    if count == 1 {
        let id = st.selection.shapes[0];
        let id_str = id.0.to_string();
        if let Some(shape) = st.shape(id) {
            let kind = match &shape.kind {
                ShapeKind::Table(_) => tl!("Table"),
                ShapeKind::Chart(_) => tl!("Chart"),
                ShapeKind::Picture { .. } => tl!("Picture"),
                ShapeKind::Media(_) => tl!("Media"),
                ShapeKind::Group { .. } => tl!("Group"),
                ShapeKind::Connector { .. } => tl!("Connector"),
                ShapeKind::Ink { .. } => tl!("Ink"),
                ShapeKind::Model3d { .. } => tl!("3D Model"),
                ShapeKind::Opaque { .. } => tl!("Object"),
                ShapeKind::Shape => {
                    if shape.text.is_some() {
                        tl!("Text/Shape")
                    } else {
                        tl!("Shape")
                    }
                }
            };
            let preview = shape.text.as_ref().map(|b| truncate_line(&b.text(), 28)).unwrap_or_default();
            return Some(if preview.is_empty() { format!("{kind} #{}", id.0) } else { format!("{kind} #{} (\"{preview}\")", id.0) });
        }
        return Some(fmt(tl!("Object #{id}"), &[("id", &id_str)]));
    }
    Some(fmt(tl!("{count} objects selected"), &[("count", &count.to_string())]))
}

fn truncate_line(s: &str, max: usize) -> String {
    let single = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max {
        single
    } else {
        let head: String = single.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

/// Static system prompt teaching the AI how to operate DeckCraft accurately and fast.
pub fn system_prompt() -> &'static str {
    r##"You are DeckCraft AI Assistant inside the DeckCraft presentation app.
Return ONLY a single valid JSON object (no markdown fences or extra commentary outside JSON):
{
  "message": "Brief summary of changes.",
  "inspect_slides": [],
  "commands": [
    { "id": "command.id", "params": { ... } }
  ],
  "done": true
}

Keep responses fast and decisive: emit all needed commands in one turn whenever possible ("done": true).
Only set "done": false with "inspect_slides": [idx] if you truly need shape IDs from a non-current slide first.

SELECTION EDITING RULE:
- If "focus_on_selection" is true and "selected_objects" is non-empty, and the user asks to change, rewrite, style, resize, move, or animate "this", "it", "the text", or "selection", apply your commands directly to those exact shape IDs (`ids: [...]` or `id: ...`)!
- To update text on a specific shape: {"id": "text.set", "params": {"id": shape_id, "text": "New text"}}.
- To format selected text/shape: first select it with {"id": "edit.select", "params": {"ids": [shape_id]}} if needed, then run format.* ("format.size", "format.color", "format.bold", "format.italic", "format.align", "format.font").

ATTACHED IMAGES / FILES RULE:
- If "attached_images" lists an image with `attach_index`, you can insert it onto the active slide using:
  {"id": "insert.picture", "params": {"attach_index": 0, "rect": [120, 120, 420, 280]}}
  (DeckCraft automatically supplies the image bytes from the attachment!).

KEY DECKCRAFT COMMANDS (default 16:9 slide = 960 x 540 pt):
- Slides:
  - "file.new": {"theme?": name, "blank?": bool}
  - "slide.new": {"layout?": "title"|"titleAndContent"|"sectionHeader"|"twoContent"|"comparison"|"titleOnly"|"blank", "at?": index, "title?": string, "body?": string}
  - "slide.fromOutline": {"text": "# Slide 1\n- Bullet\n# Slide 2\n...", "markdown": true}
  - "slide.go": {"index": 0-based}
  - "slide.duplicate": {"index?": 0-based}
  - "slide.delete": {"index?": 0-based}
  - "slide.layout": {"layout": kind_or_name, "index?": 0-based}
  - "slide.notes": {"text": string, "index?": 0-based}
- Themes & Backgrounds:
  - "design.theme": {"name": theme_name}
  - "design.variant": {"index": 0..3}
  - "design.colors": {"colors": {"dk1": "#RRGGBB", "lt1": "#RRGGBB", "accent1": "#RRGGBB", ...}}
  - "design.background": {"color?": "#RRGGBB", "gradient?": {"stops": [[0.0, "#RRGGBB"], [1.0, "#RRGGBB"]], "kind": "linear", "angle": 90}, "all?": bool, "index?": 0-based}
- Objects & Formatting:
  - "shape.insert": {"preset": "rect"|"roundRect"|"ellipse"|"triangle"|"rightArrow"|"star5", "rect": [x, y, w, h], "text?": string}
  - "insert.textBox": {"rect": [x, y, w, h], "text?": string}
  - "insert.picture": {"attach_index": 0, "rect?": [x, y, w, h]}
  - "insert.table": {"rows": n, "cols": n, "rect?": [x, y, w, h]}
  - "insert.chart": {"type?": "column"|"bar"|"line"|"pie"|"doughnut"|"area", "rect?": [x, y, w, h], "categories": ["Q1","Q2"], "series": [{"name": "S1", "values": [10, 20]}]}
  - "insert.smartArt": {"kind": "list"|"process"|"cycle"|"hierarchy"|"pyramid"|"matrix", "items": ["Step 1", "Step 2"]}
  - "text.set": {"id?": shape_id, "text": string, "cell?": [row, col]}
  - "shape.fill": {"color?": "#RRGGBB"|"accent1".."accent6", "none?": true, "ids?": [id]}
  - "shape.line": {"color?": "#RRGGBB", "none?": true, "width?": pt, "ids?": [id]}
  - "shape.setBounds": {"x": pt, "y": pt, "w": pt, "h": pt, "ids?": [id]}
  - "format.size": {"size": pt} | "format.color": {"color": "#RRGGBB"} | "format.bold": {"on": true} | "format.align": {"align": "left"|"center"|"right"}
- Transitions & Animations:
  - "transition.set": {"kind": "none"|"morph"|"fade"|"push"|"wipe"|"split"|"reveal"|"cut"|"randomBar"|"shape"|"uncover"|"cover"|"flash", "duration?": ms, "index?": 0-based}
  - "transition.applyAll": {}
  - "animation.add": {"effect": "fade"|"fly"|"zoom"|"wipe"|"appear"|"spin"|"pulse", "class?": "entrance"|"emphasis"|"exit", "start?": "onClick"|"withPrevious"|"afterPrevious", "duration?": ms, "ids?": [id]}"##
}

/// Captures a fast, compact JSON snapshot of the active presentation, current slide, and selected objects.
pub fn build_snapshot(session: &mut Session, focus_on_selection: bool, attachments: &[AttachmentPayload]) -> String {
    let current_slide = session.active().map(|d| d.selection.slide).unwrap_or(0);
    let selected_ids: Vec<u32> = session
        .active()
        .map(|d| {
            let mut ids: Vec<u32> = d.selection.shapes.iter().map(|id| id.0).collect();
            if let Some(t) = &d.selection.text
                && !ids.contains(&t.shape.0)
            {
                ids.push(t.shape.0);
            }
            ids
        })
        .unwrap_or_default();

    let (slide_count, slide_size, title) = session
        .active()
        .map(|d| (d.doc.slides.len(), [d.doc.slide_size.width, d.doc.slide_size.height], d.title().to_string()))
        .unwrap_or((0, [960.0, 540.0], String::new()));

    let slides_summary: Vec<Value> = session
        .active()
        .map(|d| {
            d.doc
                .slides
                .iter()
                .enumerate()
                .take(40)
                .map(|(idx, s)| {
                    let first_text = s
                        .shapes
                        .iter()
                        .find_map(|sh| sh.text.as_ref().map(|b| truncate_line(&b.text(), 60)).filter(|t| !t.is_empty()))
                        .unwrap_or_default();
                    json!({
                        "index": idx,
                        "title_preview": first_text,
                        "shapes": s.shapes.len(),
                        "transition": s.transition.as_ref().map(|t| format!("{:?}", t.kind)),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let current_detail =
        if slide_count > 0 { session.execute("slide.inspect", &json!({"index": current_slide})).unwrap_or(Value::Null) } else { Value::Null };

    let selected_objects: Vec<Value> = current_detail["shapes"]
        .as_array()
        .map(|shapes| shapes.iter().filter(|sh| sh["id"].as_u64().is_some_and(|id| selected_ids.contains(&(id as u32)))).cloned().collect())
        .unwrap_or_default();

    let attached_images: Vec<Value> =
        attachments.iter().enumerate().filter(|(_, a)| a.is_image).map(|(i, a)| json!({"attach_index": i, "name": a.name})).collect();

    let themes: Vec<String> = deckcraft_model::theme::builtin_themes().into_iter().map(|t| t.name).collect();

    serde_json::to_string(&json!({
        "deck_title": title,
        "slide_count": slide_count,
        "slide_size_pt": slide_size,
        "current_slide_index": current_slide,
        "focus_on_selection": focus_on_selection,
        "selected_shape_ids": selected_ids,
        "selected_objects": selected_objects,
        "slides": slides_summary,
        "current_slide_detail": current_detail,
        "attached_images": attached_images,
        "themes": themes,
    }))
    .unwrap_or_else(|_| "{}".to_owned())
}

/// Parses an LLM reply into a `PlannerTurn`, rejecting malformed structured JSON plans while keeping plain prose working.
pub fn parse_planner_turn(raw: &str) -> Result<PlannerTurn, String> {
    let trimmed = raw.trim();
    if let Ok(turn) = serde_json::from_str::<PlannerTurn>(trimmed) {
        return Ok(turn);
    }
    if let Some((fenced, is_fence)) = extract_json_object(trimmed) {
        let allow_turn = is_fence || trimmed.starts_with('{') || has_recognized_planner_field(fenced);
        if allow_turn {
            match serde_json::from_str::<PlannerTurn>(fenced) {
                Ok(turn) => return Ok(turn),
                Err(err) => return Err(format!("Malformed AI assistant JSON plan: {err}")),
            }
        } else if looks_like_planner_json(fenced)
            && let Err(err) = serde_json::from_str::<PlannerTurn>(fenced)
        {
            return Err(format!("Malformed AI assistant JSON plan: {err}"));
        }
    } else if trimmed.starts_with('{') || trimmed.contains("```json") {
        return Err("Malformed or incomplete AI assistant JSON plan.".to_owned());
    }
    Ok(PlannerTurn { message: trimmed.to_owned(), inspect_slides: Vec::new(), commands: Vec::new(), done: true })
}

fn has_recognized_planner_field(raw_json: &str) -> bool {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw_json) else {
        return false;
    };
    ["message", "commands", "inspect_slides", "done"].iter().any(|k| obj.contains_key(*k))
}

fn looks_like_planner_json(s: &str) -> bool {
    s.contains("\"commands\"") || s.contains("\"inspect_slides\"") || s.contains("\"message\"")
}

fn extract_json_object(text: &str) -> Option<(&str, bool)> {
    if let Some(start) = text.find("```json") {
        let after = &text[start + 7..];
        if let Some(end) = after.find("```") {
            return Some((after[..end].trim(), true));
        }
        return None;
    }
    let first = text.find('{')?;
    let last = text.rfind('}')?;
    if last > first { Some((&text[first..=last], false)) } else { None }
}
