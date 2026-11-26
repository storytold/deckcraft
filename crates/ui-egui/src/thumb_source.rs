use craft::ui::display::Picture;
use craft::ui::primitives::{ContentPainterCx, Revision, ThumbRender, ThumbRequest, ThumbSource, Thumbnails};
use craft::ui::runtime::env::Label;
use deckcraft_model::{Presentation, SlideId};
use egui::Rect;
use std::sync::Arc;

/// A slide or master layout thumbnail key.
#[allow(dead_code)] // P3(panels-w4): pn.A1
#[derive(Clone, Copy)]
pub(crate) enum ThumbKey {
    Slide(SlideId),
    Layout { master: usize, layout: Option<usize> },
}

impl ThumbKey {
    /// Encodes the thumbnail key.
    #[allow(dead_code)] // P3(panels-w4): pn.A1
    pub(crate) fn bits(self) -> u64 {
        let _ = self;
        todo!("pn.A1")
    }
    /// Decodes a thumbnail key.
    #[allow(dead_code)] // P3(panels-w4): pn.A1
    pub(crate) fn of(bits: u64) -> Option<Self> {
        let _ = bits;
        todo!("pn.A1")
    }
}

/// The presentation thumbnail source.
pub struct DeckThumbs;

impl DeckThumbs {
    /// Creates a presentation thumbnail source.
    #[allow(dead_code)] // P3(panels-w4): pn.A1
    pub(crate) fn new(doc: Arc<Presentation>, grayscale: bool) -> Self {
        let _ = (doc, grayscale);
        todo!("pn.A1")
    }
}

impl ThumbSource<u64> for DeckThumbs {
    fn revision(&self, key: &u64, request: &ThumbRequest) -> Revision {
        let _ = (key, request);
        todo!("pn.A1")
    }
    fn render(&self, key: &u64, request: &ThumbRequest) -> ThumbRender {
        let _ = (key, request);
        todo!("pn.A1")
    }
}

/// Returns the shared deck thumbnail store.
#[allow(dead_code)] // P3(panels-w4): pn.A1
pub(crate) fn thumbnails(ctx: &egui::Context) -> Thumbnails<u64> {
    let _ = ctx;
    todo!("pn.A1")
}

/// Shows a deck thumbnail picture.
#[allow(dead_code)] // P3(panels-w4): pn.A1
pub(crate) fn picture<'a>(label: impl Into<Label>, key: ThumbKey, thumbs: &'a Thumbnails<u64>, source: &'a DeckThumbs) -> Picture<'a> {
    let _ = (label, key, thumbs, source);
    todo!("pn.A1")
}

/// Paints a deck thumbnail in a content picture.
#[allow(dead_code)] // P3(panels-w4): pn.A1
pub(crate) fn paint(cx: &ContentPainterCx<'_>, rect: Rect, key: ThumbKey, thumbs: &Thumbnails<u64>, source: &DeckThumbs) {
    let _ = (cx, rect, key, thumbs, source);
    todo!("pn.A1")
}
