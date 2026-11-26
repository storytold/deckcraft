use craft::ui::primitives::{CachedTexture, ContentPainterCx};
use deckcraft_model::Presentation;
use std::sync::Arc;

/// The next slide preview job key.
#[allow(dead_code)] // P3(show-w6): ss.A7
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct NextPreview;

/// A landed next slide preview.
#[allow(dead_code)] // P3(show-w6): ss.A7
pub(crate) struct PreviewFrame {
    pub doc: Arc<Presentation>,
    pub slide: usize,
    pub image: egui::ColorImage,
}

/// The show frame jobs and cached pictures.
#[allow(dead_code)] // P3(show-w6): ss.A7
pub(crate) struct ShowFrames {
    pub(crate) previews: craft::host::queue::JobQueue<NextPreview, PreviewFrame>,
}

/// Prepares show frames and preview jobs.
#[allow(dead_code)] // P3(show-w6): ss.A7
pub(crate) fn prepare(show: &mut super::Show, doc: &Arc<Presentation>, media: &crate::media::MediaHost, room_px: egui::Vec2) {
    let _ = (show, doc, media, room_px);
    todo!("ss.A7")
}

/// Paints prepared frames in the canvas view.
#[allow(dead_code)] // P3(show-w6): ss.A7
pub(crate) fn paint(
    frames: &ShowFrames,
    media: &crate::media::MediaHost,
    doc: &Presentation,
    cx: &ContentPainterCx<'_>,
    view: craft::behavior::CanvasView,
) {
    let _ = (frames, media, doc, cx, view);
    todo!("ss.A7")
}

impl ShowFrames {
    /// Returns a show backdrop.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn backdrop(&mut self, doc: &Arc<Presentation>, key: super::BackKey) -> Arc<deckcraft_render::Image> {
        let _ = (doc, key);
        todo!("ss.A7")
    }
}

impl ShowFrames {
    /// Prefetches a show backdrop.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn prefetch_backdrop(&mut self, doc: &Arc<Presentation>, key: super::BackKey) {
        let _ = (doc, key);
        todo!("ss.A7")
    }
}

impl ShowFrames {
    /// The slide of the frame on screen.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn shown_slide(&self) -> Option<usize> {
        todo!("ss.A7")
    }
}

impl ShowFrames {
    /// The current presenter picture.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn current_texture(&self) -> Option<&CachedTexture> {
        todo!("ss.A7")
    }
}

impl ShowFrames {
    /// The next presenter picture.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn next_texture(&self) -> Option<&CachedTexture> {
        todo!("ss.A7")
    }
}

impl Default for ShowFrames {
    fn default() -> Self {
        todo!("ss.A7")
    }
}
