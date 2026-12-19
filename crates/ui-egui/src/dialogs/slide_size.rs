use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind, Word};
use deckcraft_model::defaults::SLIDE_SIZES;
use serde_json::json;

use deckcraft_engine::cmd::design::SLIDE_SIZE_RANGE;

fn oriented(w: f64, h: f64, portrait: bool) -> (f64, f64) {
    if portrait && w > h || !portrait && h > w { (h, w) } else { (w, h) }
}

fn preset_size(label: &str, portrait: bool) -> Option<(f64, f64)> {
    SLIDE_SIZES.iter().find(|(name, _, _)| *name == label).map(|(_, w, h)| oriented(*w, *h, portrait))
}

fn saved_size(fields: &DialogFields, index: usize) -> Option<(f64, f64)> {
    let width = fields.number(format!("savedPreset{index}Width").as_str())?;
    let height = fields.number(format!("savedPreset{index}Height").as_str())?;
    (SLIDE_SIZE_RANGE.contains(&width) && SLIDE_SIZE_RANGE.contains(&height)).then_some((width, height))
}

fn select_initial_size(fields: &mut DialogFields, saved_count: usize) {
    let (Some(w), Some(h)) = (fields.number("w"), fields.number("h")) else { return };
    let portrait = h > w;
    follow_size(fields);
    if fields.text("preset") != Some("custom") {
        return;
    }
    let mut matching_saved = (0..saved_count).filter(|index| saved_size(fields, *index) == Some((w, h)));
    let Some(index) = matching_saved.next() else {
        return;
    };
    if matching_saved.next().is_none() {
        fields.set("preset", format!("saved:{index}"));
        fields.set("orient", if portrait { "portrait" } else { "landscape" });
    }
}

fn follow_size(fields: &mut DialogFields) {
    let (Some(w), Some(h)) = (fields.number("w"), fields.number("h")) else { return };
    let portrait = h > w;
    let selected = fields.text("preset").unwrap_or("custom");
    if let Some(index) = selected.strip_prefix("saved:").and_then(|index| index.parse::<usize>().ok())
        && saved_size(fields, index) == Some((w, h))
    {
        fields.set("orient", if portrait { "portrait" } else { "landscape" });
        return;
    }
    // Labels can share dimensions; keeping a matching choice preserves the user's selection.
    let preset = if preset_size(selected, portrait) == Some((w, h)) {
        selected.to_owned()
    } else {
        SLIDE_SIZES.iter().find(|(_, pw, ph)| oriented(*pw, *ph, portrait) == (w, h)).map_or("custom", |(label, _, _)| *label).to_owned()
    };
    fields.set("preset", preset);
    fields.set("orient", if portrait { "portrait" } else { "landscape" });
}

fn apply_preset(fields: &mut DialogFields) {
    let selected = fields.text("preset").unwrap_or("custom");
    if let Some(index) = selected.strip_prefix("saved:").and_then(|index| index.parse::<usize>().ok()) {
        if let Some((width, height)) = saved_size(fields, index) {
            fields.set("w", width);
            fields.set("h", height);
            follow_size(fields);
        }
    } else if let Some(size) = preset_size(selected, fields.text("orient") == Some("portrait")) {
        fields.set("w", size.0);
        fields.set("h", size.1);
        follow_size(fields);
    }
}

fn swap(fields: &mut DialogFields) {
    if let (Some(w), Some(h)) = (fields.number("w"), fields.number("h")) {
        let portrait = fields.text("orient") == Some("portrait");
        let (w, h) = oriented(w, h, portrait);
        fields.set("w", w);
        fields.set("h", h);
        let selected = fields.text("preset").unwrap_or("custom");
        if let Some(index) = selected.strip_prefix("saved:").and_then(|index| index.parse::<usize>().ok())
            && saved_size(fields, index).is_some_and(|(saved_w, saved_h)| oriented(saved_w, saved_h, portrait) == (w, h))
        {
            return;
        }
        follow_size(fields);
    }
}

fn validated_save_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(tl!("Enter a name for the saved slide-size preset.").into());
    }
    if name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(tl!("Preset names must be 40 characters or fewer and contain no control characters.").into());
    }
    Ok(name.to_owned())
}

fn validate_preset_capacity(presets: &[(String, f64, f64)], name: &str) -> Result<(), String> {
    let key = deckcraft_engine::slide_size_preset_key(name);
    if presets.iter().any(|(saved, _, _)| deckcraft_engine::slide_size_preset_key(saved) == key) || presets.len() < 100 {
        Ok(())
    } else {
        Err(tl!("The saved slide-size preset limit has been reached.").into())
    }
}

/// Opens Slide Size with exact point dimensions and the preferred display unit.
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, _params: &serde_json::Value) -> HostedParamDialog {
    let size = app.session.active().map_or(deckcraft_model::defaults::WIDE, |st| st.doc.slide_size);
    let (shown, width, height) = match app.session.prefs.units {
        deckcraft_geom::Unit::Inches => (UnitKind::Inches, "Width (in):", "Height (in):"),
        deckcraft_geom::Unit::Centimeters => (UnitKind::Centimetres, "Width (cm):", "Height (cm):"),
        deckcraft_geom::Unit::Points => (UnitKind::Points, "Width (pt):", "Height (pt):"),
        deckcraft_geom::Unit::Pixels => (UnitKind::Pixels, "Width (px):", "Height (px):"),
    };
    let mut fields = DialogFields::new();
    fields.set("w", size.width);
    fields.set("h", size.height);
    let saved_presets = app.session.prefs.slide_size_presets.clone();
    for (index, (_, width, height)) in saved_presets.iter().enumerate() {
        fields.set(format!("savedPreset{index}Width"), *width);
        fields.set(format!("savedPreset{index}Height"), *height);
    }
    select_initial_size(&mut fields, saved_presets.len());
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "slideSize", fields, move |fields| {
        let mut options: Vec<_> = SLIDE_SIZES.iter().map(|(label, _, _)| ((*label).to_owned(), Word::plain(label).into())).collect();
        for (index, (name, _, _)) in saved_presets.iter().enumerate() {
            options.push((format!("saved:{index}"), Label::from(format!("{} {name}", tl!("Saved:")))));
        }
        options.push(("custom".into(), Word::plain("Custom").into()));
        let rows = vec![
            Param::new("preset", Word::plain(tl!("Slides sized for:")), ParamKind::choice(options, Some("custom".into()))).on_change(apply_preset),
            Param::number("w", Word::plain(crate::i18n::t(width)), size.width, 0.01, 2)
                .length(LengthUnits::new(UnitKind::Points, shown, 72.0))
                .bounds(Some(*SLIDE_SIZE_RANGE.start()), Some(*SLIDE_SIZE_RANGE.end()))
                .on_change(follow_size),
            Param::number("h", Word::plain(crate::i18n::t(height)), size.height, 0.01, 2)
                .length(LengthUnits::new(UnitKind::Points, shown, 72.0))
                .bounds(Some(*SLIDE_SIZE_RANGE.start()), Some(*SLIDE_SIZE_RANGE.end()))
                .on_change(follow_size),
            Param::new(
                "orient",
                Word::plain(tl!("Orientation:")),
                ParamKind::radio(
                    vec![("portrait".into(), Word::plain("Portrait").into()), ("landscape".into(), Word::plain("Landscape").into())],
                    None,
                ),
            )
            .options_in_row()
            .on_change(swap),
            Param::new("max", Word::plain(tl!("Maximize content (else ensure fit)")), ParamKind::bool(false)),
            Param::new("savePreset", Word::plain(tl!("Save or update named size preset:")), ParamKind::text("")),
        ];
        ParamDialog::new("slideSize", Word::plain(tl!("Slide Size")), rows)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .values(Bind::bound(fields))
    })
}

/// Applies the accepted point dimensions with the chosen content scaling rule.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let width = fields.number("w").ok_or_else(|| tl!("Enter a valid slide width.").to_owned())?;
    let height = fields.number("h").ok_or_else(|| tl!("Enter a valid slide height.").to_owned())?;
    if !SLIDE_SIZE_RANGE.contains(&width) || !SLIDE_SIZE_RANGE.contains(&height) {
        return Err(tl!("Slide dimensions are outside the supported range.").into());
    }
    let save_name = fields.text("savePreset").map(str::trim).filter(|name| !name.is_empty()).map(validated_save_name).transpose()?;
    if let Some(name) = &save_name {
        validate_preset_capacity(&app.session.prefs.slide_size_presets, name)?;
    }
    app.run("design.slideSize", json!({"w": width, "h": height, "scale": if fields.bool("max") == Some(true) { "maximize" } else { "ensureFit" }}))?;
    if let Some(name) = save_name {
        app.save_slide_size_preset(name, width, height);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_choice_uses_owned_indexed_dimensions_and_preserves_orientation() {
        let mut fields = DialogFields::new();
        fields.set("preset", "saved:0");
        fields.set("orient", "landscape");
        fields.set("savedPreset0Width", 420.0);
        fields.set("savedPreset0Height", 595.0);
        apply_preset(&mut fields);
        assert_eq!((fields.number("w"), fields.number("h")), (Some(420.0), Some(595.0)));
        assert_eq!(fields.text("orient"), Some("portrait"));
        assert_eq!(fields.text("preset"), Some("saved:0"));
        fields.set("w", 500.0);
        follow_size(&mut fields);
        assert_eq!(fields.text("preset"), Some("custom"));
    }

    #[test]
    fn explicit_orientation_toggle_retains_saved_choice_but_dimension_edit_clears_it() {
        let mut fields = DialogFields::new();
        fields.set("preset", "saved:0");
        fields.set("orient", "portrait");
        fields.set("w", 420.0);
        fields.set("h", 595.0);
        fields.set("savedPreset0Width", 420.0);
        fields.set("savedPreset0Height", 595.0);
        fields.set("orient", "landscape");
        swap(&mut fields);
        assert_eq!((fields.number("w"), fields.number("h")), (Some(595.0), Some(420.0)));
        assert_eq!(fields.text("preset"), Some("saved:0"));
        fields.set("w", 600.0);
        follow_size(&mut fields);
        assert_eq!(fields.text("preset"), Some("custom"));
    }

    #[test]
    fn saved_choice_does_not_parse_user_controlled_text_as_dimensions() {
        let mut fields = DialogFields::new();
        fields.set("preset", "saved:0::960x540");
        fields.set("w", 800.0);
        fields.set("h", 600.0);
        apply_preset(&mut fields);
        assert_eq!((fields.number("w"), fields.number("h")), (Some(800.0), Some(600.0)));
    }

    #[test]
    fn stock_and_a5_presets_keep_the_expected_dimensions() {
        assert_eq!(preset_size("A5 Paper (148x210 mm)", false), Some((595.0, 420.0)));
        assert_eq!(preset_size("A5 Paper (148x210 mm)", true), Some((420.0, 595.0)));
    }

    #[test]
    fn initial_selection_uses_a_unique_exact_saved_size() {
        let mut fields = DialogFields::new();
        fields.set("w", 500.0);
        fields.set("h", 700.0);
        fields.set("savedPreset0Width", 500.0);
        fields.set("savedPreset0Height", 700.0);
        select_initial_size(&mut fields, 1);
        assert_eq!(fields.text("preset"), Some("saved:0"));
    }

    #[test]
    fn initial_selection_keeps_custom_for_ambiguous_saved_sizes() {
        let mut fields = DialogFields::new();
        fields.set("w", 500.0);
        fields.set("h", 700.0);
        for index in 0..2 {
            fields.set(format!("savedPreset{index}Width"), 500.0);
            fields.set(format!("savedPreset{index}Height"), 700.0);
        }
        select_initial_size(&mut fields, 2);
        assert_eq!(fields.text("preset"), Some("custom"));
    }

    #[test]
    fn initial_selection_prefers_builtin_over_matching_saved_size() {
        let mut fields = DialogFields::new();
        fields.set("w", 960.0);
        fields.set("h", 540.0);
        fields.set("savedPreset0Width", 960.0);
        fields.set("savedPreset0Height", 540.0);
        select_initial_size(&mut fields, 1);
        assert_eq!(fields.text("preset"), Some("Widescreen (16:9)"));
    }

    #[test]
    fn initial_saved_selection_requires_exact_orientation() {
        let mut fields = DialogFields::new();
        fields.set("w", 700.0);
        fields.set("h", 500.0);
        fields.set("savedPreset0Width", 500.0);
        fields.set("savedPreset0Height", 700.0);
        select_initial_size(&mut fields, 1);
        assert_eq!(fields.text("preset"), Some("custom"));
    }

    #[test]
    fn initial_selection_keeps_custom_when_no_saved_size_matches() {
        let mut fields = DialogFields::new();
        fields.set("w", 500.0);
        fields.set("h", 700.0);
        fields.set("savedPreset0Width", 510.0);
        fields.set("savedPreset0Height", 710.0);
        select_initial_size(&mut fields, 1);
        assert_eq!(fields.text("preset"), Some("custom"));
    }

    #[test]
    fn preset_names_allow_odd_punctuation_and_reject_invalid_limits() {
        assert_eq!(validated_save_name("  Floor :: A / B  ").unwrap(), "Floor :: A / B");
        assert!(validated_save_name(" ").is_err());
        assert!(validated_save_name(&"x".repeat(41)).is_err());
        assert!(validated_save_name("bad\nname").is_err());
    }

    #[test]
    fn same_name_update_remains_available_at_capacity() {
        let presets = (0..100).map(|index| (format!("Preset {index}"), 960.0, 540.0)).collect::<Vec<_>>();
        assert!(validate_preset_capacity(&presets, "preset 12").is_ok());
        assert!(validate_preset_capacity(&presets, "A new preset").is_err());

        let mut presets = presets;
        presets[12] = ("Écran".into(), 960.0, 540.0);
        assert!(validate_preset_capacity(&presets, " écran ").is_ok());
        assert!(validate_preset_capacity(&presets, "Another size").is_err());
    }
}
