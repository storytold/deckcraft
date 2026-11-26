use craft::ui::primitives::{Revision, ThumbRender, ThumbRequest, ThumbSource, Thumbnails};

/// The SmartArt layout thumbnail source.
#[allow(dead_code)] // P3(ribbon-w5): rb.A17
pub(crate) struct DiagramThumbs<'a> {
    source: std::marker::PhantomData<&'a ()>,
}

impl ThumbSource<u64> for DiagramThumbs<'_> {
    fn revision(&self, key: &u64, request: &ThumbRequest) -> Revision {
        let _ = (key, request);
        todo!("rb.A17")
    }
    fn render(&self, key: &u64, request: &ThumbRequest) -> ThumbRender {
        let _ = (key, request);
        todo!("rb.A17")
    }
}

/// The layout thumbnail key.
#[allow(dead_code)] // P3(ribbon-w5): rb.A17
pub(crate) fn key(kind: &str, outline: bool) -> u64 {
    let _ = (kind, outline);
    todo!("rb.A17")
}

/// Returns the shared layout thumbnail store.
#[allow(dead_code)] // P3(ribbon-w5): rb.A17
pub(crate) fn thumbnails(ctx: &egui::Context) -> Thumbnails<u64> {
    let _ = ctx;
    todo!("rb.A17")
}

impl DiagramThumbs<'_> {
    /// Keys the layout by its style, colours, outline and every drawn node field.
    #[allow(dead_code)] // P3(ribbon-w5): rb.A17
    pub(crate) fn key(&self, kind: &str, outline: bool) -> u64 {
        let _ = (kind, outline);
        todo!("rb.A17")
    }
}
