use crate::SlideApp;
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout};
use egui::Context;
use serde_json::{Value, json};

/// The slide show configuration form.
pub(crate) mod setup_show {
    use super::{
        Bind, Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, RadioLayout, SlideApp,
        Value, json,
    };

    /// Opens show options seeded from the deck and the cursor preference.
    pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        let show = app.session.active().map(|s| s.doc.show.clone()).unwrap_or_default();
        let mut shows = vec![(String::new(), "All slides".into())];
        if let Some(active) = app.session.active() {
            shows.extend(active.doc.custom_shows.iter().map(|show| (show.name.clone(), show.name.clone().into())));
        }
        let rows = vec![
            Param::new(
                "type",
                "Show type",
                ParamKind::radio(
                    vec![
                        ("speaker".into(), "Presented by a speaker (full screen)".into()),
                        ("browsed".into(), "Browsed by an individual (window)".into()),
                        ("kiosk".into(), "Browsed at a kiosk (full screen)".into()),
                    ],
                    Some(show.show_type),
                ),
            ),
            Param::new("loop", "Loop continuously until 'Esc'", ParamKind::bool(show.loop_until_esc)),
            Param::new("nn", "Show without narration", ParamKind::bool(show.without_narration)),
            Param::new("na", "Show without animation", ParamKind::bool(show.without_animation)),
            Param::new("ut", "Use timings, if present", ParamKind::bool(show.use_timings)),
            Param::new("kc", "Keep mouse cursor visible", ParamKind::bool(app.ui.show_keep_cursor)),
            Param::new("custom", "Slides", ParamKind::choice(shows, Some(show.custom_show.unwrap_or_default()))),
            monitor_param(app),
        ];
        HostedParamDialog::new(ctx, "setupShow", DialogFields::new(), move |fields| {
            ParamDialog::new("setupShow", "Set Up Slide Show", rows.clone())
                .values(Bind::bound(fields))
                .layout(ParamLayout::Document)
                .caption_column(true)
                .radios(RadioLayout::Column)
                .ok_label("OK".into())
        })
    }

    /// The `monitor` field's value while the saved display is not connected: OK keeps it.
    const KEEP_SAVED_DISPLAY: &str = "saved";

    /// Set Up Slide Show's slide show monitor: Automatic, each display by its name, and the saved display while it is
    /// not connected. The displays are read as the dialog opens; OK saves the choice on this machine (`ui.json`), and
    /// Cancel, Escape and closing discard it.
    fn monitor_param(app: &SlideApp) -> Param {
        let displays = app.read_displays();
        let saved = app.ui.show_display.is_some() || app.ui.show_display_id.is_some();
        let found = displays.find(app.ui.show_display, app.ui.show_display_id.as_ref());
        let mut entries = Vec::new();
        if saved && found.is_none() {
            entries.push((KEEP_SAVED_DISPLAY.to_owned(), "Saved display (not connected)".into()));
        }
        entries.push((String::new(), "Automatic".into()));
        for i in 0..displays.list.len() {
            entries.push((i.to_string(), crate::displays::label(&displays.list, i).unwrap_or_default().into()));
        }
        let initial = match found {
            Some(i) => i.to_string(),
            None if saved => KEEP_SAVED_DISPLAY.to_owned(),
            None => String::new(),
        };
        Param::new("monitor", "Slide show monitor", ParamKind::choice(entries, Some(initial)))
    }

    /// Applies show configuration and the cursor preference through commands.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        let fields = &result.fields;
        app.run(
            "show.setup",
            json!({
                "type": fields.text("type"), "loop": fields.bool("loop"),
                "noNarration": fields.bool("nn"), "noAnimation": fields.bool("na"),
                "useTimings": fields.bool("ut"), "custom": fields.text("custom"),
            }),
        )?;
        app.run("show.keepCursor", json!({"on": fields.bool("kc")}))?;
        match fields.text("monitor").unwrap_or_default() {
            KEEP_SAVED_DISPLAY => Ok(()),
            "" => app.run("show.monitor", json!({"index": null})).map(|_| ()),
            index => app.run("show.monitor", json!({"index": index.parse::<u64>().map_err(|e| e.to_string())?})).map(|_| ()),
        }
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
        // A Word keeps its colon: the heading over the options reads "As:", as production's does.
        let mut paste = Param::new(
            "as",
            Word::plain("As:"),
            ParamKind::radio(
                vec![
                    ("destinationTheme".into(), "Use Destination Theme".into()),
                    ("keepSource".into(), "Keep Source Formatting".into()),
                    ("picture".into(), "Picture (PNG)".into()),
                    ("text".into(), "Keep Text Only".into()),
                ],
                Some("destinationTheme".into()),
            ),
        );
        if app.session.clipboard.shapes.is_empty() {
            paste = paste
                .disabled_option("keepSource", "Copy shapes to keep their source formatting.")
                .disabled_option("picture", "Copy shapes to paste them as a picture.");
        }
        HostedParamDialog::new(ctx, "pasteSpecial", DialogFields::new(), move |fields| {
            ParamDialog::new("pasteSpecial", "Paste Special", vec![paste.clone()])
                .values(Bind::bound(fields))
                .layout(ParamLayout::Document)
                .caption_column(true)
                .radios(RadioLayout::Column)
                .ok_label("OK".into())
        })
    }

    /// Pastes the clipboard using the accepted representation.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        app.run("edit.pasteSpecial", json!({"as": result.fields.text("as")})).map(|_| ())
    }
}
