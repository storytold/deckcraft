use super::{DateTime, Fields, Rgba, ShapeId, Vec2, datetime};

/// Animation state of one shape during a slide show or preview.
#[derive(Clone, Debug)]
pub struct ShapeState {
    pub visible: bool,
    pub opacity: f64,
    /// Applied in slide space around the shape's centre: translation (pt), scale, rotation (deg).
    pub offset: Vec2,
    pub scale: (f64, f64),
    pub rotate: f64,
    /// Reveal clip in shape-local unit space (0..1): l, t, r, b.
    pub clip: Option<[f64; 4]>,
    /// Colour override for emphasis effects (fill).
    pub tint: Option<Rgba>,
    /// Fraction by which to reduce the saturation of the text colours.
    pub text_desaturation: f64,
    /// Per-paragraph states of by-paragraph text builds (paragraph index, state).
    pub paras: Vec<(usize, ParaState)>,
}

impl Default for ShapeState {
    fn default() -> Self {
        ShapeState {
            visible: true,
            opacity: 1.0,
            offset: Vec2::ZERO,
            scale: (1.0, 1.0),
            rotate: 0.0,
            clip: None,
            tint: None,
            text_desaturation: 0.0,
            paras: vec![],
        }
    }
}

impl From<deckcraft_anim::AnimState> for ShapeState {
    fn from(state: deckcraft_anim::AnimState) -> Self {
        ShapeState {
            visible: state.visible,
            opacity: state.opacity,
            offset: Vec2::new(state.offset_x, state.offset_y),
            scale: (state.scale_x, state.scale_y),
            rotate: state.rotate,
            clip: state.clip,
            tint: state.tint,
            text_desaturation: state.text_desaturation,
            paras: Vec::new(),
        }
    }
}

/// Animation state of one paragraph, relative to its shape.
#[derive(Clone, Copy, Debug)]
pub struct ParaState {
    pub visible: bool,
    pub opacity: f64,
    /// Translation in shape-local points.
    pub offset: Vec2,
    pub text_desaturation: f64,
}

impl Default for ParaState {
    fn default() -> Self {
        ParaState { visible: true, opacity: 1.0, offset: Vec2::ZERO, text_desaturation: 0.0 }
    }
}

impl From<deckcraft_anim::AnimState> for ParaState {
    fn from(state: deckcraft_anim::AnimState) -> Self {
        ParaState {
            visible: state.visible,
            opacity: state.opacity,
            offset: Vec2::new(state.offset_x, state.offset_y),
            text_desaturation: state.text_desaturation,
        }
    }
}

pub struct RenderOpts<'a> {
    /// Pixels per point.
    pub scale: f64,
    /// Editor view: placeholder prompts and dashed placeholder outlines.
    pub edit: bool,
    /// Draw shapes marked hidden (Selection pane) — the editor hides them like the show does.
    pub show_hidden: bool,
    /// Per-shape animation state.
    pub state: Option<&'a dyn Fn(ShapeId) -> ShapeState>,
    /// Don't draw these shapes (being edited in place, drawn by the UI).
    pub skip: &'a [ShapeId],
    /// Don't draw these shapes' fill/content, but keep their outline and effects.
    pub skip_fill: &'a [ShapeId],
    /// Groups whose outer shadow this pass must not cast again: the base pass already drew it
    /// with all their children, including the ones this band render carries.
    pub skip_group_shadow: &'a [ShapeId],
    /// Hide the text of this shape (the UI draws it while editing).
    pub skip_text: Option<ShapeId>,
    /// Text being edited: replace its prompt with gray markers on empty list paragraphs.
    /// Ignored outside editor rendering.
    pub editing_text: Option<ShapeId>,
    /// Animated GIF pictures and how far into their play they are (seconds); others show frame 1.
    pub gif_times: &'a [(ShapeId, f64)],
    /// Worker threads (0 = this thread; required when effects use filters).
    pub threads: u16,
    /// Translate the slide within the output (pixels) and output size override.
    pub offset: (f64, f64),
    pub size: Option<(u32, u32)>,
    /// Draw a background colour outside the slide (output larger than slide).
    pub clear: Option<Rgba>,
    /// Show this text in every date field instead of the date.
    pub date_text: Option<String>,
    /// The local date and time date fields show (`None`: the system clock).
    pub now: Option<DateTime>,
    /// Leave the slide background out (neither the white underlay nor the background fill), so
    /// only what is on the slide is drawn over transparency: PNG export with a transparent
    /// background. Shapes filled with the background (`useBgFill`) still show it.
    pub transparent_background: bool,
    /// Strokes stamped later than this (ms from the slide's entry) stay hidden: a recording
    /// preview reveals each stroke when the recording drew it. `None` draws the whole ink layer.
    pub ink_until_ms: Option<u32>,
    /// The departing slide's ink cutoff during a morph, kept separate from `ink_until_ms`.
    pub outgoing_ink_until_ms: Option<u32>,
}

impl RenderOpts<'_> {
    /// The same options without the recording-preview ink cutoff, for the departing slide of a
    /// morph transition: its ink has already been revealed and must remain visible while fading.
    pub fn without_ink_cutoff(&self) -> RenderOpts<'_> {
        RenderOpts {
            scale: self.scale,
            edit: self.edit,
            show_hidden: self.show_hidden,
            state: self.state,
            skip: self.skip,
            skip_fill: self.skip_fill,
            skip_group_shadow: self.skip_group_shadow,
            skip_text: self.skip_text,
            editing_text: self.editing_text,
            gif_times: self.gif_times,
            threads: self.threads,
            offset: self.offset,
            size: self.size,
            clear: self.clear,
            date_text: self.date_text.clone(),
            now: self.now,
            transparent_background: self.transparent_background,
            ink_until_ms: None,
            outgoing_ink_until_ms: self.outgoing_ink_until_ms,
        }
    }
}

impl Default for RenderOpts<'_> {
    fn default() -> Self {
        RenderOpts {
            scale: 1.0,
            edit: false,
            show_hidden: false,
            state: None,
            skip: &[],
            skip_fill: &[],
            skip_group_shadow: &[],
            skip_text: None,
            editing_text: None,
            gif_times: &[],
            threads: 0,
            offset: (0.0, 0.0),
            size: None,
            clear: None,
            date_text: None,
            now: None,
            transparent_background: false,
            ink_until_ms: None,
            outgoing_ink_until_ms: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct SlideFields {
    pub(crate) num: u32,
    /// Text for every date field instead of the date ([`RenderOpts::date_text`]).
    pub(crate) date: Option<String>,
    pub(crate) footer: String,
    /// The local date and time date fields show; `None`: they keep their saved text.
    pub(crate) now: Option<DateTime>,
}

impl SlideFields {
    pub(crate) fn new(num: u32, footer: String, opts: &RenderOpts) -> Self {
        SlideFields { num, date: opts.date_text.clone(), footer, now: opts.now.or_else(DateTime::now_local) }
    }
}

impl Fields for SlideFields {
    fn field(&self, kind: &str) -> Option<String> {
        self.field_in(kind, None)
    }

    fn field_in(&self, kind: &str, lang: Option<&str>) -> Option<String> {
        if kind == "slidenum" {
            return Some(self.num.to_string());
        }
        if datetime::is_date_field(kind) {
            // An automatic date: today's, in the format of its type. (A fixed date is plain text
            // in the slide's placeholder, not a field.)
            return self.date.clone().or_else(|| datetime::field_text(kind, lang, self.now?));
        }
        if kind == "footer" {
            return Some(self.footer.clone());
        }
        None
    }
}
