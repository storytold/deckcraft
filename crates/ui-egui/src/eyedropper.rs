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
    /// The presentation the snapshot shows: the pick applies to the active presentation, so a switch ends it.
    doc: u64,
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
    let (doc, slide) = (d.uid, d.selection.slide);
    let image = Arc::new(deckcraft_render::render_slide(&d.doc, slide, &deckcraft_render::RenderOpts { scale: SCALE, ..Default::default() }));
    let tool = DropperTool::new(move |[x, y]| {
        let (x, y) = (x * SCALE, y * SCALE);
        if !(0.0..f64::from(image.width)).contains(&x) || !(0.0..f64::from(image.height)).contains(&y) {
            return None;
        }
        let [r, g, b, a] = image.straight_at(x as u32, y as u32)?.map(|channel| f32::from(channel) / 255.0);
        Some(Srgba::new(r, g, b, a))
    })
    .mode(DropperMode::Pick);
    let status = match &target {
        Target::Menu(_) => "Eyedropper: click the slide (Esc cancels)",
        Target::TransparentColor => "Set Transparent Color: click the colour in the picture (Esc cancels)",
    };
    app.eyedropper = Some(Armed { target, doc, tool: Some(tool), fresh: true });
    app.set_status(status);
}

/// Takes the arming's tool for the canvas pass without rebuilding its sampler or gesture state.
/// An arming from a presentation that is no longer active ends here.
pub fn tool(app: &mut SlideApp) -> Option<DropperTool<'static>> {
    let active = app.session.active().map(|d| d.uid);
    if app.eyedropper.as_ref().is_some_and(|armed| Some(armed.doc) != active) {
        app.eyedropper = None;
        return None;
    }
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
    if let Some(([x, y], color)) = tool.take_at() {
        match armed.target {
            Target::Menu(key) => {
                // The answer belongs to the presentation the pick was made in: a later view of
                // another deck must not consume it, so a different owner starts a fresh queue.
                if app.host_answers_doc != Some(armed.doc) {
                    app.host_answers.clear();
                }
                app.host_answers_doc = Some(armed.doc);
                app.host_answers.push(HostAnswer::Eyedropper { key, color: color.with_alpha(1.0) });
            }
            Target::TransparentColor => {
                if let Err(error) = app.session.execute("picture.transparentColor", &serde_json::json!({"at": [x, y]})) {
                    app.set_status(error.to_string());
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
