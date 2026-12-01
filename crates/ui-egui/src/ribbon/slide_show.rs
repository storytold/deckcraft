use super::{Icon, SlideApp, json};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::Word;

/// Opens the slide show's start, setup, rehearsal and playback controls.
pub(crate) fn slide_show(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("slideShow.start", Word::plain("Start"), Icon::PlayFromStart.id().into()), |ui| {
        Button::command("show.start").icon(Icon::PlayFromStart.id()).label(Word::plain("Play from Start")).arrangement(Arrangement::Stacked).show(ui);
        Button::command("show.fromCurrent")
            .icon(Icon::PlayFromCurrent.id())
            .label(Word::plain("Play from Current Slide"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        ToggleButton::command("show.presenter")
            .icon(Icon::PresenterView.id())
            .label(Word::plain("Presenter View"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "customShow"})))
            .icon(Icon::CustomShow.id())
            .label(Word::plain("Custom Show"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("slideShow.setup", Word::plain("Set Up"), Icon::SetUpShow.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "setupShow"})))
            .icon(Icon::SetUpShow.id())
            .label(Word::plain("Set Up Slide Show"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        ToggleButton::command("slide.hide").icon(Icon::HideSlide.id()).label(Word::plain("Hide Slide")).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("slideShow.rehearse", Word::plain("Rehearse"), Icon::RehearseTimings.id().into()), |ui| {
        Button::command(CommandRef::with_params("show.start", json!({"rehearse": true})))
            .icon(Icon::RehearseTimings.id())
            .label(Word::plain("Rehearse Timings"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::new(Word::plain("Record"))
            .icon(Icon::Record.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new("Record").disabled_text("Recording narration needs audio capture (coming soon)"))
            .show(ui);
    });
    row.group(RibbonGroup::new("slideShow.options", Word::plain("Show Options"), Icon::SetUpShow.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            let timings = app.session.active().is_none_or(|d| d.doc.show.use_timings);
            let output = Checkbox::new(Bind::given(timings)).label(Word::plain("Use Timings")).show(ui);
            if let Some(value) = output.events.committed() {
                let _ = app.run("show.setup", json!({"useTimings": value}));
            }
            let narration = app.session.active().is_none_or(|d| !d.doc.show.without_narration);
            let output = Checkbox::new(Bind::given(narration)).label(Word::plain("Play Narrations")).show(ui);
            if let Some(value) = output.events.committed() {
                let _ = app.run("show.setup", json!({"noNarration": !value}));
            }
            let media = app.session.active().is_none_or(|d| d.doc.show.show_media_controls);
            let output = Checkbox::new(Bind::given(media)).label(Word::plain("Show Media Controls")).show(ui);
            if let Some(value) = output.events.committed() {
                let _ = app.run("show.setup", json!({"showMediaControls": value}));
            }
        });
    });
}

/// Opens rehearsal recording and its help link.
pub(crate) fn record(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("record.start", Word::plain("Start"), Icon::Record.id().into()), |ui| {
        Button::new(Word::plain("Cameo"))
            .icon(Icon::Cameo.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new("Cameo").disabled_text("Camera capture is not available yet"))
            .show(ui);
        Button::command(CommandRef::with_params("show.start", json!({"rehearse": true})))
            .icon(Icon::PlayFromStart.id())
            .label(Word::plain("From Beginning"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        let from = app.session.active().map_or(0, |d| d.selection.slide);
        Button::command(CommandRef::with_params("show.start", json!({"from": from, "rehearse": true})))
            .icon(Icon::PlayFromCurrent.id())
            .label(Word::plain("From Current Slide"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("record.help", Word::plain("Learn More"), Icon::Help.id().into()), |ui| {
        if Button::new(Word::plain("Learn More")).icon(Icon::Help.id()).arrangement(Arrangement::Stacked).show(ui).clicked() {
            app.open_url(deckcraft_engine::links::APP_PAGE);
        }
    });
}
