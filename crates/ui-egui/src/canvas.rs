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
#[cfg(not(target_arch = "wasm32"))]
mod minimap;
pub(crate) mod picture;
pub(crate) mod previews;
mod rulers;
pub(crate) mod text_host;
#[cfg(not(target_arch = "wasm32"))]
mod tiles;
pub(crate) mod tool;

pub(crate) use rulers::doc_unit;

pub(crate) fn navigation() -> NavigationOptions {
    let mut navigation = NavigationOptions::default();
    // Two-finger touchpad swipe pans in all directions (up/down/left/right); two-finger pinch
    // zooms smoothly around the cursor without holding Ctrl (Ctrl+wheel also zooms for mice).
    navigation.wheel = WheelScheme::Document;
    navigation.pinch_zooms = true;
    navigation.touch_gestures = true;
    navigation.overscroll = false;
    navigation.trackpad_rotate = false;
    navigation.flick_panning = true;
    // Smooth eased wheel panning/zooming and inertial trackpad glide powered by the async tiled canvas.
    if !cfg!(test) {
        navigation.eased_wheel = true;
        navigation.eased_wheel_zoom = true;
        navigation.touchpad_glide = true;
    }
    navigation
}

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
    let mut fit_requested = false;
    let shown = canvas.show_at(ui, room, |ui, body| {
        let Some(space) = canvas_space(&body.env) else { return };
        let mut ask = None;
        let mut view = space.target();
        let pages = if empty { Vec::new() } else { vec![PageFrame::new(document)] };
        Pasteboard::new(Word::plain("Slide pasteboard"), &pages).border(PageBorder::Line).show_at(ui, body.rect);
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
                let editing_text = app.session.active().is_some_and(|st| st.selection.text.is_some());
                if !editing_text && let Some(mut momentary) = app.momentary.take() {
                    let mut engine = tool::EngineTool::new(app, ui.ctx(), &env);
                    let result = ToolHost::new().momentary(&mut momentary).run(ui, &pass, &mut engine);
                    app.momentary = Some(momentary);
                    result
                } else {
                    let mut engine = tool::EngineTool::new(app, ui.ctx(), &env);
                    ToolHost::new().run(ui, &pass, &mut engine)
                }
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
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test)
            && !empty
            && !app.anim_preview_active()
            && let Some(overview) = app.picture.overview_view()
        {
            let zoom_pct = ((zoom::device(&view, ppp) / scheme.hundred) * 100.0).round().clamp(1.0, 9999.0) as u32;
            let (next_view, fit) = minimap::show(ui, space.view.rect, view, document, &overview, zoom_pct, crate::i18n::current());
            if let Some(next) = next_view {
                view = next;
            }
            if fit {
                fit_requested = true;
            }
        }
        body_view = Some(view);
    });
    if let Some(view) = body_view.or(shown.output.view) {
        app.canvas_view = view;
    }
    if shown.output.zoomed {
        app.ui.zoom = Some((zoom::device(&app.canvas_view, ppp) / scheme.hundred) as f32);
    }
    if fit_requested {
        app.ui.zoom = None;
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
