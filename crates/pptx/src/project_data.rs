//! File-boundary transport for opaque project extensions, not duplicated in content Undo.
use crate::PptxError;
use deckcraft_model::Presentation;

const TAG: &str = "CRAFT.PROJECT.DATA";
const LIMIT: usize = 32 * 1024 * 1024;

pub(crate) fn read(doc: &mut Presentation) -> Result<(), PptxError> {
    if doc.tags.iter().filter(|(name, _)| name == TAG).count() > 1 {
        log::warn!("Duplicate project data tags were kept as ordinary tags.");
        return Ok(());
    }
    if let Some((_, text)) = doc.tags.iter().find(|(name, _)| name == TAG) {
        if text.len() > LIMIT {
            log::warn!("Oversized project data was kept as an ordinary tag.");
            return Ok(());
        }
        match serde_json::from_str(text) {
            Ok(extensions) => doc.extensions = extensions,
            Err(error) => {
                log::warn!("Invalid project data was kept as an ordinary tag (JSON line {}, column {}).", error.line(), error.column());
                return Ok(());
            }
        }
        doc.tags.retain(|(name, _)| name != TAG);
    }
    Ok(())
}

pub(crate) fn write(doc: &Presentation, model: &mut craft_pptx::Presentation) -> Result<(), PptxError> {
    if !doc.extensions.is_empty() {
        let tags = &mut model.tags;
        if tags.len() >= 10_000 {
            return Err(PptxError::Write("project data would exceed the PPTX reader's tag count limit".into()));
        }
        if tags.iter().any(|(name, _)| name == TAG) {
            return Err(PptxError::Write("project data tag is already in use".into()));
        }
        let text = serde_json::to_string(&doc.extensions)
            .map_err(|e| PptxError::Write(e.to_string()))?
            .replace('\u{fffe}', "\\ufffe")
            .replace('\u{ffff}', "\\uffff");
        if text.len() > LIMIT {
            return Err(PptxError::Write("project data exceeds the size limit".into()));
        }
        let pair_cost = std::mem::size_of::<(String, String)>();
        let existing =
            tags.iter().fold(0usize, |n, (name, value)| n.saturating_add(name.len()).saturating_add(value.len()).saturating_add(pair_cost));
        if existing.saturating_add(text.len()).saturating_add(TAG.len()).saturating_add(pair_cost) > crate::MAX_TAG_BYTES {
            return Err(PptxError::Write("project data would exceed the PPTX reader's tag byte limit".into()));
        }
        tags.push((TAG.into(), text));
        check_tag_budgets(model)?;
    }
    Ok(())
}

fn check_tag_budgets(model: &craft_pptx::Presentation) -> Result<(), PptxError> {
    fn charge(tags: &[(String, String)], total: &mut usize) -> Result<(), PptxError> {
        let escaped = |text: &str| {
            text.chars().fold(0usize, |n, c| {
                n.saturating_add(match c {
                    '&' => 5,
                    '"' | '\'' => 6,
                    '<' | '>' => 4,
                    _ => c.len_utf8(),
                })
            })
        };
        let mut xml = 1024usize;
        for (name, value) in tags.iter().take(10_000) {
            *total = total.saturating_add(name.len()).saturating_add(value.len()).saturating_add(std::mem::size_of::<(String, String)>());
            xml = xml.saturating_add(escaped(name)).saturating_add(escaped(value)).saturating_add(64);
        }
        if *total > crate::MAX_TAG_BYTES || xml > craft_pptx::MAX_XML_PART {
            return Err(PptxError::Write("project data would exceed the PPTX reader's total tag or encoded XML budget".into()));
        }
        Ok(())
    }
    let mut total = 0;
    let mut shapes = Vec::new();
    for slide in &model.slides {
        charge(&slide.tags, &mut total)?;
        shapes.extend(slide.shapes.iter().map(|s| (s, 0)));
    }
    for master in &model.masters {
        shapes.extend(master.shapes.iter().map(|s| (s, 0)));
        for layout in &master.layouts {
            shapes.extend(layout.shapes.iter().map(|s| (s, 0)));
        }
    }
    while let Some((shape, depth)) = shapes.pop() {
        charge(&shape.tags, &mut total)?;
        if depth < 32
            && let craft_pptx::ShapeKind::Group { children, .. } = &shape.kind
        {
            shapes.extend(children.iter().map(|s| (s, depth + 1)));
        }
    }
    charge(&model.tags, &mut total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn malformed_optional_metadata_does_not_block_the_presentation() {
        let mut doc = Presentation::default();
        doc.tags.push((TAG.into(), "not JSON".into()));
        let bytes = crate::export(&doc).unwrap();
        let reopened = crate::import(&bytes).unwrap();
        assert!(reopened.extensions.is_empty());
        assert_eq!(reopened.tags, doc.tags);
        doc.tags.push((TAG.into(), "{}".into()));
        read(&mut doc).unwrap();
        assert_eq!(doc.tags.len(), 2);
    }

    #[test]
    fn native_extensions_round_trip_and_deleted_data_is_not_restored_by_kept_parts() {
        let mut doc = Presentation::default();
        let value = Arc::new(serde_json::json!({"draft":"<draft> & Unicode λ\u{fffe}\u{ffff}"}));
        doc.extensions.insert("example.project-data".into(), value.clone());
        let mut reopened = crate::import(&crate::export(&doc).unwrap()).unwrap();
        assert_eq!(reopened.extensions.get("example.project-data"), Some(&value));
        reopened.extensions.clear();
        let cleaned = crate::import(&crate::export(&reopened).unwrap()).unwrap();
        assert!(cleaned.extensions.is_empty());
        assert!(!cleaned.tags.iter().any(|(name, _)| name == TAG));
    }
}
