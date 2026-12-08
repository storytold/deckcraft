//! File-boundary transport for opaque project extensions, not duplicated in content Undo.
use crate::PptxError;
use deckcraft_model::Presentation;

const TAG: &str = "CRAFT.PROJECT.DATA";
const LIMIT: usize = 32 * 1024 * 1024;

pub(crate) fn read(doc: &mut Presentation) -> Result<(), PptxError> {
    if doc.tags.iter().filter(|(name, _)| name == TAG).count() > 1 {
        return Err(PptxError::Xml("duplicate project data tags".into()));
    }
    if let Some((_, text)) = doc.tags.iter().find(|(name, _)| name == TAG) {
        if text.len() > LIMIT {
            return Err(PptxError::Unsupported("project data exceeds the size limit".into()));
        }
        doc.extensions = serde_json::from_str(text).map_err(|e| PptxError::Xml(format!("project data: {e}")))?;
        doc.tags.retain(|(name, _)| name != TAG);
    }
    Ok(())
}

pub(crate) fn write(doc: &Presentation, tags: &mut Vec<(String, String)>) -> Result<(), PptxError> {
    if !doc.extensions.is_empty() {
        if tags.len() >= 10_000 {
            return Err(PptxError::Write("project data would exceed the PPTX reader's tag count limit".into()));
        }
        if tags.iter().any(|(name, _)| name == TAG) {
            return Err(PptxError::Write("project data tag is already in use".into()));
        }
        let text = serde_json::to_string(&doc.extensions).map_err(|e| PptxError::Write(e.to_string()))?;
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn native_extensions_round_trip_and_deleted_data_is_not_restored_by_kept_parts() {
        let mut doc = Presentation::default();
        let value = Arc::new(serde_json::json!({"draft":"<draft> & Unicode λ"}));
        doc.extensions.insert("example.project-data".into(), value.clone());
        let mut reopened = crate::import(&crate::export(&doc).unwrap()).unwrap();
        assert_eq!(reopened.extensions.get("example.project-data"), Some(&value));
        reopened.extensions.clear();
        let cleaned = crate::import(&crate::export(&reopened).unwrap()).unwrap();
        assert!(cleaned.extensions.is_empty());
        assert!(!cleaned.tags.iter().any(|(name, _)| name == TAG));
    }
}
