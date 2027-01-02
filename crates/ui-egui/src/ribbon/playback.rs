use super::{Icon, ShapeKind, SlideApp, json};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Gap, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::CommandRef;

/// Opens the selected media clip's playback and options groups.
pub(crate) fn playback(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let selected = app
        .session
        .active()
        .and_then(|d| d.selected_shapes().into_iter().find_map(|s| if let ShapeKind::Media(m) = &s.kind { Some((s.id, m.clone())) } else { None }));
    let m = selected.as_ref().map(|(_, clip)| clip);
    let playing = app.session.active().and_then(|d| d.selection.shapes.first().copied()).is_some_and(|id| app.media.is_playing(id));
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
                ("Start Automatically", "autoplay", m.is_some_and(|x| x.autoplay)),
                ("Play Across Slides", "acrossSlides", m.is_some_and(|x| x.play_across_slides)),
                ("Loop until Stopped", "loop", m.is_some_and(|x| x.loop_play)),
            ],
            [
                ("Hide During Show", "hide", m.is_some_and(|x| x.hide_while_not_playing)),
                ("Rewind after Playing", "rewind", m.is_some_and(|x| x.rewind)),
                ("Play Full Screen", "fullScreen", m.is_some_and(|x| x.full_screen)),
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
    row.group(RibbonGroup::new("media.captions", "Captions", Icon::Subtitles.id().into()), |ui| {
        let opener = Button::new(tl!("Caption Tracks"))
            .icon(Icon::Subtitles.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .enabled(selected.is_some())
            .show(ui);
        let Some((id, clip)) = &selected else { return };
        let Some(doc) = app.session.active().map(|state| state.doc.clone()) else { return };
        let can_attach = app.host.files().can_pick() && doc.media(clip.media).is_some_and(|item| item.link.is_none() && !item.data.is_empty());
        Menu::new(tl!("Caption Tracks")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, _| {
            MenuItem::command(CommandRef::with_params("app.attachCaptionDialog", json!({"id": id})))
                .label(tl!("Attach Caption File…"))
                .enabled(can_attach)
                .show(ui);
            if !clip.captions.is_empty() {
                let name = |track| doc.media(track).map_or_else(|| tl!("Missing caption file"), |item| item.name.as_str());
                let entries: Vec<_> = clip
                    .captions
                    .iter()
                    .map(|&track| {
                        Entry::new(track, name(track).to_owned())
                            .checked(clip.captions.first() == Some(&track))
                            .enabled(doc.media(track).is_some_and(|item| !item.data.is_empty()))
                    })
                    .collect();
                Menu::submenu_row(ui, tl!("Use Caption Track"), |ui, _| {
                    if let Some(track) = Menu::inline(tl!("Use Caption Track")).pick(ui, &entries).picked {
                        let _ = app.run("media.captions.select", json!({"id": id, "track": track}));
                    }
                });
                let entries: Vec<_> = clip.captions.iter().map(|&track| Entry::new(track, name(track).to_owned())).collect();
                Menu::submenu_row(ui, tl!("Remove Caption Track"), |ui, _| {
                    if let Some(track) = Menu::inline(tl!("Remove Caption Track")).pick(ui, &entries).picked {
                        let _ = app.run("media.captions.remove", json!({"id": id, "track": track}));
                    }
                });
            }
        });
    });
}
