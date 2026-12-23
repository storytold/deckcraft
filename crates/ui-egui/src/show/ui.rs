use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{self, ShowFrameOptions};
use super::media::{cancel_pending_media, media_bar_height, media_bar_target, run_media_cues, run_pending_media, shapes_under_pointer, show_media};
use super::presenter::{PresenterTimer, presenter_pass};
use super::tool::{Out, ShowTool};
use super::{Blank, PresenterStart, Show, ShowZoomInputs, SlideApp, bars, grid};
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
    zoom: ShowZoomInputs<'a>,
}

/// Runs the audience page's controls, pointer tool and picture in the same pass.
pub(crate) fn ui(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>) {
    let ctx = ui.ctx().clone();
    if measure::active(&ctx) {
        return;
    }
    let Some((doc_uid, doc)) = app.session.active().map(|d| (d.uid, d.doc.clone())) else {
        app.show = None;
        if let Some(host) = app.services.presenter.as_mut() {
            host.close();
        }
        app.media.stop_owned(crate::media::Owner::Show);
        return;
    };
    let Some(mut show) = app.show.take() else { return };
    let raw_now = frame::clock(&ctx);
    let now = show.clock(raw_now);
    show.observe_visible_frame(now, web_time::Instant::now());
    if !show.started {
        show.presenter = match show.presenter_start {
            PresenterStart::Off => false,
            PresenterStart::Forced => true,
            PresenterStart::Setting => crate::app::second_display(&ctx),
        };
    }
    begin_show(&mut show, &doc, now);
    show.expire_goto(now);
    // Trigger clocks precede controls and the pointer tool, including passes showing the grid.
    show.tick_triggers(&doc, now);
    show.frames.initialize(&ctx, &app.host, ShowFrameOptions::default());

    let room = show_room(ui.max_rect(), &show, &doc);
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
    let pass = PagePass { doc: &doc, doc_uid, now, room, zoom: ShowZoomInputs { size, pixels_per_point, scheme: &scheme } };
    let media_wake =
        if show.grid { grid_pass(app, ui, bcx, &mut show, &pass, &mut out) } else { canvas_pass(app, ui, bcx, &mut show, &pass, &mut out) };
    if out.keep && show.presenter && !show.reading {
        out.keep &= presenter_pass(ui, app, &mut show, &doc, now);
    }
    // A plain Enter or Escape is the window's, never a shortcut: the page reads the ones nothing else took, last in its
    // pass.
    if out.keep && with_window_intents(&ctx, false, |intents| intents.take(Intent::Submit)) {
        out.keep &= run_command(&mut show, &doc, now, ShowCommands::GoToTyped, ShowWindow::Audience, &pass.zoom);
    }
    let record_owns_escape = show.record && !show.recording_preview && !show.grid && !show.zoomed && !show.zoom_arm && show.goto.is_empty();
    let nested_escape_owner = !record_owns_escape;
    if out.keep && nested_escape_owner && with_window_intents(&ctx, false, |intents| intents.take(Intent::Cancel)) {
        out.keep &= run_command(&mut show, &doc, now, ShowCommands::Cancel, ShowWindow::Audience, &pass.zoom);
        // The routed Cancel consumed the nested show state; consume the raw Escape too so the
        // Record shortcut loop cannot reopen the close confirmation in the same pass.
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
    let wake = match (show.next_wake(&doc, now), media_wake) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if out.keep
        && let Some(wake) = wake
    {
        frame::request_repaint_after(&ctx, (wake - now).max(0.0));
    }
    show.last_now = now;
    if show.record && !show.recording_preview {
        let layout = super::record::layout(ui.max_rect(), &doc, &show.record_view);
        out.keep &= super::record::ui(app, ui, &mut show, &doc, raw_now, &layout);
        // Resume shifts the clock in this pass: the last-observed time and hidden-time anchor must
        // describe the resumed clock, not the paused value read at the top of the pass.
        let resumed = show.clock(raw_now);
        show.last_now = resumed;
        show.observe_visible_frame(resumed, web_time::Instant::now());
    }
    finish(app, show, now, out.keep);
}

/// The canvas room: the Record layout's slide rect while the Record shell is up (so the slide is
/// fitted to the area the shell leaves), otherwise the whole page.
pub(crate) fn show_room(room: Rect, show: &Show, doc: &Presentation) -> Rect {
    if show.record && !show.recording_preview { super::record::layout(room, doc, &show.record_view).slide } else { room }
}

fn grid_pass(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>, show: &mut Show, p: &PagePass<'_>, out: &mut Out) -> Option<f64> {
    let ctx = ui.ctx().clone();
    publish(bcx, show);
    bars::show(ui, show, p.doc, p.room, p.now);
    let thumbs = crate::thumb_source::thumbnails(&ctx);
    let source = crate::thumb_source::DeckThumbs::new(p.doc.clone(), app.ui.grayscale);
    let picked =
        grid::sheet(ui, grid::GridSource::Deck { doc: p.doc, thumbs: &thumbs, source: &source }, show.state.slide, super::zoom::slide_aspect(p.doc));
    if let Some(index) = picked {
        show.grid = false;
        show.blank = None;
        show.dismiss_zoom(&p.zoom);
        out.actions.push(show.state.goto(p.doc, index));
    }
    commands(bcx, show, p.doc, p.now, &p.zoom, out);
    advance(app, show, p.doc_uid, p.doc, p.now, out);
    let room = bars::slide_room(p.room, show.reading);
    prepare(app, show, p.doc, p.doc_uid, &ctx, p.now, room)
}

fn canvas_pass(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>, show: &mut Show, p: &PagePass<'_>, out: &mut Out) -> Option<f64> {
    let ctx = ui.ctx().clone();
    // A zoomed slide stays over the fitted picture, as production's zoom window stays on the slide.
    let target = ViewTarget::new(p.zoom.size).fit(ViewFit::EdgeToEdge).scroll(ScrollBounds::Fitted);
    let room = bars::slide_room(p.room, show.reading);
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
    if !show.pen && !show.zoomed {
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
                    commands(bcx, show, p.doc, p.now, &p.zoom, out);

                    // Commands may reset the view; the tool must receive that view in this pass.
                    space.set_view(show.view);
                    pass.space = Some(space);
                    pass.view = Some(show.view);
                    run_tool(ui, show, p, out, &pass);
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
    let modal = show.record && !show.recording_preview && show.record_view.close_confirm;
    let over_chrome =
        show.record && !show.recording_preview && ctx.pointer_hover_pos().is_some_and(|p| show.record_view.chrome_contains(ctx.content_rect(), p));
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
            if modal || over_chrome {
                // Close confirmation and Record chrome (notes pane, bars) own wheel input:
                // consume wheel lines without navigating the slide.
                handled = true;
                return false;
            }
            if act {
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
            out.actions.push(show.state.goto(doc, target));
            if count > 1
                && let Some(target) = show.state.visible_step_clamped(doc, target, false, count - 1)
            {
                out.actions.push(show.state.goto(doc, target));
            }
            continue;
        }
        let forward = by > 0;
        // A forward notch only finishes the slide's transition while it plays (#2084).
        if forward && show.finish_transition(show.clock(now)) {
            continue;
        }
        match show.state.visible_step_clamped(doc, show.state.slide, forward, count) {
            Some(target) if target != show.state.slide => out.actions.push(show.state.goto(doc, target)),
            Some(_) | None if forward => {
                // A looping show wraps from its last visible slide to the first instead of ending.
                if deckcraft_anim::looping(doc)
                    && let Some(first) = show.state.first_index(doc)
                {
                    out.actions.push(show.state.goto(doc, first));
                    if count > 1
                        && let Some(target) = show.state.visible_step_clamped(doc, first, true, count - 1)
                    {
                        out.actions.push(show.state.goto(doc, target));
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

fn run_tool(ui: &mut Ui, show: &mut Show, p: &PagePass<'_>, out: &mut Out, pass: &craft::ui::canvas::ToolPass) {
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
        ToolHost::new().enabled(out.keep && !show.grid).run(ui, pass, &mut ShowTool { show: &mut *show, doc: p.doc, under, out: &mut *out })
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

fn commands(bcx: &mut BodyCx<'_>, show: &mut Show, doc: &Arc<Presentation>, now: f64, zoom: &ShowZoomInputs<'_>, out: &mut Out) {
    // take_command drains only this pass's firings; reruns never replay a held key or a previous click.
    while let Some((command, _)) = bcx.take_command::<ShowCommands>() {
        out.keep &= run_command(show, doc, now, command, ShowWindow::Audience, zoom);
    }
}

fn prepare(app: &mut SlideApp, show: &mut Show, doc: &Arc<Presentation>, doc_uid: u64, ctx: &egui::Context, now: f64, room: Rect) -> Option<f64> {
    let gifs = app.media.gifs(doc_uid, doc, show.state.slide, now, &app.session.gif_paused);
    #[cfg(target_arch = "wasm32")]
    show.frames.run_inline(1);
    let room_px = (room.size() * ctx.pixels_per_point()).min(egui::Vec2::splat(texture_side(ctx) as f32));
    let hide_live = crate::camera::capture_hides_live(app);
    frames::prepare(show, doc, &app.media, &app.camera, ctx, now, &gifs, room_px, hide_live)
}

fn media_controls(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, doc: &Presentation, doc_uid: u64, now: f64, view: CanvasView) {
    if !doc.show.show_media_controls || !show.pointer_awake(now) || show.zoomed || show.zoom_arm || show.ended || show.blank.is_some() {
        return;
    }
    let pointer = pointer::frame(ui.ctx()).pos;
    if let Some(at) = pointer.map(|p| view.to_doc(p)) {
        let height = media_bar_height(ui.ctx(), &craft::ui::runtime::env::Env::of(ui));
        if let Some((id, clip, rect)) = media_bar_target(doc, show, view, at, height) {
            media_bar(app, ui, show, doc, doc_uid, id, &clip, rect);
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
    id: deckcraft_model::ShapeId,
    clip: &deckcraft_model::MediaClip,
    rect: Rect,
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
        // The user took control: a delayed automatic start must not restart the clip later.
        cancel_pending_media(show, id);
        app.media.toggle(doc_uid, doc, id, clip, crate::media::Owner::Show);
    }
    if let Some(position) = result.seek.landed().copied().or_else(|| result.nudge.map(|dt| (position + dt).max(0.0))) {
        cancel_pending_media(show, id);
        app.media.seek(doc_uid, doc, id, clip, position, crate::media::Owner::Show);
    }
}

fn begin_show(show: &mut Show, doc: &Presentation, now: f64) {
    if !show.started {
        show.started = true;
        show.slide_start = now;
        show.step_start = now;
        // Each origin uses a visible frame time so hiding shifts every clock by the same interval.
        show.step_end = now;
        show.show_start = now;
        show.timer = PresenterTimer::start(now);
        show.last_move = now;
        show.after_enter(doc, now);
    }
}

fn advance(app: &mut SlideApp, show: &mut Show, doc_uid: u64, doc: &Presentation, now: f64, out: &mut Out) {
    // A step started by this click restarts its clock before the clock is read.
    for a in out.actions.drain(..) {
        crate::show::observe_mic_start(show, app.services.mic.as_deref(), now);
        super::before_slide_change(app, show, &a);
        if !show.apply(a, doc, now) {
            out.keep = false;
        }
        show.narration_slide = show.state.slide;
    }
    if !show.queue_clock_actions(doc, now, &mut out.actions) {
        out.keep = false;
    }
    for a in std::mem::take(&mut out.actions) {
        crate::show::observe_mic_start(show, app.services.mic.as_deref(), now);
        super::before_slide_change(app, show, &a);
        if !show.apply(a, doc, now) {
            out.keep = false;
        }
        show.narration_slide = show.state.slide;
    }
    if show.state.playing {
        let step = show.state.step;
        show.cue_media(doc, step, now - show.step_start);
    }
    show_media(app, show, doc_uid, doc, now);
    crate::show::media::run_ordered_media(app, show, doc_uid, doc, now);
}

fn finish(app: &mut SlideApp, mut show: Show, now: f64, keep: bool) {
    if keep {
        app.show = Some(show);
    } else {
        // Closing the Record view (Edit, Escape) saves the captured take before the Show drops,
        // but only into the deck the show started in: a control-channel `file.new` can make a
        // different deck active without ending the show.
        let same_doc = app.session.active().is_some_and(|d| d.uid == show.doc_uid);
        let mut recorded = same_doc;
        if same_doc {
            if let Some(doc) = app.session.active().map(|d| d.doc.clone()) {
                recorded = crate::show::save_take(app, &mut show, &doc, now);
                if !recorded && show.save_memory_only {
                    // Memory-only recovery: keep the paused Show alive so storage can be retried
                    // instead of dropping the take with the view. Durable recovery files still
                    // allow close even when the command batch was refused.
                    show.take_saved = false;
                    show.capturing = false;
                    app.stop_mic();
                    show.hold_after_failed_close(now);
                    let msg = "Could not save the take to disk; close is held until recovery storage is available.";
                    show.set_record_notice(msg);
                    app.show = Some(show);
                    app.set_status(msg);
                    return;
                }
                if show.rehearse && recorded {
                    app.set_status("Slide timings recorded.");
                }
            }
        } else {
            // Keep the take recoverable even though its deck is no longer active; never leave the
            // app-owned microphone capturing after the show closes.
            let kept = crate::show::stage_detached_take(app, &mut show, now);
            if kept.contains("no recovery file was written") {
                show.take_saved = false;
                show.capturing = false;
                app.stop_mic();
                show.hold_after_failed_close(now);
                let msg = "Could not save the take to disk; close is held until recovery storage is available.";
                show.set_record_notice(msg);
                app.show = Some(show);
                app.set_status(msg);
                return;
            }
            app.stop_mic();
            app.set_status(format!("The recording was not saved into the active deck: its presentation is no longer active{kept}"));
        }
        if let Some(host) = app.services.presenter.as_mut() {
            host.close();
        }
        app.media.stop_owned(crate::media::Owner::Show);

        if same_doc && recorded {
            let last = show.state.slide;
            let _ = app.run("slide.go", json!({"index": last}));
        }
    }
}
