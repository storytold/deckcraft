use std::collections::HashMap;
use std::sync::Arc;

use craft::behavior::Proposal;
use craft::theme::Mode;
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind};
use craft::ui::buttons::ToggleButton;
use craft::ui::contract::{Pad, Politeness, Props as _, Show as _, ShowContainer as _, ThemeScope};
use craft::ui::display::Text;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::access;
use craft::ui::runtime::env::Word;
use craft::ui::style::{SurfaceKind, TypeRole};
use deckcraft_media::{Bytes, PlayState, captions::Track};
use deckcraft_model::{MediaId, Presentation, ShapeId};
use egui::{Context, Rect, Ui, UiBuilder, pos2, vec2};

use super::{Show, commands::ShowCommands, media::TRANSITION_SOUND};
use crate::{
    icons::Icon,
    media::{MediaHost, Owner},
};

#[derive(Default)]
pub(super) struct Cache {
    tracks: HashMap<MediaId, (Bytes, Option<Track>)>,
}

impl Cache {
    /// Retain only the current voices' tracks, and reparse if their embedded bytes change.
    fn text(&mut self, media: &MediaHost, doc: &Presentation, slide: usize) -> String {
        let mut ids = media.ids();
        ids.sort_unstable();
        let voices: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                if id == TRANSITION_SOUND || media.owner(id) != Some(Owner::Show) {
                    return None;
                }
                let position = media.status(id)?;
                if !matches!(position.state, PlayState::Playing | PlayState::Paused) {
                    return None;
                }
                let track = *media.live_clip(doc, id, slide)?.captions.first()?;
                Some((track, position.position))
            })
            .collect();
        self.tracks.retain(|id, _| voices.iter().any(|(track, _)| track == id));
        let mut lines = Vec::new();
        for (id, position) in voices {
            let Some(item) = doc.media(id) else { continue };
            let (source, track) = self.tracks.entry(id).or_insert_with(|| (item.data.clone(), Track::parse(&item.data, &item.name).ok()));
            if !Arc::ptr_eq(source, &item.data) {
                *source = item.data.clone();
                *track = Track::parse(&item.data, &item.name).ok();
            }
            if let Some(track) = track {
                lines.extend(track.at(position).map(str::to_owned));
            }
        }
        lines.join("\n")
    }
}

pub(super) fn button_rect(bar: Rect) -> Rect {
    Rect::from_min_size(pos2(bar.min.x, bar.min.y - bar.height()), vec2(bar.height(), bar.height()))
}

pub(super) fn button(ui: &mut Ui, id: ShapeId, bar: Rect) {
    let mut child = ui.new_child(UiBuilder::new().id_salt(("show.media.captions", id)).max_rect(button_rect(bar)));
    Bar::new(Word::plain(tl!("Media caption controls")), BarKind::Tool).over_picture().background_press(BarBackgroundPress::Absorb).show(
        &mut child,
        |ui, _| {
            ToggleButton::command(ShowCommands::MediaCaptions)
                .icon(Icon::Subtitles.id())
                .label(Word::plain(tl!("Media Captions")))
                .icon_only()
                .show(ui);
        },
    );
}

pub(super) fn overlay(ui: &mut Ui, show: &mut Show, media: &MediaHost, doc: &Presentation, fitted: Rect) {
    if !show.captions_on || show.blank.is_some() || show.ended || fitted.width() <= 0.0 || fitted.height() <= 0.0 {
        return;
    }
    let text = show.caption_cache.text(media, doc, show.state.slide);
    if text.is_empty() {
        return;
    }
    // Keep the caption clear of the navigation and playback bars along the bottom of the picture.
    let label = || Text::new(text.clone()).role(TypeRole::Heading);
    let mut panel = Stack::new().surface(SurfaceKind::Panel).pad(Pad::Regular).theme(ThemeScope::new().mode(Mode::Dark));
    let size = panel.measure_in(ui, Proposal::Width(fitted.width() * 0.85), |ui, _| label().show(ui));
    let rect = Rect::from_min_size(pos2(fitted.center().x - size.x / 2.0, fitted.top() + fitted.height() * 0.05), size).intersect(fitted);
    let mut child = ui.new_child(UiBuilder::new().id_salt("show.media.caption.text").max_rect(rect));
    child.set_clip_rect(child.clip_rect().intersect(fitted));
    panel.show(&mut child, |ui, _| label().show(ui));
}

pub(super) fn announce(ctx: &Context, show: &mut Show) {
    if show.captions_announced != show.captions_on {
        show.captions_announced = show.captions_on;
        let text = if show.captions_on { tl!("Media captions on") } else { tl!("Media captions off") };
        access::announce(ctx, text, Politeness::Polite);
    }
}
