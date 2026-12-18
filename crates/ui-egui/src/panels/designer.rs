use super::{SlideApp, Ui, json, run};
use craft::behavior::keyed;
use craft::i18n::Word;
use craft::ui::contract::{ActivateOn, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _};
use craft::ui::display::{Shade, Text};
use craft::ui::list::ThumbAspect;
use craft::ui::primitives::{
    ContentPainterCx, LoadedPicture, Priority, Revision, StateLook, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::runtime::env::Label;
use craft::ui::tile_grid::{CaptionPlace, ColumnRule, PictureEdge, Tile, TileGrid, TilePartEvent};
use deckcraft_engine::Selection;
use deckcraft_model::Presentation;
use egui::Rect;
use std::sync::Arc;

struct IdeaThumbs {
    doc: Arc<Presentation>,
    selection: Selection,
    slide: usize,
    uid: u64,
    revision: u64,
}

impl ThumbSource<String> for IdeaThumbs {
    fn revision(&self, _key: &String, _request: &ThumbRequest) -> Revision {
        Revision::of(&(self.uid, self.revision, self.slide))
    }

    fn render(&self, key: &String, request: &ThumbRequest) -> ThumbRender {
        let (doc, selection, slide, key, side) = (self.doc.clone(), self.selection.clone(), self.slide, key.clone(), request.side);
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Ok(LoadedPicture::Blank);
            }
            let mut doc = (*doc).clone();
            if let Some(id) = key.strip_prefix("layout:") {
                if deckcraft_engine::cmd::ideas::apply_idea(&mut doc, &selection, slide, id).is_err() {
                    return Ok(LoadedPicture::Blank);
                }
            } else if let Some(name) = key.strip_prefix("theme:") {
                let Some(theme) = deckcraft_model::theme::builtin_themes().into_iter().find(|theme| theme.name == name) else {
                    return Ok(LoadedPicture::Blank);
                };
                if let Some(master) = doc.masters.first_mut() {
                    Arc::make_mut(master).theme = theme;
                }
            } else {
                return Ok(LoadedPicture::Blank);
            }
            if cancel.is_cancelled() {
                return Ok(LoadedPicture::Blank);
            }
            let (width, height) = (doc.slide_size.width.max(1.0), doc.slide_size.height.max(1.0));
            let scale = f64::from(side) / width.max(height);
            let size = ((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32);
            let image = deckcraft_render::render_slide(&doc, slide, &deckcraft_render::RenderOpts { scale, size: Some(size), ..Default::default() });
            Ok(LoadedPicture::Image(crate::textures::to_color_image(&image, false)))
        }))
    }
}

fn paint(cx: &ContentPainterCx<'_>, rect: Rect, key: &String, thumbs: &Thumbnails<String>, source: &IdeaThumbs) {
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), cx.painter.ctx().pixels_per_point());
    let state = thumbs.state(cx.painter.ctx(), source, key, &request, Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false).states(StateLook::Captioned));
}

fn grid(
    ui: &mut Ui,
    label: Word,
    entries: &[(String, Label)],
    source: &IdeaThumbs,
    thumbs: &Thumbnails<String>,
) -> Vec<CollectionEvent<String, TilePartEvent>> {
    let aspect = (source.doc.slide_size.width.max(1.0) / source.doc.slide_size.height.max(1.0)) as f32;
    let order = keyed(entries, |entry| entry.0.clone());
    TileGrid::<String>::new(label)
        .column_rule(ColumnRule::Exactly(1))
        .caption(CaptionPlace::None)
        .picture_edge(PictureEdge::Framed)
        .aspect(aspect)
        .select(SelectMode::None)
        .activate(ActivateOn::Click)
        .natural_height(true)
        .show_items(ui, &order, &mut |key, item| {
            let tip = entries[item.at].1.clone();
            let key = key.clone();
            Tile::new(tip.clone()).tooltip(tip).thumb(ThumbAspect::from_ratio(aspect), move |cx, rect| paint(cx, rect, &key, thumbs, source))
        })
        .response
        .events
}

/// Shows layout ideas and presentation themes using background-rendered document copies.
pub(super) fn designer(app: &mut SlideApp, ui: &mut Ui) {
    Text::new(Word::plain(tl!("Pick a design for this slide. Ideas are generated on your device."))).shade(Shade::Muted).show(ui);
    let Some(st) = app.session.active() else { return };
    let source = IdeaThumbs { doc: st.doc.clone(), selection: st.selection.clone(), slide: st.selection.slide, uid: st.uid, revision: st.revision };
    let ideas: Vec<_> = deckcraft_engine::cmd::ideas::ideas_for(&source.doc, source.slide)
        .into_iter()
        .map(|(id, tip)| (format!("layout:{id}"), Label::from(Word::plain(tip))))
        .collect();
    let themes: Vec<_> =
        deckcraft_model::theme::builtin_themes().into_iter().map(|theme| (format!("theme:{}", theme.name), Label::from(theme.name))).collect();
    let thumbs = Thumbnails::in_context(ui.ctx(), "deckcraft.ideas", ThumbnailOptions::new());
    if ideas.is_empty() {
        Text::new(Word::plain(tl!("Add a title with a picture or some text to get layout ideas."))).shade(Shade::Muted).show(ui);
    }
    let mut events = grid(ui, Word::plain("Layout ideas"), &ideas, &source, &thumbs);
    Text::new(Word::plain(tl!("Themes (whole presentation)"))).shade(Shade::Muted).show(ui);
    events.extend(grid(ui, Word::plain("Presentation themes"), &themes, &source, &thumbs));
    for event in events {
        if let CollectionEvent::Activate(key) = event {
            if let Some(id) = key.strip_prefix("layout:") {
                run(app, "design.applyIdea", json!({"id": id}));
            } else if let Some(name) = key.strip_prefix("theme:") {
                run(app, "design.theme", json!({"name": name}));
            }
        }
    }
}
