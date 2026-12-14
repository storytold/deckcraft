use craft::behavior::Mixed;
use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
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
    let number = |key: &str, fallback| params[key].as_f64().filter(|value| value.is_finite()).unwrap_or(fallback);
    let x = number("x", selection.map_or(0.0, |x| x.x));
    let y = number("y", selection.map_or(0.0, |x| x.y));
    let w = number("w", selection.map_or(72.0, |x| x.w));
    let h = number("h", selection.map_or(72.0, |x| x.h));
    let rot = number("rot", selection.map_or(0.0, |x| x.rot));
    let mut fields = DialogFields::from_pairs([("x", x), ("y", y), ("w", w), ("h", h), ("rot", rot), ("scaleH", 100.0), ("scaleW", 100.0)]);
    fields.set("lock", params["lockAspect"].as_bool().unwrap_or(false));
    if let Some(ids) = params.get("ids").filter(|ids| ids.is_array()) {
        // The launcher's explicit target list travels with the dialog: OK edits those shapes, not
        // whatever the selection happens to be by then. No row reads this host-only key.
        fields.set("ids", FieldValue::Json(ids.clone()));
    }
    if let Some(uid) = app.session.active().map(|d| d.uid) {
        // Shape ids repeat across presentations: the dialog must not apply target ids to another
        // document if the active one changes before OK.
        fields.set("doc_uid", FieldValue::Json(json!(uid)));
    }
    // Host-only opening values let OK send just what the user edited. Sending every field would
    // move each further target onto the first one's position and absolute size.
    for (key, value) in [("x", x), ("y", y), ("w", w), ("h", h), ("rot", rot), ("scaleW", 100.0), ("scaleH", 100.0)] {
        fields.set(format!("open_{key}"), value);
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
    let origin = match fields.get("doc_uid") {
        Some(FieldValue::Json(v)) => v.as_u64(),
        _ => None,
    };
    if let Some(origin) = origin
        && app.session.active().map(|d| d.uid) != Some(origin)
    {
        return Err("The active presentation changed; reopen Size and Position".into());
    }
    let changed = |key: &str| {
        let open = fields.number(&format!("open_{key}"));
        fields.number(key).is_some_and(|value| open.is_none_or(|old| (value - old).abs() > 1e-9))
    };
    let ids = match fields.get("ids") {
        Some(FieldValue::Json(ids)) if ids.is_array() => Some(ids.clone()),
        _ => None,
    };
    let multiple = ids.as_ref().and_then(Value::as_array).is_some_and(|ids| ids.len() > 1);
    let mut params = serde_json::Map::new();
    for key in ["x", "y", "rot"] {
        if changed(key)
            && let Some(value) = fields.number(key)
        {
            params.insert(key.into(), json!(value));
        }
    }
    // A single target can take the absolute width and height. With several targets, sending the
    // first one's absolute dimensions stacks them on each other; their own percentage scales keep
    // each target's ratio and position instead.
    if multiple {
        for key in ["scaleW", "scaleH"] {
            if (changed(key) || changed(if key == "scaleW" { "w" } else { "h" }))
                && let Some(value) = fields.number(key)
            {
                params.insert(key.into(), json!(value));
            }
        }
    } else {
        for key in ["w", "h"] {
            if changed(key)
                && let Some(value) = fields.number(key)
            {
                params.insert(key.into(), json!(value));
            }
        }
    }
    if params.is_empty() {
        return Ok(());
    }
    if let Some(ids) = ids {
        params.insert("ids".into(), ids);
    }
    app.run("shape.sizePosition", Value::Object(params)).map(|_| ())
}
