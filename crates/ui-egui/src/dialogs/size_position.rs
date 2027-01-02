use craft::behavior::Mixed;
use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::text::{LinkMode, LinkedFields, LinkedLayout, follow_ratio};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

// The component, opening bases and percentage companions share Height, Width order.
const DIMENSIONS: [(&str, &str, &str, &str); 2] = [("h", "scaleH", "Height", "Scale Height"), ("w", "scaleW", "Width", "Scale Width")];
const BASE_FIELDS: [&str; 2] = ["baseH", "baseW"];

fn selection_xfrm(app: &SlideApp) -> Option<deckcraft_geom::Xfrm> {
    let st = app.session.active()?;
    let id = *st.selection.shapes.first()?;
    let sh = st.shape(id)?;
    Some(deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh))
}

/// Opens lengths in points with inch views and percentages of the opening dimensions.
pub(crate) fn open(app: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
    let selection = selection_xfrm(app);
    // The ids the launcher named travel with the fields: the commit runs after the dialog
    // closed and must reach the same shapes the dialog showed.
    let ids: Vec<u32> =
        params["ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok())).collect()).unwrap_or_default();
    let number = |key: &str, fallback| params[key].as_f64().filter(|value| value.is_finite()).unwrap_or(fallback);
    let x = number("x", selection.map_or(0.0, |x| x.x));
    let y = number("y", selection.map_or(0.0, |x| x.y));
    let w = number("w", selection.map_or(72.0, |x| x.w));
    let h = number("h", selection.map_or(72.0, |x| x.h));
    let rot = number("rot", selection.map_or(0.0, |x| x.rot));
    let mut fields = DialogFields::from_pairs([("x", x), ("y", y), ("w", w), ("h", h), ("rot", rot), ("scaleH", 100.0), ("scaleW", 100.0)]);
    fields.set("lock", params["lockAspect"].as_bool().unwrap_or(false));
    if !ids.is_empty() {
        fields.set("ids", ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(","));
        if let Some(state) = app.session.active() {
            fields.set("idsDoc", state.uid.to_string());
            fields.set("idsSlide", state.selection.slide.to_string());
        }
    }
    let base = [h, w];
    for (key, value) in BASE_FIELDS.into_iter().zip(base) {
        fields.set(key, value);
    }
    let units = LengthUnits::new(UnitKind::Points, UnitKind::Inches, 72.0);
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "sizePosition", fields, move |fields| {
        let rows = vec![
            Param::number(BASE_FIELDS[0], "", base[0], 1.0, 2).shown(false),
            Param::number(BASE_FIELDS[1], "", base[1], 1.0, 2).shown(false),
            Param::section(tl!("Size")),
            Param::custom("size", tl!("Size"), move |ui, fields, context| {
                let mut sizes = DIMENSIONS.map(|(key, _, _, _)| Mixed::Same(fields.number(key)));
                let mut lock = fields.bool("lock").unwrap_or(false);
                let output = LinkedFields::new("Size", Bind::bound(&mut sizes), Bind::bound(&mut lock))
                    .captions(DIMENSIONS.map(|(_, _, caption, _)| caption))
                    .mode(LinkMode::Ratio)
                    .layout(LinkedLayout::Column)
                    .lengths(units)
                    .scales(base, DIMENSIONS.map(|(_, _, _, caption)| caption.into()))
                    .show(ui);
                context.gesture(&output.events);
                context.gesture(&output.link);
                context.unparsed(output.unparsed);
                if fields.bool("lock") != Some(lock) {
                    fields.set("lock", lock);
                }
                if !output.events.is_empty() {
                    couple(fields, base, sizes);
                }
                output.edit.response
            })
            .companions(["w", "h", "scaleW", "scaleH", "lock"])
            .on_set(set_size_field)
            .full_width(),
            Param::new("rot", "Rotation", ParamKind::angle(rot)),
            Param::section(tl!("Position")),
            Param::read_only_text("origin", "", tl!("From the top-left corner of the slide")).full_width(),
            Param::number("x", "Horizontal", x, 1.0, 2).length(units),
            Param::number("y", "Vertical", y, 1.0, 2).length(units),
        ];
        ParamDialog::command("sizePosition", tl!("Size and Position"), rows).values(Bind::bound(fields))
    })
}

fn couple(fields: &mut DialogFields, base: [f64; 2], sizes: [Mixed<Option<f64>>; 2]) {
    for (i, (key, scale, _, _)) in DIMENSIONS.iter().enumerate() {
        if let Mixed::Same(Some(size)) = sizes[i] {
            fields.set(*key, size);
            fields.set(*scale, if base[i] > 0.0 { size / base[i] * 100.0 } else { 100.0 });
        }
    }
}

fn set_size_field(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if key == "lock" {
        fields.set(key, value.as_bool().ok_or_else(|| "Lock aspect ratio must be true or false".to_owned())?);
        return Ok(());
    }
    let changed =
        DIMENSIONS.iter().position(|(dimension, scale, _, _)| key == *dimension || key == *scale).ok_or_else(|| "Unknown size field".to_owned())?;
    let value = value.as_f64().filter(|value| value.is_finite()).ok_or_else(|| "Size and scale must be finite numbers".to_owned())?;
    let base = BASE_FIELDS.map(|key| fields.number(key).unwrap_or(0.0));
    let mut sizes = DIMENSIONS.map(|(key, _, _, _)| fields.number(key).unwrap_or(0.0));
    let is_scale = key == DIMENSIONS[changed].1;
    let proposed = if is_scale {
        if !base[changed].is_finite() || base[changed] <= 0.0 {
            return Err("Scaling requires a positive opening dimension".to_owned());
        }
        base[changed] * value / 100.0
    } else {
        value
    };
    if !proposed.is_finite() {
        return Err("The resulting size must be finite".to_owned());
    }
    if is_scale && fields.bool("lock").unwrap_or(false) {
        let ranges = std::array::from_fn(|_| f64::NEG_INFINITY..=f64::INFINITY);
        sizes = follow_ratio(sizes, changed, proposed, &ranges);
    } else {
        sizes[changed] = proposed;
    }
    couple(fields, base, Mixed::each(sizes.map(Some)));
    Ok(())
}

/// Applies resolved dimensions without asking the engine to reapply the document's original ratio.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let mut params = json!({"x": fields.number("x"), "y": fields.number("y"), "w": fields.number("w"), "h": fields.number("h"), "rot": fields.number("rot"), "lockAspect": false});
    // Without the ids the command would resize the whole selection, not the shapes the
    // launcher named.
    if let Some(ids) = fields.text("ids") {
        let ids: Vec<u32> = ids.split(',').filter_map(|id| id.trim().parse::<u32>().ok()).collect();
        if !ids.is_empty() {
            if let (Some(stored_doc), Some(stored_slide)) = (fields.text("idsDoc"), fields.text("idsSlide")) {
                let active = app.session.active().ok_or_else(|| "no document is open".to_string())?;
                if stored_doc != active.uid.to_string() || stored_slide != active.selection.slide.to_string() {
                    return Err("the selection changed; reopen Size and Position".to_string());
                }
            }
            params["ids"] = json!(ids);
        }
    }
    app.run("shape.sizePosition", params).map(|_| ())
}
