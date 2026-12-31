use super::commands::{ShowCommands, ShowWindow, run_command};
use super::{Presentation, Show, ShowZoomInputs, Ui};
use crate::presenter::{Command, Preview, Snapshot, SnapshotDelta};
use crate::presenter_view::{NextPic, PresenterModel, PresenterSurface, PreviewPic, presenter_body, slide_aspect};
use craft::behavior::Monitor;
use craft::behavior::kurbo::{Point, Rect, Size};
use craft::i18n::Word;
use craft::ui::contract::{Politeness, Show as _};
use craft::ui::notices::{Notice, NoticeAction, NoticeLayout};
use craft::ui::runtime::commands::{CommandRef, CommandSet as _};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use craft::ui::shell::{ViewportWindow, ViewportWindowKind};
use craft::web_host::link::{LinkError, LinkState, WindowLink};
use deckcraft_render::RenderOpts;
use std::sync::Arc;

pub(super) const NOTES_DEFAULT: f32 = 18.0;

pub(super) const NOTES_MIN: f32 = 12.0;

pub(super) const NOTES_MAX: f32 = 48.0;

pub(super) const NOTES_STEP: f32 = 4.0;

/// Presenter-view elapsed time. Pausing freezes the number; the show keeps playing.
#[derive(Clone, Copy)]
pub(super) struct PresenterTimer {
    origin: f64,
    frozen: f64,
    paused: bool,
}

impl PresenterTimer {
    pub(super) fn start(now: f64) -> Self {
        PresenterTimer { origin: finite_time(now), frozen: 0.0, paused: false }
    }

    pub(super) fn elapsed(self, now: f64) -> f64 {
        if self.paused {
            return finite_secs(self.frozen);
        }
        let dt = now - self.origin;
        finite_secs(self.frozen + if dt.is_finite() && dt > 0.0 { dt } else { 0.0 })
    }

    pub(super) fn paused(self) -> bool {
        self.paused
    }

    pub(super) fn toggle(&mut self, now: f64) {
        if self.paused {
            self.origin = finite_time(now);
            self.paused = false;
        } else {
            self.frozen = self.elapsed(now);
            self.paused = true;
        }
    }

    /// Zero the elapsed time. A paused timer stays paused at zero.
    pub(super) fn reset(&mut self, now: f64) {
        self.frozen = 0.0;
        self.origin = finite_time(now);
    }
}

fn finite_time(now: f64) -> f64 {
    if now.is_finite() { now } else { 0.0 }
}

fn finite_secs(n: f64) -> f64 {
    if n.is_finite() && n >= 0.0 { n } else { 0.0 }
}

/// Elapsed presenter time, bounded to two hour digits.
pub(crate) fn format_elapsed(secs: f64) -> String {
    let s = finite_secs(secs) as u64;
    let s = s.min(99 * 3600 + 59 * 60 + 59);
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// Maximum passes to wait for the OS to report a window move before falling back.
pub(crate) const MAX_DISPLAY_WAIT_FRAMES: u8 = 12;

/// Maximum passes to wait for the OS to exit full screen before moving the window to another display.
pub(crate) const MAX_FULLSCREEN_EXIT_FRAMES: u8 = 90;

/// Default Presenter View window size in logical points.
pub(crate) const PRESENTER_SIZE: egui::Vec2 = egui::vec2(1100.0, 700.0);

/// Distinct displays chosen for a dual-display presentation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayPlan {
    pub(crate) audience: Monitor,
    pub(crate) presenter: Monitor,
}

/// Root window geometry saved before moving the show to another display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SavedEditor {
    pub(crate) outer: egui::Rect,
    pub(crate) inner_size: egui::Vec2,
    pub(crate) maximized: bool,
    pub(crate) sent: bool,
    pub(crate) wait_frames: u8,
}

impl SavedEditor {
    /// Keeps the editor hidden while restore is actively in flight (not after fullscreen-exit polling stops).
    pub(crate) fn hides_editor(&self) -> bool {
        self.sent || self.wait_frames < MAX_FULLSCREEN_EXIT_FRAMES
    }
}

/// Placement verification state for the local Presenter View window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresenterPlacement {
    /// Waiting until audience and presenter windows are confirmed on separate displays.
    Pending,
    /// Non-dual-display mode (remote popup, single display forced, or host reports no monitor list).
    Unplaced,
    /// Both windows are confirmed on separate displays, awaiting one-time full screen.
    Confirmed,
    /// Presenter View was confirmed on its display and sent full screen once.
    Fullscreen,
    /// Dual-display separation or placement failed or timed out; notes remain hidden.
    Failed(&'static str),
}

/// Progress of moving the root window onto the audience display before entering full screen.
#[derive(Clone, Debug)]
pub(crate) enum DisplayMove {
    Pending,
    ExitingFullscreen { target: Monitor, wait_frames: u8 },
    Moving { target: Monitor, wait_frames: u8 },
    Done,
}

pub(crate) fn same_monitor(a: &Monitor, b: &Monitor) -> bool {
    a.pos_px == b.pos_px && a.size_px == b.size_px
}

/// Returns whether `monitor` looks like a laptop's built-in display.
pub(crate) fn is_builtin_display(monitor: &Monitor) -> bool {
    let name = monitor.key.name.to_ascii_lowercase();
    const BUILTIN_SUBSTRINGS: &[&str] = &["built-in", "builtin", "color lcd", "internal", "integrada", "intégré", "integriert", "integrato"];
    const BUILTIN_PREFIXES: &[&str] = &["edp", "lvds", "dsi"];
    BUILTIN_SUBSTRINGS.iter().any(|s| name.contains(s)) || BUILTIN_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Picks distinct displays for the audience show and Presenter View.
/// Prefers the built-in display for Presenter View and an external display for the audience.
/// Returns `None` when fewer than two distinct desktop origins exist (single or mirrored displays).
pub(crate) fn choose_displays(monitors: &[Monitor], editor: Option<&Monitor>) -> Option<DisplayPlan> {
    if monitors.len() < 2 {
        return None;
    }
    if let Some(builtin) = monitors.iter().find(|m| is_builtin_display(m)) {
        let external = editor
            .and_then(|ed| monitors.iter().find(|m| same_monitor(m, ed) && !is_builtin_display(m) && m.pos_px != builtin.pos_px))
            .or_else(|| monitors.iter().find(|m| !is_builtin_display(m) && m.pos_px != builtin.pos_px));
        if let Some(audience) = external {
            return Some(DisplayPlan { audience: audience.clone(), presenter: builtin.clone() });
        }
    }
    let presenter_idx = editor
        .and_then(|ed| monitors.iter().position(|m| same_monitor(m, ed)))
        .or_else(|| monitors.iter().position(|m| m.pos_px == [0, 0]))
        .unwrap_or(0);
    let presenter = &monitors[presenter_idx];
    let audience = monitors.iter().enumerate().find(|(i, m)| *i != presenter_idx && m.pos_px != presenter.pos_px)?.1;
    Some(DisplayPlan { audience: audience.clone(), presenter: presenter.clone() })
}

/// Monitor rectangle in logical desktop points using that monitor's own scale.
/// Matches `winit` macOS `CGDisplayBounds` scaling and `WindowHost::monitor_of`.
pub(crate) fn monitor_rect_pts(monitor: &Monitor) -> egui::Rect {
    monitor.points_at(monitor.scale)
}

/// Point inset inside `monitor` so `WindowHost::monitor_of` never hits an inclusive adjacent edge.
pub(crate) fn audience_target_pos(monitor: &Monitor) -> egui::Pos2 {
    let rect = monitor_rect_pts(monitor);
    egui::pos2(rect.min.x + 24.0_f32.min(rect.width() * 0.1), rect.min.y + 24.0_f32.min(rect.height() * 0.1))
}

/// Centered Presenter View rectangle inside `monitor`, clamped so it fits smaller displays.
pub(crate) fn presenter_window_rect(monitor: &Monitor) -> egui::Rect {
    let rect = monitor_rect_pts(monitor);
    let size = egui::vec2(PRESENTER_SIZE.x.min(rect.width()).max(1.0), PRESENTER_SIZE.y.min(rect.height()).max(1.0));
    egui::Rect::from_center_size(rect.center(), size)
}

/// Shows one presenter pass and returns whether the audience show continues.
pub(super) fn presenter_pass(ui: &mut Ui, app: &mut crate::SlideApp, show: &mut Show, doc: &Arc<Presentation>, now: f64) -> bool {
    // A companion window takes no page room; measuring the page must not drain its link or open a window.
    if craft::ui::runtime::measure::active(ui.ctx()) {
        return true;
    }
    // PLAN: assumed Show::presenter_viewport: Option<egui::ViewportId> (show-w4)
    if !show.presenter || show.reading {
        show.presenter_viewport = None;
        return true;
    }
    if matches!(show.display_move, DisplayMove::Pending) || show.is_moving_displays() {
        return true;
    }
    let size = Size::new(doc.slide_size.width, doc.slide_size.height);
    // The show page scopes the fitted, edge-to-edge scheme; both windows use those same zoom units.
    let scheme = Env::of(ui).view().get::<craft::behavior::ZoomScheme>();
    let zoom = ShowZoomInputs { size, pixels_per_point: ui.ctx().pixels_per_point(), scheme: &scheme };
    show.frames.initialize(ui.ctx(), &app.host, super::frames::ShowFrameOptions::default());

    let keep = if let Some(link) = app.services.presenter.as_mut() {
        show.presenter_viewport = None;
        let (keep, message) = remote_pass(ui, show, doc, now, &zoom, link.as_mut());
        if let Some(message) = message {
            app.set_status(message);
        }
        keep
    } else {
        show.frames.request_preview(ui.ctx(), Arc::clone(doc), show.state.peek_next(doc));
        let empty_notes = deckcraft_model::text::TextBody::default();
        let source = crate::thumb_source::DeckThumbs::new(Arc::clone(doc), false);
        let thumbs = crate::thumb_source::thumbnails(ui.ctx());
        let mut out = Vec::new();
        let mut viewport = None;
        let surface = match (&show.presenter_plan, show.presenter_placement) {
            (_, PresenterPlacement::Failed(reason)) => PresenterSurface::Failed(reason),
            (Some(_), PresenterPlacement::Confirmed | PresenterPlacement::Fullscreen) => PresenterSurface::Ready,
            (Some(_), PresenterPlacement::Pending) => PresenterSurface::Pending,
            (None, PresenterPlacement::Unplaced) => PresenterSurface::Ready,
            _ => PresenterSurface::Failed("Separate displays could not be confirmed."),
        };
        let closed = {
            let next = show.state.peek_next(doc);
            let model = PresenterModel {
                aspect: slide_aspect((size.width / size.height) as f32),
                slide: show.state.slide,
                total: doc.slides.len(),
                ended: show.ended,
                elapsed: show.timer.elapsed(now),
                paused: show.timer.paused(),
                notes: doc.slides.get(show.state.slide).map_or(&empty_notes, |slide| &slide.notes),
                notes_px: show.notes_px,
                blank: show.blank,
                grid: show.presenter_grid,
                zoom_armed: show.zoom_arm,
                zoomed: show.zoomed,
                zoom_frame: show.zoom_window().and_then(|rect| {
                    (size.width.is_finite() && size.width > 0.0 && size.height.is_finite() && size.height > 0.0)
                        .then(|| Rect::new(rect.x0 / size.width, rect.y0 / size.height, rect.x1 / size.width, rect.y1 / size.height))
                }),
                current: show.frames.current_texture().map_or(PreviewPic::Pending, PreviewPic::Shown),
                next: match next {
                    None => NextPic::End,
                    Some(_) => show.frames.next_texture().map_or(NextPic::Pending, NextPic::Shown),
                },
                slides: super::GridSource::Deck { doc, thumbs: &thumbs, source: &source },
                can_swap_displays: show.presenter_plan.is_some() && matches!(surface, PresenterSurface::Ready),
                placement: surface,
            };
            let plan = show.presenter_plan.as_ref();
            let place_rect = plan.map(|p| presenter_window_rect(&p.presenter));
            // Place only before the window opens so subsequent moves/resizes belong to the user.
            let initial_rect = place_rect.filter(|_| show.presenter_viewport.is_none());
            let open_size = place_rect.map_or(PRESENTER_SIZE, |r| r.size());
            ViewportWindow::new(Word::plain("Presenter View — DeckCraft"))
                .kind(ViewportWindowKind::App)
                // The view lays itself out over the window's room: the pictures, notes and slide grid fit it, and the
                // notes and the grid scroll themselves.
                .overlay(move |overlay| {
                    let overlay = overlay.body_scroll(false);
                    match initial_rect {
                        Some(rect) => overlay.placed(rect),
                        None => overlay.size(open_size),
                    }
                })
                .takes_unfocused_keys()
                .opens_over_full_screen()
                .show(ui, |ui, cx| {
                    if !craft::ui::runtime::measure::active(ui.ctx()) {
                        viewport = Some(ui.ctx().viewport_id());
                    }
                    presenter_body(ui, cx, &model, &mut out);
                })
                .close_requested
                .is_some()
        };
        show.presenter_viewport = viewport;
        if let (Some(vp), Some(plan)) = (viewport, show.presenter_plan.as_ref()) {
            let host = WindowHost::of(ui.ctx());
            if show.presenter_placement == PresenterPlacement::Pending {
                if !host.positions_reported() {
                    // Fail closed when positions cannot be read: never mark placed or fullscreen.
                    show.presenter_plan = None;
                    show.presenter_placement =
                        PresenterPlacement::Failed("Display positions are unavailable, so Presenter View placement could not be confirmed.");
                } else if let Some(facts) = host.facts(vp) {
                    let window_center = facts.outer.unwrap_or(facts.inner).center();
                    if monitor_rect_pts(&plan.presenter).contains(window_center) {
                        show.presenter_placement = PresenterPlacement::Confirmed;
                    } else if show.presenter_place_waits >= MAX_DISPLAY_WAIT_FRAMES {
                        // Fail closed without claiming placed/fullscreen or rendering notes over the audience display.
                        show.presenter_placement = PresenterPlacement::Failed("Could not move Presenter View to its separate display.");
                    } else {
                        if !show.presenter_move_sent {
                            host.act(vp, WindowAction::SetOuterPosition(presenter_window_rect(&plan.presenter).min));
                            show.presenter_move_sent = true;
                        }
                        show.presenter_place_waits += 1;
                        ui.ctx().request_repaint();
                    }
                } else if show.presenter_place_waits >= MAX_DISPLAY_WAIT_FRAMES {
                    show.presenter_plan = None;
                    show.presenter_placement =
                        PresenterPlacement::Failed("Presenter View position could not be read, so separate screens could not be confirmed.");
                } else {
                    show.presenter_place_waits += 1;
                    ui.ctx().request_repaint();
                }
            }
            if show.presenter_placement == PresenterPlacement::Confirmed {
                host.act(vp, WindowAction::SetFullscreen(true));
                show.presenter_placement = PresenterPlacement::Fullscreen;
                ui.ctx().request_repaint();
            }
        }
        let mut keep = true;
        for command in out {
            if !apply_command(show, doc, now, command, &zoom) {
                keep = false;
                break;
            }
        }
        if closed {
            show.presenter = false;
            show.presenter_grid = false;
            show.presenter_viewport = None;
        }
        show.frames.request_preview(ui.ctx(), Arc::clone(doc), if keep && !closed { show.state.peek_next(doc) } else { None });
        keep
    };
    if !keep {
        show.presenter_grid = false;
        show.presenter_viewport = None;
    }
    keep
}

fn apply_command(show: &mut Show, doc: &Arc<Presentation>, now: f64, command: Command, zoom: &ShowZoomInputs<'_>) -> bool {
    match command {
        Command::Run { command } => {
            if let Some(command) = ShowCommands::from_ref(&CommandRef::new(command)) {
                return run_command(show, doc, now, command, ShowWindow::Presenter, zoom);
            }
        }
        Command::Zoom { x, y } if x.is_finite() && y.is_finite() && show.zoom_arm => {
            let at = Point::new(f64::from(x.clamp(0.0, 1.0)) * zoom.size.width, f64::from(y.clamp(0.0, 1.0)) * zoom.size.height);
            show.zoom_at(at, zoom);
        }
        Command::Goto { slide } if show.presenter_grid && slide < doc.slides.len() => {
            show.presenter_grid = false;
            show.blank = None;
            show.dismiss_zoom(zoom);
            show.zoom_arm = false;
            let action = show.state.goto(doc, slide);
            return show.apply(action, doc, now);
        }
        Command::Resync => show.remote_images.resend(),
        _ => {}
    }
    true
}

fn remote_pass(
    ui: &mut Ui,
    show: &mut Show,
    doc: &Arc<Presentation>,
    now: f64,
    zoom: &ShowZoomInputs<'_>,
    link: &mut dyn WindowLink,
) -> (bool, Option<String>) {
    let mut message = None;
    if !show.remote_opened {
        show.remote_opened = true;
        if let Err(error) = link.open() {
            message = Some(link_message(ui, error));
        }
    }
    for payload in link.take() {
        if let Some(command) = Command::from_payload(&payload)
            && !apply_command(show, doc, now, command, zoom)
        {
            return (false, message);
        }
    }
    if !matches!(link.state(), LinkState::Opening | LinkState::Open) {
        show.presenter_grid = false;
    }
    if link.state() == LinkState::Blocked && retry_notice(ui) {
        // Notice reports activation in this pass, keeping open inside the browser's user activation.
        if let Err(error) = link.open() {
            message = Some(link_message(ui, error));
        }
    }
    let next = show.state.peek_next(doc);
    show.frames.request_preview(ui.ctx(), Arc::clone(doc), next);
    if link.state() == LinkState::Open && now - show.remote_sent >= 0.2 {
        update_remote_grid(show, doc);
        let preview = |source: Option<Arc<super::frames::FrameSource>>| source.and_then(|source| Preview::from_image(&source.image));
        let current = preview(show.frames.current_source(ui.ctx())).filter(|_| !show.presenter_grid);
        let next_preview = preview(show.frames.next_source(ui.ctx())).filter(|_| next.is_some() && !show.presenter_grid);
        let snapshot = Snapshot {
            aspect: slide_aspect((zoom.size.width / zoom.size.height) as f32),
            slide: show.state.slide,
            total: doc.slides.len(),
            ended: show.ended,
            notes: doc.slides.get(show.state.slide).map(|slide| slide.notes.clone()).unwrap_or_default(),
            elapsed: show.timer.elapsed(now),
            paused: show.timer.paused(),
            notes_px: show.notes_px,
            blank: show.blank_name().map(str::to_owned),
            grid: show.presenter_grid,
            zoom_armed: show.zoom_arm,
            zoomed: show.zoomed,
            current,
            next: next_preview,
            slides: show.presenter_grid.then(|| show.remote_grid.clone()),
            // The popup is its own program on the web: it draws in the audience window's language.
            language: crate::i18n::current().code().to_string(),
        };
        let refresh = link.take_ready();
        let seq = show.remote_images.seq();
        if let Err(error) = show.remote_images.send(snapshot, refresh, |snapshot, current_changed, next_changed| {
            link.post(&SnapshotDelta { snapshot, current_changed, next_changed, seq }.to_payload())
        }) {
            message = Some(link_message(ui, error));
        }
        show.remote_sent = now;
    }
    (true, message)
}

/// Longest side of a thumbnail sent to the presenter popup.
const REMOTE_THUMB: f64 = 96.0;

fn update_remote_grid(show: &mut Show, doc: &Presentation) {
    if !show.presenter_grid {
        show.remote_grid.clear();
        return;
    }
    for slide in super::zoom::grid_indices(doc.slides.len()).into_iter().skip(show.remote_grid.len()).take(4) {
        let (width, height) = (doc.slide_size.width.max(1.0), doc.slide_size.height.max(1.0));
        let scale = REMOTE_THUMB / width.max(height);
        let size = (((width * scale).round() as u32).max(1), ((height * scale).round() as u32).max(1));
        let image = deckcraft_render::render_slide(doc, slide, &RenderOpts { scale, size: Some(size), ..Default::default() });
        if let Some(preview) = Preview::from_image(&crate::textures::to_color_image(&image, false)) {
            show.remote_grid.push(preview);
        } else {
            break;
        }
    }
}

fn retry_notice(ui: &mut Ui) -> bool {
    let mut notice = Notice::new(craft::theme::variant::Tone::Warn, Word::plain("Popup blocked. Allow popups, then click to retry."))
        .layout(NoticeLayout::Card)
        .announce(Politeness::Polite)
        .action(NoticeAction::new(Word::plain("Open presenter window")));
    let room = ui.available_rect_before_wrap();
    let size = notice.measure_in(ui, craft::behavior::Proposal::Width(room.width()));
    let at = match Env::of(ui).view().direction() {
        craft::i18n::Direction::Rtl => room.min,
        _ => egui::pos2(room.max.x - size.x, room.min.y),
    };
    // No framework slot places the notice at the page's top end, where production's button sat.
    notice.show_at(ui, egui::Rect::from_min_size(at, size)).action.is_some()
}

fn link_message(ui: &Ui, error: LinkError) -> String {
    let text = match error {
        LinkError::Blocked => "Presenter popup was blocked. Use Open presenter window to retry.",
        LinkError::Closed => "Presenter window is closed.",
        LinkError::TooLarge => "Presenter window update exceeds the message size limit.",
        LinkError::Failed(message) => return message,
        _ => "Presenter window is unavailable.",
    };
    Env::of(ui).view().resolve(&Word::plain(text).into()).as_str().to_owned()
}
