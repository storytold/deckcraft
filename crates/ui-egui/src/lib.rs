//! DeckCraft's presentation frontend over the engine and Craft's window shell.
//!
//! Ribbon actions, shortcuts, the palette and automation share [`SlideApp::run`].
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

/// Interface text in the current language: `tl!("Insert")`. See [`i18n`].
#[macro_export]
macro_rules! tl {
    ($s:expr) => {
        $crate::i18n::t($s)
    };
}

/// DeckCraft's identity for the update prompt and installed application menu.
#[cfg(not(target_arch = "wasm32"))]
pub const UPDATE_APP: craft::update::app::App = craft::update::app::App {
    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.deckcraft.png")),
    accent: Some([0xf0, 0x7a, 0x1e]),
    ..craft::update::suite::DECKCRAFT
};

/// Agents in the open window through the ArtCraft Launcher's switch (desktop).
#[cfg(not(target_arch = "wasm32"))]
pub mod agents;
pub mod backstage;
pub mod canvas;
pub mod collab;
pub mod confined_files;
pub mod control;
pub mod dialogs;
pub mod doc_window;
pub mod eyedropper;
pub mod flavor;
pub mod i18n;
pub mod icons;
pub mod local_edit;
pub mod media;
pub mod menus;
pub mod opening;
pub mod os_window;
pub mod panels;
/// Platform choices supplied by native and browser entry points.
pub mod platform;
pub mod presence;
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
pub use collab::HostSession;
#[cfg(not(target_arch = "wasm32"))]
use dialogs::updates_ui;
pub use local_edit::LocalEdit;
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
    /// The interface language the window is drawn in: translated labels have other widths, so
    /// the ribbon's buttons move under a click when it changes.
    language: &'static str,
}

/// Presentation sessions and the transient state of their window.
pub struct SlideApp {
    /// Shared services also installed on the window context.
    pub(crate) host: craft::host::Host,
    control: Option<craft::automation::control::ControlChannel>,
    /// The folders the control channel's requests may read and write: the agent folders while the
    /// channel is the agents link's ([`agents`]), `None` (anywhere) for `--control`.
    control_roots: Option<std::sync::Arc<deckcraft_engine::file_access::AutomationRoots>>,
    /// The agent folders kept in force while input an agent queued is still to be handled: the
    /// commands its keys and clicks fire run in later passes ([`SlideApp::agent_scope`]).
    agent_input: Option<app::AgentInput>,
    /// The agents link while the ArtCraft Launcher's switch may let agents in ([`SlideApp::with_agents`]).
    #[cfg(not(target_arch = "wasm32"))]
    agents: Option<Box<agents::Agents>>,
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
    /// The last colour picked from Font Color's menu, which its button applies again; `None` until one is picked.
    pub last_font_color: Option<deckcraft_model::ColorRef>,
    /// Table border pen parameters for `table.borders`.
    pub table_pen: Value,
    /// The open presentations and their engine state.
    pub session: Session,
    /// The browser presenter connection.
    pub services: Services,
    /// Persisted window preferences.
    pub ui: UiState,
    /// The participants list and remote carets, as the collaboration host projects them. The
    /// adapter owns the session; this is only its view. While it is disabled the participants
    /// pane cannot open and the canvas paints nothing, so single-user mode is unchanged.
    pub presence: presence::PresenceView,
    /// The participant row the user activated (Enter, Space or a click), for the host to drain.
    pub presence_focus: Option<presence::FocusRequest>,
    /// The host has a collaboration room to offer, so the participants pane may open. The host
    /// sets it every frame; a build without one leaves it false and the pane command is refused.
    pub collab_ready: bool,
    /// Document-changing engine commands the host has not drained yet, oldest first. Empty while
    /// [`Self::capture_local_edits`] is off, which is the single-user default.
    pub local_edits: Vec<local_edit::LocalEdit>,
    /// The host asked for engine edits to be captured into change sets. It is turned on while a
    /// room is open and off again when the room closes.
    pub capture_local_edits: bool,
    /// A room owns the per-actor history: `edit.undo`/`edit.redo` ask the host instead of moving
    /// the engine's stack, where the room's document has replaced it.
    pub room_history: bool,
    /// Whether the room's history has a step to take back for this actor.
    pub room_undo: bool,
    /// Whether the room's history has a step to replay for this actor.
    pub room_redo: bool,
    /// The last history direction the user asked for (`true` undoes), for the room to hand to the
    /// authoritative session. `None` when nothing is pending.
    pub history_request: Option<bool>,
    /// The collaboration session the host bridge handed the app (the cabinet's `sessionId`,
    /// `wsUrl`, ticket and role). `None` is the single-user app: nothing connects and the
    /// participants pane stays as it was.
    pub collab_session: Option<collab::HostSession>,
    /// Spelling marks checked through the installed host's job service.
    pub squiggles: squiggles::Squiggles,
    /// The word looked up in the Thesaurus pane.
    pub thesaurus_query: String,
    /// Whether the embedding host has disabled Presenter View for this app instance.
    pub(crate) presenter_disabled: bool,
    /// Hide only the community link in the About dialog and File page for embedded Web startup.
    pub(crate) hide_about_community_link: bool,
    /// The running slide show.
    pub show: Option<show::Show>,
    anim_preview: Option<AnimPreview>,
    reuse_target: Option<FileTarget>,
    /// Audio and video playback for editor and show commands.
    pub media: media::MediaHost,
    /// A transient status message in English (what the control channel reports) and its monotonic
    /// timestamp in milliseconds.
    pub status: Option<(String, f64)>,
    /// The status message as a template, when it was set as one ([`SlideApp::set_status_message`]).
    pub status_message: Option<i18n::Message>,
    /// A notice that stays while nothing fresher is in `status` (opening a file clears `status`,
    /// not this): the app runs where Finder can't make it the default app (#1305).
    standing_status: Option<String>,
    /// A presentation being read in the background.
    pub opening: Option<opening::Opening>,
    fonts_noted: std::collections::HashSet<u64>,
    /// Frame and picture rendering measurements.
    pub perf: Perf,
    show_instance: u64,
    /// An eyedropper waiting for a sample from the slide.
    pub eyedropper: Option<eyedropper::Armed>,
    /// Whether the platform integrates its window controls into the title bar.
    pub integrated_titlebar: bool,
    /// Whether the window has the macOS inset frame, where the status bar also moves the window.
    pub inset_titlebar: bool,
    /// File view, or the start page when no presentation is open.
    pub backstage: Option<backstage::Backstage>,
    pending_urls: Vec<String>,
    /// For each clip playing in the editor: the play that started it, the editor's slide when it
    /// started, and its selected shapes (those it started with, then advanced each tick it plays
    /// on). Leaving that slide, or a selection change that leaves the clip out, stops it.
    media_seen: HashMap<deckcraft_model::ShapeId, (u64, Option<deckcraft_model::SlideId>, Vec<deckcraft_model::ShapeId>)>,
    #[cfg(not(target_arch = "wasm32"))]
    print_previews: craft::platform::temp::TempFiles,
    #[cfg(not(target_arch = "wasm32"))]
    updates_rt: updates_ui::Runtime,
    /// Selection pane: folded groups and the Shift-run anchor.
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
#[path = "datetime_tests.rs"]
mod datetime_tests;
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
mod presence_tests;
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
