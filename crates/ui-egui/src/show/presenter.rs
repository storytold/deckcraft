use super::commands::{ShowCommands, ShowWindow, run_command};
use super::{Presentation, Show, ShowZoomInputs, Ui};
use crate::presenter::{Command, Preview, Snapshot, SnapshotDelta};
use crate::presenter_view::{NextPic, PresenterModel, PreviewPic, presenter_body, slide_aspect};
use craft::behavior::kurbo::{Point, Rect, Size};
use craft::i18n::Word;
use craft::ui::contract::{Politeness, Show as _};
use craft::ui::notices::{Notice, NoticeAction, NoticeLayout};
use craft::ui::runtime::commands::{CommandRef, CommandSet as _};
use craft::ui::runtime::env::Env;
use craft::ui::shell::{ViewportWindow, ViewportWindowKind};
use craft::web_host::link::{LinkError, LinkState, WindowLink};
use deckcraft_render::RenderOpts;
use std::sync::Arc;

/// Presenter View's window size where it has no saved place, in points.
pub(super) const PRESENTER_SIZE: [f32; 2] = [1100.0, 700.0];

/// How long after Presenter View's window opens it is moved to its place.
pub(super) const MOVE_AFTER_SECS: f64 = 0.25;

/// The longest Presenter View waits for the show to fill its display ([`show_settled`]).
pub(super) const SETTLE_SECS: f64 = 3.0;

/// Whether the show fills its display, so Presenter View can open or move. On macOS, a window
/// that is open while another window of the app enters full screen is moved to that window's
/// display when the full-screen Space appears: Presenter View placed on another display before
/// then ends up over the show (#2004). True with no display chosen, and after
/// [`SETTLE_SECS`] where the system never reports it (a display with a notch, Wayland).
pub(super) fn show_settled(ctx: &egui::Context, show: &Show, displays: &crate::displays::Displays, now: f64) -> bool {
    let Some(d) = show.display else { return true };
    if show.show_move.is_some() {
        return false;
    }
    let root = ctx.input(|i| i.raw.viewports.get(&egui::ViewportId::ROOT).cloned());
    let fills = root.is_some_and(|v| {
        let ppp = v.native_pixels_per_point.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(1.0);
        let px = |v: f32| (v * ppp).round() as i32;
        match (v.fullscreen, v.outer_rect, v.inner_rect) {
            (Some(true), Some(outer), Some(inner)) => displays.fills(d, [px(outer.min.x), px(outer.min.y)], [px(inner.width()), px(inner.height())]),
            _ => false,
        }
    });
    fills || !(0.0..SETTLE_SECS).contains(&(now - show.settle_from))
}

/// What Presenter View's window reports in the second after it was asked to enter or leave full screen is not yet the
/// answer.
const FULL_SCREEN_SETTLE_SECS: f64 = 1.0;

/// Moves Presenter View's window (`viewport`) to `show.presenter_place` once the show fills its display
/// ([`show_settled`]; out of full screen first, then one pass to move it and the next to size it at the new display's
/// scale), then takes it full screen there when `full`. Else notes where it is (`show.presenter_at`), and takes it full
/// screen once when `full` and it was not placed.
fn place_presenter(ctx: &egui::Context, viewport: egui::ViewportId, show: &mut Show, displays: &crate::displays::Displays, now: f64, full: bool) {
    let info = ctx.input(|i| i.raw.viewports.get(&viewport).cloned()).unwrap_or_default();
    let full_screen = |show: &mut Show, on: bool| {
        ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Fullscreen(on));
        show.presenter_full_sent = Some(now);
        ctx.request_repaint_of(viewport);
    };
    let ppp = info.native_pixels_per_point.filter(|p| p.is_finite() && *p > 0.0).unwrap_or_else(|| ctx.pixels_per_point());
    let points = |px: i32| px as f32 / ppp;
    match show.presenter_place {
        Some((_, false)) if !show_settled(ctx, show, displays, now) || show.presenter_open.is_some_and(|t| now - t < MOVE_AFTER_SECS) => {
            ctx.request_repaint_of(viewport);
        }
        // A window in full screen does not move: it leaves full screen first (Swap Displays).
        Some((_, false)) if info.fullscreen == Some(true) => {
            if show.presenter_full_sent.is_none_or(|t| now - t >= FULL_SCREEN_SETTLE_SECS) {
                full_screen(show, false);
            }
            ctx.request_repaint_of(viewport);
        }
        Some((r, false)) => {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::OuterPosition(egui::pos2(points(r[0]), points(r[1]))));
            show.presenter_place = Some((r, true));
            ctx.request_repaint_of(viewport);
        }
        Some((r, true)) => {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::InnerSize(egui::vec2(points(r[2]), points(r[3]))));
            show.presenter_place = None;
            show.presenter_at = Some(r);
            if full {
                full_screen(show, true);
            }
        }
        None if full && show.presenter_full_sent.is_none() && show.presenter_open.is_some_and(|t| now - t >= MOVE_AFTER_SECS) => {
            // Not moved (one display listed, or none): full screen where the system opened it.
            full_screen(show, true);
        }
        None => {
            // A minimized window sits far off screen.
            if info.minimized != Some(true)
                && info.fullscreen != Some(true)
                && let (Some(outer), Some(inner)) = (info.outer_rect, info.inner_rect)
            {
                let px = |v: f32| (v * ppp).round() as i32;
                show.presenter_at = Some([px(outer.min.x), px(outer.min.y), px(inner.width()), px(inner.height())]);
            }
        }
    }
}

/// The Full screen button takes Presenter View's window into or out of full screen and saves that as the presenter's
/// choice; a change made through the system (macOS's green button) is saved too, once the window has settled.
fn full_screen_choice(ctx: &egui::Context, viewport: egui::ViewportId, show: &mut Show, ui: &mut crate::UiState, now: f64) {
    let reported = ctx.input(|i| i.raw.viewports.get(&viewport).and_then(|v| v.fullscreen));
    if std::mem::take(&mut show.presenter_full_toggle) {
        let on = !reported.unwrap_or(ui.presenter_fullscreen);
        ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Fullscreen(on));
        show.presenter_full_sent = Some(now);
        ui.presenter_fullscreen = on;
        return;
    }
    let settled = show.presenter_place.is_none()
        && show.presenter_open.is_some_and(|t| now - t >= FULL_SCREEN_SETTLE_SECS)
        && show.presenter_full_sent.is_none_or(|t| now - t >= FULL_SCREEN_SETTLE_SECS);
    if settled && let Some(on) = reported {
        ui.presenter_fullscreen = on;
    }
}

/// Swap Displays: the show moves to the display Presenter View is on (leaving full screen first,
/// [`crate::displays::ShowMove`]) and Presenter View to the one the show leaves.
fn swap_displays(ctx: &egui::Context, show: &mut Show, displays: &crate::displays::Displays, now: f64) {
    let Some(d) = show.display else { return };
    let ppp = ctx.pixels_per_point();
    let size = PRESENTER_SIZE.map(|v| (v * ppp).round() as i32);
    if let Some((to, r)) = displays.swap_or_default(d, show.presenter_at.or(show.presenter_place.map(|(r, _)| r)), size) {
        show.show_move = Some(crate::displays::ShowMove::new(to));
        show.settle_from = now;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        show.display = Some(to);
        show.presenter_place = Some((r, false));
    }
}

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
    let size = Size::new(doc.slide_size.width, doc.slide_size.height);
    // The show page scopes the fitted, edge-to-edge scheme; both windows use those same zoom units.
    let scheme = Env::of(ui).view().get::<craft::behavior::ZoomScheme>();
    let zoom = ShowZoomInputs { size, pixels_per_point: ui.ctx().pixels_per_point(), scheme: &scheme };
    show.frames.initialize(ui.ctx(), &app.host, super::frames::ShowFrameOptions::default());

    // Presenter View's own window opens once the show fills its display, where it would otherwise follow the show
    // there ([`show_settled`]); once open it stays open.
    let local = app.services.presenter.is_none();
    if local && show.presenter_open.is_none() && !show_settled(ui.ctx(), show, &app.displays, now) {
        ui.ctx().request_repaint();
        return true;
    }
    if local {
        show.presenter_open = show.presenter_open.or(Some(now));
    }
    let previous_display = show.display;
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
                swap: show.display.is_some(),
                full_screen: show
                    .presenter_viewport
                    .filter(|v| *v != egui::ViewportId::ROOT)
                    .map(|v| ui.ctx().input(|i| i.raw.viewports.get(&v).and_then(|v| v.fullscreen)).unwrap_or(app.ui.presenter_fullscreen)),
            };
            ViewportWindow::new(Word::plain("Presenter View — DeckCraft"))
                .kind(ViewportWindowKind::App)
                // The view lays itself out over the window's room: the pictures, notes and slide grid fit it, and the
                // notes and the grid scroll themselves.
                .overlay(|overlay| overlay.size(egui::vec2(1100.0, 700.0)).body_scroll(false))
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
        // Presenter View in a window of its own (not a layer over the show, where there are no windows).
        if let Some(viewport) = viewport.filter(|v| *v != egui::ViewportId::ROOT) {
            place_presenter(ui.ctx(), viewport, show, &app.displays, now, app.ui.presenter_fullscreen);
            full_screen_choice(ui.ctx(), viewport, show, &mut app.ui, now);
        }
        let mut keep = true;
        for command in out {
            if !apply_command(show, doc, now, command, &zoom) {
                keep = false;
                break;
            }
        }
        if std::mem::take(&mut show.swap_asked) {
            swap_displays(ui.ctx(), show, &app.displays, now);
        }
        // Remembered for the next show, as PowerPoint does.
        if show.presenter_at.is_some() {
            app.ui.presenter_window = show.presenter_at;
        }
        if closed {
            show.presenter = false;
            show.presenter_grid = false;
            show.presenter_viewport = None;
        }
        show.frames.request_preview(ui.ctx(), Arc::clone(doc), if keep && !closed { show.state.peek_next(doc) } else { None });
        keep
    };
    // Only an explicit Swap Displays changes the saved choice; automatic and fallback placement must not replace it.
    if show.display != previous_display {
        app.ui.set_show_display(show.display, &app.displays);
    }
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
