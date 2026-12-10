/// Returns the shared font catalogue.
pub fn catalog() -> &'static std::sync::Arc<craft::font_catalog::Catalog> {
    craft::font_catalog::Catalog::global()
}

/// Returns the presentation theme font rows.
pub fn theme_font_rows(app: &crate::SlideApp) -> Vec<craft::font_manager::picker::HostFontRow> {
    use craft::font_manager::picker::HostFontRow;

    let Some(master) = app.session.active().and_then(|state| state.doc.masters.first()) else { return Vec::new() };
    // The key is the family the engine accepts; the role belongs only to its display label.
    [(&master.theme.fonts.major.latin, "Headings"), (&master.theme.fonts.minor.latin, "Body")]
        .into_iter()
        .map(|(family, role)| HostFontRow::face(family.clone(), format!("{family} ({role})"), None))
        .collect()
}

/// Adds the active deck's embedded families under their saved names, never under private aliases.
pub(crate) fn append_document_font_rows(
    doc: Option<&deckcraft_model::Presentation>,
    catalog: &craft::font_catalog::Catalog,
    rows: &mut Vec<craft::font_manager::picker::HostFontRow>,
) {
    use craft::font_manager::picker::{HostFontKind, HostFontRow};

    let Some(doc) = doc else { return };
    for (family, _) in doc.font_aliases.iter() {
        let key = family.trim();
        let same_family = |name: &str| name.trim().eq_ignore_ascii_case(key);
        // Catalog aliases can resolve a different spelling than the picker would commit.
        if !rows.iter().any(|row| matches!(row.kind, HostFontKind::Face(_)) && same_family(&row.key))
            && !catalog.family(key).is_some_and(|name| !name.starts_with('.') && same_family(&name))
        {
            rows.push(HostFontRow::face(family.clone(), family.clone(), None));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use craft::font_catalog::Catalog;
    use deckcraft_model::Presentation;

    use super::append_document_font_rows;

    #[test]
    fn document_font_picker_keeps_catalog_alias_spelling() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fonts/tests/fixtures/legacy-regular.ttf");
        let catalog = Catalog::of_files(vec![file]);
        let declared = "DeckCraft-Legacy";
        assert_eq!(catalog.family(declared).as_deref(), Some("DeckCraft Legacy"));

        let doc = Presentation {
            font_aliases: vec![("DeckCraft Legacy".into(), "private-a".into()), (declared.into(), "private-b".into())].into(),
            ..Presentation::default()
        };
        let mut rows = Vec::new();
        append_document_font_rows(Some(&doc), &catalog, &mut rows);
        assert_eq!(rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(), [declared]);
    }
}
