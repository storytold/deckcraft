use crate::show::{Blank, GridSource};
use craft::ui::primitives::CachedTexture;
use deckcraft_model::text::TextBody;

/// The current slide picture state.
pub enum PreviewPic<'a> {
    /// The current picture is ready.
    Shown(&'a CachedTexture),
    /// The picture is being prepared.
    Pending,
}

/// The next slide picture state.
pub enum NextPic<'a> {
    /// The next picture is ready.
    Shown(&'a CachedTexture),
    /// The picture is being prepared.
    Pending,
    /// There is no next slide.
    End,
}

/// The audience state displayed by the presenter window.
pub struct PresenterModel<'a> {
    /// Document slide aspect, falling back to 16:9 for invalid values.
    pub aspect: f32,
    /// Slide.
    pub slide: usize,
    /// Total.
    pub total: usize,
    /// Ended.
    pub ended: bool,
    /// Elapsed.
    pub elapsed: f64,
    /// Paused.
    pub paused: bool,
    /// Notes.
    pub notes: &'a TextBody,
    /// Notes px.
    pub notes_px: f32,
    /// Blank.
    pub blank: Option<Blank>,
    /// Grid.
    pub grid: bool,
    /// Zoom armed.
    pub zoom_armed: bool,
    /// Zoom frame.
    pub zoom_frame: Option<craft::behavior::kurbo::Rect>,
    /// Current.
    pub current: PreviewPic<'a>,
    /// Next.
    pub next: NextPic<'a>,
    /// Slides.
    pub slides: GridSource<'a>,
}

/// Shows presenter pictures, notes and controls.
pub fn presenter_body(
    ui: &mut egui::Ui,
    cx: &mut craft::ui::contract::BodyCx<'_>,
    model: &PresenterModel<'_>,
    out: &mut Vec<crate::presenter::Command>,
) {
    let _ = (ui, cx, model, out);
    todo!("ss.A10")
}
