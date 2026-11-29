//! The slide picture and editor controls share one canvas view and one input owner.

use craft::behavior::canvas::zoom;
use craft::behavior::kurbo::{Rect as DocRect, Size};
use craft::behavior::{Proposal, ZoomScheme};
use craft::ui::canvas::{
    Canvas, CanvasScrollbars, NavigationOptions, PageBorder, PageFrame, Pasteboard, ScrollBounds, ShownBars, ToolHost, ViewTarget, WheelScheme,
    canvas_space, tool_pass,
};
use craft::ui::contract::{Bind, Props, Show, ShowContainer, response_of};
use craft::ui::display::{Shade, Text};
use craft::ui::runtime::env::{Env, Word};
use craft::ui::style::TypeRole;
use deckcraft_engine::Target;
use egui::{Rect, Ui};

use crate::SlideApp;

pub(crate) mod context_menu;
pub(crate) mod guides;
pub(crate) mod handles;
mod media;
pub(crate) mod picture;
pub(crate) mod previews;
mod rulers;
pub(crate) mod text_host;
pub(crate) mod tool;

pub(crate) use rulers::doc_unit;

fn navigation() -> NavigationOptions {
    let mut navigation = NavigationOptions::default();
    navigation.wheel = WheelScheme::Document;
    navigation.pinch_zooms = true;
    navigation.overscroll = false;
    navigation.trackpad_rotate = false;
    navigation
}

<<<<<<< HEAD
/// Shows the slide picture, its controls and the engine's canvas tool in paint order.
pub(crate) fn show(app: &mut SlideApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else { return };
    let page = deckcraft_engine::page_size(st);
    let size = Size::new(page.width, page.height);
    let document = DocRect::from_origin_size((0.0, 0.0), size);
    let empty = st.selection.target == Target::Slides && st.doc.slides.is_empty();
    let room = ui.available_rect_before_wrap();
    // Pictures and controls must stay inside the editor's room beside the notes and side panes.
    ui.set_clip_rect(ui.clip_rect().intersect(room));
    let env = Env::of(ui);
    let scheme = env.get::<ZoomScheme>();
=======
impl Xf {
    pub fn to_screen(&self, p: Point) -> Pos2 {
        pos2(self.origin.x + p.x as f32 * self.scale, self.origin.y + p.y as f32 * self.scale)
    }
    pub fn to_slide(&self, p: Pos2) -> Point {
        Point::new(((p.x - self.origin.x) / self.scale) as f64, ((p.y - self.origin.y) / self.scale) as f64)
    }
}

fn mods(ui: &Ui) -> Mods {
    ui.input(|i| Mods { shift: i.modifiers.shift, alt: i.modifiers.alt, cmd: i.modifiers.command || i.modifiers.ctrl })
}

/// The slide's rect on screen for the current zoom.
pub fn layout(app: &SlideApp, avail: Rect) -> (Rect, f32) {
    let Some(d) = app.session.active() else { return (avail, 1.0) };
    let page = deckcraft_engine::page_size(d);
    // Loaded sizes are repaired; a zero or non-finite side would still make the fit infinite.
    let side = |v: f64| if v.is_finite() { (v as f32).max(1.0) } else { 1.0 };
    let (sw, sh) = (side(page.width), side(page.height));
    let margin = 28.0;
    let fit = ((avail.width() - margin * 2.0) / sw).min((avail.height() - margin * 2.0) / sh).max(0.05);
    // A zoom from outside the editor's own controls (settings, the control protocol) is kept in range.
    let scale = app.ui.zoom.filter(|z| z.is_finite() && *z > 0.0).map_or(fit, |z| z.clamp(*crate::ZOOM_RANGE.start(), *crate::ZOOM_RANGE.end()));
    let size = vec2(sw * scale, sh * scale);
    let mut r = Rect::from_center_size(avail.center(), size);
    if size.x > avail.width() {
        r = Rect::from_min_size(pos2(avail.min.x + margin, r.min.y), size);
    }
    if size.y > avail.height() {
        r = Rect::from_min_size(pos2(r.min.x, avail.min.y + margin), size);
    }
    (r, scale)
}

/// The mouse wheel or a trackpad flick turns slides when the canvas has nothing to scroll.
fn wheel_navigation(app: &mut SlideApp, ui: &mut Ui, carry_id: egui::Id, doc_uid: u64) {
    if app.anim_preview_active() || app.session.tool.marquee.is_some() || app.session.tool.dragging() {
        return;
    }
    let (_, mut carry): (u64, f32) = ui.data_mut(|d| d.get_temp(carry_id).unwrap_or_default());
    let wheel_step = app.session.active().and_then(|d| {
        let current = d.selection.slide;
        ui.input(|i| wheel_slide_target(&i.events, current, d.doc.slides.len(), &mut carry)).map(|target| (current, target))
    });
    ui.data_mut(|d| d.insert_temp(carry_id, (doc_uid, carry)));
    if let Some((current, index)) = wheel_step {
        if index != current {
            let _ = app.run("slide.go", json!({"index": index}));
        }
    } else if let Some(next) = page_flick(ui.input(|i| trackpad_scroll(&i.events))) {
        // Point-based trackpad gestures keep their cooldown. Raw input avoids reading
        // the smoothed tail of a discrete mouse notch as another page turn.
        let gate = ui.scope_id().with("wheel_gate");
        let last: f64 = ui.data_mut(|d| d.get_temp(gate).unwrap_or(f64::NEG_INFINITY));
        let now = ui.input(|i| i.time);
        if now - last > 0.35 {
            ui.data_mut(|d| d.insert_temp(gate, now));
            let _ = app.run(if next { "slide.next" } else { "slide.previous" }, json!({}));
        }
    }
}

fn empty_deck_prompt(app: &mut SlideApp, ui: &mut Ui, avail: Rect, t: &Tokens) {
    ui.advance_cursor_after_rect(avail);
    let resp = app.document_widget(ui, avail, Sense::click());
    ui.painter().text(avail.center(), Align2::CENTER_CENTER, "Click to add first slide", theme::font(22.0), t.text_dim);
    // Enter on the focused document is the session's New Slide, not a click of the prompt.
    if resp.clicked_by(egui::PointerButton::Primary) || ui.input(|i| i.has_accesskit_action_request(resp.id, egui::accesskit::Action::Click)) {
        let _ = app.run("slide.new", json!({"layout": "title"}));
    }
}

fn reset_wheel_carry(ui: &Ui, carry_id: egui::Id, doc_uid: u64) {
    ui.data_mut(|d| {
        if d.get_temp::<(u64, f32)>(carry_id).is_none_or(|(uid, _)| uid != doc_uid) {
            d.insert_temp(carry_id, (doc_uid, 0.0_f32));
        }
    });
}

/// The scroll offset that keeps the slide point under `pointer` (or the canvas middle) fixed
/// when the scale changed since the last frame.
fn anchored_offset(last: Option<(Rect, f32)>, content_rect: Rect, scale: f32, pointer: Option<Pos2>, avail: Rect) -> Option<egui::Vec2> {
    let (last_rect, last_scale) = last?;
    if (scale - last_scale).abs() <= 1e-6 {
        return None;
    }
    let anchor = pointer.unwrap_or(avail.center());
    let at = (anchor - last_rect.min) / last_scale;
    Some(content_rect.min + at * scale - anchor)
}

fn slide_gifs(app: &mut SlideApp, now: f64) -> Vec<crate::media::Gif> {
    match app.session.active() {
        Some(d) if d.selection.target == Target::Slides => app.media.gifs(d.uid, &d.doc, d.selection.slide, now, &app.session.gif_paused),
        _ => vec![],
    }
}

/// Paint the editing canvas, including rulers, selection handles, overlays, and current
/// zoom/scroll state.
pub fn show(app: &mut SlideApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let avail = ui.available_rect_before_wrap();
    app.canvas_rect = Some(avail);
    // The notes pane and the panes beside the canvas are editor chrome over it: nothing the
    // canvas paints or hit-tests (the media bar hangs 6 pt below its clip, handles stick out of a
    // shape, scroll bars) may reach into them. The parent's clip still covers the whole central
    // area, so clip this `Ui` to the rect the canvas was given (#1922).
    ui.set_clip_rect(avail.intersect(ui.clip_rect()));
    let Some(st) = app.session.active() else { return };
    // The leftover fraction of a wheel line belongs to one presentation. Drop it whenever another
    // one is drawn here, hovered or not, so switching away and back starts from zero.
    let carry_id = ui.scope_id().with("wheel_carry");
    let doc_uid = st.uid;
    reset_wheel_carry(ui, carry_id, doc_uid);
    if st.doc.slides.is_empty() && st.selection.target == Target::Slides {
        empty_deck_prompt(app, ui, avail, &t);
        return;
    }
    // Scroll when zoomed beyond the window.
    let scroll_id = ui.scope_id().with("canvas_scroll");
    let last_id = scroll_id.with("last");
    let mut offset: egui::Vec2 = ui.data_mut(|d| d.get_temp(scroll_id).unwrap_or_default());
    let last: Option<(Rect, f32)> = ui.data_mut(|d| d.get_temp(last_id));
    ui.advance_cursor_after_rect(avail);
    let resp = app.document_widget(ui, avail, Sense::click_and_drag());
    let (wheel, zoom_delta, hover) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
    let zooming = resp.hovered() && (zoom_delta - 1.0).abs() > 1e-3;
    if zooming {
        let cur = app.ui.zoom.unwrap_or_else(|| layout(app, avail).1);
        app.ui.zoom = Some((cur * zoom_delta).clamp(0.1, 4.0));
    }
    let (content_rect, scale) = layout(app, avail);
    // A new zoom keeps the slide point under the pointer (wheel, pinch) or under the middle of the
    // canvas (Zoom In/Out, the slider) where it was, instead of growing from the corner (#106).
    if let Some(o) = anchored_offset(last, content_rect, scale, zooming.then_some(hover).flatten(), avail) {
        offset = o;
    }
    let overflow = vec2((content_rect.width() + 56.0 - avail.width()).max(0.0), (content_rect.height() + 56.0 - avail.height()).max(0.0));
    // Scroll bars on the axes that overflow (#1157). They sit over the canvas edge and take their
    // presses before the slide does; the rulers keep their strips.
    let inset = if app.ui.ruler { 16.0 } else { 0.0 };
    let mut on_bar = false;
    let mut bar_active = [false; 2];
    for axis in 0..2 {
        let Some((track, thumb, travel)) = scroll_bar(avail, inset, overflow, offset, axis) else { continue };
        let bar_id = scroll_id.with(("bar", axis));
        let bar = ui.interact(track, bar_id, Sense::click_and_drag());
        on_bar |= bar.hovered();
        bar_active[axis] = bar.hovered() || bar.dragged();
        // Where the button went down and the offset then: egui calls a press a click until it
        // moves 6 pt, so the release point can't tell the thumb from the track, and drag_delta
        // misses those first points.
        let grab_id = bar_id.with("grab");
        if bar.is_pointer_button_down_on()
            && let Some(origin) = ui.input(|i| i.pointer.primary_pressed().then(|| i.pointer.press_origin()).flatten())
        {
            ui.data_mut(|d| d.insert_temp(grab_id, (origin, offset[axis])));
        }
        let grab: Option<(Pos2, f32)> = ui.data_mut(|d| d.get_temp(grab_id));
        if let Some((origin, start)) = grab {
            if bar.dragged_by(egui::PointerButton::Primary)
                && travel > 0.0
                && let Some(p) = bar.interact_pointer_pos()
            {
                if last.is_some_and(|(_, s)| (scale - s).abs() > 1e-6) {
                    // A zoom during the drag moved the slide about its anchor: carry on from there.
                    ui.data_mut(|d| d.insert_temp(grab_id, (p, offset[axis])));
                } else {
                    offset[axis] = start + (p[axis] - origin[axis]) * overflow[axis] / travel;
                }
            } else if bar.clicked() && !thumb.contains(origin) {
                // A click on the track beside the thumb moves one window's length toward it.
                let page = avail.size()[axis] * 0.9;
                offset[axis] += if origin[axis] < thumb.min[axis] { -page } else { page };
            }
            if bar.drag_stopped() || bar.clicked() {
                ui.data_mut(|d| d.remove_temp::<(Pos2, f32)>(grab_id));
            }
        }
    }
    if (resp.hovered() || on_bar) && !zooming {
        if overflow != egui::Vec2::ZERO {
            offset -= wheel;
        } else {
            wheel_navigation(app, ui, carry_id, doc_uid);
        }
    }
    offset.x = offset.x.clamp(0.0, overflow.x);
    offset.y = offset.y.clamp(0.0, overflow.y);
    // On the physical pixel grid, so the slide texture is one texel per device pixel (#184). The
    // zoom anchor keeps the unsnapped rect, so snapping never accumulates into drift.
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    let ppp = ui.ctx().pixels_per_point();
    let mut view = app.canvas_view;
    let mut jumped = false;
    if let Some(zoom) = app.ui.zoom {
        let device = f64::from(zoom) * scheme.hundred;
        if (zoom::device(&view, ppp) / scheme.hundred) as f32 != zoom {
            view = zoom::with_device(&view, device, size, ppp, &scheme);
            jumped = true;
        }
    } else {
        // Fit to Window: a view without a rect opens fitted on this pass's rect before the pass's input, so a pinch or
        // wheel zoom made at the fit still applies (a queued Fit on Screen would run after it and undo it).
        view.rect = Rect::NOTHING;
    }
    let strips = (app.ui.ruler && !app.anim_preview_active()).then(|| rulers::rulers(app)).flatten();
    let canvas_id = ui.scope_id().with("slide_canvas");
    let strips_clip = ui.clip_rect().intersect(room);
    let mut canvas = Canvas::new(Word::plain("Slide canvas"))
        .id(canvas_id)
        .document(ViewTarget::new(size).fit_ceiling(scheme.max_device()).scroll(ScrollBounds::FitMargin))
        .view(Bind::given(view))
        .navigation(navigation())
        .keys_to_body(true)
        .with_rulers(strips)
        .rulers(rulers::ruler_text(app.session.prefs.units), rulers::ruler_text(app.session.prefs.units));
    if jumped {
        canvas = canvas.jumped();
    }
    let mut body_view = None;
    let shown = canvas.show_at(ui, room, |ui, body| {
        let Some(space) = canvas_space(&body.env) else { return };
        let mut ask = None;
        let mut view = space.target();
        let pages = if empty { Vec::new() } else { vec![PageFrame::new(document)] };
        Pasteboard::new(Word::plain("Slide pasteboard"), &pages).border(PageBorder::DropShadow).show_at(ui, body.rect);
        if empty {
            let mut prompt = Text::new(Word::plain("Click to add first slide")).role(TypeRole::Heading).shade(Shade::Muted);
            let extent = prompt.measure_in(ui, Proposal::Width(body.rect.width()));
            prompt.show_at(ui, Rect::from_center_size(body.rect.center(), extent));
        }
        picture::show(app, ui, &space);
        app.perf.render_ms = app.picture.last_render_ms;
        media::show_frames(app, ui, &space);
        if !app.anim_preview_active() {
            guides::show_grid(app, ui, &space);
            app.session.tool.guides_visible = app.ui.guides;
            guides::show_guides(app, ui, &space, canvas_id);
            handles::show(app, ui, &space);
            ask = text_host::show_editor(app, ui, &space).and_then(|output| output.context);
            text_host::show_selection_ime(app, ui, &space);
            rulers::show_text_ruler(app, ui, &space, room, strips_clip);
            squiggles::show_marks(app, ui, &space);
            media::show_controls(app, ui, &space);
            // PLAN: assumed pub(super) fn slide_gifs(app: &mut SlideApp, now: f64) -> Vec<crate::media::Gif> (canvas-w7)
            let gifs = picture::slide_gifs(app, ui.input(|input| input.time));
            media::gif_buttons(app, ui, &space, &gifs);
        }
        if let Some(pass) = tool_pass(&body.env) {
            let result = if !app.anim_preview_active()
                && let Some(mut dropper) = crate::eyedropper::tool(app)
            {
                let result = ToolHost::new().run(ui, &pass, &mut dropper);
                crate::eyedropper::after_pass(app, ui.ctx(), dropper, space.view.rect);
                result
            } else {
                let env = Env::of(ui);
                let mut engine = tool::EngineTool::new(app, ui.ctx(), &env);
                ToolHost::new().run(ui, &pass, &mut engine)
            };
            ask = result.context.map(|request| request.at).or(ask);
            if let Some(next) = result.view {
                view = next;
            }
        }
        app.canvas_view = view;
        if let Some(response) = response_of(ui, body.resolved.id) {
            context_menu::show(app, ui, &response, ask);
        }
        let bars = CanvasScrollbars::new(Word::plain("Canvas scroll bars"), Bind::given(view), document)
            .bars(ShownBars::Overflowing)
            .show_at(ui, space.view.rect);
        if let Some(next) = bars.view.value() {
            view = *next;
        }
        body_view = Some(view);
    });
    if let Some(view) = body_view.or(shown.output.view) {
        app.canvas_view = view;
    }
    if shown.output.zoomed {
        app.ui.zoom = Some((zoom::device(&app.canvas_view, ppp) / scheme.hundred) as f32);
    }
}

pub(super) mod preview;
pub mod squiggles;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod ruler_tests;

#[cfg(test)]
mod guides_tests;

#[cfg(test)]
#[path = "media_bar_tests.rs"]
mod media_bar_tests;
