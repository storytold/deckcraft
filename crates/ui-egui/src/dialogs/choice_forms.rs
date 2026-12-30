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
        let mut shows = vec![(String::new(), tl!("All slides").into())];
        if let Some(active) = app.session.active() {
            shows.extend(active.doc.custom_shows.iter().map(|show| (show.name.clone(), show.name.clone().into())));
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
            Param::new("custom", tl!("Slides"), ParamKind::choice(shows, Some(show.custom_show.unwrap_or_default()))),
            monitor_row(app),
        ];
        HostedParamDialog::new(ctx, "setupShow", DialogFields::new(), move |fields| {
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
        app.run(
            "show.setup",
            json!({
                "type": fields.text("type"), "loop": fields.bool("loop"),
                "noNarration": fields.bool("nn"), "noAnimation": fields.bool("na"),
                "useTimings": fields.bool("ut"), "custom": fields.text("custom"),
            }),
        )?;
        app.run("show.keepCursor", json!({"on": fields.bool("kc")}))?;
        // The row is there only with two screens or more; otherwise the choice is left as it was.
        if app.services.screens.as_ref().and_then(|f| f()).is_some_and(|s| s.list.len() > 1) {
            let display = fields.text("monitor").and_then(|v| v.parse::<usize>().ok());
            app.run("show.monitor", json!({"display": display}))?;
        }
        Ok(())
    }

    /// Where the slides go with Presenter View on, among the screens listed when the dialog
    /// opens; shown with two screens or more. A browsed show stays in its window.
    fn monitor_row(app: &SlideApp) -> Param {
        let screens = app.services.screens.as_ref().and_then(|f| f()).map(|s| s.list).unwrap_or_default();
        let mut options = vec![(String::new(), tl!("Automatic").into())];
        options.extend(
            screens
                .iter()
                .enumerate()
                .map(|(n, i)| (i.to_string(), crate::i18n::fmt(tl!("Display {n}"), &[("n", (n + 1).to_string().as_str())]).into())),
        );
        let chosen = app.ui.show_display.filter(|i| screens.contains(i)).map_or_else(String::new, |i| i.to_string());
        Param::new("monitor", tl!("Slide show monitor"), ParamKind::choice(options, Some(chosen)))
            .enabled_when_in("type", ["speaker", "kiosk"])
            .shown(screens.len() > 1)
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
