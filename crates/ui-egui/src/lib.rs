//! DeckCraft's presentation frontend over the engine and Craft's window shell.
//!
//! Ribbon actions, shortcuts, the palette and automation share [`SlideApp::run`].
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

/// DeckCraft's identity for the update prompt and installed application menu.
#[cfg(not(target_arch = "wasm32"))]
pub const UPDATE_APP: craft::update::app::App = craft::update::app::App {
    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.deckcraft.png")),
    accent: Some([0xf0, 0x7a, 0x1e]),
    ..craft::update::suite::DECKCRAFT
};

pub mod backstage;
pub mod canvas;
pub mod control;
pub mod dialogs;
pub mod doc_window;
pub mod eyedropper;
pub mod flavor;
pub mod framework;
pub mod icons;
pub mod media;
pub mod menus;
pub mod opening;
pub mod os_window;
pub mod panels;
/// Platform choices supplied by native and browser entry points.
pub mod platform;
pub mod presenter;
/// Presenter content shared with the browser popup.
pub mod presenter_view;
pub mod ribbon;
pub mod settings;
pub mod show;
pub mod sorter;
pub mod status;
pub mod textures;
pub mod theme;
/// Document thumbnail sources shared by the editor and show views.
pub mod thumb_source;
pub mod toast;
pub mod uifonts;

mod app;
mod icon_sheet;
mod services;
mod state;

use std::collections::HashMap;

use deckcraft_engine::{Session, Target, UiRequest};
use deckcraft_model::{LayoutId, MasterId, SlideId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(test)]
use app::web_image_files;
pub use app::{AppError, key_name};
use canvas::preview;
pub use canvas::squiggles;
#[cfg(not(target_arch = "wasm32"))]
use dialogs::updates_ui;
pub use panels as panes;
pub use panels::{animtimeline, fillui, notes, selpane, thumbs};
pub use platform::Platform;
pub use ribbon::qat;
pub use services::Services;
use state::FilePlace;
pub use state::{Brightness, RECENT_MAX, UiState, ViewMode, ZOOM_RANGE};

/// The presentation and stable place captured when a file request started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileTarget {
    Absent,
    Document { doc: u64, place: FilePlace },
}

/// A ticket keeps its operation and destination even when the active document changes.
struct PendingFile {
    ticket: craft::host::PickId,
    operation: app::FileOperation,
    target: FileTarget,
}

/// Measurements exposed by the window's performance display.
pub struct Perf {
    /// Time spent laying out and painting the app, in milliseconds.
    pub frame_ms: f64,
    /// Time spent rendering the slide picture, in milliseconds.
    pub render_ms: f64,
}

/// Playhead for the in-canvas animation preview.
struct AnimPreview {
    uid: u64,
    slide: usize,
    /// Editing replaces this slide and ends its preview.
    slide_ptr: usize,
    started: Option<f64>,
    from: f64,
    elapsed: f64,
    held: Option<f64>,
    timeline: deckcraft_anim::Timeline,
}

/// The app identity to which the runtime's injected input belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InputTarget {
    documents: usize,
    active: Option<u64>,
    slide: Option<usize>,
    view: ViewMode,
    zoom: Option<u32>,
    canvas: Option<[u32; 4]>,
    canvas_scale: u32,
    dialog: Option<craft::ui::dialog::DialogId>,
    palette_open: bool,
    palette_state: Option<egui::Id>,
    backstage: Option<egui::Id>,
    ribbon_tab: egui::Id,
    ribbon_collapsed: bool,
    ribbon_scroll: u64,
    show: Option<show::ShowInputState>,
    opening: Option<u64>,
}

/// Presentation sessions and the transient state of their window.
pub struct SlideApp {
    /// Shared services also installed on the window context.
    pub(crate) host: craft::host::Host,
    control: Option<craft::automation::control::ControlChannel>,
    autosave: Option<craft::platform::autosave::Autosave>,
    notices: craft::ui::notices::NoticeCenter,
    palette_open: bool,
    palette_recents: Vec<craft::ui::runtime::commands::CommandRef>,
    palette_state: craft::ui::patterns::panels::PaletteState,
    /// Guide selection scoped to the active document and its guide list.
    pub(crate) guide_selection: canvas::guides::GuideSelection,
    catalog: craft::ui::runtime::commands::AppCatalog,
    injected_target: Option<InputTarget>,
    /// The frame a trackpad twist last turned the selection in; a repeat pass of that frame carries no
    /// twist and must not end the gesture.
    twist_frame: Option<u64>,
    /// The slide text editor that already asked for the keyboard; it asks once per edit session, so a
    /// later click on a ribbon control keeps its focus.
    clock: craft::platform::clock::Clock,
    /// The token-size configuration keeps one identity across frames.
    root: craft::ui::runtime::env::RootEnv,
    #[cfg(not(target_arch = "wasm32"))]
    opening_jobs: opening::OpeningJobs,
    /// Dialog requests and their active operations.
    pub(crate) dialogs: dialogs::DialogState,
    /// Format pane's transient expansion and focus state.
    pub format_pane: panels::format_shape::FormatPaneState,
    /// Animation pane's transient selection and focus state.
    pub anim_pane: panels::animation::AnimPaneState,
    /// Fill editor's active popover and stop selection.
    pub fill_editor: panels::fillui::FillEditorState,
    /// Comments pane's transient editing state.
    pub comments_pane: craft::review::ui::CommentsPanelState,
    pane_menu: Option<(String, u64)>,
    smartart_focus: Option<usize>,
    slide_reveal: Option<SlideId>,
    /// Slide zoom insertion's pending choices.
    pub(crate) insert_zoom: ribbon::ZoomPick,
    /// Shape corner adjustments awaiting their command gesture.
    pub(crate) smooth_corners: HashMap<deckcraft_model::ShapeId, (f64, f64)>,
    /// Answers to colour menus' host requests.
    pub host_answers: Vec<craft::ui::runtime::requests::HostAnswer>,
    /// The open icon sheet's filter.
    pub(crate) icon_sheet: Option<String>,
    /// The editor canvas's authoritative view and geometry.
    pub canvas_view: craft::behavior::CanvasView,
    /// The document picture and its rendered region.
    pub picture: canvas::picture::SlidePicture,
    /// Alignment of the next tab stop inserted with the ruler.
    pub ruler_tab_kind: craft::text::ui::ruler::TabAlign,
    /// The open canvas context menu.
    pub(crate) canvas_menu: Option<canvas::context_menu::CanvasMenu>,
    /// Optional motion-mode request for the text editor host: `Some(false)` turns the caret blink off.
    pub(crate) caret_blink: Option<bool>,
    /// The input method context of the selected shape the canvas composes for (`text_host::show_selection_ime`).
    pub(crate) selection_ime: egui::ime_context::ImeContextTracker,
    /// Shape Fill's last command colour, initially Accent 1.
    pub last_fill: Value,
    /// Shape Outline's last command colour, initially Text 1.
    pub last_outline: Value,
    /// Table border pen parameters for `table.borders`.
    pub table_pen: Value,
    /// The open presentations and their engine state.
    pub session: Session,
    /// The browser presenter connection.
    pub services: Services,
    /// Persisted window preferences.
    pub ui: UiState,
    /// Spelling marks checked through the installed host's job service.
    pub squiggles: squiggles::Squiggles,
    /// The word looked up in the Thesaurus pane.
    pub thesaurus_query: String,
    /// The running slide show.
    pub show: Option<show::Show>,
    anim_preview: Option<AnimPreview>,
    reuse_target: Option<FileTarget>,
    /// Audio and video playback for editor and show commands.
    pub media: media::MediaHost,
    /// A transient status message and its monotonic timestamp in milliseconds.
    pub status: Option<(String, f64)>,
    /// A presentation being read in the background.
    pub opening: Option<opening::Opening>,
    fonts_noted: std::collections::HashSet<u64>,
    /// Frame and picture rendering measurements.
    pub perf: Perf,
<<<<<<< HEAD
=======
    /// Synthetic input events (control channel `ui.click` etc.), injected one per frame.
    pub(crate) synthetic: Vec<egui::Event>,
    /// A synthetic batch has been injected but the UI pass has not acknowledged it. While this
    /// is set no second batch is injected, so a hidden/discarded frame cannot replay an event.
    synthetic_pending: bool,
    /// Events queued while an older batch is still pending. They belong to the target at the time
    /// they were queued, so a later document change cannot make them fall in behind the old batch
    /// and get cleared with it.
    synthetic_next: Vec<egui::Event>,
    synthetic_next_target: Option<InputTarget>,
    /// The exact events appended to the pending `RawInput`; retracted on a target change.
    synthetic_injected: Vec<egui::Event>,
    /// Where `synthetic_injected` was appended in `RawInput::events`. Retraction uses this
    /// index so an identical host event earlier in the batch is never removed instead.
    synthetic_injected_at: Option<usize>,
    /// Identity of the last injected synthetic batch (for diagnostics).
    synthetic_generation: u64,
    /// Document/slide/canvas identity the queued/injected batch belongs to.
    synthetic_target: Option<InputTarget>,
    /// Focus identity the pending batch was injected with (the document window counts as none); a focus change
    /// retracts it.
    synthetic_focus: Option<egui::Id>,
    /// The document window as a Tab stop, and when it takes the keyboard focus.
    document_focus: app::DocumentFocus,
    /// `RawInput::time` of the pass the batch was injected into. A logic-only callback leaves
    /// `InputState` from the previous pass; comparing this value keeps retraction from draining
    /// an unrelated batch out of that stale input.
    synthetic_injected_time: Option<f64>,
    /// Horizontal scroll offset (as `f32` bits) of each ribbon tab, recorded for
    /// [`InputTarget`]. Scroll state is per tab in egui, so the identity is too.
    ribbon_scroll: HashMap<String, u32>,
    /// Monotonic identity for a new slide show instance (`start_show`).
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    show_instance: u64,
    /// An eyedropper waiting for a sample from the slide.
    pub eyedropper: Option<eyedropper::Armed>,
    /// Whether the platform integrates its window controls into the title bar.
    pub integrated_titlebar: bool,
    /// File view, or the start page when no presentation is open.
    pub backstage: Option<backstage::Backstage>,
    pending_urls: Vec<String>,
    #[cfg(not(target_arch = "wasm32"))]
    print_previews: craft::platform::temp::TempFiles,
    #[cfg(not(target_arch = "wasm32"))]
    updates_rt: updates_ui::Runtime,
<<<<<<< HEAD
    /// Selection pane: folded groups and the Shift-run anchor.
=======
    /// The framework dialogs (the update prompt and check result), run once per pass after the
    /// app's own UI.
    pub framework_dialogs: craft_ui::dialog::DialogHost,
    /// Who DeckCraft is to the framework's dialogs.
    framework_host: std::sync::Arc<craft_host::Host>,
    /// Text for the system clipboard from a Copy or Cut command, handed over on the next frame.
    pending_copy: Option<String>,
    /// Bounded screenshot completion slots for the control channel (egui 0.37 callbacks).
    capture: capture::Capture,
    styled: bool,
    restyle: bool,
    fonts_ready: bool,
    last_time: f64,
    /// When AutoRecover data was last written (monotonic seconds, not wall time).
    pub last_recovery: f64,
    /// Quit was confirmed (changes saved or discarded): let the window close.
    pub quit_confirmed: bool,
    pub(crate) notes_buf: (u64, usize, notes::Draft),
    /// Faces borrowed from the font database for text the interface fonts can't draw (#101).
    pub ui_fonts: uifonts::UiFonts,
    /// Slide drag in the thumbnail pane or the Slide Sorter: the dragged slides and the drop gap.
    pub(crate) thumb_drag: Option<thumbs::SlideDrag>,
    /// Selection pane: folded groups, renaming, drag and drop.
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    pub selpane: selpane::State,
    pub(crate) align_to: Option<(Vec<deckcraft_model::ShapeId>, bool)>,
    /// The second document window, while open.
    pub doc_window: Option<doc_window::DocWindow>,
    /// Slide Sorter's folded sections and inline editing state.
    pub sorter: sorter::State,
    recent_checked: HashMap<String, bool>,
    pending_files: Vec<PendingFile>,
    host_start: Option<u64>,
    store: craft::settings::SettingsStore<settings::DeckSettings>,
    intake: Option<craft::platform::open::FileIntake>,
    at_exit: Option<Box<dyn FnOnce()>>,
    left: bool,
}

#[cfg(test)]
mod animpane_tests;
#[cfg(test)]
mod browsetheme_tests;
#[cfg(test)]
mod collection_scroll_tests;
#[cfg(test)]
mod compare_tests;
#[cfg(test)]
<<<<<<< HEAD
#[path = "datetime_tests.rs"]
mod datetime_tests;
=======
mod document_focus_tests;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
#[cfg(test)]
mod eyedropper_tests;
#[cfg(test)]
mod field_frame_tests;
#[cfg(test)]
mod gpu_lock;
#[cfg(test)]
mod host_save_tests;
#[cfg(test)]
mod huge_deck_tests;
#[cfg(test)]
mod ime_tests;
#[cfg(test)]
mod inbox_tests;
#[cfg(test)]
mod last_color_tests;
#[cfg(test)]
mod presenter_tests;
#[cfg(test)]
mod reflection_pane_tests;
#[cfg(test)]
mod replacefonts_tests;
#[cfg(test)]
mod reuse_picker_tests;
#[cfg(test)]
mod ribbon_names_tests;
#[cfg(test)]
mod slide_size_tests;
#[cfg(test)]
mod split_button_tests;
#[cfg(test)]
pub(crate) mod test_harness;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod texture_limit_tests;
#[cfg(test)]
mod thumb_source_tests;
#[cfg(test)]
mod ui_soak_tests;
#[cfg(test)]
mod units_tests;
