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
use deckcraft_geom::{Point, Xfrm};
use deckcraft_media::camera::{
    CameraDesc, CameraError, CameraEvent, CameraFormat, CameraFrame, CameraId, CameraIn, CameraRequest, CameraSession, CameraState, CameraStatus,
};
use deckcraft_model::{Presentation, Shape, ShapeId};
use deckcraft_render::ShapeState;
use egui::{Color32, ColorImage, Mesh, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2};

use crate::SlideApp;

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
    /// The Cameo Preview toggle in the Camera Format tab.
    preview: bool,
    /// The running show's identity and current slide, so a new show — or an explicit jump to a
    /// hidden slide — recomputes whether it has a cameo.
    show_instance: Option<(u64, usize)>,
    /// Identity of the document the show renders; `window.next` can change it without a new show.
    show_doc: usize,
    /// The running show contains at least one cameo, so the camera is live on it.
    show_wants: bool,
    /// The last value of `preview || show_wants` a start/stop acted on.
    wanted: bool,
    /// Editor overlays of the shapes stacked above live frames, one per slice so content between
    /// two live frames paints at its stack position: slide identity, texture size, skipped ids,
    /// grayscale, GIF frames, edited shape, texture, and whether the animation preview moved them.
    #[allow(clippy::type_complexity)]
    over: Vec<(usize, (u32, u32), Vec<ShapeId>, bool, u64, Option<ShapeId>, TextureHandle, bool)>,
    /// Per-Cameo corrected frames, keyed by shape, camera frame sequence and the editor's
    /// grayscale setting.
    adjusted: std::cell::RefCell<Vec<(ShapeId, u64, deckcraft_model::style::PictureAdjust, bool, TextureHandle)>>,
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
            preview: false,
            show_instance: None,
            show_doc: 0,
            show_wants: false,
            wanted: false,
            over: vec![],
            adjusted: std::cell::RefCell::new(vec![]),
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

    /// The fill that carries a Cameo's picture data: the picture shape itself, not a generic
    /// shape fill that an edit may also set.
    fn cameo_picture(shape: &deckcraft_model::Shape) -> Option<&deckcraft_model::style::PictureFill> {
        match &shape.kind {
            deckcraft_model::ShapeKind::Picture { fill } => Some(fill),
            _ => match shape.fill.as_ref() {
                Some(deckcraft_model::style::Fill::Picture(fill)) => Some(fill),
                _ => None,
            },
        }
    }

    /// The picture corrections a Cameo's live texture needs: its stored adjustments with duotone
    /// scheme colours resolved against the slide's colour context, as the static picture path does.
    fn cameo_adjust(shape: &deckcraft_model::Shape, resolve: Option<&deckcraft_model::resolve::Ctx<'_>>) -> deckcraft_model::style::PictureAdjust {
        let adjust = Self::cameo_picture(shape).map(|p| p.adjust.clone()).unwrap_or_default();
        match resolve {
            Some(rctx) => deckcraft_render::resolved_adjust(&adjust, rctx, None),
            None => adjust,
        }
    }

    /// The frame texture for one Cameo, with its own picture corrections applied. Shared
    /// frames reuse the uncorrected texture; corrected ones and the editor's grayscale view are
    /// cached per shape, frame and setting. The slideshow passes `grayscale = false`.
    pub(crate) fn cameo_texture(
        &self,
        shape: &deckcraft_model::Shape,
        resolve: Option<&deckcraft_model::resolve::Ctx<'_>>,
        grayscale: bool,
        ctx: &egui::Context,
    ) -> Option<TextureHandle> {
        let base = self.texture()?.clone();
        let adjust = Self::cameo_adjust(shape, resolve);
        if adjust == deckcraft_model::style::PictureAdjust::default() && !grayscale {
            return Some(base);
        }
        let frame = self.frame.as_ref()?;
        let seq = frame.seq;
        if let Some((_, _, _, _, tex)) =
            self.adjusted.borrow().iter().find(|(id, s, a, gray, _)| *id == shape.id && *s == seq && *a == adjust && *gray == grayscale)
        {
            return Some(tex.clone());
        }
        let rgba = if adjust == deckcraft_model::style::PictureAdjust::default() {
            frame.rgba.to_vec()
        } else {
            deckcraft_render::adjust_rgba(frame.width, frame.height, &frame.rgba, &adjust)
        };
        // View → Grayscale is an editor-only view of the already corrected picture.
        let rgba = if grayscale {
            deckcraft_render::adjust_rgba(
                frame.width,
                frame.height,
                &rgba,
                &deckcraft_model::style::PictureAdjust { grayscale: true, ..Default::default() },
            )
        } else {
            rgba
        };
        let pixels = rgba.as_chunks::<4>().0.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect();
        let image = ColorImage::new([frame.width as usize, frame.height as usize], pixels);
        let tex = crate::textures::upload_editor(ctx, "cameo-adjusted", image);
        let mut cache = self.adjusted.borrow_mut();
        // Textures from an older frame no longer serve any Cameo: evict them globally, while
        // keeping a Cameo rendered from the current frame reusable.
        cache.retain(|(id, s, a, gray, _)| *s == seq && (*id != shape.id || (*a == adjust && *gray == grayscale)));
        cache.push((shape.id, seq, adjust, grayscale, tex.clone()));
        Some(tex)
    }

    /// A sentence for a tooltip or the status bar.
    pub fn status_text(&self) -> String {
        match &self.status {
            CameraStatus::Off if !self.available() => "Camera capture is not available".into(),
            CameraStatus::Off => "Camera preview is off".into(),
            CameraStatus::Starting => "Opening the camera…".into(),
            // Some backends (macOS) echo the requested config instead of the applied rate, so the
            // status must not claim the value is the rate the stream actually runs at.
            CameraStatus::Live(info) => format!("Live camera {}x{} (requested {:.0} fps)", info.width, info.height, info.fps),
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
        if self.show_wants {
            // The running Show owns the device: an editor change must not replace the feed the
            // audience is receiving.
            self.notice = Some("The running show owns the camera; end it to change devices".into());
            return;
        }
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
        if self.show_wants {
            self.notice = Some("The running show owns the camera; end it to change formats".into());
            return;
        }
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
        let doc_key = doc.map(|d| d as *const Presentation as usize).unwrap_or(0);
        if self.show_instance == instance && self.show_doc == doc_key {
            return;
        }
        self.show_instance = instance;
        self.show_doc = doc_key;
        // Without a backend (the web, tests, `DECKCRAFT_NO_CAMERA`) a show that contains a Cameo
        // must not request capture: it would report Unsupported on every Cameo slide. An explicit
        // preview request still reports it, so the toggle stays honest.
        let wants = match (instance, doc) {
            (Some((_, slide)), Some(doc)) => doc.slides.get(slide).is_some_and(|s| {
                !s.hidden && deckcraft_model::resolve::Ctx::for_slide(doc, s).is_some_and(|ctx| !cameo_boxes(&ctx, &s.shapes).is_empty())
            }),
            _ => false,
        };
        self.show_wants = wants && self.source.is_some();
        self.refresh_want();
    }

    /// Drain events and upload the newest frame. Returns a one-shot message for the status bar.
    /// Call once per logic pass; it never blocks.
    pub fn tick(&mut self, ctx: &egui::Context) -> Option<String> {
        let mut ended = false;
        if let Some(session) = self.session.as_ref() {
            loop {
                match session.events.try_recv() {
                    Ok(CameraEvent::Opened(info)) => self.status = CameraStatus::Live(info),
                    Ok(CameraEvent::Frame(frame)) => self.frame = Some(Arc::new(frame)),
                    Ok(CameraEvent::Failed(error)) => {
                        self.notice = Some(error_text(&error));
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
            // A terminal end leaves the preview off, not stranded on: the toggle and its tooltip
            // stay honest, and the next click starts a fresh attempt from the off state.
            self.preview = false;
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
        self.adjusted.borrow_mut().clear();
        self.frame = None;
        self.texture = None;
        self.status = CameraStatus::Starting;
        let Some(source) = self.source.as_mut() else {
            self.status = CameraStatus::Failed(CameraError::Unsupported);
            self.notice = Some(error_text(&CameraError::Unsupported));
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
        self.adjusted.borrow_mut().clear();
    }

    fn upload(&mut self, ctx: &egui::Context, frame: &CameraFrame) {
        let Some(image) = color_image(frame) else { return };
        // A 4K capture exceeds GL's 2048 texture side; shrink it for the preview like every other
        // picture upload. The frame is fitted to the Cameo, so the layout is unchanged.
        let image = crate::textures::shrink_to(image, crate::textures::max_side(ctx));
        self.texture = Some(match self.texture.take() {
            Some((_, mut texture)) => {
                texture.set(image, TextureOptions::LINEAR);
                (frame.seq, texture)
            }
            None => (frame.seq, ctx.load_texture("cameo-preview", image, TextureOptions::LINEAR)),
        });
    }
}

/// A sentence for an error, with the permission fix where the platform has one.
pub fn error_text(error: &CameraError) -> String {
    match error {
        CameraError::NoDevice => "No camera was found. Connect one and turn the preview on again.".into(),
        CameraError::PermissionDenied => format!("Camera access is denied. {}", permission_hint()),
        CameraError::InUse => "Another application is using the camera. Close it and try again.".into(),
        CameraError::UnsupportedFormat => "The camera cannot produce the requested format.".into(),
        CameraError::Lost => "The camera was disconnected. Reconnect it and turn the preview on again.".into(),
        CameraError::Unsupported => "Camera capture is not available on this platform.".into(),
        CameraError::Backend(message) => format!("The camera failed: {message}"),
    }
}

fn permission_hint() -> &'static str {
    if cfg!(target_os = "windows") {
        "In Settings > Privacy & security > Camera, let desktop apps use the camera."
    } else if cfg!(target_os = "macos") {
        "In System Settings > Privacy & Security > Camera, allow DeckCraft."
    } else {
        "Check that your user can open the camera device."
    }
}

/// The frame as an RGBA texture image. `None` for a malformed or empty frame.
fn color_image(frame: &CameraFrame) -> Option<ColorImage> {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let count = width.checked_mul(height)?;
    let bytes = count.checked_mul(4)?;
    if count == 0 || frame.rgba.len() < bytes {
        return None;
    }
    let pixels = frame.rgba[..bytes].as_chunks::<4>().0.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect();
    Some(ColorImage::new([width, height], pixels))
}

/// The live frame of every Cameo on editor slide `slide`, in slide order, in screen space
/// through `view`; the caller interleaves them with video frames by stack position and appends
/// the returned overlay last. Empty while the preview is off or the camera has no frame yet.
pub(crate) fn preview_layers(app: &mut SlideApp, view: &craft::behavior::CanvasView, ctx: &egui::Context) -> Vec<(ShapeId, Vec<egui::Shape>)> {
    if !app.camera.preview_on() {
        app.camera.over.clear();
        return vec![];
    }
    let Some(texture) = app.camera.texture().cloned() else { return vec![] };
    let (doc, idx) = match app.session.active() {
        Some(d) if d.selection.target == deckcraft_engine::Target::Slides => (d.doc.clone(), d.selection.slide),
        _ => return vec![],
    };
    let Some(slide) = doc.slides.get(idx) else { return vec![] };
    let Some(resolve) = deckcraft_model::resolve::Ctx::for_slide(&doc, slide) else { return vec![] };
    let scheme = resolve.scheme.clone();
    let view = *view;
    // An opaque camera frame needs no black backing: painting both would compose two
    // half-opacities when the Cameo fades, giving 0.75 coverage instead of 0.5.
    let opaque = app.camera.frame().is_none_or(|f| f.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // The animation preview can hide, move, scale or fade a Cameo: the live frame follows the
    // same state the slide texture uses, or it would show before an entrance or after an exit.
    let frame = app.anim_preview_draw();
    let mut layers = Vec::new();
    for placement in cameo_placements(&resolve, &slide.shapes) {
        let shape = placement.shape;
        let x = placement.x;
        let parent = placement.parent;
        let base = placement.affine;
        let shape_affine = x.affine();
        let turn = placement.shape.effects.as_ref().and_then(|e| e.raw3d.as_deref()).and_then(|raw| deckcraft_render::camera_rotation(raw, x.w, x.h));
        let st = frame.as_ref().map(|(tl, t)| crate::canvas::preview::shape_state_at(tl, shape.id, *t));
        if st.as_ref().is_some_and(|s| !s.visible || s.opacity <= 0.0) {
            continue;
        }
        let (ancestor_opacity, ancestor_clip) =
            frame.as_ref().map_or((1.0, None), |(tl, t)| ancestor_state(&placement, |id| crate::canvas::preview::shape_state_at(tl, id, *t)));
        if ancestor_opacity <= 0.0 {
            continue;
        }
        let clip = intersect_clip(st.as_ref().and_then(|s| s.clip), ancestor_clip);
        let (opacity, to_screen): (f64, Box<dyn Fn(Point) -> Pos2>) = match st.clone() {
            Some(s) => {
                // Shape-local animation first, then the slide mapping, then the slide-space
                // offset: the renderer composes `translate(offset) * shape * around`, so a
                // flipped Cameo's spin and shift both turn with it.
                let centre = Point::new(x.w / 2.0, x.h / 2.0);
                // `opacity` is read before the closure takes `s`, which it needs by move.
                (
                    s.opacity,
                    Box::new(move |p: Point| {
                        // Renderer order: `parent * translate(offset) * shape * around`. The
                        // offset is in slide space, so it must be transformed by the parent
                        // (a doubled group doubles the move) but not by the Cameo's own flip.
                        let p = turn.map_or(p, |turn| turn * p);
                        let q = parent * (shape_affine * animated(p, centre, &s) + s.offset);
                        view.to_screen(kurbo::Point::new(q.x, q.y))
                    }),
                )
            }
            None => (
                1.0,
                // No animation: the shape's own box (translation, rotation, flips) still maps the
                // shape-local mesh into slide space, exactly once, then the canvas view.
                Box::new(move |p: Point| {
                    let p = turn.map_or(p, |turn| turn * p);
                    let q = base * p;
                    view.to_screen(kurbo::Point::new(q.x, q.y))
                }),
            ),
        };
        let picture_alpha = crate::camera::CameraHost::cameo_picture(shape).and_then(|p| p.alpha).unwrap_or(1.0).clamp(0.0, 1.0);
        if picture_alpha <= 0.0 {
            continue;
        }
        let texture = app.camera.cameo_texture(shape, Some(&resolve), app.ui.grayscale, ctx).unwrap_or_else(|| texture.clone());
        layers.push((shape.id, cameo_shapes(&texture, shape, x, opacity * ancestor_opacity * picture_alpha, opaque, clip, &to_screen, &scheme)));
    }
    layers
}

/// The Cameo ids the editor paints live on slide `slide` in this pass: the same visibility,
/// ancestor and picture-transparency checks as [`preview_layers`], without building the meshes.
/// Used to omit each live Cameo's poster fill from the base slide texture while its frame shows.
pub(crate) fn live_cameo_ids_for_editor(
    app: &SlideApp,
    doc: &Presentation,
    slide: usize,
    frame: Option<(&deckcraft_anim::Timeline, f64)>,
) -> Vec<ShapeId> {
    if !app.camera.preview_on() || app.camera.texture().is_none() {
        return vec![];
    }
    let Some(s) = doc.slides.get(slide) else { return vec![] };
    let Some(resolve) = deckcraft_model::resolve::Ctx::for_slide(doc, s) else { return vec![] };
    let mut out = Vec::new();
    for placement in cameo_placements(&resolve, &s.shapes) {
        let shape = placement.shape;
        let st = frame.map(|(tl, t)| crate::canvas::preview::shape_state_at(tl, shape.id, t));
        if st.as_ref().is_some_and(|s| !s.visible || s.opacity <= 0.0) {
            continue;
        }
        let (ancestor_opacity, _) =
            frame.map_or((1.0, None), |(tl, t)| ancestor_state(&placement, |id| crate::canvas::preview::shape_state_at(tl, id, t)));
        if ancestor_opacity <= 0.0 {
            continue;
        }
        let picture_alpha = CameraHost::cameo_picture(shape).and_then(|p| p.alpha).unwrap_or(1.0).clamp(0.0, 1.0);
        if picture_alpha <= 0.0 {
            continue;
        }
        out.push(shape.id);
    }
    out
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
    // The shape being edited draws its text through the UI, not the texture: the overlay must
    // skip it exactly when the slide texture does, or stale text doubles under the live edit.
    let slot = |o: &(usize, (u32, u32), Vec<ShapeId>, bool, u64, Option<ShapeId>, TextureHandle, bool)| {
        o.0 == ptr && o.1 == size && o.2.as_slice() == skip && o.3 == gray && o.4 == gkey && o.5 == editing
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
                let (_, _, _, _, _, _, tex, moving) = &mut app.camera.over[p];
                crate::textures::replace(ctx, tex, ci);
                *moving = animated;
            }
            None => {
                // Keep only this slide, size and GIF frame: another GIF frame's slices are
                // obsolete and would otherwise retain one full-slide texture each.
                app.camera.over.retain(|o| o.0 == ptr && o.1 == size && o.4 == gkey);
                let tex = crate::textures::upload_editor(ctx, "cameo-overlay", ci);
                app.camera.over.push((ptr, size, skip.to_vec(), gray, gkey, editing, tex, animated));
            }
        }
    }
    let pos =
        app.camera.over.iter().position(|o| o.0 == ptr && o.1 == size && o.2.as_slice() == skip && o.3 == gray && o.4 == gkey && o.5 == editing)?;
    Some(app.camera.over[pos].6.clone())
}

/// Paint `texture` only where the live frames cover the slide: `meshes` are their Cameo meshes in
/// screen space, `rects` the live video frames. Outside them the base slide already draws the
/// same shapes; redrawing them here would darken translucent fills once more.
pub(crate) fn masked_overlay(texture: egui::TextureId, meshes: &[egui::Mesh], rects: &[Rect], slide_rect: Rect) -> Option<egui::Shape> {
    // The UVs stay linear across a triangle that crosses the slide's edge: clamping them per
    // vertex would bend the overlay. The texture clamps at its own edge instead.
    let uv = |pos: Pos2| pos2((pos.x - slide_rect.min.x) / slide_rect.width().max(1e-4), (pos.y - slide_rect.min.y) / slide_rect.height().max(1e-4));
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
        .and_then(|s| {
            let ctx = deckcraft_model::resolve::Ctx::for_slide(doc, s)?;
            Some(cameo_boxes(&ctx, &s.shapes).into_iter().map(|(shape, _)| shape.id).collect())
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

/// Cameos on a slide with their slide-space boxes, including cameos inside groups. Hidden Cameos
/// and Cameos inside a hidden group are skipped, matching the renderer: a hidden Cameo must not
/// paint its live frame in the editor or the show (see `placed::place`).
pub(crate) fn cameo_boxes<'a>(
    ctx: &deckcraft_model::resolve::Ctx<'_>,
    shapes: &'a [deckcraft_model::Shape],
) -> Vec<(&'a deckcraft_model::Shape, deckcraft_geom::Xfrm)> {
    cameo_placements(ctx, shapes).into_iter().map(|p| (p.shape, p.x)).collect()
}

/// An enclosing group of a Cameo: its animation state and the affine mapping the group's own
/// box (where its animation clip is measured) into slide space.
#[derive(Clone)]
pub(crate) struct CameoAncestor {
    pub id: ShapeId,
    pub xfrm: Xfrm,
    pub affine: deckcraft_geom::Affine,
}

/// A Cameo's shape-local-to-slide mapping. `x` still carries its size/crop for the mask; `affine`
/// keeps the complete group chain (rotation, skew and non-uniform scale), unlike the single
/// composed `Xfrm`.
pub(crate) struct CameoPlacement<'a> {
    pub shape: &'a deckcraft_model::Shape,
    pub x: deckcraft_geom::Xfrm,
    /// The enclosing group chain, without the Cameo's own transform.
    pub parent: deckcraft_geom::Affine,
    pub affine: deckcraft_geom::Affine,
    /// Enclosing groups, outermost first.
    pub ancestors: Vec<CameoAncestor>,
}

pub(crate) fn cameo_placements<'a>(ctx: &deckcraft_model::resolve::Ctx<'_>, shapes: &'a [deckcraft_model::Shape]) -> Vec<CameoPlacement<'a>> {
    fn walk<'a>(
        ctx: &deckcraft_model::resolve::Ctx<'_>,
        shapes: &'a [deckcraft_model::Shape],
        parent: deckcraft_geom::Affine,
        hidden: bool,
        depth: usize,
        ancestors: &mut Vec<CameoAncestor>,
        out: &mut Vec<CameoPlacement<'a>>,
    ) {
        if depth > 32 {
            return;
        }
        for shape in shapes {
            let x = deckcraft_model::resolve::xfrm(ctx, shape);
            if !x.is_finite() {
                continue;
            }
            let hidden = hidden || shape.hidden;
            let place = parent * x.affine();
            match &shape.kind {
                deckcraft_model::ShapeKind::Picture { .. } if !hidden && shape.is_cameo() => {
                    out.push(CameoPlacement { shape, x, parent, affine: place, ancestors: ancestors.clone() });
                }
                deckcraft_model::ShapeKind::Group { children, child } => {
                    ancestors.push(CameoAncestor { id: shape.id, xfrm: x, affine: parent * x.affine() });
                    let child_rect = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                    let child_place = parent * deckcraft_geom::group_child_affine(&x, child_rect);
                    walk(ctx, children, child_place, hidden, depth + 1, ancestors, out);
                    ancestors.pop();
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    let mut ancestors = Vec::new();
    walk(ctx, shapes, deckcraft_geom::Affine::IDENTITY, false, 0, &mut ancestors, &mut out);
    out
}

/// Map an ancestor group's clip (fractions of the group's bounds) into fractions of the Cameo's
/// own bounds, so it can intersect the Cameo's shape-local clip. `cameo_affine` maps the Cameo's
/// local box into slide space and `ancestor.affine` maps the group's local box into slide space.
/// When the group and Cameo are relatively rotated the mapped clip is the axis-aligned bounding
/// box in Cameo space, which is the representation the mesh clipper accepts.
pub(crate) fn ancestor_clip_in_cameo(
    ancestor: &CameoAncestor,
    cameo_affine: deckcraft_geom::Affine,
    cameo_w: f64,
    cameo_h: f64,
    clip: [f64; 4],
) -> Option<[f64; 4]> {
    if !cameo_w.is_finite() || !cameo_h.is_finite() || cameo_w.abs() < 1e-12 || cameo_h.abs() < 1e-12 {
        return None;
    }
    let to_cameo = cameo_affine.inverse() * ancestor.affine;
    let x0 = clip[0] * ancestor.xfrm.w;
    let y0 = clip[1] * ancestor.xfrm.h;
    let x1 = clip[2] * ancestor.xfrm.w;
    let y1 = clip[3] * ancestor.xfrm.h;
    let corners = [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for corner in corners {
        let q = to_cameo * corner;
        if !q.x.is_finite() || !q.y.is_finite() {
            return None;
        }
        min_x = min_x.min(q.x);
        min_y = min_y.min(q.y);
        max_x = max_x.max(q.x);
        max_y = max_y.max(q.y);
    }
    Some([min_x / cameo_w, min_y / cameo_h, max_x / cameo_w, max_y / cameo_h])
}

/// The combined opacity factor and unit-space clip contributed by a Cameo's enclosing groups.
pub(crate) fn ancestor_state(placement: &CameoPlacement<'_>, mut state: impl FnMut(ShapeId) -> ShapeState) -> (f64, Option<[f64; 4]>) {
    let mut opacity = 1.0;
    let mut clip = None;
    for ancestor in &placement.ancestors {
        let st = state(ancestor.id);
        if !st.visible || st.opacity <= 0.0 {
            return (0.0, None);
        }
        opacity *= st.opacity;
        if let Some(c) = st.clip {
            let mapped = ancestor_clip_in_cameo(ancestor, placement.affine, placement.x.w, placement.x.h, c);
            clip = intersect_clip(clip, mapped);
        }
    }
    (opacity, clip)
}

/// Intersect two unit-space reveal clips (`l, t, r, b`), if both are present.
pub(crate) fn intersect_clip(a: Option<[f64; 4]>, b: Option<[f64; 4]>) -> Option<[f64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
            // A disjoint intersection is an explicitly empty clip, not "unrestricted".
            Some(if r[2] > r[0] && r[3] > r[1] { r } else { [r[0], r[1], r[0], r[1]] })
        }
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

/// Paint `texture` in one Cameo: masked to its Camera Shape, turned with the shape and crop-filled
/// so a camera fills its frame instead of stretching. `opacity` is the show's animation fade.
#[allow(clippy::too_many_arguments)]
fn paint_cameo(
    painter: &egui::Painter,
    texture: &TextureHandle,
    shape: &Shape,
    x: Xfrm,
    opacity: f64,
    opaque: bool,
    clip: Option<[f64; 4]>,
    to_screen: &dyn Fn(Point) -> Pos2,
    scheme: &deckcraft_color::ColorScheme,
) {
    painter.extend(cameo_shapes(texture, shape, x, opacity, opaque, clip, to_screen, scheme));
}

/// The live frame in one Cameo as paint shapes: a dark backing over the Camera Shape's own
/// triangles, then the textured mesh. Holes in the Camera Shape (Donut, Frame) stay unpainted in
/// both meshes.
/// Alpha factor for a soft edge: 1 inside `radius - soft`, ramping to 0 at `radius`.
#[cfg(test)]
fn soft_edge_factor(distance: f32, radius: f32, soft: f32) -> f32 {
    if radius <= 0.0 || soft <= 0.0 || !radius.is_finite() || !soft.is_finite() {
        return 1.0;
    }
    ((radius - distance) / soft).clamp(0.0, 1.0)
}

/// Feather a mesh along the shape's actual outline: every triangle is subdivided until its
/// vertices are close enough to the boundary, and each vertex fades by its distance to the
/// nearest contour segment. Concave outlines and holes therefore feather on their own boundary,
/// not on the bounding box.
fn soften_mesh(mesh: &Mesh, segments: &[(Pos2, Pos2)], soft: f32) -> Mesh {
    if segments.is_empty() || soft <= 0.0 || !soft.is_finite() {
        return mesh.clone();
    }
    fn dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        ((p.x - (a.x + t * dx)).powi(2) + (p.y - (a.y + t * dy)).powi(2)).sqrt()
    }
    fn emit(v: [egui::epaint::Vertex; 3], segments: &[(Pos2, Pos2)], soft: f32, depth: usize, out: &mut Mesh) {
        let max_edge = (v[0].pos - v[1].pos).length().max((v[1].pos - v[2].pos).length()).max((v[2].pos - v[0].pos).length());
        if depth >= 4 || max_edge <= soft {
            let base = out.vertices.len() as u32;
            for mut corner in v {
                let d = segments.iter().map(|(a, b)| dist(corner.pos, *a, *b)).fold(f32::INFINITY, f32::min);
                corner.color = corner.color.gamma_multiply((d / soft).clamp(0.0, 1.0));
                out.vertices.push(corner);
            }
            out.indices.extend_from_slice(&[base, base + 1, base + 2]);
            return;
        }
        let mid = |a: egui::epaint::Vertex, b: egui::epaint::Vertex| egui::epaint::Vertex {
            pos: Pos2::new((a.pos.x + b.pos.x) / 2.0, (a.pos.y + b.pos.y) / 2.0),
            uv: Pos2::new((a.uv.x + b.uv.x) / 2.0, (a.uv.y + b.uv.y) / 2.0),
            color: a.color,
        };
        let (ab, bc, ca) = (mid(v[0], v[1]), mid(v[1], v[2]), mid(v[2], v[0]));
        for tri in [[v[0], ab, ca], [ab, v[1], bc], [ca, bc, v[2]], [ab, bc, ca]] {
            emit(tri, segments, soft, depth + 1, out);
        }
    }
    let mut out = Mesh::with_texture(mesh.texture_id);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let v = [mesh.vertices[tri[0] as usize], mesh.vertices[tri[1] as usize], mesh.vertices[tri[2] as usize]];
        emit(v, segments, soft, 0, &mut out);
    }
    out
}

/// How much inner shadow covers `p`: the area inside the shape that the outline offset by
/// `-delta` leaves out, softened over `sigma` pixels.
fn inner_shadow_coverage(fills: &[(Vec<Vec<Pos2>>, bool)], p: Pos2, delta: Pos2, sigma: f32) -> f32 {
    let q = pos2(p.x + delta.x, p.y + delta.y);
    let inside = fills.iter().any(|(contours, even_odd)| fill_contains(contours, q, *even_odd));
    let mut nearest = f32::INFINITY;
    for (contours, _) in fills {
        for contour in contours {
            let n = contour.len();
            if n < 2 {
                continue;
            }
            for i in 0..n {
                let (a, b) = (contour[i], contour[(i + 1) % n]);
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 0.0 { (((q.x - a.x) * dx + (q.y - a.y) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                let d = ((q.x - (a.x + t * dx)).powi(2) + (q.y - (a.y + t * dy)).powi(2)).sqrt();
                nearest = nearest.min(d);
            }
        }
    }
    let signed = if !nearest.is_finite() {
        if inside { 1.0 } else { -1.0 }
    } else if inside {
        nearest
    } else {
        -nearest
    };
    if sigma <= 1e-3 { if signed >= 0.0 { 0.0 } else { 1.0 } } else { 1.0 - (0.5 + signed / (2.0 * sigma)).clamp(0.0, 1.0) }
}

/// The inner-shadow style resolved to screen space: the shifted outline's offset, its soft
/// sigma, the shadow colour, and the layer opacity applied once to the composed frame + shadow.
struct InnerShadow {
    delta: Pos2,
    sigma: f32,
    r: u8,
    g: u8,
    b: u8,
    /// The shadow colour's own opacity (0..1).
    color_alpha: f32,
    /// The frame/shadow layer opacity (0..1), applied once to the composition.
    opacity: f32,
    /// Emit the companion frame mesh with its alpha compensated for the shadow painted over it,
    /// so the two separately blended meshes equal one layer at `opacity`.
    compose_frame: bool,
}

/// The frame's vertex alpha when the shadow at coverage `s` is painted over it and the whole
/// composition carries `opacity`. Painting the frame at alpha `a` over the background and then
/// the shadow at `b = opacity * s` yields `b*c + (1-b)*(a*f + (1-a)*bg)`; matching one layer
/// `opacity * (s*c + (1-s)*f) + (1-opacity)*bg` solves to
/// `a = opacity * (1-s) * feather / (1 - opacity*s) = current * (1-s) / (1 - opacity*s)`,
/// where `current` is the frame's unshadowed vertex alpha (`opacity * feather`).
fn frame_alpha_over_shadow(current: u8, s: f32, opacity: f32) -> u8 {
    let cur = f32::from(current) / 255.0;
    let a = if s >= 1.0 { 0.0 } else { cur * (1.0 - s) / (1.0 - opacity * s).max(1e-6) };
    (a.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn push_inner_shadow(
    frame: [egui::epaint::Vertex; 3],
    depth: u8,
    fills: &[(Vec<Vec<Pos2>>, bool)],
    shadow: &InnerShadow,
    out: &mut Mesh,
    frame_out: &mut Mesh,
) {
    let tri = frame.map(|v| v.pos);
    let cov = tri.map(|p| inner_shadow_coverage(fills, p, shadow.delta, shadow.sigma));
    if cov.iter().all(|c| *c <= 0.004) {
        // No shadow reaches this triangle: the frame still paints at its own opacity.
        if shadow.compose_frame {
            let base = frame_out.vertices.len() as u32;
            frame_out.vertices.extend_from_slice(&frame);
            frame_out.indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
        return;
    }
    let max_edge = (tri[0] - tri[1]).length().max((tri[1] - tri[2]).length()).max((tri[2] - tri[0]).length());
    let uniform = cov.iter().all(|c| (c - cov[0]).abs() < 0.01);
    // Corners can all lie in the shaded band while the shifted outline crosses the middle of
    // the triangle (a large rectangle with a sharp inner shadow). Sample the interior before
    // accepting uniform full coverage; otherwise subdivide as any other crossing triangle.
    let interior_full = uniform && cov[0] >= 0.999 && {
        let mid = |a: Pos2, b: Pos2| pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        let centre = pos2((tri[0].x + tri[1].x + tri[2].x) / 3.0, (tri[0].y + tri[1].y + tri[2].y) / 3.0);
        [centre, mid(tri[0], tri[1]), mid(tri[1], tri[2]), mid(tri[2], tri[0])]
            .iter()
            .all(|&p| inner_shadow_coverage(fills, p, shadow.delta, shadow.sigma) >= 0.999)
    };
    if interior_full || max_edge <= shadow.sigma.max(4.0) || depth >= 6 {
        let s = cov.map(|c| (shadow.color_alpha * c).clamp(0.0, 1.0));
        push_compensated(frame, s, 0, shadow, out, frame_out);
        return;
    }
    let mid = |a: egui::epaint::Vertex, b: egui::epaint::Vertex| egui::epaint::Vertex {
        pos: Pos2::new((a.pos.x + b.pos.x) / 2.0, (a.pos.y + b.pos.y) / 2.0),
        uv: Pos2::new((a.uv.x + b.uv.x) / 2.0, (a.uv.y + b.uv.y) / 2.0),
        color: Color32::from_white_alpha(((u16::from(a.color.a()) + u16::from(b.color.a())) / 2) as u8),
    };
    let (ab, bc, ca) = (mid(frame[0], frame[1]), mid(frame[1], frame[2]), mid(frame[2], frame[0]));
    for sub in [[frame[0], ab, ca], [ab, frame[1], bc], [ca, bc, frame[2]], [ab, bc, ca]] {
        push_inner_shadow(sub, depth + 1, fills, shadow, out, frame_out);
    }
}

/// Emit one shadow triangle and its companion frame triangle. The shadow mesh interpolates its
/// vertex alphas linearly across the triangle, and `frame_alpha_over_shadow` is nonlinear in that
/// coverage, so sampling the frame's compensation only at the corners leaves the composite off
/// `opacity` between them: a midpoint on the ramp can drop from 0.50 to 0.44. Subdivide both
/// triangles by midpoints — the shadow's linear alpha field is unchanged — until the frame's
/// affine alpha matches the exact compensation of the interpolated coverage within rounding.
/// `s` is the shadow's coverage at the corners (`color_alpha * coverage`, clamped).
fn push_compensated(frame: [egui::epaint::Vertex; 3], s: [f32; 3], depth: u8, shadow: &InnerShadow, out: &mut Mesh, frame_out: &mut Mesh) {
    /// Largest composite-alpha error a triangle may carry between its samples.
    const TOLERANCE: f32 = 1.0 / 255.0;
    /// Deepest refinement of one triangle; the rest of the error stays under a pixel.
    const MAX_DEPTH: u8 = 7;

    let cur = frame.map(|v| f32::from(v.color.a()) / 255.0);
    let a = std::array::from_fn::<u8, 3, _>(|i| frame_alpha_over_shadow(frame[i].color.a(), s[i], shadow.opacity));
    // The composite alpha at a sample, against one layer at `opacity`: the shadow paints at
    // `opacity * s` and the frame's affine alpha is what the rasteriser blends there.
    let error = |w: [f32; 3]| {
        let s_m = (w[0] * s[0] + w[1] * s[1] + w[2] * s[2]).clamp(0.0, 1.0);
        let cur_m = w[0] * cur[0] + w[1] * cur[1] + w[2] * cur[2];
        let exact = if s_m >= 1.0 { 0.0 } else { cur_m * (1.0 - s_m) / (1.0 - shadow.opacity * s_m).max(1e-6) };
        let blended = w[0] * f32::from(a[0]) / 255.0 + w[1] * f32::from(a[1]) / 255.0 + w[2] * f32::from(a[2]) / 255.0;
        let b = (shadow.opacity * s_m).clamp(0.0, 1.0);
        (1.0 - b) * (blended - exact).abs()
    };
    let worst = if shadow.compose_frame {
        [[0.5, 0.5, 0.0], [0.0, 0.5, 0.5], [0.5, 0.0, 0.5], [1.0 / 3.0; 3]].into_iter().map(error).fold(0.0_f32, f32::max)
    } else {
        0.0
    };
    if worst <= TOLERANCE || depth >= MAX_DEPTH {
        let base = out.vertices.len() as u32;
        for (v, s) in frame.iter().zip(s) {
            let alpha = (shadow.opacity * s * 255.0).round().clamp(0.0, 255.0) as u8;
            out.vertices.push(egui::epaint::Vertex {
                pos: v.pos,
                uv: Pos2::ZERO,
                color: Color32::from_rgba_unmultiplied(shadow.r, shadow.g, shadow.b, alpha),
            });
        }
        out.indices.extend_from_slice(&[base, base + 1, base + 2]);
        if shadow.compose_frame {
            let base = frame_out.vertices.len() as u32;
            for (i, v) in frame.iter().enumerate() {
                frame_out.vertices.push(egui::epaint::Vertex { pos: v.pos, uv: v.uv, color: Color32::from_white_alpha(a[i]) });
            }
            frame_out.indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
        return;
    }
    let mid = |a: egui::epaint::Vertex, b: egui::epaint::Vertex| egui::epaint::Vertex {
        pos: Pos2::new((a.pos.x + b.pos.x) / 2.0, (a.pos.y + b.pos.y) / 2.0),
        uv: Pos2::new((a.uv.x + b.uv.x) / 2.0, (a.uv.y + b.uv.y) / 2.0),
        color: Color32::from_white_alpha(((u16::from(a.color.a()) + u16::from(b.color.a())) / 2) as u8),
    };
    let (ab, bc, ca) = (mid(frame[0], frame[1]), mid(frame[1], frame[2]), mid(frame[2], frame[0]));
    let (sab, sbc, sca) = ((s[0] + s[1]) / 2.0, (s[1] + s[2]) / 2.0, (s[2] + s[0]) / 2.0);
    for (tri, ss) in [
        ([frame[0], ab, ca], [s[0], sab, sca]),
        ([ab, frame[1], bc], [sab, s[1], sbc]),
        ([ca, bc, frame[2]], [sca, sbc, s[2]]),
        ([ab, bc, ca], [sab, sbc, sca]),
    ] {
        push_compensated(tri, ss, depth + 1, shadow, out, frame_out);
    }
}

/// Mirror below the shape's bottom edge, fading by `fade_at` (1 nearest the shape, 0 at the end).
/// The fade is affine in shape-local coordinates, so subdividing only where the clamp crosses a
/// triangle keeps the interpolation faithful without flattening the whole mesh.
fn fade_reflection_mesh(mesh: &Mesh, fade_at: &dyn Fn(Pos2) -> f32, base: f32) -> Mesh {
    fn emit(tri: [egui::epaint::Vertex; 3], fade_at: &dyn Fn(Pos2) -> f32, base: f32, depth: u8, out: &mut Mesh) {
        let fade = tri.map(|v| fade_at(v.pos));
        let max_edge = (tri[0].pos - tri[1].pos).length().max((tri[1].pos - tri[2].pos).length()).max((tri[2].pos - tri[0].pos).length());
        let (lo, hi) = fade.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &f| (lo.min(f), hi.max(f)));
        let scale = |c: u8, factor: f32| (f32::from(c) * factor).round().clamp(0.0, 255.0) as u8;
        if depth >= 4 || max_edge <= 1.0 || hi - lo < 0.01 {
            let start = out.vertices.len() as u32;
            for (v, f) in tri.iter().zip(fade) {
                let factor = (base * f).clamp(0.0, 1.0);
                // `Color32` stores premultiplied channels: scaling each channel once keeps the
                // tint's colour and applies the fade alpha only once.
                out.vertices.push(egui::epaint::Vertex {
                    pos: v.pos,
                    uv: v.uv,
                    color: Color32::from_rgba_premultiplied(
                        scale(v.color.r(), factor),
                        scale(v.color.g(), factor),
                        scale(v.color.b(), factor),
                        scale(v.color.a(), factor),
                    ),
                });
            }
            out.indices.extend_from_slice(&[start, start + 1, start + 2]);
            return;
        }
        let mid = |a: egui::epaint::Vertex, b: egui::epaint::Vertex| egui::epaint::Vertex {
            pos: Pos2::new((a.pos.x + b.pos.x) / 2.0, (a.pos.y + b.pos.y) / 2.0),
            uv: Pos2::new((a.uv.x + b.uv.x) / 2.0, (a.uv.y + b.uv.y) / 2.0),
            // Interpolate the premultiplied channels directly; unmultiplying them here would
            // scale the colour a second time at the leaf.
            color: Color32::from_rgba_premultiplied(
                (u16::from(a.color.r()) + u16::from(b.color.r())).div_ceil(2) as u8,
                (u16::from(a.color.g()) + u16::from(b.color.g())).div_ceil(2) as u8,
                (u16::from(a.color.b()) + u16::from(b.color.b())).div_ceil(2) as u8,
                (u16::from(a.color.a()) + u16::from(b.color.a())).div_ceil(2) as u8,
            ),
        };
        let (ab, bc, ca) = (mid(tri[0], tri[1]), mid(tri[1], tri[2]), mid(tri[2], tri[0]));
        for sub in [[tri[0], ab, ca], [ab, tri[1], bc], [ca, bc, tri[2]], [ab, bc, ca]] {
            emit(sub, fade_at, base, depth + 1, out);
        }
    }
    let mut out = Mesh::with_texture(mesh.texture_id);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let v = [mesh.vertices[tri[0] as usize], mesh.vertices[tri[1] as usize], mesh.vertices[tri[2] as usize]];
        emit(v, &fade_at, base, 0, &mut out);
    }
    out
}

/// The refined inner shadow: the shadow mesh over the frame, and at a faded layer opacity the
/// frame mesh with its vertex alphas compensated for the shadow painted over it.
struct ShadedMesh {
    /// The frame mesh to paint; `None` keeps the input mesh unchanged (full opacity).
    frame: Option<Mesh>,
    shadow: Mesh,
}

#[allow(clippy::too_many_arguments)]
fn inner_shadow_meshes(
    mesh: &Mesh,
    fills: &[CameoFill],
    to_screen: &dyn Fn(Point) -> Pos2,
    shadow: &deckcraft_model::style::Shadow,
    scheme: &deckcraft_color::ColorScheme,
    tint: Color32,
) -> Option<ShadedMesh> {
    let resolved = shadow.color.resolve(scheme, None);
    if resolved.a == 0 || tint.a() == 0 || !(shadow.dir.is_finite() && shadow.dist.is_finite() && shadow.blur.is_finite()) {
        return None;
    }
    let origin = to_screen(Point::new(0.0, 0.0));
    let angle = shadow.dir.to_radians();
    let d = to_screen(Point::new(angle.cos() * shadow.dist, angle.sin() * shadow.dist)) - origin;
    let delta = pos2(d.x, d.y);
    let sigma = (to_screen(Point::new((shadow.blur / 3.0).max(0.0), 0.0)) - origin).length();
    if !delta.x.is_finite() || !delta.y.is_finite() || !sigma.is_finite() {
        return None;
    }
    let fills_screen: Vec<(Vec<Vec<Pos2>>, bool)> = fills
        .iter()
        .map(|fill| (fill.contours.iter().map(|contour| contour.iter().map(|p| to_screen(*p)).collect()).collect(), fill.even_odd))
        .collect();
    let compose_frame = tint.a() < 255;
    let style = InnerShadow {
        delta,
        sigma,
        r: resolved.r,
        g: resolved.g,
        b: resolved.b,
        color_alpha: f32::from(resolved.a) / 255.0,
        opacity: f32::from(tint.a()) / 255.0,
        compose_frame,
    };
    let mut shadow_out = Mesh::default();
    let mut frame_out = Mesh::with_texture(mesh.texture_id);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let frame = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices[i as usize]);
        push_inner_shadow(frame, 0, &fills_screen, &style, &mut shadow_out, &mut frame_out);
    }
    if shadow_out.is_empty() {
        return None;
    }
    Some(ShadedMesh { frame: compose_frame.then_some(frame_out), shadow: shadow_out })
}

#[allow(clippy::too_many_arguments)]
fn cameo_shapes(
    texture: &TextureHandle,
    shape: &Shape,
    x: Xfrm,
    opacity: f64,
    opaque: bool,
    clip: Option<[f64; 4]>,
    to_screen: &dyn Fn(Point) -> Pos2,
    scheme: &deckcraft_color::ColorScheme,
) -> Vec<egui::Shape> {
    let fills = cameo_fills(shape, x.w, x.h);
    if fills.iter().all(|fill| fill.contours.is_empty()) {
        return vec![];
    }
    let tint = Color32::from_white_alpha((opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
    let crop = match &shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.crop,
        _ => [0.0; 4],
    };
    let mesh = cameo_mesh_clipped(&fills, x, crop, texture.id(), texture.size(), tint, to_screen, clip);
    if mesh.is_empty() {
        return vec![];
    }
    let mesh = match shape.effects.as_ref().and_then(|e| e.soft_edge).filter(|r| *r > 0.0) {
        Some(soft) => {
            let mut segments = Vec::new();
            for fill in &fills {
                for contour in &fill.contours {
                    for pair in contour.windows(2) {
                        segments.push((to_screen(pair[0]), to_screen(pair[1])));
                    }
                    if let (Some(first), Some(last)) = (contour.first(), contour.last()) {
                        segments.push((to_screen(*last), to_screen(*first)));
                    }
                }
            }
            let centre = to_screen(Point::new(x.w / 2.0, x.h / 2.0));
            let edge = to_screen(Point::new(x.w / 2.0 + soft, x.h / 2.0));
            soften_mesh(&mesh, &segments, (edge - centre).length())
        }
        None => mesh,
    };
    let shaded =
        shape.effects.as_ref().and_then(|e| e.inner_shadow.as_ref()).and_then(|sh| inner_shadow_meshes(&mesh, &fills, to_screen, sh, scheme, tint));
    let (mesh, shadow) = match shaded {
        Some(ShadedMesh { frame, shadow }) => (frame.unwrap_or(mesh), Some(shadow)),
        None => (mesh, None),
    };
    // A live frame replaces the poster, including the poster's reflection: mirror the live mesh
    // below the Cameo with the same fade the renderer gives the stored picture.
    let reflection = shape.effects.as_ref().and_then(|e| e.reflection.as_ref()).and_then(|rf| {
        let base = rf.start_alpha.clamp(0.0, 1.0) as f32 * 0.6;
        if base <= 0.0 || !rf.dist.is_finite() || !rf.end_pos.is_finite() {
            return None;
        }
        let mirror = |p: Point| to_screen(Point::new(p.x, 2.0 * x.h + rf.dist - p.y));
        let reflected = cameo_mesh_clipped(&fills, x, crop, texture.id(), texture.size(), tint, &mirror, clip);
        if reflected.is_empty() {
            return None;
        }
        let end_pos = rf.end_pos.clamp(0.01, 1.0) as f32;
        let top = mirror(Point::new(0.0, x.h));
        let bottom = mirror(Point::new(0.0, 0.0));
        // Depth is measured in the mirror's local space: screen projection shears with a rotated
        // Cameo inside a non-uniformly scaled group and would fade across the reflection's width.
        let origin = to_screen(Point::new(0.0, 0.0));
        let ux = to_screen(Point::new(1.0, 0.0)) - origin;
        let uy = to_screen(Point::new(0.0, 1.0)) - origin;
        let det = f64::from(ux.x) * f64::from(uy.y) - f64::from(ux.y) * f64::from(uy.x);
        let local_y = |p: Pos2| -> Option<f64> {
            if det.abs() <= 1e-12 {
                return None;
            }
            let dx = f64::from(p.x) - f64::from(origin.x);
            let dy = f64::from(p.y) - f64::from(origin.y);
            Some((f64::from(ux.x) * dy - f64::from(ux.y) * dx) / det)
        };
        let axis = bottom - top;
        let len2 = axis.length_sq();
        let fade_at = move |p: Pos2| -> f32 {
            let t = match local_y(p) {
                Some(y) => ((y - (x.h + rf.dist)) / x.h).clamp(0.0, 1.0) as f32,
                None if len2 > 1e-6 => ((p - top).dot(axis) / len2).clamp(0.0, 1.0),
                None => return 1.0,
            };
            (1.0 - t / end_pos).clamp(0.0, 1.0)
        };
        Some(fade_reflection_mesh(&reflected, &fade_at, base))
    });
    let mut shapes = Vec::new();
    if let Some(reflection) = reflection {
        shapes.push(egui::Shape::mesh(reflection));
    }
    if !opaque {
        // A dark backing over the same triangles, so a frame that arrives with transparency or not at
        // all still reads as a camera and never covers the slide outside the Camera Shape. `PathShape`
        // fill would only be correct for convex outlines, and Camera Shape offers concave presets.
        let mut backing = Mesh::default();
        backing.indices.clone_from(&mesh.indices);
        backing.vertices =
            mesh.vertices.iter().map(|v| egui::epaint::Vertex { pos: v.pos, uv: Pos2::ZERO, color: Color32::from_black_alpha(tint.a()) }).collect();
        shapes.push(egui::Shape::mesh(backing));
    }
    shapes.push(egui::Shape::mesh(mesh));
    // The ordinary renderer draws an inner shadow after the fill; a live frame replaced that
    // fill, so the shadow paints over it here.
    if let Some(shadow) = shadow {
        shapes.push(egui::Shape::mesh(shadow));
    }
    shapes
}

/// [`paint_cameo`], but the caller clips the painter: the caller owns clipping because a Cameo
/// may hang over the slide's edge or out of the zoom window.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_cameo_clipped(
    painter: &egui::Painter,
    texture: &TextureHandle,
    shape: &Shape,
    x: Xfrm,
    opacity: f64,
    opaque: bool,
    clip: Option<[f64; 4]>,
    to_screen: &dyn Fn(Point) -> Pos2,
    scheme: &deckcraft_color::ColorScheme,
) {
    paint_cameo(painter, texture, shape, x, opacity, opaque, clip, to_screen, scheme);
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
#[cfg(test)]
fn cameo_mesh(
    fills: &[CameoFill],
    x: Xfrm,
    crop: [f64; 4],
    tex: egui::TextureId,
    tex_size: [usize; 2],
    tint: Color32,
    to_screen: &dyn Fn(Point) -> Pos2,
) -> Mesh {
    cameo_mesh_clipped(fills, x, crop, tex, tex_size, tint, to_screen, None)
}

#[allow(clippy::too_many_arguments)]
fn cameo_mesh_clipped(
    fills: &[CameoFill],
    x: Xfrm,
    crop: [f64; 4],
    tex: egui::TextureId,
    tex_size: [usize; 2],
    tint: Color32,
    to_screen: &dyn Fn(Point) -> Pos2,
    clip: Option<[f64; 4]>,
) -> Mesh {
    // `ShapeState.clip` is a shape-local unit rectangle (l, t, r, b), exactly what the slide
    // renderer clips a Wipe/Split reveal to.
    let clip = clip.map(|[l, t, r, b]| {
        let l = if l.is_finite() { l.clamp(0.0, 1.0) } else { 0.0 };
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        let r = if r.is_finite() { r.clamp(0.0, 1.0) } else { 1.0 };
        let b = if b.is_finite() { b.clamp(0.0, 1.0) } else { 1.0 };
        // Keep an empty rectangle: a Wipe at progress zero is Some([0,0,0,1]), distinct
        // from no clip at all.
        [l * x.w, t * x.h, r * x.w, b * x.h]
    });
    if clip.is_some_and(|[l, t, r, b]| r <= l || b <= t) {
        return Mesh::default();
    }
    let cover = cover_uv(Rect::from_min_size(Pos2::ZERO, vec2(x.w as f32, x.h as f32)), tex_size);
    let [l, t, r, b] = crop.map(|v| if v.is_finite() { v.clamp(-10.0, 0.99) as f32 } else { 0.0 });
    let cropped = crop.iter().any(|v| *v != 0.0);
    // A negative crop pads the picture box; the image only occupies `crop_dest`, so clip the
    // live mesh to that rectangle instead of stretching it across the padding.
    let clip = if crop.iter().any(|v| *v < 0.0) {
        let dest = deckcraft_render::crop_dest(kurbo::Rect::new(0.0, 0.0, x.w, x.h), crop);
        let d = [dest.x0, dest.y0, dest.x1, dest.y1];
        Some(match clip {
            Some([l, t, r, b]) => [l.max(d[0]), t.max(d[1]), r.min(d[2]), b.min(d[3])],
            None => d,
        })
    } else {
        clip
    };
    if clip.is_some_and(|[l, t, r, b]| r <= l || b <= t) {
        return Mesh::default();
    }
    let uv_at = |p: Point| {
        let u = (p.x / x.w).clamp(0.0, 1.0) as f32;
        let v = (p.y / x.h).clamp(0.0, 1.0) as f32;
        if cropped {
            // A crop selects a rectangle of the whole frame; it is not a zoom inside the
            // centre-cover window. This matches the rendered picture's `crop_dest`.
            pos2(l + u * (1.0 - l - r).max(0.01), t + v * (1.0 - t - b).max(0.01))
        } else {
            pos2(cover.min.x + u * cover.width(), cover.min.y + v * cover.height())
        }
    };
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
                let mut emit = |tri: [Corner; 3]| emit_filled(&mut mesh, tri, &screen, ci, fill.even_odd, DEPTH, tint, &uv_at, clip);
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
fn push_filled(mesh: &mut Mesh, tri: [Corner; 3], clip: Option<[f64; 4]>, tint: Color32, uv_at: &dyn Fn(Point) -> Pos2) {
    let corners = match clip {
        Some([l, t, r, b]) => clip_triangle(tri, [l, t, r, b]),
        None => tri.to_vec(),
    };
    if corners.len() < 3 {
        return;
    }
    // An empty reveal (a zero-width or zero-height clip) leaves collinear corners after
    // clipping; emitting them would still paint a degenerate, invisible triangle set.
    // Relative to the first corner: absolute screen-space products can cancel or lose precision
    // at large canvas offsets even for a real triangle.
    let origin = corners[0].screen;
    let area: f32 = (0..corners.len())
        .map(|i| {
            let a = corners[i].screen - origin;
            let b = corners[(i + 1) % corners.len()].screen - origin;
            a.x * b.y - b.x * a.y
        })
        .sum();
    if area.abs() < 1e-6 {
        return;
    }
    let base = mesh.vertices.len() as u32;
    for corner in &corners {
        mesh.vertices.push(egui::epaint::Vertex { pos: corner.screen, uv: uv_at(corner.local), color: tint });
    }
    for i in 1..corners.len() as u32 - 1 {
        mesh.add_triangle(base, base + i, base + i + 1);
    }
}

/// Sutherland-Hodgman clip of a triangle against a shape-local rectangle.
fn clip_triangle(tri: [Corner; 3], [l, t, r, b]: [f64; 4]) -> Vec<Corner> {
    let mut poly = tri.to_vec();
    for edge in 0..4 {
        let inside = |p: &Corner| match edge {
            0 => p.local.x >= l,
            1 => p.local.x <= r,
            2 => p.local.y >= t,
            _ => p.local.y <= b,
        };
        let intersect = |start: Corner, end: Corner| {
            let (den, bound, coord) = if edge < 2 {
                (end.local.x - start.local.x, if edge == 0 { l } else { r }, start.local.x)
            } else {
                (end.local.y - start.local.y, if edge == 2 { t } else { b }, start.local.y)
            };
            let k = if den.abs() < 1e-12 { 0.0 } else { ((bound - coord) / den).clamp(0.0, 1.0) };
            Corner {
                screen: pos2(
                    start.screen.x + (end.screen.x - start.screen.x) * k as f32,
                    start.screen.y + (end.screen.y - start.screen.y) * k as f32,
                ),
                local: Point::new(start.local.x + (end.local.x - start.local.x) * k, start.local.y + (end.local.y - start.local.y) * k),
            }
        };
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let cur = poly[i];
            let prev = poly[(i + poly.len() - 1) % poly.len()];
            match (inside(&prev), inside(&cur)) {
                (true, true) => out.push(cur),
                (true, false) => out.push(intersect(prev, cur)),
                (false, true) => {
                    out.push(intersect(prev, cur));
                    out.push(cur);
                }
                (false, false) => {}
            }
        }
        poly = out;
        if poly.is_empty() {
            break;
        }
    }
    poly
}

#[allow(clippy::too_many_arguments)] // the recursive tessellator threads the contour, fill rule and uv mapping
fn emit_filled(
    mesh: &mut Mesh,
    [a, b, c]: [Corner; 3],
    screen: &[Vec<Pos2>],
    source: usize,
    even_odd: bool,
    depth: u8,
    tint: Color32,
    uv_at: &dyn Fn(Point) -> Pos2,
    clip: Option<[f64; 4]>,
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
        push_filled(mesh, [a, b, c], clip, tint, uv_at);
        return;
    } else if !inside.iter().any(|v| *v) {
        return;
    }
    if depth == 0 {
        // Past the limit, still crossing a boundary: drop the sliver rather than approximate it
        // by its centroid. Keeping it would paint inside a hole whose boundary cuts a corner off
        // the triangle even when the centre itself is outside the hole.
    } else {
        let mid = |p: Corner, q: Corner| Corner {
            screen: pos2((p.screen.x + q.screen.x) / 2.0, (p.screen.y + q.screen.y) / 2.0),
            local: Point::new((p.local.x + q.local.x) / 2.0, (p.local.y + q.local.y) / 2.0),
        };
        let (ab, bc, ca) = (mid(a, b), mid(b, c), mid(c, a));
        let next = depth - 1;
        for tri in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
            emit_filled(mesh, tri, screen, source, even_odd, next, tint, uv_at, clip);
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
        self.camera.set_preview(on);
    }

    pub fn toggle_camera_preview(&mut self) {
        self.camera.toggle_preview();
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
    let doc = app.session.active().map(|d| d.doc.clone());
    app.camera.set_show(current, doc.as_deref());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use deckcraft_media::camera::testing::FakeCamera;
    use serde_json::json;

    fn started(fake: &FakeCamera) -> CameraHost {
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_preview(true);
        host
    }

    #[test]
    fn soft_edge_alpha_fades_at_the_outline() {
        assert_eq!(soft_edge_factor(0.0, 100.0, 10.0), 1.0);
        assert_eq!(soft_edge_factor(95.0, 100.0, 10.0), 0.5);
        assert_eq!(soft_edge_factor(100.0, 100.0, 10.0), 0.0);
        assert_eq!(soft_edge_factor(120.0, 100.0, 10.0), 0.0);
    }

    fn placements_of(shapes: &[deckcraft_model::Shape]) -> Vec<CameoPlacement<'_>> {
        let pres = deckcraft_model::Presentation::default();
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&pres, &pres.slides[0]).expect("slide context");
        cameo_placements(&ctx, shapes)
    }

    #[test]
    fn a_grouped_cameo_keeps_the_composed_affine() {
        let child = deckcraft_model::Shape {
            id: ShapeId(2),
            xfrm: Some(deckcraft_geom::Xfrm { x: 0.0, y: 0.0, w: 100.0, h: 100.0, rot: 45.0, ..Default::default() }),
            kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
            cameo: Some(deckcraft_model::Cameo::default()),
            ..Default::default()
        };
        let group = deckcraft_model::Shape {
            id: ShapeId(1),
            xfrm: Some(deckcraft_geom::Xfrm { x: 10.0, y: 10.0, w: 200.0, h: 100.0, rot: 0.0, ..Default::default() }),
            kind: deckcraft_model::ShapeKind::Group {
                children: vec![child],
                child: deckcraft_geom::Xfrm { x: 0.0, y: 0.0, w: 100.0, h: 100.0, rot: 0.0, ..Default::default() },
            },
            ..Default::default()
        };
        let shapes = [group];
        let placement = placements_of(&shapes).pop().expect("grouped cameo");
        assert_ne!(placement.affine, placement.x.affine(), "the group's non-uniform scale must survive");
    }

    #[test]
    fn a_cameo_placeholder_inherits_its_layout_position() {
        let pres = deckcraft_model::Presentation::default();
        let slide = &pres.slides[0];
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&pres, slide).expect("slide context");
        let layout_shape =
            slide.shapes.iter().find(|sh| sh.ph_type() == Some(deckcraft_model::PhType::SubTitle)).expect("the title layout's subtitle placeholder");
        let expected = deckcraft_model::resolve::xfrm(&ctx, layout_shape);
        let cameo = deckcraft_model::Shape {
            id: deckcraft_model::ShapeId(4242),
            xfrm: None,
            ph: Some(deckcraft_model::Placeholder { kind: deckcraft_model::PhType::SubTitle, idx: 0, ..Default::default() }),
            kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
            cameo: Some(deckcraft_model::Cameo::default()),
            ..Default::default()
        };
        let placements = cameo_placements(&ctx, std::slice::from_ref(&cameo));
        assert_eq!(placements.len(), 1, "a Cameo without its own xfrm still goes live");
        assert_eq!(placements[0].x, expected, "it inherits the placeholder's position");
    }

    #[test]
    fn ancestor_clips_intersect() {
        assert_eq!(intersect_clip(Some([0.0, 0.0, 0.5, 1.0]), Some([0.25, 0.0, 1.0, 1.0])), Some([0.25, 0.0, 0.5, 1.0]));
        assert_eq!(intersect_clip(None, Some([0.0, 0.0, 1.0, 1.0])), Some([0.0, 0.0, 1.0, 1.0]));
        let empty = intersect_clip(Some([0.0, 0.0, 0.2, 1.0]), Some([0.3, 0.0, 1.0, 1.0]));
        assert!(empty.is_some_and(|c| c[2] <= c[0] || c[3] <= c[1]));
    }

    #[test]
    fn a_cameo_follows_its_enclosing_group() {
        let child = deckcraft_model::Shape {
            id: ShapeId(2),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
            cameo: Some(deckcraft_model::Cameo::default()),
            ..Default::default()
        };
        let group = deckcraft_model::Shape {
            id: ShapeId(1),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            ..Default::default()
        };
        let shapes = [group];
        let placements = placements_of(&shapes);
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].ancestors.iter().map(|a| a.id).collect::<Vec<_>>(), vec![ShapeId(1)]);
    }

    #[test]
    fn ancestor_group_clip_maps_into_the_cameo_box() {
        let cameo_at = |x: f64| deckcraft_model::Shape {
            id: ShapeId(2),
            xfrm: Some(Xfrm::new(x, 0.0, 25.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
            cameo: Some(deckcraft_model::Cameo::default()),
            ..Default::default()
        };
        let group_with = |cameo| deckcraft_model::Shape {
            id: ShapeId(1),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Group { children: vec![cameo], child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            ..Default::default()
        };
        // Group clip covers its left half [0,0,0.5,1]; a Cameo at x=75 is entirely outside it.
        let shapes = [group_with(cameo_at(75.0))];
        let placement = placements_of(&shapes).pop().expect("grouped cameo");
        let (opacity, clip) = ancestor_state(&placement, |id| {
            assert_eq!(id, ShapeId(1));
            ShapeState { clip: Some([0.0, 0.0, 0.5, 1.0]), ..Default::default() }
        });
        assert_eq!(opacity, 1.0);
        let clip = clip.expect("the group clip is carried");
        assert!(clip[2] <= 0.0, "the left-half group clip hides a Cameo at x=75: {clip:?}");
        // A Cameo straddling the clip edge keeps only its part inside the group clip.
        let shapes = [group_with(cameo_at(40.0))];
        let placement = placements_of(&shapes).pop().expect("grouped cameo");
        let (_, clip) = ancestor_state(&placement, |_| ShapeState { clip: Some([0.0, 0.0, 0.5, 1.0]), ..Default::default() });
        let clip = clip.expect("the group clip is carried");
        assert!(clip[0] <= 0.0 && (clip[2] - 0.4).abs() < 1e-9, "group clip 0..50 maps to Cameo 40..65 as 0..0.4: {clip:?}");
    }

    #[test]
    fn corrected_cameo_textures_from_an_old_frame_are_evicted() {
        use deckcraft_model::style::{Fill, PictureAdjust, PictureFill};
        let ctx = egui::Context::default();
        let image = ColorImage::new([2, 1], vec![Color32::from_rgb(200, 30, 30); 2]);
        let base = ctx.load_texture("live", image, TextureOptions::NEAREST);
        let mut host = CameraHost { texture: Some((1, base)), ..Default::default() };
        let frame = |seq| {
            std::sync::Arc::new(CameraFrame {
                seq,
                at: web_time::Instant::now(),
                source_t: None,
                width: 2,
                height: 1,
                rgba: std::sync::Arc::from(vec![200u8, 30, 30, 255, 200, 30, 30, 255]),
            })
        };
        host.frame = Some(frame(1));
        let shape = |id| Shape {
            id: ShapeId(id),
            fill: Some(Fill::Picture(PictureFill { adjust: PictureAdjust { grayscale: true, ..Default::default() }, ..Default::default() })),
            ..Default::default()
        };
        let _ = host.cameo_texture(&shape(1), None, false, &ctx).expect("corrected texture");
        let _ = host.cameo_texture(&shape(2), None, false, &ctx).expect("corrected texture");
        assert_eq!(host.adjusted.borrow().len(), 2);
        host.frame = Some(frame(2));
        let _ = host.cameo_texture(&shape(1), None, false, &ctx).expect("corrected texture");
        let cache = host.adjusted.borrow();
        assert!(
            cache.iter().all(|(_, s, ..)| *s == 2),
            "old frame sequences are evicted: {:?}",
            cache.iter().map(|(id, s, ..)| (id.0, *s)).collect::<Vec<_>>()
        );
        assert_eq!(cache.len(), 1, "only the Cameo drawn from the current frame is retained");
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
    fn a_frame_larger_than_the_texture_limit_is_shrunk_before_upload() {
        let ctx = egui::Context::default();
        let max = crate::textures::max_side(&ctx) as usize;
        let width = (max * 2).max(4096);
        let height = 8;
        let rgba = Arc::from(vec![255u8; width * height * 4].into_boxed_slice());
        let frame = CameraFrame { seq: 0, at: web_time::Instant::now(), source_t: None, width: width as u32, height: height as u32, rgba };
        let mut host = CameraHost::default();
        host.upload(&ctx, &frame);
        let texture = host.texture().expect("a texture");
        assert!(texture.size()[0] <= max && texture.size()[1] <= max, "texture {:?} exceeds {max}", texture.size());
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
    fn a_show_switching_documents_recomputes_its_camera_need() {
        // `window.next` keeps the show instance and slide index but swaps the rendered document.
        let mut with = deckcraft_engine::Session::with_new();
        with.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let with = with.active().expect("document").doc.clone();
        let without = deckcraft_engine::Session::with_new().active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(with.as_ref()));
        assert_eq!(fake.starts(), 1);
        host.set_show(Some((1, 0)), Some(without.as_ref()));
        assert_eq!(fake.stops(), 1, "the new document has no Cameo");
        host.set_show(Some((1, 0)), Some(with.as_ref()));
        assert_eq!(fake.starts(), 2, "returning to the Cameo document restarts capture");
    }

    #[test]
    fn a_running_show_keeps_exclusive_camera_device_ownership() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        let doc = session.active().expect("document").doc.clone();
        let fake = FakeCamera::default();
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_show(Some((1, 0)), Some(doc.as_ref()));
        assert_eq!(fake.starts(), 1);
        host.set_device(Some("other-camera".into()));
        host.set_format(Some(CameraFormat { width: 320, height: 240, ..Default::default() }));
        assert_eq!(host.device(), None, "the show's device selection is unchanged");
        assert_eq!(host.format(), None, "the show's format is unchanged");
        assert_eq!(fake.starts(), 1, "no restart replaced the show feed");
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
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&doc, &doc.slides[0]).expect("slide context");
        assert!(cameo_boxes(&ctx, &doc.slides[0].shapes).is_empty(), "a hidden Cameo paints no frame");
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
        assert!(cameo_boxes(&ctx, std::slice::from_ref(&group)).is_empty(), "a Cameo in a hidden group paints no frame");
    }

    /// With animation preview off, a translated Cameo's editor preview layer is placed over its
    /// box through `preview_layers` itself (not a test-supplied placement callback).
    #[test]
    fn a_static_cameo_preview_layer_lands_on_its_translated_box() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({"rect": [100.0, 50.0, 200.0, 100.0]})).expect("cameo");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().anim_preview_draw().is_none(), "animation preview is off");
        let doc = h.state().session.active().unwrap().doc.clone();
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&doc, &doc.slides[0]).expect("slide context");
        let (_, x) = cameo_boxes(&ctx, &doc.slides[0].shapes).first().copied().expect("the Cameo");
        let size = doc.slide_size;
        let view = craft::behavior::CanvasView::new(
            Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0)),
            Point::new(size.width / 2.0, size.height / 2.0),
            1.0,
        );
        let expected = [
            view.to_screen(Point::new(x.x, x.y)),
            view.to_screen(Point::new(x.x + x.w, x.y)),
            view.to_screen(Point::new(x.x, x.y + x.h)),
            view.to_screen(Point::new(x.x + x.w, x.y + x.h)),
        ];
        let (want_min, want_max) = expected.iter().fold((expected[0], expected[0]), |(mn, mx), p| (mn.min(*p), mx.max(*p)));
        let ctx = h.ctx.clone();
        let layers = preview_layers(h.state_mut(), &view, &ctx);
        assert_eq!(layers.len(), 1, "one live layer for the Cameo");
        let vertices: Vec<Pos2> = layers[0]
            .1
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Mesh(m) => Some(m.vertices.iter().map(|v| v.pos)),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(!vertices.is_empty(), "the preview layer paints a mesh");
        let (got_min, got_max) =
            vertices.iter().copied().fold((pos2(f32::MAX, f32::MAX), pos2(f32::MIN, f32::MIN)), |(mn, mx), p| (mn.min(p), mx.max(p)));
        assert!(
            (got_min - want_min).length() < 0.5 && (got_max - want_max).length() < 0.5,
            "box {got_min:?}-{got_max:?} vs {want_min:?}-{want_max:?}"
        );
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
        let masks = crate::show::render::live_masks(&doc, 0, &cameo);
        let skip = masks.overlays[0].as_ref().expect("the sibling above needs an overlay");
        assert!(skip.contains(&cameo[0]), "the live child is left to the camera layer");
        assert!(!skip.contains(&buddy), "the overlapping sibling inside the group paints over the frame");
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
        let plain: Vec<egui::TextureId> = h.state().camera.over.iter().map(|o| o.6.id()).collect();
        // Start editing the shape above the Cameo: the overlay must refresh for the edit.
        h.state_mut().session.active_mut().expect("document").selection.text = Some(TextSel { shape: above, ..Default::default() });
        h.run_steps(5);
        let editing = h.state().camera.over.iter().find(|o| o.5.is_some()).map(|o| o.6.id());
        assert!(editing.is_some_and(|id| !plain.contains(&id)), "editing above the Cameo uploads a refreshed overlay texture");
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

    /// A Wipe/Split reveal clip keeps the live image and backing inside the shape-local clip
    /// rectangle, so a partial Cameo entrance does not paint the whole frame.
    #[test]
    fn a_live_cameo_reveal_clip_masks_both_meshes() {
        let (shape, mut x) = cameo("rect");
        // Large canvas offsets exercise the translation-stable area test.
        x.x = 600.0;
        x.y = 400.0;
        let clip = [0.25, 0.0, 0.5, 1.0];
        let mesh = cameo_mesh_clipped(
            &cameo_fills(&shape, x.w, x.h),
            x,
            [0.0; 4],
            egui::TextureId::User(1),
            [640, 480],
            Color32::WHITE,
            &placed(x),
            Some(clip),
        );
        assert!(!mesh.is_empty(), "the revealed strip is painted");
        let inv = x.affine().inverse();
        for v in &mesh.vertices {
            let p = inv * Point::new(v.pos.x as f64, v.pos.y as f64);
            assert!(p.x >= x.w * clip[0] - 0.01 && p.x <= x.w * clip[2] + 0.01, "vertex x={} leaves the reveal clip", p.x);
            assert!(p.y >= x.h * clip[1] - 0.01 && p.y <= x.h * clip[3] + 0.01, "vertex y={} leaves the reveal clip", p.y);
        }
        let plain = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(
            plain.vertices.iter().any(|v| {
                let p = inv * Point::new(v.pos.x as f64, v.pos.y as f64);
                p.x < x.w * clip[0] - 0.01 || p.x > x.w * clip[2] + 0.01
            }),
            "the unclipped mesh covers the rest of the Cameo"
        );
    }

    /// An empty reveal clip is still a clip: a Wipe at progress zero must paint nothing, while
    /// `None` keeps the whole Cameo visible.
    #[test]
    fn an_empty_reveal_clip_paints_nothing() {
        let (shape, x) = cameo("rect");
        let empty = cameo_mesh_clipped(
            &cameo_fills(&shape, x.w, x.h),
            x,
            [0.0; 4],
            egui::TextureId::User(1),
            [640, 480],
            Color32::WHITE,
            &placed(x),
            Some([0.0, 0.0, 0.0, 1.0]),
        );
        assert!(empty.is_empty(), "an empty reveal keeps the live frame unpainted");
        let full = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!full.is_empty(), "no clip still paints the Cameo");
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
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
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
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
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
        let plain = cameo_mesh(&polys, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        let cropped = cameo_mesh(&polys, x, [0.5, 0.0, 0.0, 0.0], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        let at_left =
            |m: &Mesh, x0: f64| m.vertices.iter().filter(|v| (v.pos.x as f64 - x0).abs() < 0.01).map(|v| v.uv.x).fold(f32::INFINITY, f32::min);
        let (u_plain, u_cropped) = (at_left(&plain, x.x), at_left(&cropped, x.x));
        assert!(u_plain.is_finite() && u_cropped.is_finite(), "both meshes paint the left edge");
        // 50% off the left starts at half the source (the whole frame, not a zoom in the cover window).
        assert!((u_cropped - 0.5).abs() < 0.01, "crop starts at half the frame (u={u_cropped})");
        assert!(u_cropped - u_plain > 0.05, "crop shifts the sample right (plain u={u_plain}, cropped u={u_cropped})");
    }

    #[test]
    fn two_cameos_with_different_corrections_get_distinct_live_textures() {
        use deckcraft_model::style::{Fill, PictureAdjust, PictureFill};
        let ctx = egui::Context::default();
        let image = ColorImage::new([2, 1], vec![Color32::from_rgb(200, 30, 30); 2]);
        let base = ctx.load_texture("live", image, egui::TextureOptions::NEAREST);
        let host = CameraHost {
            texture: Some((1, base.clone())),
            frame: Some(std::sync::Arc::new(CameraFrame {
                seq: 1,
                at: web_time::Instant::now(),
                source_t: None,
                width: 2,
                height: 1,
                rgba: std::sync::Arc::from(vec![200u8, 30, 30, 255, 200, 30, 30, 255]),
            })),
            ..Default::default()
        };
        let shape =
            |id, adjust| Shape { id: ShapeId(id), fill: Some(Fill::Picture(PictureFill { adjust, ..Default::default() })), ..Default::default() };
        let gray = shape(1, PictureAdjust { grayscale: true, ..Default::default() });
        let plain = shape(2, PictureAdjust::default());
        let gray_tex = host.cameo_texture(&gray, None, false, &ctx).expect("corrected texture");
        let plain_tex = host.cameo_texture(&plain, None, false, &ctx).expect("base texture");
        assert_ne!(gray_tex.id(), base.id(), "the corrected Cameo gets its own texture");
        assert_eq!(plain_tex.id(), base.id(), "uncorrected Cameo keeps the shared texture");
        // The editor's View → Grayscale applies to the live frame without changing the shared one.
        let editor_gray = host.cameo_texture(&plain, None, true, &ctx).expect("grayscale texture");
        assert_ne!(editor_gray.id(), base.id(), "grayscale gets an editor-only texture");
        assert_eq!(host.cameo_texture(&plain, None, true, &ctx).expect("cached grayscale").id(), editor_gray.id());
        assert_eq!(host.cameo_texture(&plain, None, false, &ctx).expect("shared texture").id(), base.id());
    }

    #[test]
    fn a_live_recolor_duotone_resolves_the_scheme_accent_before_adjusting() {
        use deckcraft_model::style::{ColorBase, ColorRef};
        let mut s = deckcraft_engine::Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("picture.recolor", &json!({"ids": [id], "preset": "accent1Dark"})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&doc, &doc.slides[0]).expect("slide context");
        let shape = doc.slides[0].shape(ShapeId(u32::try_from(id).unwrap())).expect("cameo");
        let adjust = CameraHost::cameo_adjust(shape, Some(&ctx));
        let (dark, light) = adjust.duotone.as_ref().expect("accent1Dark is a duotone");
        let accent = ctx.color(&ColorRef::scheme(deckcraft_color::SchemeSlot::Accent1), None);
        assert!(matches!(dark.base, ColorBase::Rgb { rgb } if rgb == deckcraft_color::Rgba::BLACK), "dark stops stay black");
        assert!(
            matches!(light.base, ColorBase::Rgb { rgb } if rgb == accent),
            "the light stop resolves to the slide's accent1, not a scheme reference"
        );

        // The same adjustment the live texture applies turns a grey frame into the accent tint
        // instead of the black-and-white fallback unresolved references get.
        let rgba = vec![128u8, 128, 128, 255];
        let out = deckcraft_render::adjust_rgba(1, 1, &rgba, &adjust);
        let t = 128.0 / 255.0;
        let want = [(f64::from(accent.r) * t).round() as u8, (f64::from(accent.g) * t).round() as u8, (f64::from(accent.b) * t).round() as u8];
        assert_eq!(&out[..3], &want, "the live frame takes the accent colour");
        assert!(want[0] != want[1] || want[1] != want[2], "premise: the accent is not a grey");
    }

    #[test]
    fn a_soft_edge_feathers_from_the_outline() {
        let mut mesh = Mesh::default();
        for p in [pos2(0.0, 0.0), pos2(100.0, 0.0), pos2(100.0, 100.0), pos2(0.0, 100.0)] {
            mesh.vertices.push(egui::epaint::Vertex { pos: p, uv: Pos2::ZERO, color: Color32::WHITE });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        let segments = [
            (pos2(0.0, 0.0), pos2(100.0, 0.0)),
            (pos2(100.0, 0.0), pos2(100.0, 100.0)),
            (pos2(100.0, 100.0), pos2(0.0, 100.0)),
            (pos2(0.0, 100.0), pos2(0.0, 0.0)),
        ];
        let out = soften_mesh(&mesh, &segments, 20.0);
        assert!(out.vertices.iter().any(|v| v.color.a() == 0), "the outline reaches transparent");
        assert!(out.vertices.iter().any(|v| v.color.a() == 255), "the interior stays opaque");
    }

    #[test]
    fn a_negative_crop_pads_the_live_picture_box() {
        let (shape, x) = cameo("rect");
        let mesh =
            cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [-0.1, 0.0, 0.0, 0.0], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        let min_x = mesh.vertices.iter().map(|v| v.pos.x as f64).fold(f64::INFINITY, f64::min);
        assert!(min_x > x.x + 1.0, "the image starts inside the padded box (min x={min_x}, box x={})", x.x);
        assert!(!mesh.is_empty(), "the padded image is painted");
    }

    #[test]
    fn a_concave_camera_shape_is_filled_by_its_own_triangles() {
        // Star reachable from Camera Shape: an ear-clipped fill, not a fan that spans the notches.
        let (shape, x) = cameo("star5");
        let fills = cameo_fills(&shape, x.w, x.h);
        assert_eq!(fills.len(), 1, "one filled outline");
        assert_eq!(fills[0].contours.len(), 1, "one contour");
        let mesh = cameo_mesh(&fills, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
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
        let mesh = cameo_mesh(&fills, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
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
        let mesh = cameo_mesh(&fills, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        assert!(!mesh.is_empty(), "the ring is painted");
        let centre = placed(x)(Point::new(6.0, 6.0));
        // Near the opening boundary: the reviewer's check at (6.98, 6.02) lies inside the hole
        // but close enough that a triangle clipped only by its centroid could cover it.
        let near_edge = placed(x)(Point::new(6.98, 6.02));
        let ring = placed(x)(Point::new(4.0, 6.0));
        let covers = |p: Pos2, tri: [u32; 3]| {
            let [a, b, c] = tri.map(|i| mesh.vertices[i as usize].pos);
            point_in_triangle(p, a, b, c)
        };
        let mut ring_painted = false;
        for tri in mesh.indices.as_chunks::<3>().0 {
            let t = [tri[0], tri[1], tri[2]];
            assert!(!covers(centre, t), "a triangle at {t:?} fills the opening");
            assert!(!covers(near_edge, t), "a triangle at {t:?} crosses the opening boundary");
            ring_painted |= covers(ring, t);
        }
        assert!(ring_painted, "the filled ring around the opening is painted");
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
        let flat = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
        x.rot = 45.0;
        let turned = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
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

    /// The reflection fades by its own depth in the shape's coordinates: a placement that shears
    /// the screen mapping must not fade the reflection across its width.
    #[test]
    fn a_reflection_fades_by_its_shape_local_depth() {
        let (mut shape, mut x) = cameo("rect");
        x.w = 100.0;
        x.h = 100.0;
        shape.effects = Some(deckcraft_model::style::Effects {
            reflection: Some(deckcraft_model::style::Reflection { start_alpha: 1.0, end_pos: 1.0, dist: 0.0, ..Default::default() }),
            ..Default::default()
        });
        let ctx = egui::Context::default();
        let texture = ctx.load_texture("live", ColorImage::new([2, 2], vec![Color32::WHITE; 4]), TextureOptions::NEAREST);
        let scheme = deckcraft_model::Theme::default().colors;
        // A placement that shears: the reflection's axis on screen no longer matches the
        // shape's own vertical direction.
        let to_screen = |p: Point| -> Pos2 { pos2((p.x + 0.6 * p.y) as f32, p.y as f32) };
        let shapes = cameo_shapes(&texture, &shape, x, 1.0, true, None, &to_screen, &scheme);
        let egui::Shape::Mesh(reflection) = &shapes[0] else { panic!("the reflection is the first mesh") };
        assert!(!reflection.vertices.is_empty(), "the reflection paints");
        for v in &reflection.vertices {
            let source_y = 2.0 * x.h - f64::from(v.pos.y);
            let fade = (source_y / x.h).clamp(0.0, 1.0);
            let want = (255.0 * 0.6 * fade).round() as i32;
            assert!((i32::from(v.color.a()) - want).abs() <= 3, "the fade at depth {source_y} is {}, expected {want}", v.color.a());
        }
    }

    /// egui stores premultiplied channels: a white reflection keeps its colour at its own
    /// alpha instead of being darkened a second time.
    #[test]
    fn a_reflection_tint_keeps_its_premultiplied_channels() {
        let (mut shape, mut x) = cameo("rect");
        x.w = 100.0;
        x.h = 100.0;
        shape.effects = Some(deckcraft_model::style::Effects {
            reflection: Some(deckcraft_model::style::Reflection { start_alpha: 1.0, end_pos: 1.0, dist: 0.0, ..Default::default() }),
            ..Default::default()
        });
        let ctx = egui::Context::default();
        let texture = ctx.load_texture("live", ColorImage::new([2, 2], vec![Color32::WHITE; 4]), TextureOptions::NEAREST);
        let scheme = deckcraft_model::Theme::default().colors;
        let shapes = cameo_shapes(&texture, &shape, x, 0.5, true, None, &placed(x), &scheme);
        let egui::Shape::Mesh(reflection) = &shapes[0] else { panic!("the reflection is the first mesh") };
        for v in &reflection.vertices {
            assert_eq!(v.color.r(), v.color.a(), "the white tint keeps its colour at its own alpha: {v:?}");
            assert_eq!(v.color.g(), v.color.a(), "the white tint keeps its colour at its own alpha: {v:?}");
            assert_eq!(v.color.b(), v.color.a(), "the white tint keeps its colour at its own alpha: {v:?}");
            assert!(v.color.a() <= 128, "the half opacity is kept: {v:?}");
        }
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
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, &placed(x));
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

    #[test]
    fn an_inner_shadow_paints_over_an_opaque_live_frame() {
        use deckcraft_model::style::{ColorRef, Effects, Shadow};
        let ctx = egui::Context::default();
        let texture = ctx.load_texture("live", ColorImage::new([2, 2], vec![Color32::WHITE; 4]), TextureOptions::NEAREST);
        let scheme = deckcraft_model::Theme::default().colors;
        let (mut shape, x) = cameo("rect");
        let plain = cameo_shapes(&texture, &shape, x, 1.0, true, None, &placed(x), &scheme);
        assert_eq!(plain.len(), 1, "no inner shadow keeps the single live mesh");
        shape.effects = Some(Effects {
            inner_shadow: Some(Shadow {
                color: ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 0, 0)),
                blur: 0.0,
                dist: 20.0,
                dir: 45.0,
                inner: true,
                sx: 1.0,
                sy: 1.0,
                kx: 0.0,
                ky: 0.0,
                align: String::new(),
                rotate_with_shape: true,
            }),
            ..Effects::default()
        });
        let shaded = cameo_shapes(&texture, &shape, x, 1.0, true, None, &placed(x), &scheme);
        assert_eq!(shaded.len(), 2, "the inner shadow is a second mesh over the live frame");
        let egui::Shape::Mesh(shadow) = &shaded[1] else { panic!("the shadow is a mesh") };
        assert!(shadow.vertices.iter().any(|v| v.color.a() > 0), "the shadow paints its band");
        assert!(shadow.vertices.iter().any(|v| v.color.a() == 0), "the shadow fades into the frame");
        assert!(shadow.vertices.iter().all(|v| v.pos.x >= x.x as f32 - 0.5 && v.pos.y >= x.y as f32 - 0.5), "the shadow stays inside the camera box");
    }

    #[test]
    fn a_sharp_inner_shadow_does_not_cover_the_camera_centre() {
        use deckcraft_model::style::{ColorRef, Effects, Shadow};
        let ctx = egui::Context::default();
        let texture = ctx.load_texture("live", ColorImage::new([2, 2], vec![Color32::WHITE; 4]), TextureOptions::NEAREST);
        let scheme = deckcraft_model::Theme::default().colors;
        let (mut shape, mut x) = cameo("rect");
        x.w = 120.0;
        x.h = 120.0;
        let effects = |dir: f64| Effects {
            inner_shadow: Some(Shadow {
                color: ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 0, 0)),
                blur: 0.0,
                dist: 20.0,
                dir,
                inner: true,
                sx: 1.0,
                sy: 1.0,
                kx: 0.0,
                ky: 0.0,
                align: String::new(),
                rotate_with_shape: true,
            }),
            ..Effects::default()
        };
        for (dir, axis) in [(0.0, "right"), (90.0, "bottom")] {
            shape.effects = Some(effects(dir));
            let shapes = cameo_shapes(&texture, &shape, x, 1.0, true, None, &placed(x), &scheme);
            let egui::Shape::Mesh(shadow) = &shapes[1] else { panic!("the shadow is a mesh") };
            let painted: Vec<_> = shadow.vertices.iter().filter(|v| v.color.a() > 0).collect();
            assert!(!painted.is_empty(), "{axis}: the edge band paints");
            for v in &painted {
                let (lx, ly) = (f64::from(v.pos.x) - x.x, f64::from(v.pos.y) - x.y);
                if axis == "right" {
                    assert!(lx >= x.w - 20.5, "right: painted vertex at local x={lx} covers the interior");
                } else {
                    assert!(ly >= x.h - 20.5, "bottom: painted vertex at local y={ly} covers the interior");
                }
            }
            assert!(
                painted.iter().any(|v| {
                    let (lx, ly) = (f64::from(v.pos.x) - x.x, f64::from(v.pos.y) - x.y);
                    if axis == "right" { lx >= x.w - 20.5 && (ly - 60.0).abs() < 40.0 } else { ly >= x.h - 20.5 && (lx - 60.0).abs() < 40.0 }
                }),
                "{axis}: the shadow actually reaches the edge"
            );
        }
    }
    /// The animation opacity fades the composed frame + inner shadow once: at 0.5 the frame and
    /// the shadow over it together cover 0.5 of the background, not the 0.75 two independent
    /// half-opaque draws give.
    #[test]
    fn a_faded_inner_shadow_applies_the_layer_opacity_once_to_the_frame_and_shadow() {
        use deckcraft_model::style::{ColorRef, Effects, Shadow};
        use std::collections::HashMap;
        let ctx = egui::Context::default();
        let texture = ctx.load_texture("live", ColorImage::new([2, 2], vec![Color32::WHITE; 4]), TextureOptions::NEAREST);
        let scheme = deckcraft_model::Theme::default().colors;
        let (mut shape, mut x) = cameo("rect");
        x.w = 120.0;
        x.h = 120.0;
        shape.effects = Some(Effects {
            inner_shadow: Some(Shadow {
                color: ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 0, 0)),
                blur: 0.0,
                dist: 20.0,
                dir: 0.0,
                inner: true,
                sx: 1.0,
                sy: 1.0,
                kx: 0.0,
                ky: 0.0,
                align: String::new(),
                rotate_with_shape: true,
            }),
            ..Effects::default()
        });
        let opacity = 0.5;
        let shapes = cameo_shapes(&texture, &shape, x, opacity, true, None, &placed(x), &scheme);
        assert_eq!(shapes.len(), 2, "the shadow paints over the frame");
        let (egui::Shape::Mesh(frame), egui::Shape::Mesh(shadow)) = (&shapes[0], &shapes[1]) else { panic!("two meshes") };
        let frame_alpha: HashMap<(u32, u32), f32> =
            frame.vertices.iter().map(|v| ((v.pos.x.to_bits(), v.pos.y.to_bits()), f32::from(v.color.a()) / 255.0)).collect();
        let mut fully_shaded = 0;
        for v in &shadow.vertices {
            let b = f32::from(v.color.a()) / 255.0;
            let a = frame_alpha.get(&(v.pos.x.to_bits(), v.pos.y.to_bits())).copied().expect("the frame shares the shadow's triangulation");
            let combined = b + (1.0 - b) * a;
            assert!((combined - opacity as f32).abs() <= 1.5 / 255.0, "combined coverage {combined} != {opacity}");
            if (f64::from(v.pos.x) - x.x) >= x.w - 20.5 && (f64::from(v.pos.y) - x.y - 60.0).abs() < 40.0 && v.color.a() >= 127 {
                fully_shaded += 1;
                assert_eq!(a, 0.0, "an opaque shadow sample leaves no frame alpha under it");
            }
        }
        assert!(fully_shaded > 0, "the shadow reaches the right edge at full coverage");
        assert!(
            frame
                .vertices
                .iter()
                .any(|v| (f64::from(v.pos.x) - x.x) < 10.0 && (f32::from(v.color.a()) / 255.0 - opacity as f32).abs() <= 1.0 / 255.0),
            "the unshadowed frame still paints at half opacity"
        );
        // Vertices alone are not enough: between the corners of a triangle the rasteriser blends
        // both alphas linearly, and the compensation is nonlinear in the shadow's coverage.
        for tri in shadow.indices.as_chunks::<3>().0 {
            let v = [tri[0], tri[1], tri[2]].map(|i| shadow.vertices[i as usize]);
            let b = v.map(|v| f32::from(v.color.a()) / 255.0);
            for w in [[0.5, 0.5, 0.0], [0.0, 0.5, 0.5], [0.5, 0.0, 0.5], [1.0 / 3.0; 3]] {
                let p = pos2(w[0] * v[0].pos.x + w[1] * v[1].pos.x + w[2] * v[2].pos.x, w[0] * v[0].pos.y + w[1] * v[1].pos.y + w[2] * v[2].pos.y);
                let shadow_alpha = w[0] * b[0] + w[1] * b[1] + w[2] * b[2];
                let combined = shadow_alpha + (1.0 - shadow_alpha) * painted_alpha(frame, p);
                assert!((combined - opacity as f32).abs() <= 1.5 / 255.0, "interior sample {p:?}: combined coverage {combined} != {opacity}");
            }
        }
    }

    /// The alpha `mesh` paints at `p`: the barycentric blend over the triangle of `mesh` that
    /// holds it, which is what the rasteriser blends there.
    fn painted_alpha(mesh: &Mesh, p: Pos2) -> f32 {
        for tri in mesh.indices.as_chunks::<3>().0 {
            let v = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices[i as usize]);
            let (a, b, c) = (v[0].pos, v[1].pos, v[2].pos);
            let den = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
            if den.abs() < 1e-6 {
                continue;
            }
            let w1 = ((p.x - a.x) * (c.y - a.y) - (c.x - a.x) * (p.y - a.y)) / den;
            let w2 = ((b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y)) / den;
            let w0 = 1.0 - w1 - w2;
            if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                let alphas = v.map(|v| f32::from(v.color.a()) / 255.0);
                return w0 * alphas[0] + w1 * alphas[1] + w2 * alphas[2];
            }
        }
        panic!("no triangle of the mesh holds {p:?}");
    }
}
