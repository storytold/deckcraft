use super::{Icon, SlideApp, json};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::style::TypeRole;

/// Opens the slide show's start, setup, rehearsal and playback controls.
pub(crate) fn slide_show(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("slideShow.start", "Start", Icon::PlayFromStart.id().into()), |ui| {
        Button::command("show.start")
            .icon(Icon::PlayFromStart.id())
            .label(crate::i18n::t_flat("Play from Start"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::command("show.fromCurrent")
            .icon(Icon::PlayFromCurrent.id())
            .label(crate::i18n::t_flat("Play from Current Slide"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        if !app.presenter_disabled {
            ToggleButton::command("show.presenter")
                .icon(Icon::PresenterView.id())
                .label(tl!("Presenter View"))
                .arrangement(Arrangement::Stacked)
                .show(ui);
        }
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "customShow"})))
            .icon(Icon::CustomShow.id())
            .label(crate::i18n::t_flat("Custom Show"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("slideShow.setup", "Set Up", Icon::SetUpShow.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "setupShow"})))
            .icon(Icon::SetUpShow.id())
            .label(tl!("Set Up Slide Show"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        ToggleButton::command("slide.hide").icon(Icon::HideSlide.id()).label(tl!("Hide Slide")).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("slideShow.rehearse", "Rehearse", Icon::RehearseTimings.id().into()), |ui| {
        Button::command(CommandRef::with_params("show.start", json!({"rehearse": true})))
            .icon(Icon::RehearseTimings.id())
            .label(crate::i18n::t_flat("Rehearse Timings"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::new(tl!("Record"))
            .icon(Icon::Record.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new(tl!("Record")).disabled_text(tl!("Recording narration needs audio capture (coming soon)")))
            .show(ui);
    });
    row.group(RibbonGroup::new("slideShow.subtitles", "Subtitles", Icon::Subtitles.id().into()), |ui| {
        let available = app.subtitles.available();
        let verifying = app.subtitles.is_verifying();
        let on = app.session.prefs.subtitles.on;
        // A toggle that is on stays clickable even when the model has gone: the ribbon is the
        // only way to turn captions off without opening the dialog.
        let hint = if available {
            "Always use subtitles in the slide show"
        } else if verifying {
            "Checking the whisper-tiny model files…"
        } else if on {
            "Subtitles are on but the whisper-tiny model is missing. Click to turn them off; open Subtitle Settings to download it"
        } else {
            "Live subtitles need the whisper-tiny model: open Subtitle Settings to download it"
        };
        let mut toggle = on;
        ToggleButton::new("Always Use\nSubtitles", Bind::bound(&mut toggle))
            .icon(Icon::Subtitles.id())
            .arrangement(Arrangement::Stacked)
            .enabled(available || on)
            .tooltip(TooltipSpec::new(hint).disabled_text(hint))
            .show(ui);
        if toggle != on
            && let Err(error) = app.run("show.subtitles", json!({"on": toggle}))
        {
            app.set_status(error);
        }
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "subtitles"})))
            .icon(Icon::Subtitles.id())
            .label("Subtitle Settings")
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("slideShow.options", "Show Options", Icon::SetUpShow.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            let timings = app.session.active().is_none_or(|d| d.doc.show.use_timings);
            let output = Checkbox::new(Bind::given(timings)).label(tl!("Use Timings")).show(ui);
            if let Some(value) = output.events.committed() {
                let _ = app.run("show.setup", json!({"useTimings": value}));
            }
            let narration = app.session.active().is_none_or(|d| !d.doc.show.without_narration);
            let output = Checkbox::new(Bind::given(narration)).label(tl!("Play Narrations")).show(ui);
            if let Some(value) = output.events.committed() {
                let _ = app.run("show.setup", json!({"noNarration": !value}));
            }
            let media = app.session.active().is_none_or(|d| d.doc.show.show_media_controls);
            let output = Checkbox::new(Bind::given(media)).label(tl!("Show Media Controls")).show(ui);
            if let Some(value) = output.events.committed() {
                let _ = app.run("show.setup", json!({"showMediaControls": value}));
            }
        });
    });
}

/// Opens rehearsal controls, recording status and the help link.
pub(crate) fn record(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("record.start", "Start", Icon::Record.id().into()), |ui| {
        Button::new(tl!("Camera"))
            .icon(Icon::Cameo.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new(tl!("Camera")).disabled_text(tl!("Camera capture is not available yet")))
            .show(ui);
        Button::command(CommandRef::with_params("show.start", json!({"rehearse": true})))
            .icon(Icon::PlayFromStart.id())
            .label(crate::i18n::t_flat("From Beginning"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        let from = app.session.active().map_or(0, |d| d.selection.slide);
        Button::command(CommandRef::with_params("show.start", json!({"from": from, "rehearse": true})))
            .icon(Icon::PlayFromCurrent.id())
            .label(crate::i18n::t_flat("From Current Slide"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("record.status", "Status", Icon::Record.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            Text::new(tl!("Slide recording is not supported yet.")).role(TypeRole::BodyStrong).show(ui);
            Text::new(tl!("Use From Beginning or From Current Slide to rehearse timings.")).shade(Shade::Muted).show(ui);
        });
    });
    row.group(RibbonGroup::new("record.help", "Learn More", Icon::Help.id().into()), |ui| {
        if Button::new(crate::i18n::t_flat("Learn More")).icon(Icon::Help.id()).arrangement(Arrangement::Stacked).show(ui).clicked() {
            app.open_url(deckcraft_engine::links::APP_PAGE);
        }
    });
}
