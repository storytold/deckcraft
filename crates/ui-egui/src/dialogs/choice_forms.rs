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
            Param::new("loop", craft::ui::runtime::env::Word::plain("Loop continuously until 'Esc'"), ParamKind::bool(show.loop_until_esc)),
            Param::new("nn", craft::ui::runtime::env::Word::plain("Show without narration"), ParamKind::bool(show.without_narration)),
            Param::new("na", craft::ui::runtime::env::Word::plain("Show without animation"), ParamKind::bool(show.without_animation)),
            Param::new("ut", craft::ui::runtime::env::Word::plain("Use timings, if present"), ParamKind::bool(show.use_timings)),
            Param::new("kc", craft::ui::runtime::env::Word::plain("Keep mouse cursor visible"), ParamKind::bool(app.ui.show_keep_cursor)),
            Param::new(
                "custom",
                craft::ui::runtime::env::Word::plain("Slides"),
                ParamKind::choice(shows, Some(show.custom_show.unwrap_or_default())),
            ),
        ];
        HostedParamDialog::new(ctx, "setupShow", DialogFields::new(), move |fields| {
            ParamDialog::new("setupShow", craft::ui::runtime::env::Word::plain("Set Up Slide Show"), rows.clone())
                .values(Bind::bound(fields))
                .layout(ParamLayout::Document)
                .caption_column(true)
                .radios(RadioLayout::Column)
                .ok_label("OK".into())
        })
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
            ParamDialog::new("pasteSpecial", Word::plain("Paste Special"), vec![paste.clone()])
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
