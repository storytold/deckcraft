use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind, Word};
use deckcraft_model::defaults::SLIDE_SIZES;
use serde_json::json;

// PLAN: assumed deckcraft_engine::cmd::design::SLIDE_SIZE_RANGE re-export (ribbon-w3)
use deckcraft_engine::cmd::design::SLIDE_SIZE_RANGE;

fn oriented(w: f64, h: f64, portrait: bool) -> (f64, f64) {
    if portrait && w > h || !portrait && h > w { (h, w) } else { (w, h) }
}

fn preset_size(label: &str, portrait: bool) -> Option<(f64, f64)> {
    if let Some((_, w, h)) = SLIDE_SIZES.iter().find(|(name, _, _)| *name == label) {
        return Some(oriented(*w, *h, portrait));
    }
    let (_, dimensions) = label.split_once("::")?;
    let (w, h) = dimensions.split_once('x')?;
    Some(oriented(w.parse().ok()?, h.parse().ok()?, portrait))
}

fn follow_size(fields: &mut DialogFields) {
    let (Some(w), Some(h)) = (fields.number("w"), fields.number("h")) else { return };
    let portrait = h > w;
    let selected = fields.text("preset").unwrap_or("custom");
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
    if let Some(size) = preset_size(fields.text("preset").unwrap_or("custom"), fields.text("orient") == Some("portrait")) {
        fields.set("w", size.0);
        fields.set("h", size.1);
        follow_size(fields);
    }
}

fn swap(fields: &mut DialogFields) {
    if let (Some(w), Some(h)) = (fields.number("w"), fields.number("h")) {
        let (w, h) = oriented(w, h, fields.text("orient") == Some("portrait"));
        fields.set("w", w);
        fields.set("h", h);
        follow_size(fields);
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
    follow_size(&mut fields);
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "slideSize", fields, move |fields| {
        let mut options: Vec<_> = SLIDE_SIZES.iter().map(|(label, _, _)| ((*label).to_owned(), Word::plain(label).into())).collect();
        for (name, w, h) in &app.session.prefs.slide_size_presets {
            let key = format!("Saved: {name}::{w}x{h}");
            options.push((key.clone(), Word::plain(format!("Saved: {name}")).into()));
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
            Param::new("savePreset", Word::plain("Save current size as preset:"), ParamKind::text("")),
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
    app.run(
        "design.slideSize",
        json!({"w": fields.number("w"), "h": fields.number("h"), "scale": if fields.bool("max") == Some(true) { "maximize" } else { "ensureFit" }}),
    )?;
    if let Some(name) = fields.text("savePreset").filter(|name| !name.trim().is_empty()) {
        app.save_slide_size_preset(name.to_owned(), fields.number("w").unwrap_or(0.0), fields.number("h").unwrap_or(0.0));
    }
    Ok(())
}
