use super::{Deserialize, LayoutId, MasterId, Serialize, SlideId, Target, qat};

/// The operation the user asked for. Kept with the request so a late completion does not
/// guess a command from the file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilePurpose {
    Open,
    Picture,
    Audio,
    Video,
    /// Change Picture: the picture replaces the selected one (`picture.change`).
    ChangePicture,
    /// A drop, or any other purpose: decide from the name and bytes.
    Infer,
}

/// Where in a presentation a file should land. Ids, not indices: slides can move while
/// the browser is still reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilePlace {
    Slide {
        id: SlideId,
        instance: u64,
    },
    Master(MasterId),
    Layout {
        master: MasterId,
        layout: LayoutId,
    },
    /// The handout or notes master (one per presentation, so no id is needed).
    NotesPage(Target),
    /// The document was open but had no current slide, master or layout.
    Unspecified,
}

pub(crate) struct LocatedPlace {
    pub(crate) target: Target,
    pub(crate) slide: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    #[default]
    Normal,
    Outline,
    Sorter,
    NotesPage,
    Reading,
}

/// Persisted UI state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    pub brightness: Brightness,
    pub tab: String,
    pub ribbon_collapsed: bool,
    pub view: ViewMode,
    pub notes: bool,
    pub notes_height: f32,
    pub thumbs_width: f32,
    /// Open task pane: `format`, `animation`, `selection`, `comments`, `designer`, `background`,
    /// `smartart` (Text Pane), `thesaurus`, `revisions`.
    pub pane: Option<String>,
    pub pane_width: f32,
    pub ruler: bool,
    pub gridlines: bool,
    /// Slides per page previewed in Handout Master view (1, 2, 3, 4, 6 or 9).
    pub handout_per_page: u8,
    pub guides: bool,
    pub smart_guides: bool,
    /// None = fit to window.
    pub zoom: Option<f32>,
    pub sorter_zoom: f32,
    pub recent: Vec<String>,
    pub presenter_view: bool,
    /// Set Up Slide Show ▸ Keep mouse cursor visible: full-screen shows never hide a still pointer,
    /// for decks with clickable choices (#1445).
    pub show_keep_cursor: bool,
    pub ui_scale: f32,
    /// Format Shape pane: tab (`fill`, `effects`, `size`, `picture`, `text`).
    pub format_tab: String,
    /// The Text Pane's current SmartArt line (Add Shape, Promote and Demote act on it).
    pub smartart_row: usize,
    pub grayscale: bool,
    /// Comment the Review Previous/Next buttons last landed on: `(slide, index)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_focus: Option<(usize, usize)>,
    /// Quick Access Toolbar buttons, left to right.
    pub qat: Vec<qat::QatItem>,
    /// Alt Text pane: the description typed for an object that the document does not hold yet, so
    /// closing the pane or selecting another object can commit it. Not persisted.
    #[serde(skip)]
    pub alt_text_draft: Option<AltTextDraft>,
    /// Whether the Alt Text pane drew in this UI pass. A pane the user cannot see (closed, or a
    /// view that hides the task pane) commits its draft instead of holding it. Not persisted.
    #[serde(skip)]
    pub alt_text_shown: bool,
    /// Interface language: [`crate::i18n::AUTO`] (follow the system) or a language code (`de`).
    pub language: String,
}

/// The shape tree an Alt Text draft belongs to. Masters and layouts are kept by stable id so
/// deleting or reordering another tree cannot make the draft commit to a different one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltTextTree {
    Slides,
    Master(MasterId),
    Layout { master: MasterId, layout: LayoutId },
    Handout,
    NotesMaster,
}

/// A description typed into the Alt Text pane, with the text the document held when typing
/// started: an undo or another edit replaces the draft instead of overwriting it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltTextDraft {
    pub uid: u64,
    pub shape: u32,
    /// The shape tree the draft was typed in (slides, a master, a layout, handout or notes).
    pub target: AltTextTree,
    /// The slide the draft was typed on when `target` is `Slides`.
    pub slide: Option<SlideId>,
    pub base: String,
    pub text: String,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            brightness: Brightness::Light,
            tab: "Home".into(),
            ribbon_collapsed: false,
            view: ViewMode::Normal,
            notes: true,
            // Two lines of notes with the pane's padding: the height the pane stood at, and saved, in 0.19.
            notes_height: 78.0,
            thumbs_width: 236.0,
            pane: None,
            pane_width: 300.0,
            ruler: false,
            gridlines: false,
            handout_per_page: 6,
            guides: false,
            smart_guides: true,
            zoom: None,
            sorter_zoom: 1.0,
            recent: vec![],
            presenter_view: true,
            show_keep_cursor: false,
            ui_scale: 1.0,
            format_tab: "fill".into(),
            smartart_row: 0,
            grayscale: false,
            comment_focus: None,
            qat: qat::defaults(),
            alt_text_draft: None,
            alt_text_shown: false,
            language: crate::i18n::AUTO.into(),
        }
    }
}

/// The editor's zoom range (1 = 100 %).
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.1..=4.0;

const ZOOM_RUNGS: &[f64] = &[0.1, 0.25, 0.33, 0.5, 0.66, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

/// The editor's zoom policy, with 100 % expressed in the current display's device pixels.
// PLAN: plan error: shell-w4's view.zoomIn/view.zoomOut must step through state::editor_zoom_scheme instead of a second rungs table.
pub(crate) fn editor_zoom_scheme(pixels_per_point: f32) -> craft::behavior::ZoomScheme {
    let mut scheme = craft::behavior::ZoomScheme::PHOTOSHOP;
    scheme.rungs = ZOOM_RUNGS;
    scheme.max = f64::from(*ZOOM_RANGE.end());
    scheme.floor = craft::behavior::ZoomFloor::Fixed(f64::from(*ZOOM_RANGE.start()));
    scheme.with_hundred(f64::from(pixels_per_point))
}

impl UiState {
    /// The state with every value usable: `ui.json` is a file on disk, and a damaged or
    /// hand-edited one must not stop the window from opening. A zoom of 10,000 % asked the
    /// renderer for a texture larger than memory at start-up; panel sizes, scales and names are
    /// brought into range the same way, and the recent list is cut to its usual length.
    pub fn sanitized(mut self) -> UiState {
        let d = UiState::default();
        let within = |v: f32, lo: f32, hi: f32, default: f32| if v.is_finite() { v.clamp(lo, hi) } else { default };
        self.zoom = self.zoom.filter(|z| z.is_finite() && *z > 0.0).map(|z| z.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end()));
        self.sorter_zoom = within(self.sorter_zoom, 0.5, 3.0, d.sorter_zoom);
        self.ui_scale = within(self.ui_scale, 0.5, 3.0, d.ui_scale);
        self.notes_height = within(self.notes_height, 0.0, 2000.0, d.notes_height);
        self.thumbs_width = within(self.thumbs_width, 60.0, 1000.0, d.thumbs_width);
        self.pane_width = within(self.pane_width, 240.0, 520.0, d.pane_width);
        let short = |s: &String| s.len() <= 64;
        if !short(&self.tab) {
            self.tab = d.tab;
        }
        if !short(&self.format_tab) {
            self.format_tab = d.format_tab;
        }
        self.pane = self.pane.filter(short);
        // A language code this build doesn't offer (a release's catalogs in a local build, a newer
        // version's) is kept and follows the system until it is offered; anything else is reset.
        self.language = match crate::i18n::normalize_pref(&self.language) {
            Some(code) => code.into(),
            None if crate::i18n::well_formed_code(&self.language) => self.language.to_ascii_lowercase(),
            None => crate::i18n::AUTO.into(),
        };
        self.recent.retain(|p| !p.is_empty() && p.len() <= 4096 && !p.contains('\0'));
        self.recent.dedup();
        self.recent.truncate(RECENT_MAX);
        self
    }
}

/// How many recent files File › Open and Home list.
pub const RECENT_MAX: usize = 12;

/// The interface brightness saved in app settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Brightness {
    /// Light window surfaces.
    #[default]
    Light,
    /// Dark window surfaces.
    Dark,
}
