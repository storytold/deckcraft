/// Returns the shared font catalogue.
pub fn catalog() -> &'static std::sync::Arc<craft::font_catalog::Catalog> {
    craft::font_catalog::Catalog::global()
}

/// What a font pick applies: the typeface to name, and the bold/italic flags to set with it.
/// `None` for a flag leaves the run's own flag alone, as a pick without a style always has.
pub(crate) struct PickedFont {
    pub family: String,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The Windows (legacy) family a non-standard style answers to when the catalogued face names
/// none: the family with the style's weight words, less any italic/oblique word ("Montserrat
/// ExtraBold" for a variable font's ExtraBold Italic instance, as the font database names it).
fn synthesized_family(base: &str, style: &str) -> Option<String> {
    let weight: Vec<&str> = style.split_whitespace().filter(|w| !matches!(norm(w).as_str(), "italic" | "oblique")).collect();
    let weight = weight.join(" ");
    if matches!(norm(&weight).as_str(), "" | "regular" | "normal" | "bold" | "book" | "roman") {
        return None;
    }
    Some(format!("{base} {weight}"))
}

/// Resolves a picker pick to the typeface and flags that render the face it named (#3367).
/// A style row carries only the typographic family and its style ("Vazirmatn" / "Medium"), and a
/// run names its face by one of the four styles the bold/italic flags select, so the standard
/// styles map to the flags and every other weight maps to the face's legacy family ("Vazirmatn
/// Medium"), under which the renderer finds that one face at Regular/Italic. A pick with no
/// style row is the plain family, flags untouched.
pub(crate) fn picked_font(family: &str, style: Option<&str>) -> PickedFont {
    let Some(style) = style.map(str::trim).filter(|s| !s.is_empty()) else {
        return PickedFont { family: family.to_owned(), bold: None, italic: None };
    };
    let (bold, italic) = match norm(style).as_str() {
        // Book/Roman are the regular face under those names (a variable font's default instance
        // is often "Book"), not a weight to synthesize into the family name.
        "regular" | "normal" | "book" | "roman" => (false, false),
        "bold" => (true, false),
        "italic" | "oblique" => (false, true),
        "bolditalic" | "boldoblique" => (true, true),
        "bookitalic" | "bookoblique" | "romanitalic" | "romanoblique" => (false, true),
        _ => {
            // Only a face that actually carries this style may lend its legacy name: `resolve`
            // otherwise falls back to the nearest weight, and applying that face's legacy
            // family would silently pick a different weight than the row the user chose.
            let face = catalog().resolve(family, style).map(|(face, _)| face).filter(|f| {
                let wanted = norm(style);
                wanted == norm(&f.style) || f.legacy_style.as_deref().is_some_and(|ls| norm(ls) == wanted)
            });
            let legacy_style = face.as_ref().and_then(|f| f.legacy_style.as_deref());
            let italic = face.as_ref().is_some_and(|f| f.italic) || ["italic", "oblique"].iter().any(|w| norm(style).contains(*w));
            // The legacy style is the one the renderer asks for under the legacy family, so a
            // Bold legacy style still wants the flag; the weights themselves ride in the name.
            let bold = legacy_style.is_some_and(|s| norm(s).contains("bold"));
            let named = face
                .as_ref()
                .and_then(|f| f.legacy_family.clone().or_else(|| synthesized_family(&f.family, style)))
                .or_else(|| synthesized_family(family, style))
                .unwrap_or_else(|| family.to_owned());
            return PickedFont { family: named, bold: Some(bold), italic: Some(italic) };
        }
    };
    PickedFont { family: family.to_owned(), bold: Some(bold), italic: Some(italic) }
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

#[cfg(test)]
mod tests {
    use super::picked_font;

    fn flags(pick: &super::PickedFont) -> (Option<bool>, Option<bool>) {
        (pick.bold, pick.italic)
    }

    #[test]
    fn a_pick_without_a_style_row_leaves_the_flags_alone() {
        let pick = picked_font("Vazirmatn", None);
        assert_eq!(pick.family, "Vazirmatn");
        assert_eq!(flags(&pick), (None, None));
    }

    #[test]
    fn the_standard_styles_map_to_the_base_family_and_its_flags() {
        // Regular/Bold/Italic/Bold Italic are the only styles a run can name beside its family,
        // so each resets both flags rather than leaving the previous weight's behind.
        for (style, want) in [
            ("Regular", (false, false)),
            ("Book", (false, false)),
            ("Bold", (true, false)),
            ("Italic", (false, true)),
            ("Bold Italic", (true, true)),
            ("Book Italic", (false, true)),
        ] {
            let pick = picked_font("Vazirmatn", Some(style));
            assert_eq!(pick.family, "Vazirmatn", "{style}");
            assert_eq!(flags(&pick), (Some(want.0), Some(want.1)), "{style}");
        }
    }

    #[test]
    fn a_weight_style_names_its_legacy_family_without_bold() {
        // A family no catalogued face answers to still resolves by synthesis, the same name the
        // font database gives a variable font's named instance: the weight rides in the family
        // name and bold stays off so the renderer does not reach for a Bold face instead.
        let pick = picked_font("NoSuchFamily3367", Some("Medium"));
        assert_eq!(pick.family, "NoSuchFamily3367 Medium");
        assert_eq!(flags(&pick), (Some(false), Some(false)));

        let pick = picked_font("NoSuchFamily3367", Some("ExtraBold Italic"));
        assert_eq!(pick.family, "NoSuchFamily3367 ExtraBold");
        assert_eq!(flags(&pick), (Some(false), Some(true)));
    }
}
