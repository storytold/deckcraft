//! Slide and layout pictures share the framework's thumbnail queue and cache.

use craft::ui::display::Picture;
use craft::ui::list::ThumbAspect;
use craft::ui::primitives::{
    ContentPainterCx, LoadedPicture, Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::runtime::env::Label;
use deckcraft_model::{Master, Presentation, Slide, SlideId};
use egui::Rect;
use std::any::Any;
use std::sync::Arc;

/// A slide or master layout thumbnail key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThumbKey {
    /// A presentation slide.
    Slide(SlideId),
    /// A master or one of its layouts.
    Layout {
        /// The master index.
        master: usize,
        /// The layout index, or the master itself.
        layout: Option<usize>,
    },
}

/// A presentation snapshot supplying slide and layout thumbnails.
pub struct DeckThumbs {
    doc: Arc<Presentation>,
    grayscale: bool,
}

struct Inputs<'a> {
    slide: Option<&'a Arc<Slide>>,
    master: Option<&'a Arc<Master>>,
}

impl DeckThumbs {
    /// Creates a presentation thumbnail source.
    pub(crate) fn new(doc: Arc<Presentation>, grayscale: bool) -> Self {
        Self { doc, grayscale }
    }

    /// The slides' width as a multiple of their height.
    pub(crate) fn aspect(&self) -> ThumbAspect {
        ThumbAspect::from_ratio((self.doc.slide_size.width / self.doc.slide_size.height) as f32)
    }

    fn inputs(&self, key: &ThumbKey) -> Option<Inputs<'_>> {
        match *key {
            ThumbKey::Slide(id) => {
                let slide = self.doc.slides.iter().find(|slide| slide.id == id)?;
                let master = self
                    .doc
                    .master_for(slide)
                    .and_then(|(master, _)| self.doc.masters.iter().find(|candidate| std::ptr::eq(candidate.as_ref(), master)));
                Some(Inputs { slide: Some(slide), master })
            }
            ThumbKey::Layout { master, layout } => {
                let master = self.doc.masters.get(master)?;
                if let Some(layout) = layout {
                    master.layouts.get(layout)?;
                }
                Some(Inputs { slide: None, master: Some(master) })
            }
        }
    }
}

impl ThumbSource<ThumbKey> for DeckThumbs {
    fn revision_guard(&self, key: &ThumbKey, _request: &ThumbRequest) -> Option<Arc<dyn Any + Send + Sync>> {
        let Inputs { slide, master } = self.inputs(key)?;
        // Weak allocations reserve the pointer identities without keeping document contents alive.
        Some(Arc::new((slide.map(Arc::downgrade), master.map(Arc::downgrade))))
    }

    fn revision(&self, key: &ThumbKey, _request: &ThumbRequest) -> Revision {
        let Some(Inputs { slide, master }) = self.inputs(key) else { return Revision::new(0) };
        Revision::of(&(key, slide.map(|slide| Arc::as_ptr(slide) as usize), master.map(|master| Arc::as_ptr(master) as usize), self.grayscale))
    }

    fn render(&self, key: &ThumbKey, request: &ThumbRequest) -> ThumbRender {
        if self.inputs(key).is_none() {
            return ThumbRender::Blank;
        }
        let doc = Arc::clone(&self.doc);
        let key = *key;
        let request = *request;
        let grayscale = self.grayscale;
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Ok(LoadedPicture::Blank);
            }
            let width = doc.slide_size.width.max(1.0);
            let height = doc.slide_size.height.max(1.0);
            let region = request.region.unwrap_or(Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)));
            let region_width = width * f64::from(region.width());
            let region_height = height * f64::from(region.height());
            if !(region_width > 0.0 && region_height > 0.0) {
                return Ok(LoadedPicture::Blank);
            }
            let scale = f64::from(request.side.max(1)) / region_width.max(region_height);
            let opts = deckcraft_render::RenderOpts {
                scale,
                size: Some(((region_width * scale).round().max(1.0) as u32, (region_height * scale).round().max(1.0) as u32)),
                offset: (-f64::from(region.min.x) * width * scale, -f64::from(region.min.y) * height * scale),
                edit: matches!(key, ThumbKey::Layout { .. }),
                threads: 0,
                ..Default::default()
            };
            let image = match key {
                ThumbKey::Slide(id) => {
                    let Some(index) = doc.slide_index(id) else { return Ok(LoadedPicture::Blank) };
                    deckcraft_render::render_slide(&doc, index, &opts)
                }
                ThumbKey::Layout { master, layout } => deckcraft_render::render_layout(&doc, master, layout, &opts),
            };
            Ok(LoadedPicture::Image(crate::textures::to_color_image(&image, grayscale)))
        }))
    }
}

/// Returns the shared deck thumbnail store.
pub(crate) fn thumbnails(ctx: &egui::Context) -> Thumbnails<ThumbKey> {
    Thumbnails::in_context(ctx, "deckcraft.slides", ThumbnailOptions::new())
}

/// The Reuse Slides picker's store: the picked file's slides are kept apart from the open
/// presentations', whose slide ids they may share.
pub(crate) const REUSE_STORE: &str = "deckcraft.reuse";

/// Returns the Reuse Slides picker's store ([`REUSE_STORE`]).
pub(crate) fn reuse_thumbnails(ctx: &egui::Context) -> Thumbnails<ThumbKey> {
    Thumbnails::in_context(ctx, REUSE_STORE, ThumbnailOptions::new())
}

/// Shows a deck thumbnail picture.
pub(crate) fn picture<'a>(label: impl Into<Label>, key: ThumbKey, thumbs: &'a Thumbnails<ThumbKey>, source: &'a DeckThumbs) -> Picture<'a> {
    Picture::rendered(label, key, thumbs, source).aspect(source.aspect()).checker(false)
}

/// Paints a deck thumbnail in a content picture.
pub(crate) fn paint(cx: &ContentPainterCx<'_>, rect: Rect, key: ThumbKey, thumbs: &Thumbnails<ThumbKey>, source: &DeckThumbs) {
    let ctx = cx.painter.ctx();
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), cx.pixels_per_point());
    let state = thumbs.state(ctx, source, &key, &request, Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false));
}
