//! MCP tool definitions (names, descriptions, JSON Schemas) and their implementations on top of a
//! [`Backend`].

use serde_json::{Value, json};

use crate::backend::Backend;
use crate::headless::NEEDS_WINDOW;

/// The result of `tools/call`: MCP content blocks plus the `isError` flag.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(t: impl Into<String>) -> Self {
        Self { content: vec![json!({"type": "text", "text": t.into()})], is_error: false }
    }
    pub fn json(v: &Value) -> Self {
        Self::text(serde_json::to_string_pretty(v).unwrap_or_default())
    }
    pub fn error(t: impl Into<String>) -> Self {
        let mut t = t.into();
        // The engine names its own commands; here the tools that open a presentation are the
        // ones a client calls.
        if t.contains("no presentation open") {
            t.push_str("; here: new_presentation or open_presentation");
        }
        Self { content: vec![json!({"type": "text", "text": t})], is_error: true }
    }
    pub fn image(png_base64: String, info: &Value) -> Self {
        Self {
            content: vec![json!({"type": "image", "data": png_base64, "mimeType": "image/png"}), json!({"type": "text", "text": info.to_string()})],
            is_error: false,
        }
    }
    pub fn to_value(&self) -> Value {
        json!({"content": self.content, "isError": self.is_error})
    }
}

fn num(desc: &str) -> Value {
    json!({"type": "number", "description": desc})
}
fn int(desc: &str) -> Value {
    json!({"type": "integer", "minimum": 0, "description": desc})
}
fn string(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}
fn boolean(desc: &str) -> Value {
    json!({"type": "boolean", "description": desc})
}
fn mods_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "description": "Modifier keys (cmd = Command on macOS / Ctrl elsewhere; alt = Option)", "properties": {"shift": {"type": "boolean"}, "alt": {"type": "boolean"}, "cmd": {"type": "boolean"}}})
}
fn obj(props: Value, required: &[&str]) -> Value {
    let mut o = json!({"type": "object", "properties": props, "additionalProperties": false});
    if !required.is_empty() {
        o["required"] = json!(required);
    }
    o
}
fn tool(name: &str, title: &str, desc: &str, schema: Value, read_only: bool) -> Value {
    json!({"name": name, "title": title, "description": desc, "inputSchema": schema, "annotations": {"title": title, "readOnlyHint": read_only, "openWorldHint": false}})
}

/// The `agent_folders` tool's description: the suite's own words on the desktop.
#[cfg(not(target_arch = "wasm32"))]
const FOLDERS_DESCRIPTION: &str = craft::control::agents::FOLDERS_TOOL_DESCRIPTION;
#[cfg(target_arch = "wasm32")]
const FOLDERS_DESCRIPTION: &str = "Where this session opens and saves files for agents (read_folder, write_folder; null for none).";

const APP_ONLY: &str = " Needs the open DeckCraft window (AI agents on in ArtCraft Launcher › Settings › AI agents).";

pub fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "list_commands",
            "List commands",
            "Every command (id, label, ribbon/menu place, shortcut, parameter summary, whether it is enabled now, what it acts on). Filter by a substring of id or label; brief answers only id and params. Families: slide., section., shape., text., format., insert., table., animation., transition., design., arrange., edit., file.",
            obj(
                json!({"filter": string("Substring of the id or label, e.g. `format.` or `slide`"), "brief": boolean("Only id and params (default false)")}),
                &[],
            ),
            true,
        ),
        tool(
            "run_command",
            "Run a command",
            "Run any command by id with JSON parameters. This is how everything is done: slide.new, shape.insert, text.set, format.bold, shape.fill, design.theme, transition.set, animation.add, table.merge, edit.undo… A tool name (add_shape, go_to_slide…) works here too, with the tool's arguments as params.",
            obj(
                json!({"command": string("Command id from list_commands"), "params": {"type": "object", "description": "Parameters (see the command's params summary)"}}),
                &["command"],
            ),
            false,
        ),
        tool(
            "batch",
            "Run several commands",
            "Run commands in order; stops at the first error unless keepGoing. Returns each result. Items may name a tool (add_shape, add_text_box, go_to_slide…) instead of a command, with the tool's arguments as params; a tool that answers an image (render_slide) is refused here: call it on its own. An item with `as: \"box\"` can be referred to by a later item's params as \"$box\" (its id), so insert, connect and animate fit in one batch; write \"$$box\" for the literal text \"$box\".",
            obj(
                json!({"commands": {"type": "array", "items": obj(json!({"command": string("id"), "params": {"type": "object"}, "as": string("Name for this item's answer, for \"$name\" in later params")}), &["command"])}, "keepGoing": boolean("Continue after errors")}),
                &["commands"],
            ),
            false,
        ),
        tool(
            "new_presentation",
            "New presentation",
            "Start a new presentation (one title slide). Optional theme: DeckCraft, Harbor, Ember, Meadow, Nocturne, Paper, Coral Reef, Slate.",
            obj(json!({"theme": string("Theme name"), "blank": boolean("No first slide")}), &[]),
            false,
        ),
        tool(
            "open_presentation",
            "Open presentation",
            "Open a .deckcraft or .pptx file by path. A file that is already open is shown with its unsaved edits (alreadyOpen: true).",
            obj(json!({"path": string("File path")}), &["path"]),
            false,
        ),
        tool(
            "list_presentations",
            "List presentations",
            "List the open presentations: index, title, path (null when the document has no file), dirty, active.",
            obj(json!({}), &[]),
            true,
        ),
        tool(
            "save_presentation",
            "Save presentation",
            "Save the active editable presentation (.deckcraft, .pptx, .potx or .ppsx by extension). Use export for PDF, outlines and other copies.",
            obj(json!({"path": string("File path (optional when it was opened from a file)")}), &[]),
            false,
        ),
        tool(
            "export",
            "Export",
            "Export slides: png/jpeg (one slide by `index` (or `slide`), or all with all:true: one file per slide, numbered from 1, the displayed slide number: d.png → d1.png, d2.png…; the answer's `indices` are the 0-based slide of each file), pptx, deckcraft, outline text (outline, or txt with CRLF), pdf (slides, notes pages or handouts), or an animated gif of the deck (one frame per slide).",
            obj(
                json!({
                    "path": string("Output path"),
                    "format": {"type": "string", "enum": ["png", "jpeg", "pptx", "deckcraft", "outline", "txt", "rtf", "pdf", "gif"], "description": "Output format (default: from the path's extension)"},
                    "slide": int("Slide index for images (`index` is the same)"),
                    "index": int("Slide index for images (the same as `slide`)"),
                    "all": boolean("All slides (images): one file per slide, numbered from 1 (the displayed slide number), while `slide` is a 0-based index"),
                    "scale": num("Pixels per point for images (default 2)"),
                    "layout": {"type": "string", "enum": ["slides", "notes", "handouts"], "description": "PDF page layout (default slides)"},
                    "perPage": {"type": "integer", "description": "PDF handouts: slides per page (1, 2, 3, 4, 6 or 9; default 6)"},
                    "dpi": num("PDF: raster resolution of slide artwork, 36-600 (default 200)"),
                    "slides": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "PDF and GIF: slide indices to export, in order (default all)"},
                    "includeHidden": boolean("PDF and GIF: include hidden slides (default false)"),
                    "textLayer": boolean("PDF: invisible text layer for search, select and copy (default true)"),
                    "frame": boolean("PDF notes/handouts: thin frame around each slide (default true)"),
                    "paper": {"type": "string", "enum": ["letter", "a4", "legal", "a3"], "description": "PDF notes/handouts: paper size (default letter)"},
                    "orientation": {"type": "string", "enum": ["portrait", "landscape"], "description": "PDF notes/handouts: page orientation (default portrait)"},
                    "width": {
                        "oneOf": [
                            {"type": "integer", "minimum": 16, "maximum": 3840},
                            {"type": "string", "enum": ["small", "medium", "large", "extraLarge"]}
                        ],
                        "description": "GIF: frame width in pixels, or a size: small 640, medium 960 (default), large 1280, extraLarge 1920; the height follows the slide's shape"
                    },
                    "secondsPerSlide": {"type": "number", "minimum": 0.1, "maximum": 600, "description": "GIF: seconds each slide shows (default 5)"},
                    "loop": boolean("GIF: loop forever (true, default) or play once (false)")
                }),
                &["path"],
            ),
            false,
        ),
        tool(
            "inspect_document",
            "Inspect presentation",
            "Slides (index, id, title, layout, shape count, transition, animations, notes), sections, theme, layouts, media and the selection.",
            obj(json!({}), &[]),
            true,
        ),
        tool(
            "inspect_slide",
            "Inspect slide",
            "One slide (`index`, or `slide`): its shapes with ids, kinds, boxes [x,y,w,h], placeholder types, text, fills, tables, charts, and when present textColor (a scheme colour as its slot name, else hex), line {color, width}, a connector's from/to {id, site} and links [{text, url|slide}]; plus background, transition, notes, and animations as a summary {count, clickSteps} (animations: true for the full list, as run_command animation.get gives it with each one's click step).",
            obj(
                json!({"index": int("Slide index (or `slide`; default: current)"), "slide": int("The same as `index`"), "animations": boolean("Embed the full animation list instead of the {count, clickSteps} summary (default false)")}),
                &[],
            ),
            true,
        ),
        tool(
            "render_slide",
            "Render slide",
            "Render a slide (`index`, or `slide`) to a PNG image and return it, to check your work visually.",
            obj(
                json!({"index": int("Slide index (or `slide`; default: current)"), "slide": int("The same as `index`"), "scale": num("Pixels per point (default 1 = 960×540 for 16:9)"), "edit": boolean("Show placeholder prompts like the editor")}),
                &[],
            ),
            true,
        ),
        tool(
            "add_slide",
            "Add slide",
            "Insert a slide after the current one with a layout (title, titleAndContent, sectionHeader, twoContent, comparison, titleOnly, blank, contentWithCaption, pictureWithCaption) and optional title/body text (body: one paragraph per line, leading tabs indent).",
            obj(json!({"layout": string("Layout name or kind"), "title": string("Title text"), "body": string("Body text")}), &[]),
            false,
        ),
        tool(
            "go_to_slide",
            "Go to slide",
            "Make a slide current (shape commands act on the current slide).",
            obj(json!({"index": int("Slide index")}), &["index"]),
            false,
        ),
        tool(
            "add_shape",
            "Add shape",
            "Insert a preset shape (rect, roundRect, ellipse, triangle, diamond, rightArrow, chevron, star5, heart, cloud, wedgeRectCallout, line, straightConnector1… see shape.presets) at x,y with size w×h, with optional text and fill colour (#RRGGBB or accent1..6).",
            obj(
                json!({"preset": string("Preset name"), "x": num("Left (pt)"), "y": num("Top (pt)"), "w": num("Width (pt)"), "h": num("Height (pt)"), "text": string("Text inside"), "fill": string("Fill colour"), "line": string("Outline colour or `none`")}),
                &["preset", "x", "y", "w", "h"],
            ),
            false,
        ),
        tool(
            "add_text_box",
            "Add text box",
            "Insert a text box. Height grows to fit the text.",
            obj(
                json!({"x": num("Left (pt)"), "y": num("Top (pt)"), "w": num("Width (pt)"), "h": num("Height (pt)"), "text": string("Text (one paragraph per line)"), "size": num("Font size (pt)"), "color": string("Text colour"), "align": string("left|center|right|justify")}),
                &["x", "y", "w", "text"],
            ),
            false,
        ),
        tool(
            "set_text",
            "Set text",
            "Replace a shape's text (keeps its first run's formatting), or one table cell's with `cell`. Leading tabs set bullet levels.",
            obj(
                json!({"id": int("Shape id (from inspect_slide)"), "text": string("New text"), "cell": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "Table cell [row, col], 0-based, when id is a table"}}),
                &["id", "text"],
            ),
            false,
        ),
        tool(
            "insert_picture",
            "Insert picture",
            "Insert a picture from a file path or base64 data, optionally at a box (x, y, w and h together; none for the default placement).",
            obj(
                json!({"path": string("Image file path"), "data": string("Base64 image data (instead of path)"), "name": string("File name for data"), "x": num("Left"), "y": num("Top"), "w": num("Width"), "h": num("Height")}),
                &[],
            ),
            false,
        ),
        tool(
            "insert_table",
            "Insert table",
            "Insert a table with rows×cols and optional cell text (data: rows of strings), optionally at a box (x, y, w and h together; none for the default placement).",
            obj(
                json!({"rows": int("Rows"), "cols": int("Columns"), "data": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}}, "x": num("Left"), "y": num("Top"), "w": num("Width"), "h": num("Height")}),
                &["rows", "cols"],
            ),
            false,
        ),
        tool(
            "insert_chart",
            "Insert chart",
            "Insert a chart (column, bar, line, pie, doughnut, area, scatter, stackedColumn…) with categories and series, optionally at a box.",
            obj(
                json!({"type": string("Chart type"), "title": string("Chart title"), "categories": {"type": "array", "items": {"type": "string"}}, "series": {"type": "array", "items": obj(json!({"name": string("Series name"), "values": {"type": "array", "items": {"type": "number"}}}), &["values"])}, "x": num("Left"), "y": num("Top"), "w": num("Width"), "h": num("Height")}),
                &[],
            ),
            false,
        ),
        tool(
            "select",
            "Select shapes",
            "Select shapes by id (formatting commands then act on them).",
            obj(json!({"ids": {"type": "array", "items": {"type": "integer"}}}), &["ids"]),
            false,
        ),
        tool(
            "pointer",
            "Pointer gesture",
            "Drive the active tool with pointer events in slide points (origin top-left, y down; 960×540 for 16:9): down/drag/up/move/doubleclick/contextclick, exactly like the mouse (draws, moves, resizes, rotates, places the caret; contextclick selects like a right click). Answers `selected: [{id, rect}]`, the selection's boxes after the gesture, so no inspect is needed after a drag.",
            obj(
                json!({"events": {"type": "array", "items": obj(json!({"kind": string("down|drag|up|move|doubleclick|tripleclick|contextclick"), "x": num("x (pt)"), "y": num("y (pt)"), "mods": mods_schema()}), &["kind", "x", "y"])}, "mods": mods_schema()}),
                &["events"],
            ),
            false,
        ),
        tool(
            "select_tool",
            "Select tool",
            "Pick the pointer tool: select, textBox, shape (with preset), pen, highlighter, eraser — or a preset name.",
            obj(json!({"tool": string("Tool name"), "preset": string("Shape preset for the shape tool")}), &["tool"]),
            false,
        ),
        tool(
            "key",
            "Press key",
            "Press a key as on the keyboard: text editing keys (arrows, Backspace, Enter, Tab), nudges (with shapes selected, an arrow key moves them 6 pt, alt+arrow 1 pt; the answer carries `selected: [{id, rect}]`, the moved boxes), and shortcuts (cmd+B…).",
            obj(json!({"key": string("Key name or character"), "mods": mods_schema()}), &["key"]),
            false,
        ),
        tool(
            "type_text",
            "Type text",
            "Type text into the text being edited (or into the selected shape).",
            obj(json!({"text": string("Text")}), &["text"]),
            false,
        ),
        tool(
            "screenshot",
            "Screenshot",
            &format!(
                "Screenshot of the whole DeckCraft window (UI included), as image content; with `path` the PNG is written there and the answer is text {{path, width, height}}, for a client that cannot read images.{APP_ONLY}"
            ),
            obj(json!({"path": string("Write the PNG to this file and answer {path, width, height} as text")}), &[]),
            // With `path` it writes a file, so it is not read-only (like export).
            false,
        ),
        tool(
            "call_app",
            "Call app method",
            &format!("Call any control-channel method (ui.click, ui.set, ui.dialog.*, ui.inspect…).{APP_ONLY}"),
            obj(json!({"method": string("Method"), "params": {"type": "object"}}), &["method"]),
            false,
        ),
        tool("agent_folders", "Agent folders", FOLDERS_DESCRIPTION, obj(json!({}), &[]), true),
    ]
}

fn exec(b: &mut dyn Backend, cmd: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": cmd, "params": params}))
}

/// A tool name where `run_command` and `batch` take a command id runs that tool, so add_shape,
/// add_text_box or go_to_slide can sit in a batch beside commands (#298).
fn is_tool(id: &str) -> bool {
    tool_definitions().iter().any(|t| t["name"] == id)
}

/// Replaces every `"$name"` string in a batch item's params with the answer of the earlier item
/// named `as: "name"` (its `id`, else the whole answer). A `$` followed by an identifier that
/// names no earlier item is an error, so a typo is not sent on as text; `$$` before such a name
/// escapes it (`"$$revenue"` is the text `$revenue`). Any other string, `"$$"` or `"$$5 off"`
/// included, is sent as it is.
/// A batch item name `$name` can refer to: letters, digits and `_`, not starting with a digit.
fn is_ref_name(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !key.starts_with(|c: char| c.is_ascii_digit())
}

fn substitute(v: &mut Value, named: &std::collections::HashMap<String, Value>) -> Result<(), String> {
    match v {
        Value::String(s) => {
            if let Some(rest) = s.strip_prefix("$$").filter(|r| is_ref_name(r)) {
                *s = format!("${rest}");
            } else if let Some(key) = s.strip_prefix('$')
                && is_ref_name(key)
            {
                match named.get(key) {
                    Some(r) => *v = r.clone(),
                    None => return Err(format!("`${key}` names no earlier item of this batch (give an item `\"as\": \"{key}\"` before it)")),
                }
            }
        }
        Value::Array(a) => {
            for x in a {
                substitute(x, named)?;
            }
        }
        Value::Object(o) => {
            for x in o.values_mut() {
                substitute(x, named)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// [`substitute`] for one batch item. A nested batch (named directly or through `run_command`) is a
/// scope of its own: its `commands` are left as they are, for the inner batch to resolve against
/// its own names, so a name declared inside it is found and a `$$name` is unescaped once.
fn substitute_item(id: &str, params: &mut Value, named: &std::collections::HashMap<String, Value>) -> Result<(), String> {
    match id {
        "batch" => {
            let inner = params.as_object_mut().and_then(|o| o.remove("commands"));
            let r = substitute(params, named);
            if let (Some(inner), Some(o)) = (inner, params.as_object_mut()) {
                o.insert("commands".into(), inner);
            }
            r
        }
        "run_command" => {
            let Some(o) = params.as_object_mut() else { return substitute(params, named) };
            let inner_id = o.get("command").and_then(Value::as_str).unwrap_or("").to_string();
            let mut inner = o.remove("params");
            let mut r = Ok(());
            if let Some(p) = inner.as_mut() {
                r = substitute_item(&inner_id, p, named);
            }
            let r = r.and_then(|()| substitute(params, named));
            if let (Some(p), Some(o)) = (inner, params.as_object_mut()) {
                o.insert("params".into(), p);
            }
            r
        }
        _ => substitute(params, named),
    }
}

/// A command id or a tool name, run either way, as a command's answer. A batch answers text, so a
/// tool that answers an image (render_slide, screenshot without `path`) is refused rather than
/// reported ok with the image dropped.
fn run_either(b: &mut dyn Backend, id: &str, params: Value) -> Result<Value, String> {
    if !is_tool(id) {
        return exec(b, id, params);
    }
    let r = call_tool(b, id, &params);
    if r.content.iter().any(|c| c.get("type").and_then(Value::as_str) == Some("image")) {
        return Err(format!("`{id}` answers an image, which a batch cannot carry (it answers one text array): call {id} on its own"));
    }
    let text = r.content.iter().filter_map(|c| c.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n");
    if r.is_error { Err(text) } else { Ok(serde_json::from_str(&text).unwrap_or(Value::String(text))) }
}

fn f(a: &Value, k: &str) -> Option<f64> {
    a.get(k).and_then(Value::as_f64)
}

/// The tool's `x`, `y`, `w`, `h` as the command's `rect`; the four keys themselves are taken out,
/// because the command refuses keys it doesn't take. Some of the four but not all (or one that is
/// not a finite number) is refused, not dropped for the default placement; none keeps it.
fn with_rect(a: &Value) -> Result<Value, String> {
    const KEYS: [&str; 4] = ["x", "y", "w", "h"];
    let given: Vec<&str> = KEYS.into_iter().filter(|k| a.get(k).is_some_and(|v| !v.is_null())).collect();
    let nums: Vec<f64> = KEYS.into_iter().filter_map(|k| f(a, k)).filter(|v| v.is_finite()).collect();
    let mut p = a.clone();
    let Some(o) = p.as_object_mut() else { return Ok(p) };
    for k in KEYS {
        o.remove(k);
    }
    if given.is_empty() {
        return Ok(p);
    }
    match nums.as_slice() {
        [x, y, w, h] => {
            o.insert("rect".into(), json!([x, y, w, h]));
            Ok(p)
        }
        _ => Err(format!(
            "x, y, w and h go together: give all four or none (got {}, as finite numbers in points); with none the shape takes the default placement",
            given.join(", ")
        )),
    }
}

/// `index` and `slide` name the same slide on every slide-taking tool: whichever the agent wrote
/// is renamed to the key the engine takes (`to`). Both given with different values is a
/// contradiction and is refused rather than one being picked.
fn slide_alias(tool: &str, a: &Value, to: &str) -> Result<Value, String> {
    let from = if to == "index" { "slide" } else { "index" };
    let mut p = a.clone();
    if let Some(o) = p.as_object_mut()
        && let Some(v) = o.remove(from)
    {
        match o.get(to) {
            Some(other) if *other != v => {
                // `other` is the value under `to`, `v` the one under `from`.
                let (index, slide) = if to == "index" { (other, &v) } else { (&v, other) };
                return Err(format!("{tool}: `index` ({index}) and `slide` ({slide}) name different slides; give one"));
            }
            _ => {
                o.insert(to.to_string(), v);
            }
        }
    }
    Ok(p)
}

/// A `key` or `pointer` answer with `selected: [{id, rect}]`, the selection's boxes after the
/// action: the engine answers it itself for a nudge or a gesture; an app whose answer lacks it
/// (an older build) gets one follow-up `edit.selection`, so the agent still spends one call.
fn with_selected(b: &mut dyn Backend, mut v: Value, want: bool) -> Value {
    if want
        && let Some(o) = v.as_object_mut()
        && !o.contains_key("selected")
        && let Ok(sel) = exec(b, "edit.selection", json!({}))
        && let Some(s) = sel.get("selected")
    {
        o.insert("selected".into(), s.clone());
    }
    v
}

fn wrap(r: Result<Value, String>) -> ToolResult {
    match r {
        Ok(v) => ToolResult::json(&v),
        Err(e) => ToolResult::error(e),
    }
}

/// Keys other than the tool's schema properties are refused, so a misspelled argument does not
/// succeed with the tool's defaults. Keys inside a free object such as `run_command`'s `params`
/// belong to the command and are left for the command to read.
fn unknown_argument_error(name: &str, args: &Value) -> Option<String> {
    let defs = tool_definitions();
    let def = defs.iter().find(|t| t.get("name").and_then(Value::as_str) == Some(name))?;
    let mut allowed: Vec<&str> = def
        .get("inputSchema")
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .map(|p| p.keys().map(String::as_str).collect())
        .unwrap_or_default();
    allowed.sort_unstable();
    let obj = args.as_object()?;
    let mut unknown: Vec<&str> = obj.keys().map(String::as_str).filter(|k| !allowed.contains(k)).collect();
    unknown.sort_unstable();
    let first = unknown.first()?;
    let expected = if allowed.is_empty() { "none".to_string() } else { allowed.join(", ") };
    let (what, list) = if unknown.len() == 1 {
        ("unknown argument", format!("{first:?}"))
    } else {
        ("unknown arguments", unknown.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().join(", "))
    };
    Some(format!("{name}: {what} {list} (expected: {expected})"))
}

pub fn call_tool(b: &mut dyn Backend, name: &str, a: &Value) -> ToolResult {
    let a = if a.is_object() { a.clone() } else { json!({}) };
    if let Some(msg) = unknown_argument_error(name, &a) {
        return ToolResult::error(msg);
    }
    match name {
        "list_commands" => wrap(b.call("engine.commands", json!({})).map(|v| {
            let f = a.get("filter").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let brief = a.get("brief").and_then(Value::as_bool).unwrap_or(false);
            let trim = |c: Value| if brief { json!({"id": c.get("id"), "params": c.get("params")}) } else { c };
            Value::Array(
                v.as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| {
                        f.is_empty()
                            || c.get("id").and_then(Value::as_str).is_some_and(|i| i.to_lowercase().contains(&f))
                            || c.get("label").and_then(Value::as_str).is_some_and(|i| i.to_lowercase().contains(&f))
                    })
                    .map(trim)
                    .collect(),
            )
        })),
        "run_command" => {
            let Some(c) = a.get("command").and_then(Value::as_str) else { return ToolResult::error("missing `command`") };
            let params = a.get("params").cloned().unwrap_or(json!({}));
            if is_tool(c) {
                return call_tool(b, c, &params);
            }
            wrap(exec(b, c, params))
        }
        "batch" => {
            use crate::server::{MAX_BATCH_BYTES, MAX_BATCH_ITEMS};
            let keep = a.get("keepGoing").and_then(Value::as_bool).unwrap_or(false);
            let commands = a.get("commands").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            if commands.len() > MAX_BATCH_ITEMS {
                return ToolResult::error(format!("a batch holds at most {MAX_BATCH_ITEMS} commands"));
            }
            let mut out = vec![];
            let mut used = 0usize;
            let mut named: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
            for c in commands {
                let id = c.get("command").and_then(Value::as_str).unwrap_or("");
                let mut params = c.get("params").cloned().unwrap_or(json!({}));
                // A name that `$name` could never match (a hyphen, a space, a leading digit) is
                // refused where it is declared, not left to fail as text two items later.
                let name_ok = match c.get("as").and_then(Value::as_str) {
                    Some(n) if !is_ref_name(n) => Err(format!(
                        "`as: \"{n}\"` is not a usable name: use letters, digits and `_`, not starting with a digit, so that `${n}` can refer to it"
                    )),
                    _ => Ok(()),
                };
                let run = name_ok.and_then(|()| substitute_item(id, &mut params, &named)).and_then(|()| run_either(b, id, params));
                let (entry, failed) = match run {
                    Ok(v) => {
                        if let Some(name) = c.get("as").and_then(Value::as_str) {
                            named.insert(name.to_string(), v.get("id").cloned().unwrap_or_else(|| v.clone()));
                        }
                        (json!({"command": id, "ok": true, "result": v}), false)
                    }
                    Err(e) => (json!({"command": id, "ok": false, "error": e}), true),
                };
                // What the reply carries: the entry as text, escaped again inside the JSON-RPC reply.
                // Failures count too: with keepGoing, a remote backend's large errors add up.
                used = used.saturating_add(json!(entry.to_string()).to_string().len());
                if used > MAX_BATCH_BYTES {
                    let shown: String = id.chars().take(128).collect();
                    out.push(json!({"command": shown, "ok": false, "error": "the batch's results passed 64 MiB; stopped here"}));
                    return ToolResult { content: vec![json!({"type": "text", "text": Value::Array(out).to_string()})], is_error: true };
                }
                out.push(entry);
                if failed && !keep {
                    return ToolResult { content: vec![json!({"type": "text", "text": Value::Array(out).to_string()})], is_error: true };
                }
            }
            // The reply is pretty-printed, which is longer than the compact entries counted above.
            let reply = ToolResult::json(&Value::Array(out));
            let text = reply.content[0]["text"].as_str().unwrap_or_default();
            if json!(text).to_string().len() > MAX_BATCH_BYTES {
                return ToolResult::error("the batch's results passed 64 MiB; nothing is returned");
            }
            reply
        }
        "new_presentation" => wrap(exec(b, "file.new", a)),
        "open_presentation" => wrap(exec(b, "file.open", a)),
        "list_presentations" => wrap(exec(b, "file.list", json!({}))),
        "save_presentation" => wrap(exec(b, "file.save", a)),
        "export" => wrap(slide_alias(name, &a, "slide").and_then(|p| exec(b, "file.export", p))),
        "inspect_document" => wrap(b.call("document.inspect", json!({}))),
        "inspect_slide" => wrap(slide_alias(name, &a, "index").and_then(|p| exec(b, "slide.inspect", p))),
        "render_slide" => match slide_alias(name, &a, "slide").and_then(|p| b.call("ui.render", p)) {
            Ok(v) => match v.get("png").and_then(Value::as_str) {
                Some(png) => {
                    ToolResult::image(png.to_string(), &json!({"width": v.get("width"), "height": v.get("height"), "slide": v.get("slide")}))
                }
                None => ToolResult::json(&v),
            },
            Err(e) => ToolResult::error(e),
        },
        "add_slide" => wrap(exec(b, "slide.new", a)),
        "go_to_slide" => wrap(exec(b, "slide.go", a)),
        "add_shape" => {
            let r = exec(
                b,
                "shape.insert",
                json!({"preset": a.get("preset"), "rect": [f(&a, "x"), f(&a, "y"), f(&a, "w"), f(&a, "h")], "text": a.get("text")}),
            );
            let Ok(v) = r else { return wrap(r) };
            let id = v.get("id").cloned().unwrap_or_default();
            if let Some(c) = a.get("fill").filter(|c| c.is_string())
                && let Err(e) = exec(b, "shape.fill", json!({"id": id, "color": c}))
            {
                return ToolResult::error(e);
            }
            if let Some(c) = a.get("line").and_then(Value::as_str) {
                let p = if c == "none" { json!({"id": id, "none": true}) } else { json!({"id": id, "color": c}) };
                if let Err(e) = exec(b, "shape.line", p) {
                    return ToolResult::error(e);
                }
            }
            ToolResult::json(&v)
        }
        "add_text_box" => {
            let r =
                exec(b, "insert.textBox", json!({"rect": [f(&a, "x"), f(&a, "y"), f(&a, "w"), f(&a, "h").unwrap_or(30.0)], "text": a.get("text")}));
            let Ok(v) = r else { return wrap(r) };
            let id = v.get("id").cloned().unwrap_or_default();
            let _ = exec(b, "text.exit", json!({}));
            let _ = exec(b, "edit.select", json!({"ids": [id]}));
            if let Some(s) = f(&a, "size") {
                let _ = exec(b, "format.size", json!({"size": s}));
            }
            if let Some(c) = a.get("color").filter(|c| c.is_string()) {
                let _ = exec(b, "format.color", json!({"color": c}));
            }
            if let Some(al) = a.get("align").and_then(Value::as_str) {
                let _ = exec(b, "format.align", json!({"align": al}));
            }
            ToolResult::json(&v)
        }
        "set_text" => wrap(exec(b, "text.set", a)),
        "insert_picture" => wrap(with_rect(&a).and_then(|p| exec(b, "insert.picture", p))),
        "insert_table" => wrap(with_rect(&a).and_then(|p| exec(b, "insert.table", p))),
        "insert_chart" => wrap(with_rect(&a).and_then(|p| exec(b, "insert.chart", p))),
        "select" => wrap(exec(b, "edit.select", a)),
        "pointer" => wrap(b.call("ui.pointer", a).map(|v| with_selected(b, v, true))),
        "select_tool" => wrap(b.call("ui.tool.select", a)),
        "key" => {
            let mut p = a.get("mods").cloned().filter(Value::is_object).unwrap_or(json!({}));
            p["key"] = a.get("key").cloned().unwrap_or_default();
            let nudge = matches!(
                a.get("key").and_then(Value::as_str).map(str::to_ascii_lowercase).as_deref(),
                Some("arrowleft" | "arrowright" | "arrowup" | "arrowdown" | "left" | "right" | "up" | "down")
            );
            wrap(b.call("engine.key", p).map(|v| with_selected(b, v, nudge)))
        }
        "type_text" => wrap(b.call("engine.text", a)),
        "screenshot" => {
            if !b.has_ui() {
                return ToolResult::error(format!(
                    "screenshot: {NEEDS_WINDOW}. Headless, render_slide shows a slide, and export {{path, format: \"png\", slide}} writes one to a file."
                ));
            }
            // With a path the app writes the file and answers {path, width, height}: text an agent
            // behind a text-only bridge can read (it used to have to guess call_app ui.screenshot).
            let params = match a.get("path").and_then(Value::as_str) {
                Some(path) => json!({"path": path}),
                None => json!({}),
            };
            match b.call("ui.screenshot", params) {
                Ok(v) => match v.get("base64").and_then(Value::as_str) {
                    Some(png) => ToolResult::image(png.to_string(), &json!({"width": v.get("width"), "height": v.get("height")})),
                    None => ToolResult::json(&v),
                },
                Err(e) => ToolResult::error(e),
            }
        }
        "call_app" => {
            let Some(m) = a.get("method").and_then(Value::as_str) else { return ToolResult::error("missing `method`") };
            wrap(b.call(m, a.get("params").cloned().unwrap_or(json!({}))))
        }
        "agent_folders" => wrap(b.call(crate::headless::FOLDERS_METHOD, json!({}))),
        other if deckcraft_engine::find_command(other).is_some() => {
            ToolResult::error(format!("`{other}` is a command, not a tool: run_command {{\"command\": \"{other}\", \"params\": {{…}}}}"))
        }
        other => ToolResult::error(format!("unknown tool `{other}`")),
    }
}
