//! The DeckCraft engine façade.
//!
//! Every user-visible action is a command with a stable id (`slide.new`, `shape.insert`,
//! `text.insert`, `format.bold`…) and JSON parameters. The egui UI, the CLI, the control channel
//! and MCP all go through [`Session::execute`]. Pointer tools reduce to commands too, so every
//! gesture is journaled, undoable and replayable.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod cmd;
pub mod compare;
pub mod connect;
pub mod drawtable;
pub mod file_access;
pub mod fonts;
pub mod gif_export;
pub mod guard;
pub mod icons;
pub mod inkshape;
pub mod io;
pub mod keys;
pub mod links;
pub mod media_refs;
pub mod recovery;
pub mod sample;
pub mod sounds;
pub mod spell;
pub mod templates;
pub mod thesaurus;
pub mod tools;

use std::sync::Arc;

use deckcraft_model::{Presentation, Shape, ShapeId, Slide, SlideId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command};
pub use deckcraft_geom as geom;
pub use deckcraft_media as media;
pub use deckcraft_model as model;
pub use deckcraft_pdf as pdf;
pub use deckcraft_render as render;
pub use tools::{Mods, PointerEvent, PointerKind, ToolKind};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown command `{0}`")]
    UnknownCommand(String),
    #[error("command `{0}` is not available right now: {1}")]
    Disabled(String, String),
    #[error("invalid parameters for `{cmd}`: {msg}")]
    BadParams { cmd: String, msg: String },
    #[error("no active presentation")]
    NoDocument,
    #[error("{0}")]
    Other(String),
    #[error("internal error in `{0}` (the presentation was kept as it was): {1}")]
    Internal(String, String),
}

impl From<deckcraft_model::ModelError> for EngineError {
    fn from(e: deckcraft_model::ModelError) -> Self {
        EngineError::Other(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// Text being edited in place: a shape's body (or a table cell, or the slide's notes).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSel {
    pub shape: ShapeId,
    /// Selection anchor and caret: (paragraph, char).
    pub anchor: (usize, usize),
    pub caret: (usize, usize),
    /// Editing a table cell (row, col).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<(usize, usize)>,
    /// Editing the slide's speaker notes (shape is ignored).
    #[serde(default)]
    pub notes: bool,
    /// The caret position that sits at the end of a wrapped line (after End) rather than at the
    /// start of the next line. Ignored once the caret moves anywhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<(usize, usize)>,
}

impl TextSel {
    pub fn is_range(&self) -> bool {
        self.anchor != self.caret
    }
    pub fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        if self.anchor <= self.caret { (self.anchor, self.caret) } else { (self.caret, self.anchor) }
    }
    /// Is the caret drawn at the end of the line before (upstream), not the start of the next?
    pub fn at_line_end(&self) -> bool {
        self.line_end == Some(self.caret)
    }
}

/// Which shape tree is being edited: slides (normal), or a master/layout (Slide Master view).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Target {
    #[default]
    Slides,
    Master {
        master: usize,
    },
    Layout {
        master: usize,
        layout: usize,
    },
    /// The handout master (View ▸ Handout Master), a page at the notes size.
    Handout,
    /// The notes master (View ▸ Notes Master), a page at the notes size.
    NotesMaster,
}

impl Target {
    /// A notes-size master page (Handout or Notes Master view).
    pub fn is_page_master(self) -> bool {
        matches!(self, Target::Handout | Target::NotesMaster)
    }
}

/// The handout or notes master edited in that view.
pub fn page_master(doc: &Presentation, t: Target) -> Option<&Arc<deckcraft_model::Master>> {
    match t {
        Target::Handout => doc.handout_master.as_ref(),
        Target::NotesMaster => doc.notes_master.as_ref(),
        _ => None,
    }
}

pub fn page_master_mut(doc: &mut Presentation, t: Target) -> Option<&mut Arc<deckcraft_model::Master>> {
    match t {
        Target::Handout => doc.handout_master.as_mut(),
        Target::NotesMaster => doc.notes_master.as_mut(),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// Current slide index.
    pub slide: usize,
    /// Slides selected in the thumbnail pane / sorter (includes the current one when non-empty).
    pub slides: Vec<SlideId>,
    /// Selected shapes on the current slide (top-level or inside groups).
    pub shapes: Vec<ShapeId>,
    pub text: Option<TextSel>,
    /// Selected table cells: (table, (r0, c0), (r1, c1)).
    pub cells: Option<(ShapeId, (usize, usize), (usize, usize))>,
    /// Slide-list range last made with Shift-click: `(anchor, end)`. A further Shift-click extends from
    /// the anchor while the current slide is still `end`; moving to another slide drops it. Held as
    /// slide ids, so moving, inserting or deleting slides can't make it name other slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_anchor: Option<(SlideId, SlideId)>,
    pub target: Target,
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub label: String,
    pub doc: Arc<Presentation>,
    pub selection: Selection,
    /// The point type Edit Points remembered with `doc` (`ToolState::vertex_kind`).
    pub vertex_kind: Option<(ShapeId, usize, usize, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    pub limit: usize,
    /// Most memory (estimated bytes) the undo steps may keep beyond the current document;
    /// 0 means [`UNDO_BYTE_BUDGET`].
    pub byte_limit: usize,
    /// Estimated bytes each undo step keeps that the document after it doesn't share, by the
    /// step's document address.
    pub costs: std::collections::HashMap<usize, usize>,
}

/// A live pointer interaction: the document before it began (one undo step at the end).
#[derive(Clone, Debug)]
pub struct Interaction {
    pub label: String,
    pub doc: Arc<Presentation>,
    pub selection: Selection,
    /// The point type Edit Points remembered when it began.
    pub vertex_kind: Option<(ShapeId, usize, usize, String)>,
}

/// Text an input method is composing (#101): its preedit sits in the edited text body, at `start`
/// for `len` characters, until it is committed, replaced or cancelled. The presentation from
/// before it began makes the whole composition one undo step.
#[derive(Clone, Debug)]
pub struct Composition {
    /// Where the composed text starts: (paragraph, char).
    pub start: (usize, usize),
    /// Its length in characters (it never spans paragraphs).
    pub len: usize,
    /// The part the input method is converting, relative to `start` (drawn with a thicker line).
    pub active: Option<(usize, usize)>,
    /// The formatting the composed text is typed with (as `text.insert` would choose).
    pub props: Option<deckcraft_model::text::RunProps>,
    /// The presentation and selection before the composition began.
    pub before: Arc<Presentation>,
    pub before_selection: Selection,
}

#[derive(Clone, Debug)]
pub struct DocState {
    pub doc: Arc<Presentation>,
    pub selection: Selection,
    pub history: History,
    pub path: Option<String>,
    pub revision: u64,
    pub saved_doc: Arc<Presentation>,
    pub interaction: Option<Interaction>,
    pub uid: u64,
    pub title: String,
    /// Fonts the file's text uses that aren't installed, found when it was opened (empty for new
    /// documents); the app mentions them once.
    pub missing_fonts: Vec<String>,
    /// An input method's composition in progress ([`Composition`]).
    pub composition: Option<Composition>,
    /// Review › Compare in progress: the revised copy.
    pub compare: Option<compare::Compare>,
    /// The last Duplicate: where it happened and each original with its copy, so duplicating the
    /// copies again repeats how far they were moved, as in PowerPoint (#966).
    pub last_duplicate: Option<(usize, Target, Vec<(ShapeId, ShapeId)>)>,
    /// The list AutoFormat just started from a typed `* ` or `1. `, so Backspace right after
    /// can put the typed text back.
    pub auto_list: Option<cmd::text::AutoList>,
    /// The presentation and selection between a typed character and the AutoCorrect it set off,
    /// so the command's undo step splits in two and Undo takes back only the correction (#2184).
    pub autocorrected: Option<(Arc<Presentation>, Selection)>,
    /// The slide whose editor's consecutive notes changes share one undo step.
    pub notes_run: Option<SlideId>,
    notes_before: Option<Arc<Presentation>>,
}

static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A document id unique across processes, not just within this one: recovery entries are named
/// by it in a folder every running instance shares. Ids are this process's random base (see
/// [`recovery::instance_id`]) plus a counter.
fn next_uid() -> u64 {
    recovery::instance_id().wrapping_add(NEXT_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) & recovery::UID_MASK
}

/// A fresh numeric identity for a recovery entry (a take saved as its own presentation), from the
/// same counter as new documents so it cannot collide with a live presentation's entry.
pub fn next_document_uid() -> u64 {
    next_uid()
}

impl DocState {
    pub fn new(doc: Presentation, path: Option<String>, title: String) -> Self {
        let doc = Arc::new(doc);
        DocState {
            saved_doc: doc.clone(),
            doc,
            selection: Selection::default(),
            history: History { limit: 500, ..Default::default() },
            path,
            revision: 1,
            interaction: None,
            uid: next_uid(),
            title,
            missing_fonts: Vec::new(),
            composition: None,
            compare: None,
            last_duplicate: None,
            auto_list: None,
            autocorrected: None,
            notes_run: None,
            notes_before: None,
        }
    }
    pub fn is_dirty(&self) -> bool {
        !Arc::ptr_eq(&self.doc, &self.saved_doc)
    }
    pub fn title(&self) -> String {
        self.path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_stem())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.title.clone())
    }
    pub fn current_slide(&self) -> Option<&Slide> {
        self.doc.slides.get(self.selection.slide).map(|s| s.as_ref())
    }
    /// Shapes of the edited tree (current slide, or the master/layout in Slide Master view).
    pub fn shapes(&self) -> &[Shape] {
        shapes_of(&self.doc, &self.selection)
    }
    pub fn shape(&self, id: ShapeId) -> Option<&Shape> {
        deckcraft_model::find_shape(self.shapes(), id)
    }
    pub fn selected_shapes(&self) -> Vec<&Shape> {
        self.selection.shapes.iter().filter_map(|id| self.shape(*id)).collect()
    }
}

/// The page being edited: the slide size, or the notes size in Handout Master view.
pub fn page_size(st: &DocState) -> deckcraft_geom::Size {
    if st.selection.target.is_page_master() { st.doc.notes_size } else { st.doc.slide_size }
}

/// The handout or notes master as a one-master presentation at the notes page size, for drawing
/// it with the layout renderer.
pub fn master_page(doc: &Presentation, t: Target) -> Option<Presentation> {
    let m = page_master(doc, t)?.clone();
    let mut p = doc.clone();
    p.slide_size = doc.notes_size;
    p.masters = vec![m];
    p.slides.clear();
    Some(p)
}

/// The edited shape tree of a presentation, read without unsharing its slide or master.
pub fn shapes_of<'a>(doc: &'a Presentation, sel: &Selection) -> &'a [Shape] {
    match sel.target {
        Target::Slides => doc.slides.get(sel.slide).map(|s| s.shapes.as_slice()).unwrap_or(&[]),
        Target::Master { master } => doc.masters.get(master).map(|m| m.shapes.as_slice()).unwrap_or(&[]),
        Target::Handout | Target::NotesMaster => page_master(doc, sel.target).map(|m| m.shapes.as_slice()).unwrap_or(&[]),
        Target::Layout { master, layout } => doc.masters.get(master).and_then(|m| m.layouts.get(layout)).map(|l| l.shapes.as_slice()).unwrap_or(&[]),
    }
}

/// Mutable access to the edited shape tree of a presentation.
pub fn shapes_mut<'a>(doc: &'a mut Presentation, sel: &Selection) -> Option<&'a mut Vec<Shape>> {
    match sel.target {
        Target::Slides => doc.slides.get_mut(sel.slide).map(|s| &mut Arc::make_mut(s).shapes),
        Target::Master { master } => doc.masters.get_mut(master).map(|m| &mut Arc::make_mut(m).shapes),
        t @ (Target::Handout | Target::NotesMaster) => page_master_mut(doc, t).map(|m| &mut Arc::make_mut(m).shapes),
        Target::Layout { master, layout } => {
            doc.masters.get_mut(master).and_then(|m| Arc::make_mut(m).layouts.get_mut(layout)).map(|l| &mut l.shapes)
        }
    }
}

/// Engine preferences (the UI keeps its own).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    pub snap_to_grid: bool,
    pub grid_spacing: f64,
    pub smart_guides: bool,
    /// Ctrl+D / Paste offset.
    pub duplicate_offset: f64,
    pub autocorrect: bool,
    pub smart_quotes: bool,
    /// AutoCorrect options (Tools ▸ AutoCorrect): fix TWo INitial CApitals, capitalize the first
    /// letter of sentences and the names of days, fix accidental cAPS lOCK, and replace 1/2, 1/4
    /// and 3/4 with fraction characters; AutoFormat superscripts ordinals (1st) and starts
    /// bulleted and numbered lists (`* `, `1. `) as you type.
    pub ac_two_initials: bool,
    pub ac_sentence_caps: bool,
    pub ac_days: bool,
    pub ac_caps_lock: bool,
    pub ac_fractions: bool,
    pub ac_ordinals: bool,
    pub ac_lists: bool,
    /// Your own "replace … with …" entries; they win over the built-in list.
    pub ac_entries: Vec<(String, String)>,
    /// Built-in entries you deleted.
    pub ac_removed: Vec<String>,
    pub author: String,
    pub undo_limit: usize,
    /// Minutes between AutoRecover saves of unsaved presentations.
    pub recovery_minutes: f64,
    /// The unit the rulers, the Format pane and the size dialogs show (Preferences); the deck
    /// itself always stores points.
    pub units: deckcraft_geom::Unit,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            snap_to_grid: true,
            grid_spacing: 6.0,
            smart_guides: true,
            duplicate_offset: 12.0,
            autocorrect: true,
            smart_quotes: true,
            ac_two_initials: true,
            ac_sentence_caps: true,
            ac_days: true,
            ac_caps_lock: true,
            ac_fractions: true,
            ac_ordinals: true,
            ac_lists: true,
            ac_entries: Vec::new(),
            ac_removed: Vec::new(),
            author: "Presenter".into(),
            undo_limit: 500,
            recovery_minutes: 1.0,
            units: deckcraft_geom::Unit::Inches,
        }
    }
}

impl Prefs {
    /// The preferences with every value in a range the editor can use: `prefs.json` is a file
    /// on disk, and a hand-edited or damaged one (a zero grid, a huge paste offset or undo
    /// limit) must not break editing or exhaust memory. Out-of-range numbers take their
    /// defaults or the nearest usable value.
    pub fn sanitized(mut self) -> Prefs {
        let d = Prefs::default();
        let within = |v: f64, lo: f64, hi: f64, default: f64| if v.is_finite() { v.clamp(lo, hi) } else { default };
        self.grid_spacing =
            if self.grid_spacing.is_finite() && self.grid_spacing > 0.0 { self.grid_spacing.clamp(0.5, 1000.0) } else { d.grid_spacing };
        self.duplicate_offset = within(self.duplicate_offset, -1000.0, 1000.0, d.duplicate_offset);
        self.undo_limit = self.undo_limit.min(MAX_UNDO_LIMIT);
        self.recovery_minutes = within(self.recovery_minutes, 0.1, 24.0 * 60.0, d.recovery_minutes);
        if self.author.chars().count() > 256 {
            self.author = self.author.chars().take(256).collect();
        }
        self
    }
}

/// The most undo steps [`Prefs::undo_limit`] can keep.
pub const MAX_UNDO_LIMIT: usize = 10_000;

/// Things a command or tool asks the UI to do (open a dialog, show a pane, start the show…).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum UiRequest {
    Dialog {
        id: String,
        params: Value,
    },
    Pane {
        id: String,
    },
    StartShow {
        from: usize,
        /// Record timings and pen ink, rather than only playing the show.
        #[serde(default)]
        record: bool,
        /// Play the deck with the timings and narration already recorded, saving nothing.
        #[serde(default)]
        preview: bool,
    },
    Message {
        text: String,
    },
    PickFile {
        purpose: String,
    },
    /// Media playback for the UI host (`media.play` / `pause` / `stop` / `seek`): `action` is
    /// `play`, `pause`, `toggle`, `stop` or `seek`; `ms` the media time to start from / seek to.
    Media {
        action: String,
        shape: ShapeId,
        ms: Option<u64>,
    },
    /// Camera Format ▸ Camera ▸ Preview (`cameo.preview`). The UI host owns the camera source;
    /// `on` is `Some` for an explicit start/stop and `None` for a toggle, and `device` names the
    /// camera to open when present (omitting `device` preserves the currently selected camera).
    CameraPreview {
        on: Option<bool>,
        device: Option<String>,
    },
}

/// Playback state of a media shape as the UI host reports it (see [`Session::media_status`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaStatus {
    /// `loading`, `playing`, `paused` or `ended`.
    pub state: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// Why the media is silent / blank, when it can't be decoded.
    pub error: Option<String>,
}

/// Clipboard contents copied within the app.
/// The theme a copy drew with. The colours and the map stay apart, as in
/// `deckcraft_model::resolve::Ctx::color`: the map renames only `tx1`, `bg1`, `tx2` and `bg2`, and
/// a direct `dk1` keeps the theme's colour.
#[derive(Clone, Debug)]
pub struct SourceTheme {
    /// The theme's own colours, no colour map applied.
    pub colors: deckcraft_color::ColorScheme,
    pub color_map: Vec<(String, String)>,
    pub fonts: deckcraft_model::theme::FontScheme,
}

#[derive(Clone, Debug, Default)]
pub struct Clipboard {
    pub shapes: Vec<Shape>,
    /// The copied placeholders as they were, by id. `shapes` holds a slide's placeholders as
    /// regular shapes; a paste in Slide Master view takes these, which stay placeholders.
    pub placeholders: Vec<Shape>,
    pub slides: Vec<Slide>,
    /// Media the copied shapes/slides reference.
    pub media: Vec<deckcraft_model::MediaItem>,
    pub text: Option<deckcraft_model::TextBody>,
    pub plain: String,
    /// The theme the shapes were copied under, for Paste Special › Keep Source Formatting.
    pub source_theme: Option<SourceTheme>,
    /// How many times the shapes were pasted (each paste offsets further).
    pub pastes: u32,
}

/// How a host provides its camera-background model to a [`Session`]. Two callbacks, because a
/// status query must stay cheap: `name` answers from the file system, and only a preview pays for
/// `load` (verify 191 MB, parse the graph).
pub struct SegmenterLoader {
    /// The segmenter's name while a model is installed, worked out without hashing or parsing the
    /// file — `cameo.background.state` asks this on the UI thread. `None` when nothing is
    /// installed.
    pub name: Box<dyn Fn() -> Option<&'static str>>,
    /// Load and verify the installed model, or say why it cannot.
    pub load: Box<dyn Fn() -> std::result::Result<Box<dyn deckcraft_matte::Segmenter>, String>>,
    /// A cheap identity of the installed model file (size, modification time, inode…). A cached
    /// load failure is retried when it changes, so repairing the weights in place is adopted even
    /// when the file name and the cheap `name` answer stay the same.
    pub identity: Box<dyn Fn() -> Option<u64>>,
}

type TextEditTarget = (u64, usize, Target, ShapeId, Option<(usize, usize)>, bool);

#[derive(Clone)]
struct TextEditSession {
    target: TextEditTarget,
    before: Arc<DocState>,
    latest: Arc<Presentation>,
    journal_start: usize,
}

pub struct Session {
    docs: Vec<DocState>,
    active: Option<usize>,
    pub prefs: Prefs,
    pub journal: Vec<(String, Value)>,
    pub clipboard: Clipboard,
    pub ui_requests: Vec<UiRequest>,
    pub tool: tools::ToolState,
    pub(crate) untitled: u32,
    /// Format Painter: copied shape/text formatting and whether it stays on (double-click).
    pub painter: Option<(cmd::format::Painted, bool)>,
    /// Animation Painter: copied shape animations and whether it stays on (double-click).
    pub anim_painter: Option<(Vec<deckcraft_model::anim::Animation>, bool)>,
    /// Set as Default Shape: the look new shapes get.
    pub default_look: Option<cmd::format::Painted>,
    /// Nesting of commands run by commands: only the outermost one is an undo step and a journal
    /// entry.
    depth: u32,
    /// Crash-recovery folder (the app sets it; saving or closing a presentation removes its entry).
    pub recovery_dir: Option<std::path::PathBuf>,
    /// Media playback state, written by the UI host every frame (empty without a host).
    pub media_status: std::collections::HashMap<ShapeId, MediaStatus>,
    /// Live camera preview state, written by the UI host as its camera source reports it.
    pub camera_status: deckcraft_media::camera::CameraStatus,
    /// The camera the live preview has open, when one is.
    pub camera_device: Option<String>,
    /// Animated GIF pictures paused with `media.gifPlay` (the others play).
    pub gif_paused: std::collections::HashSet<ShapeId>,
    /// The host's camera-background segmenter. `None` until a host installs one (the CLI for an
    /// offscreen preview) or the loader below supplies one; commands that need it say so.
    segmenter: Option<Box<dyn deckcraft_matte::Segmenter>>,
    /// How the host finds a model when nobody installed a segmenter; see
    /// [`Session::set_segmenter_loader`].
    segmenter_loader: Option<SegmenterLoader>,
    /// Why the loader last failed. Kept so `cameo.background.state`, which the panels poll, does
    /// not re-verify the model file on every call; [`Session::clear_segmenter`] forgets it.
    segmenter_failed: Option<String>,
    /// What the host's cheap probe said when that failure was recorded (`None` = no model
    /// installed then). A probe that now disagrees means a model appeared or went away, and the
    /// loader is asked again: an MCP server that started before the user installed the model
    /// picks it up without a restart.
    segmenter_failed_probe: Option<&'static str>,
    /// The model identity the failure was recorded for (`None` = unknown). A repaired file keeps
    /// its name but changes this, so the loader is asked again without a restart.
    segmenter_failed_identity: Option<u64>,
    /// The cheap probe identity the loaded segmenter was built from.
    segmenter_identity: Option<u64>,
    /// Text keys follow the Mac (Option+arrows move by word, Cmd+arrows to the line or text
    /// ends) instead of Windows and Linux (Ctrl+arrows by word or paragraph). Defaults to the
    /// platform DeckCraft was built for.
    pub mac_keys: bool,
    /// Command panics caught by the guard (the document was rolled back); soak tests require 0.
    pub panics_caught: u64,
    /// Presentations a host read off the UI thread, waiting for `file.adopt` (by token).
    loaded: Vec<(u64, cmd::file::LoadedFile)>,
    next_loaded: u64,
    /// Compositions the application settled itself (see [`Session::composition_settles`]).
    composition_settles: u64,
    /// The matte of the last `cameo.backgroundPreview`, keyed by the frame's pixels. A panel that
    /// asks for the same frame again (a preview loop, a repeated CLI run) must not pay 2 s of
    /// inference a second time; a new segmenter, or a frame that changed, invalidates it.
    preview_matte: Option<(u64, deckcraft_matte::Matte)>,
    active_generation: u64,
    text_edit_session: Option<TextEditSession>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// Install the process panic hook and construct an empty session with default preferences,
    /// clipboard, tool state, and no active document.
    pub fn new() -> Self {
        guard::install_panic_hook();
        Session {
            docs: vec![],
            active: None,
            prefs: Prefs::default(),
            journal: vec![],
            clipboard: Clipboard::default(),
            ui_requests: vec![],
            tool: tools::ToolState::default(),
            untitled: 0,
            default_look: None,
            painter: None,
            anim_painter: None,
            depth: 0,
            recovery_dir: None,
            media_status: Default::default(),
            camera_status: Default::default(),
            camera_device: None,
            gif_paused: Default::default(),
            segmenter: None,
            segmenter_loader: None,
            segmenter_failed: None,
            segmenter_failed_probe: None,
            segmenter_failed_identity: None,
            segmenter_identity: None,
            mac_keys: cfg!(target_os = "macos"),
            panics_caught: 0,
            loaded: vec![],
            next_loaded: 0,
            composition_settles: 0,
            preview_matte: None,
            active_generation: 0,
            text_edit_session: None,
        }
    }
    /// Install (or replace) the camera-background segmenter. The host owns the model; the engine
    /// only runs `cameo.backgroundPreview` through it.
    pub fn set_segmenter(&mut self, segmenter: Box<dyn deckcraft_matte::Segmenter>) {
        self.segmenter = Some(segmenter);
        self.segmenter_failed = None;
        self.segmenter_failed_probe = None;
        self.segmenter_identity = self.probe_identity();
        self.preview_matte = None;
    }

    /// Hand the engine the host's way of finding its model. A desktop app that knows where the
    /// model lives (and that installing or removing it is out of the engine's hands) points the
    /// session at its loader once. Nothing is loaded until a preview asks: `cameo.background.state`
    /// only calls the cheap `name` probe, so a status query never stalls the UI thread on 191 MB.
    /// A load failure is remembered as an actionable sentence until [`Session::clear_segmenter`]
    /// (see also [`Session::sync_segmenter`]).
    pub fn set_segmenter_loader(&mut self, loader: SegmenterLoader) {
        self.segmenter_loader = Some(loader);
        self.clear_segmenter();
    }

    /// Load the host's segmenter if no one installed one. Returns the sentence to show when the
    /// host cannot provide a model; a session with neither a segmenter nor a loader is
    /// `Ok(())` and its commands name the missing model themselves.
    pub fn ensure_segmenter(&mut self) -> std::result::Result<(), String> {
        if self.segmenter.is_some() {
            // A segmenter loaded through the host's loader is stale once the host's cheap probe no
            // longer names a model, or names a different model identity (replaced while the
            // session ran). Drop it and ask the loader again instead of serving its cached matte.
            let via_loader = self.segmenter_loader.is_some();
            let (removed, replaced) =
                if via_loader { (self.probe_model().is_none(), self.segmenter_identity != self.probe_identity()) } else { (false, false) };
            if !removed && !replaced {
                return Ok(());
            }
            self.clear_segmenter();
        }
        // A model that appeared since the failure (installed while the app was running) is worth
        // another attempt; an unchanged probe keeps the remembered sentence instead of hashing the
        // file on every call.
        let probe = self.probe_model();
        let identity = self.probe_identity();
        if let Some(detail) = &self.segmenter_failed
            && self.segmenter_failed_probe == probe
            && self.segmenter_failed_identity == identity
        {
            return Err(detail.clone());
        }
        let Some(loader) = &self.segmenter_loader else { return Ok(()) };
        match (loader.load)() {
            Ok(segmenter) => {
                self.segmenter = Some(segmenter);
                self.segmenter_failed = None;
                self.segmenter_failed_probe = None;
                self.segmenter_failed_identity = None;
                // The identity captured before the load: the file may be replaced while it runs.
                self.segmenter_identity = identity;
                Ok(())
            }
            Err(detail) => {
                self.segmenter_failed = Some(detail.clone());
                self.segmenter_failed_probe = probe;
                self.segmenter_failed_identity = identity;
                Err(detail)
            }
        }
    }

    /// The host's cheap "is a model installed" answer, when it has one: a name, never a load.
    fn probe_model(&self) -> Option<&'static str> {
        self.segmenter_loader.as_ref().and_then(|loader| (loader.name)())
    }

    /// The host's cheap model identity, when it has one: a stat, never a load.
    fn probe_identity(&self) -> Option<u64> {
        self.segmenter_loader.as_ref().and_then(|loader| (loader.identity)())
    }

    /// Drop the segmenter (the model was removed or failed verification) and the remembered
    /// failure, so the next command asks the loader again.
    pub fn clear_segmenter(&mut self) {
        self.segmenter = None;
        self.segmenter_failed = None;
        self.segmenter_failed_probe = None;
        self.segmenter_failed_identity = None;
        self.segmenter_identity = None;
        self.preview_matte = None;
    }

    /// The matte of an identical frame from the last preview, if the segmenter has not changed
    /// since. `key` is a hash of the frame's pixels (see [`preview_key`]).
    pub(crate) fn cached_preview_matte(&self, key: u64) -> Option<deckcraft_matte::Matte> {
        match &self.preview_matte {
            Some((cached, matte)) if *cached == key => Some(matte.clone()),
            _ => None,
        }
    }

    /// Remember the matte a preview just computed, so the same frame is not segmented twice.
    pub(crate) fn cache_preview_matte(&mut self, key: u64, matte: deckcraft_matte::Matte) {
        self.preview_matte = Some((key, matte));
    }

    /// Forget a loaded segmenter or a remembered failure that disagrees with the host's model
    /// state. `ready` is what the host's model panel reports; a host calls this where it learns
    /// the model was installed or removed, then the next command asks the loader again.
    pub fn sync_segmenter(&mut self, ready: bool) {
        let stale = if ready { self.segmenter_failed.is_some() } else { self.segmenter.is_some() };
        if stale {
            self.clear_segmenter();
        }
    }

    /// The segmenter's name, for `cameo.background.state`: the loaded one, else the host's cheap
    /// "is a model installed" probe. This never loads the model, so a status query cannot stall
    /// the caller; a preview does the loading.
    pub fn segmenter_name(&self) -> Option<&'static str> {
        if let Some(segmenter) = &self.segmenter {
            if self.segmenter_loader.is_some() && self.probe_model().is_none() {
                return None;
            }
            return Some(segmenter.name());
        }
        self.probe_model()
    }

    pub(crate) fn segmenter_mut(&mut self) -> Option<&mut (dyn deckcraft_matte::Segmenter + 'static)> {
        self.segmenter.as_deref_mut()
    }

    /// Hand over a presentation read on another thread ([`cmd::file::read_presentation_file`]);
    /// `file.adopt` with the returned token adds it as a document, through the command path like
    /// `file.open` (journaled, panic-guarded). Only the latest few wait; older ones are dropped.
    pub fn stage_loaded(&mut self, f: cmd::file::LoadedFile) -> u64 {
        const KEEP: usize = 4;
        self.next_loaded = self.next_loaded.wrapping_add(1);
        if self.loaded.len() >= KEEP {
            self.loaded.remove(0);
        }
        self.loaded.push((self.next_loaded, f));
        self.next_loaded
    }
    /// The staged presentation for `token`, removed from the session.
    pub(crate) fn take_loaded(&mut self, token: u64) -> Option<cmd::file::LoadedFile> {
        let i = self.loaded.iter().position(|(t, _)| *t == token)?;
        Some(self.loaded.remove(i).1)
    }
    /// A session with one new presentation open.
    pub fn with_new() -> Self {
        let mut s = Self::new();
        let _ = s.execute("file.new", &Value::Null);
        s
    }
    pub fn documents(&self) -> &[DocState] {
        &self.docs
    }
    pub fn active_index(&self) -> Option<usize> {
        self.active
    }
    pub fn active(&self) -> Option<&DocState> {
        self.active.and_then(|i| self.docs.get(i))
    }
    pub fn active_mut(&mut self) -> Option<&mut DocState> {
        self.active.and_then(|i| self.docs.get_mut(i))
    }
    pub fn doc(&self) -> Result<&DocState> {
        self.active().ok_or(EngineError::NoDocument)
    }
    pub fn doc_mut(&mut self) -> Result<&mut DocState> {
        self.active_mut().ok_or(EngineError::NoDocument)
    }
    pub fn set_active(&mut self, i: usize) {
        let was = self.active().map(|d| d.uid);
        if i < self.docs.len() {
            self.active = Some(i);
        }
        self.forget_vertex_kind_unless(was);
    }
    pub fn add_document(&mut self, d: DocState) -> usize {
        let was = self.active().map(|d| d.uid);
        self.docs.push(d);
        self.active = Some(self.docs.len() - 1);
        self.forget_vertex_kind_unless(was);
        self.docs.len() - 1
    }
    pub fn close_document(&mut self, i: usize) {
        let was = self.active().map(|d| d.uid);
        if i < self.docs.len() {
            let d = self.docs.remove(i);
            if let Some(dir) = &self.recovery_dir {
                recovery::discard(dir, d.uid);
            }
            self.active = if self.docs.is_empty() { None } else { Some(i.min(self.docs.len() - 1)) };
        }
        self.forget_vertex_kind_unless(was);
    }
    /// The point type Edit Points remembers names a shape of the active document, and another
    /// document can have a shape with the same id: a change of active document forgets it.
    fn forget_vertex_kind_unless(&mut self, was: Option<u64>) {
        if self.active().map(|d| d.uid) != was {
            self.tool.vertex_kind = None;
            self.active_generation = self.active_generation.wrapping_add(1);
            self.text_edit_session = None;
            for st in &mut self.docs {
                st.notes_run = None;
                st.notes_before = None;
            }
        }
    }
    pub fn next_untitled(&mut self) -> String {
        self.untitled += 1;
        format!("Presentation{}", self.untitled)
    }

    /// Nesting of commands currently running; 1 is the outermost command.
    pub(crate) fn command_depth(&self) -> u32 {
        self.depth
    }

    /// Run command `id`. A panic inside it becomes [`EngineError::Internal`] and leaves the
    /// presentation as it was.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value> {
        self.guarded(id, |s| s.execute_unguarded(id, params))
    }

    /// Resolve and run a command, settling composition first, checking eligibility, rolling back a
    /// failed outer command, and committing the resulting undo entry or journal record.
    fn execute_unguarded(&mut self, id: &str, params: &Value) -> Result<Value> {
        let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.into()))?;
        // Only a valid batch may clear boundaries: a malformed batch is refused before it runs,
        // so a live text-edit boundary must survive for cancellation to restore the text.
        let batch_valid = id != "edit.batch"
            || params
                .get("commands")
                .and_then(Value::as_array)
                .is_some_and(|commands| commands.len() <= 10_000 && commands.iter().all(|c| c.get("id").and_then(Value::as_str).is_some()));
        if self.depth == 0 && batch_valid {
            let text_input = matches!(
                id,
                "text.edit"
                    | "text.exit"
                    | "text.insert"
                    | "text.delete"
                    | "text.compose"
                    | "text.commit"
                    | "text.deleteSurrounding"
                    | "text.move"
                    | "text.select"
                    | "text.selectAll"
                    | "text.selectWord"
                    | "text.selectParagraph"
            );
            if !self.text_boundary_matches() || (!text_input && (spec.undoable || spec.journal)) {
                self.text_edit_session = None;
            }
            if ((spec.undoable && id != "slide.notes") || matches!(id, "edit.undo" | "edit.redo"))
                && let Some(st) = self.active_mut()
            {
                st.notes_run = None;
                st.notes_before = None;
            }
        }
        // Any other edit (or a click, a key, undo) settles an input method's composition first.
        if batch_valid && self.depth == 0 && (spec.journal || spec.undoable) && !matches!(id, "text.compose" | "text.commit") {
            self.settle_composition();
        }
        if let Err(e) = (spec.enabled)(self) {
            // A command told which shapes to act on doesn't depend on what is selected.
            let named = (e == cmd::NOTHING_SELECTED || e == cmd::SELECT_TWO || e == cmd::merge::IN_GROUP)
                && (params.get("ids").is_some() || params.get("id").is_some());
            if !named {
                return Err(EngineError::Disabled(id.into(), e));
            }
        }
        if id == "edit.batch" && batch_valid {
            // Settle a live resize before capturing the batch undo snapshot, so refitted text
            // is part of the snapshot the command records.
            self.complete_pointer_drag()?;
        }
        let before = self.active().map(|d| (d.uid, d.doc.clone(), d.selection.clone()));
        let vertex_kind = self.tool.vertex_kind.clone();
        let outer = self.depth == 0;
        self.depth += 1;
        let r = (spec.run)(self, params);
        self.depth -= 1;
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                // A command made of several edits can fail after some of them went through; the
                // outermost one puts the presentation back, so a failed command changes nothing.
                if outer
                    && let (Some((uid, old, sel)), Some(st)) = (before, self.active_mut())
                    && st.uid == uid
                    && !Arc::ptr_eq(&old, &st.doc)
                {
                    st.doc = old;
                    st.selection = sel;
                    st.revision += 1;
                }
                if outer {
                    self.tool.vertex_kind = vertex_kind;
                    if let Some(st) = self.active_mut() {
                        st.autocorrected = None;
                    }
                }
                return Err(e);
            }
        };
        if let Some(st) = self.active_mut() {
            clamp_selection(st);
        }
        let autocorrected = if outer { self.active_mut().and_then(|st| st.autocorrected.take()) } else { None };
        if let (Some((uid, old, sel)), Some(st)) = (before, self.active_mut())
            && st.uid == uid
            && !Arc::ptr_eq(&old, &st.doc)
            && st.interaction.is_none()
            && spec.undoable
            && outer
        {
            let joins_notes = id == "slide.notes"
                && st.notes_run.is_some()
                && st.notes_before.as_ref().is_some_and(|first| st.history.undo.last().is_some_and(|e| Arc::ptr_eq(first, &e.doc)));
            if joins_notes {
                st.history.redo.clear();
                if let Some(first) = &st.notes_before {
                    st.history.costs.insert(Arc::as_ptr(first) as usize, undo_cost(first, &st.doc));
                }
            } else {
                let notes_before = (id == "slide.notes" && st.notes_run.is_some()).then(|| old.clone());
                push_undo(st, HistoryEntry { label: spec.label.to_string(), doc: old, selection: sel, vertex_kind: vertex_kind.clone() });
                st.notes_before = notes_before;
                // The text as typed, before AutoCorrect changed it: its own step, undone first.
                if let Some((doc, selection)) = autocorrected.filter(|(doc, _)| !Arc::ptr_eq(doc, &st.doc)) {
                    push_undo(st, HistoryEntry { label: "AutoCorrect".into(), doc, selection, vertex_kind });
                }
            }
        }
        if spec.journal && outer {
            self.journal.push((id.to_string(), params.clone()));
            if self.journal.len() > 10_000 {
                self.journal.drain(..1000);
                if let Some(boundary) = &mut self.text_edit_session {
                    boundary.journal_start = boundary.journal_start.saturating_sub(1000);
                }
            }
        }
        if outer {
            self.advance_text_boundary();
        }
        Ok(if outer { self.with_editing(id, r) } else { r })
    }

    /// In Slide Master / layout (or handout / notes master) view the insert commands edit the
    /// master or layout, not a slide; their answer says so with `editing: {kind, name}`, as
    /// `slide.inspect` does. Nothing is added on slides, so those answers stay as they were.
    fn with_editing(&self, id: &str, mut r: Value) -> Value {
        let inserts = id.starts_with("insert.") || matches!(id, "shape.insert" | "shape.freeform" | "shape.connect" | "slide.new");
        let (true, Some(st), Some(o)) = (inserts, self.active(), r.as_object_mut()) else { return r };
        let doc = &st.doc;
        let edited = match st.selection.target {
            Target::Master { master } => doc.masters.get(master).map(|m| ("master", m.name.clone())),
            Target::Layout { master, layout } => doc.masters.get(master).and_then(|m| m.layouts.get(layout)).map(|l| ("layout", l.name.clone())),
            t @ (Target::Handout | Target::NotesMaster) => {
                page_master(doc, t).map(|m| (if matches!(t, Target::Handout) { "handout" } else { "notesMaster" }, m.name.clone()))
            }
            Target::Slides => None,
        };
        if let Some((kind, name)) = edited {
            o.entry("editing").or_insert_with(|| serde_json::json!({"kind": kind, "name": name}));
        }
        r
    }

    pub fn commands(&self) -> Vec<CommandInfo> {
        command_specs().iter().map(|c| c.info(self)).collect()
    }

    /// Mutate the active presentation (copy-on-write) and bump the revision.
    pub fn edit<T>(&mut self, f: impl FnOnce(&mut Presentation, &mut Selection) -> Result<T>) -> Result<T> {
        let st = self.doc_mut()?;
        let mut doc = (*st.doc).clone();
        let mut sel = st.selection.clone();
        let r = f(&mut doc, &mut sel)?;
        cmd::arrange::refit_groups(&st.doc, &mut doc);
        connect::reroute(&mut doc, &sel);
        st.doc = Arc::new(doc);
        st.selection = sel;
        st.revision += 1;
        Ok(r)
    }

    /// Keep an input method's composition as it stands (#101): its text stays and the whole
    /// composition becomes one undo step. Nothing happens without one.
    ///
    /// This is also how the input method's own commit ends a composition: the platform has
    /// already finished that one, so it must not ask for an interrupt.
    pub fn end_composition(&mut self) {
        let vertex_kind = self.tool.vertex_kind.clone();
        let Some(st) = self.active_mut() else { return };
        let Some(c) = st.composition.take() else { return };
        if !Arc::ptr_eq(&c.before, &st.doc) {
            push_undo(st, HistoryEntry { label: "Type Text".into(), doc: c.before, selection: c.before_selection, vertex_kind });
        }
    }

    /// Settle a composition because the application did something else (a click, a key, a
    /// command, a target change) rather than because the input method committed it.
    ///
    /// The platform still holds its own copy of that composition, so a host must publish one
    /// `should_interrupt_composition` for each increment of [`Self::composition_settles`]: the
    /// backend then cancels it instead of committing its text into whatever is selected next.
    pub fn settle_composition(&mut self) {
        if self.active().is_some_and(|d| d.composition.is_some()) {
            self.composition_settles = self.composition_settles.wrapping_add(1);
        }
        self.end_composition();
    }

    /// How many compositions the application settled itself (clicks, keys, other commands).
    ///
    /// A host compares this with the value it last published; every increment is one platform
    /// composition that must be interrupted. The input method's own commits do not count.
    pub fn composition_settles(&self) -> u64 {
        self.composition_settles
    }

    /// Change only the selection (no undo step).
    pub fn select(&mut self, f: impl FnOnce(&Presentation, &mut Selection)) -> Result<()> {
        let st = self.doc_mut()?;
        let doc = st.doc.clone();
        // A caret placed anywhere starts downstream; only End puts it back at a line's end.
        if let Some(t) = st.selection.text.as_mut() {
            t.line_end = None;
        }
        let owner = |sel: &Selection| sel.text.as_ref().map(|t| (sel.slide, sel.target, t.shape, t.cell, t.notes));
        let before = owner(&st.selection);
        let slide_before = st.selection.slide;
        f(&doc, &mut st.selection);
        clamp_selection(st);
        if st.selection.slide != slide_before {
            st.notes_run = None;
            st.notes_before = None;
        }
        st.revision += 1;
        // A composition belongs to the text body it began in: leaving that body settles it.
        if st.composition.is_some() && owner(&st.selection) != before {
            self.settle_composition();
        }
        if self.text_target() != self.text_edit_session.as_ref().map(|b| b.target) {
            self.text_edit_session = None;
        }
        Ok(())
    }
}

/// Keep the selection pointing at things that exist.
fn clamp_selection(st: &mut DocState) {
    let n = st.doc.slides.len();
    if n == 0 {
        st.selection.slide = 0;
    } else if st.selection.slide >= n {
        st.selection.slide = n - 1;
    }
    let ids: Vec<ShapeId> = st.selection.shapes.iter().copied().filter(|id| st.shape(*id).is_some()).collect();
    st.selection.shapes = ids;
    if let Some(t) = &st.selection.text
        && !t.notes
        && st.shape(t.shape).is_none()
    {
        st.selection.text = None;
    }
    let slides: Vec<SlideId> = st.selection.slides.iter().copied().filter(|id| st.doc.slide(*id).is_some()).collect();
    st.selection.slides = slides;
    match st.selection.target {
        Target::Master { master } if master >= st.doc.masters.len() => st.selection.target = Target::Slides,
        t @ (Target::Handout | Target::NotesMaster) if page_master(&st.doc, t).is_none() => st.selection.target = Target::Slides,
        Target::Layout { master, layout } if st.doc.masters.get(master).is_none_or(|m| layout >= m.layouts.len()) => {
            st.selection.target = Target::Slides
        }
        _ => {}
    }
}

/// Default for [`History::byte_limit`].
pub const UNDO_BYTE_BUDGET: usize = 256 << 20;

/// A rough size of a text body in memory: its paragraphs and runs, at their inline struct sizes.
fn text_cost(t: &deckcraft_model::text::TextBody) -> usize {
    use deckcraft_model::text::{Paragraph, Run};
    let (para, run) = (std::mem::size_of::<Paragraph>(), std::mem::size_of::<Run>());
    t.paragraphs.iter().map(|p| para + p.runs.iter().map(|r| run + r.text.len()).sum::<usize>()).sum()
}

/// A rough size of comments in memory, replies included.
fn comments_cost(cs: &[deckcraft_model::Comment], depth: usize) -> usize {
    let kids = |c: &deckcraft_model::Comment| if depth < 64 { comments_cost(&c.replies, depth + 1) } else { 0 };
    cs.iter().map(|c| 256 + c.author.len() + c.initials.len() + c.text.len() + c.date.len() + kids(c)).sum()
}

/// A rough size of a slide's own data besides its shapes: notes, comments, tags and kept XML,
/// all copied with the slide when an edit changes it.
fn slide_extra_cost(s: &deckcraft_model::Slide) -> usize {
    text_cost(&s.notes)
        + comments_cost(&s.comments, 0)
        + s.name.len()
        + s.tags.iter().map(|(k, v)| 48 + k.len() + v.len()).sum::<usize>()
        + s.raw_ext.as_ref().map_or(0, String::len)
}

/// A rough size of a shape in memory: the struct, its text and kept XML, its children.
fn shape_cost(sh: &deckcraft_model::Shape, depth: usize) -> usize {
    let text: usize = sh.text.as_ref().map_or(0, text_cost);
    let kids: usize = if depth < 64 { sh.children().iter().map(|c| shape_cost(c, depth + 1)).sum() } else { 0 };
    let ink: usize = match &sh.kind {
        deckcraft_model::ShapeKind::Ink { strokes } => strokes
            .iter()
            .map(|st| std::mem::size_of::<deckcraft_model::InkStroke>() + st.points.capacity() * std::mem::size_of::<(f64, f64, f32)>())
            .sum(),
        _ => 0,
    };
    768 + text + ink + sh.raw_ext.as_ref().map_or(0, String::len) + kids
}

fn shapes_cost(shapes: &[deckcraft_model::Shape]) -> usize {
    shapes.iter().map(|s| shape_cost(s, 0)).sum()
}

/// Estimated bytes `doc` keeps alive that `newer` doesn't share: its slides, masters and media
/// that aren't the same allocations (undo steps share everything an edit didn't touch).
pub fn undo_cost(doc: &Presentation, newer: &Presentation) -> usize {
    use std::collections::HashSet;
    let slides: HashSet<*const deckcraft_model::Slide> = newer.slides.iter().map(Arc::as_ptr).collect();
    let masters: HashSet<*const deckcraft_model::Master> = newer.masters.iter().map(Arc::as_ptr).collect();
    let media: HashSet<*const Vec<u8>> = newer.media.iter().map(|m| Arc::as_ptr(&m.data)).collect();
    let mut n = 64 * doc.slides.len();
    for s in doc.slides.iter().filter(|s| !slides.contains(&Arc::as_ptr(s))) {
        n += 512 + shapes_cost(&s.shapes) + slide_extra_cost(s);
    }
    for m in doc.masters.iter().filter(|m| !masters.contains(&Arc::as_ptr(m))) {
        n += 4096 + shapes_cost(&m.shapes) + m.layouts.iter().map(|l| 512 + shapes_cost(&l.shapes)).sum::<usize>();
    }
    for m in doc.media.iter().filter(|m| !media.contains(&Arc::as_ptr(&m.data))) {
        n += m.data.len();
    }
    n
}

pub(crate) fn push_undo(st: &mut DocState, e: HistoryEntry) {
    let h = &mut st.history;
    h.costs.insert(Arc::as_ptr(&e.doc) as usize, undo_cost(&e.doc, &st.doc));
    h.undo.push(e);
    h.redo.clear();
    if h.undo.len() > h.limit.max(1) {
        h.undo.remove(0);
    }
    // Memory too: drop the oldest steps while the kept ones pass the budget (the newest always
    // stays, however big). A deck-wide edit keeps a copy of every slide, so 500 of them on a big
    // deck could hold hundreds of copies.
    let budget = if h.byte_limit == 0 { UNDO_BYTE_BUDGET } else { h.byte_limit };
    let cost = |h: &History, e: &HistoryEntry| h.costs.get(&(Arc::as_ptr(&e.doc) as usize)).copied().unwrap_or(0);
    let mut total: usize = h.undo.iter().map(|e| cost(h, e)).sum();
    let mut drop = 0;
    while total > budget && drop + 1 < h.undo.len() {
        total -= cost(h, &h.undo[drop]);
        drop += 1;
    }
    if drop > 0 {
        h.undo.drain(..drop);
    }
    // Costs of steps that are gone (dropped, or redo steps cleared above).
    if h.costs.len() > h.undo.len() + 16 {
        let live: std::collections::HashSet<usize> = h.undo.iter().chain(h.redo.iter()).map(|e| Arc::as_ptr(&e.doc) as usize).collect();
        h.costs.retain(|k, _| live.contains(k));
    }
}

#[cfg(test)]
mod soak_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_keys;

/// The kind of atomic replacement in the current edited text body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextReplaceKind {
    /// Typed input, including typed AutoCorrect.
    Typed,
    /// Live composition input.
    Composing,
    /// Committed composition input.
    Committed,
    /// Pasted text.
    Pasted,
    /// Deleted surrounding text, preserving live composition.
    Deleted,
}

/// The actual flattened inserted range and authoritative selection after replacement.
#[derive(Clone, Debug, PartialEq)]
pub struct TextReplaceResult {
    /// The resulting inserted or marked character range.
    pub range: std::ops::Range<usize>,
    /// The complete authoritative text selection.
    pub selection: TextSel,
}

impl Session {
    /// Atomically replaces character offsets in the current flattened edited body.
    /// Restores text, selection, composition and history on error.
    pub fn replace_text_range(&mut self, range: std::ops::Range<usize>, text: &str, kind: TextReplaceKind) -> Result<TextReplaceResult> {
        let before = self.doc()?.clone();
        let boundary = self.text_edit_session.clone();
        let journal = self.journal.clone();
        let settles = self.composition_settles;
        let depth = self.depth;
        let mut output = None;
        let result = self.guarded("text.replaceRange", |s| {
            s.begin_text_edit_session()?;
            // PLAN: assumed cmd::text::replace_text_range(&mut Session, Range<usize>, &str, TextReplaceKind) -> Result<TextReplaceResult> (shell-w9)
            output = Some(cmd::text::replace_text_range(s, range, text, kind)?);
            s.advance_text_boundary();
            Ok(Value::Null)
        });
        if let Err(error) = result {
            if let Some(st) = self.active_mut()
                && st.uid == before.uid
            {
                *st = before;
            }
            self.depth = depth;
            self.text_edit_session = boundary;
            self.journal = journal;
            self.composition_settles = settles;
            return Err(error);
        }
        output.ok_or_else(|| EngineError::Internal("text.replaceRange".into(), "missing replacement result".into()))
    }
}

impl Session {
    /// Opens an idempotent text edit boundary for the current document and target.
    /// Includes any original composition snapshot without adding an undo entry.
    pub fn begin_text_edit_session(&mut self) -> Result<()> {
        let target = self.text_target().ok_or_else(|| cmd::bad("text", cmd::NO_TEXT_POINT))?;
        if self.text_boundary_matches() {
            return Ok(());
        }
        let mut before = self.doc()?.clone();
        let latest = before.doc.clone();
        if let Some(composition) = before.composition.take() {
            before.doc = composition.before;
            before.selection = composition.before_selection;
        }
        self.text_edit_session = Some(TextEditSession { target, before: Arc::new(before), latest, journal_start: self.journal.len() });
        Ok(())
    }
}

impl Session {
    /// Finishes the current text edit boundary, optionally restoring only its edits.
    /// Never crosses a sealed document or target boundary.
    pub fn finish_text_edit_session(&mut self, cancel: bool) -> Result<()> {
        let matches = self.text_boundary_matches();
        let Some(boundary) = self.text_edit_session.take() else { return Ok(()) };
        if !matches {
            return Ok(());
        }
        if !cancel {
            self.settle_composition();
            return Ok(());
        }
        if self.active().is_some_and(|st| st.composition.is_some()) {
            self.composition_settles = self.composition_settles.wrapping_add(1);
        }
        let st = self.doc_mut()?;
        if !Arc::ptr_eq(&st.doc, &boundary.before.doc) {
            st.doc = boundary.before.doc.clone();
            st.selection = boundary.before.selection.clone();
            st.history = boundary.before.history.clone();
            st.composition = boundary.before.composition.clone();
            st.auto_list = boundary.before.auto_list.clone();
            st.notes_run = None;
            st.notes_before = None;
            st.revision = st.revision.wrapping_add(1);
            self.journal.truncate(boundary.journal_start);
        }
        Ok(())
    }
}

impl Session {
    /// Returns the generation of actual active-document transitions.
    /// Same-active and invalid requests leave the generation unchanged.
    pub fn active_generation(&self) -> u64 {
        self.active_generation
    }

    fn text_target(&self) -> Option<TextEditTarget> {
        let st = self.active()?;
        let t = st.selection.text.as_ref()?;
        Some((st.uid, st.selection.slide, st.selection.target, if t.notes { ShapeId::default() } else { t.shape }, t.cell, t.notes))
    }

    fn text_boundary_matches(&self) -> bool {
        self.text_edit_session
            .as_ref()
            .is_some_and(|b| self.text_target() == Some(b.target) && self.active().is_some_and(|st| Arc::ptr_eq(&st.doc, &b.latest)))
    }

    fn advance_text_boundary(&mut self) {
        let target = self.text_target();
        let latest = self.active().map(|st| st.doc.clone());
        if let Some(boundary) = &mut self.text_edit_session {
            if Some(boundary.target) == target {
                if let Some(latest) = latest {
                    boundary.latest = latest;
                }
            } else {
                self.text_edit_session = None;
            }
        }
    }
}
