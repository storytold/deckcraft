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
#[derive(Default)]
pub(crate) struct ShowFrames {
    previews: Option<craft::host::queue::JobQueue<NextPreview, PreviewFrame>>,
}

/// Prepares show frames and preview jobs.
#[allow(dead_code)] // P3(show-w6): ss.A7
pub(crate) fn prepare(
    show: &mut super::Show,
    doc: &Arc<Presentation>,
    media: &crate::media::MediaHost,
    ctx: &egui::Context,
    now: f64,
    gifs: &[crate::media::Gif],
    room_px: egui::Vec2,
) -> Option<f64> {
    let _ = (show, doc, media, ctx, now, gifs, room_px);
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
    pub(crate) fn backdrop(&mut self, ctx: &egui::Context, doc: &Arc<Presentation>, key: super::BackKey) -> Arc<deckcraft_render::Image> {
        let _ = (ctx, doc, key);
        todo!("ss.A7")
    }
}

impl ShowFrames {
    /// Prefetches a show backdrop.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn prefetch_backdrop(&mut self, ctx: &egui::Context, doc: &Arc<Presentation>, key: super::BackKey) {
        let _ = (ctx, doc, key);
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

impl ShowFrames {
    // P3(show-w6): ss.A7
    #[allow(dead_code)] // P3(show-w6): ss.A7
    fn default_base() -> Self {
        todo!("ss.A7")
    }
}

/// Queue options for production show frames, backdrops and next previews.
#[allow(dead_code)] // P3(show-w6): ss.A7
pub(crate) struct ShowFrameOptions {
    pub next: craft::host::queue::QueueOptions,
    pub backdrops: craft::host::queue::QueueOptions,
    pub previews: craft::host::queue::QueueOptions,
}
impl Default for ShowFrameOptions {
    fn default() -> Self {
        todo!("ss.A7")
    }
}
impl ShowFrames {
    /// Initializes production queues once and keeps jobs on repeated calls.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn initialize(&mut self, ctx: &egui::Context, host: &craft::host::Host, options: ShowFrameOptions) {
        let _ = (ctx, host, options);
        todo!("ss.A7")
    }
    /// Requests a coalesced next preview, or withdraws it when no slide is wanted.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn request_preview(&mut self, ctx: &egui::Context, doc: Arc<Presentation>, slide: Option<usize>) {
        let _ = (ctx, doc, slide);
        todo!("ss.A7")
    }
    /// Runs one bounded inline budget across all show queues.
    #[allow(dead_code)] // P3(show-w6): ss.A7
    pub(crate) fn run_inline(&mut self, max_jobs: usize) {
        let _ = max_jobs;
        todo!("ss.A7")
    }
}
