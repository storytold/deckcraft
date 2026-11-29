use super::commands::{ShowCommands, ShowWindow, run_command};
use super::frames::{self, ShowFrameOptions};
use super::media::{media_bar_target, run_media_cues, shapes_under_pointer, show_media};
use super::presenter::{PresenterTimer, presenter_pass};
use super::tool::{Out, ShowTool};
use super::{Blank, PresenterStart, Show, ShowZoomInputs, SlideApp, bars, grid};
use craft::behavior::canvas::zoom;
use craft::behavior::kurbo::{Point, Rect as DocRect, Size};
use craft::behavior::{CanvasView, IconId, PixelSize, Proposal, ZoomFloor, ZoomScheme};
use craft::theme::ControlSize;
use craft::timeline::ui::transport::MediaControls;
use craft::ui::bars::BarBackgroundPress;
use craft::ui::buttons::IconButton;
use craft::ui::canvas::{
    AppPaint, Canvas, NavigationOptions, PageBorder, PageFrame, Pasteboard, PasteboardColor, RasterDisplay, ToolHost, ViewCommands, ViewFit,
    ViewTarget, WheelScheme, tool_pass, with_canvas_space,
};
use craft::ui::contract::{Bind, BodyCx, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::primitives::texture_side;
use craft::ui::runtime::commands::{CommandState, Commands as _};
use craft::ui::runtime::env::{Word, with_env};
use craft::ui::runtime::keys::{Intent, with_window_intents};
use craft::ui::runtime::{frame, measure, pointer};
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
    let now = frame::clock(&ctx);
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
    if out.keep && with_window_intents(&ctx, false, |intents| intents.take(Intent::Cancel)) {
        out.keep &= run_command(&mut show, &doc, now, ShowCommands::Cancel, ShowWindow::Audience, &pass.zoom);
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
    finish(app, show, now, out.keep);
}

fn grid_pass(app: &mut SlideApp, ui: &mut Ui, bcx: &mut BodyCx<'_>, show: &mut Show, p: &PagePass<'_>, out: &mut Out) -> Option<f64> {
    let ctx = ui.ctx().clone();
    publish(bcx, show);
    bars::show(ui, show, p.doc, p.room);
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
    let target = ViewTarget::new(p.zoom.size).fit(ViewFit::EdgeToEdge);
    let room = bars::slide_room(p.room, show.reading);
    let mut navigation = NavigationOptions::default();
    navigation.wheel = WheelScheme::Document;
    navigation.pinch_zooms = false;
    navigation.trackpad_rotate = false;
    navigation.touch_gestures = false;
    if show.reading {
        bars::show(ui, show, p.doc, p.room);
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
                    // The letterbox around the slide is the canvas's black pasteboard, under everything the show draws.
                    let page = [PageFrame::new(DocRect::from_origin_size((0.0, 0.0), p.zoom.size))];
                    Pasteboard::new(Word::plain("Slide show pasteboard"), &page).border(PageBorder::None).show_at(ui, body.rect);
                    let given = show.view.zoom;
                    show.view = pass.view.unwrap_or_else(|| space.target());
                    // The canvas zooms only with Ctrl or Cmd + wheel here; that zoom takes over an armed zoom click.
                    if show.view.zoom != given {
                        show.zoom_arm = false;
                    }
                    show.zoomed = zoom::device(&show.view, p.zoom.pixels_per_point) > p.zoom.scheme.hundred * 1.001;
                    publish(bcx, show);
                    if !show.reading {
                        bars::show(ui, show, p.doc, p.room);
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
                });
        },
    );
    media_wake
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
    if !show.pen && !show.zoom_arm && show.hides_idle_cursor(show.hold.unwrap_or(p.now)) {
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
    frames::prepare(show, doc, &app.media, ctx, now, &gifs, room_px)
}

fn media_controls(app: &mut SlideApp, ui: &mut Ui, show: &Show, doc: &Presentation, doc_uid: u64, now: f64, view: CanvasView) {
    if !doc.show.show_media_controls || !show.pointer_awake(now) || show.zoomed || show.zoom_arm || show.ended || show.blank.is_some() {
        return;
    }
    let pointer = pointer::frame(ui.ctx()).pos;
    if let Some(at) = pointer.map(|p| view.to_doc(p)) {
        // PLAN: assumed media_bar_target(doc, show, view: CanvasView, at: Point) -> Option<(ShapeId, MediaClip, Rect)> (show-w4)
        if let Some((id, clip, rect)) = media_bar_target(doc, show, view, at) {
            media_bar(app, ui, doc, doc_uid, id, &clip, rect);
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
            .label(Word::plain(if gif.paused { "Play animated GIF" } else { "Pause animated GIF" }))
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
        .playing(playing)
        .trim((clip.trim_start_ms as f64 / 1000.0, (duration - clip.trim_end_ms as f64 / 1000.0).max(0.0)))
        .background_press(BarBackgroundPress::Absorb);
    if let Some(error) = status.as_ref().and_then(|s| s.error.as_ref()) {
        controls = controls.error(error.clone());
    }
    let mut child = ui.new_child(UiBuilder::new().id_salt(("show.media", id.0)).max_rect(rect));
    let result = controls.show(&mut child);
    if result.toggle {
        app.media.toggle(doc_uid, doc, id, clip, crate::media::Owner::Show);
    }
    if let Some(position) = result.seek.landed().copied().or_else(|| result.nudge.map(|dt| (position + dt).max(0.0))) {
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
        if !show.apply(a, doc, now) {
            out.keep = false;
        }
    }
    if !show.queue_clock_actions(doc, now, &mut out.actions) {
        out.keep = false;
    }
    for a in std::mem::take(&mut out.actions) {
        if !show.apply(a, doc, now) {
            out.keep = false;
        }
    }
    if show.state.playing {
        let step = show.state.step;
        show.cue_media(doc, step, now - show.step_start);
    }
    show_media(app, show, doc_uid, doc);
    run_media_cues(app, show, doc_uid, doc);
}

<<<<<<< HEAD
fn finish(app: &mut SlideApp, mut show: Show, now: f64, keep: bool) {
=======
fn begin_slide(app: &mut SlideApp, show: &Show, f: &Fr, size: (u32, u32)) -> Sl {
    let Fr { ctx, doc, doc_uid, now, .. } = *f;
    let idx = show.state.slide;
    let step = show.state.step;
    // A main step or a triggered animation is running: the picture changes every frame.
    let animating = show.state.playing || show.state.trigger_playing();
    let t = if show.state.playing { now - show.step_start } else { 0.0 };
    let plays = show.state.trigger_plays();
    let stamps = show.state.trigger_stamps();
    let media = crate::media::slide_media(doc, idx);
    let hidden: Vec<ShapeId> = media
        .iter()
        .filter(|(id, _, clip)| clip.hidden_during_show(app.media.status(*id).is_some_and(|s| s.state != deckcraft_media::PlayState::Ended)))
        .map(|m| m.0)
        .collect();
    let gifs = app.media.gifs(doc_uid, doc, idx, now, &app.session.gif_paused);
    let times: Vec<_> = gifs.iter().map(|g| (g.id, g.t)).collect();
    crate::media::gif_repaint(ctx, &gifs);
    let gif = crate::media::gif_key(&gifs);
    let done: Vec<(ShapeId, usize)> = plays.iter().map(|p| (p.trigger, p.step)).collect();
    let key = Key { slide: idx, step, size, doc: std::sync::Arc::as_ptr(doc) as usize, hidden: hidden.clone(), plays: done, gif };
    let back_key = BackKey { slide: idx, size, doc: key.doc };
    Sl { idx, step, animating, t, plays, stamps, media, hidden, times, gifs, key, back_key, size }
}

fn frame_texture(show: &mut Show, f: &Fr, sl: &Sl) -> Option<TextureHandle> {
    let Fr { ctx, doc, .. } = *f;
    let Sl { idx, step, animating, size, .. } = *sl;
    if !animating && show.tex.as_ref().is_some_and(|(k, _)| *k == sl.key) {
        show.tex.as_ref().map(|(_, t)| t.clone())
    } else {
        // The frame rendered ahead of time, when it is this one (waiting for it beats starting over).
        let ready = match show.prefetch.take() {
            Some(p) if p.key == sl.key && !animating => p.rx.recv().ok(),
            _ => None,
        };
        let ci = match ready {
            Some(ci) => ci,
            None => {
                let tl = show.timeline(doc).clone();
                // Animating: the backdrop doesn't change, only the shapes over it are drawn.
                let back = animating.then(|| show.backdrop(doc, sl.back_key));
                render_frame(doc, idx, tl, step, sl.t, size, sl.hidden.clone(), &sl.times, render_threads(), &sl.plays, &sl.stamps, back.as_deref())
            }
        };
        if show.remote_opened && show.presenter {
            show.remote_preview = crate::presenter::Preview::from_image(&ci);
        }
        let tex = match show.tex.take() {
            Some((_, mut h)) => {
                crate::textures::replace(ctx, &mut h, ci);
                h
            }
            None => crate::textures::upload(ctx, "show", ci),
        };
        show.tex = Some((sl.key.clone(), tex.clone()));
        Some(tex)
    }
}

fn prefetch_next(app: &mut SlideApp, show: &mut Show, f: &Fr, sl: &Sl) {
    let Fr { doc, doc_uid, now, .. } = *f;
    let Sl { animating, size, .. } = *sl;
    // While this slide rests, render the next one's first frame (not one with GIFs, whose
    // frame depends on when it is entered).
    // A slide with animations gets its backdrop ready while it rests, so they start smoothly.
    if !animating && !show.timeline(doc).is_empty() {
        show.prefetch_backdrop(doc, sl.back_key);
    }
    if !animating && show.trans.is_none() && !show.preview_only {
        let next = show.state.peek_next(doc);
        let wanted = next.filter(|n| app.media.gifs(doc_uid, doc, *n, now, &app.session.gif_paused).is_empty());
        if let Some(n) = wanted
            && show.prefetch.as_ref().is_none_or(|p| p.key.slide != n || p.key.size != size || p.key.doc != std::sync::Arc::as_ptr(doc) as usize)
        {
            show.prefetch = start_prefetch(doc, n, size);
        }
    }
}

fn draw_transition(show: &mut Show, f: &Fr, sl: &Sl, painter: &egui::Painter, tex: &Option<TextureHandle>) -> bool {
    let Fr { ctx, doc, now, srect, .. } = *f;
    let Sl { idx, size, .. } = *sl;
    let mut drew = false;
    let morphing = show.trans.as_ref().is_some_and(|tr| tr.kind == "morph" && tr.from.is_some() && now - tr.start < tr.dur);
    let tl = if morphing { Some(show.timeline(doc).clone()) } else { None };
    let morph = match (&show.trans, tl) {
        (Some(tr), Some(tl)) => {
            let p = ((now - tr.start) / tr.dur.max(0.01)).clamp(0.0, 1.0);
            let hidden_b = |id: ShapeId| {
                let st = state_for(&tl, id, 0, 0.0, &[], &[]);
                !st.visible || st.opacity <= 0.0 || sl.hidden.contains(&id)
            };
            tr.from
                .and_then(|i| doc.slides.get(i).map(|a| (i, a)))
                .zip(doc.slides.get(idx))
                .map(|((i, a), b)| (i, deckcraft_anim::morph_frame(doc, a, b, p, &hidden_b)))
        }
        _ => None,
    };
    if let (Some((from, m)), Some(tr)) = (morph, show.trans.as_mut()) {
        let f = |id: ShapeId| ShapeState { opacity: m.opacity_of(id), ..Default::default() };
        let threads = if cfg!(target_arch = "wasm32") { 0 } else { std::thread::available_parallelism().map(|n| n.get().min(8) as u16).unwrap_or(0) };
        let opts =
            RenderOpts { scale: size.0 as f64 / doc.slide_size.width.max(1.0), size: Some(size), state: Some(&f), threads, ..Default::default() };
        let text: Vec<deckcraft_render::TextMorph> =
            m.text.iter().map(|x| deckcraft_render::TextMorph { old: x.old, new: x.new, from: x.from, to: x.to, chars: x.chars, t: m.mix }).collect();
        let paths: Vec<deckcraft_render::PathMorph> = m
            .paths
            .iter()
            .map(|x| deckcraft_render::PathMorph { id: x.id, from: x.from.clone(), from_box: x.from_box, to_box: x.to_box, t: m.mix })
            .collect();
        let img = deckcraft_render::render_blend(doc, (from, idx), m.mix, &m.shapes, &text, &paths, &opts);
        let ci = crate::textures::to_color_image(&img, false);
        let frame = match tr.morph.take() {
            Some(mut h) => {
                crate::textures::replace(ctx, &mut h, ci);
                h
            }
            None => crate::textures::upload(ctx, "morph", ci),
        };
        painter.image(frame.id(), srect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        tr.morph = Some(frame);
        drew = true;
        ctx.request_repaint();
    } else if let (Some(tr), Some(new)) = (show.trans.as_mut(), &tex) {
        let p = ((now - tr.start) / tr.dur.max(0.01)).clamp(0.0, 1.0);
        if p < 1.0 {
            // Slides split into background and content are rendered once per transition;
            // every frame only composites cached textures.
            if tr.parts.is_none() && deckcraft_anim::uses_slide_parts(&tr.kind, &tr.option) {
                tr.parts = Some(part_textures(ctx, doc, tr.from, idx, size));
            }
            if tr.old.is_none()
                && let Some(prev) = tr.from
                && !deckcraft_anim::uses_slide_parts(&tr.kind, &tr.option)
            {
                let threads =
                    if cfg!(target_arch = "wasm32") { 0 } else { std::thread::available_parallelism().map(|n| n.get().min(8) as u16).unwrap_or(0) };
                let timeline = ShowState::timeline(doc, prev);
                let step = timeline.steps();
                let ci = render_frame(doc, prev, timeline, step, 0.0, size, vec![], &[], threads, &[], &[], None);
                tr.old = Some(crate::textures::upload(ctx, "trans-old", ci));
            }
            let aspect = doc.slide_size.width / doc.slide_size.height.max(1.0);
            let part = |k: usize| tr.parts.as_ref().and_then(|p| p.get(k).cloned().flatten());
            let parts = [part(0), part(1), part(2), part(3)];
            for l in transition_layers(&tr.kind, &tr.option, tr.reverse, p, aspect) {
                let old_or_black = |t: Option<&TextureHandle>| match t {
                    Some(o) => quad_mesh(Some(o.id()), srect, &l, Color32::WHITE),
                    None => quad_mesh(None, srect, &l, Color32::BLACK),
                };
                let mesh = match l.source {
                    Source::Old => old_or_black(tr.old.as_ref()),
                    Source::New => quad_mesh(Some(new.id()), srect, &l, Color32::WHITE),
                    Source::Black => quad_mesh(None, srect, &l, Color32::BLACK),
                    Source::White => quad_mesh(None, srect, &l, Color32::WHITE),
                    Source::OldBack => old_or_black(parts[0].as_ref().or(tr.old.as_ref())),
                    Source::NewBack => quad_mesh(Some(parts[2].as_ref().unwrap_or(new).id()), srect, &l, Color32::WHITE),
                    Source::OldContent => match &parts[1] {
                        Some(t) => quad_mesh(Some(t.id()), srect, &l, Color32::WHITE),
                        None => continue,
                    },
                    Source::NewContent => match &parts[3] {
                        Some(t) => quad_mesh(Some(t.id()), srect, &l, Color32::WHITE),
                        None => continue,
                    },
                };
                painter.add(egui::Shape::mesh(mesh));
            }
            drew = true;
            ctx.request_repaint();
        }
    }
    drew
}

/// The layers of a transition at progress `p`. A reversed transition (going back, #1531) runs
/// from its end to its start, so the slide being left plays the part of the new slide and the
/// slide coming back the part of the old one.
pub(super) fn transition_layers(kind: &str, option: &str, reverse: bool, p: f64, aspect: f64) -> Vec<Layer> {
    if !reverse {
        return deckcraft_anim::transition_frame(kind, option, p, aspect);
    }
    let mut layers = deckcraft_anim::transition_frame(kind, option, 1.0 - p, aspect);
    for l in &mut layers {
        l.source = swap_old_new(l.source);
    }
    layers
}

fn swap_old_new(s: Source) -> Source {
    match s {
        Source::Old => Source::New,
        Source::New => Source::Old,
        Source::OldBack => Source::NewBack,
        Source::NewBack => Source::OldBack,
        Source::OldContent => Source::NewContent,
        Source::NewContent => Source::OldContent,
        Source::Black | Source::White => s,
    }
}

fn draw_videos(app: &mut SlideApp, show: &mut Show, f: &Fr, sl: &Sl, painter: &egui::Painter, tex: &Option<TextureHandle>) -> (Vec<ShapeId>, bool) {
    let Fr { doc, full, srect, .. } = *f;
    if let Some(tex) = &tex {
        painter.image(tex.id(), srect, show.zoom_uv(), Color32::WHITE);
    }
    // Playing video: the current frame in its box, or full screen.
    let (sw, sh) = (doc.slide_size.width as f32, doc.slide_size.height as f32);
    let uv = show.zoom_uv();
    let mut framed: Vec<ShapeId> = vec![];
    let mut full_screen = false;
    for (id, x, clip) in &sl.media {
        if !clip.video || sl.hidden.contains(id) {
            continue;
        }
        let r = if clip.full_screen && app.media.is_playing(*id) {
            full_screen = true;
            full
        } else {
            slide_box(srect, uv, (sw, sh), (x.x as f32, x.y as f32, x.w as f32, x.h as f32))
        };
        if crate::media::paint_frame(painter, &app.media, *id, r, clip.crop) {
            framed.push(*id);
        }
    }
    (framed, full_screen)
}

fn draw_overlay(show: &mut Show, f: &Fr, sl: &Sl, painter: &egui::Painter, framed: &[ShapeId], full_screen: bool) {
    let Fr { ctx, doc, srect, .. } = *f;
    let Sl { idx, step, animating, size, .. } = *sl;
    let uv = show.zoom_uv();
    // Shapes stacked above a playing video show over it, as in PowerPoint (#1005); a video
    // playing full screen covers the whole slide.
    let skip = if full_screen { vec![] } else { below_playing_video(doc, idx, framed) };
    if skip.is_empty() {
        show.overlay = None;
    } else {
        let fresh = !animating && show.overlay.as_ref().is_some_and(|(k, s, _)| *k == sl.key && *s == skip);
        if !fresh {
            let tl = show.timeline(doc).clone();
            let ci = render_overlay(doc, idx, tl, step, sl.t, size, sl.hidden.clone(), &skip, &sl.times, render_threads(), &sl.plays, &sl.stamps);
            let handle = match show.overlay.take() {
                Some((_, _, mut h)) => {
                    crate::textures::replace(ctx, &mut h, ci);
                    h
                }
                None => crate::textures::upload(ctx, "show-overlay", ci),
            };
            show.overlay = Some((sl.key.clone(), skip, handle));
        }
        if let Some((_, _, h)) = &show.overlay {
            painter.image(h.id(), srect, uv, Color32::WHITE);
        }
    }
}

fn draw_media_controls(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, f: &Fr, sl: &Sl, painter: &egui::Painter) {
    let Fr { ctx, doc, doc_uid, now, srect, .. } = *f;
    let sw = doc.slide_size.width as f32;
    // Play/pause on the animated GIF under the pointer, and the audio/video bar.
    // Slide Show ▸ Show Media Controls hides both (the click still sl.plays a clip).
    // Not while zoomed: the controls sit where the whole slide would be.
    if doc.show.show_media_controls && !show.zoom_arm && show.zoom.is_none() {
        let k = srect.width() / sw.max(1.0);
        if let Some(p) = ctx.input(|i| i.pointer.hover_pos()).filter(|_| !show.pen && !show.laser && show.pointer_awake(now)) {
            for g in &sl.gifs {
                let r = on_screen(srect, k, &g.rect);
                if r.contains(p) {
                    let b = crate::media::gif_button_rect(r);
                    crate::media::paint_gif_button(painter, b, g.paused, b.contains(p));
                }
            }
        }
        if let Some((id, clip, bar)) = media_bar_target(ctx, doc, show, srect).filter(|_| show.pointer_awake(now)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            let action = {
                let status = app.media.status(id);
                crate::media::control_bar(ui, bar, status.as_ref(), &clip)
            };
            let pos = app.media.status(id).map(|s| s.position).unwrap_or(0.0);
            match action {
                Some(crate::media::BarAction::Toggle) => app.media.toggle(doc_uid, doc, id, &clip, crate::media::Owner::Show),
                Some(crate::media::BarAction::Seek(t)) => app.media.seek(doc_uid, doc, id, &clip, t, crate::media::Owner::Show),
                Some(crate::media::BarAction::Nudge(dt)) => app.media.seek(doc_uid, doc, id, &clip, (pos + dt).max(0.0), crate::media::Owner::Show),
                None => {}
            }
        }
    }
}

fn draw_slide(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, f: &Fr, painter: &egui::Painter) {
    let Fr { ctx, full, srect, .. } = *f;
    let ppp = ctx.pixels_per_point();
    // A huge screen or DPI mustn't ask for a picture the GPU can't hold: render at most its limit
    // (drawn stretched to the screen).
    let size = crate::textures::fit_size(
        ((srect.width() * ppp).round().clamp(1.0, u32::MAX as f32) as u32, (srect.height() * ppp).round().clamp(1.0, u32::MAX as f32) as u32),
        crate::textures::max_side(ctx),
    );
    if show.ended {
        painter.text(
            pos2(full.center().x, full.min.y + 40.0),
            Align2::CENTER_CENTER,
            "End of slide show, click to exit.",
            theme::font(18.0),
            Color32::from_gray(200),
        );
    } else {
        let sl = begin_slide(app, show, f, size);
        let tex = frame_texture(show, f, &sl);
        prefetch_next(app, show, f, &sl);
        if !draw_transition(show, f, &sl, painter, &tex) {
            show.trans = None;
            let (framed, full_screen) = draw_videos(app, show, f, &sl, painter, &tex);
            draw_overlay(show, f, &sl, painter, &framed, full_screen);
            draw_media_controls(app, ui, show, f, &sl, painter);
        }
        if sl.animating {
            ctx.request_repaint();
        }
    }
}

fn draw_pen_and_hints(ui: &mut Ui, show: &mut Show, f: &Fr, painter: &egui::Painter, pointing: bool) {
    let Fr { ctx, doc, now, full, srect, .. } = *f;
    if let Some(c) = show.blank {
        painter.rect_filled(full, CornerRadius::ZERO, c);
    }
    if !show.goto.is_empty() {
        let label = format!("Go to slide {}", show.goto);
        let w = (28.0 + label.len() as f32 * 10.0).clamp(160.0, full.width() - 32.0);
        let r = Rect::from_min_size(pos2(full.min.x + 16.0, full.max.y - 96.0), vec2(w, 36.0));
        painter.rect_filled(r, CornerRadius::same(6), Color32::from_black_alpha(190));
        painter.text(r.center(), Align2::CENTER_CENTER, label, theme::font(18.0), Color32::WHITE);
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    // Pen.
    let resp = ui.interact(full, ui.scope_id().with("show_pen"), if show.pen { Sense::drag() } else { Sense::hover() });
    if show.pen {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Pen"));
    }
    if show.pen {
        if resp.drag_started() {
            show.strokes.push(vec![]);
        }
        let uv = show.zoom_uv();
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
            && let Some((nx, ny)) = norm_on_slide(srect, uv, p)
            && let Some(s) = show.strokes.last_mut()
        {
            s.push(pos2(nx, ny));
        }
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if show.laser {
        ctx.set_cursor_icon(egui::CursorIcon::None);
    } else if show.zoom_arm || show.grid {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if show.hides_idle_cursor(now) {
        // Idle first: a still pointer hides also over a clickable shape, such as a playing clip.
        ctx.set_cursor_icon(egui::CursorIcon::None);
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    } else if pointing {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    let pen_col = theme::to_color32(doc.show.pen_color);
    let uv = show.zoom_uv();
    for s in &show.strokes {
        let pts: Vec<Pos2> = s.iter().map(|q| slide_to_screen(srect, uv, q.x, q.y)).collect();
        painter.add(egui::Shape::line(pts, Stroke::new(3.0, pen_col)));
    }
    if show.laser
        && !show.ended
        && let Some(p) = ctx.input(|i| i.pointer.hover_pos())
    {
        let c = theme::to_color32(doc.show.laser_color);
        painter.circle_filled(p, 16.0, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 70));
        painter.circle_filled(p, 5.5, c);
    }
    if show.zoom_arm && !show.grid {
        painter.text(
            pos2(full.center().x, full.min.y + 36.0),
            Align2::CENTER_CENTER,
            "Click the slide to zoom in. Esc cancels.",
            theme::font(16.0),
            Color32::WHITE,
        );
    }
}

fn draw_bars(ui: &mut Ui, show: &mut Show, f: &Fr, painter: &egui::Painter, out: &mut Out) {
    let Fr { ctx, doc, now, full, .. } = *f;
    // Reading view bar / on-screen controls.
    if show.reading {
        let bar = Rect::from_min_max(pos2(full.min.x, full.max.y - 34.0), full.max);
        painter.rect_filled(bar, CornerRadius::ZERO, Color32::from_gray(32));
        painter.text(
            pos2(bar.min.x + 14.0, bar.center().y),
            Align2::LEFT_CENTER,
            format!("Slide {} of {}", show.state.slide + 1, doc.slides.len()),
            theme::font(12.0),
            Color32::from_gray(200),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(pos2(bar.max.x - 260.0, bar.min.y), bar.max))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        if child.button("Close").clicked() {
            out.keep = false;
        }
        if child.button("▶").clicked() {
            let a = show.state.next(doc);
            if !show.apply(a, doc, now) {
                out.keep = false;
            }
        }
        if child.button("◀").clicked() {
            let a = show.state.prev(doc);
            show.apply(a, doc, now);
        }
    } else if !show.grid && (show.pointer_awake(now) || show.zoom_arm) {
        let bar = tool_bar_rect(full);
        painter.rect_filled(bar, CornerRadius::same(17), Color32::from_black_alpha(140));
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(10.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let b = |ui: &mut Ui, s: &str| ui.add(egui::Button::new(egui::RichText::new(s).color(Color32::WHITE).size(15.0)).frame(false));
        if b(&mut child, "◀").clicked() {
            let a = show.state.prev(doc);
            show.apply(a, doc, now);
        }
        if b(&mut child, "▶").clicked() {
            let a = show.state.next(doc);
            if !show.apply(a, doc, now) {
                out.keep = false;
            }
        }
        if b(&mut child, if show.pen { "✏ on" } else { "✏" }).clicked() {
            show.set_pen(!show.pen);
        }
        if b(&mut child, if show.laser { "◉ on" } else { "◉" }).clicked() {
            show.set_laser(!show.laser);
        }
        if b(&mut child, "Black").clicked() {
            toggle_blank(show, Color32::BLACK);
        }
        if b(&mut child, "White").clicked() {
            toggle_blank(show, Color32::WHITE);
        }
        if b(&mut child, "All").clicked() {
            show.grid = !show.grid;
        }
        if b(&mut child, show.zoom_label()).clicked() {
            show.zoom_key();
        }
        if b(&mut child, "End").clicked() {
            out.keep = false;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    }
}

fn draw_extras(show: &mut Show, f: &Fr, painter: &egui::Painter, out: &mut Out) {
    let Fr { ctx, doc, now, full, .. } = *f;
    if show.grid && !show.ended {
        paint_grid(painter, ctx, show, doc, full);
    }
    if show.rehearse {
        let t = now - show.slide_start;
        let total = now - show.show_start;
        let r = Rect::from_min_size(pos2(full.min.x + 12.0, full.min.y + 12.0), vec2(220.0, 30.0));
        painter.rect_filled(r, CornerRadius::same(6), Color32::from_black_alpha(160));
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            format!("Slide {:02}:{:04.1}   Total {:02}:{:02}", (t / 60.0) as u32, t % 60.0, (total / 60.0) as u32, (total % 60.0) as u32),
            theme::font(13.0),
            Color32::WHITE,
        );
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    // Presenter view in a second window.
    if out.keep && show.presenter && !show.reading && !show.remote_opened {
        presenter_window(ctx, show, doc, now, &mut out.keep);
    }
}

fn finish(app: &mut SlideApp, mut show: Show, f: &Fr, keep: bool) {
    let Fr { ctx, now, .. } = *f;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    if keep {
        app.show = Some(show);
    } else {
        if let Some(host) = app.services.presenter.as_mut() {
            host.close();
        }
        app.media.stop_owned(crate::media::Owner::Show);
        if show.rehearse {
            show.timings.push((show.state.slide, now - show.slide_start));
            for (i, secs) in show.timings.clone() {
                let _ = app.run("transition.timing", json!({"index": i, "after": (secs * 1000.0).round() as u64}));
            }
            app.set_status("Slide timings recorded.");
        }
        let last = show.state.slide;
        let _ = app.run("slide.go", json!({"index": last}));
    }
}
