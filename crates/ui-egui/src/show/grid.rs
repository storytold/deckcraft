/// The slide pictures for a show grid.
pub enum GridSource<'a> {
    /// Presentation slides rendered as thumbnails.
    Deck {
        /// Presentation.
        doc: &'a deckcraft_model::Presentation,
        /// Thumbnail store.
        thumbs: &'a craft::ui::primitives::Thumbnails<crate::thumb_source::ThumbKey>,
        /// Presentation thumbnail source.
        source: &'a crate::thumb_source::DeckThumbs,
    },
    /// Pictures received from the audience window.
    Pictures(&'a [craft::ui::primitives::CachedTexture]),
}

/// The selected slide and grid cell bounds.
#[allow(dead_code)] // P3(show-w6): ss.A8
pub(crate) struct GridPick {
    pub picked: Option<usize>,
    pub cells: Vec<egui::Rect>,
}

/// Shows the slide grid.
#[allow(dead_code)] // P3(show-w6): ss.A8
pub(crate) fn sheet(ui: &mut egui::Ui, slides: GridSource<'_>, current: usize, aspect: f32) -> GridPick {
    let _ = (ui, slides, current, aspect);
    todo!("ss.A8")
}

/// The slide grid cell rectangles.
#[allow(dead_code)] // P3(show-w6): ss.A8
pub(crate) fn cells(ctx: &egui::Context, room: egui::Rect, count: usize, aspect: f32) -> Vec<egui::Rect> {
    let _ = (ctx, room, count, aspect);
    todo!("ss.A8")
}
