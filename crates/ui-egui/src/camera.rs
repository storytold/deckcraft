//! The Cameo live preview: owns the host-injected camera session, drains its bounded event
//! channel once per pass, uploads the latest frame as a texture, and paints it in every cameo on
//! the canvas and in the slide show.
//!
//! The preview is off until the user asks for it (Camera Format ▸ Enable Camera Preview, or
//! Record ▸ Cameo). Enumerating devices is what triggers the macOS permission sheet, so nothing
//! here touches the camera before that: the injected [`CameraIn`] is inert until `start`.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use craft::behavior::kurbo;
use deckcraft_geom::{Affine, Point};
use deckcraft_media::camera::{
    CameraDesc, CameraError, CameraEvent, CameraFormat, CameraFrame, CameraId, CameraIn, CameraRequest, CameraSession, CameraState, CameraStatus,
};
use deckcraft_model::style::PictureAdjust;
use deckcraft_model::{Presentation, Shape, ShapeId};
use deckcraft_render::ShapeState;
use egui::{Color32, ColorImage, Mesh, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2};

use crate::SlideApp;

/// The animation state of a shape with every ancestor's visibility, opacity and reveal clip applied.
pub(crate) fn effective_shape_state(
    tl: &deckcraft_anim::Timeline,
    shapes: &[deckcraft_model::Shape],
    id: deckcraft_model::ShapeId,
    time: f64,
) -> deckcraft_render::ShapeState {
    let mut state = crate::canvas::preview::shape_state_at(tl, id, time);
    for ancestor in crate::show::frames::ancestors_of(shapes, id) {
        let parent = crate::canvas::preview::shape_state_at(tl, ancestor, time);
        state.visible &= parent.visible;
        state.opacity *= parent.opacity;
    }
    state
}

/// The screen-space reveal quads of `id`'s animated ancestors, outer to inner; `None` when an
/// ancestor's clip is empty, so the shape is fully revealed away. Mirrors the live preview loop
/// in [`preview_layers`], which trims each ancestor's clip from the child's meshes.
pub(crate) fn ancestor_reveal_quads(
    shapes: &[Shape],
    id: ShapeId,
    timeline: &deckcraft_anim::Timeline,
    time: f64,
    view: &craft::behavior::CanvasView,
) -> Option<Vec<[egui::Pos2; 4]>> {
    let mut ancestors = Vec::new();
    group_ancestors(shapes, id, Affine::IDENTITY, &mut ancestors);
    let mut quads = Vec::new();
    for (ancestor, affine, (w, h)) in ancestors {
        let parent = crate::canvas::preview::shape_state_at(timeline, ancestor, time);
        let Some([l, t, r, b]) = parent.clip else { continue };
        if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite() && l < r && t < b) {
            return None;
        }
        // The ancestor's own animation transform applies before its clip, as the slide renderer
        // composes it (`translate(offset) * affine * around`).
        let affine = crate::media::animated_affine(affine, (w, h), &parent);
        let corner = |px: f64, py: f64| {
            let q = affine * Point::new(px * w, py * h);
            view.to_screen(kurbo::Point::new(q.x, q.y))
        };
        quads.push([corner(l, t), corner(r, t), corner(r, b), corner(l, b)]);
    }
    Some(quads)
}

/// While the worker opens the camera or waits for permission, poll its state (no frames yet).
const STARTING_REPAINT: Duration = Duration::from_millis(100);
/// Live preview drain/upload cadence. The producer drops stale frames; this is not a frame clock.
const LIVE_REPAINT: Duration = Duration::from_millis(16);

/// The camera session and the texture made from its latest frame.
pub struct CameraHost {
    /// `None` on the web, in tests, and when `DECKCRAFT_NO_CAMERA` is set.
    source: Option<Box<dyn CameraIn>>,
    session: Option<CameraSession>,
    status: CameraStatus,
    request: CameraRequest,
    /// The most recent frame, kept so the canvas and the show draw the same picture in one pass.
    frame: Option<Arc<CameraFrame>>,
    /// The uploaded frame's sequence and its texture.
    texture: Option<(u64, TextureHandle)>,
    /// Whether the latest frame is opaque (every pixel's alpha is 255): a live frame's dark
    /// backing is then redundant, and painting it with the soft-edge mask would composite the
    /// mask twice over the completed camera image.
    frame_opaque: bool,
    /// Per-Cameo adjusted copies of the current frame, keyed by their correction settings.
    adjusted: Vec<(PictureAdjust, TextureHandle)>,
    /// The Cameo Preview toggle in the Camera Format tab.
    preview: bool,
    /// The running show contains at least one cameo, so the camera is live on it.
    show_wants: bool,
    /// The live show key (instance, slide, whether the slide demands a live Cameo, live Cameo
    /// count) and the key whose terminal failure must not reopen the camera until the key changes.
    show_key: Option<(u64, usize, bool, usize)>,
    failed_show: Option<(u64, usize, bool, usize)>,
    /// The last value of `preview || show_wants` a start/stop acted on.
    wanted: bool,
    /// Editor overlays of the shapes stacked above live frames, one per slice so content between
    /// two live frames paints at its stack position: slide identity, texture size, skipped ids,
    /// grayscale, GIF frames, edited shape, texture, whether the animation preview moved them,
    /// and the master/theme identity that supplies the rendered colours.
    #[allow(clippy::type_complexity)]
    over: Vec<(usize, (u32, u32), Vec<ShapeId>, bool, u64, Option<ShapeId>, TextureHandle, bool, u64)>,
    /// A one-shot explanation for the status bar, taken by the logic pass.
    notice: Option<String>,
}

impl Default for CameraHost {
    fn default() -> Self {
        CameraHost {
            source: None,
            session: None,
            status: CameraStatus::Off,
            request: CameraRequest::default(),
            frame: None,
            texture: None,
            frame_opaque: false,
            adjusted: vec![],
            preview: false,
            show_wants: false,
            show_key: None,
            failed_show: None,
            wanted: false,
            over: vec![],
            notice: None,
        }
    }
}

impl CameraHost {
    pub fn new(source: Option<Box<dyn CameraIn>>) -> CameraHost {
        CameraHost { source, ..Default::default() }
    }

    /// Whether the host injected a camera backend at all.
    pub fn available(&self) -> bool {
        self.source.is_some()
    }

    /// Whether the user turned the Cameo preview on.
    pub fn preview_on(&self) -> bool {
        self.preview
    }

    pub fn status(&self) -> &CameraStatus {
        &self.status
    }

    pub fn frame(&self) -> Option<&Arc<CameraFrame>> {
        self.frame.as_ref()
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref().map(|(_, t)| t)
    }

    /// Whether the current camera frame is opaque (all alpha bytes 255). A live frame over its
    /// dark backing then needs only the camera mesh, so the soft-edge mask applies once.
    pub fn frame_opaque(&self) -> bool {
        self.texture.is_some() && self.frame_opaque
    }

    /// The current frame with per-Cameo colour corrections applied, cached until the next frame.
    pub fn texture_for(&mut self, ctx: &egui::Context, adjust: &PictureAdjust) -> Option<TextureHandle> {
        if *adjust == PictureAdjust::default() {
            return self.texture.as_ref().map(|(_, texture)| texture.clone());
        }
        if let Some((_, texture)) = self.adjusted.iter().find(|(known, _)| known == adjust) {
            return Some(texture.clone());
        }
        let frame = self.frame.clone()?;
        let width = frame.width as usize;
        let height = frame.height as usize;
        let bytes = width.checked_mul(height)?.checked_mul(4)?;
        if frame.rgba.len() < bytes {
            return None;
        }
        let mut rgba = frame.rgba[..bytes].to_vec();
        deckcraft_render::adjust_rgba(&mut rgba, frame.width, frame.height, adjust);
        let image = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
        let texture = ctx.load_texture(format!("cameo-preview-{}", self.adjusted.len()), image, TextureOptions::LINEAR);
        self.adjusted.push((adjust.clone(), texture.clone()));
        Some(texture)
    }

    /// A sentence for a tooltip or the status bar.
    pub fn status_text(&self) -> String {
        match &self.status {
            CameraStatus::Off if !self.available() => crate::tl!("Camera capture is not available").into(),
            CameraStatus::Off => crate::tl!("Camera preview is off").into(),
            CameraStatus::Starting => crate::tl!("Opening the camera…").into(),
            CameraStatus::Live(info) if info.fps_requested => {
                let (width, height, fps) = (info.width.to_string(), info.height.to_string(), format!("{:.0}", info.fps));
                crate::i18n::fmt(
                    crate::tl!("Live camera {width}x{height} (requested {fps} fps)"),
                    &[("width", &width), ("height", &height), ("fps", &fps)],
                )
            }
            CameraStatus::Live(info) => {
                let (width, height, fps) = (info.width.to_string(), info.height.to_string(), format!("{:.0}", info.fps));
                crate::i18n::fmt(crate::tl!("Live camera {width}x{height} at {fps} fps"), &[("width", &width), ("height", &height), ("fps", &fps)])
            }
            CameraStatus::Failed(error) => error_text(error),
        }
    }

    /// Turn the Cameo preview on or off. Turning it on is the only place a device is enumerated.
    pub fn set_preview(&mut self, on: bool) {
        if self.preview == on {
            return;
        }
        self.preview = on;
        self.refresh_want();
    }

    /// Turn the Cameo preview on or off. Terminal ends and startup failures leave the toggle
    /// off, so this is always a plain switch and the next click starts a fresh attempt.
    pub fn toggle_preview(&mut self) {
        self.set_preview(!self.preview);
    }

    /// The preview's state as one of the eight names the control channel reports.
    pub fn state(&self) -> CameraState {
        self.status.state()
    }

    /// The camera the next session asks for. `None` is the platform default.
    pub fn device(&self) -> Option<&CameraId> {
        self.request.device.as_ref()
    }

    /// Choose a camera (the Camera Format tab's device menu). A running session restarts with the
    /// new device; an off preview remembers the choice for the next start.
    pub fn set_device(&mut self, device: Option<CameraId>) {
        if self.request.device == device {
            return;
        }
        self.request.device = device;
        self.restart();
    }

    /// The format a new session asks for. `None` lets the backend choose its closest default.
    pub fn format(&self) -> Option<CameraFormat> {
        self.request.format
    }

    /// Request a format. A running session restarts, because a capture stream cannot reconfigure
    /// itself in place.
    pub fn set_format(&mut self, format: Option<CameraFormat>) {
        if self.request.format == format {
            return;
        }
        self.request.format = format;
        self.restart();
    }

    /// Enumerate cameras on the backend's worker. The Camera Format tab drains the receiver with
    /// `try_recv` on later passes; the enumeration itself never runs on the UI thread.
    pub fn devices(&mut self) -> Receiver<Result<Vec<CameraDesc>, CameraError>> {
        match self.source.as_mut() {
            Some(source) => source.devices(),
            None => {
                let (tx, rx) = mpsc::channel();
                let _ = tx.send(Err(CameraError::Unsupported));
                rx
            }
        }
    }

    /// Tell the preview which show is running and which slide it shows. Only that slide's Cameos
    /// count: normal navigation skips hidden slides, but an explicit jump can land on one, and a
    /// Cameo only there must not start the camera. A show that contains a cameo wants the camera
    /// even when the editor's preview toggle is off, as in PowerPoint's slide show.
    pub fn set_show(&mut self, instance: Option<(u64, usize)>, doc: Option<&Presentation>) {
        // Without a backend (the web, tests, `DECKCRAFT_NO_CAMERA`) a show that contains a Cameo
        // must not request capture: it would report Unsupported on every Cameo slide. An explicit
        // preview request still reports it, so the toggle stays honest.
        let (wants, cameos) = match (instance, doc) {
            (Some((_, slide)), Some(doc)) => doc.slides.get(slide).filter(|s| !s.hidden).map_or((false, 0), |s| {
                let ctx = deckcraft_model::resolve::Ctx::for_slide(doc, s);
                let n = cameo_boxes_with(&s.shapes, ctx.as_ref()).len();
                (n > 0, n)
            }),
            _ => (false, 0),
        };
        let key = instance.map(|(instance, slide)| (instance, slide, wants, cameos));
        self.show_key = key;
        if self.failed_show != key {
            self.failed_show = None;
        }
        self.show_wants = wants && self.source.is_some() && self.failed_show != key;
        self.refresh_want();
    }

    /// Drain events and upload the newest frame. Returns a one-shot message for the status bar.
    /// Call once per logic pass; it never blocks.
    pub fn tick(&mut self, ctx: &egui::Context) -> Option<String> {
        let mut ended = false;
        let in_show = self.show_wants;
        if let Some(session) = self.session.as_ref() {
            loop {
                match session.events.try_recv() {
                    Ok(CameraEvent::Opened(info)) => {
                        self.status = CameraStatus::Live(info);
                        // An explicit retry that opens the device restores show demand.
                        self.failed_show = None;
                    }
                    Ok(CameraEvent::Frame(frame)) => self.frame = Some(Arc::new(frame)),
                    Ok(CameraEvent::Failed(error)) => {
                        self.notice = Some(error_text_for(&error, in_show));
                        self.status = CameraStatus::Failed(error);
                        ended = true;
                        break;
                    }
                    Ok(CameraEvent::Closed) => {
                        if !matches!(self.status, CameraStatus::Failed(_)) {
                            self.status = CameraStatus::Off;
                        }
                        ended = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !matches!(self.status, CameraStatus::Failed(_)) {
                            self.status = CameraStatus::Off;
                        }
                        if in_show {
                            self.notice = Some(error_text_for(&CameraError::Lost, true));
                        }
                        ended = true;
                        break;
                    }
                }
            }
        }
        if ended {
            self.session = None;
            self.frame = None;
            self.texture = None;
            self.frame_opaque = false;
            // A terminal end leaves the preview off, not stranded on: the toggle and its tooltip
            // stay honest, and the next click starts a fresh attempt from the off state.
            self.preview = false;
            if in_show || self.show_key.is_some_and(|key| key.2) {
                // A terminal failure on this exact show slide must not be retried by the next
                // pass until the slide content or key changes.
                self.failed_show = self.show_key;
            }
            self.show_wants = false;
            self.wanted = false;
        }
        if let Some(frame) = self.frame.clone()
            && self.visible()
            && self.texture.as_ref().is_none_or(|(seq, _)| *seq != frame.seq)
        {
            self.upload(ctx, &frame);
        }
        match &self.status {
            CameraStatus::Starting => ctx.request_repaint_after(STARTING_REPAINT),
            CameraStatus::Live(_) if self.visible() => ctx.request_repaint_after(LIVE_REPAINT),
            _ => {}
        }
        self.notice.take()
    }

    fn visible(&self) -> bool {
        self.preview || self.show_wants
    }

    /// Whether a live camera layer is being drawn in the app window.
    pub(crate) fn live_visible(&self) -> bool {
        self.visible()
    }

    /// Reopen the camera after a device or format change, if a session is wanted.
    fn restart(&mut self) {
        if !self.wanted {
            return;
        }
        self.stop();
        self.start();
    }

    fn refresh_want(&mut self) {
        let want = self.visible();
        if want == self.wanted {
            return;
        }
        self.wanted = want;
        if want { self.start() } else { self.stop() }
    }

    fn start(&mut self) {
        self.frame = None;
        self.texture = None;
        self.frame_opaque = false;
        self.adjusted.clear();
        self.status = CameraStatus::Starting;
        let Some(source) = self.source.as_mut() else {
            self.status = CameraStatus::Failed(CameraError::Unsupported);
            self.notice = Some(error_text_for(&CameraError::Unsupported, self.show_wants));
            self.preview = false;
            self.wanted = false;
            return;
        };
        match source.start(&self.request) {
            Ok(session) => self.session = Some(session),
            Err(error) => {
                self.notice = Some(error_text(&error));
                self.status = CameraStatus::Failed(error);
                self.preview = false;
                self.wanted = false;
                if self.show_wants {
                    self.failed_show = self.show_key;
                    self.show_wants = false;
                }
            }
        }
    }

    fn stop(&mut self) {
        if let Some(source) = self.source.as_mut() {
            source.stop();
        }
        self.session = None;
        self.status = CameraStatus::Off;
        self.frame = None;
        self.texture = None;
        self.frame_opaque = false;
        self.adjusted.clear();
    }

    fn upload(&mut self, ctx: &egui::Context, frame: &CameraFrame) {
        let Some((image, opaque)) = color_image(frame) else { return };
        self.frame_opaque = opaque;
        self.adjusted.clear();
        self.texture = Some(match self.texture.take() {
            Some((_, mut texture)) => {
                texture.set(image, TextureOptions::LINEAR);
                (frame.seq, texture)
            }
            None => (frame.seq, ctx.load_texture("cameo-preview", image, TextureOptions::LINEAR)),
        });
    }
}

/// A sentence for an error; during a show the preview toggle is hidden, so do not direct the
/// presenter to it.
fn error_text_for(error: &CameraError, in_show: bool) -> String {
    if !in_show {
        return error_text(error);
    }
    match error {
        CameraError::NoDevice => crate::tl!("No camera was found for the Cameo in this show.").into(),
        CameraError::Lost => crate::tl!("The camera was disconnected during the show.").into(),
        _ => error_text(error),
    }
}

/// A sentence for an error, with the permission fix where the platform has one.
pub fn error_text(error: &CameraError) -> String {
    match error {
        CameraError::NoDevice => crate::tl!("No camera was found. Connect one and turn the preview on again.").into(),
        CameraError::PermissionDenied => crate::i18n::fmt(crate::tl!("Camera access is denied. {hint}"), &[("hint", permission_hint())]),
        CameraError::InUse => crate::tl!("Another application is using the camera. Close it and try again.").into(),
        CameraError::UnsupportedFormat => crate::tl!("The camera cannot produce the requested format.").into(),
        CameraError::Lost => crate::tl!("The camera was disconnected. Reconnect it and turn the preview on again.").into(),
        CameraError::Unsupported => crate::tl!("Camera capture is not available on this platform.").into(),
        CameraError::Backend(message) => crate::i18n::fmt(crate::tl!("The camera failed: {message}"), &[("message", message.as_str())]),
    }
}

fn permission_hint() -> &'static str {
    if cfg!(target_os = "windows") {
        crate::tl!("In Settings > Privacy & security > Camera, let desktop apps use the camera.")
    } else if cfg!(target_os = "macos") {
        crate::tl!("In System Settings > Privacy & Security > Camera, allow DeckCraft.")
    } else {
        crate::tl!("Check that your user can open the camera device.")
    }
}

/// The frame as an RGBA texture image, and whether every pixel is opaque. `None` for a malformed
/// or empty frame.
fn color_image(frame: &CameraFrame) -> Option<(ColorImage, bool)> {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let count = width.checked_mul(height)?;
    let bytes = count.checked_mul(4)?;
    if count == 0 || frame.rgba.len() < bytes {
        return None;
    }
    let mut opaque = true;
    let pixels = frame.rgba[..bytes]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| {
            opaque &= c[3] == 255;
            Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])
        })
        .collect();
    Some((ColorImage::new([width, height], pixels), opaque))
}

/// Clip paint shapes to a convex screen-space quad, dropping meshes that clip away; other shape
/// kinds pass through.
pub(crate) fn clip_shapes_to_quad(shapes: Vec<egui::Shape>, quad: [Pos2; 4]) -> Vec<egui::Shape> {
    shapes
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Mesh(mesh) => {
                let clipped = crate::media::clip_mesh_to_quad(&mesh, quad);
                (!clipped.is_empty()).then(|| egui::Shape::mesh(clipped))
            }
            other => Some(other),
        })
        .collect()
}

/// The animated ancestors of `target`, outer to inner: each ancestor's id, the affine that maps
/// its own box into slide space, and that box's size.
///
/// The full affine is carried, not the collapsed `child_to_parent` box: a rotated group inside a
/// scaled one keeps its own turn, so the reveal window matches the one the renderer draws.
pub(crate) fn group_ancestors(shapes: &[Shape], target: ShapeId, parent: Affine, out: &mut Vec<(ShapeId, Affine, (f64, f64))>) -> bool {
    for shape in shapes {
        let Some(x) = shape.xfrm else { continue };
        if shape.id == target {
            return true;
        }
        if let deckcraft_model::ShapeKind::Group { children, child } = &shape.kind {
            let ch = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
            out.push((shape.id, parent * x.affine(), (x.w, x.h)));
            let inner = parent * deckcraft_geom::group_child_affine(&x, ch);
            if group_ancestors(children, target, inner, out) {
                return true;
            }
            out.pop();
        }
    }
    false
}

/// The live frame of every Cameo on editor slide `slide`, in slide order, in screen space
/// through `view`; the caller interleaves them with video frames by stack position and appends
/// the returned overlay last. Empty while the preview is off or the camera has no frame yet.
pub(crate) fn preview_layers(app: &mut SlideApp, ctx: &egui::Context, view: &craft::behavior::CanvasView) -> Vec<(ShapeId, Vec<egui::Shape>)> {
    if !app.camera.preview_on() {
        return vec![];
    }
    if app.camera.texture().is_none() {
        return vec![];
    }
    let (doc, idx, ptr, editing) = match app.session.active() {
        Some(d) if d.selection.target == deckcraft_engine::Target::Slides => {
            let ptr = d.doc.slides.get(d.selection.slide).map(|s| std::sync::Arc::as_ptr(s) as usize);
            let editing = d.selection.text.as_ref().filter(|t| !t.notes).map(|t| t.shape);
            (d.doc.clone(), d.selection.slide, ptr, editing)
        }
        _ => return vec![],
    };
    let Some(ptr) = ptr else { return vec![] };
    let Some(slide) = doc.slides.get(idx) else { return vec![] };
    let view = *view;
    // The animation preview can hide, move, scale or fade a Cameo: the live frame follows the
    // same state the slide texture uses, or it would show before an entrance or after an exit.
    let frame = app.anim_preview_draw();
    let mut layers = Vec::new();
    let resolve_ctx = deckcraft_model::resolve::Ctx::for_slide(&doc, slide);
    for (shape, x) in cameo_boxes_with(&slide.shapes, resolve_ctx.as_ref()) {
        let st = frame.as_ref().map(|(tl, t)| effective_shape_state(tl, &slide.shapes, shape.id, *t));
        if st.as_ref().is_some_and(|s| !s.visible || s.opacity <= 0.0) {
            continue;
        }
        let clip = st.as_ref().and_then(|s| s.clip);
        let (opacity, to_screen): (f64, Box<dyn Fn(Point) -> Pos2>) = match st.clone() {
            Some(s) => {
                // Shape-local animation first, then the slide mapping, then the slide-space
                // offset: the renderer composes `translate(offset) * shape * around`, so a
                // flipped Cameo's spin and shift both turn with it.
                let centre = Point::new(x.local.0 / 2.0, x.local.1 / 2.0);
                // `opacity` is read before the closure takes `s`, which it needs by move.
                (
                    s.opacity,
                    Box::new(move |p: Point| {
                        let q = x.affine * animated(p, centre, &s) + s.offset;
                        view.to_screen(kurbo::Point::new(q.x, q.y))
                    }),
                )
            }
            None => (
                1.0,
                // No animation: the shape's own box (translation, rotation, flips) still maps the
                // shape-local mesh into slide space, exactly once, then the canvas view.
                Box::new(move |p: Point| {
                    let q = x.affine * p;
                    view.to_screen(kurbo::Point::new(q.x, q.y))
                }),
            ),
        };
        let adjust = match &shape.kind {
            deckcraft_model::ShapeKind::Picture { fill } => fill.adjust.clone(),
            _ => PictureAdjust::default(),
        };
        let Some(texture) = app.camera.texture_for(ctx, &adjust) else { continue };
        let geometry = live_cameo_geometry(&x, st.as_ref().unwrap_or(&ShapeState::default()));
        let opaque = app.camera.frame_opaque();
        let mut shapes = cameo_shapes(&texture, shape, x.local, opacity, clip, geometry, opaque, &to_screen);
        if let Some((tl, time)) = frame.as_ref() {
            let mut ancestors = Vec::new();
            group_ancestors(&slide.shapes, shape.id, Affine::IDENTITY, &mut ancestors);
            for (ancestor, affine, (w, h)) in ancestors {
                let parent = crate::canvas::preview::shape_state_at(tl, ancestor, *time);
                let Some([l, t, r, b]) = parent.clip else { continue };
                if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite() && l < r && t < b) {
                    shapes.clear();
                    break;
                }
                let affine = crate::media::animated_affine(affine, (w, h), &parent);
                let corner = |px: f64, py: f64| {
                    let q = affine * Point::new(px * w, py * h);
                    view.to_screen(kurbo::Point::new(q.x, q.y))
                };
                let quad = [corner(l, t), corner(r, t), corner(r, b), corner(l, b)];
                shapes = clip_shapes_to_quad(shapes, quad);
                if shapes.is_empty() {
                    break;
                }
            }
        }
        layers.push((shape.id, shapes));
    }
    let _ = (ptr, editing);
    layers
}

/// The overlay texture of the shapes not in `skip` (those stacked strictly above one live layer),
/// rendered once per skip list and cached. `None` when `skip` is empty or the slide is not active.
pub(crate) fn overlay_for(app: &mut SlideApp, view: &craft::behavior::CanvasView, ctx: &egui::Context, skip: &[ShapeId]) -> Option<TextureHandle> {
    if skip.is_empty() {
        return None;
    }
    let (doc, idx, ptr, editing) = match app.session.active() {
        Some(d) if d.selection.target == deckcraft_engine::Target::Slides => {
            let ptr = d.doc.slides.get(d.selection.slide).map(|s| std::sync::Arc::as_ptr(s) as usize);
            let editing = d.selection.text.as_ref().filter(|t| !t.notes).map(|t| t.shape);
            (d.doc.clone(), d.selection.slide, ptr, editing)
        }
        _ => return None,
    };
    let ptr = ptr?;
    overlay_texture(app, view, &doc, idx, ptr, editing, ctx, skip)
}

/// The editor overlay for `skip`, at the slide texture's pixel size so it lands texel-aligned,
/// cached on the slide identity, size and skip list (re-rendered while the animation preview
/// moves shapes).
#[allow(clippy::too_many_arguments)] // the slice needs the doc/slide identity, cache key and source context
fn overlay_texture(
    app: &mut SlideApp,
    view: &craft::behavior::CanvasView,
    doc: &Presentation,
    idx: usize,
    ptr: usize,
    editing: Option<ShapeId>,
    ctx: &egui::Context,
    skip: &[ShapeId],
) -> Option<TextureHandle> {
    let animated = app.anim_preview_draw().is_some();
    let corner = |x: f64, y: f64| view.to_screen(kurbo::Point::new(x, y));
    let rect = Rect::from_min_max(corner(0.0, 0.0), corner(doc.slide_size.width, doc.slide_size.height));
    let ppp = ctx.pixels_per_point();
    let full = ((rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32);
    let size = crate::textures::fit_size(full, crate::textures::max_side(ctx));
    let gray = app.ui.grayscale;
    // A playing GIF above the live frame must not freeze at its first frame in the overlay: the
    // slide texture keys on the GIF frames, so the overlay renders with the same times and keys.
    let now = ctx.input(|i| i.time);
    let gifs = app.session.active().map(|d| app.media.gifs(d.uid, &d.doc, idx, now, &app.session.gif_paused)).unwrap_or_default();
    let times: Vec<(ShapeId, f64)> = gifs.iter().map(|g| (g.id, g.t)).collect();
    let gkey = crate::media::gif_key(&gifs);
    // `design.theme` and the other design commands replace the master without touching the
    // slide's Arc, so the cache key includes the master identities that supply the theme.
    let theme = doc.masters.iter().fold(0u64, |h, m| h.wrapping_mul(1_099_511_628_211) ^ (std::sync::Arc::as_ptr(m) as usize as u64));
    // The shape being edited draws its text through the UI, not the texture: the overlay must
    // skip it exactly when the slide texture does, or stale text doubles under the live edit.
    let slot = |o: &(usize, (u32, u32), Vec<ShapeId>, bool, u64, Option<ShapeId>, TextureHandle, bool, u64)| {
        o.0 == ptr && o.1 == size && o.2.as_slice() == skip && o.3 == gray && o.4 == gkey && o.5 == editing && o.8 == theme
    };
    let pos = app.camera.over.iter().position(slot);
    let fresh = pos.is_some_and(|p| app.camera.over[p].7 == animated);
    if !fresh || animated {
        let frame = app.anim_preview_draw();
        let state_of = |id: ShapeId| frame.as_ref().map(|(tl, t)| crate::canvas::preview::shape_state_at(tl, id, *t)).unwrap_or_default();
        let state: Option<&dyn Fn(ShapeId) -> deckcraft_render::ShapeState> = Some(&state_of);
        let opts = deckcraft_render::RenderOpts {
            scale: size.0 as f64 / doc.slide_size.width.max(1.0),
            edit: true,
            size: Some(size),
            state,
            skip,
            editing_text: editing,
            gif_times: &times,
            threads: crate::show::render::render_threads(),
            ..Default::default()
        };
        let img = deckcraft_render::render_slide_part(doc, idx, deckcraft_render::SlidePart::Content, &opts);
        let ci = crate::textures::to_color_image(&img, gray);
        match pos {
            Some(p) => {
                let (_, _, _, _, _, _, tex, moving, _) = &mut app.camera.over[p];
                crate::textures::replace(ctx, tex, ci);
                *moving = animated;
            }
            None => {
                // Keep only this slide, size, GIF frame, theme, greyscale and text-edit target:
                // obsolete slices would otherwise retain one full-slide texture each, and leaving
                // and entering text edit on other shapes would keep one variant per target.
                app.camera.over.retain(|o| o.0 == ptr && o.1 == size && o.3 == gray && o.4 == gkey && o.5 == editing && o.8 == theme);
                let tex = crate::textures::upload_editor(ctx, "cameo-overlay", ci);
                app.camera.over.push((ptr, size, skip.to_vec(), gray, gkey, editing, tex, animated, theme));
            }
        }
    }
    let pos = app
        .camera
        .over
        .iter()
        .position(|o| o.0 == ptr && o.1 == size && o.2.as_slice() == skip && o.3 == gray && o.4 == gkey && o.5 == editing && o.8 == theme)?;
    Some(app.camera.over[pos].6.clone())
}

/// Paint `texture` only where the live frames cover the slide: `meshes` are their Cameo meshes in
/// screen space, `rects` the live video frames. Outside them the base slide already draws the
/// same shapes; redrawing them here would darken translucent fills once more.
pub(crate) fn masked_overlay(
    texture: egui::TextureId,
    texture_uv: Rect,
    meshes: &[egui::Mesh],
    rects: &[Rect],
    slide_rect: Rect,
) -> Option<egui::Shape> {
    let uv = |pos: Pos2| {
        let u = ((pos.x - slide_rect.min.x) / slide_rect.width().max(1e-4)).clamp(0.0, 1.0);
        let v = ((pos.y - slide_rect.min.y) / slide_rect.height().max(1e-4)).clamp(0.0, 1.0);
        pos2(texture_uv.min.x + u * texture_uv.width(), texture_uv.min.y + v * texture_uv.height())
    };
    let mut mesh = Mesh::with_texture(texture);
    for m in meshes {
        let base = mesh.vertices.len() as u32;
        for v in &m.vertices {
            mesh.vertices.push(egui::epaint::Vertex { pos: v.pos, uv: uv(v.pos), color: Color32::WHITE });
        }
        for i in &m.indices {
            mesh.indices.push(base + i);
        }
    }
    for r in rects {
        let base = mesh.vertices.len() as u32;
        for p in [r.min, pos2(r.max.x, r.min.y), r.max, pos2(r.min.x, r.max.y)] {
            mesh.vertices.push(egui::epaint::Vertex { pos: p, uv: uv(p), color: Color32::WHITE });
        }
        for i in [0, 1, 2, 0, 2, 3] {
            mesh.indices.push(base + i);
        }
    }
    (!mesh.is_empty()).then(|| egui::Shape::mesh(mesh))
}

fn clip_live_mesh(mesh: &egui::Mesh, local: (f64, f64), clip: Option<[f64; 4]>, to_screen: &dyn Fn(Point) -> Pos2) -> egui::Mesh {
    let Some([l, t, r, b]) = clip else { return mesh.clone() };
    if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite() && l < r && t < b) {
        return egui::Mesh::default();
    }
    let (w, h) = local;
    let quad = [
        to_screen(Point::new(l * w, t * h)),
        to_screen(Point::new(r * w, t * h)),
        to_screen(Point::new(r * w, b * h)),
        to_screen(Point::new(l * w, b * h)),
    ];
    crate::media::clip_mesh_to_quad(mesh, quad)
}

/// The first mesh among paint shapes (a Cameo's backing), used as overlay mask geometry.
pub(crate) fn mask_of(shapes: &[egui::Shape]) -> Option<egui::Mesh> {
    shapes.iter().find_map(|s| match s {
        egui::Shape::Mesh(m) => Some((**m).clone()),
        _ => None,
    })
}

/// The opacity a live frame is painted at, or `None` when the show does not show the Cameo: media
/// hidden until it plays (`hidden`), or the animation's own visibility and fade.
pub(crate) fn live_opacity(hidden: &[ShapeId], id: ShapeId, st: &ShapeState) -> Option<f64> {
    if hidden.contains(&id) || !st.visible || st.opacity <= 0.0 {
        return None;
    }
    Some(st.opacity)
}

/// The Cameos of show slide `slide`, in stack order: the shapes the UI paints live, so the ones
/// stacked above them go into the overlay that is drawn over their frames.
#[cfg(test)]
pub(crate) fn cameo_ids(doc: &Presentation, slide: usize) -> Vec<ShapeId> {
    doc.slides
        .get(slide)
        .map(|s| {
            let ctx = deckcraft_model::resolve::Ctx::for_slide(doc, s);
            cameo_boxes_with(&s.shapes, ctx.as_ref()).into_iter().map(|(shape, _)| shape.id).collect()
        })
        .unwrap_or_default()
}

/// `p` after an animation state in shape-local space: scaled and turned about `centre` (shape
/// points, usually the box centre), without the effect's offset. The caller adds `st.offset`
/// after the shape's own transform, matching the slide renderer (`parent * translate(offset) *
/// shape * around`): an offset is slide space, so a flipped Cameo must not mirror it.
pub(crate) fn animated(p: Point, centre: Point, st: &ShapeState) -> Point {
    let d = p - centre;
    let (x, y) = (d.x * st.scale.0, d.y * st.scale.1);
    let a = st.rotate.to_radians();
    let (sin, cos) = (a.sin(), a.cos());
    Point::new(centre.x + x * cos - y * sin, centre.y + x * sin + y * cos)
}

/// A live Cameo's placement: the composed shape-local (`0..w` × `0..h`) → slide-point affine
/// through every enclosing group, and the shape's own local size in points. A flattened `Xfrm`
/// cannot hold a turned Cameo inside a non-uniformly scaled group (which shears), so the live
/// painter composes the group chain exactly like the slide renderer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveCameo {
    /// Shape-local points → slide points.
    pub affine: Affine,
    /// The Cameo's own local box `(w, h)` in points.
    pub local: (f64, f64),
    /// Whether the Cameo sits inside a group. A grouped Cameo's outline is rebuilt at its
    /// effective size on the slide, like the poster renderer and recorded playback.
    pub grouped: bool,
}

/// The geometry a live Cameo's Camera Shape outline is built at: a grouped Cameo normalizes to
/// its effective size (matching `Renderer::scaled_geometry` and `recorded_clip_mesh`), while an
/// ungrouped Cameo keeps its local-size geometry.
pub(crate) fn live_cameo_geometry(placement: &LiveCameo, state: &ShapeState) -> (f64, f64, Affine) {
    let slide = placement.grouped.then(|| crate::media::animated_affine(placement.affine, placement.local, state));
    crate::media::effective_geometry(crate::media::CameoPlacement { screen: Affine::IDENTITY, size: placement.local, slide })
}

/// Live Cameos on a slide, in stack order, with the composed affine and local size that place
/// each one. Hidden Cameos, Cameos inside a hidden group, and recorded Cameos are skipped: the
/// renderer draws hidden frames, and a recorded Cameo plays its recording instead of showing a
/// live camera frame (see `placed::place`).
pub(crate) fn cameo_boxes(shapes: &[deckcraft_model::Shape]) -> Vec<(&deckcraft_model::Shape, LiveCameo)> {
    cameo_boxes_with(shapes, None)
}

pub(crate) fn cameo_boxes_with<'a>(
    shapes: &'a [deckcraft_model::Shape],
    ctx: Option<&deckcraft_model::resolve::Ctx>,
) -> Vec<(&'a deckcraft_model::Shape, LiveCameo)> {
    let mut out = vec![];
    collect_live_cameos(shapes, Affine::IDENTITY, false, 0, ctx, &mut out);
    out
}

fn collect_live_cameos<'a>(
    shapes: &'a [deckcraft_model::Shape],
    parent: Affine,
    group_hidden: bool,
    depth: usize,
    ctx: Option<&deckcraft_model::resolve::Ctx>,
    out: &mut Vec<(&'a deckcraft_model::Shape, LiveCameo)>,
) {
    if depth > 32 {
        return;
    }
    for sh in shapes {
        let hidden = group_hidden || sh.hidden;
        let x = sh.xfrm.or_else(|| ctx.map(|c| deckcraft_model::resolve::xfrm(c, sh)));
        let Some(x) = x else { continue };
        match &sh.kind {
            deckcraft_model::ShapeKind::Picture { .. } if !hidden => {
                if sh.is_cameo() && crate::media::cameo_clip(sh).is_none() {
                    out.push((sh, LiveCameo { affine: parent * x.affine(), local: (x.w, x.h), grouped: depth > 0 }));
                }
            }
            deckcraft_model::ShapeKind::Group { children, child } => {
                let ch = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                collect_live_cameos(children, parent * deckcraft_geom::group_child_affine(&x, ch), hidden, depth + 1, ctx, out);
            }
            _ => {}
        }
    }
}

/// Apply the shape's configured soft edge to a completed Cameo mesh.
///
/// `to_screen` maps the geometry the mesh was built from to screen points, so the feather's
/// contours sit on the mesh; `scale` is screen pixels per shape point (the full placement scale,
/// including zoom and group scaling), because the effect radius is in the shape's own points. A
/// mesh rebuilt at its effective geometry size has a normalized `to_screen` whose unit length is
/// no longer the shape's placement scale, so the caller passes that scale separately.
pub(crate) fn feather_cameo_mesh(mesh: &Mesh, shape: &Shape, w: f64, h: f64, to_screen: &dyn Fn(Point) -> Pos2, scale: f32) -> Mesh {
    let Some(radius) = shape.effects.as_ref().and_then(|effects| effects.soft_edge).filter(|radius| *radius > 0.0) else {
        return mesh.clone();
    };
    if !scale.is_finite() || scale <= 0.0 {
        return mesh.clone();
    }
    let fills = cameo_fills(shape, w, h);
    let contours: Vec<Vec<Pos2>> =
        fills.iter().flat_map(|fill| fill.contours.iter().map(|contour| contour.iter().map(|p| to_screen(*p)).collect::<Vec<_>>())).collect();
    feather_mesh(mesh, &contours, radius as f32 * scale)
}

/// Leaf triangles one feather may emit before the budget stops subdividing the falloff band. A
/// triangle that still spans from the band into the interior keeps subdividing past the budget
/// until it is opaque or wholly within two radii of the outline, so the budget is a soft cap and
/// the opaque interior never dims.
const FEATHER_LEAF_BUDGET: usize = 49_152;
/// Feathered meshes kept for the next paint, keyed by the screen-space inputs they were built from.
const FEATHER_CACHE_LEN: usize = 4;

thread_local! {
    // Per thread: the live preview and recorded playback paint on the UI thread, and parallel
    // test harnesses must not share meshes.
    static FEATHER_CACHE: std::cell::RefCell<Vec<(u64, Mesh)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A feather vertex with its distance to the outline, so a subdivision vertex shared by the leaves
/// around it is measured once instead of once per leaf.
#[derive(Clone, Copy)]
struct FeatherVertex {
    v: egui::epaint::Vertex,
    dist: f32,
}

/// Everything a feathered mesh is built from, folded into one key: the outline in screen space
/// already carries the shape and the screen transform (so a zoom change misses), the radius is in
/// screen pixels, the tint is in the mesh's vertex colours and the texture is the mesh's texture
/// id.
fn feather_key(mesh: &Mesh, contours: &[Vec<Pos2>], radius: f32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    radius.to_bits().hash(&mut h);
    mesh.texture_id.hash(&mut h);
    mesh.vertices.len().hash(&mut h);
    mesh.indices.len().hash(&mut h);
    for v in &mesh.vertices {
        v.pos.x.to_bits().hash(&mut h);
        v.pos.y.to_bits().hash(&mut h);
        v.uv.x.to_bits().hash(&mut h);
        v.uv.y.to_bits().hash(&mut h);
        v.color.to_array().hash(&mut h);
    }
    for contour in contours {
        contour.len().hash(&mut h);
        for p in contour {
            p.x.to_bits().hash(&mut h);
            p.y.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

fn feather_mesh(mesh: &Mesh, contours: &[Vec<Pos2>], radius: f32) -> Mesh {
    if !(radius.is_finite() && radius > 0.0) {
        return mesh.clone();
    }
    let key = feather_key(mesh, contours, radius);
    let hit = FEATHER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let at = cache.iter().position(|(k, _)| *k == key)?;
        let entry = cache.remove(at);
        let feathered = entry.1.clone();
        cache.insert(0, entry);
        Some(feathered)
    });
    if let Some(feathered) = hit {
        return feathered;
    }
    let distance = |p: Pos2| contour_distance(contours, p);
    let mut out = Mesh::with_texture(mesh.texture_id);
    let mut budget = FEATHER_LEAF_BUDGET;
    for tri in mesh.indices.as_chunks::<3>().0 {
        let Some(v0) = mesh.vertices.get(tri[0] as usize).copied() else { continue };
        let Some(v1) = mesh.vertices.get(tri[1] as usize).copied() else { continue };
        let Some(v2) = mesh.vertices.get(tri[2] as usize).copied() else { continue };
        // Subdivide fine enough that leaf edges are short next to the feather radius, so small
        // soft edges still sample interior vertices inside the falloff band instead of carrying
        // one uniform opaque interior step. The floor keeps a shape smaller than its soft edge
        // sampling its interior: below depth 3 every vertex would still be on the outline and the
        // whole mesh would come out transparent. Capped so a tiny radius cannot explode the mesh.
        let longest = (v0.pos - v1.pos).length().max((v1.pos - v2.pos).length()).max((v2.pos - v0.pos).length());
        let depth = if longest.is_finite() {
            (longest / (radius * 0.5)).log2().ceil().clamp(FEATHER_MIN_DEPTH as f32, FEATHER_MAX_DEPTH as f32) as u8
        } else {
            FEATHER_MIN_DEPTH
        };
        let a = FeatherVertex { v: v0, dist: distance(v0.pos) };
        let b = FeatherVertex { v: v1, dist: distance(v1.pos) };
        let c = FeatherVertex { v: v2, dist: distance(v2.pos) };
        feather_triangle(&mut out, [a, b, c], depth, radius, &distance, &mut budget);
    }
    FEATHER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.insert(0, (key, out.clone()));
        cache.truncate(FEATHER_CACHE_LEN);
    });
    out
}

/// How deep a feather subdivides: the old uniform depth 3 gives an opaque interior on a coarse
/// mesh, deeper for smaller radii, and never past 6. Kept as constants so the two bounds read
/// together.
const FEATHER_MIN_DEPTH: u8 = 3;
const FEATHER_MAX_DEPTH: u8 = 6;

/// The shortest distance from `p` to the outline. Distance is 1-Lipschitz, which the opaque test
/// below relies on.
fn contour_distance(contours: &[Vec<Pos2>], p: Pos2) -> f32 {
    let mut best = f32::INFINITY;
    for contour in contours {
        let n = contour.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let (a, b) = (contour[i], contour[(i + 1) % n]);
            let ab = b - a;
            let len2 = ab.length_sq();
            let t = if len2 > 1e-8 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
            best = best.min((p - (a + ab * t)).length());
        }
    }
    best
}

fn feather_triangle(out: &mut Mesh, [a, b, c]: [FeatherVertex; 3], depth: u8, radius: f32, distance: &dyn Fn(Pos2) -> f32, budget: &mut usize) {
    let longest = (a.v.pos - b.v.pos).length().max((b.v.pos - c.v.pos).length()).max((c.v.pos - a.v.pos).length());
    let nearest = a.dist.min(b.dist).min(c.dist);
    // Distance to the outline is 1-Lipschitz, so a triangle whose nearest vertex is further than
    // its own longest edge past the radius is wholly opaque: no part of it reaches the falloff
    // band and it can be emitted flat. That keeps the subdivision on the band instead of the
    // interior.
    let opaque = nearest >= radius + longest;
    // Every point of a triangle whose nearest vertex plus longest edge stays under two radii is
    // within two radii of the outline (1-Lipschitz again). When the budget is spent only such a
    // triangle may be emitted flat: a larger leaf blends an outline vertex's zero alpha into the
    // interior and dims points outside the falloff band, so it keeps subdividing instead.
    let within_two_radii = nearest + longest < 2.0 * radius;
    if depth == 0 || opaque || (*budget == 0 && within_two_radii) {
        *budget = budget.saturating_sub(1);
        let base = out.vertices.len() as u32;
        // At the depth cap an unsafe leaf (spanning the band into the interior) is emitted solid
        // rather than dimming the interior it reaches.
        let solid = opaque || !within_two_radii;
        for fv in [a, b, c] {
            let mut v = fv.v;
            let factor = if solid { 1.0 } else { (fv.dist / radius).clamp(0.0, 1.0) };
            if factor < 1.0 {
                v.color = Color32::from_rgba_premultiplied(
                    (v.color.r() as f32 * factor).round() as u8,
                    (v.color.g() as f32 * factor).round() as u8,
                    (v.color.b() as f32 * factor).round() as u8,
                    (v.color.a() as f32 * factor).round() as u8,
                );
            }
            out.vertices.push(v);
        }
        out.add_triangle(base, base + 1, base + 2);
        return;
    }
    let ab = feather_mix(a, b, distance);
    let bc = feather_mix(b, c, distance);
    let ca = feather_mix(c, a, distance);
    let next = depth - 1;
    feather_triangle(out, [a, ab, ca], next, radius, distance, budget);
    feather_triangle(out, [ab, b, bc], next, radius, distance, budget);
    feather_triangle(out, [ca, bc, c], next, radius, distance, budget);
    feather_triangle(out, [ab, bc, ca], next, radius, distance, budget);
}

/// The midpoint feather vertex, with its own distance to the outline measured once for the three
/// leaves that share it.
fn feather_mix(p: FeatherVertex, q: FeatherVertex, distance: &dyn Fn(Pos2) -> f32) -> FeatherVertex {
    let v = egui::epaint::Vertex {
        pos: pos2((p.v.pos.x + q.v.pos.x) * 0.5, (p.v.pos.y + q.v.pos.y) * 0.5),
        uv: pos2((p.v.uv.x + q.v.uv.x) * 0.5, (p.v.uv.y + q.v.uv.y) * 0.5),
        color: Color32::from_rgba_premultiplied(
            ((u16::from(p.v.color.r()) + u16::from(q.v.color.r())) / 2) as u8,
            ((u16::from(p.v.color.g()) + u16::from(q.v.color.g())) / 2) as u8,
            ((u16::from(p.v.color.b()) + u16::from(q.v.color.b())) / 2) as u8,
            ((u16::from(p.v.color.a()) + u16::from(q.v.color.a())) / 2) as u8,
        ),
    };
    FeatherVertex { v, dist: distance(v.pos) }
}

/// The live frame in one Cameo as paint shapes: a dark backing over the Camera Shape's own
/// triangles, then the textured mesh. Holes in the Camera Shape (Donut, Frame) stay unpainted in
/// both meshes. An opaque frame (`opaque`) already covers the backing, so only the textured mesh
/// is painted and a soft-edge mask applies once to the completed camera image.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cameo_shapes(
    texture: &TextureHandle,
    shape: &Shape,
    local: (f64, f64),
    opacity: f64,
    clip: Option<[f64; 4]>,
    effective: (f64, f64, Affine),
    opaque: bool,
    to_screen: &dyn Fn(Point) -> Pos2,
) -> Vec<egui::Shape> {
    let (gw, gh, back) = effective;
    let to_screen_geometry = |p: Point| to_screen(back * p);
    let fills = cameo_fills(shape, gw, gh);
    if fills.iter().all(|fill| fill.contours.is_empty()) {
        return vec![];
    }
    let alpha = match &shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.alpha.unwrap_or(1.0),
        _ => 1.0,
    };
    let opacity = opacity * alpha.clamp(0.0, 1.0);
    let tint = Color32::from_white_alpha((opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (crop, fill_rect) = match &shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => {
            let fr = match &fill.mode {
                deckcraft_model::PictureMode::Stretch { fill_rect } => *fill_rect,
                deckcraft_model::PictureMode::Tile { .. } => [0.0; 4],
            };
            (fill.crop, fr)
        }
        _ => ([0.0; 4], [0.0; 4]),
    };
    let mut mesh = cameo_mesh(&fills, (gw, gh), crop, fill_rect, texture.id(), texture.size(), tint, &to_screen_geometry);
    if let Some(radius) = shape.effects.as_ref().and_then(|effects| effects.soft_edge).filter(|radius| *radius > 0.0) {
        let scale = (to_screen(Point::new(1.0, 0.0)) - to_screen(Point::new(0.0, 0.0))).length();
        if scale.is_finite() && scale > 0.0 {
            let contours: Vec<Vec<Pos2>> = fills
                .iter()
                .flat_map(|fill| fill.contours.iter().map(|contour| contour.iter().map(|p| to_screen_geometry(*p)).collect::<Vec<_>>()))
                .collect();
            mesh = feather_mesh(&mesh, &contours, radius as f32 * scale);
        }
    }
    let mesh = clip_live_mesh(&mesh, local, clip, to_screen);
    if mesh.is_empty() {
        return vec![];
    }
    // A dark backing over the same triangles, so a frame that arrives with transparency or not at
    // all still reads as a camera and never covers the slide outside the Camera Shape. Under a
    // fade, or when the frame itself is opaque, the camera image is one layer: painting the
    // backing too would composite the soft-edge mask (and the fade's alpha) twice.
    if opacity < 1.0 || opaque {
        return vec![egui::Shape::mesh(mesh)];
    }
    let mut backing = Mesh::default();
    backing.indices.clone_from(&mesh.indices);
    backing.vertices = mesh
        .vertices
        .iter()
        .map(|v| egui::epaint::Vertex { pos: v.pos, uv: Pos2::ZERO, color: Color32::from_rgba_unmultiplied(0, 0, 0, v.color.a()) })
        .collect();
    vec![egui::Shape::mesh(backing), egui::Shape::mesh(mesh)]
}

/// One filled group of the Camera Shape's outline: its contours in shape-local space (`0..w`,
/// `0..h`) and whether the opening is an even-odd hole, as Donut and Frame draw it.
struct CameoFill {
    contours: Vec<Vec<Point>>,
    even_odd: bool,
}

/// The Camera Shape's filled outline, flattened and grouped by fill rule, so a curved or holed
/// preset masks the frame instead of showing its box's corners or filling its opening.
fn cameo_fills(shape: &Shape, w: f64, h: f64) -> Vec<CameoFill> {
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return vec![];
    }
    let mut out: Vec<CameoFill> = vec![];
    for sub in deckcraft_render::shape_geometry(shape, w, h).paths.iter().filter(|p| p.fill != deckcraft_geom::preset::FillMode::None) {
        let mut contours: Vec<Vec<Point>> = vec![];
        let mut cur: Vec<Point> = vec![];
        deckcraft_geom::preset_flatten(&sub.path, &mut |el| match el {
            deckcraft_geom::PathEl::MoveTo(p) => {
                push_polygon(&mut cur, &mut contours);
                cur.push(p);
            }
            deckcraft_geom::PathEl::LineTo(p) => cur.push(p),
            deckcraft_geom::PathEl::ClosePath => push_polygon(&mut cur, &mut contours),
            _ => {}
        });
        push_polygon(&mut cur, &mut contours);
        for contour in &mut contours {
            *contour = dedup_contour(contour);
        }
        contours.retain(|contour| contour.len() > 2);
        if !contours.is_empty() {
            out.push(CameoFill { contours, even_odd: sub.even_odd });
        }
    }
    out
}

fn push_polygon(cur: &mut Vec<Point>, out: &mut Vec<Vec<Point>>) {
    if cur.len() > 2 {
        out.push(std::mem::take(cur));
    } else {
        cur.clear();
    }
}

/// Drops consecutive repeated points (and a closing point equal to the first), keeping the
/// contour indexes that the tessellator returns valid for this exact point list.
fn dedup_contour(points: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for &p in points {
        if out.last().is_none_or(|l| (l.x - p.x).abs() > 1e-6 || (l.y - p.y).abs() > 1e-6) {
            out.push(p);
        }
    }
    if out.len() > 2 && (out[0].x - out[out.len() - 1].x).abs() <= 1e-6 && (out[0].y - out[out.len() - 1].y).abs() <= 1e-6 {
        out.pop();
    }
    out
}

/// A textured mesh that covers the Camera Shape's filled outline with the frame: the caller owns
/// the shape transform (flips, rotation, animation) inside `to_screen`, so points arrive here in
/// shape-local space. Triangles whose centre falls in a hole under the contour's fill rule are
/// dropped, so the image and the backing keep the shape's transparency.
fn cameo_mesh(
    fills: &[CameoFill],
    local: (f64, f64),
    crop: [f64; 4],
    fill_rect: [f64; 4],
    tex: egui::TextureId,
    tex_size: [usize; 2],
    tint: Color32,
    to_screen: &dyn Fn(Point) -> Pos2,
) -> Mesh {
    let (w, h) = local;
    let [fl, ft, fr, fb] = fill_rect.map(|v| if v.is_finite() { v } else { 0.0 });
    let inner = deckcraft_geom::Rect::new(fl * w, ft * h, w - fr * w, h - fb * h);
    // Apply fill_rect padding to crop by transforming into inner coordinates is handled by
    // building dest from inner. For non-negative crops, adjust UV base.
    let has_fill = fill_rect.iter().any(|v| *v != 0.0);
    if has_fill || crop.iter().any(|v| v.is_finite() && *v < 0.0) {
        let dest = deckcraft_render::crop_dest(inner, crop);
        let (dw, dh) = (dest.width().max(1e-6), dest.height().max(1e-6));
        let uv_at = |p: Point| {
            let u = ((p.x - dest.x0) / dw) as f32;
            let v = ((p.y - dest.y0) / dh) as f32;
            pos2(u, v)
        };
        let mesh = cameo_mesh_with_fills(fills, tex, tint, to_screen, &uv_at);
        let quad = [
            to_screen(Point::new(dest.x0, dest.y0)),
            to_screen(Point::new(dest.x1, dest.y0)),
            to_screen(Point::new(dest.x1, dest.y1)),
            to_screen(Point::new(dest.x0, dest.y1)),
        ];
        return crate::media::clip_mesh_to_quad(&mesh, quad);
    }
    let cover = cover_uv(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)), tex_size);
    let [l, t, r, b] = crop.map(|v| if v.is_finite() { v.clamp(0.0, 0.99) as f32 } else { 0.0 });
    let cropped = crop.iter().any(|v| *v > 0.0);
    let uv_at = |p: Point| {
        let u = (p.x / w).clamp(0.0, 1.0) as f32;
        let v = (p.y / h).clamp(0.0, 1.0) as f32;
        if cropped {
            // A crop selects a rectangle of the whole frame; it is not a zoom inside the
            // centre-cover window. This matches the rendered picture's `crop_dest`.
            pos2(l + u * (1.0 - l - r).max(1e-6), t + v * (1.0 - t - b).max(1e-6))
        } else {
            pos2(cover.min.x + u * cover.width(), cover.min.y + v * cover.height())
        }
    };
    cameo_mesh_with_fills(fills, tex, tint, to_screen, &uv_at)
}

/// A textured mesh covering `shape`'s Camera Shape fills, with the caller's screen mapping and
/// texture coordinates: the shared triangulator for live frames and recorded playback.
pub(crate) fn cameo_mesh_with(
    shape: &Shape,
    w: f64,
    h: f64,
    tex: egui::TextureId,
    tint: Color32,
    to_screen: &dyn Fn(Point) -> Pos2,
    uv_at: &dyn Fn(Point) -> Pos2,
) -> Mesh {
    let fills = cameo_fills(shape, w, h);
    cameo_mesh_with_fills(&fills, tex, tint, to_screen, uv_at)
}

fn cameo_mesh_with_fills(
    fills: &[CameoFill],
    tex: egui::TextureId,
    tint: Color32,
    to_screen: &dyn Fn(Point) -> Pos2,
    uv_at: &dyn Fn(Point) -> Pos2,
) -> Mesh {
    let mut mesh = Mesh::with_texture(tex);
    for fill in fills {
        let screen: Vec<Vec<Pos2>> = fill.contours.iter().map(|contour| contour.iter().map(|p| to_screen(*p)).collect()).collect();
        // A triangle whose samples straddle a hole boundary is split until it is wholly inside or
        // outside the fill: an outer triangle covering a small opening is cut out instead of being
        // kept because its centre happens to lie in the ring.
        const DEPTH: u8 = 7;
        for (ci, contour) in fill.contours.iter().enumerate() {
            let points = &screen[ci];
            if points.len() < 3 {
                continue;
            }
            for [a, b, c] in triangulate_polygon(points) {
                let corner = |idx: u32| Corner { screen: points[idx as usize], local: contour[idx as usize] };
                let mut emit = |tri: [Corner; 3]| emit_filled(&mut mesh, tri, &screen, ci, fill.even_odd, DEPTH, tint, &uv_at);
                emit([corner(a), corner(b), corner(c)]);
            }
        }
    }
    mesh
}

/// A mesh triangle corner in both screen space (for the fill test) and shape-local space (for UVs).
#[derive(Clone, Copy)]
struct Corner {
    screen: Pos2,
    local: Point,
}

#[allow(clippy::too_many_arguments)]
fn emit_filled(
    mesh: &mut Mesh,
    [a, b, c]: [Corner; 3],
    screen: &[Vec<Pos2>],
    source: usize,
    even_odd: bool,
    depth: u8,
    tint: Color32,
    uv_at: &dyn Fn(Point) -> Pos2,
) {
    let centre = Corner {
        screen: pos2((a.screen.x + b.screen.x + c.screen.x) / 3.0, (a.screen.y + b.screen.y + c.screen.y) / 3.0),
        local: Point::new((a.local.x + b.local.x + c.local.x) / 3.0, (a.local.y + b.local.y + c.local.y) / 3.0),
    };
    // Corner samples nudge a hair towards the centre: a vertex exactly on the outline is part of
    // the fill, and a raw ray test on the boundary would classify it as outside and erode it.
    let nudge = |corner: Corner| {
        pos2(corner.screen.x + (centre.screen.x - corner.screen.x) * 1e-3, corner.screen.y + (centre.screen.y - corner.screen.y) * 1e-3)
    };
    let inside = [nudge(a), nudge(b), nudge(c), centre.screen].map(|p| fill_contains(screen, p, even_odd));
    // A triangle can cover a hole without any sample disagreement (an outer triangle spanning a
    // small opening). Other contours inside or crossing the triangle force a split.
    let interferes =
        depth > 0 && screen.iter().enumerate().any(|(i, contour)| i != source && triangle_hits(&[a.screen, b.screen, c.screen], contour));
    if interferes {
        // fall through to the split below
    } else if inside.iter().all(|v| *v) {
        let base = mesh.vertices.len() as u32;
        for corner in [a, b, c] {
            mesh.vertices.push(egui::epaint::Vertex { pos: corner.screen, uv: uv_at(corner.local), color: tint });
        }
        mesh.add_triangle(base, base + 1, base + 2);
        return;
    } else if !inside.iter().any(|v| *v) {
        return;
    }
    if depth == 0 {
        // Past the limit: keep only what the centre itself says, so a boundary sliver never
        // paints a hole's interior.
        if fill_contains(screen, centre.screen, even_odd) {
            let base = mesh.vertices.len() as u32;
            for corner in [a, b, c] {
                mesh.vertices.push(egui::epaint::Vertex { pos: corner.screen, uv: uv_at(corner.local), color: tint });
            }
            mesh.add_triangle(base, base + 1, base + 2);
        }
    } else {
        let mid = |p: Corner, q: Corner| Corner {
            screen: pos2((p.screen.x + q.screen.x) / 2.0, (p.screen.y + q.screen.y) / 2.0),
            local: Point::new((p.local.x + q.local.x) / 2.0, (p.local.y + q.local.y) / 2.0),
        };
        let (ab, bc, ca) = (mid(a, b), mid(b, c), mid(c, a));
        let next = depth - 1;
        for tri in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
            emit_filled(mesh, tri, screen, source, even_odd, next, tint, uv_at);
        }
    }
}

/// Whether `contour` has a vertex inside `tri` or an edge crossing one of its edges.
fn triangle_hits(tri: &[Pos2; 3], contour: &[Pos2]) -> bool {
    let inside = |p: Pos2| {
        let sign = |a: Pos2, b: Pos2, c: Pos2| (a.x - c.x) * (b.y - c.y) - (b.x - c.x) * (a.y - c.y);
        let (d1, d2, d3) = (sign(p, tri[0], tri[1]), sign(p, tri[1], tri[2]), sign(p, tri[2], tri[0]));
        let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(neg && pos)
    };
    if contour.iter().any(|p| inside(*p)) {
        return true;
    }
    let n = contour.len();
    for i in 0..3 {
        let (a, b) = (tri[i], tri[(i + 1) % 3]);
        for j in 0..n {
            if segments_cross(a, b, contour[j], contour[(j + 1) % n]) {
                return true;
            }
        }
    }
    false
}

fn segments_cross(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> bool {
    let orient = |p: Pos2, q: Pos2, r: Pos2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    let (d1, d2, d3, d4) = (orient(a, b, c), orient(a, b, d), orient(c, d, a), orient(c, d, b));
    (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0)
}

/// Whether `p` is inside the filled area of `contours`: even-odd counts ray crossings, non-zero
/// sums the signed winding of every contour (holes in a non-zero fill wind the other way).
fn fill_contains(contours: &[Vec<Pos2>], p: Pos2, even_odd: bool) -> bool {
    if even_odd {
        let crossings: u32 = contours.iter().map(|c| ray_crossings(c, p)).sum();
        crossings % 2 == 1
    } else {
        contours.iter().map(|c| winding_number(c, p)).sum::<i32>() != 0
    }
}

/// Crossings of a ray from `p` to +x with a contour (edges straddling `p.y`).
fn ray_crossings(points: &[Pos2], p: Pos2) -> u32 {
    let n = points.len();
    let mut count = 0;
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) {
            let x = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
            if x > p.x {
                count += 1;
            }
        }
    }
    count
}

/// Signed winding number of `points` around `p` (positive counter-clockwise on screen).
fn winding_number(points: &[Pos2], p: Pos2) -> i32 {
    let n = points.len();
    let mut winding = 0;
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let side = (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y);
        if a.y <= p.y {
            if b.y > p.y && side > 0.0 {
                winding += 1;
            }
        } else if b.y <= p.y && side < 0.0 {
            winding -= 1;
        }
    }
    winding
}

/// Triangles for one simple polygon in screen space: a fan when it is convex (the usual Camera
/// Shapes), ear clipping otherwise.
fn triangulate_polygon(points: &[Pos2]) -> Vec<[u32; 3]> {
    let n = points.len();
    if n < 3 {
        return vec![];
    }
    if is_convex(points) {
        return (1..n as u32 - 1).map(|i| [0, i, i + 1]).collect();
    }
    crate::icons::triangulate(points)
}

fn is_convex(points: &[Pos2]) -> bool {
    let n = points.len();
    let mut sign = 0.0_f32;
    for i in 0..n {
        let (a, b, c) = (points[i], points[(i + 1) % n], points[(i + 2) % n]);
        let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        if cross.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = cross;
        } else if (cross > 0.0) != (sign > 0.0) {
            return false;
        }
    }
    sign != 0.0
}

/// Normalised texture rectangle that covers `rect` without stretching (centre crop).
fn cover_uv(rect: Rect, tex: [usize; 2]) -> Rect {
    let tex_aspect = tex[0].max(1) as f32 / tex[1].max(1) as f32;
    let rect_aspect = rect.width() / rect.height().max(1.0);
    if tex_aspect > rect_aspect {
        let w = (rect_aspect / tex_aspect).clamp(0.0, 1.0);
        let x = (1.0 - w) * 0.5;
        Rect::from_min_max(pos2(x, 0.0), pos2(x + w, 1.0))
    } else {
        let h = (tex_aspect / rect_aspect).clamp(0.0, 1.0);
        let y = (1.0 - h) * 0.5;
        Rect::from_min_max(pos2(0.0, y), pos2(1.0, y + h))
    }
}

/// The camera API the Camera Format section and the Record tab use.
impl SlideApp {
    pub fn camera_available(&self) -> bool {
        self.camera.available()
    }

    pub fn camera_preview_on(&self) -> bool {
        self.camera.preview_on()
    }

    pub fn camera_status(&self) -> &CameraStatus {
        self.camera.status()
    }

    pub fn camera_status_text(&self) -> String {
        self.camera.status_text()
    }

    pub fn camera_frame(&self) -> Option<&Arc<CameraFrame>> {
        self.camera.frame()
    }

    pub fn set_camera_preview(&mut self, on: bool) {
        if on && self.injected_active {
            return;
        }
        self.camera.set_preview(on);
        self.session.camera_preview_on = self.camera.preview_on();
        self.cancel_screenshots_for_live_camera();
    }

    pub fn toggle_camera_preview(&mut self) {
        if !self.camera.preview_on() && self.injected_active {
            return;
        }
        self.camera.toggle_preview();
        self.session.camera_preview_on = self.camera.preview_on();
        self.cancel_screenshots_for_live_camera();
    }

    pub fn camera_state(&self) -> CameraState {
        self.camera.state()
    }

    pub fn camera_device(&self) -> Option<&CameraId> {
        self.camera.device()
    }

    pub fn set_camera_device(&mut self, device: Option<CameraId>) {
        self.camera.set_device(device);
    }

    pub fn set_camera_format(&mut self, format: Option<CameraFormat>) {
        self.camera.set_format(format);
    }

    pub fn camera_devices(&mut self) -> Receiver<Result<Vec<CameraDesc>, CameraError>> {
        self.camera.devices()
    }
}

/// Start (or keep) the camera session the current show needs, if `current` names a new show or
/// slide. The slide matters: an explicit jump can land on a hidden slide whose Cameo must not
/// start the camera.
pub(crate) fn wants_show_camera(app: &mut SlideApp, current: Option<(u64, usize)>) {
    let doc = if current.is_some()
        && let Some(uid) = app.show.as_ref().map(|show| show.doc_uid).filter(|uid| *uid != 0)
    {
        app.session.documents().iter().find(|d| d.uid == uid).map(|d| d.doc.clone())
    } else {
        app.session.active().map(|d| d.doc.clone())
    };
    app.camera.set_show(current, doc.as_deref());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use deckcraft_geom::Xfrm;
    use deckcraft_media::camera::testing::FakeCamera;

    fn started(fake: &FakeCamera) -> CameraHost {
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_preview(true);
        host
    }

    #[test]
    fn live_cameo_colour_adjustments_cache_variants_and_refresh_per_frame() {
        let fake = FakeCamera::default().sized(64, 48);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        let base = host.texture().expect("the base frame").id();
        let darker = PictureAdjust { brightness: -0.25, ..PictureAdjust::default() };
        let first = host.texture_for(&ctx, &darker).expect("an adjusted frame");
        assert_ne!(first.id(), base, "a non-default adjustment needs its own texture");
        assert_eq!(host.texture_for(&ctx, &darker).expect("cached").id(), first.id());
        assert_eq!(host.adjusted.len(), 1, "the same adjustment reuses one variant");
        let brighter = PictureAdjust { brightness: 0.25, ..PictureAdjust::default() };
        let second = host.texture_for(&ctx, &brighter).expect("a second adjustment");
        assert_ne!(second.id(), first.id());
        assert_eq!(host.adjusted.len(), 2);
        let mut next = (**host.frame().expect("the current frame")).clone();
        next.seq += 1;
        host.upload(&ctx, &next);
        let refreshed = host.texture_for(&ctx, &darker).expect("refreshed frame");
        assert_ne!(refreshed.id(), first.id(), "a new frame invalidates old adjusted copies");
        assert_eq!(host.adjusted.len(), 1);
    }

    /// The reveal clip of a nested group follows the full group affine, not the collapsed
    /// `child_to_parent` box: a rotated group inside a scaled one keeps its own turn.
    #[test]
    fn ancestor_clips_carry_the_full_group_affine() {
        let outer_x = Xfrm { x: 0.0, y: 0.0, w: 200.0, h: 100.0, rot: 0.0, ..Default::default() };
        let outer_child = Xfrm { x: 0.0, y: 0.0, w: 100.0, h: 100.0, rot: 0.0, ..Default::default() };
        let inner_x = Xfrm { x: 0.0, y: 0.0, w: 100.0, h: 100.0, rot: 45.0, ..Default::default() };
        let inner_child = Xfrm { x: 0.0, y: 0.0, w: 100.0, h: 100.0, rot: 0.0, ..Default::default() };
        let target = Shape { id: deckcraft_model::ShapeId(9), xfrm: Some(Xfrm::new(10.0, 10.0, 20.0, 20.0)), ..Default::default() };
        let inner = Shape {
            id: deckcraft_model::ShapeId(8),
            xfrm: Some(inner_x),
            kind: deckcraft_model::ShapeKind::Group { children: vec![target], child: inner_child },
            ..Default::default()
        };
        let outer = Shape {
            id: deckcraft_model::ShapeId(7),
            xfrm: Some(outer_x),
            kind: deckcraft_model::ShapeKind::Group { children: vec![inner], child: outer_child },
            ..Default::default()
        };
        let mut ancestors = Vec::new();
        assert!(group_ancestors(&[outer], deckcraft_model::ShapeId(9), Affine::IDENTITY, &mut ancestors));
        assert_eq!(ancestors.len(), 2, "both groups are ancestors");
        let (id, affine, (w, h)) = ancestors[1];
        assert_eq!(id, deckcraft_model::ShapeId(8), "the inner group is the closer ancestor");
        assert_eq!((w, h), (100.0, 100.0), "the clip is the group's own box");
        // The composed transform: the outer group's child space, then the inner group's own turn.
        let expected = deckcraft_geom::group_child_affine(&outer_x, deckcraft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) * inner_x.affine();
        let want = expected * Point::new(10.0, 90.0);
        let got = affine * Point::new(10.0, 90.0);
        assert!((got.x - want.x).abs() < 1e-6 && (got.y - want.y).abs() < 1e-6, "the clip follows the full affine: {got:?} vs {want:?}");
    }

    /// A smaller feather radius subdivides finer and produces a different falloff from a wider
    /// one; a fixed depth made radii 1 and 10 identical on a 200×100 cameo.
    #[test]
    fn feather_subdivision_follows_the_radius() {
        let quad = |w: f32, h: f32| {
            let mut mesh = Mesh::default();
            for pos in [pos2(0.0, 0.0), pos2(w, 0.0), pos2(w, h), pos2(0.0, h)] {
                mesh.vertices.push(egui::epaint::Vertex { pos, uv: Pos2::ZERO, color: Color32::WHITE });
            }
            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            mesh
        };
        let mesh = quad(200.0, 100.0);
        let contours = vec![vec![pos2(0.0, 0.0), pos2(200.0, 0.0), pos2(200.0, 100.0), pos2(0.0, 100.0)]];
        let one = feather_mesh(&mesh, &contours, 1.0);
        let ten = feather_mesh(&mesh, &contours, 10.0);
        let wide = feather_mesh(&mesh, &contours, 50.0);
        let alphas = |m: &Mesh| m.vertices.iter().map(|v| v.color.a()).collect::<Vec<_>>();
        assert_ne!(alphas(&one), alphas(&ten), "radii 1 and 10 produce different vertex alpha values");
        assert!(one.vertices.len() > wide.vertices.len(), "a wide feather subdivides less: {} vs {}", one.vertices.len(), wide.vertices.len());
    }

    /// A flat quad in screen space: two triangles, like a rectangular Cameo's fill.
    fn quad_mesh(w: f32, h: f32) -> Mesh {
        let mut mesh = Mesh::default();
        for pos in [pos2(0.0, 0.0), pos2(w, 0.0), pos2(w, h), pos2(0.0, h)] {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: Pos2::ZERO, color: Color32::WHITE });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        mesh
    }

    /// A soft edge wider than the Cameo once picked depth 0, which left every vertex on the
    /// outline: the whole replacement frame rendered fully transparent.
    #[test]
    fn a_soft_edge_wider_than_the_cameo_still_samples_its_interior() {
        let mesh = quad_mesh(20.0, 10.0);
        let contours = vec![vec![pos2(0.0, 0.0), pos2(20.0, 0.0), pos2(20.0, 10.0), pos2(0.0, 10.0)]];
        let feathered = feather_mesh(&mesh, &contours, 50.0);
        assert!(
            feathered.vertices.iter().any(|v| v.color.a() > 0),
            "the interior is sampled instead of leaving every vertex on the outline: {} vertices",
            feathered.vertices.len()
        );
        assert!(feathered.vertices.iter().any(|v| v.color.a() < 255), "the edge still fades");
    }

    /// A large soft-edged circle must not subdivide its whole area: the opaque interior is emitted
    /// flat and the leaf count stays bounded. Before the prune, the depth-6 fan triangulation of a
    /// 540 pt circle emitted 62 × 4^6 = 254k leaves, each leaf vertex scanning all 64 segments.
    #[test]
    fn a_large_soft_edged_circle_feathers_with_bounded_leaves() {
        let (r, n) = (270.0_f32, 64);
        let contour: Vec<Pos2> = (0..n)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / n as f32;
                pos2(r + r * a.cos(), r + r * a.sin())
            })
            .collect();
        let mut fan = Mesh::default();
        for i in 1..n - 1 {
            let base = fan.vertices.len() as u32;
            for p in [contour[0], contour[i], contour[i + 1]] {
                fan.vertices.push(egui::epaint::Vertex { pos: p, uv: Pos2::ZERO, color: Color32::WHITE });
            }
            fan.add_triangle(base, base + 1, base + 2);
        }
        let uniform = (n - 2) * 4usize.pow(FEATHER_MAX_DEPTH as u32);
        let samples = [(1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0), (0.5, 0.25, 0.25), (0.25, 0.5, 0.25), (0.25, 0.25, 0.5)];
        for radius in [6.0_f32, 12.0] {
            let feathered = feather_mesh(&fan, std::slice::from_ref(&contour), radius);
            let leaves = feathered.indices.len() / 3;
            assert!(
                leaves * 2 < uniform,
                "radius {radius}: the opaque interior is not subdivided: {leaves} leaves vs {uniform} uniformly subdivided"
            );
            assert!(feathered.vertices.iter().any(|v| v.color.a() == 255), "radius {radius}: the interior is opaque");
            assert!(feathered.vertices.iter().any(|v| v.color.a() > 0 && v.color.a() < 255), "radius {radius}: the falloff band is sampled");
            // Every fan wedge keeps its interior opaque at least two radii inside the outline: once
            // the leaf budget is spent, a wedge emitted unsplit used to come out transparent inside.
            let mut checked = 0;
            for &[ia, ib, ic] in fan.indices.as_chunks::<3>().0 {
                let corners = [fan.vertices[ia as usize].pos, fan.vertices[ib as usize].pos, fan.vertices[ic as usize].pos];
                for (u, v, w) in samples {
                    let p = pos2(u * corners[0].x + v * corners[1].x + w * corners[2].x, u * corners[0].y + v * corners[1].y + w * corners[2].y);
                    if contour_distance(std::slice::from_ref(&contour), p) < 2.0 * radius {
                        continue;
                    }
                    checked += 1;
                    let alpha = mesh_alpha_at(&feathered, p).expect("the mesh covers its own wedge");
                    assert!(
                        (alpha - 255.0).abs() <= 0.5,
                        "radius {radius}: wedge {ia}..{ib}..{ic} is transparent two radii inside the outline: alpha {alpha} at {p:?}"
                    );
                }
            }
            assert!(checked > 100, "radius {radius}: the wedges were sampled inside the outline: {checked} points");
            // No emitted leaf may have a translucent centroid two radii inside the outline: a coarse
            // leaf left when the budget was spent blended the outline's zero alpha into the interior.
            let mut centroids = 0;
            for &[ia, ib, ic] in feathered.indices.as_chunks::<3>().0 {
                let [a, b, c] = [ia, ib, ic].map(|i| feathered.vertices[i as usize]);
                let centre = pos2((a.pos.x + b.pos.x + c.pos.x) / 3.0, (a.pos.y + b.pos.y + c.pos.y) / 3.0);
                if contour_distance(std::slice::from_ref(&contour), centre) < 2.0 * radius {
                    continue;
                }
                centroids += 1;
                let alpha = (f32::from(a.color.a()) + f32::from(b.color.a()) + f32::from(c.color.a())) / 3.0;
                assert!((alpha - 255.0).abs() <= 0.5, "radius {radius}: leaf centroid {centre:?} two radii inside the outline has alpha {alpha}");
            }
            assert!(centroids > 1000, "radius {radius}: opaque leaf centroids were checked: {centroids}");
        }
    }

    /// The alpha the mesh paints at `p`, interpolated across the leaf triangle that contains it.
    fn mesh_alpha_at(mesh: &Mesh, p: Pos2) -> Option<f32> {
        for &[ia, ib, ic] in mesh.indices.as_chunks::<3>().0 {
            let a = mesh.vertices[ia as usize];
            let b = mesh.vertices[ib as usize];
            let c = mesh.vertices[ic as usize];
            let den = (b.pos.y - c.pos.y) * (a.pos.x - c.pos.x) + (c.pos.x - b.pos.x) * (a.pos.y - c.pos.y);
            if den.abs() < 1e-9 {
                continue;
            }
            let wa = ((b.pos.y - c.pos.y) * (p.x - c.pos.x) + (c.pos.x - b.pos.x) * (p.y - c.pos.y)) / den;
            let wb = ((c.pos.y - a.pos.y) * (p.x - c.pos.x) + (a.pos.x - c.pos.x) * (p.y - c.pos.y)) / den;
            let wc = 1.0 - wa - wb;
            if wa >= -1e-4 && wb >= -1e-4 && wc >= -1e-4 {
                return Some(wa * a.color.a() as f32 + wb * b.color.a() as f32 + wc * c.color.a() as f32);
            }
        }
        None
    }

    /// The feather cache key carries every input that changes the mesh: the outline and the screen
    /// transform (the screen-space contour points), the radius, the tint and the texture.
    #[test]
    fn the_feather_cache_key_follows_every_input() {
        let mesh = quad_mesh(200.0, 100.0);
        let contours = vec![vec![pos2(0.0, 0.0), pos2(200.0, 0.0), pos2(200.0, 100.0), pos2(0.0, 100.0)]];
        let base = feather_key(&mesh, &contours, 10.0);
        assert_eq!(base, feather_key(&mesh, &contours, 10.0), "the same inputs produce the same key");
        assert_ne!(base, feather_key(&mesh, &contours, 11.0), "the radius is in the key");
        let moved: Vec<Vec<Pos2>> = contours.iter().map(|c| c.iter().map(|p| pos2(p.x + 3.0, p.y)).collect()).collect();
        assert_ne!(base, feather_key(&mesh, &moved, 10.0), "the screen transform is in the key");
        let mut tinted = mesh.clone();
        for v in &mut tinted.vertices {
            v.color = Color32::from_white_alpha(128);
        }
        assert_ne!(base, feather_key(&tinted, &contours, 10.0), "the tint is in the key");
        let mut textured = mesh.clone();
        textured.texture_id = egui::TextureId::Managed(1);
        assert_ne!(base, feather_key(&textured, &contours, 10.0), "the texture is in the key");
    }

    #[test]
    fn enabling_the_preview_starts_once_and_reports_live() {
        let fake = FakeCamera::default().sized(64, 48);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        assert_eq!(fake.starts(), 1);
        assert_eq!(host.status(), &CameraStatus::Starting);
        assert!(host.tick(&ctx).is_none());
        assert!(host.status().is_live(), "{:?}", host.status());
        assert_eq!(host.state(), CameraState::Live);
        let frame = host.frame().expect("first frame");
        assert_eq!((frame.width, frame.height), (64, 48));
        assert_eq!(frame.rgba.len(), 64 * 48 * 4);
        assert!(host.texture().is_some());
    }

    #[test]
    fn a_failed_session_leaves_the_preview_off_for_a_fresh_retry() {
        let fake = FakeCamera::default().sized(64, 48);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        assert!(host.status().is_live());
        fake.fail(CameraError::Lost);
        host.tick(&ctx);
        assert!(matches!(host.status(), CameraStatus::Failed(_)), "{:?}", host.status());
        assert!(!host.preview_on(), "a terminal failure leaves the toggle off");
        host.toggle_preview();
        assert!(host.preview_on(), "the next click starts a fresh attempt");
        assert_eq!(fake.starts(), 2, "the session restarts");
    }

    #[test]
    fn the_channel_is_bounded_and_the_host_shows_the_newest_delivered_frame() {
        let fake = FakeCamera::default().sized(8, 8).frames_on_start(0);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        // Ten frames, two buffered slots: the burst cannot grow the backlog.
        for _ in 0..10 {
            fake.push_frame();
        }
        host.tick(&ctx);
        let shown = host.frame().expect("a frame");
        assert_eq!(shown.seq, 1, "only the first two frames fit; the newest buffered is seq 1");
        // Draining makes room for the next two.
        fake.push_frame();
        fake.push_frame();
        host.tick(&ctx);
        assert_eq!(host.frame().expect("a frame").seq, 11);
    }

    #[test]
    fn start_keeps_the_whole_initial_burst() {
        // `Opened`, one queued event and three configured frames: all five must arrive, not just
        // the two a fixed capacity-2 channel would hold.
        use deckcraft_media::camera::{CameraEvent, CameraRequest};
        let fake = FakeCamera::default().frames_on_start(3);
        fake.queue(CameraEvent::Closed);
        let mut fake = fake;
        let session = fake.start(&CameraRequest::default()).expect("start");
        let mut events = vec![];
        while let Ok(e) = session.events.try_recv() {
            events.push(e);
        }
        assert_eq!(events.len(), 5, "Opened + queued + 3 frames: {events:?}");
        assert!(matches!(events[0], CameraEvent::Opened(_)));
        assert!(matches!(events[1], CameraEvent::Closed));
        assert_eq!(events.iter().filter(|e| matches!(e, CameraEvent::Frame(_))).count(), 3);
    }

    #[test]
    fn turning_the_preview_off_stops_the_session_and_forgets_the_frame() {
        let fake = FakeCamera::default();
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        assert!(host.frame().is_some());
        host.set_preview(false);
        assert_eq!(fake.stops(), 1);
        assert_eq!(host.status(), &CameraStatus::Off);
        assert!(host.frame().is_none());
        assert!(host.texture().is_none());
    }

    #[test]
    fn a_denied_start_reports_the_reason_and_a_retry_can_succeed() {
        let fake = FakeCamera::default().fail_start(CameraError::PermissionDenied);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        assert_eq!(host.status(), &CameraStatus::Failed(CameraError::PermissionDenied));
        assert_eq!(host.state(), CameraState::Denied);
        let notice = host.tick(&ctx).expect("a notice");
        assert!(notice.contains("denied"), "{notice}");
        // Off and on asks again, which is what the user does after fixing the setting.
        host.set_preview(false);
        host.set_preview(true);
        assert_eq!(fake.starts(), 2);
        host.tick(&ctx);
        assert!(host.status().is_live(), "{:?}", host.status());
    }

    #[test]
    fn a_failure_mid_stream_ends_the_session_and_keeps_the_reason() {
        let fake = FakeCamera::default();
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        fake.fail(CameraError::InUse);
        let notice = host.tick(&ctx).expect("a notice");
        assert!(notice.contains("using the camera"), "{notice}");
        assert_eq!(host.status(), &CameraStatus::Failed(CameraError::InUse));
        assert!(host.frame().is_none());
        // No restart from the drain itself.
        assert_eq!(fake.starts(), 1);
    }

    #[test]
    fn a_clean_close_returns_to_off() {
        let fake = FakeCamera::default();
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        fake.finish();
        assert!(host.tick(&ctx).is_none());
        assert_eq!(host.status(), &CameraStatus::Off);
        assert!(host.frame().is_none());
        assert!(!host.preview_on(), "a clean close leaves the toggle off");
        // The next click starts a fresh attempt from the off state.
        host.toggle_preview();
        assert!(host.preview_on(), "the next click starts a fresh attempt");
        assert_eq!(fake.starts(), 2, "the session reopens");
    }

    #[test]
    fn without_a_backend_the_toggle_reports_unsupported() {
        let ctx = egui::Context::default();
        let mut host = CameraHost::new(None);
        assert!(!host.available());
        host.set_preview(true);
        assert_eq!(host.status(), &CameraStatus::Failed(CameraError::Unsupported));
        assert!(host.tick(&ctx).expect("notice").contains("not available"));
        assert!(host.texture().is_none());
    }

    #[test]
    fn choosing_another_device_restarts_a_running_session() {
        let fake = FakeCamera::default().frames_on_start(0);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        host.set_device(Some("other-camera".into()));
        assert_eq!(host.device().map(String::as_str), Some("other-camera"));
        assert_eq!(fake.starts(), 2);
        assert_eq!(fake.stops(), 1);
        // The same device again changes nothing.
        host.set_device(Some("other-camera".into()));
        assert_eq!(fake.starts(), 2);
    }

    #[test]
    fn a_show_with_a_cameo_wants_the_camera_and_ending_it_does_not() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1);
        assert!(!host.preview_on());
        host.set_show(None, None);
        assert_eq!(fake.stops(), 1);
    }

    #[test]
    fn a_show_camera_failure_blocks_unchanged_retries_until_the_content_changes() {
        let ctx = egui::Context::default();
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1);
        host.tick(&ctx);
        fake.fail(CameraError::Lost);
        host.tick(&ctx);
        assert!(matches!(host.status(), CameraStatus::Failed(_)));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1, "an unchanged slide does not retry a failed open every pass");
        session.execute("insert.cameo", &serde_json::json!({})).expect("second cameo");
        let changed = session.active().expect("document").doc.clone();
        host.set_show(Some((1, 0)), Some(changed.as_ref()));
        assert_eq!(fake.starts(), 2, "inserting another live Cameo changes the key and retries");
    }

    #[test]
    fn a_successful_explicit_retry_restores_show_demand() {
        let ctx = egui::Context::default();
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1);
        host.tick(&ctx);
        fake.fail(CameraError::Lost);
        host.tick(&ctx);
        host.toggle_preview();
        assert_eq!(fake.starts(), 2, "an explicit preview retry opens a fresh session");
        host.tick(&ctx);
        assert!(host.status().is_live(), "{:?}", host.status());
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        host.toggle_preview();
        assert!(!host.preview_on());
        assert_eq!(fake.stops(), 0, "show capture survives turning the preview off after recovery");
    }

    #[test]
    fn an_explicit_retry_that_fails_before_show_demand_returns_is_relatched() {
        let ctx = egui::Context::default();
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        host.tick(&ctx);
        fake.fail(CameraError::Lost);
        host.tick(&ctx);
        fake.queue(CameraEvent::Failed(CameraError::Lost));
        host.toggle_preview();
        host.tick(&ctx);
        assert!(matches!(host.status(), CameraStatus::Failed(_)), "{:?}", host.status());
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 2, "the failed explicit retry blocks the unchanged show key");
    }

    #[test]
    fn a_show_start_error_is_recorded_so_the_same_key_is_not_retried() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default().fail_start(CameraError::PermissionDenied);
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1);
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1, "a failed show start is not retried every pass");
        assert!(matches!(host.status(), CameraStatus::Failed(CameraError::PermissionDenied)));
    }

    #[test]
    fn a_show_without_a_cameo_never_opens_the_camera() {
        let session = deckcraft_engine::Session::with_new();
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 0);
        assert_eq!(host.status(), &CameraStatus::Off);
    }

    #[test]
    fn a_cameo_on_only_a_hidden_slide_never_opens_the_camera() {
        // Normal show navigation skips hidden slides, so their Cameos never reach the screen:
        // starting a show must not open the camera for them (no indicator, no permission sheet).
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        session.execute("slide.hide", &serde_json::json!({})).expect("hide the only slide");
        let doc = session.active().expect("document").doc.clone();
        assert!(doc.slides[0].hidden, "the slide is hidden");
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 0, "the camera stays closed on a hidden slide's Cameo");
        assert_eq!(host.status(), &CameraStatus::Off);
    }

    #[test]
    fn jumping_to_a_hidden_slide_does_not_open_the_camera() {
        // An explicit jump can land on a hidden slide; only that slide's Cameos count, so the
        // camera stays closed there and opens again when the show returns to a shown slide.
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &serde_json::json!({})).expect("second slide");
        session.execute("slide.go", &serde_json::json!({"index": 1})).expect("go to the second slide");
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo on the shown slide");
        session.execute("slide.go", &serde_json::json!({"index": 0})).expect("back to the first slide");
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo on the hidden slide");
        session.execute("slide.hide", &serde_json::json!({"index": 0})).expect("hide the first slide");
        let doc = session.active().expect("document").doc.clone();
        assert!(doc.slides[0].hidden && !doc.slides[1].hidden, "only the first slide is hidden");
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 1)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1, "the shown slide's Cameo opens the camera");
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.stops(), 1, "jumping to the hidden slide closes it again");
        assert_eq!(host.status(), &CameraStatus::Off);
        host.set_show(Some((1, 1)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 2, "returning to the shown slide reopens it");
    }

    #[test]
    fn the_cover_crop_never_stretches_the_frame() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let uv = cover_uv(rect, [1280, 720]);
        assert!((uv.width() - 720.0 / 1280.0).abs() < 1e-5);
        assert_eq!(uv.height(), 1.0);
        let portrait = cover_uv(rect, [480, 640]);
        assert_eq!(portrait.width(), 1.0);
        assert!((portrait.height() - 480.0 / 640.0).abs() < 1e-5);
    }

    /// The live frame is a layer over the slide texture, so it must follow the animation itself:
    /// hidden media, an animation-hidden shape and a zero fade paint nothing, and a fade tints both
    /// the frame and its backing.
    #[test]
    fn only_a_visible_cameo_paints_its_live_frame() {
        let id = ShapeId(7);
        let shown = ShapeState::default();
        assert_eq!(live_opacity(&[], id, &shown), Some(1.0));
        assert_eq!(live_opacity(&[id], id, &shown), None, "media hidden until it plays");
        assert_eq!(live_opacity(&[], id, &ShapeState { visible: false, ..shown.clone() }), None, "before the entrance");
        assert_eq!(live_opacity(&[], id, &ShapeState { opacity: 0.0, ..shown.clone() }), None, "faded out");
        let fading = ShapeState { opacity: 0.4, ..shown };
        assert_eq!(live_opacity(&[], id, &fading), Some(0.4));
    }

    /// An entrance that moves and turns the Cameo moves and turns its frame with it. The offset
    /// is slide space: callers add it after the shape transform (renderer order), and a flipped
    /// Cameo must not mirror it.
    #[test]
    fn an_animated_cameo_paints_its_frame_moved_and_turned() {
        let st = ShapeState { scale: (2.0, 2.0), rotate: 90.0, offset: deckcraft_geom::Vec2::new(5.0, -3.0), ..Default::default() };
        let centre = Point::new(50.0, 50.0);
        // The helper turns shape-local points only; the slide-space offset lands afterwards.
        let turned = animated(Point::new(51.0, 50.0), centre, &st);
        // Scaled to two units right, turned a quarter turn (y is down, so it goes down the
        // slide): (50, 52) — the frame arrives turned, not just faded.
        assert!((turned.x - 50.0).abs() < 1e-9 && (turned.y - 52.0).abs() < 1e-9, "({}, {})", turned.x, turned.y);
        let moved = turned + st.offset;
        assert!((moved.x - 55.0).abs() < 1e-9 && (moved.y - 49.0).abs() < 1e-9, "({}, {})", moved.x, moved.y);
        let none = ShapeState::default();
        assert_eq!(animated(Point::new(51.0, 50.0), centre, &none), Point::new(51.0, 50.0));
    }

    /// A horizontally flipped Cameo with a rotation animation spins the same way as the slide
    /// renderer: the animation applies first in shape-local space, then the shape's own flips
    /// and rotation (`parent * translate(offset) * shape * around` in `renderer.rs`).
    #[test]
    fn a_flipped_cameo_spins_with_the_slide_renderer() {
        use deckcraft_geom::Affine;
        let mut x = Xfrm::new(10.0, 20.0, 100.0, 60.0);
        x.flip_h = true;
        let st = ShapeState { rotate: 90.0, ..Default::default() };
        // Shape-local point one unit below the shape's centre (off the flip's mirror axis, so
        // mirroring visibly changes the spun position); the animation turns points about the
        // shape's own centre, in shape space.
        let local = Point::new(50.0, 31.0);
        let shape_centre = Point::new(x.w / 2.0, x.h / 2.0);
        // The live frame: animation first (shape-local), then the Cameo's own transform.
        let frame = x.affine() * animated(local, shape_centre, &st);
        // The slide renderer: `translate(offset) * shape * around`, with no offset here.
        let a = st.rotate.to_radians();
        let around = Affine::translate(shape_centre.to_vec2()) * Affine::rotate(a) * Affine::translate(-shape_centre.to_vec2());
        let slide = x.affine() * around * local;
        assert!(
            (frame.x - slide.x).abs() < 1e-9 && (frame.y - slide.y).abs() < 1e-9,
            "frame ({}, {}) vs slide ({}, {})",
            frame.x,
            frame.y,
            slide.x,
            slide.y
        );
        // And the flip really matters: without mirroring, the spin would go the other way.
        let mut plain = x;
        plain.flip_h = false;
        let unflipped = plain.affine() * animated(local, shape_centre, &st);
        assert!((frame.x - unflipped.x).abs() > 1.0, "the flip must change the spun position");
    }

    /// The Cameo's box appears once in the ids the show's overlay is built from, so shapes stacked
    /// above it are drawn over the live frame.
    #[test]
    fn the_cameo_ids_of_a_slide_are_its_cameos() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let ids = cameo_ids(&doc, 0);
        assert_eq!(ids.len(), 1);
        let shape = doc.slides[0].shape(ids[0]).expect("the Cameo");
        assert!(shape.is_cameo());
        assert!(cameo_ids(&doc, 9).is_empty(), "a slide that does not exist has no Cameos");
    }

    /// A Cameo the Selection pane hides paints no live frame: neither the hidden Cameo itself
    /// nor one inside a hidden group reaches the editor overlay or the show's `cameo_ids`.
    #[test]
    fn hidden_cameos_leave_the_live_overlay() {
        use deckcraft_model::ShapeKind;
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document");
        let id = doc.selected_shapes().first().map(|s| s.id).expect("a selected Cameo");
        session.execute("shape.visible", &serde_json::json!({"id": id.0, "visible": false})).expect("hide");
        let doc = session.active().expect("document").doc.clone();
        assert!(cameo_boxes(&doc.slides[0].shapes).is_empty(), "a hidden Cameo paints no frame");
        assert!(cameo_ids(&doc, 0).is_empty());
        // A Cameo inside a hidden group stays hidden too: the renderer draws nothing below a
        // hidden shape, so the overlay must not paint a frame there either.
        let mut grouped = (*doc.slides[0].shapes.iter().find(|s| s.id == id).expect("the Cameo")).clone();
        grouped.hidden = false;
        let group = Shape {
            id: ShapeId(900),
            name: "group".into(),
            xfrm: grouped.xfrm,
            kind: ShapeKind::Group { children: vec![grouped], child: deckcraft_geom::Xfrm::default() },
            geom: deckcraft_model::Geom::preset("rect"),
            hidden: true,
            ..Shape::default()
        };
        assert!(cameo_boxes(std::slice::from_ref(&group)).is_empty(), "a Cameo in a hidden group paints no frame");
    }

    #[test]
    fn injected_ui_cannot_enable_live_camera_preview() {
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), services);
        app.injected_active = true;
        app.set_camera_preview(true);
        assert!(!app.camera_preview_on(), "an injected UI action cannot open the live preview");
        app.injected_active = false;
        app.set_camera_preview(true);
        assert!(app.camera_preview_on(), "a local activation can open the live preview");
    }

    /// Entering and leaving text edit on different text shapes must not keep one full-slide
    /// overlay texture per visited target: the cache evicts variants for any other text target.
    #[test]
    fn text_edit_targets_do_not_accumulate_overlay_textures() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let a = session
            .execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 120.0, 120.0], "text": "A"}))
            .expect("first text shape");
        let a = ShapeId(a["id"].as_u64().unwrap() as u32);
        let b = session
            .execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [300.0, 0.0, 120.0, 120.0], "text": "B"}))
            .expect("second text shape");
        let b = ShapeId(b["id"].as_u64().unwrap() as u32);
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        let base = h.state().camera.over.len();
        assert_eq!(base, 1, "one overlay slice for the shapes above the live frame");
        for target in [a, b] {
            h.state_mut().run("text.edit", serde_json::json!({"id": target.0})).expect("enter text edit");
            h.run_steps(3);
            h.state_mut().run("text.exit", serde_json::json!({})).expect("leave text edit");
            h.run_steps(3);
        }
        assert_eq!(h.state().camera.over.len(), base, "text edit targets must not accumulate overlay textures");
    }

    /// A shape stacked above a Cameo stays visible while the editor preview is on: the canvas
    /// repaints everything above the live frame into the camera overlay (`over`). With nothing
    /// above the Cameo no overlay is needed.
    #[test]
    fn shapes_above_a_cameo_repaint_over_the_preview() {
        fn harness_with(above: bool) -> egui_kittest::Harness<'static, SlideApp> {
            let mut session = deckcraft_engine::Session::with_new();
            session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
            if above {
                session
                    .execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 200.0, 200.0]}))
                    .expect("a shape above the Cameo");
            }
            let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
            let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
            h.state_mut().camera.set_preview(true);
            h.run_steps(5);
            h
        }
        let h = harness_with(true);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        assert!(!h.state().camera.over.is_empty(), "shapes above the Cameo get an overlay");
        let h = harness_with(false);
        assert!(h.state().camera.over.is_empty(), "nothing above the Cameo: no overlay");
    }

    /// A Cameo nested in a group keeps the editor's stack order: a sibling above it inside the
    /// same group, like a shape above the group, is repainted over the live frame instead of
    /// being covered by it.
    #[test]
    fn a_grouped_cameo_keeps_shapes_above_it_over_the_preview() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let buddy = session
            .execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [100.0, 100.0, 200.0, 200.0]}))
            .expect("an overlapping sibling above the Cameo");
        let buddy = deckcraft_model::ShapeId(buddy["id"].as_u64().unwrap() as u32);
        let doc = session.active().unwrap().doc.clone();
        let ids: Vec<u32> = doc.slides[0].shapes.iter().map(|s| s.id.0).collect();
        session.execute("arrange.group", &serde_json::json!({"ids": ids})).expect("group");
        session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 200.0, 200.0]})).expect("a shape above the group");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        assert!(!h.state().camera.over.is_empty(), "shapes above the grouped Cameo get an overlay");
        let doc = h.state().session.active().unwrap().doc.clone();
        let cameo = cameo_ids(&doc, 0);
        let skip = crate::show::render::overlay_skip(&doc, 0, &cameo, cameo[0]).expect("the sibling above needs an overlay");
        assert!(skip.contains(&cameo[0]), "the live child is left to the camera layer");
        assert!(!skip.contains(&buddy), "the overlapping sibling inside the group paints over the frame");
    }

    /// A turned Cameo inside a non-uniformly scaled group keeps the group chain's shear: the
    /// live painter places it through the composed affine, not through a flattened box that
    /// cannot hold it.
    #[test]
    fn a_grouped_turned_cameo_keeps_the_composed_affine() {
        use deckcraft_model::ShapeKind;
        let (mut shape, _) = cameo("rect");
        let child_x = Xfrm { x: 20.0, y: 20.0, w: 100.0, h: 100.0, rot: 45.0, ..Default::default() };
        shape.xfrm = Some(child_x);
        let child = Xfrm::new(0.0, 0.0, 100.0, 100.0);
        let group_x = Xfrm::new(0.0, 0.0, 200.0, 100.0);
        let group = Shape {
            id: ShapeId(901),
            xfrm: Some(group_x),
            kind: ShapeKind::Group { children: vec![shape.clone()], child },
            geom: deckcraft_model::Geom::preset("rect"),
            ..Shape::default()
        };
        let placed = cameo_boxes(std::slice::from_ref(&group));
        assert_eq!(placed.len(), 1, "the grouped Cameo is a live layer");
        assert_eq!(placed[0].1.local, (100.0, 100.0), "its own local box, not the group's");
        let rect = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
        let composed = deckcraft_geom::group_child_affine(&group_x, rect) * child_x.affine();
        let probe = Point::new(50.0, 90.0);
        let want = composed * probe;
        let got = placed[0].1.affine * probe;
        assert!(
            (got.x - want.x).abs() < 1e-9 && (got.y - want.y).abs() < 1e-9,
            "live placement ({}, {}) vs the renderer's ({}, {})",
            got.x,
            got.y,
            want.x,
            want.y
        );
        // The flattened box the live painter used before cannot hold the shear.
        let flat = deckcraft_engine::cmd::arrange::child_to_parent(&group_x, &child, &child_x);
        let old = flat.affine() * probe;
        assert!((old.x - got.x).abs() > 1.0 || (old.y - got.y).abs() > 1.0, "the flattened box keeps the shear: ({}, {})", old.x, old.y);
    }

    /// A grouped Cameo's outline is built at its effective stretched size, matching the poster
    /// renderer and recorded playback, instead of building local-size geometry and stretching the
    /// rounded corners into ellipses.
    #[test]
    fn a_grouped_cameo_outline_is_built_at_its_effective_size() {
        use deckcraft_model::ShapeKind;
        let (mut shape, _) = cameo("roundRect");
        shape.xfrm = Some(Xfrm::new(0.0, 0.0, 100.0, 100.0));
        let child = Xfrm::new(0.0, 0.0, 100.0, 100.0);
        let group_x = Xfrm::new(0.0, 0.0, 400.0, 100.0);
        let group = Shape {
            id: ShapeId(902),
            xfrm: Some(group_x),
            kind: ShapeKind::Group { children: vec![shape.clone()], child },
            geom: deckcraft_model::Geom::preset("rect"),
            ..Shape::default()
        };
        let placed = cameo_boxes(std::slice::from_ref(&group));
        assert_eq!(placed.len(), 1, "the grouped Cameo is a live layer");
        assert!(placed[0].1.grouped, "the Cameo is inside a group");
        assert_eq!(placed[0].1.local, (100.0, 100.0), "its own local box");
        let state = ShapeState::default();
        let (gw, gh, back) = live_cameo_geometry(&placed[0].1, &state);
        assert!((gw - 400.0).abs() < 1e-9 && (gh - 100.0).abs() < 1e-9, "effective size is the stretched box: {gw}x{gh}");
        let p = back * Point::new(200.0, 50.0);
        assert!((p.x - 50.0).abs() < 1e-9 && (p.y - 50.0).abs() < 1e-9, "the back affine maps effective geometry to local space");
        let fills = cameo_fills(&shape, gw, gh);
        let points: Vec<Point> = fills.iter().flat_map(|f| f.contours.iter().flatten().copied()).collect();
        assert!(
            points.iter().any(|p| p.x > 0.0 && p.x < 12.0 && p.y > 0.0 && p.y < 12.0 && (p.x - p.y).abs() < 1.0),
            "the effective outline keeps a round corner arc instead of an ellipse stretched 4:1"
        );
        // A top-level Cameo keeps its local-size geometry.
        let (mut single, x) = cameo("roundRect");
        single.xfrm = Some(x);
        let placed = cameo_boxes(std::slice::from_ref(&single));
        assert!(!placed[0].1.grouped);
        let (gw, gh, back) = live_cameo_geometry(&placed[0].1, &state);
        assert_eq!((gw, gh), (x.w, x.h), "an ungrouped Cameo keeps its local outline");
        let probe = back * Point::new(3.0, 4.0);
        assert!((probe.x - 3.0).abs() < 1e-9 && (probe.y - 4.0).abs() < 1e-9, "an ungrouped Cameo keeps the identity back map");
    }

    /// A recorded Cameo plays its clip in the picture frame; it is not a live camera layer, so
    /// the camera preview never paints over the recording.
    #[test]
    fn a_recorded_cameo_is_not_a_live_camera_layer() {
        let (mut shape, _) = cameo("ellipse");
        assert_eq!(cameo_boxes(std::slice::from_ref(&shape)).len(), 1, "a live Cameo is a camera layer");
        shape.cameo.as_mut().expect("cameo").recorded = Some(deckcraft_model::MediaId(1));
        assert!(cameo_boxes(std::slice::from_ref(&shape)).is_empty(), "a recorded Cameo is not a live camera layer");
    }

    /// Turning the preview off keeps the cached overlays so a playing video above a static shape
    /// does not re-render and re-upload its overlay on every pass.
    #[test]
    fn turning_the_preview_off_keeps_cached_overlays() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 200.0, 200.0]})).expect("a shape above the Cameo");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        let cached: Vec<egui::TextureId> = h.state().camera.over.iter().map(|o| o.6.id()).collect();
        assert!(!cached.is_empty(), "a shape above the Cameo gets an overlay");
        h.state_mut().camera.set_preview(false);
        h.run_steps(5);
        let kept: Vec<egui::TextureId> = h.state().camera.over.iter().map(|o| o.6.id()).collect();
        assert_eq!(kept, cached, "the cached overlays stay when the preview is off");
    }

    /// Starting (or ending) a text edit above a Cameo refreshes the camera overlay in the same
    /// session: toggling the edit changes the cache key, so stale text cannot double under the
    /// live edit.
    #[test]
    fn editing_above_a_cameo_refreshes_the_preview_overlay() {
        use deckcraft_engine::TextSel;
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let above = session
            .execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 200.0, 200.0]}))
            .expect("a shape above the Cameo");
        let above = deckcraft_model::ShapeId(above["id"].as_u64().unwrap() as u32);
        session.execute("text.set", &serde_json::json!({"id": above.0, "text": "over the Cameo"})).expect("text above the Cameo");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(!h.state().camera.over.is_empty(), "a shape above the Cameo gets an overlay");
        assert!(h.state().camera.over.iter().all(|o| o.5.is_none()), "no edit in the cache key yet");
        // Start editing the shape above the Cameo: the overlay must refresh for the edit.
        h.state_mut().session.active_mut().expect("document").selection.text = Some(TextSel { shape: above, ..Default::default() });
        h.run_steps(5);
        assert!(h.state().camera.over.iter().any(|o| o.5.is_some()), "editing above the Cameo gets its own overlay");
        // End the edit again: the unedited slice is used again.
        h.state_mut().session.active_mut().expect("document").selection.text = None;
        h.run_steps(5);
        assert!(h.state().camera.over.iter().any(|o| o.5.is_none()), "ending the edit restores the unedited overlay");
    }

    /// A Cameo with Camera Shape `geom`, and its box, from the command that inserts one.
    fn cameo(geom: &str) -> (Shape, Xfrm) {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document");
        let mut shape = doc.selected_shapes().first().map(|s| (*s).clone()).expect("a selected Cameo");
        shape.geom = deckcraft_model::Geom::preset(geom);
        let x = shape.xfrm.expect("the Cameo has a box");
        (shape, x)
    }

    /// Shape-local points transformed by the Cameo's own box, as paint call sites do: with the
    /// mesh callback owning only placement, the transform lives here.
    fn placed(x: Xfrm) -> impl Fn(Point) -> Pos2 {
        move |p: Point| {
            let q = x.affine() * p;
            pos2(q.x as f32, q.y as f32)
        }
    }

    #[test]
    fn the_frame_is_masked_to_the_cameo_shape() {
        // The Cameo is an ellipse by default: no painted vertex may reach the box's corners.
        let (shape, x) = cameo("ellipse");
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!mesh.indices.is_empty(), "the ellipse is painted");
        let inv = x.affine().inverse();
        let (cx, cy) = (x.w / 2.0, x.h / 2.0);
        for v in &mesh.vertices {
            let p = inv * Point::new(v.pos.x as f64, v.pos.y as f64);
            let e = ((p.x - cx) / cx).powi(2) + ((p.y - cy) / cy).powi(2);
            assert!(e <= 1.001, "a vertex at ({}, {}) falls outside the ellipse ({e})", p.x, p.y);
            assert!((0.0..=1.0).contains(&v.uv.x) && (0.0..=1.0).contains(&v.uv.y), "uv {:?} leaves the frame", v.uv);
        }
    }

    #[test]
    fn a_rectangular_camera_shape_still_fills_its_box() {
        let (shape, x) = cameo("rect");
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        for (dx, dy) in [(0.0, 0.0), (x.w, 0.0), (x.w, x.h), (0.0, x.h)] {
            let (px, py) = (x.x + dx, x.y + dy);
            let painted = mesh.vertices.iter().any(|v| (v.pos.x as f64 - px).abs() < 0.01 && (v.pos.y as f64 - py).abs() < 0.01);
            assert!(painted, "the corner ({px}, {py}) is not painted");
        }
    }

    #[test]
    fn a_cropped_cameo_shows_its_crop_selection() {
        // Crop 50% off the left: the box's left edge must sample half a frame further right than
        // the uncropped mesh (which centre-crops the 640x480 frame into the wide box).
        let (shape, x) = cameo("rect");
        let polys = cameo_fills(&shape, x.w, x.h);
        let plain = cameo_mesh(&polys, (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        let cropped = cameo_mesh(&polys, (x.w, x.h), [0.5, 0.0, 0.0, 0.0], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        let at_left =
            |m: &Mesh, x0: f64| m.vertices.iter().filter(|v| (v.pos.x as f64 - x0).abs() < 0.01).map(|v| v.uv.x).fold(f32::INFINITY, f32::min);
        let (u_plain, u_cropped) = (at_left(&plain, x.x), at_left(&cropped, x.x));
        assert!(u_plain.is_finite() && u_cropped.is_finite(), "both meshes paint the left edge");
        // 50% off the left starts at half the source (the whole frame, not a zoom in the cover window).
        assert!((u_cropped - 0.5).abs() < 0.01, "crop starts at half the frame (u={u_cropped})");
        assert!(u_cropped - u_plain > 0.05, "crop shifts the sample right (plain u={u_plain}, cropped u={u_cropped})");
    }

    #[test]
    fn a_concave_camera_shape_is_filled_by_its_own_triangles() {
        // Star reachable from Camera Shape: an ear-clipped fill, not a fan that spans the notches.
        let (shape, x) = cameo("star5");
        let fills = cameo_fills(&shape, x.w, x.h);
        assert_eq!(fills.len(), 1, "one filled outline");
        assert_eq!(fills[0].contours.len(), 1, "one contour");
        let mesh = cameo_mesh(&fills, (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!mesh.indices.is_empty(), "the star is painted");
        let inv = x.affine().inverse();
        for t in mesh.indices.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize].pos);
            let centroid = inv * Point::new(((a.x + b.x + c.x) / 3.0) as f64, ((a.y + b.y + c.y) / 3.0) as f64);
            assert!(inside_polygon(&fills[0].contours[0], centroid), "a triangle at ({}, {}) fills a notch", centroid.x, centroid.y);
        }
    }

    /// A preset whose opening is an even-odd hole (Donut) keeps that hole in both meshes: the
    /// centre of the shape stays unpainted, as the ordinary slide leaves it.
    #[test]
    fn a_donut_camera_shape_keeps_its_hole() {
        let (shape, x) = cameo("donut");
        let fills = cameo_fills(&shape, x.w, x.h);
        assert!(fills.iter().any(|f| f.even_odd), "the donut's opening is even-odd");
        let mesh = cameo_mesh(&fills, (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!mesh.is_empty(), "the ring is painted");
        let centre = placed(x)(Point::new(x.w / 2.0, x.h / 2.0));
        let covers = |tri: [u32; 3]| {
            let [a, b, c] = tri.map(|i| mesh.vertices[i as usize].pos);
            point_in_triangle(centre, a, b, c)
        };
        for tri in mesh.indices.as_chunks::<3>().0 {
            assert!(!covers([tri[0], tri[1], tri[2]]), "a triangle at {tri:?} fills the donut's opening");
        }
    }

    /// The reviewer's counterexample: an outer square with a small even-odd opening. A large outer
    /// triangle whose centroid lies in the ring must still be cut where it crosses the opening.
    #[test]
    fn an_even_odd_opening_is_cut_out_of_the_outer_triangles() {
        let outer = vec![Point::new(0.0, 0.0), Point::new(12.0, 0.0), Point::new(12.0, 12.0), Point::new(0.0, 12.0)];
        let hole = vec![Point::new(5.0, 5.0), Point::new(7.0, 5.0), Point::new(7.0, 7.0), Point::new(5.0, 7.0)];
        let fills = vec![CameoFill { contours: vec![outer, hole], even_odd: true }];
        let (_, mut x) = cameo("rect");
        x.w = 12.0;
        x.h = 12.0;
        let mesh = cameo_mesh(&fills, (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!mesh.is_empty(), "the ring is painted");
        let centre = placed(x)(Point::new(6.0, 6.0));
        let covers = |tri: [u32; 3]| {
            let [a, b, c] = tri.map(|i| mesh.vertices[i as usize].pos);
            point_in_triangle(centre, a, b, c)
        };
        for tri in mesh.indices.as_chunks::<3>().0 {
            assert!(!covers([tri[0], tri[1], tri[2]]), "a triangle at {tri:?} fills the opening");
        }
    }

    fn point_in_triangle(p: Pos2, a: Pos2, b: Pos2, c: Pos2) -> bool {
        let sign = |p1: Pos2, p2: Pos2, p3: Pos2| (p1.x - p3.x) * (p2.y - p3.y) - (p2.x - p3.x) * (p1.y - p3.y);
        let (d1, d2, d3) = (sign(p, a, b), sign(p, b, c), sign(p, c, a));
        let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(neg && pos)
    }

    /// Even-odd containment for a simple polygon (test helper).
    fn inside_polygon(pts: &[Point], p: Point) -> bool {
        let n = pts.len();
        let mut inside = false;
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                inside = !inside;
            }
        }
        inside
    }

    #[test]
    fn a_rotated_cameo_paints_its_frame_rotated() {
        let (shape, mut x) = cameo("rect");
        x.w = 200.0;
        x.h = 100.0;
        let flat = cameo_mesh(&cameo_fills(&shape, x.w, x.h), (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        x.rot = 45.0;
        let turned =
            cameo_mesh(&cameo_fills(&shape, x.w, x.h), (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        let inv = x.affine().inverse();
        for v in &turned.vertices {
            let p = inv * Point::new(v.pos.x as f64, v.pos.y as f64);
            // The vertices round-trip through `f32` screen positions, hence the 0.01 pt slack.
            assert!((-0.01..=x.w + 0.01).contains(&p.x) && (-0.01..=x.h + 0.01).contains(&p.y), "({}, {}) is outside the shape's box", p.x, p.y);
        }
        let outside = |v: &egui::epaint::Vertex| {
            let (px, py) = (v.pos.x as f64, v.pos.y as f64);
            px < x.x - 0.01 || px > x.x + x.w + 0.01 || py < x.y - 0.01 || py > x.y + x.h + 0.01
        };
        assert!(!flat.vertices.iter().any(outside), "an upright Cameo stays in its box");
        assert!(turned.vertices.iter().any(outside), "the frame did not turn with the shape");
    }

    /// The mesh callback owns the shape transform exactly once: a translated Cameo paints at
    /// its slide position, not at the origin and not twice-translated.
    #[test]
    fn a_translated_cameo_paints_at_its_slide_position() {
        let (shape, mut x) = cameo("rect");
        x.x = 100.0;
        x.y = 50.0;
        x.w = 200.0;
        x.h = 100.0;
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), (x.w, x.h), [0.0; 4], [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!mesh.vertices.is_empty(), "the Cameo paints");
        for v in &mesh.vertices {
            // Exactly one translation: inside the slide box, and far from the doubly-applied
            // box (which would start at twice the offset).
            assert!((x.x..=x.x + x.w).contains(&(v.pos.x as f64)), "x={} is outside the Cameo box", v.pos.x);
            assert!((x.y..=x.y + x.h).contains(&(v.pos.y as f64)), "y={} is outside the Cameo box", v.pos.y);
        }
        let at_origin = mesh.vertices.iter().any(|v| v.pos.x < 1.0 && v.pos.y < 1.0);
        assert!(!at_origin, "no vertex leaks to the origin: the transform applied once");
    }

    /// A soft-edged Cameo paints the mask once over the completed camera image: an opaque frame
    /// needs only the textured mesh, while a frame with transparency keeps its dark backing.
    #[test]
    fn a_soft_edged_opaque_camera_frame_paints_one_layer() {
        let fake = FakeCamera::default().sized(64, 48);
        let ctx = egui::Context::default();
        let mut host = started(&fake);
        host.tick(&ctx);
        let texture = host.texture().expect("the shared frame").clone();
        assert!(host.frame_opaque(), "the capture frame is opaque");
        let shape = Shape {
            id: ShapeId(1),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Picture { fill: deckcraft_model::style::PictureFill::default() },
            geom: deckcraft_model::Geom::preset("rect"),
            effects: Some(deckcraft_model::Effects { soft_edge: Some(10.0), ..Default::default() }),
            ..Default::default()
        };
        let to_screen = |p: Point| pos2(p.x as f32, p.y as f32);
        let opaque = cameo_shapes(&texture, &shape, (100.0, 100.0), 1.0, None, (100.0, 100.0, Affine::IDENTITY), true, &to_screen);
        assert_eq!(opaque.len(), 1, "the opaque frame paints the camera mesh alone");
        let translucent = cameo_shapes(&texture, &shape, (100.0, 100.0), 1.0, None, (100.0, 100.0, Affine::IDENTITY), false, &to_screen);
        assert_eq!(translucent.len(), 2, "a frame with transparency keeps its dark backing");
    }
}
