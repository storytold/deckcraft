//! Security allowlist and parameter validation for AI-assistant-initiated commands.

use serde_json::{Value, json};

use super::client::AttachmentPayload;

const MAX_TEXT_PARAM_BYTES: usize = 512 * 1024;
const MAX_COORD_ABS: f64 = 100_000.0;

/// Authorization classification for a command requested by an LLM planner turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandPolicy {
    /// Safe in-memory presentation editing/query/navigation command allowed automatically.
    Allowed,
    /// Privileged file-access or external-document command that requires explicit user approval.
    RequiresApproval,
}

/// Validates a planner command ID and its parameters against the assistant allowlist.
pub fn classify_and_validate_command(id: &str, raw_params: &Value, attachments: &[AttachmentPayload]) -> Result<(CommandPolicy, Value), String> {
    let mut params = if raw_params.is_null() {
        json!({})
    } else if raw_params.is_object() {
        raw_params.clone()
    } else {
        return Err(format!("Invalid parameters for `{id}`: expected a JSON object."));
    };

    if is_privileged_approval_command(id) {
        validate_privileged_params(id, &params)?;
        return Ok((CommandPolicy::RequiresApproval, params));
    }

    if !is_allowlisted_command(id) {
        return Err(format!("Command `{id}` is not permitted for the AI assistant."));
    }

    validate_common_params(id, &params)?;
    inject_and_validate_attachments(id, &mut params, attachments)?;

    Ok((CommandPolicy::Allowed, params))
}

/// Privileged commands that touch files on disk and must never run without explicit user approval.
pub fn is_privileged_approval_command(id: &str) -> bool {
    matches!(
        id,
        "file.save" | "file.saveAs" | "file.saveTemplate" | "file.export" | "file.open" | "design.browseTheme" | "review.compare" | "slide.reuse"
    )
}

/// Explicit allowlist of safe presentation-manipulation and inspection commands.
pub fn is_allowlisted_command(id: &str) -> bool {
    matches!(
        id,
        // Document creation & metadata (no arbitrary disk path access)
        "file.new"
            | "file.info"
            | "file.properties"
            | "file.templates"
            // Read-only inspection
            | "document.inspect"
            | "slide.inspect"
            | "slide.actions"
            | "shape.inspect"
            | "text.get"
            | "format.state"
            | "comment.list"
            | "design.themes"
            | "design.variants"
            | "transition.list"
            | "animation.list"
            | "animation.get"
            | "shape.presets"
            | "insert.icons"
            | "guide.list"
            | "font.used"
            | "picture.styles"
            | "picture.recolors"
            | "slide.colorAt"
            // Slides & sections
            | "slide.new"
            | "slide.duplicate"
            | "slide.delete"
            | "slide.move"
            | "slide.go"
            | "slide.next"
            | "slide.previous"
            | "slide.first"
            | "slide.last"
            | "slide.selectRange"
            | "slide.selectSlides"
            | "slide.hide"
            | "slide.layout"
            | "slide.reset"
            | "slide.notes"
            | "slide.rename"
            | "slide.fromOutline"
            | "section.add"
            | "section.rename"
            | "section.remove"
            | "section.removeAll"
            | "section.move"
            // Themes, backgrounds & ideas
            | "design.theme"
            | "design.variant"
            | "design.colors"
            | "design.fonts"
            | "design.effects"
            | "design.background"
            | "design.hideBackgroundGraphics"
            | "design.headerFooter"
            | "design.slideSize"
            | "design.ideas"
            | "design.applyIdea"
            // Master / layout editing
            | "view.slideMaster"
            | "view.closeMaster"
            | "view.handoutMaster"
            | "view.notesMaster"
            | "master.insertLayout"
            | "master.renameLayout"
            | "master.deleteLayout"
            | "master.preserve"
            | "master.insertPlaceholder"
            | "master.placeholders"
            | "handout.placeholders"
            | "notes.placeholders"
            // Selection & clipboard-text editing
            | "edit.select"
            | "edit.selectAll"
            | "edit.deselect"
            | "edit.duplicate"
            | "edit.delete"
            | "edit.cut"
            | "edit.copy"
            | "edit.paste"
            | "edit.pasteSpecial"
            | "edit.pasteText"
            | "selection.select"
            | "selection.showAll"
            | "selection.hideAll"
            // Insert objects, tables, charts, diagrams & links
            | "insert.textBox"
            | "insert.table"
            | "insert.chart"
            | "insert.smartArt"
            | "insert.wordArt"
            | "insert.symbol"
            | "insert.slideNumber"
            | "insert.dateTime"
            | "insert.icon"
            | "insert.zoom"
            | "insert.actionButton"
            | "insert.hyperlink"
            | "insert.picture"
            | "chart.data"
            | "chart.options"
            | "chart.type"
            | "shape.insert"
            | "shape.freeform"
            | "shape.connect"
            | "shape.action"
            // Diagrams
            | "smartArt.addNode"
            | "smartArt.removeNode"
            | "smartArt.promote"
            | "smartArt.demote"
            | "smartArt.layout"
            | "smartArt.style"
            | "smartArt.colors"
            | "smartArt.nodes"
            | "smartArt.setNodes"
            | "smartArt.fromText"
            | "smartArt.toText"
            | "smartArt.toShapes"
            // Shape geometry, style & points
            | "shape.fill"
            | "shape.line"
            | "shape.effects"
            | "shape.quickStyle"
            | "shape.setBounds"
            | "shape.move"
            | "shape.resize"
            | "shape.rotate"
            | "shape.flip"
            | "shape.adjust"
            | "shape.change"
            | "shape.rename"
            | "shape.visible"
            | "shape.lock"
            | "shape.altText"
            | "shape.smoothCorners"
            | "shape.merge"
            | "shape.points"
            | "shape.addPoint"
            | "shape.movePoint"
            | "shape.deletePoint"
            | "shape.deleteSegment"
            | "shape.openPath"
            | "shape.closePath"
            | "shape.pointType"
            | "shape.segmentType"
            | "shape.moveHandle"
            | "shape.editPoints"
            | "shape.sites"
            | "shape.sizePosition"
            // Arrange & guides
            | "arrange.align"
            | "arrange.distribute"
            | "arrange.bringToFront"
            | "arrange.bringForward"
            | "arrange.sendBackward"
            | "arrange.sendToBack"
            | "arrange.group"
            | "arrange.ungroup"
            | "arrange.regroup"
            | "arrange.reorder"
            | "arrange.rotateLeft"
            | "arrange.rotateRight"
            | "arrange.flipHorizontal"
            | "arrange.flipVertical"
            | "arrange.nudge"
            | "guide.add"
            | "guide.move"
            | "guide.delete"
            | "guide.set"
            // Text & formatting
            | "text.set"
            | "text.edit"
            | "text.exit"
            | "text.insert"
            | "text.delete"
            | "text.select"
            | "text.selectAll"
            | "text.selectWord"
            | "text.selectParagraph"
            | "text.move"
            | "text.find"
            | "text.replace"
            | "font.replace"
            | "format.bold"
            | "format.italic"
            | "format.underline"
            | "format.strikethrough"
            | "format.superscript"
            | "format.subscript"
            | "format.size"
            | "format.grow"
            | "format.shrink"
            | "format.color"
            | "format.highlight"
            | "format.caps"
            | "format.case"
            | "format.clear"
            | "format.textShadow"
            | "format.textOutline"
            | "format.textTransparency"
            | "format.textWarp"
            | "format.font"
            | "format.align"
            | "format.alignLeft"
            | "format.alignCenter"
            | "format.alignRight"
            | "format.justify"
            | "format.indent"
            | "format.outdent"
            | "format.bullets"
            | "format.numbering"
            | "format.lineSpacing"
            | "format.spacing"
            | "format.margins"
            | "format.columns"
            | "format.anchor"
            | "format.autofit"
            | "format.wrap"
            | "format.paragraph"
            | "format.direction"
            | "format.rtl"
            | "format.ruler"
            | "format.tabs"
            | "format.language"
            | "format.languageAll"
            | "format.painter"
            | "format.painterApply"
            // Tables
            | "table.insertRowAbove"
            | "table.insertRowBelow"
            | "table.insertColumnLeft"
            | "table.insertColumnRight"
            | "table.deleteRow"
            | "table.deleteColumn"
            | "table.merge"
            | "table.split"
            | "table.style"
            | "table.options"
            | "table.borders"
            | "table.cellAlign"
            | "table.cellFill"
            | "table.cellMargins"
            | "table.columnWidth"
            | "table.rowHeight"
            | "table.distributeRows"
            | "table.distributeColumns"
            | "table.selectCells"
            | "table.drawLine"
            | "table.eraseLine"
            // Picture styling (in-memory only)
            | "picture.style"
            | "picture.recolor"
            | "picture.crop"
            | "picture.adjust"
            | "picture.reset"
            | "picture.transparentColor"
            | "picture.artisticEffect"
            | "picture.removeBackground"
            | "picture.compress"
            // Transitions & animations
            | "transition.set"
            | "transition.options"
            | "transition.timing"
            | "transition.applyAll"
            | "transition.sound"
            | "animation.add"
            | "animation.set"
            | "animation.remove"
            | "animation.move"
            | "animation.clear"
            | "animation.options"
            | "animation.timing"
            | "animation.painter"
            | "animation.painterApply"
            // Comments
            | "comment.add"
            | "comment.reply"
            | "comment.delete"
            | "comment.resolve"
            | "comment.next"
            | "comment.prev"
    )
}

fn validate_privileged_params(id: &str, params: &Value) -> Result<(), String> {
    let Some(obj) = params.as_object() else {
        return Err(format!("Invalid parameters for `{id}`: expected a JSON object."));
    };
    if let Some(v) = obj.get("path")
        && v.as_str().is_none_or(|s| s.trim().is_empty())
    {
        return Err(format!("Command `{id}` received an invalid `path` parameter."));
    }
    Ok(())
}

fn validate_common_params(id: &str, params: &Value) -> Result<(), String> {
    let Some(obj) = params.as_object() else {
        return Err(format!("Invalid parameters for `{id}`."));
    };

    // Motion path commands legitimately use `path` for [[x, y], ...] coordinates or OOXML path strings.
    let uses_motion_path = matches!(id, "animation.add" | "animation.set" | "animation.options");
    if !uses_motion_path && (obj.contains_key("path") || obj.contains_key("file") || obj.contains_key("filePath")) {
        return Err(format!("Command `{id}` cannot pass filesystem paths directly."));
    }

    if id == "file.new" {
        for key in obj.keys() {
            if !matches!(key.as_str(), "theme" | "template" | "size" | "blank") {
                return Err(format!("Unexpected parameter `{key}` for `file.new`."));
            }
        }
    }

    if matches!(id, "insert.picture" | "shape.fill" | "transition.sound" | "design.background")
        && (obj.contains_key("data") || obj.contains_key("picture"))
    {
        return Err(format!("Command `{id}` may only receive binary image data from a user attachment (`attach_index`)."));
    }

    if let Some(rect) = obj.get("rect") {
        let arr = rect.as_array().ok_or_else(|| format!("`{id}.rect` must be [x, y, w, h]."))?;
        if arr.len() != 4 || arr.iter().any(|v| v.as_f64().is_none_or(|n| !n.is_finite() || n.abs() > MAX_COORD_ABS)) {
            return Err(format!("`{id}.rect` must contain 4 finite coordinate numbers."));
        }
    }

    for idx_key in ["index", "at", "from", "to", "slide"] {
        if let Some(v) = obj.get(idx_key)
            && !v.is_null()
        {
            if idx_key == "at" && matches!(id, "text.selectWord" | "text.selectParagraph" | "text.edit") {
                let valid_pair = v.as_array().is_some_and(|arr| arr.len() == 2 && arr.iter().all(|n| n.as_u64().is_some()));
                if !valid_pair {
                    return Err(format!("`{id}.at` must be [paragraph, character] non-negative integers."));
                }
            } else if !(id == "transition.sound" && idx_key == "index" && v.is_u64()) && v.as_u64().is_none() {
                return Err(format!("`{id}.{idx_key}` must be a non-negative integer."));
            }
        }
    }

    if matches!(id, "insert.hyperlink" | "shape.action")
        && let Some(raw_url) = obj.get("url").and_then(Value::as_str)
    {
        let low = raw_url.trim().to_ascii_lowercase();
        if !(low.starts_with("https://") || low.starts_with("http://") || low.starts_with("mailto:")) {
            return Err(format!("`{id}.url` only allows http://, https://, or mailto: URLs."));
        }
    }

    for (k, v) in obj {
        if let Some(s) = v.as_str()
            && s.len() > MAX_TEXT_PARAM_BYTES
        {
            return Err(format!("`{id}.{k}` exceeds maximum allowed parameter length."));
        }
    }

    Ok(())
}

fn inject_and_validate_attachments(id: &str, params: &mut Value, attachments: &[AttachmentPayload]) -> Result<(), String> {
    let Some(obj) = params.as_object_mut() else {
        return Ok(());
    };
    let Some(raw_idx) = obj.get("attach_index").cloned() else {
        return Ok(());
    };
    if !matches!(id, "insert.picture" | "shape.fill") {
        return Err(format!("`attach_index` is only valid with `insert.picture` or `shape.fill`, not `{id}`."));
    }
    let idx = raw_idx.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| format!("Invalid `attach_index` for `{id}`."))?;
    let att = attachments.get(idx).filter(|a| a.is_image).ok_or_else(|| format!("Attachment index {idx} does not refer to an image attachment."))?;

    obj.remove("attach_index");
    if id == "shape.fill" {
        obj.insert("picture".to_owned(), json!(att.base64_data));
    } else {
        obj.insert("data".to_owned(), json!(att.base64_data));
        obj.entry("name").or_insert_with(|| json!(att.name));
    }
    Ok(())
}
