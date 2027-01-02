use super::commands::{ShowCommands, ShowWindow, run_command_with_mic};
use super::frames::{self, ShowFrameOptions};
use super::media::{media_bar_height, media_bar_seek, media_bar_target, media_bar_toggle, shapes_under_pointer};
use super::presenter::{PresenterTimer, presenter_pass};
use super::tool::{Out, ShowTool};
use super::{Blank, PresenterStart, QueuedAction, Show, ShowZoomInputs, SlideApp, bars, grid, record};
use craft::behavior::canvas::zoom;
use craft::behavior::kurbo::{Point, Rect as DocRect, Size};
use craft::behavior::{CanvasView, IconId, PixelSize, Proposal, ZoomFloor, ZoomScheme};
use craft::theme::{ControlSize, Mode};
use craft::timeline::ui::transport::MediaControls;
use craft::ui::bars::BarBackgroundPress;
use craft::ui::buttons::IconButton;
use craft::ui::canvas::{
    AppPaint, Canvas, NavigationOptions, PageBorder, PageFrame, Pasteboard, PasteboardColor, RasterDisplay, ScrollBounds, ToolHost, ViewCommands,
    ViewFit, ViewTarget, WheelScheme, tool_pass, with_canvas_space,
};
use craft::ui::contract::{Bind, BodyCx, Pad, Props as _, Show as _, ShowContainer as _, ThemeScope, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::texture_side;
use craft::ui::runtime::commands::{CommandState, Commands as _};
use craft::ui::runtime::env::{Word, with_env};
use craft::ui::runtime::keys::{Intent, with_window_intents};
use craft::ui::runtime::{frame, measure, pointer};
use craft::ui::style::TypeRole;
use deckcraft_model::Presentation;
use egui::{Rect, Ui, UiBuilder};
use serde_json::json;
use std::sync::Arc;

struct PagePass<'a> {
    doc: &'a Arc<Presentation>,
    doc_uid: u64,
    now: f64,
    room: Rect,
    record_slide: Option<Rect>,
    zoom: ShowZoomInputs<'a>,
}

/// Runs the audience page's controls, pointer tool and picture in the same pass.
pub(crate) fn ui(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>) {
    let ctx = ui.ctx().clone();
    if measure::active(&ctx) {
        return;
    }
    let Some(mut show) = app.show.take() else { return };
    let owner_uid = show.doc_uid.or_else(|| app.session.active().map(|d| d.uid));
    let Some((doc_uid, doc)) = owner_uid.and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid).map(|d| (uid, d.doc.clone()))) else {
        if let Some(host) = app.services.presenter.as_mut() {
            host.close();
        }
        app.media.stop_owned(crate::media::Owner::Show);
        // Closing show-owned playback media does not stop microphone capture: release it here, or
        // a `file.close` that took the document leaves the microphone running.
        if show.mic_tried {
            app.stop_mic();
        }
        app.show = None;
        return;
    };
    let now = show.clock(frame::clock(&ctx));
    if !show.started {
        show.presenter = match show.presenter_start {
            PresenterStart::Off => false,
            PresenterStart::Forced => true,
            PresenterStart::Setting => crate::app::second_display(&ctx),
        };
    }
    begin_show(&mut show, &doc, now);
    show.observe_visible_frame(now, web_time::Instant::now());
    if show.record || show.rehearse {
        show.remember_slide(&doc, show.state.slide);
    }
    show.expire_goto(now);
    // Trigger clocks precede controls and the pointer tool, including passes showing the grid.
    show.tick_triggers(&doc, now);
    show.frames.initialize(&ctx, &app.host, ShowFrameOptions::default());

    let room = ui.max_rect();
    let canvas_room = bars::slide_room(room, show.reading);
    let size = Size::new(doc.slide_size.width, doc.slide_size.height);
    let target = ViewTarget::new(size).fit(ViewFit::EdgeToEdge);
    let pixels_per_point = bcx.env.scale().0;
    let mut fitted = CanvasView::new(canvas_room, Point::ZERO, 1.0);
    let inherited = bcx.env.get::<ZoomScheme>();
    ViewCommands::FitOnScreen.apply(&mut fitted, &target, None, pixels_per_point, &inherited);
    let mut scheme = ZoomScheme::PHOTOSHOP.with_hundred(zoom::device(&fitted, pixels_per_point));
    scheme.floor = ZoomFloor::Fixed(1.0);
    scheme.max = 4.0;
    scheme.rungs = &[1.0, 2.0, 4.0];
    if !show.zoomed {
        show.view = fitted;
    }
    let mut out = Out { keep: true, actions: vec![] };
    let record_layout = (show.record && !show.recording_preview).then(|| record::layout(ui.max_rect(), &doc, &show.record_view));
    if let Some(layout) = &record_layout {
        ui.painter().rect_filled(layout.full, egui::CornerRadius::ZERO, egui::Color32::from_rgb(16, 16, 18));
    }
    let pass = PagePass {
        doc: &doc,
        doc_uid,
        now,
        room,
        record_slide: record_layout.as_ref().map(|layout| layout.slide),
        zoom: ShowZoomInputs { size, pixels_per_point, scheme: &scheme },
    };
    let media_wake =
        if show.grid { grid_pass(app, ui, bcx, &mut show, &pass, &mut out) } else { canvas_pass(app, ui, bcx, &mut show, &pass, &mut out) };
    if out.keep && show.presenter && !show.reading {
        out.keep &= presenter_pass(ui, app, &mut show, &doc, now);
    }
    // A plain Enter or Escape is the window's, never a shortcut: the page reads the ones nothing else took, last in its
    // pass.
    if out.keep && with_window_intents(&ctx, false, |intents| intents.take(Intent::Submit)) {
        out.keep &= run_command_with_mic(&mut show, &doc, now, ShowCommands::GoToTyped, ShowWindow::Audience, &pass.zoom, &mut app.services.mic);
    }
    if out.keep && !record_owns_escape(&show, &ctx) && with_window_intents(&ctx, false, |intents| intents.take(Intent::Cancel)) {
        out.keep &= run_command_with_mic(&mut show, &doc, now, ShowCommands::Cancel, ShowWindow::Audience, &pass.zoom, &mut app.services.mic);
    }
    let wake = match (show.next_wake(&doc, &app.media, now), media_wake) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if out.keep
        && let Some(wake) = wake
    {
        frame::request_repaint_after(&ctx, (wake - now).max(0.0));
    }
    show.last_now = now;
    if let Some(layout) = &record_layout {
        out.keep &= super::record::ui(app, ui, &mut show, &doc, doc_uid, now, layout);
    }
    finish(app, show, now, out.keep);
}

fn grid_pass(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>, show: &mut Show, p: &PagePass<'_>, out: &mut Out) -> Option<f64> {
    let ctx = ui.ctx().clone();
    publish(bcx, show);
    bars::show(ui, show, p.doc, p.room, p.now);
    let thumbs = crate::thumb_source::thumbnails(&ctx);
    let source = crate::thumb_source::DeckThumbs::new(p.doc.clone(), app.ui.grayscale);
    let picked = grid::sheet(
        ui,
        grid::GridSource::Deck { doc: p.doc, thumbs: &thumbs, source: &source },
        show.state.slide,
        p.doc.slides.len(),
        super::zoom::slide_aspect(p.doc),
    );
    if let Some(index) = picked {
        show.grid = false;
        show.blank = None;
        show.dismiss_zoom(&p.zoom);
        let from = show.state.slide;
        let action = show.state.goto(p.doc, index);
        out.actions.push(QueuedAction { action, from: Some(from) });
    }
    commands(bcx, show, p.doc, p.now, &p.zoom, out, &mut app.services.mic);
    advance(app, show, p.doc_uid, p.doc, p.now, out);
    let room = p.record_slide.unwrap_or_else(|| bars::slide_room(p.room, show.reading));
    prepare(app, show, p.doc, p.doc_uid, &ctx, p.now, room)
}

fn canvas_pass(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>, show: &mut Show, p: &PagePass<'_>, out: &mut Out) -> Option<f64> {
    let ctx = ui.ctx().clone();
    // A zoomed slide stays over the fitted picture, as production's zoom window stays on the slide.
    let target = ViewTarget::new(p.zoom.size).fit(ViewFit::EdgeToEdge).scroll(ScrollBounds::Fitted);
    let room = p.record_slide.unwrap_or_else(|| bars::slide_room(p.room, show.reading));
    let mut navigation = NavigationOptions::default();
    navigation.wheel = WheelScheme::Document;
    navigation.pinch_zooms = false;
    navigation.trackpad_rotate = false;
    navigation.touch_gestures = false;
    if show.reading {
        bars::show(ui, show, p.doc, p.room, p.now);
    }
    // A discrete mouse-wheel notch turns one slide per line at once; point-based trackpad
    // gestures keep the canvas's own page turn.
    show.wheel_taken = false;
    // A wheel over the notes pane belongs to that pane; with no pointer over the page (tests,
    // keyboard-only frames) the line wheel still pages.
    let over_other_pane = ctx.pointer_hover_pos().is_some_and(|pos| !room.contains(pos));
    if !show.pen && !show.zoomed && !over_other_pane {
        wheel_lines(&ctx, show, p.doc, p.now, out);
    }
    let mut media_wake = None;
    with_env(
        ui,
        |env| {
            env.values.set(*p.zoom.scheme);
        },
        |ui| {
            let mut child = ui.new_child(UiBuilder::new().id_salt("show.canvas.room").max_rect(room));
            Canvas::new(Word::plain("Slide show"))
                .document(target)
                .view(Bind::given(show.view))
                .navigation(navigation)
                .keys_to_body(true)
                .pasteboard(PasteboardColor::Black)
                .show(&mut child, |ui, body| {
                    let Some(mut pass) = tool_pass(&body.env) else { return };
                    let Some(mut space) = pass.space else { return };
                    // The letterbox around the slide is the canvas's black pasteboard, under everything the show draws;
                    // the end screen has no slide, so it is black throughout.
                    let page = [PageFrame::new(DocRect::from_origin_size((0.0, 0.0), p.zoom.size))];
                    let pages: &[PageFrame] = if show.ended { &[] } else { &page };
                    Pasteboard::new(Word::plain("Slide show pasteboard"), pages).border(PageBorder::None).show_at(ui, body.rect);
                    let given = show.view.zoom;
                    show.view = pass.view.unwrap_or_else(|| space.target());
                    // The canvas zooms only with Ctrl or Cmd + wheel here; that zoom takes over an armed zoom click.
                    if show.view.zoom != given {
                        show.zoom_arm = false;
                    }
                    show.zoomed = zoom::device(&show.view, p.zoom.pixels_per_point) > p.zoom.scheme.hundred * 1.001;
                    publish(bcx, show);
                    if !show.reading {
                        bars::show(ui, show, p.doc, p.room, p.now);
                    }
                    media_controls(app, ui, show, p.doc, p.doc_uid, p.now, space.view);
                    commands(bcx, show, p.doc, p.now, &p.zoom, out, &mut app.services.mic);

                    // Commands may reset the view; the tool must receive that view in this pass.
                    space.set_view(show.view);
                    pass.space = Some(space);
                    pass.view = Some(show.view);
                    run_tool(ui, show, p, out, &pass, &mut app.services.mic);
                    advance(app, show, p.doc_uid, p.doc, p.now, out);
                    if !show.zoomed {
                        show.view.rect = pass.rect;
                        ViewCommands::FitOnScreen.apply(&mut show.view, &target, None, p.zoom.pixels_per_point, p.zoom.scheme);
                    }
                    media_wake = prepare(app, show, p.doc, p.doc_uid, &ctx, p.now, pass.rect);
                    space.set_view(show.view);
                    if show.ended {
                        // The end screen is the black letterbox with its notice; the bar stays over it.
                        end_notice(ui, pass.rect);
                        return;
                    }
                    // A zoomed slide stays within the fitted picture: the letterbox bands, painted over it in the
                    // picture slot and so under the controls, stay black.
                    let fitted = fitted_picture(pass.rect, &target, &p.zoom);
                    with_canvas_space(ui, space, |ui| {
                        let frames = &show.frames;
                        let media = &app.media;
                        let picture = AppPaint::new(|cx, view| frames::paint(frames, media, p.doc, cx, view));
                        RasterDisplay::painted(
                            Word::plain("Slide"),
                            PixelSize::new(p.zoom.size.width.max(1.0).ceil() as u32, p.zoom.size.height.max(1.0).ceil() as u32),
                            picture,
                        )
                        .picture()
                        .show_at(ui, pass.rect);
                    });
                    if show.zoomed {
                        space.paint_picture(&ctx, letterbox(pass.rect, fitted));
                    }
                });
        },
    );
    media_wake
}

/// Discrete wheel input must not share the trackpad's gesture gate. Keep every completed line in
/// the order it arrived, including several notches in one frame, so movement at a boundary is not
/// lost: a backward then forward notch at the first slide still moves forward. High-resolution
/// and free-spin wheels send fractions of a line, accumulated in `show.wheel_carry`; a change of
/// direction drops the leftover. The line events are taken out of the frame so the canvas's own
/// wheel navigation does not turn the page a second time.
fn wheel_lines(ctx: &egui::Context, show: &mut Show, doc: &Presentation, now: f64, out: &mut Out) {
    // A multi-pass layout replays the frame's events; only the pass that is kept may move slides,
    // but every pass must take the lines out so the canvas does not also turn the page.
    let act = !ctx.will_discard();
    let mut steps = Vec::new();
    let mut handled = false;
    ctx.input_mut(|input| {
        let slides = doc.slides.len();
        input.events.retain(|event| {
            let egui::Event::MouseWheel { unit, delta, modifiers, .. } = event else { return true };
            if !matches!(unit, egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page)
                || modifiers.ctrl
                || modifiers.command
                || modifiers.shift
                || !delta.y.is_finite()
                || delta.y == 0.0
                || delta.y.abs() < delta.x.abs()
            {
                return true;
            }
            if act {
                // The eraser is an ink tool like the pen: swallow the wheel so it does not page.
                if show.ink_mode() != super::InkMode::Eraser {
                    if show.wheel_carry * delta.y < 0.0 {
                        show.wheel_carry = 0.0;
                    }
                    show.wheel_carry += delta.y;
                    // The small slack keeps sums such as 10 × 0.1 from falling just short of a line.
                    let whole = (show.wheel_carry.abs() + 1e-4).floor();
                    show.wheel_carry -= whole.copysign(show.wheel_carry);
                    let count = whole.min(slides as f32) as usize;
                    if count > 0 {
                        steps.push(if delta.y < 0.0 { count as i32 } else { -(count as i32) });
                    }
                }
            }
            handled = true;
            false
        });
    });
    show.wheel_taken = handled;
    if !handled || !act {
        return;
    }
    // Each line is applied in arrival order against the state the preceding line left.
    for by in steps {
        let count = by.unsigned_abs() as usize;
        if show.ended {
            if by > 0 {
                out.keep = false;
                break;
            }
            show.ended = false;
            // Resume the last visible slide, even when the show ended from a hidden tail.
            let Some(target) = show.state.last_index(doc) else { continue };
            let from = show.state.slide;
            let action = show.state.goto(doc, target);
            out.actions.push(QueuedAction { action, from: Some(from) });
            if count > 1
                && let Some(target) = show.state.visible_step_clamped(doc, target, false, count - 1)
            {
                let from = show.state.slide;
                let action = show.state.goto(doc, target);
                out.actions.push(QueuedAction { action, from: Some(from) });
            }
            continue;
        }
        let forward = by > 0;
        // A forward notch only finishes the slide's transition while it plays (#2084).
        if forward && show.finish_transition(show.clock(now)) {
            continue;
        }
        match show.state.visible_step_clamped(doc, show.state.slide, forward, count) {
            Some(target) if target != show.state.slide => {
                let from = show.state.slide;
                let action = show.state.goto(doc, target);
                out.actions.push(QueuedAction { action, from: Some(from) });
            }
            Some(_) | None if forward => {
                // A looping show wraps from its last visible slide to the first instead of ending.
                if deckcraft_anim::looping(doc)
                    && let Some(first) = show.state.first_index(doc)
                {
                    let from = show.state.slide;
                    let action = show.state.goto(doc, first);
                    out.actions.push(QueuedAction { action, from: Some(from) });
                    if count > 1
                        && let Some(target) = show.state.visible_step_clamped(doc, first, true, count - 1)
                    {
                        let from = show.state.slide;
                        let action = show.state.goto(doc, target);
                        out.actions.push(QueuedAction { action, from: Some(from) });
                    }
                } else {
                    // A notch that cannot move forward shows the end screen instead of being
                    // swallowed, as a trackpad flick past the last slide does.
                    show.state.end();
                    show.ended = true;
                }
            }
            _ => {}
        }
    }
}

/// The slide's rect on screen when fitted to `rect`, as the unzoomed show draws it.
fn fitted_picture(rect: Rect, target: &ViewTarget, zoom: &ShowZoomInputs<'_>) -> Rect {
    let mut view = CanvasView::new(rect, Point::ZERO, 1.0);
    ViewCommands::FitOnScreen.apply(&mut view, target, None, zoom.pixels_per_point, zoom.scheme);
    Rect::from_two_pos(view.to_screen(Point::ZERO), view.to_screen(Point::new(zoom.size.width, zoom.size.height)))
}

/// The black bands of `room` around `picture`, as the projector's letterbox.
fn letterbox(room: Rect, picture: Rect) -> Vec<egui::Shape> {
    let picture = picture.intersect(room);
    [
        Rect::from_min_max(room.min, egui::pos2(room.max.x, picture.min.y)),
        Rect::from_min_max(egui::pos2(room.min.x, picture.max.y), room.max),
        Rect::from_min_max(egui::pos2(room.min.x, picture.min.y), egui::pos2(picture.min.x, picture.max.y)),
        Rect::from_min_max(egui::pos2(picture.max.x, picture.min.y), egui::pos2(room.max.x, picture.max.y)),
    ]
    .into_iter()
    .filter(|band| band.is_positive())
    .map(|band| egui::Shape::rect_filled(band, 0.0, egui::Color32::BLACK))
    .collect()
}

/// The end screen's notice, centred along the top in the show's muted light ink.
fn end_notice(ui: &mut Ui, rect: Rect) {
    let mut child = ui.new_child(UiBuilder::new().id_salt("show.end").max_rect(rect));
    Stack::new().fill_width().theme(ThemeScope::new().mode(Mode::Dark)).pad(Pad::Roomy).show(&mut child, |ui, _| {
        Row::new().fill_width().align(RowAlign::Center).show(ui, |ui, _| {
            Text::new(Word::plain("End of slide show, click to exit.")).role(TypeRole::BodyLarge).shade(Shade::Muted).show(ui);
        });
    });
}

fn run_tool(ui: &mut Ui, show: &mut Show, p: &PagePass<'_>, out: &mut Out, pass: &craft::ui::canvas::ToolPass, mic: &mut super::MicSlot) {
    let at = pointer::frame(ui.ctx()).pos.filter(|at| pass.rect.contains(*at)).map(|at| show.view.to_doc(at));
    let under = if !show.grid
        && !show.pen
        && !show.laser
        && !show.ended
        && show.blank.is_none()
        && !show.zoomed
        && !show.zoom_arm
        && !ToolHost::controls_pressing(ui.ctx(), pass.id)
    {
        // PLAN: assumed shapes_under_pointer(show, doc, at: Point, now) -> Option<Under> (show-w4)
        at.and_then(|at| shapes_under_pointer(show, p.doc, at, p.now))
    } else {
        None
    };
    let Some(space) = pass.space else { return };
    let reply = with_canvas_space(ui, space, |ui| {
        ToolHost::new().enabled(out.keep && !show.grid).run(ui, pass, &mut ShowTool { show: &mut *show, doc: p.doc, mic, under, out: &mut *out })
    });
    if let Some(view) = reply.view {
        show.view = view;
    }
    // A still pointer hides over everything, links included; the pen's and the magnifier's crosshair stay.
    if !show.pen && !show.zoom_arm && show.hides_idle_cursor(p.now) {
        pass.hide_pointer(ui);
    }
}

fn publish(bcx: &mut BodyCx<'_>, show: &Show) {
    for (command, checked) in [
        (ShowCommands::Pen, show.pen),
        (ShowCommands::Laser, show.laser),
        (ShowCommands::Black, show.blank == Some(Blank::Black)),
        (ShowCommands::White, show.blank == Some(Blank::White)),
        (ShowCommands::Grid, show.grid),
    ] {
        bcx.publish(command, CommandState::new().checked(checked));
    }
    let title = bcx.env.resolve(&Word::plain(show.zoom_label()).into());
    bcx.publish(ShowCommands::Zoom, CommandState::new().checked(show.zoom_arm || show.zoomed).title(title.as_str()));
}

fn commands(
    bcx: &mut BodyCx<'_>,
    show: &mut Show,
    doc: &Arc<Presentation>,
    now: f64,
    zoom: &ShowZoomInputs<'_>,
    out: &mut Out,
    mic: &mut super::MicSlot,
) {
    // An action queued earlier in this pass (a wheel notch or a grid pick) has already moved
    // the show state; apply it before a keyboard command reads `from` and computes its own
    // action, so two inputs in one frame advance twice from A to C and attribute A's dwell to A.
    for queued in std::mem::take(&mut out.actions) {
        super::before_slide_change_with(mic, show, doc, now, &queued.action, queued.from);
        out.keep &= show.apply_with_source(queued.action, doc, now, queued.from);
    }
    // take_command drains only this pass's firings; reruns never replay a held key or a previous click.
    while let Some((command, _)) = bcx.take_command::<ShowCommands>() {
        out.keep &= run_command_with_mic(show, doc, now, command, ShowWindow::Audience, zoom, mic);
    }
}

fn prepare(app: &mut SlideApp, show: &mut Show, doc: &Arc<Presentation>, doc_uid: u64, ctx: &egui::Context, now: f64, room: Rect) -> Option<f64> {
    let gifs = app.media.gifs(doc_uid, doc, show.state.slide, now, &app.session.gif_paused);
    #[cfg(target_arch = "wasm32")]
    show.frames.run_inline(1);
    let room_px = (room.size() * ctx.pixels_per_point()).min(egui::Vec2::splat(texture_side(ctx) as f32));
    frames::prepare(show, doc, &app.media, ctx, now, &gifs, room_px)
}

fn media_controls(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, doc: &Presentation, doc_uid: u64, now: f64, view: CanvasView) {
    if !doc.show.show_media_controls || !show.pointer_awake(now) || show.zoomed || show.zoom_arm || show.ended || show.blank.is_some() {
        return;
    }
    let pointer = pointer::frame(ui.ctx()).pos;
    if let Some(at) = pointer.map(|p| view.to_doc(p)) {
        let height = media_bar_height(ui.ctx(), &craft::ui::runtime::env::Env::of(ui));
        if let Some((id, clip, rect)) = media_bar_target(doc, show, view, at, height) {
            media_bar(app, ui, show, doc, doc_uid, (id, clip, rect));
        }
    }
    if show.pen || show.laser {
        return;
    }
    let gifs = app.media.gifs(doc_uid, doc, show.state.slide, now, &app.session.gif_paused);
    for gif in gifs {
        let x = gif.rect;
        let rect = Rect::from_two_pos(view.to_screen(Point::new(x.x, x.y)), view.to_screen(Point::new(x.x + x.w, x.y + x.h)));
        if !pointer.is_some_and(|p| rect.contains(p)) {
            continue;
        }
        let button_rect = crate::media::gif_button_rect(rect);
        let mut child = ui.new_child(UiBuilder::new().id_salt(("show.gif", gif.id.0)).max_rect(button_rect));
        let mut button = IconButton::new(IconId::new(if gif.paused { "play" } else { "pause" }))
            .label(Word::plain(tl!(if gif.paused { "Play animated GIF" } else { "Pause animated GIF" })))
            .variant(IconButton::OVER_PICTURE);
        if button_rect.height() < button.measure_in(&child, Proposal::Ideal).y {
            button = button.size(ControlSize::Sm);
        }
        if clicked(&button.show(&mut child)) {
            let _ = app.run("media.gifPlay", json!({"id": gif.id}));
        }
    }
}

fn media_bar(
    app: &mut SlideApp,
    ui: &mut Ui,
    show: &mut Show,
    doc: &Presentation,
    doc_uid: u64,
    (id, clip, rect): (deckcraft_model::ShapeId, deckcraft_model::MediaClip, Rect),
) {
    let status = app.media.status(id);
    let position = status.as_ref().map_or(clip.trim_start_ms as f64 / 1000.0, |s| s.position);
    let duration = status.as_ref().map(|s| s.duration).filter(|d| *d > 0.0).unwrap_or(clip.duration_ms as f64 / 1000.0);
    let playing = status.as_ref().is_some_and(|s| matches!(s.state, deckcraft_media::PlayState::Playing | deckcraft_media::PlayState::Loading));
    let mut controls = MediaControls::new(Word::plain("Media controls"), position, duration)
        .over_picture()
        .playing(playing)
        .trim((clip.trim_start_ms as f64 / 1000.0, (duration - clip.trim_end_ms as f64 / 1000.0).max(0.0)))
        .background_press(BarBackgroundPress::Absorb);
    if let Some(error) = status.as_ref().and_then(|s| s.error.as_ref()) {
        controls = controls.error(error.clone());
    }
    let mut child = ui.new_child(UiBuilder::new().id_salt(("show.media", id.0)).max_rect(rect));
    let result = controls.show(&mut child);
    if result.toggle {
        media_bar_toggle(app, show, doc_uid, doc, id, &clip);
    }
    if let Some(position) = result.seek.landed().copied().or_else(|| result.nudge.map(|dt| (position + dt).max(0.0))) {
        media_bar_seek(app, show, doc_uid, doc, id, &clip, position);
    }
}

fn begin_show(show: &mut Show, doc: &Presentation, now: f64) {
    if !show.started {
        show.started = true;
        if !show.capturing {
            show.slide_start = now;
            show.step_start = now;
            // Each origin uses a visible frame time so hiding shifts every clock by the same interval.
            show.step_end = now;
            show.show_start = now;
        }
        show.timer = PresenterTimer::start(show.show_start);
        show.last_move = now;
        show.after_enter(doc, now);
    }
}

fn advance(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64, out: &mut Out) {
    // A step started by this click restarts its clock before the clock is read.
    for queued in out.actions.drain(..) {
        super::before_slide_change(app, show, doc, now, &queued.action, queued.from);
        if !show.apply_with_source(queued.action, doc, now, queued.from) {
            out.keep = false;
        }
    }
    if !show.queue_clock_actions(doc, &app.media, now, &mut out.actions) {
        out.keep = false;
    }
    for queued in std::mem::take(&mut out.actions) {
        super::before_slide_change(app, show, doc, now, &queued.action, queued.from);
        if !show.apply_with_source(queued.action, doc, now, queued.from) {
            out.keep = false;
        }
    }
    if show.state.playing {
        let step = show.state.step;
        show.cue_media(doc, step, now - show.step_start);
    }
    show.sync_media(&mut app.media, doc_uid, doc, now);
}

/// Whether the Record shell owns Escape this frame: a running or paused take, its end-recording
/// confirmation, or the notes field (including the frame egui leaves it on Escape) must not be
/// closed by the show's plain Cancel command. The notes field uses Escape only to leave the field.
pub(super) fn record_owns_escape(show: &Show, ctx: &egui::Context) -> bool {
    show.record
        && !show.recording_preview
        && (show.record_view.status != super::record::RecordStatus::Idle || show.record_view.close_confirm || super::record::notes_owns_escape(ctx))
}

fn finish(app: &mut SlideApp, mut show: Show, now: f64, keep: bool) {
    if keep {
        app.show = Some(show);
        return;
    }
    // A recorded take is unsaved work: commit it once before dropping the show. If nothing could
    // be written, keep the show and its take open so the user can retry instead of losing it.
    if let Err(reason) = super::finish_show(app, &mut show, now) {
        app.set_status(reason);
        app.show = Some(show);
        return;
    }
    if show.rehearse {
        show.timings.push((show.state.slide, now - show.slide_start));
        for (i, secs) in show.timings.clone() {
            let _ = app.run("transition.timing", json!({"index": i, "after": (secs * 1000.0).round() as u64}));
        }
        app.set_status("Slide timings recorded.");
    }
}
