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
        // The Record tab's Screen Recording action opens the picker (source, region, frame rate)
        // before any capture starts; only the picker's explicit Record action starts a take.
        let screen = Button::new(tl!("Screen Recording"))
            .icon(Icon::ScreenRecording.id())
            .arrangement(Arrangement::Stacked)
            .tooltip(TooltipSpec::new(tl!("Screen Recording")))
            .show(ui);
        if screen.clicked() {
            crate::screen::pick(app);
        }
        let busy = app.audio_recording();
        let reason = tl!("Stop or cancel the audio recording first: it owns the microphone");
        Button::new(tl!("Camera"))
            .icon(Icon::Cameo.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new(tl!("Camera")).disabled_text(tl!("Camera capture is not available yet")))
            .show(ui);
        Button::command(CommandRef::with_params("show.record", json!({"from": app.show_start_index()})))
            .icon(Icon::PlayFromStart.id())
            .label(crate::i18n::t_flat("From Beginning"))
            .arrangement(Arrangement::Stacked)
            .enabled(!busy)
            .tooltip(TooltipSpec::new(crate::i18n::t_flat("From Beginning")).disabled_text(reason))
            .show(ui);
        let from = app.session.active().map_or(0, |d| d.selection.slide);
        Button::command(CommandRef::with_params("show.record", json!({"from": from})))
            .icon(Icon::PlayFromCurrent.id())
            .label(crate::i18n::t_flat("From Current Slide"))
            .arrangement(Arrangement::Stacked)
            .enabled(!busy)
            .tooltip(TooltipSpec::new(crate::i18n::t_flat("From Current Slide")).disabled_text(reason))
            .show(ui);
        Button::command("audio.record").icon(Icon::Audio.id()).label(crate::i18n::t_flat("Record Audio")).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("record.export", "Export", Icon::Export.id().into()), |ui| {
        Button::command("app.saveAsShowDialog")
            .icon(Icon::SaveAs.id())
            .label(crate::i18n::t_flat("Save as Show"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("record.edit", "Edit", Icon::ClearFormatting.id().into()), |ui| {
        Button::command("show.clearRecording")
            .icon(Icon::ClearFormatting.id())
            .label(tl!("Clear Recording"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::command(CommandRef::with_params("show.clearRecording", json!({"scope": "all"})))
            .icon(Icon::ClearFormatting.id())
            .label(tl!("Clear All Recording"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::command("show.resetCameo").icon(Icon::Cameo.id()).label(tl!("Reset to Cameo")).arrangement(Arrangement::Stacked).show(ui);
        Button::command(CommandRef::with_params("show.resetCameo", json!({"scope": "all"})))
            .icon(Icon::Cameo.id())
            .label(tl!("Reset All Cameos"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("record.status", "Status", Icon::Record.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            Text::new(tl!("Record Slide Show records timings, narration, pen ink and laser while you present.")).role(TypeRole::BodyStrong).show(ui);
            Text::new(tl!("Use From Beginning or From Current Slide to record; the Record view can also capture the screen."))
                .shade(Shade::Muted)
                .show(ui);
        });
    });
    row.group(RibbonGroup::new("record.help", "Learn More", Icon::Help.id().into()), |ui| {
        if Button::new(crate::i18n::t_flat("Learn More")).icon(Icon::Help.id()).arrangement(Arrangement::Stacked).show(ui).clicked() {
            app.open_url(deckcraft_engine::links::APP_PAGE);
        }
    });
}
