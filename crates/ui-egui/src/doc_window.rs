//! View › New Window: one more window on the same presentation.
//!
//! The window shows that document live, on its own slide, and does not move the editor's
//! selection. It does not edit, and Arrange All is not here. Closing the window leaves the
//! presentation open.

use craft::theme::Variant;
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::Button;
use craft::ui::contract::{Pad, Props as _, SaveKey, Show as _, ShowContainer as _};
use craft::ui::display::{Picture, PictureSize, Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::list::ThumbAspect;
use craft::ui::primitives::Revision;
use craft::ui::shell::{ViewportWindow, ViewportWindowKind};
use craft::ui::style::{SurfaceKind, TypeRole};
use deckcraft_render::RenderOpts;
use serde_json::{Value, json};

use crate::SlideApp;

/// The extra window. `uid` is the presentation it was opened on.
pub struct DocWindow {
    /// The document this window follows.
    pub uid: u64,
    /// The slide shown independently of the editor's selection.
    pub slide: usize,
    /// The viewport recorded by the window's body, available after its first pass.
    pub viewport: Option<egui::ViewportId>,
}

/// `view.newWindow`. `{on: false}` closes it. `{slide}` or `{delta}` moves only this window.
pub fn command(app: &mut SlideApp, p: &Value) -> Result<Value, String> {
    if p.get("on").and_then(Value::as_bool) == Some(false) {
        app.doc_window = None;
        return Ok(json!({"open": false}));
    }
    let (uid, n, title, editor_slide) = {
        let active = app.session.active().ok_or("New Window needs an open presentation")?;
        let n = active.doc.slides.len();
        if n == 0 {
            return Err("New Window needs a slide".into());
        }
        (active.uid, n, window_title(&active.title()), active.selection.slide.min(n - 1))
    };
    let mut slide = app.doc_window.as_ref().filter(|w| w.uid == uid).map(|w| w.slide).unwrap_or(editor_slide);
    if let Some(i) = p.get("slide").and_then(Value::as_u64) {
        slide = i as usize;
    }
    if let Some(delta) = p.get("delta").and_then(Value::as_i64) {
        slide = shift(slide, delta, n);
    }
    if slide >= n {
        slide = n - 1;
    }
    match app.doc_window.as_mut().filter(|w| w.uid == uid) {
        Some(w) => w.slide = slide,
        None => {
            app.doc_window = Some(DocWindow { uid, slide, viewport: None });
        }
    }
    Ok(json!({"open": true, "window": 2, "slide": slide, "slides": n, "title": title}))
}

/// The document title identifying its second window.
pub fn window_title(name: &str) -> String {
    format!("{name}:2")
}

fn shift(slide: usize, delta: i64, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let last = (n as i64) - 1;
    (slide as i64).saturating_add(delta).clamp(0, last) as usize
}

/// Draw the extra window, or drop it when its presentation has been closed.
pub fn show(app: &mut SlideApp, ui: &mut egui::Ui) {
    let Some(uid) = app.doc_window.as_ref().map(|w| w.uid) else { return };
    let found = app.session.documents().iter().find(|d| d.uid == uid).map(|d| {
        (d.doc.slides.len(), craft_i18n::file_name(&window_title(&d.title()), crate::i18n::current().direction()), d.revision, d.doc.clone())
    });
    let Some((n, title, revision, doc)) = found else {
        app.doc_window = None;
        return;
    };
    if n == 0 {
        app.doc_window = None;
        return;
    }
    let slide = app.doc_window.as_ref().map(|w| w.slide.min(n - 1)).unwrap_or(0);
    if let Some(w) = app.doc_window.as_mut() {
        w.slide = slide;
    }
    let grayscale = app.ui.grayscale;
    let shown = ViewportWindow::new(title.clone())
        .kind(ViewportWindowKind::App)
        .overlay(|overlay| overlay.size(egui::vec2(960.0, 640.0)).min_size(egui::vec2(480.0, 360.0)))
        .remember(SaveKey::new("deckcraft_ui_egui.doc_window"))
        .show(ui, |ui, _| {
            if let Some(w) = app.doc_window.as_mut() {
                w.viewport = Some(ui.ctx().viewport_id());
            }
            let mut delta = None;
            Stack::new()
                .fill()
                .surface(SurfaceKind::Canvas)
                .header(|ui, _| {
                    Bar::new("Document navigation", BarKind::Tool)
                        .trailing(|ui, _| {
                            if Button::new(tl!("Previous")).variant(Variant::GHOST).enabled(slide > 0).show(ui).clicked() {
                                delta = Some(-1);
                            }
                            if Button::new(tl!("Next")).variant(Variant::GHOST).enabled(slide + 1 < n).show(ui).clicked() {
                                delta = Some(1);
                            }
                        })
                        .show(ui, |ui, _| {
                            Text::new(title.clone()).role(TypeRole::BodyStrong).show(ui);
                            Text::new(crate::i18n::fmt(tl!("Slide {n} of {total}"), &[("n", &(slide + 1).to_string()), ("total", &n.to_string())]))
                                .shade(Shade::Muted)
                                .show(ui);
                        });
                })
                .show(ui, |ui, _| {
                    Stack::new().fill().pad(Pad::Roomy).show(ui, |ui, _| {
                        let (w, h) = pixel_size(&doc, ui.available_width() * ui.ctx().pixels_per_point());
                        let key = (uid, revision, slide, w, h, grayscale, crate::i18n::current().code());
                        Picture::new("Slide preview", uid, &|| slide_image(&doc, key))
                            .revision(Revision::of(&key))
                            .aspect(ThumbAspect::from_ratio((doc.slide_size.width / doc.slide_size.height) as f32))
                            .extent(PictureSize::FitCentred)
                            .show(ui);
                    });
                });
            if let Some(delta) = delta {
                let _ = app.run("view.newWindow", json!({"delta": delta}));
            }
        });
    if shown.close_requested.is_some() {
        app.doc_window = None;
    }
}

fn pixel_size(doc: &deckcraft_model::Presentation, width_pts: f32) -> (u32, u32) {
    let w = (width_pts.round() as u32).clamp(64, 1400);
    let aspect = doc.slide_size.height / doc.slide_size.width.max(1.0);
    let h = ((w as f64) * aspect).round().clamp(1.0, 1400.0) as u32;
    (w, h)
}

/// The image inputs used to invalidate the framework's stored picture: (document, revision, slide,
/// width, height, grayscale, interface language of the prompts).
type TexKey = (u64, u64, usize, u32, u32, bool, &'static str);

fn slide_image(doc: &deckcraft_model::Presentation, key: TexKey) -> egui::ColorImage {
    let (_, _, slide, w, h, grayscale, _) = key;
    let img = deckcraft_render::render_slide(
        doc,
        slide,
        &RenderOpts {
            scale: w as f64 / doc.slide_size.width.max(1.0),
            size: Some((w, h)),
            edit: true,
            prompt: Some(&crate::i18n::prompts()),
            threads: 0,
            ..Default::default()
        },
    );
    crate::textures::to_color_image(&img, grayscale)
}
