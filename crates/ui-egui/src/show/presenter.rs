use super::commands::{ShowCommands, ShowWindow, run_command};
use super::{Key, Presentation, Show, ShowZoomInputs, Ui};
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
        Command::Poll => show.remote_sent = f64::NEG_INFINITY,
        _ => {}
    }
    true
}

/// Hidden logic has no frame-aging boundary: retain only two CPU images, never GPU entries.
#[derive(Default)]
pub(super) struct HiddenPictures {
    current: Option<(Arc<Presentation>, Key, Preview)>,
    next: Option<(Arc<Presentation>, usize, Preview)>,
}

fn remote_commands(show: &mut Show, doc: &Arc<Presentation>, now: f64, zoom: &ShowZoomInputs<'_>, link: &mut dyn WindowLink) -> bool {
    for payload in link.take() {
        if let Some(command) = Command::from_payload(&payload)
            && !apply_command(show, doc, now, command, zoom)
        {
            return false;
        }
    }
    if !matches!(link.state(), LinkState::Opening | LinkState::Open) {
        show.presenter_grid = false;
    }
    true
}

fn remote_snapshot(
    ctx: &egui::Context,
    show: &mut Show,
    doc: &Arc<Presentation>,
    now: f64,
    link: &mut dyn WindowLink,
    hidden: bool,
) -> Result<(), LinkError> {
    let next = show.state.peek_next(doc);
    if !hidden {
        show.remote_hidden = HiddenPictures::default();
        show.frames.request_preview(ctx, Arc::clone(doc), next);
    }
    if link.state() == LinkState::Open && now - show.remote_sent >= 0.2 {
        update_remote_grid(show, doc);
        let (current, next_preview) = if hidden {
            (
                show.remote_hidden.current.as_ref().map(|(_, _, preview)| preview.clone()),
                show.remote_hidden.next.as_ref().map(|(_, _, preview)| preview.clone()),
            )
        } else {
            let preview = |source: Option<Arc<super::frames::FrameSource>>| source.and_then(|source| Preview::from_image(&source.image));
            (preview(show.frames.current_source(ctx)), preview(show.frames.next_source(ctx)))
        };
        let current = current.filter(|_| !show.presenter_grid);
        let next_preview = next_preview.filter(|_| next.is_some() && !show.presenter_grid);
        let snapshot = Snapshot {
            aspect: slide_aspect((doc.slide_size.width / doc.slide_size.height) as f32),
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
        let result = show.remote_images.send(snapshot, refresh, |snapshot, current_changed, next_changed| {
            link.post(&SnapshotDelta { snapshot, current_changed, next_changed, seq }.to_payload())
        });
        show.remote_sent = now;
        result?;
    }
    Ok(())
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
    show.remote_zoom = Some(*zoom.scheme);
    if !show.remote_opened {
        show.remote_opened = true;
        if let Err(error) = link.open() {
            message = Some(link_message(Env::of(ui), error));
        }
    }
    if !remote_commands(show, doc, now, zoom, link) {
        return (false, message);
    }
    if link.state() == LinkState::Blocked && retry_notice(ui) {
        // Notice reports activation in this pass, keeping open inside the browser's user activation.
        if let Err(error) = link.open() {
            message = Some(link_message(Env::of(ui), error));
        }
    }
    if let Err(error) = remote_snapshot(ui.ctx(), show, doc, now, link, false) {
        message = Some(link_message(Env::of(ui), error));
    }
    (true, message)
}

impl Show {
    pub(crate) fn remote_presenter_active(&self) -> bool {
        self.presenter && !self.reading && self.remote_opened
    }

    /// Only service an already-opened presenter: popup creation/retry stays in a visible
    /// user-activated pass. Commands use the audience's last fitted zoom units.
    pub(crate) fn hidden_presenter_commands(&mut self, ctx: &egui::Context, doc: &Arc<Presentation>, now: f64, link: &mut dyn WindowLink) -> bool {
        let Some(scheme) = self.remote_zoom else { return true };
        let size = Size::new(doc.slide_size.width, doc.slide_size.height);
        let zoom = ShowZoomInputs { size, pixels_per_point: ctx.pixels_per_point(), scheme: &scheme };
        remote_commands(self, doc, now, &zoom, link)
    }

    /// Render current playback and the fully-built next slide into bounded CPU-only slots.
    pub(crate) fn prepare_hidden_presenter(
        &mut self,
        ctx: &egui::Context,
        doc: &Arc<Presentation>,
        media: &crate::media::MediaHost,
        gifs: &[crate::media::Gif],
        now: f64,
    ) {
        if now - self.remote_sent < 0.2 {
            return;
        }
        if self.presenter_grid || self.state.slide >= doc.slides.len() {
            self.remote_hidden = HiddenPictures::default();
            return;
        }
        let aspect = slide_aspect((doc.slide_size.width / doc.slide_size.height) as f32);
        let side = (crate::presenter::MAX_PREVIEW_SIDE as u32).min(craft::ui::primitives::texture_side(ctx)) as f32;
        let (width, height) = if aspect >= 1.0 { (side, side / aspect) } else { (side * aspect, side) };
        let size = (width.round().max(1.0) as u32, height.round().max(1.0) as u32);
        let super::render::FrameInputs { key, animating, t, plays, stamps, times, .. } =
            super::render::frame_inputs(self, doc, media, now, gifs, size);
        if animating || self.remote_hidden.current.as_ref().is_none_or(|(source, previous, _)| !Arc::ptr_eq(source, doc) || previous != &key) {
            let timeline = self.timeline(doc).clone();
            let image = super::render::render_frame(
                doc,
                key.slide,
                timeline,
                key.step,
                t,
                key.size,
                key.hidden.clone(),
                &times,
                super::render::render_threads(),
                &plays,
                &stamps,
                None,
            );
            self.remote_hidden.current = Preview::from_image(&image).map(|preview| (Arc::clone(doc), key, preview));
        }
        if let Some(next) = self.state.peek_next(doc) {
            if self.remote_hidden.next.as_ref().is_none_or(|(source, slide, preview)| {
                !Arc::ptr_eq(source, doc) || *slide != next || (preview.width, preview.height) != (size.0 as usize, size.1 as usize)
            }) {
                let image = super::render::render_preview(doc, next, size);
                self.remote_hidden.next = Preview::from_image(&image).map(|preview| (Arc::clone(doc), next, preview));
            }
        } else {
            self.remote_hidden.next = None;
        }
    }

    pub(crate) fn hidden_presenter_snapshot(
        &mut self,
        ctx: &egui::Context,
        doc: &Arc<Presentation>,
        now: f64,
        link: &mut dyn WindowLink,
    ) -> Option<String> {
        remote_snapshot(ctx, self, doc, now, link, true).err().map(|error| link_message(Env::of_root(ctx), error))
    }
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

fn link_message(env: Env, error: LinkError) -> String {
    let text = match error {
        LinkError::Blocked => "Presenter popup was blocked. Use Open presenter window to retry.",
        LinkError::Closed => "Presenter window is closed.",
        LinkError::TooLarge => "Presenter window update exceeds the message size limit.",
        LinkError::Failed(message) => return message,
        _ => "Presenter window is unavailable.",
    };
    env.view().resolve(&Word::plain(text).into()).as_str().to_owned()
}
