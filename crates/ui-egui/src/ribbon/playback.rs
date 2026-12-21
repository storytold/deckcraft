use super::{Icon, ShapeKind, SlideApp, json};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::CommandRef;

/// Opens the selected media clip's playback and options groups.
pub(crate) fn playback(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let m = app
        .session
        .active()
        .and_then(|d| d.selected_shapes().into_iter().find_map(|s| if let ShapeKind::Media(m) = &s.kind { Some(m.clone()) } else { None }));
    let playing = app
        .session
        .active()
        .and_then(|d| d.selection.shapes.first().copied())
        .is_some_and(|id| app.session.active().is_some_and(|d| app.media.is_playing_in(d.uid, id)));
    row.group(RibbonGroup::new("media.playback", "Playback", Icon::Play.id().into()), |ui| {
        Button::command("media.toggle")
            .icon(if playing { Icon::Pause } else { Icon::Play }.id())
            .label(if playing { tl!("Pause") } else { tl!("Play") })
            .arrangement(Arrangement::Stacked)
            .enabled(m.is_some())
            .show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "trim"})))
            .icon(Icon::TrimMedia.id())
            .label(tl!("Trim"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("media.options", "Media Options", Icon::Play.id().into()), |ui| {
        for column in [
            [
                ("Start Automatically", "autoplay", m.as_ref().is_some_and(|x| x.autoplay)),
                ("Play Across Slides", "acrossSlides", m.as_ref().is_some_and(|x| x.play_across_slides)),
                ("Loop until Stopped", "loop", m.as_ref().is_some_and(|x| x.loop_play)),
            ],
            [
                ("Hide During Show", "hide", m.as_ref().is_some_and(|x| x.hide_while_not_playing)),
                ("Rewind after Playing", "rewind", m.as_ref().is_some_and(|x| x.rewind)),
                ("Play Full Screen", "fullScreen", m.as_ref().is_some_and(|x| x.full_screen)),
            ],
        ] {
            Stack::new().gap(Gap::Tight).show(ui, |ui, _| {
                for (label, key, on) in column {
                    if let Some(value) = Checkbox::new(Bind::given(on)).label(tl!(label)).enabled(m.is_some()).show(ui).value() {
                        let _ = app.run("media.options", json!({key: *value}));
                    }
                }
            });
        }
    });
    row.group(RibbonGroup::new("media.volume", "Volume", Icon::Volume.id().into()), |ui| {
        let opener = Button::new(tl!("Volume"))
            .icon(Icon::Volume.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .enabled(m.is_some())
            .show(ui);
        Menu::new(tl!("Volume")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for (label, volume) in [("Low", 0.25), ("Medium", 0.5), ("High", 1.0), ("Mute", 0.0)] {
                if MenuItem::command(CommandRef::with_params("media.options", json!({"volume": volume}))).label(label).show(ui).ran {
                    cx.request_close();
                }
            }
        });
    });
}
