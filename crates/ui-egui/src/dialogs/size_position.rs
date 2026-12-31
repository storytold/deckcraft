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
    // The engine records the document and slide that resolved `ids` with the request: the pump can
    // open this dialog after another deck became active, and the identity must stay the one the
    // ids belong to. A direct `ui.dialog.open` request without them binds to the active deck.
    let active = app.session.active();
    let doc_uid = params.get("docUid").and_then(Value::as_u64).or_else(|| active.map(|d| d.uid)).unwrap_or(0);
    let slide_id = params
        .get("slideId")
        .and_then(Value::as_u64)
        .or_else(|| active.and_then(|d| d.doc.slides.get(d.selection.slide).map(|s| u64::from(s.id.0))))
        .unwrap_or(0);
    fields.set("docUid", doc_uid as i64);
    fields.set("slideId", slide_id as i64);
    let ids = params
        .get("ids")
        .cloned()
        .or_else(|| app.session.active().map(|d| serde_json::json!(d.selection.shapes.iter().map(|id| id.0).collect::<Vec<_>>())));
    if let Some(ids) = ids {
        fields.set("ids", serde_json::to_string(&ids).unwrap_or_default());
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
    let same_doc = match (fields.get("docUid"), fields.get("slideId")) {
        (Some(FieldValue::Int(uid)), Some(FieldValue::Int(slide))) => {
            app.session.active().is_some_and(|d| d.uid == *uid as u64 && d.doc.slides.get(d.selection.slide).is_some_and(|s| s.id.0 == *slide as u32))
        }
        (Some(FieldValue::Int(uid)), _) => app.session.active().is_some_and(|d| d.uid == *uid as u64),
        _ => true,
    };
    if !same_doc {
        // The values and hidden ids belong to the presentation and slide this dialog was opened
        // for. Applying them to whatever is active now would resize unrelated shapes.
        return Err("The presentation or slide changed; nothing was applied.".into());
    }
    let mut params = json!({"x": fields.number("x"), "y": fields.number("y"), "w": fields.number("w"), "h": fields.number("h"), "rot": fields.number("rot"), "lockAspect": false});
    if let Some(FieldValue::Text(raw)) = fields.get("ids")
        && let Ok(ids) = serde_json::from_str::<Value>(raw)
        && ids.is_array()
    {
        params["ids"] = ids;
    }
    app.run("shape.sizePosition", params).map(|_| ())
}
