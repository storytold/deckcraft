//! The canvas Eyedropper samples the rendered slide with the framework's pick-mode dropper.
//! Colour menus receive a keyed host answer through `ThemeColorMenu::take_answer`; picture
//! transparency uses the picked document point with the engine's selected-picture command.

use std::sync::Arc;

use craft::color_ui::ui::{DropperMode, DropperTool};
use craft::theme::Srgba;
use craft::ui::runtime::requests::HostAnswer;
use egui::{Context, Rect};

use crate::SlideApp;

/// Pixels per slide unit of the picture the Eyedropper looks at.
const SCALE: f64 = 2.0;

/// The target and the single dropper tool retained until picking or cancellation ends the arming.
pub struct Armed {
    target: Target,
    // PLAN: plan error: Armed.slide is unused; the sample carries its point and the engine uses current targets.
    tool: Option<DropperTool<'static>>,
    /// No canvas pass has settled since arming: the press in that pass is the one that armed it.
    fresh: bool,
}

/// The recipient of a picked colour.
pub enum Target {
    /// The colour menu identified by its eyedropper request key.
    Menu(String),
    /// The selected picture under the picked document point.
    TransparentColor,
}

/// Arms one pick-mode tool over a snapshot of the active slide.
pub fn arm(app: &mut SlideApp, target: Target) {
    let Some(d) = app.session.active() else { return };
    if d.selection.target != deckcraft_engine::Target::Slides {
        app.set_status("The Eyedropper takes colours from a slide");
        return;
    }
    let slide = d.selection.slide;
<<<<<<< HEAD
    let image = Arc::new(deckcraft_render::render_slide(&d.doc, slide, &deckcraft_render::RenderOpts { scale: SCALE, ..Default::default() }));
    let tool = DropperTool::new(move |[x, y]| {
        let (x, y) = (x * SCALE, y * SCALE);
        if !(0.0..f64::from(image.width)).contains(&x) || !(0.0..f64::from(image.height)).contains(&y) {
            return None;
=======
    let image = deckcraft_render::render_slide(&d.doc, slide, &deckcraft_render::RenderOpts { scale: SCALE, ..Default::default() });
    app.eyedropper = Some(State { pick, slide, image });
    app.set_status(match pick {
        Pick::Menu(_) => "Eyedropper: click the slide (Esc cancels)",
        Pick::TransparentColor => "Set Transparent Color: click the colour in the picture (Esc cancels)",
    });
}

fn hex(c: [u8; 4]) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// The slide canvas while the Eyedropper waits: the pointer is a crosshair with the colour under it
/// beside it, a real click takes it (Enter and Space are egui's fake clicks of the focused canvas). Returns true when it
/// used the pointer (the tools get none).
pub fn canvas(app: &mut SlideApp, ui: &Ui, resp: &egui::Response, xf: Xf) -> bool {
    let Some(state) = app.eyedropper.as_ref() else { return false };
    let escape = crate::framework::escape_pressed(ui.ctx());
    if escape || resp.secondary_clicked() {
        app.eyedropper = None;
        return true;
    }
    let Some(pos) = resp.hover_pos() else { return true };
    let on_slide = app.slide_rect.is_some_and(|r| r.contains(pos));
    if !on_slide {
        ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
        if resp.clicked_by(egui::PointerButton::Primary) {
            app.eyedropper = None;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
        }
        let [r, g, b, a] = image.straight_at(x as u32, y as u32)?.map(|channel| f32::from(channel) / 255.0);
        Some(Srgba::new(r, g, b, a))
    })
    .mode(DropperMode::Pick);
    let status = match &target {
        Target::Menu(_) => "Eyedropper: click the slide (Esc cancels)",
        Target::TransparentColor => "Set Transparent Color: click the colour in the picture (Esc cancels)",
    };
    app.eyedropper = Some(Armed { target, tool: Some(tool), fresh: true });
    app.set_status(status);
}

/// Takes the arming's tool for the canvas pass without rebuilding its sampler or gesture state.
pub fn tool(app: &mut SlideApp) -> Option<DropperTool<'static>> {
    app.eyedropper.as_mut()?.tool.take()
}

/// Settles this pass's pick or cancellation and returns a continuing tool to its arming.
pub fn after_pass(app: &mut SlideApp, ctx: &Context, mut tool: DropperTool<'static>, canvas_rect: Rect) {
    let Some(mut armed) = app.eyedropper.take() else { return };
    // A press outside the canvas disarms, as production did.
    let outside = !armed.fresh && ctx.input(|i| i.pointer.primary_pressed() && i.pointer.hover_pos().is_some_and(|pos| !canvas_rect.contains(pos)));
    armed.fresh = false;
    if outside {
        ctx.request_repaint();
        return;
    }
<<<<<<< HEAD
    if let Some(([x, y], color)) = tool.take_at() {
        match armed.target {
            Target::Menu(key) => app.host_answers.push(HostAnswer::Eyedropper { key, color: color.with_alpha(1.0) }),
            Target::TransparentColor => {
                if let Err(error) = app.session.execute("picture.transparentColor", &serde_json::json!({"at": [x, y]})) {
                    app.set_status(error.to_string());
=======
    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    let p = xf.to_slide(pos);
    let under = state.image.straight_at((p.x * SCALE).max(0.0) as u32, (p.y * SCALE).max(0.0) as u32);
    if let Some(c) = under {
        loupe(ui, pos, c);
    }
    if resp.clicked_by(egui::PointerButton::Primary) {
        let (pick, slide) = (state.pick, state.slide);
        app.eyedropper = None;
        match pick {
            Pick::Menu(menu) => {
                match app.session.execute("slide.colorAt", &serde_json::json!({"slide": slide, "x": p.x, "y": p.y, "scale": SCALE})) {
                    Ok(v) => {
                        if let Some(color) = v["color"].as_str() {
                            store_result(ui.ctx(), menu, color);
                        }
                    }
                    Err(e) => app.set_status(e.to_string()),
                }
            }
            Pick::TransparentColor => {
                if let Err(e) = app.session.execute("picture.transparentColor", &serde_json::json!({"at": [p.x, p.y]})) {
                    app.set_status(e.to_string());
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                }
            }
        }
    } else if !tool.ended() {
        armed.tool = Some(tool);
        app.eyedropper = Some(armed);
        return;
    }
    ctx.request_repaint();
}
