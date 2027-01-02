use crate::SlideApp;
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout};
use egui::Context;
use serde_json::{Value, json};

/// The slide show configuration form.
pub(crate) mod setup_show {
    use std::collections::HashSet;

    use super::{
        Bind, Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout, SlideApp,
        Value, json,
    };

    /// Opens show options seeded from the deck and the cursor preference.
    pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        let active = app.session.active();
        let show = active.map(|s| s.doc.show.clone()).unwrap_or_default();
        let custom_shows = active.map_or(&[][..], |s| s.doc.custom_shows.as_slice());
        let names: HashSet<_> = custom_shows.iter().map(|named| named.name.as_str()).collect();
        // The control channel uses raw custom names as IDs. Allocate IDs only for the new built-in choices.
        let distinct_id = |base: &str| {
            let mut id = base.to_owned();
            let mut suffix = 0usize;
            while names.contains(id.as_str()) {
                suffix += 1;
                id = format!("{base}:{suffix}");
            }
            id
        };
        let mut fields = DialogFields::new();
        if let Some(active) = active {
            fields.set("deckUid", active.uid.to_string());
        }
        if let Some(name) = &show.custom_show {
            fields.set("openingCustom", name.clone());
        }
        let all_label = tl!("All slides");
        let mut shows = vec![(String::new(), all_label.into())];
        let mut selected = String::new();
        let range_label = show.range.map(|(from, to)| {
            fields.set("rangeFrom", i64::from(from));
            fields.set("rangeTo", i64::from(to));
            selected = distinct_id("range");
            fields.set("rangeId", selected.clone());
            tl!("Slides {from}–{to}").replace("{from}", &from.to_string()).replace("{to}", &to.to_string())
        });
        if let Some(label) = &range_label {
            shows.push((selected.clone(), label.clone().into()));
        }
        let custom_exists = show.custom_show.as_deref().is_some_and(|name| names.contains(name));
        fields.set("openingCustomExists", custom_exists);
        let keep_custom_label = match show.custom_show.as_deref() {
            Some("") if custom_exists => Some(tl!("Keep unnamed custom show").to_owned()),
            Some(name) if !custom_exists && range_label.is_none() => Some(tl!("Keep unavailable custom show ({name})").replace("{name}", name)),
            _ => None,
        };
        if let Some(label) = &keep_custom_label {
            selected = distinct_id("unavailable");
            fields.set("unavailableId", selected.clone());
            shows.push((selected.clone(), label.clone().into()));
        }
        // The empty control value selects All slides. An already active unnamed show can be kept above.
        let named_shows = custom_shows.iter().filter(|named| !named.name.is_empty());
        // Qualify all custom names in the same list if any would share a built-in label.
        let qualify_names = named_shows
            .clone()
            .any(|named| named.name == all_label || range_label.as_ref() == Some(&named.name) || keep_custom_label.as_ref() == Some(&named.name));
        for named in named_shows {
            if show.custom_show.as_deref() == Some(named.name.as_str()) {
                selected.clone_from(&named.name);
            }
            let label = if qualify_names { tl!("Custom show ({name})").replace("{name}", &named.name) } else { named.name.clone() };
            shows.push((named.name.clone(), label.into()));
        }
        let rows = vec![
            Param::new(
                "type",
                tl!("Show type"),
                ParamKind::radio(
                    vec![
                        ("speaker".into(), tl!("Presented by a speaker (full screen)").into()),
                        ("browsed".into(), tl!("Browsed by an individual (window)").into()),
                        ("kiosk".into(), tl!("Browsed at a kiosk (full screen)").into()),
                    ],
                    Some(show.show_type),
                ),
            ),
            Param::new("loop", tl!("Loop continuously until 'Esc'"), ParamKind::bool(show.loop_until_esc)),
            Param::new("nn", tl!("Show without narration"), ParamKind::bool(show.without_narration)),
            Param::new("na", tl!("Show without animation"), ParamKind::bool(show.without_animation)),
            Param::new("ut", tl!("Use timings, if present"), ParamKind::bool(show.use_timings)),
            Param::new("kc", tl!("Keep mouse cursor visible"), ParamKind::bool(app.ui.show_keep_cursor)),
            Param::new("custom", tl!("Slides"), ParamKind::choice(shows, Some(selected))),
        ];
        HostedParamDialog::new(ctx, "setupShow", fields, move |fields| {
            ParamDialog::new("setupShow", tl!("Set Up Slide Show"), rows.clone())
                .values(Bind::bound(fields))
                .layout(ParamLayout::Document)
                .caption_column(true)
                .radios(RadioLayout::Column)
                .ok_label(tl!("OK").into())
        })
    }

    /// Applies show configuration and the cursor preference through commands.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        let fields = &result.fields;
        // Automation can change the active deck or its show scope while this form is open.
        let stale = || tl!("Slide show settings changed. Reopen Set Up Slide Show and try again.").to_owned();
        let active = app.session.active().ok_or_else(stale)?;
        let range = fields.int("rangeFrom").zip(fields.int("rangeTo"));
        let opening_custom = fields.text("openingCustom");
        let custom_exists = |name: &str| active.doc.custom_shows.iter().any(|show| show.name == name);
        if fields.text("deckUid").and_then(|uid| uid.parse::<u64>().ok()) != Some(active.uid)
            || active.doc.show.range.map(|(from, to)| (i64::from(from), i64::from(to))) != range
            || active.doc.show.custom_show.as_deref() != opening_custom
            || Some(opening_custom.is_some_and(custom_exists)) != fields.bool("openingCustomExists")
        {
            return Err(stale());
        }
        let mut setup = json!({
            "type": fields.text("type"), "loop": fields.bool("loop"),
            "noNarration": fields.bool("nn"), "noAnimation": fields.bool("na"),
            "useTimings": fields.bool("ut"),
        });
        let unavailable = || tl!("This slide show selection is unavailable.").to_owned();
        let selection = fields.text("custom").ok_or_else(unavailable)?;
        let keeps_custom = Some(selection) == fields.text("unavailableId");
        let selects_range = Some(selection) == fields.text("rangeId");
        if (keeps_custom || selects_range) && custom_exists(selection) {
            return Err(stale());
        }
        match selection {
            "" => setup["all"] = json!(true),
            _ if keeps_custom => {}
            _ if selects_range => {
                let (from, to) = range.ok_or_else(unavailable)?;
                setup["from"] = json!(from);
                setup["to"] = json!(to);
                // A dangling name already falls back to the range. Keep it on range confirmation.
                if opening_custom.is_some_and(custom_exists) {
                    setup["custom"] = json!("");
                }
            }
            name => {
                if !custom_exists(name) {
                    return Err(stale());
                }
                setup["custom"] = json!(name);
            }
        }
        app.run("show.setup", setup)?;
        app.run("show.keepCursor", json!({"on": fields.bool("kc")})).map(|_| ())
    }
}

/// The clipboard representation form.
pub(crate) mod paste_special {
    use super::{
        Bind, Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout, SlideApp,
        Value, json,
    };
    use craft::ui::runtime::env::Word;

    /// Opens paste choices with reasons for formats requiring copied shapes.
    pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        // A Word keeps its colon: the heading over the options reads "As:", as production's does. Its
        // text is the translation (Words has no catalog here, so it shows as given).
        let mut paste = Param::new(
            "as",
            Word::plain(crate::i18n::t("As:")),
            ParamKind::radio(
                vec![
                    ("destinationTheme".into(), tl!("Use Destination Theme").into()),
                    ("keepSource".into(), tl!("Keep Source Formatting").into()),
                    ("picture".into(), tl!("Picture (PNG)").into()),
                    ("text".into(), tl!("Keep Text Only").into()),
                ],
                Some("destinationTheme".into()),
            ),
        );
        if app.session.clipboard.shapes.is_empty() {
            paste = paste
                .disabled_option("keepSource", tl!("Copy shapes to keep their source formatting."))
                .disabled_option("picture", tl!("Copy shapes to paste them as a picture."));
        }
        HostedParamDialog::new(ctx, "pasteSpecial", DialogFields::new(), move |fields| {
            ParamDialog::new("pasteSpecial", tl!("Paste Special"), vec![paste.clone()])
                .values(Bind::bound(fields))
                .layout(ParamLayout::Document)
                .caption_column(true)
                .radios(RadioLayout::Column)
                .ok_label(tl!("OK").into())
        })
    }

    /// Pastes the clipboard using the accepted representation.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        app.run("edit.pasteSpecial", json!({"as": result.fields.text("as")})).map(|_| ())
    }
}
